use std::io::{self, BufReader, BufWriter};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::mixer::AudioMixer;
use crate::protocol::{ClientFrame, ServerEvent, constant_time_eq, read_frame, write_event};

const STARTUP_GRACE_SECS: u64 = 120;
const AUTH_READ_TIMEOUT_MS: u64 = 500;

pub trait UiNotifier: Send + Sync + 'static {
    fn refresh(&self);
    fn quit(&self);
}

#[cfg(any(not(windows), test))]
pub struct NoopNotifier;

#[cfg(any(not(windows), test))]
impl UiNotifier for NoopNotifier {
    fn refresh(&self) {}
    fn quit(&self) {}
}

pub fn bind_loopback() -> io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

pub fn run_server(
    listener: TcpListener,
    expected_token: Vec<u8>,
    mixer: Arc<Mutex<AudioMixer>>,
    events_tx_slot: Arc<Mutex<Option<Sender<ServerEvent>>>>,
    shutdown: Arc<AtomicBool>,
    ui: Arc<dyn UiNotifier>,
) {
    let _ = listener.set_nonblocking(true);
    let start = Instant::now();

    while !shutdown.load(Ordering::Acquire) {
        if start.elapsed() >= Duration::from_secs(STARTUP_GRACE_SECS) {
            break;
        }
        match listener.accept() {
            Ok((stream, _addr)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                if handle_connection(
                    stream,
                    &expected_token,
                    &mixer,
                    &events_tx_slot,
                    &shutdown,
                    &ui,
                ) {
                    // Authenticated Minecraft session ended -> exit helper cleanly.
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }

    shutdown.store(true, Ordering::Release);
    if let Ok(mut slot) = events_tx_slot.lock() {
        *slot = None;
    }
    if let Ok(mut m) = mixer.lock() {
        m.set_connected(false);
    }
    ui.quit();
}

/// Returns `true` if the connection authenticated (meaning the game session ended on return),
/// or `false` if an unauthenticated probe connected and was rejected.
fn handle_connection(
    stream: TcpStream,
    expected_token: &[u8],
    mixer: &Arc<Mutex<AudioMixer>>,
    events_tx_slot: &Arc<Mutex<Option<Sender<ServerEvent>>>>,
    shutdown: &Arc<AtomicBool>,
    ui: &Arc<dyn UiNotifier>,
) -> bool {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(AUTH_READ_TIMEOUT_MS)));
    let Ok(write_stream) = stream.try_clone() else {
        return false;
    };
    let mut reader = BufReader::new(stream);

    // First frame MUST be OP_AUTH with the matching token.
    match read_frame(&mut reader) {
        Ok(Some(ClientFrame::Auth { token })) if constant_time_eq(&token, expected_token) => {}
        _ => return false,
    }

    // Clear read timeout for the active session; use periodic 250ms timeout so we notice shutdown.
    let _ = reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(250)));

    let (tx, rx) = mpsc::channel::<ServerEvent>();
    if let Ok(mut slot) = events_tx_slot.lock() {
        *slot = Some(tx.clone());
    }
    if let Ok(mut m) = mixer.lock() {
        m.set_connected(true);
    }
    ui.refresh();

    let writer_ui = Arc::clone(ui);
    let writer_handle = thread::spawn(move || {
        let mut writer = BufWriter::new(write_stream);
        while let Ok(ev) = rx.recv() {
            if write_event(&mut writer, ev).is_err() {
                break;
            }
            if matches!(ev, ServerEvent::Finished(_)) {
                writer_ui.refresh();
            }
        }
    });

    let _ = tx.send(ServerEvent::AuthOk);

    while !shutdown.load(Ordering::Acquire) {
        match read_frame(&mut reader) {
            Ok(Some(frame)) => {
                let mut ui_dirty = false;
                let immediate_event = {
                    let mut m = mixer.lock().unwrap();
                    match frame {
                        ClientFrame::Auth { .. } => None,
                        ClientFrame::Open {
                            channel_id,
                            sample_rate,
                            channels,
                            bits_per_sample,
                            gain,
                            pitch,
                            paused,
                            label,
                        } => {
                            let ev = m.open_channel(
                                channel_id,
                                sample_rate,
                                channels,
                                bits_per_sample,
                                gain,
                                pitch,
                                paused,
                                label,
                            );
                            if ev.is_none() {
                                ui_dirty = true;
                            }
                            ev
                        }
                        ClientFrame::Pcm { channel_id, data } => m.push_pcm(channel_id, &data),
                        ClientFrame::Gain { channel_id, gain } => {
                            m.set_gain(channel_id, gain);
                            None
                        }
                        ClientFrame::Pause { channel_id, paused } => {
                            m.set_pause(channel_id, paused);
                            None
                        }
                        ClientFrame::Stop { channel_id } => {
                            m.stop_channel(channel_id);
                            ui_dirty = true;
                            None
                        }
                        ClientFrame::Pitch { channel_id, pitch } => {
                            m.set_pitch(channel_id, pitch);
                            None
                        }
                        ClientFrame::Eof { channel_id } => {
                            let ev = m.mark_eof(channel_id);
                            if ev.is_some() {
                                ui_dirty = true;
                            }
                            ev
                        }
                    }
                };
                if let Some(ev) = immediate_event {
                    let _ = tx.send(ev);
                }
                if ui_dirty {
                    ui.refresh();
                }
            }
            Ok(None) => break,
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }

    if let Ok(mut slot) = events_tx_slot.lock() {
        *slot = None;
    }
    drop(tx);
    let _ = writer_handle.join();
    if let Ok(mut m) = mixer.lock() {
        m.set_connected(false);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        OP_AUTH, OP_EOF, OP_OPEN, OP_PCM, RESP_AUTH_OK, RESP_CONSUMED, RESP_FINISHED,
    };
    use std::io::{Read, Write};

    fn send_frame(stream: &mut TcpStream, op: u8, id: u32, payload: &[u8]) {
        let mut buf = Vec::with_capacity(9 + payload.len());
        buf.push(op);
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
        stream.write_all(&buf).unwrap();
        stream.flush().unwrap();
    }

    #[test]
    fn loopback_auth_stream_and_finish_lifecycle() {
        let (listener, port) = bind_loopback().unwrap();
        let mixer = Arc::new(Mutex::new(AudioMixer::new(48_000)));
        let events_tx = Arc::new(Mutex::new(None));
        let shutdown = Arc::new(AtomicBool::new(false));
        let ui: Arc<dyn UiNotifier> = Arc::new(NoopNotifier);

        let mixer_srv = Arc::clone(&mixer);
        let events_srv = Arc::clone(&events_tx);
        let shutdown_srv = Arc::clone(&shutdown);
        let srv = thread::spawn(move || {
            run_server(
                listener,
                b"secret-token".to_vec(),
                mixer_srv,
                events_srv,
                shutdown_srv,
                ui,
            );
        });

        // 1. Bad token and silent idle probes are rejected without terminating the server.
        let mut bad = TcpStream::connect(("127.0.0.1", port)).unwrap();
        send_frame(&mut bad, OP_AUTH, 0, b"wrong-token");
        let mut probe = [0u8; 5];
        assert!(bad.read_exact(&mut probe).is_err());

        let _idle_probe = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // Server must drop the silent probe within AUTH_READ_TIMEOUT_MS (500ms) so the
        // legitimate client connects well under Minecraft's 3s AUTH_TIMEOUT_MS.
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        send_frame(&mut client, OP_AUTH, 0, b"secret-token");
        let mut resp = [0u8; 5];
        client.read_exact(&mut resp).unwrap();
        assert_eq!(resp[0], RESP_AUTH_OK);

        let mut open = Vec::new();
        open.extend_from_slice(&48_000u32.to_le_bytes());
        open.extend_from_slice(&2u16.to_le_bytes());
        open.extend_from_slice(&16u16.to_le_bytes());
        open.extend_from_slice(&1.0f32.to_le_bytes());
        open.extend_from_slice(&1.0f32.to_le_bytes());
        open.push(0);
        open.extend_from_slice(&4u16.to_le_bytes());
        open.extend_from_slice(b"song");
        send_frame(&mut client, OP_OPEN, 42, &open);
        send_frame(&mut client, OP_PCM, 42, &[0u8; 16]);
        send_frame(&mut client, OP_EOF, 42, &[]);

        // Wait briefly for server to enqueue, then pump mixer directly.
        thread::sleep(Duration::from_millis(50));
        let mut scratch = vec![0.0f32; 32];
        let events = mixer.lock().unwrap().render(&mut scratch);
        if let Some(tx) = events_tx.lock().unwrap().as_ref() {
            for ev in events {
                let _ = tx.send(ev);
            }
        }

        let mut got = Vec::new();
        for _ in 0..2 {
            client.read_exact(&mut resp).unwrap();
            got.push((resp[0], u32::from_le_bytes(resp[1..5].try_into().unwrap())));
        }
        assert!(got.contains(&(RESP_CONSUMED, 42)));
        assert!(got.contains(&(RESP_FINISHED, 42)));

        drop(client);
        srv.join().unwrap();
    }
}
