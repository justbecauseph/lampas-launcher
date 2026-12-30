use std::io::{self, Read, Write};

pub const OP_AUTH: u8 = 0x01;
pub const OP_OPEN: u8 = 0x02;
pub const OP_PCM: u8 = 0x03;
pub const OP_GAIN: u8 = 0x04;
pub const OP_PAUSE: u8 = 0x05;
pub const OP_STOP: u8 = 0x06;
pub const OP_PITCH: u8 = 0x07;
pub const OP_EOF: u8 = 0x08;

pub const RESP_AUTH_OK: u8 = 0x80;
pub const RESP_FINISHED: u8 = 0x81;
pub const RESP_CONSUMED: u8 = 0x82;

pub const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum ClientFrame {
    Auth {
        token: Vec<u8>,
    },
    Open {
        channel_id: u32,
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u16,
        gain: f32,
        pitch: f32,
        paused: bool,
        label: String,
    },
    Pcm {
        channel_id: u32,
        data: Vec<u8>,
    },
    Gain {
        channel_id: u32,
        gain: f32,
    },
    Pause {
        channel_id: u32,
        paused: bool,
    },
    Stop {
        channel_id: u32,
    },
    Pitch {
        channel_id: u32,
        pitch: f32,
    },
    Eof {
        channel_id: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerEvent {
    AuthOk,
    Finished(u32),
    Consumed(u32),
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<ClientFrame>> {
    let mut header = [0u8; 9];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }

    let op = header[0];
    let channel_id = u32::from_le_bytes([header[1], header[2], header[3], header[4]]);
    let payload_len = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if payload_len > MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame payload {payload_len} exceeds limit {MAX_PAYLOAD_BYTES}"),
        ));
    }

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload)?;
    }

    let frame = match op {
        OP_AUTH => ClientFrame::Auth { token: payload },
        OP_OPEN => {
            if payload.len() < 19 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "OP_OPEN payload too short",
                ));
            }
            let sample_rate = u32::from_le_bytes(payload[0..4].try_into().unwrap());
            let channels = u16::from_le_bytes(payload[4..6].try_into().unwrap());
            let bits_per_sample = u16::from_le_bytes(payload[6..8].try_into().unwrap());
            let gain = f32::from_le_bytes(payload[8..12].try_into().unwrap());
            let pitch = f32::from_le_bytes(payload[12..16].try_into().unwrap());
            let paused = payload[16] != 0;
            let label_len = u16::from_le_bytes(payload[17..19].try_into().unwrap()) as usize;
            if payload.len() < 19 + label_len {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "OP_OPEN label truncated",
                ));
            }
            let label = String::from_utf8_lossy(&payload[19..19 + label_len]).into_owned();
            ClientFrame::Open {
                channel_id,
                sample_rate,
                channels,
                bits_per_sample,
                gain,
                pitch,
                paused,
                label,
            }
        }
        OP_PCM => ClientFrame::Pcm {
            channel_id,
            data: payload,
        },
        OP_GAIN => {
            if payload.len() != 4 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "OP_GAIN payload must be 4 bytes",
                ));
            }
            let gain = f32::from_le_bytes(payload[0..4].try_into().unwrap());
            ClientFrame::Gain { channel_id, gain }
        }
        OP_PAUSE => {
            if payload.len() != 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "OP_PAUSE payload must be 1 byte",
                ));
            }
            ClientFrame::Pause {
                channel_id,
                paused: payload[0] != 0,
            }
        }
        OP_STOP => ClientFrame::Stop { channel_id },
        OP_PITCH => {
            if payload.len() != 4 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "OP_PITCH payload must be 4 bytes",
                ));
            }
            let pitch = f32::from_le_bytes(payload[0..4].try_into().unwrap());
            ClientFrame::Pitch { channel_id, pitch }
        }
        OP_EOF => ClientFrame::Eof { channel_id },
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown opcode 0x{other:02x}"),
            ));
        }
    };

    Ok(Some(frame))
}

pub fn write_event<W: Write>(writer: &mut W, event: ServerEvent) -> io::Result<()> {
    let (op, channel_id) = match event {
        ServerEvent::AuthOk => (RESP_AUTH_OK, 0u32),
        ServerEvent::Finished(id) => (RESP_FINISHED, id),
        ServerEvent::Consumed(id) => (RESP_CONSUMED, id),
    };
    let mut buf = [0u8; 5];
    buf[0] = op;
    buf[1..5].copy_from_slice(&channel_id.to_le_bytes());
    writer.write_all(&buf)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn encode_frame(op: u8, channel_id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(9 + payload.len());
        out.push(op);
        out.extend_from_slice(&channel_id.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn roundtrips_open_and_gain_frames() {
        let mut open_payload = Vec::new();
        open_payload.extend_from_slice(&44100u32.to_le_bytes());
        open_payload.extend_from_slice(&2u16.to_le_bytes());
        open_payload.extend_from_slice(&16u16.to_le_bytes());
        open_payload.extend_from_slice(&0.75f32.to_le_bytes());
        open_payload.extend_from_slice(&1.0f32.to_le_bytes());
        open_payload.push(0);
        let label = b"minecraft:music/game/sweden";
        open_payload.extend_from_slice(&(label.len() as u16).to_le_bytes());
        open_payload.extend_from_slice(label);

        let mut bytes = encode_frame(OP_OPEN, 7, &open_payload);
        bytes.extend_from_slice(&encode_frame(OP_GAIN, 7, &0.5f32.to_le_bytes()));
        bytes.extend_from_slice(&encode_frame(OP_EOF, 7, &[]));

        let mut cursor = Cursor::new(bytes);
        assert_eq!(
            read_frame(&mut cursor).unwrap(),
            Some(ClientFrame::Open {
                channel_id: 7,
                sample_rate: 44100,
                channels: 2,
                bits_per_sample: 16,
                gain: 0.75,
                pitch: 1.0,
                paused: false,
                label: "minecraft:music/game/sweden".to_string(),
            })
        );
        assert_eq!(
            read_frame(&mut cursor).unwrap(),
            Some(ClientFrame::Gain {
                channel_id: 7,
                gain: 0.5
            })
        );
        assert_eq!(
            read_frame(&mut cursor).unwrap(),
            Some(ClientFrame::Eof { channel_id: 7 })
        );
        assert_eq!(read_frame(&mut cursor).unwrap(), None);
    }

    #[test]
    fn constant_time_eq_checks_length_and_contents() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }
}
