#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient,
    IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{
    SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::core::GUID;

const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::mixer::AudioMixer;
use crate::protocol::ServerEvent;

const TARGET_SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const BUFFER_DURATION_100NS: i64 = 300_000; // 30 ms shared-mode buffer
const DEFAULT_DEVICE_POLL_INTERVAL: Duration = Duration::from_secs(1);

enum SessionOutcome {
    Shutdown,
    ReopenImmediately,
}

unsafe fn device_id(device: &IMMDevice) -> Option<String> {
    let raw = unsafe { device.GetId().ok()? };
    let text = unsafe { raw.to_string().ok() };
    unsafe { CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void)) };
    text
}

fn drain_mixer_silently(
    mixer: &Arc<Mutex<AudioMixer>>,
    events_tx: &Arc<Mutex<Option<Sender<ServerEvent>>>>,
    shutdown: &Arc<AtomicBool>,
    total: Duration,
) {
    let step = Duration::from_millis(20);
    let samples_per_step = ((TARGET_SAMPLE_RATE as usize) * 20 / 1000) * (CHANNELS as usize);
    let mut scratch = vec![0.0f32; samples_per_step];
    let started = Instant::now();
    while !shutdown.load(Ordering::Acquire) && started.elapsed() < total {
        let events = {
            let mut guard = mixer.lock().unwrap();
            guard.render(&mut scratch)
        };
        if !events.is_empty()
            && let Ok(guard) = events_tx.lock()
            && let Some(tx) = guard.as_ref()
        {
            for ev in events {
                let _ = tx.send(ev);
            }
        }
        thread::sleep(step);
    }
}

pub fn spawn_audio_thread(
    mixer: Arc<Mutex<AudioMixer>>,
    events_tx: Arc<Mutex<Option<Sender<ServerEvent>>>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("lampas-wasapi-audio".to_string())
        .spawn(move || unsafe {
            let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let com_ok = com_hr.is_ok();
            while !shutdown.load(Ordering::Acquire) {
                match run_wasapi_session(&mixer, &events_tx, &shutdown) {
                    Ok(SessionOutcome::Shutdown) => break,
                    Ok(SessionOutcome::ReopenImmediately) => continue,
                    Err(_) => {
                        if !shutdown.load(Ordering::Acquire) {
                            drain_mixer_silently(
                                &mixer,
                                &events_tx,
                                &shutdown,
                                Duration::from_millis(500),
                            );
                        }
                    }
                }
            }
            if com_ok {
                CoUninitialize();
            }
        })
        .expect("spawn audio thread")
}

unsafe fn run_wasapi_session(
    mixer: &Arc<Mutex<AudioMixer>>,
    events_tx: &Arc<Mutex<Option<Sender<ServerEvent>>>>,
    shutdown: &Arc<AtomicBool>,
) -> windows::core::Result<SessionOutcome> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole)? };
    let initial_device_id = unsafe { device_id(&device) };
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };

    let wf = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: TARGET_SAMPLE_RATE,
            nAvgBytesPerSec: TARGET_SAMPLE_RATE * (CHANNELS as u32) * 4,
            nBlockAlign: CHANNELS * 4,
            wBitsPerSample: 32,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    };

    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_DURATION_100NS,
            0,
            &wf.Format,
            None,
        )?;
    }

    if let Ok(mut m) = mixer.lock() {
        m.set_output_sample_rate(TARGET_SAMPLE_RATE);
    }

    let event: HANDLE = unsafe { CreateEventW(None, false, false, None)? };
    let set_evt_res = unsafe { client.SetEventHandle(event) };
    if let Err(e) = set_evt_res {
        let _ = unsafe { CloseHandle(event) };
        return Err(e);
    }

    let buffer_frames = unsafe { client.GetBufferSize()? };
    let render_client: IAudioRenderClient = match unsafe { client.GetService() } {
        Ok(r) => r,
        Err(e) => {
            let _ = unsafe { CloseHandle(event) };
            return Err(e);
        }
    };

    // Prime buffer with silence so Start() begins cleanly.
    if let Ok(ptr) = unsafe { render_client.GetBuffer(buffer_frames) } {
        let slice = unsafe {
            std::slice::from_raw_parts_mut(ptr as *mut f32, (buffer_frames as usize) * 2)
        };
        slice.fill(0.0);
        let _ = unsafe { render_client.ReleaseBuffer(buffer_frames, 0) };
    }

    if let Err(e) = unsafe { client.Start() } {
        let _ = unsafe { CloseHandle(event) };
        return Err(e);
    }

    let mut scratch = vec![0.0f32; (buffer_frames as usize) * 2];
    let mut session_err: Option<windows::core::Error> = None;
    let mut default_changed = false;
    let mut last_device_check = Instant::now();

    while !shutdown.load(Ordering::Acquire) {
        unsafe { WaitForSingleObject(event, 50) };
        if shutdown.load(Ordering::Acquire) {
            break;
        }

        if initial_device_id.is_some()
            && last_device_check.elapsed() >= DEFAULT_DEVICE_POLL_INTERVAL
        {
            last_device_check = Instant::now();
            if let Ok(current_dev) =
                unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            {
                let current_id = unsafe { device_id(&current_dev) };
                if current_id.is_some() && current_id != initial_device_id {
                    default_changed = true;
                    break;
                }
            }
        }

        let padding = match unsafe { client.GetCurrentPadding() } {
            Ok(p) => p,
            Err(e) => {
                session_err = Some(e);
                break;
            }
        };
        let avail = buffer_frames.saturating_sub(padding);
        if avail == 0 {
            continue;
        }

        let needed_samples = (avail as usize) * 2;
        if scratch.len() < needed_samples {
            scratch.resize(needed_samples, 0.0);
        }

        let events = {
            let mut guard = mixer.lock().unwrap();
            guard.render(&mut scratch[..needed_samples])
        };

        if !events.is_empty()
            && let Ok(guard) = events_tx.lock()
            && let Some(tx) = guard.as_ref()
        {
            for ev in events {
                let _ = tx.send(ev);
            }
        }

        match unsafe { render_client.GetBuffer(avail) } {
            Ok(ptr) => {
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(ptr as *mut f32, needed_samples) };
                dst.copy_from_slice(&scratch[..needed_samples]);
                if let Err(e) = unsafe { render_client.ReleaseBuffer(avail, 0) } {
                    session_err = Some(e);
                    break;
                }
            }
            Err(e) => {
                session_err = Some(e);
                break;
            }
        }
    }

    let _ = unsafe { client.Stop() };
    let _ = unsafe { CloseHandle(event) };

    if let Some(e) = session_err {
        return Err(e);
    }
    if default_changed {
        return Ok(SessionOutcome::ReopenImmediately);
    }
    Ok(SessionOutcome::Shutdown)
}
