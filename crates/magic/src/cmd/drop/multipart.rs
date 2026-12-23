//! Streaming `multipart/form-data` parser (D11, D12).

use std::io::{self, Read};

/// The one read buffer.
const BUF_MAX: usize = 64 * 1024;
const HEADERS_MAX: usize = 16 * 1024;

#[derive(Debug)]
pub enum Error {
    Bad(&'static str),
    TooMany,
    Read(io::Error),
    Sink(io::Error),
}

/// Takes the files: `start`, any number of `data`, `end`.
pub trait Sink {
    /// `name` is as sent: not safe as a path.
    fn start(&mut self, name: &str) -> io::Result<()>;
    fn data(&mut self, data: &[u8]) -> io::Result<()>;
    fn end(&mut self) -> io::Result<()>;
}

/// The boundary of a `multipart/form-data` content type.
pub fn boundary(content_type: &str) -> Option<String> {
    let (kind, params) = split_header(content_type.as_bytes());
    if !kind.eq_ignore_ascii_case(b"multipart/form-data") {
        return None;
    }
    let mut found = params.into_iter().filter(|p| p.name == "boundary");
    let param = found.next()?;
    let allowed = |&b: &u8| b.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&b);
    let value = &param.value;
    let ok = found.next().is_none()
        && !param.open
        && (1..=70).contains(&value.len())
        && value.iter().all(allowed)
        && !value.ends_with(b" ")
        && (param.quoted || !value.contains(&b' '));
    ok.then(|| String::from_utf8_lossy(value).into_owned())
}

struct Param {
    /// Lower case.
    name: String,
    value: Vec<u8>,
    quoted: bool,
    /// The closing quote is missing.
    open: bool,
}

/// `kind; name=value; name="value"`. Only `\"` and `\\` are escapes.
fn split_header(header: &[u8]) -> (&[u8], Vec<Param>) {
    let semi = |s: &[u8]| s.iter().position(|&b| b == b';').unwrap_or(s.len());
    let (kind, mut rest) = header.split_at(semi(header));
    let mut params = Vec::new();
    while let [b';', tail @ ..] = rest {
        let end = tail
            .iter()
            .position(|&b| b == b'=' || b == b';')
            .unwrap_or(tail.len());
        let name = String::from_utf8_lossy(tail[..end].trim_ascii()).to_ascii_lowercase();
        rest = &tail[end..];
        let [b'=', tail @ ..] = rest else {
            continue;
        };
        let tail = tail.trim_ascii_start();
        let (mut value, mut quoted, mut open) = (Vec::new(), false, false);
        if let [b'"', tail @ ..] = tail {
            (quoted, open) = (true, true);
            rest = tail;
            loop {
                match rest {
                    [b'\\', c @ (b'"' | b'\\'), more @ ..] => {
                        value.push(*c);
                        rest = more;
                    }
                    [b'"', more @ ..] => {
                        open = false;
                        rest = &more[semi(more)..];
                        break;
                    }
                    [c, more @ ..] => {
                        value.push(*c);
                        rest = more;
                    }
                    [] => break,
                }
            }
        } else {
            let end = semi(tail);
            value.extend_from_slice(tail[..end].trim_ascii_end());
            rest = &tail[end..];
        }
        params.push(Param {
            name,
            value,
            quoted,
            open,
        });
    }
    (kind.trim_ascii(), params)
}

/// `UTF-8'lang'percent-encoded`.
fn decode_extended(value: &[u8]) -> Option<String> {
    let mut fields = value.splitn(3, |&b| b == b'\'');
    let charset = fields.next()?;
    let (_language, encoded) = (fields.next()?, fields.next()?);
    if !charset.eq_ignore_ascii_case(b"utf-8") {
        return None;
    }
    let hex = |b: &u8| char::from(*b).to_digit(16);
    let mut out = Vec::with_capacity(encoded.len());
    let mut rest = encoded;
    while let [first, more @ ..] = rest {
        rest = more;
        if *first == b'%' {
            let [high, low, more @ ..] = rest else {
                return None;
            };
            out.push(u8::try_from(hex(high)? * 16 + hex(low)?).ok()?);
            rest = more;
        } else {
            out.push(*first);
        }
    }
    String::from_utf8(out).ok()
}

/// The file name of a part; `None` for a plain field.
fn file_name(headers: &[u8]) -> Result<Option<String>, Error> {
    let mut disposition = None;
    let mut rest = headers;
    while !rest.is_empty() {
        let end = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .unwrap_or(rest.len());
        let line = &rest[..end];
        rest = rest.get(end + 2..).unwrap_or_default();
        // A folded line could hide a file name.
        if line.starts_with(b" ") || line.starts_with(b"\t") {
            return Err(Error::Bad("folded part header"));
        }
        let colon = line
            .iter()
            .position(|&b| b == b':')
            .ok_or(Error::Bad("bad part header"))?;
        if line[..colon]
            .trim_ascii()
            .eq_ignore_ascii_case(b"content-disposition")
            && disposition.replace(&line[colon + 1..]).is_some()
        {
            return Err(Error::Bad("two Content-Disposition"));
        }
    }
    let Some(disposition) = disposition else {
        return Ok(None);
    };
    let (_, params) = split_header(disposition);
    let get = |name| params.iter().find(|p| p.name == name);
    let (plain, extended) = (get("filename"), get("filename*"));
    if plain.is_none() && extended.is_none() {
        return Ok(None);
    }
    let name = extended
        .and_then(|p| decode_extended(&p.value))
        .or_else(|| plain.map(|p| String::from_utf8_lossy(&p.value).into_owned()));
    Ok(Some(name.unwrap_or_default()))
}

/// What follows a delimiter.
enum Tail {
    Part,
    Last,
}

struct Reader<R> {
    body: R,
    buf: Vec<u8>,
    start: usize,
    end: usize,
}

impl<R: Read> Reader<R> {
    /// Reads more behind the unused bytes. False at the end of the body.
    fn fill(&mut self) -> Result<bool, Error> {
        if self.start > 0 {
            self.buf.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        }
        loop {
            match self.body.read(&mut self.buf[self.end..]) {
                Ok(n) => {
                    self.end += n;
                    return Ok(n > 0);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Error::Read(e)),
            }
        }
    }

    /// Gives all bytes before the next delimiter to `out`.
    fn until(
        &mut self,
        delimiter: &[u8],
        out: &mut dyn FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<Tail, Error> {
        loop {
            let data = &self.buf[self.start..self.end];
            let mut at = 0;
            // `keep`: where a delimiter may start that is not all here yet.
            let (keep, tail) = loop {
                let Some(i) = data[at..].iter().position(|&b| b == b'\r') else {
                    break (data.len(), None);
                };
                at += i;
                let rest = &data[at..];
                let n = rest.len().min(delimiter.len());
                if rest[..n] == delimiter[..n] {
                    match rest.get(delimiter.len()..delimiter.len() + 2) {
                        None => break (at, None),
                        Some(b"\r\n") => break (at, Some(Tail::Part)),
                        Some(b"--") => break (at, Some(Tail::Last)),
                        Some([b' ' | b'\t', _]) => {
                            return Err(Error::Bad("space after boundary"));
                        }
                        // A client with bare line feeds: two files would become one.
                        Some([b'\n', _]) => {
                            return Err(Error::Bad("bare line feed after boundary"));
                        }
                        Some(_) => {}
                    }
                }
                at += 1;
            };
            if keep > 0 {
                out(&data[..keep])?;
            }
            self.start += keep;
            if let Some(tail) = tail {
                self.start += delimiter.len() + 2;
                return Ok(tail);
            }
            if !self.fill()? {
                return Err(Error::Bad("body ends before the last boundary"));
            }
        }
    }

    /// The header lines of a part; takes the empty line too.
    fn headers(&mut self) -> Result<Vec<u8>, Error> {
        let mut seen: usize = 0;
        loop {
            let data = &self.buf[self.start..self.end];
            if data.starts_with(b"\r\n") {
                self.start += 2;
                return Ok(Vec::new());
            }
            let from = seen.saturating_sub(3);
            if let Some(i) = data[from..].windows(4).position(|w| w == b"\r\n\r\n") {
                let len = from + i + 4;
                if len > HEADERS_MAX {
                    break;
                }
                let headers = data[..len - 2].to_vec();
                self.start += len;
                return Ok(headers);
            }
            seen = data.len();
            if seen >= HEADERS_MAX {
                break;
            }
            if !self.fill()? {
                return Err(Error::Bad("body ends in part headers"));
            }
        }
        Err(Error::Bad("part headers too large"))
    }
}

/// Streams the files of `body` into `sink` and returns their count.
/// `body` is read to its end, so a cut body is an error.
pub fn parse(
    body: impl Read,
    boundary: &str,
    max_parts: usize,
    sink: &mut impl Sink,
) -> Result<usize, Error> {
    if !(1..=70).contains(&boundary.len()) {
        return Err(Error::Bad("bad boundary"));
    }
    let delimiter = format!("\r\n--{boundary}").into_bytes();
    let mut reader = Reader {
        body,
        buf: vec![0; BUF_MAX],
        start: 0,
        end: 2,
    };
    // So the first delimiter may open the body.
    reader.buf[..2].copy_from_slice(b"\r\n");

    let mut tail = reader.until(&delimiter, &mut |_| Ok(()))?;
    let (mut parts, mut files) = (0, 0);
    while let Tail::Part = tail {
        if parts >= max_parts {
            return Err(Error::TooMany);
        }
        parts += 1;
        tail = match file_name(&reader.headers()?)? {
            Some(name) => {
                sink.start(&name).map_err(Error::Sink)?;
                let tail =
                    reader.until(&delimiter, &mut |data| sink.data(data).map_err(Error::Sink))?;
                sink.end().map_err(Error::Sink)?;
                files += 1;
                tail
            }
            None => reader.until(&delimiter, &mut |_| Ok(()))?,
        };
    }
    // The epilogue is dropped.
    loop {
        reader.start = reader.end;
        if !reader.fill()? {
            return Ok(files);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives at most one piece per read.
    struct Pieces<'a>(Vec<&'a [u8]>, usize);

    impl Read for Pieces<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            while let Some(piece) = self.0.get_mut(self.1) {
                if piece.is_empty() {
                    self.1 += 1;
                    continue;
                }
                let n = piece.len().min(out.len());
                out[..n].copy_from_slice(&piece[..n]);
                *piece = &piece[n..];
                return Ok(n);
            }
            Ok(0)
        }
    }

    #[derive(Default, Debug, PartialEq)]
    struct Files {
        done: Vec<(String, Vec<u8>)>,
        open: Option<(String, Vec<u8>)>,
        starts: usize,
    }

    impl Sink for Files {
        fn start(&mut self, name: &str) -> io::Result<()> {
            assert!(self.open.is_none());
            self.open = Some((name.to_string(), Vec::new()));
            self.starts += 1;
            Ok(())
        }
        fn data(&mut self, data: &[u8]) -> io::Result<()> {
            assert!(!data.is_empty());
            self.open.as_mut().unwrap().1.extend_from_slice(data);
            Ok(())
        }
        fn end(&mut self) -> io::Result<()> {
            self.done.push(self.open.take().unwrap());
            Ok(())
        }
    }

    const B: &str = "bound";

    fn run(body: impl Read, max: usize) -> Result<(usize, Files), Error> {
        let mut files = Files::default();
        let count = parse(body, B, max, &mut files)?;
        assert!(files.open.is_none());
        Ok((count, files))
    }

    fn files(body: &[u8]) -> Vec<(String, Vec<u8>)> {
        let (count, files) = run(body, 100).unwrap();
        assert_eq!(count, files.done.len());
        files.done
    }

    fn part(disposition: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!("--{B}\r\nContent-Disposition: {disposition}\r\n\r\n").into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\r\n");
        out
    }

    fn file(data: &[u8]) -> Vec<u8> {
        part("form-data; name=\"file\"; filename=\"a.bin\"", data)
    }

    fn close(mut body: Vec<u8>) -> Vec<u8> {
        body.extend_from_slice(format!("--{B}--\r\n").as_bytes());
        body
    }

    fn one(data: &[u8]) -> Vec<(String, Vec<u8>)> {
        vec![("a.bin".to_string(), data.to_vec())]
    }

    fn bad<T>(result: Result<T, Error>) {
        match result {
            Err(Error::Bad(_)) => {}
            Err(e) => panic!("{e:?}"),
            Ok(_) => panic!("accepted"),
        }
    }

    /// Looks like a delimiter many times, is none.
    const TRICKY: &[u8] =
        b"\r\n--bounx\r\r\n--boun\r\n--boundx\r\n--bound-x\r\n--bound\rx\r\n-\r\n\r\r";

    fn tricky_body() -> Vec<u8> {
        let mut body = b"preamble\r\n--boundary no\r\n".to_vec();
        body.extend(file(TRICKY));
        body.extend(part("form-data; name=\"note\"", b"field"));
        body.extend(file(b""));
        let mut body = close(body);
        body.extend_from_slice(b"epilogue --bound\r\n");
        body
    }

    fn tricky_files() -> Vec<(String, Vec<u8>)> {
        [one(TRICKY), one(b"")].concat()
    }

    #[test]
    fn delimiter_look_alikes_are_data() {
        assert_eq!(files(&tricky_body()), tricky_files());
    }

    #[test]
    fn every_split_gives_the_same_files() {
        let body = tricky_body();
        for at in 0..=body.len() {
            let pieces = Pieces(vec![&body[..at], &body[at..]], 0);
            let (_, got) = run(pieces, 100).unwrap();
            assert_eq!(got.done, tricky_files(), "split {at}");
        }
        let pieces = Pieces(body.chunks(1).collect(), 0);
        assert_eq!(run(pieces, 100).unwrap().1.done, tricky_files());
    }

    #[test]
    fn every_cut_is_an_error() {
        let body = tricky_body();
        let end = close(Vec::new()).len() - 2;
        let last = body.windows(end).position(|w| w == b"--bound--").unwrap();
        for n in 0..last + end {
            bad(run(&body[..n], 100));
        }
        for n in last + end..body.len() {
            assert!(run(&body[..n], 100).is_ok());
        }
    }

    #[test]
    fn read_and_sink_errors() {
        struct Fail<'a>(&'a [u8]);
        impl Read for Fail<'_> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.0.read(out)
            }
        }
        // Also an error after the final delimiter.
        let body = close(file(b"x"));
        match run(Fail(&body), 100) {
            Err(Error::Read(e)) => assert_eq!(e.kind(), io::ErrorKind::TimedOut),
            other => panic!("{other:?}"),
        }
        struct Full;
        impl Sink for Full {
            fn start(&mut self, _: &str) -> io::Result<()> {
                Ok(())
            }
            fn data(&mut self, _: &[u8]) -> io::Result<()> {
                Err(io::ErrorKind::StorageFull.into())
            }
            fn end(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        match parse(&body[..], B, 9, &mut Full) {
            Err(Error::Sink(e)) => assert_eq!(e.kind(), io::ErrorKind::StorageFull),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn space_after_delimiter_is_refused() {
        for tail in [" ", "\t", "  \r\n"] {
            let mut body = file(b"x");
            body.extend_from_slice(format!("--{B}{tail}").as_bytes());
            bad(run(&close(body)[..], 100));
        }
    }

    #[test]
    fn part_limit_counts_every_part() {
        let mut body = file(b"1");
        body.extend(part("form-data; name=\"a\"", b"2"));
        body.extend(file(b"3"));
        let body = close(body);
        assert_eq!(run(&body[..], 3).unwrap().0, 2);
        let mut got = Files::default();
        assert!(matches!(
            parse(&body[..], B, 2, &mut got),
            Err(Error::TooMany)
        ));
        assert_eq!(got.starts, 1);
    }

    #[test]
    fn part_headers() {
        let raw = |headers: &str| close(format!("--{B}\r\n{headers}\r\nx\r\n").into_bytes());
        assert!(files(&raw("")).is_empty());
        assert!(files(&raw("Content-Type: text/plain\r\n")).is_empty());
        let upper = "A: b\r\ncontent-DISPOSITION: Form-Data; FileName=a.bin\r\nB: c\r\n";
        assert_eq!(files(&raw(upper)), one(b"x"));
        let twice = "Content-Disposition: form-data\r\nContent-Disposition: form-data\r\n";
        bad(run(&raw(twice)[..], 9));
        bad(run(&raw("A: b\r\n folded\r\n")[..], 9));
        bad(run(&raw("no colon\r\n")[..], 9));
        let sized = |len: usize| raw(&format!("A: {}\r\n", "y".repeat(len - 7)));
        assert!(files(&sized(16 * 1024)).is_empty());
        bad(run(&sized(16 * 1024 + 1)[..], 9));
        bad(run(&sized(200_000)[..], 9));
    }

    #[test]
    fn file_names() {
        let cases: &[(&str, Option<&str>)] = &[
            ("name=\"f\"", None),
            ("name=\"a;filename=x\"", None),
            ("name=\"a\\\";filename=x\"", None),
            ("filename=\"\"", Some("")),
            ("filename=a.jpg", Some("a.jpg")),
            ("filename=\"a;b=c.jpg\"; name=x", Some("a;b=c.jpg")),
            ("filename=\"a\\\"b\\\\c\"", Some("a\"b\\c")),
            ("filename=\"C:\\x\\a.txt\"", Some("C:\\x\\a.txt")),
            ("filename=\"../../.bashrc\"", Some("../../.bashrc")),
            ("filename=\"a%22b\"", Some("a%22b")),
            ("filename=\"é 😀.jpg\"", Some("é 😀.jpg")),
            ("filename=\"a\"; filename=\"b\"", Some("a")),
            ("filename=\"a\"; filename*=UTF-8''%C3%A9.jpg", Some("é.jpg")),
            ("filename*=utf-8'en'a%20b; filename=\"a\"", Some("a b")),
            ("filename*=UTF-8''only", Some("only")),
            ("filename=\"a\"; filename*=UTF-8''%zz", Some("a")),
            ("filename=\"a\"; filename*=UTF-8''%4", Some("a")),
            ("filename=\"a\"; filename*=UTF-8''%+1", Some("a")),
            ("filename=\"a\"; filename*=UTF-8''%FF", Some("a")),
            ("filename=\"a\"; filename*=latin1''b", Some("a")),
            ("filename=\"a\"; filename*=b", Some("a")),
            ("filename*=bad", Some("")),
        ];
        for (params, want) in cases {
            let got = files(&close(part(&format!("form-data; {params}"), b"x")));
            assert_eq!(got.first().map(|f| f.0.as_str()), *want, "{params}");
        }
        let mut body = b"--bound\r\nContent-Disposition: form-data; filename=\"a\xff\"".to_vec();
        body.extend_from_slice(b"\r\n\r\nx\r\n");
        assert_eq!(files(&close(body))[0].0, "a\u{fffd}");
    }

    #[test]
    fn big_file_of_carriage_returns() {
        let data = vec![b'\r'; 1 << 20];
        assert!(files(&close(file(&data))) == one(&data));
        let data = b"\r\n--boun".repeat(1 << 17);
        assert!(files(&close(file(&data))) == one(&data));
    }

    #[test]
    fn boundaries() {
        let ok = |s: &str| boundary(s).unwrap();
        assert_eq!(ok("multipart/form-data; boundary=abc"), "abc");
        assert_eq!(
            ok("Multipart/Form-Data;charset=x; BOUNDARY=\"a b:c\""),
            "a b:c"
        );
        assert_eq!(
            ok("multipart/form-data; boundary=a'()+_,-./:=?"),
            "a'()+_,-./:=?"
        );
        let long = "a".repeat(70);
        assert_eq!(ok(&format!("multipart/form-data; boundary={long}")), long);
        for bad in [
            "multipart/mixed; boundary=a",
            "text/plain",
            "multipart/form-data",
            "multipart/form-data; boundary=",
            "multipart/form-data; boundary=\"\"",
            "multipart/form-data; boundary=\"a \"",
            "multipart/form-data; boundary=\"a",
            "multipart/form-data; boundary=a b",
            "multipart/form-data; boundary=a\"",
            "multipart/form-data; boundary=a\rb",
            "multipart/form-data; boundary=é",
            "multipart/form-data; boundary=a; boundary=b",
            &format!("multipart/form-data; boundary={long}a"),
        ] {
            assert_eq!(boundary(bad), None, "{bad:?}");
        }
    }

    /// Two files must not become one, nor the first one get lost.
    #[test]
    fn bare_line_feed_after_the_boundary_is_an_error() {
        let two = String::from_utf8(close([file(b"AAA"), file(b"BBB")].concat())).unwrap();
        let (first, second) = two.split_at(two.rfind("--bound\r\nC").unwrap());
        bad(run(
            format!("{first}{}", second.replacen('\r', "", 1)).as_bytes(),
            100,
        ));
        bad(run(two.replacen('\r', "", 1).as_bytes(), 100));
    }
}
