//! HTTP/1.1 request head, body reader, answers (D7, D8).

use std::io::{self, BufRead, Read, Write};

const HEAD_MAX: usize = 16 * 1024;
const HEADERS_MAX: usize = 64;
/// Chunk size line, without CRLF.
const SIZE_LINE_MAX: usize = 256;
const TRAILERS_MAX: usize = 8 * 1024;

#[derive(Debug)]
pub struct HttpError {
    pub status: u16,
    pub msg: &'static str,
}

#[derive(Debug)]
pub enum Error {
    Http(HttpError),
    Io(#[allow(dead_code)] io::Error), // the cause is read in tests
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

fn http(status: u16, msg: &'static str) -> Error {
    Error::Http(HttpError { status, msg })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    None,
    Length(u64),
    Chunked,
}

/// No `Debug`: it holds the key.
pub struct Head {
    pub method: String,
    /// Without `?query`.
    pub path: String,
    pub key: Option<String>,
    pub content_type: Option<String>,
    pub body: BodyKind,
    pub expect_continue: bool,
}

/// Reads up to and including the empty line, and not one byte more.
pub fn read_head(reader: &mut impl BufRead) -> Result<Head, Error> {
    let mut head = Vec::new();
    loop {
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if buf.is_empty() {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        let old = head.len();
        let take = buf.len().min(HEAD_MAX - old);
        head.extend_from_slice(&buf[..take]);
        // The end may have started in an earlier read.
        let from = old.saturating_sub(3);
        if let Some(i) = head[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = from + i + 4;
            reader.consume(end - old);
            head.truncate(end);
            return parse_head(&head);
        }
        reader.consume(take);
        if head.len() >= HEAD_MAX {
            return Err(http(431, "headers too large"));
        }
    }
}

fn parse_head(raw: &[u8]) -> Result<Head, Error> {
    let bad = |msg| http(400, msg);
    // `httparse` also takes a bare LF.
    let bare_lf = |(i, &b): (usize, &u8)| b == b'\n' && (i == 0 || raw[i - 1] != b'\r');
    if raw.iter().enumerate().any(bare_lf) {
        return Err(bad("bare line feed"));
    }
    let mut headers = [httparse::EMPTY_HEADER; HEADERS_MAX];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(raw) {
        Ok(httparse::Status::Complete(n)) if n == raw.len() => {}
        Err(httparse::Error::TooManyHeaders) => return Err(http(431, "too many headers")),
        _ => return Err(bad("bad request")),
    }
    let (Some(method), Some(target), Some(version)) =
        (request.method, request.path, request.version)
    else {
        return Err(bad("bad request"));
    };

    let (mut key, mut content_type, mut length) = (None, None, None);
    let (mut chunked, mut expect_continue) = (false, false);
    for header in request.headers.iter() {
        let name = header.name;
        let text = || std::str::from_utf8(header.value).map_err(|_| bad("bad header value"));
        if name.eq_ignore_ascii_case("content-length") {
            if length.replace(parse_length(header.value)?).is_some() {
                return Err(bad("two Content-Length"));
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !header.value.eq_ignore_ascii_case(b"chunked") {
                return Err(bad("bad Transfer-Encoding"));
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("x-drop-key") {
            if key.replace(text()?.to_string()).is_some() {
                return Err(bad("two X-Drop-Key"));
            }
        } else if name.eq_ignore_ascii_case("content-type") {
            if content_type.replace(text()?.to_string()).is_some() {
                return Err(bad("two Content-Type"));
            }
        } else if name.eq_ignore_ascii_case("expect") {
            expect_continue |= header.value.eq_ignore_ascii_case(b"100-continue");
        }
    }

    let body = match (chunked, length) {
        (true, Some(_)) => return Err(bad("Content-Length with Transfer-Encoding")),
        (true, None) if version == 0 => return Err(bad("Transfer-Encoding with HTTP/1.0")),
        (true, None) => BodyKind::Chunked,
        (false, Some(n)) => BodyKind::Length(n),
        (false, None) => BodyKind::None,
    };
    Ok(Head {
        method: method.to_string(),
        path: target.split('?').next().unwrap_or_default().to_string(),
        key,
        content_type,
        body,
        // HTTP/1.0 has no interim answers.
        expect_continue: expect_continue && version == 1,
    })
}

fn parse_length(value: &[u8]) -> Result<u64, Error> {
    let bad = || http(400, "bad Content-Length");
    if value.is_empty() {
        return Err(bad());
    }
    value.iter().try_fold(0u64, |n, &b| {
        if !b.is_ascii_digit() {
            return Err(bad());
        }
        n.checked_mul(10)
            .and_then(|n| n.checked_add(u64::from(b - b'0')))
            .ok_or_else(bad)
    })
}

#[derive(Debug)]
struct TooLarge;

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("body too large")
    }
}

impl std::error::Error for TooLarge {}

/// True when a `Body` read failed on the size limit (answer 413).
pub fn too_large(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<TooLarge>())
}

fn framing(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn cut() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "body cut")
}

enum State {
    /// Bytes left.
    Length(u64),
    /// Next comes a chunk size line.
    Size,
    /// Bytes left in the chunk.
    Data(u64),
    /// Next comes the CRLF after a chunk.
    DataEnd,
    Done,
    Failed,
}

/// The request body. It ends (`Ok(0)`) only when the body is complete and
/// never takes a byte after it.
pub struct Body<R> {
    reader: R,
    state: State,
    /// Data bytes the next chunks may still have.
    room: u64,
}

impl<R: BufRead> Body<R> {
    pub fn new(reader: R, kind: BodyKind, max: u64) -> Result<Self, Error> {
        let state = match kind {
            BodyKind::None => State::Done,
            BodyKind::Length(n) if n > max => return Err(http(413, "body too large")),
            BodyKind::Length(n) => State::Length(n),
            BodyKind::Chunked => State::Size,
        };
        Ok(Body {
            reader,
            state,
            room: max,
        })
    }

    fn step(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.state {
                State::Done | State::Length(0) => return Ok(0),
                State::Failed => return Err(framing("body already failed")),
                State::Length(left) => {
                    let n = self.take(out, left)?;
                    self.state = State::Length(left - n as u64);
                    return Ok(n);
                }
                State::Data(left) => {
                    let n = self.take(out, left)?;
                    let left = left - n as u64;
                    self.state = if left == 0 {
                        State::DataEnd
                    } else {
                        State::Data(left)
                    };
                    return Ok(n);
                }
                State::DataEnd => {
                    self.line(0)?;
                    self.state = State::Size;
                }
                State::Size => {
                    let size = chunk_size(&self.line(SIZE_LINE_MAX)?)?;
                    if size == 0 {
                        self.trailers()?;
                        self.state = State::Done;
                    } else {
                        self.room = self
                            .room
                            .checked_sub(size)
                            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, TooLarge))?;
                        self.state = State::Data(size);
                    }
                }
            }
        }
    }

    /// Copies at most `left` data bytes. `out` is not empty.
    fn take(&mut self, out: &mut [u8], left: u64) -> io::Result<usize> {
        let buf = self.reader.fill_buf()?;
        if buf.is_empty() {
            return Err(cut());
        }
        let left = usize::try_from(left).unwrap_or(usize::MAX);
        let n = buf.len().min(out.len()).min(left);
        out[..n].copy_from_slice(&buf[..n]);
        self.reader.consume(n);
        Ok(n)
    }

    /// One CRLF line of at most `max` bytes, without the CRLF.
    fn line(&mut self, max: usize) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let buf = match self.reader.fill_buf() {
                Ok(buf) => buf,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if buf.is_empty() {
                return Err(cut());
            }
            let end = buf.iter().position(|&b| b == b'\n');
            let n = end.map_or(buf.len(), |i| i + 1);
            if n > max + 2 - line.len() {
                return Err(framing("chunk line too long"));
            }
            line.extend_from_slice(&buf[..n]);
            self.reader.consume(n);
            if end.is_some() {
                break;
            }
        }
        if !line.ends_with(b"\r\n") {
            return Err(framing("bare line feed"));
        }
        line.truncate(line.len() - 2);
        if line.len() > max || line.contains(&b'\r') {
            return Err(framing("bad chunk line"));
        }
        Ok(line)
    }

    /// Read and dropped, up to the empty line.
    fn trailers(&mut self) -> io::Result<()> {
        let mut room = TRAILERS_MAX;
        loop {
            // The last empty line is free.
            let line = self.line(room.saturating_sub(2))?;
            if line.is_empty() {
                return Ok(());
            }
            room = room.saturating_sub(line.len() + 2);
        }
    }
}

fn chunk_size(line: &[u8]) -> io::Result<u64> {
    let hex = line.split(|&b| b == b';').next().unwrap_or_default();
    if hex.is_empty() || hex.len() > 16 {
        return Err(framing("bad chunk size"));
    }
    hex.iter().try_fold(0u64, |n, &b| {
        let digit = char::from(b)
            .to_digit(16)
            .ok_or_else(|| framing("bad chunk size"))?;
        // At most 16 digits: fits.
        Ok(n << 4 | u64::from(digit))
    })
}

impl<R: BufRead> Read for Body<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let result = self.step(out);
        if let Err(e) = &result
            && e.kind() != io::ErrorKind::Interrupted
        {
            self.state = State::Failed;
        }
        result
    }
}

/// Writes one whole answer. The connection closes after it.
pub fn write_answer(
    writer: &mut impl Write,
    status: u16,
    content_type: &str,
    extra: &[(&str, String)],
    body: &[u8],
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        507 => "Insufficient Storage",
        _ => "Unknown",
    };
    let mut answer = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
        body.len()
    );
    for (name, value) in extra {
        answer.push_str(&format!("{name}: {value}\r\n"));
    }
    answer.push_str("\r\n");
    let mut answer = answer.into_bytes();
    answer.extend_from_slice(body);
    writer.write_all(&answer)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    /// Gives the pieces one per read.
    struct Pieces(Vec<Vec<u8>>);

    impl Read for Pieces {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            while self.0.first().is_some_and(Vec::is_empty) {
                self.0.remove(0);
            }
            let Some(first) = self.0.first_mut() else {
                return Ok(0);
            };
            let n = first.len().min(out.len());
            out[..n].copy_from_slice(&first[..n]);
            first.drain(..n);
            Ok(n)
        }
    }

    fn split(data: &[u8], at: usize) -> BufReader<Pieces> {
        BufReader::new(Pieces(vec![data[..at].to_vec(), data[at..].to_vec()]))
    }

    fn head(raw: &str) -> Result<Head, Error> {
        read_head(&mut raw.as_bytes())
    }

    fn status<T>(result: Result<T, Error>) -> u16 {
        match result {
            Err(Error::Http(e)) => e.status,
            Err(Error::Io(e)) => panic!("io error: {e}"),
            Ok(_) => panic!("accepted"),
        }
    }

    fn post(headers: &str) -> String {
        format!("POST /drop HTTP/1.1\r\n{headers}\r\n")
    }

    #[test]
    fn head_fields() {
        let h = head(
            "POST /drop?x=1?y HTTP/1.1\r\nx-DROP-key: abc\r\ncontent-TYPE: text/plain\r\n\
             CONTENT-length: 12\r\nexpect: 100-Continue\r\n\r\n",
        )
        .ok()
        .unwrap();
        assert_eq!(h.method, "POST");
        assert_eq!(h.path, "/drop");
        assert_eq!(h.key.as_deref(), Some("abc"));
        assert_eq!(h.content_type.as_deref(), Some("text/plain"));
        assert!(h.body == BodyKind::Length(12));
        assert!(h.expect_continue);
        let h = head("GET /ca.crt HTTP/1.0\r\n\r\n").ok().unwrap();
        assert!(h.body == BodyKind::None && !h.expect_continue && h.key.is_none());
        let h = head(&post("Transfer-Encoding: ChunKed\r\n")).ok().unwrap();
        assert!(h.body == BodyKind::Chunked);
        let h = head(&post("Content-Length: 18446744073709551615\r\n"));
        assert!(h.ok().unwrap().body == BodyKind::Length(u64::MAX));
    }

    #[test]
    fn head_rejections() {
        for headers in [
            "Content-Length: 1\r\nTransfer-Encoding: chunked\r\n",
            "Transfer-Encoding: chunked\r\nContent-Length: 1\r\n",
            "Content-Length: 1\r\nContent-Length: 1\r\n",
            "Content-Length: 1\r\ncontent-length: 2\r\n",
            "Content-Length: \r\n",
            "Content-Length: +1\r\n",
            "Content-Length: -1\r\n",
            "Content-Length: 1, 1\r\n",
            "Content-Length: 0x1\r\n",
            "Content-Length: 1 2\r\n",
            "Content-Length: \u{0661}\r\n",
            "Content-Length: 18446744073709551616\r\n",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n",
            "Transfer-Encoding: gzip\r\n",
            "Transfer-Encoding: gzip, chunked\r\n",
            "Transfer-Encoding: \r\n",
            "X-Drop-Key: a\r\nx-drop-key: a\r\n",
            "Content-Type: a\r\nContent-Type: a\r\n",
            "Content-Length : 1\r\n",
            "A: b\r\n folded\r\n",
            "A: b\nContent-Length: 1\r\n",
            "no colon\r\n",
        ] {
            assert_eq!(status(head(&post(headers))), 400, "{headers:?}");
        }
        let old = "POST / HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(status(head(old)), 400);
        for raw in [
            "\r\n\r\n",
            "POST /\r\n\r\n",
            "POST / HTTP/2.0\r\n\r\n",
            "GET / HTTP/1.1\n\nx\r\n\r\n",
        ] {
            assert_eq!(status(head(raw)), 400, "{raw:?}");
        }
        let raw = b"POST / HTTP/1.1\r\nX-Drop-Key: \xff\r\n\r\n";
        assert_eq!(status(read_head(&mut &raw[..])), 400);
    }

    #[test]
    fn head_limits() {
        let many = |n: usize| post(&"A: b\r\n".repeat(n));
        assert!(head(&many(64)).is_ok());
        assert_eq!(status(head(&many(65))), 431);
        let sized = |total: usize| {
            let base = post("A: \r\n").len();
            post(&format!("A: {}\r\n", "x".repeat(total - base)))
        };
        assert!(head(&sized(16 * 1024)).is_ok());
        assert_eq!(status(head(&sized(16 * 1024 + 1))), 431);
        assert_eq!(status(head(&"x".repeat(100_000))), 431);
    }

    #[test]
    fn head_cut() {
        let raw = post("A: b\r\n");
        for n in 0..raw.len() {
            match head(&raw[..n]) {
                Err(Error::Io(e)) => assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof),
                _ => panic!("cut at {n}"),
            }
        }
    }

    #[test]
    fn head_takes_no_body_byte() {
        let raw = format!("{}BODY\r\n\r\n", post("A: b\r\n"));
        for at in 0..=raw.len() {
            let mut r = split(raw.as_bytes(), at);
            assert!(read_head(&mut r).is_ok(), "split {at}");
            let mut rest = String::new();
            r.read_to_string(&mut rest).unwrap();
            assert_eq!(rest, "BODY\r\n\r\n", "split {at}");
        }
        let mut r = BufReader::with_capacity(1, raw.as_bytes());
        assert!(read_head(&mut r).is_ok());
        let mut rest = String::new();
        r.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "BODY\r\n\r\n");
    }

    /// Body bytes, and what is left in the reader after it.
    fn body<R: BufRead>(mut r: R, kind: BodyKind, max: u64) -> (io::Result<Vec<u8>>, Vec<u8>) {
        let mut out = Vec::new();
        let result = match Body::new(&mut r, kind, max) {
            Ok(mut b) => b.read_to_end(&mut out).map(|_| out),
            Err(e) => panic!("rejected: {e:?}"),
        };
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        (result, rest)
    }

    #[test]
    fn length_body() {
        let (got, rest) = body(&b"helloNEXT"[..], BodyKind::Length(5), 5);
        assert_eq!(got.unwrap(), b"hello");
        assert_eq!(rest, b"NEXT");
        let (got, rest) = body(&b"NEXT"[..], BodyKind::None, 0);
        assert_eq!(got.unwrap(), b"");
        assert_eq!(rest, b"NEXT");
        let (got, _) = body(&b"hell"[..], BodyKind::Length(5), 5);
        assert_eq!(got.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(status(Body::new(&b""[..], BodyKind::Length(6), 5)), 413);
    }

    const CHUNKED: &[u8] =
        b"5;a=\"b\"\r\nhello\r\nA\r\n, world!!!\r\n000\r\nT: 1\r\nU: 2\r\n\r\nNEXT";

    #[test]
    fn chunked_body_at_every_split() {
        for at in 0..=CHUNKED.len() {
            let (got, rest) = body(split(CHUNKED, at), BodyKind::Chunked, 15);
            assert_eq!(got.unwrap(), b"hello, world!!!", "split {at}");
            assert_eq!(rest, b"NEXT", "split {at}");
        }
        let tiny = BufReader::with_capacity(1, CHUNKED);
        assert_eq!(
            body(tiny, BodyKind::Chunked, 15).0.unwrap(),
            b"hello, world!!!"
        );
    }

    #[test]
    fn chunked_cut_anywhere() {
        for n in 0..CHUNKED.len() - 4 {
            let (got, _) = body(&CHUNKED[..n], BodyKind::Chunked, 100);
            let kind = got.unwrap_err().kind();
            assert_eq!(kind, io::ErrorKind::UnexpectedEof, "cut at {n}");
        }
    }

    #[test]
    fn chunked_limit() {
        assert!(body(CHUNKED, BodyKind::Chunked, 15).0.is_ok());
        let e = body(CHUNKED, BodyKind::Chunked, 14).0.unwrap_err();
        assert!(too_large(&e));
        let e = body(&b"ffffffffffffffff\r\n"[..], BodyKind::Chunked, 9).0;
        assert!(too_large(&e.unwrap_err()));
        let e = body(
            &b"1\r\na\r\nffffffffffffffff\r\n"[..],
            BodyKind::Chunked,
            u64::MAX,
        )
        .0;
        assert!(too_large(&e.unwrap_err()));
        assert!(!too_large(&io::Error::from(io::ErrorKind::InvalidData)));
    }

    #[test]
    fn chunked_bad_framing() {
        let long_ext = format!("1;{}\r\na\r\n0\r\n\r\n", "x".repeat(255));
        let long_trailers = format!("0\r\n{}\r\n", "T: 12345\r\n".repeat(900));
        let cases: [&str; 14] = [
            "\r\n",
            "g\r\n",
            "+1\r\na\r\n0\r\n\r\n",
            "1 \r\na\r\n0\r\n\r\n",
            "00000000000000001\r\na\r\n0\r\n\r\n",
            "1\na\r\n0\r\n\r\n",
            "1;a\rb\r\na\r\n0\r\n\r\n",
            "1\r\nab\r\n0\r\n\r\n",
            "1\r\na\n0\r\n\r\n",
            "1\r\na0\r\n\r\n",
            "0\r\n\n",
            "0\r\nT: 1\n\r\n",
            &long_ext,
            &long_trailers,
        ];
        for raw in cases {
            let (got, _) = body(raw.as_bytes(), BodyKind::Chunked, 100);
            let e = got.unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{raw:?}");
            assert!(!too_large(&e));
        }
        let ok = format!("1;{}\r\na\r\n0\r\n\r\n", "x".repeat(254));
        assert_eq!(body(ok.as_bytes(), BodyKind::Chunked, 1).0.unwrap(), b"a");
    }

    #[test]
    fn body_stays_failed() {
        let mut b = Body::new(&b"x\r\n0\r\n\r\n"[..], BodyKind::Chunked, 9)
            .ok()
            .unwrap();
        assert!(b.read(&mut [0; 8]).is_err());
        assert!(b.read(&mut [0; 8]).is_err());
    }

    #[test]
    fn answer() {
        let mut out = Vec::new();
        let extra = [("Retry-After", "5".to_string())];
        write_answer(&mut out, 503, "application/json", &extra, b"{}").unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\n\
             Content-Length: 2\r\nConnection: close\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nRetry-After: 5\r\n\r\n{}"
        );
        for code in [200, 400, 401, 404, 408, 411, 413, 429, 431, 500, 503, 507] {
            let mut out = Vec::new();
            write_answer(&mut out, code, "text/plain", &[], b"").unwrap();
            let text = String::from_utf8(out).unwrap();
            let line = text.lines().next().unwrap();
            assert!(line.starts_with(&format!("HTTP/1.1 {code} ")), "{line}");
            assert!(!line.ends_with(' ') && !line.ends_with("Unknown"), "{line}");
        }
    }
}
