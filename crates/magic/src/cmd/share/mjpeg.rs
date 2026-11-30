//! JPEG stream splitting, frame hub and MJPEG/HTTP framing.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// A published frame with its sequence number.
pub type Frame = (u64, Arc<Vec<u8>>);
pub const BOUNDARY: &str = "magicframe";
const MAX_FRAME: usize = 64 << 20;

/// Splits a byte stream of concatenated JPEGs (SOI `FFD8` .. EOI `FFD9`).
/// Bytes outside a frame are discarded.
#[derive(Default)]
pub struct JpegSplitter {
    buf: Vec<u8>,
    in_frame: bool,
    scan: usize,
}

impl JpegSplitter {
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if !self.in_frame {
                match find(&self.buf, 0, [0xFF, 0xD8]) {
                    Some(i) => {
                        self.buf.drain(..i);
                        self.in_frame = true;
                        self.scan = 2;
                    }
                    None => {
                        // keep a trailing 0xFF that may start a marker
                        let keep = usize::from(self.buf.last() == Some(&0xFF));
                        let n = self.buf.len() - keep;
                        self.buf.drain(..n);
                        return out;
                    }
                }
            }
            match find(&self.buf, self.scan, [0xFF, 0xD9]) {
                Some(i) => {
                    let rest = self.buf.split_off(i + 2);
                    out.push(std::mem::replace(&mut self.buf, rest));
                    self.in_frame = false;
                }
                None => {
                    self.scan = self.buf.len().saturating_sub(1).max(2);
                    if self.buf.len() > MAX_FRAME {
                        self.buf.clear();
                        self.in_frame = false;
                    }
                    return out;
                }
            }
        }
    }
}

fn find(h: &[u8], from: usize, n: [u8; 2]) -> Option<usize> {
    h.get(from..)?
        .windows(2)
        .position(|w| w == n)
        .map(|p| p + from)
}

/// Latest-frame broadcast: producers publish, viewers wait for a newer sequence.
#[derive(Default)]
pub struct Hub {
    state: Mutex<HubState>,
    cv: Condvar,
}

#[derive(Default)]
struct HubState {
    seq: u64,
    frame: Option<Arc<Vec<u8>>>,
    closed: bool,
}

impl Hub {
    pub fn publish(&self, frame: Vec<u8>) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.seq += 1;
        s.frame = Some(Arc::new(frame));
        self.cv.notify_all();
    }

    pub fn close(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.cv.notify_all();
    }

    pub fn latest(&self) -> Option<Arc<Vec<u8>>> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frame
            .clone()
    }

    /// Wait for a frame newer than `seq`. `Err(())` when closed, `Ok(None)` on timeout.
    #[allow(clippy::result_unit_err)]
    pub fn wait_newer(&self, seq: u64, timeout: Duration) -> Result<Option<Frame>, ()> {
        let g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _) = self
            .cv
            .wait_timeout_while(g, timeout, |s| s.seq <= seq && !s.closed)
            .unwrap_or_else(|e| e.into_inner());
        if s.closed {
            return Err(());
        }
        Ok(s.frame.clone().filter(|_| s.seq > seq).map(|f| (s.seq, f)))
    }
}

pub fn stream_header() -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary={BOUNDARY}\r\n\
         Cache-Control: no-store\r\nPragma: no-cache\r\nConnection: close\r\n\r\n"
    )
}

pub fn part_header(len: usize) -> String {
    format!("--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {len}\r\n\r\n")
}

pub fn response(status: &str, ctype: &str, body: &[u8]) -> Vec<u8> {
    let mut r = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    r.extend_from_slice(body);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpg(fill: u8) -> Vec<u8> {
        vec![0xFF, 0xD8, fill, 0xFF, 0x00, fill, 0xFF, 0xD9]
    }

    #[test]
    fn splits_concatenated_and_chunked() {
        let mut stream = b"junk".to_vec();
        stream.extend(jpg(1));
        stream.extend(jpg(2));
        stream.extend(b"tail");
        stream.extend(jpg(3));
        for chunk in [1, 3, 7, 100] {
            let mut s = JpegSplitter::default();
            let frames: Vec<_> = stream.chunks(chunk).flat_map(|c| s.push(c)).collect();
            assert_eq!(frames, vec![jpg(1), jpg(2), jpg(3)], "chunk {chunk}");
        }
    }

    #[test]
    fn hub_waits_and_closes() {
        let hub = Hub::default();
        assert_eq!(hub.wait_newer(0, Duration::from_millis(1)), Ok(None));
        hub.publish(vec![1]);
        let (seq, f) = hub.wait_newer(0, Duration::ZERO).unwrap().unwrap();
        assert_eq!((seq, f.as_slice()), (1, &[1u8][..]));
        assert_eq!(hub.wait_newer(1, Duration::from_millis(1)), Ok(None));
        hub.close();
        assert_eq!(hub.wait_newer(1, Duration::from_secs(5)), Err(()));
    }

    #[test]
    fn framing() {
        assert!(stream_header().contains("multipart/x-mixed-replace; boundary=magicframe"));
        assert_eq!(
            part_header(42),
            "--magicframe\r\nContent-Type: image/jpeg\r\nContent-Length: 42\r\n\r\n"
        );
        let r = response("404 Not Found", "text/plain", b"no");
        assert!(r.starts_with(b"HTTP/1.1 404 Not Found\r\n"));
        assert!(r.ends_with(
            b"Content-Length: 2\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nno"
        ));
    }
}
