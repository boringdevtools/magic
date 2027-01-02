//! Frames between this computer and the relay (`relay/relay.js`), inside TLS: a type byte, the
//! stream (u32, big endian), the length of the payload (u32), the payload.
//!
//! The first frame is `HELLO` with a JSON object (version, token, name, run); the relay answers
//! `HELLO` or `REFUSED` with one word. Then it opens a stream per connection of a visitor. What
//! goes through a stream is the visitor's own TLS. Each side sends at most `WINDOW` bytes ahead
//! of what the other gave back with `CREDIT`.

use tokio::io::{AsyncRead, AsyncReadExt};

pub const VERSION: u32 = 1;
pub const WINDOW: usize = 512 * 1024;
pub const CHUNK: usize = 16 * 1024;
const MAX_FRAME: usize = 64 * 1024;

pub const OPEN: u8 = 1;
pub const DATA: u8 = 2;
pub const END: u8 = 3;
pub const RESET: u8 = 4;
pub const CREDIT: u8 = 5;
pub const PING: u8 = 6;
pub const HELLO: u8 = 8;
// 7 = PONG and 9 = REFUSED only come from the relay and need no name here.

pub struct Frame {
    pub kind: u8,
    pub id: u32,
    pub payload: Vec<u8>,
}

pub async fn read(from: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Frame> {
    let mut head = [0u8; 9];
    from.read_exact(&mut head).await?;
    let word = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let size = word(5) as usize;
    if size > MAX_FRAME {
        return Err(std::io::Error::other("the relay speaks another language"));
    }
    let mut payload = vec![0; size];
    from.read_exact(&mut payload).await?;
    Ok(Frame {
        kind: head[0],
        id: word(1),
        payload,
    })
}

pub fn frame(kind: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + payload.len());
    out.push(kind);
    out.extend(id.to_be_bytes());
    out.extend((payload.len() as u32).to_be_bytes());
    out.extend(payload);
    out
}

pub fn credit(id: u32, bytes: usize) -> Vec<u8> {
    frame(CREDIT, id, &(bytes as u32).to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block<T>(f: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn frames_round_trip() {
        block(async {
            let bytes = [frame(DATA, u32::MAX, b"abc"), credit(7, 70_000)].concat();
            let mut from = bytes.as_slice();
            let a = read(&mut from).await.unwrap();
            assert_eq!(
                (a.kind, a.id, a.payload.as_slice()),
                (DATA, u32::MAX, &b"abc"[..])
            );
            let b = read(&mut from).await.unwrap();
            assert_eq!(
                (b.kind, b.id, b.payload),
                (CREDIT, 7, vec![0, 1, 0x11, 0x70])
            );
            assert!(read(&mut from).await.is_err());
        });
    }

    #[test]
    fn a_huge_frame_is_refused_before_it_is_read() {
        block(async {
            let head = [2, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff];
            assert!(read(&mut head.as_slice()).await.is_err());
        });
    }
}
