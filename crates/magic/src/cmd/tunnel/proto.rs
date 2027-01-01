//! Frames between this computer and the relay (`relay/worker.js`), one per binary WebSocket
//! message: a type byte, the stream (u32, big endian), then the payload.
//!
//! The relay opens a stream per request of a visitor. Bodies go in `Data` frames in both
//! directions, at most `WINDOW` bytes ahead of what the other side gave back with `Credit`.
//! After a `Head` with status 101 the stream is a WebSocket: `Text`, `Binary`, `Close`.

use serde::{Deserialize, Serialize};

pub const WINDOW: usize = 1 << 20;
pub const CHUNK: usize = 1 << 16;
pub const MAX_MESSAGE: usize = 1 << 20;

/// What a visitor asked for.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Open {
    pub method: String,
    /// Path and query.
    pub path: String,
    /// The visitor's address, from Cloudflare.
    pub ip: String,
    pub headers: Vec<(String, String)>,
    pub ws: bool,
    pub body: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Head {
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Closed {
    pub code: u16,
    pub reason: String,
}

#[derive(Debug, PartialEq)]
pub enum In {
    Open(Box<Open>),
    Data(Vec<u8>),
    End,
    Reset,
    Credit(u32),
    Text(String),
    Binary(Vec<u8>),
    Close(Closed),
}

/// `None` for anything that is no frame of this version.
pub fn decode(b: &[u8]) -> Option<(u32, In)> {
    let (head, payload) = b.split_at_checked(5)?;
    let id = u32::from_be_bytes(head[1..].try_into().ok()?);
    let frame = match head[0] {
        1 => In::Open(serde_json::from_slice(payload).ok()?),
        2 => In::Data(payload.to_vec()),
        3 => In::End,
        4 => In::Reset,
        5 => In::Credit(u32::from_be_bytes(payload.try_into().ok()?)),
        6 => In::Text(String::from_utf8(payload.to_vec()).ok()?),
        7 => In::Binary(payload.to_vec()),
        8 => In::Close(serde_json::from_slice(payload).ok()?),
        _ => return None,
    };
    Some((id, frame))
}

fn frame(kind: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind);
    out.extend(id.to_be_bytes());
    out.extend(payload);
    out
}

pub fn head(id: u32, head: &Head) -> Vec<u8> {
    frame(1, id, &serde_json::to_vec(head).unwrap_or_default())
}
pub fn data(id: u32, bytes: &[u8]) -> Vec<u8> {
    frame(2, id, bytes)
}
pub fn end(id: u32) -> Vec<u8> {
    frame(3, id, &[])
}
pub fn reset(id: u32) -> Vec<u8> {
    frame(4, id, &[])
}
pub fn credit(id: u32, bytes: usize) -> Vec<u8> {
    frame(5, id, &(bytes as u32).to_be_bytes())
}
pub fn text(id: u32, text: &str) -> Vec<u8> {
    frame(6, id, text.as_bytes())
}
pub fn binary(id: u32, bytes: &[u8]) -> Vec<u8> {
    frame(7, id, bytes)
}
pub fn close(id: u32, code: u16, reason: &str) -> Vec<u8> {
    let closed = Closed {
        code,
        reason: reason.into(),
    };
    frame(8, id, &serde_json::to_vec(&closed).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        assert_eq!(
            decode(&data(7, b"abc")),
            Some((7, In::Data(b"abc".to_vec())))
        );
        assert_eq!(
            decode(&credit(u32::MAX, 70_000)),
            Some((u32::MAX, In::Credit(70_000)))
        );
        assert_eq!(decode(&end(1)), Some((1, In::End)));
        assert_eq!(decode(&reset(1)), Some((1, In::Reset)));
        assert_eq!(decode(&text(1, "ä")), Some((1, In::Text("ä".into()))));
        assert_eq!(
            decode(&close(1, 1000, "bye")),
            Some((
                1,
                In::Close(Closed {
                    code: 1000,
                    reason: "bye".into()
                })
            ))
        );
    }

    #[test]
    fn nonsense_is_no_frame() {
        for b in [
            &b""[..],
            b"\x02\0\0",
            b"\x09\0\0\0\x01",
            b"\x01\0\0\0\x01{}",
            b"\x05\0\0\0\x01\x01",
            b"\x06\0\0\0\x01\xff",
        ] {
            assert_eq!(decode(b), None, "{b:?}");
        }
    }
}
