use thiserror::Error;

/// Maximum payload length for a single IPC frame (8 MiB).
pub const MAX_FRAME_LEN: usize = 8 * 1024 * 1024;

/// Header size: 4-byte little-endian payload length + 1-byte frame kind.
const HEADER_LEN: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Json = 0x01,
    TerminalBytes = 0x02,
}

impl TryFrom<u8> for FrameKind {
    type Error = ProtoError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::Json),
            0x02 => Ok(Self::TerminalBytes),
            other => Err(ProtoError::UnknownFrameKind(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// Control-plane UTF-8 JSON payload (`0x01`).
    Json(Vec<u8>),
    /// Raw terminal byte stream (`0x02`), avoiding JSON escaping/UTF-8 loss.
    TerminalBytes {
        session_id: String,
        seq: u64,
        data: Vec<u8>,
    },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    #[error("frame payload exceeds max size ({0} > {MAX_FRAME_LEN})")]
    FrameTooLarge(usize),
    #[error("unknown frame kind: 0x{0:02x}")]
    UnknownFrameKind(u8),
    #[error("incomplete frame")]
    Incomplete,
    #[error("session id too long ({0} bytes)")]
    SessionIdTooLong(usize),
    #[error("malformed terminal frame payload")]
    MalformedTerminalFrame,
    #[error("invalid utf-8 in session id: {0}")]
    InvalidSessionId(#[from] std::str::Utf8Error),
}

/// Encode a hybrid IPC frame as `[payload_len: u32 LE][frame_type: u8][payload]`.
pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>, ProtoError> {
    let (kind, payload): (FrameKind, Vec<u8>) = match frame {
        Frame::Json(bytes) => {
            if bytes.len() > MAX_FRAME_LEN {
                return Err(ProtoError::FrameTooLarge(bytes.len()));
            }
            (FrameKind::Json, bytes.clone())
        }
        Frame::TerminalBytes {
            session_id,
            seq,
            data,
        } => {
            let sid_bytes = session_id.as_bytes();
            let sid_len = u16::try_from(sid_bytes.len())
                .map_err(|_| ProtoError::SessionIdTooLong(sid_bytes.len()))?;
            let payload_len = 2usize + sid_bytes.len() + 8usize + data.len();
            if payload_len > MAX_FRAME_LEN {
                return Err(ProtoError::FrameTooLarge(payload_len));
            }
            let mut buf = Vec::with_capacity(payload_len);
            buf.extend_from_slice(&sid_len.to_le_bytes());
            buf.extend_from_slice(sid_bytes);
            buf.extend_from_slice(&seq.to_le_bytes());
            buf.extend_from_slice(data);
            (FrameKind::TerminalBytes, buf)
        }
    };

    let len = u32::try_from(payload.len()).map_err(|_| ProtoError::FrameTooLarge(payload.len()))?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.push(kind as u8);
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode one hybrid IPC frame from `buf`, returning `(frame, bytes_consumed)`.
pub fn decode_frame(buf: &[u8]) -> Result<(Frame, usize), ProtoError> {
    if buf.len() < HEADER_LEN {
        return Err(ProtoError::Incomplete);
    }

    let len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len > MAX_FRAME_LEN {
        return Err(ProtoError::FrameTooLarge(len));
    }

    let kind = FrameKind::try_from(buf[4])?;
    let total = HEADER_LEN + len;
    if buf.len() < total {
        return Err(ProtoError::Incomplete);
    }

    let payload = &buf[HEADER_LEN..total];
    let frame = match kind {
        FrameKind::Json => Frame::Json(payload.to_vec()),
        FrameKind::TerminalBytes => {
            if payload.len() < 10 {
                return Err(ProtoError::MalformedTerminalFrame);
            }
            let sid_len = u16::from_le_bytes([payload[0], payload[1]]) as usize;
            if payload.len() < 2 + sid_len + 8 {
                return Err(ProtoError::MalformedTerminalFrame);
            }
            let sid_end = 2 + sid_len;
            let session_id = std::str::from_utf8(&payload[2..sid_end])?.to_owned();
            let seq_bytes: [u8; 8] = payload[sid_end..sid_end + 8]
                .try_into()
                .map_err(|_| ProtoError::MalformedTerminalFrame)?;
            let seq = u64::from_le_bytes(seq_bytes);
            let data = payload[sid_end + 8..].to_vec();
            Frame::TerminalBytes {
                session_id,
                seq,
                data,
            }
        }
    };

    Ok((frame, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_json_frame() {
        let frame = Frame::Json(br#"{"id":"1","method":"AppInfo"}"#.to_vec());
        let encoded = encode_frame(&frame).unwrap();
        let (decoded, consumed) = decode_frame(&encoded).unwrap();
        assert_eq!(consumed, encoded.len());
        assert_eq!(decoded, frame);
    }

    #[test]
    fn roundtrip_terminal_bytes_preserves_arbitrary_binary() {
        let raw = vec![0x1b, b'[', b'3', b'1', b'm', 0xff, 0xfe, 0x00, b'A'];
        let frame = Frame::TerminalBytes {
            session_id: "sess-1".to_string(),
            seq: 42,
            data: raw,
        };
        let encoded = encode_frame(&frame).unwrap();
        let (decoded, consumed) = decode_frame(&encoded).unwrap();
        assert_eq!(consumed, encoded.len());
        assert_eq!(decoded, frame);
    }

    #[test]
    fn rejects_oversized_frame() {
        let header = ((MAX_FRAME_LEN as u32) + 1).to_le_bytes();
        let mut raw = Vec::new();
        raw.extend_from_slice(&header);
        raw.push(FrameKind::Json as u8);
        assert_eq!(
            decode_frame(&raw),
            Err(ProtoError::FrameTooLarge(MAX_FRAME_LEN + 1))
        );
    }

    #[test]
    fn returns_incomplete_when_truncated() {
        let frame = Frame::Json(b"{}".to_vec());
        let encoded = encode_frame(&frame).unwrap();
        assert_eq!(
            decode_frame(&encoded[..encoded.len() - 1]),
            Err(ProtoError::Incomplete)
        );
    }
}
