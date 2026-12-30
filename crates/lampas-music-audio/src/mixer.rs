use std::collections::{BTreeMap, VecDeque};

use crate::protocol::ServerEvent;

const MAX_CHUNKS_PER_CHANNEL: usize = 16;
const MAX_ACTIVE_CHANNELS: usize = 64;

#[cfg(any(windows, test))]
#[derive(Debug, Clone)]
pub struct StatusSnapshot {
    pub connected: bool,
    pub active_channels: usize,
    pub labels: Vec<String>,
}

struct PcmChunk {
    /// Interleaved stereo samples `[L, R, L, R, ...]` normalized to `[-1.0, 1.0]`.
    stereo: Vec<f32>,
    /// Current fractional frame cursor (`0.0 .. frames`).
    cursor: f64,
}

impl PcmChunk {
    fn frames(&self) -> usize {
        self.stereo.len() / 2
    }
}

struct ChannelState {
    sample_rate: u32,
    src_channels: u16,
    bits_per_sample: u16,
    current_gain: f32,
    target_gain: f32,
    pitch: f32,
    paused: bool,
    eof: bool,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    label: String,
    chunks: VecDeque<PcmChunk>,
}

impl ChannelState {
    fn sample_at(&self, chunk: &PcmChunk, frame_idx: usize) -> (f32, f32) {
        let frames = chunk.frames();
        if frames == 0 {
            return (0.0, 0.0);
        }
        let clamped = frame_idx.min(frames - 1);
        (chunk.stereo[clamped * 2], chunk.stereo[clamped * 2 + 1])
    }
}

pub struct AudioMixer {
    output_sample_rate: u32,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    connected: bool,
    channels: BTreeMap<u32, ChannelState>,
}

impl AudioMixer {
    pub fn new(output_sample_rate: u32) -> Self {
        Self {
            output_sample_rate: output_sample_rate.max(8_000),
            connected: false,
            channels: BTreeMap::new(),
        }
    }

    #[cfg(any(windows, test))]
    pub fn set_output_sample_rate(&mut self, sample_rate: u32) {
        if sample_rate >= 8_000 {
            self.output_sample_rate = sample_rate;
        }
    }

    pub fn set_connected(&mut self, connected: bool) {
        self.connected = connected;
        if !connected {
            self.channels.clear();
        }
    }

    #[cfg(any(windows, test))]
    pub fn status(&self) -> StatusSnapshot {
        let mut labels = Vec::new();
        for ch in self.channels.values() {
            if !ch.label.is_empty() && !labels.contains(&ch.label) {
                labels.push(ch.label.clone());
            }
        }
        StatusSnapshot {
            connected: self.connected,
            active_channels: self.channels.len(),
            labels,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_channel(
        &mut self,
        channel_id: u32,
        sample_rate: u32,
        src_channels: u16,
        bits_per_sample: u16,
        gain: f32,
        pitch: f32,
        paused: bool,
        label: String,
    ) -> Option<ServerEvent> {
        if !self.channels.contains_key(&channel_id) && self.channels.len() >= MAX_ACTIVE_CHANNELS {
            return Some(ServerEvent::Finished(channel_id));
        }
        let clean_gain = sanitize_gain(gain);
        self.channels.insert(
            channel_id,
            ChannelState {
                sample_rate: sample_rate.clamp(8_000, 192_000),
                src_channels: if src_channels == 1 { 1 } else { 2 },
                bits_per_sample: if bits_per_sample == 8 { 8 } else { 16 },
                current_gain: clean_gain,
                target_gain: clean_gain,
                pitch: sanitize_pitch(pitch),
                paused,
                eof: false,
                label,
                chunks: VecDeque::new(),
            },
        );
        None
    }

    pub fn push_pcm(&mut self, channel_id: u32, raw: &[u8]) -> Option<ServerEvent> {
        let ch = self.channels.get_mut(&channel_id)?;
        if ch.chunks.len() >= MAX_CHUNKS_PER_CHANNEL {
            // Bounded queue: drop oldest chunk if producer ever outruns consumer.
            ch.chunks.pop_front();
        }
        let stereo = decode_to_stereo_f32(raw, ch.src_channels, ch.bits_per_sample);
        if stereo.is_empty() {
            return Some(ServerEvent::Consumed(channel_id));
        }
        ch.chunks.push_back(PcmChunk {
            stereo,
            cursor: 0.0,
        });
        None
    }

    pub fn set_gain(&mut self, channel_id: u32, gain: f32) {
        if let Some(ch) = self.channels.get_mut(&channel_id) {
            ch.target_gain = sanitize_gain(gain);
        }
    }

    pub fn set_pause(&mut self, channel_id: u32, paused: bool) {
        if let Some(ch) = self.channels.get_mut(&channel_id) {
            ch.paused = paused;
        }
    }

    pub fn set_pitch(&mut self, channel_id: u32, pitch: f32) {
        if let Some(ch) = self.channels.get_mut(&channel_id) {
            ch.pitch = sanitize_pitch(pitch);
        }
    }

    pub fn stop_channel(&mut self, channel_id: u32) {
        self.channels.remove(&channel_id);
    }

    pub fn mark_eof(&mut self, channel_id: u32) -> Option<ServerEvent> {
        if let Some(ch) = self.channels.get_mut(&channel_id) {
            ch.eof = true;
            if ch.chunks.is_empty() {
                self.channels.remove(&channel_id);
                return Some(ServerEvent::Finished(channel_id));
            }
        }
        None
    }

    /// Mixes active channels into `out_stereo` (`[L, R, L, R, ...]`).
    /// Returns any `Consumed` / `Finished` events produced during this block.
    pub fn render(&mut self, out_stereo: &mut [f32]) -> Vec<ServerEvent> {
        out_stereo.fill(0.0);
        let out_frames = out_stereo.len() / 2;
        if out_frames == 0 || self.channels.is_empty() {
            return Vec::new();
        }

        let mut events = Vec::new();
        let mut finished_ids = Vec::new();
        let out_rate = self.output_sample_rate as f64;
        // Smooth gain changes over ~10 ms to avoid clicks/zipper noise.
        let gain_step = 1.0_f32 / ((self.output_sample_rate as f32) * 0.010).max(1.0);

        for (&id, ch) in &mut self.channels {
            if ch.paused {
                continue;
            }
            let step = (ch.sample_rate as f64 / out_rate) * (ch.pitch as f64);

            for frame in 0..out_frames {
                while let Some(front) = ch.chunks.front() {
                    if (front.cursor as usize) < front.frames() {
                        break;
                    }
                    let leftover = front.cursor - (front.frames() as f64);
                    ch.chunks.pop_front();
                    events.push(ServerEvent::Consumed(id));
                    if let Some(next) = ch.chunks.front_mut() {
                        next.cursor = leftover.max(0.0);
                    }
                }

                let Some(front) = ch.chunks.front() else {
                    if ch.eof {
                        finished_ids.push(id);
                    }
                    break;
                };

                let idx0 = front.cursor as usize;
                let frac = (front.cursor - idx0 as f64) as f32;
                let frames = front.frames();
                let (l0, r0) = (front.stereo[idx0 * 2], front.stereo[idx0 * 2 + 1]);
                let (l1, r1) = if idx0 + 1 < frames {
                    (
                        front.stereo[(idx0 + 1) * 2],
                        front.stereo[(idx0 + 1) * 2 + 1],
                    )
                } else if let Some(next) = ch.chunks.get(1) {
                    ch.sample_at(next, 0)
                } else {
                    (l0, r0)
                };

                // Smooth gain toward target_gain.
                let diff = ch.target_gain - ch.current_gain;
                if diff.abs() <= gain_step {
                    ch.current_gain = ch.target_gain;
                } else {
                    ch.current_gain += diff.signum() * gain_step;
                }

                let l = (l0 + (l1 - l0) * frac) * ch.current_gain;
                let r = (r0 + (r1 - r0) * frac) * ch.current_gain;
                out_stereo[frame * 2] += l;
                out_stereo[frame * 2 + 1] += r;

                if let Some(front_mut) = ch.chunks.front_mut() {
                    front_mut.cursor += step;
                }
            }

            // Also drain any chunk that completed on the exact final frame of this block.
            while let Some(front) = ch.chunks.front() {
                if (front.cursor as usize) < front.frames() {
                    break;
                }
                let leftover = front.cursor - (front.frames() as f64);
                ch.chunks.pop_front();
                events.push(ServerEvent::Consumed(id));
                if let Some(next) = ch.chunks.front_mut() {
                    next.cursor = leftover.max(0.0);
                }
            }
            if ch.eof && ch.chunks.is_empty() && !finished_ids.contains(&id) {
                finished_ids.push(id);
            }
        }

        for id in finished_ids {
            self.channels.remove(&id);
            events.push(ServerEvent::Finished(id));
        }

        for sample in out_stereo.iter_mut() {
            *sample = sample.clamp(-1.0, 1.0);
        }

        events
    }
}

fn sanitize_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, 2.0)
    } else {
        1.0
    }
}

fn sanitize_pitch(pitch: f32) -> f32 {
    if pitch.is_finite() {
        pitch.clamp(0.25, 4.0)
    } else {
        1.0
    }
}

fn decode_to_stereo_f32(raw: &[u8], src_channels: u16, bits_per_sample: u16) -> Vec<f32> {
    match (bits_per_sample, src_channels) {
        (16, 2) => {
            let (chunks, _) = raw.as_chunks::<4>();
            let mut out = Vec::with_capacity(chunks.len() * 2);
            for chunk in chunks {
                let l = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
                let r = i16::from_le_bytes([chunk[2], chunk[3]]) as f32 / 32768.0;
                out.push(l);
                out.push(r);
            }
            out
        }
        (16, 1) => {
            let (chunks, _) = raw.as_chunks::<2>();
            let mut out = Vec::with_capacity(chunks.len() * 2);
            for chunk in chunks {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
                out.push(s);
                out.push(s);
            }
            out
        }
        (8, 2) => {
            let (chunks, _) = raw.as_chunks::<2>();
            let mut out = Vec::with_capacity(chunks.len() * 2);
            for chunk in chunks {
                let l = (chunk[0] as f32 - 128.0) / 128.0;
                let r = (chunk[1] as f32 - 128.0) / 128.0;
                out.push(l);
                out.push(r);
            }
            out
        }
        (8, 1) => {
            let mut out = Vec::with_capacity(raw.len() * 2);
            for &b in raw {
                let s = (b as f32 - 128.0) / 128.0;
                out.push(s);
                out.push(s);
            }
            out
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm16_stereo(samples: &[(i16, i16)]) -> Vec<u8> {
        let mut out = Vec::with_capacity(samples.len() * 4);
        for &(l, r) in samples {
            out.extend_from_slice(&l.to_le_bytes());
            out.extend_from_slice(&r.to_le_bytes());
        }
        out
    }

    #[test]
    fn renders_pcm_emits_consumed_and_finished_on_eof() {
        let mut mixer = AudioMixer::new(44_100);
        mixer.set_output_sample_rate(48_000);
        mixer.set_connected(true);
        assert!(
            mixer
                .open_channel(1, 48_000, 2, 16, 0.5, 1.0, false, "test".to_string())
                .is_none()
        );
        let snap = mixer.status();
        assert!(snap.connected);
        assert_eq!(snap.active_channels, 1);
        assert_eq!(snap.labels, vec!["test".to_string()]);
        let data = pcm16_stereo(&[(16384, -16384); 4]);
        assert!(mixer.push_pcm(1, &data).is_none());
        assert!(mixer.mark_eof(1).is_none());

        let mut buf = vec![0.0f32; 8];
        let events = mixer.render(&mut buf);
        assert!(events.contains(&ServerEvent::Consumed(1)));
        assert!(events.contains(&ServerEvent::Finished(1)));
        assert!((buf[0] - 0.25).abs() < 0.001);
        assert!((buf[1] + 0.25).abs() < 0.001);
        assert_eq!(mixer.status().active_channels, 0);
    }

    #[test]
    fn enforces_max_active_channels_cap() {
        let mut mixer = AudioMixer::new(48_000);
        for id in 0..MAX_ACTIVE_CHANNELS as u32 {
            assert!(
                mixer
                    .open_channel(id, 48_000, 2, 16, 1.0, 1.0, false, String::new())
                    .is_none()
            );
        }
        assert_eq!(
            mixer.open_channel(9999, 48_000, 2, 16, 1.0, 1.0, false, String::new()),
            Some(ServerEvent::Finished(9999))
        );
        assert_eq!(mixer.status().active_channels, MAX_ACTIVE_CHANNELS);
    }

    #[test]
    fn paused_channel_outputs_silence_and_holds_chunks() {
        let mut mixer = AudioMixer::new(48_000);
        mixer.open_channel(2, 48_000, 2, 16, 1.0, 1.0, true, "paused".to_string());
        let data = pcm16_stereo(&[(16384, 16384); 4]);
        mixer.push_pcm(2, &data);
        mixer.mark_eof(2);

        let mut buf = vec![0.0f32; 8];
        let events = mixer.render(&mut buf);
        assert!(events.is_empty());
        assert!(buf.iter().all(|&s| s == 0.0));

        mixer.set_pause(2, false);
        let events2 = mixer.render(&mut buf);
        assert!(events2.contains(&ServerEvent::Finished(2)));
        assert!((buf[0] - 0.5).abs() < 0.001);
    }

    #[test]
    fn mixes_multiple_channels_concurrently() {
        let mut mixer = AudioMixer::new(48_000);
        mixer.open_channel(1, 48_000, 2, 16, 1.0, 1.0, false, "a".to_string());
        mixer.open_channel(2, 48_000, 2, 16, 1.0, 1.0, false, "b".to_string());
        mixer.push_pcm(1, &pcm16_stereo(&[(8192, 0); 2]));
        mixer.push_pcm(2, &pcm16_stereo(&[(0, 8192); 2]));

        let mut buf = vec![0.0f32; 4];
        let _ = mixer.render(&mut buf);
        assert!((buf[0] - 0.25).abs() < 0.001);
        assert!((buf[1] - 0.25).abs() < 0.001);
    }
}
