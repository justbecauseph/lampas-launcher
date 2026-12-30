#![cfg_attr(windows, windows_subsystem = "windows")]

mod mixer;
mod protocol;
mod server;

#[cfg(windows)]
mod audio_win;
#[cfg(windows)]
mod window_win;

use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::mixer::AudioMixer;
use crate::protocol::ServerEvent;
use crate::server::{UiNotifier, bind_loopback, run_server};

#[cfg(windows)]
struct WinUiNotifier(window_win::WindowHandle);

#[cfg(windows)]
impl UiNotifier for WinUiNotifier {
    fn refresh(&self) {
        self.0.notify_refresh();
    }
    fn quit(&self) {
        self.0.request_quit();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("lampas-music-audio {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let token_stdin = args.iter().any(|a| a == "--token-stdin");
    if !token_stdin {
        eprintln!("lampas-music-audio: expected --token-stdin");
        std::process::exit(2);
    }

    let mut token_line = String::new();
    if io::stdin().lock().read_line(&mut token_line).is_err() {
        std::process::exit(3);
    }
    let token = token_line.trim().as_bytes().to_vec();
    if token.len() < 16 {
        std::process::exit(4);
    }

    let (listener, port) = match bind_loopback() {
        Ok(v) => v,
        Err(_) => std::process::exit(5),
    };

    // Hand the bound loopback port back to the launcher before closing stdout.
    {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "PORT={port}");
        let _ = out.flush();
    }

    let mixer = Arc::new(Mutex::new(AudioMixer::new(48_000)));
    let events_tx: Arc<Mutex<Option<Sender<ServerEvent>>>> = Arc::new(Mutex::new(None));
    let shutdown = Arc::new(AtomicBool::new(false));

    #[cfg(windows)]
    {
        let win_handle = window_win::init_window_state(Arc::clone(&mixer), Arc::clone(&shutdown));
        let ui: Arc<dyn UiNotifier> = Arc::new(WinUiNotifier(win_handle));

        let audio_thread = audio_win::spawn_audio_thread(
            Arc::clone(&mixer),
            Arc::clone(&events_tx),
            Arc::clone(&shutdown),
        );

        let server_thread = {
            let mixer_s = Arc::clone(&mixer);
            let events_s = Arc::clone(&events_tx);
            let shutdown_s = Arc::clone(&shutdown);
            thread::Builder::new()
                .name("lampas-music-server".to_string())
                .spawn(move || {
                    run_server(listener, token, mixer_s, events_s, shutdown_s, ui);
                })
                .expect("spawn server thread")
        };

        window_win::run_window_loop();
        shutdown.store(true, Ordering::Release);
        let _ = server_thread.join();
        let _ = audio_thread.join();
    }

    #[cfg(not(windows))]
    {
        use std::time::Duration;
        let ui: Arc<dyn UiNotifier> = Arc::new(server::NoopNotifier);
        let mixer_p = Arc::clone(&mixer);
        let events_p = Arc::clone(&events_tx);
        let shutdown_p = Arc::clone(&shutdown);
        let pacer = thread::spawn(move || {
            // 20 ms pacing loop on non-Windows fallback.
            let mut scratch = vec![0.0f32; 960 * 2];
            while !shutdown_p.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(20));
                let events = mixer_p.lock().unwrap().render(&mut scratch);
                if !events.is_empty()
                    && let Ok(guard) = events_p.lock()
                    && let Some(tx) = guard.as_ref()
                {
                    for ev in events {
                        let _ = tx.send(ev);
                    }
                }
            }
        });
        run_server(listener, token, mixer, events_tx, shutdown, ui);
        let _ = pacer.join();
    }
}
