//! LSP base protocol framing over byte streams: `Content-Length: N\r\n\r\n` + N bytes of
//! UTF-8 JSON. Other headers (`Content-Type`) are accepted and ignored.

use std::io::{self, BufRead, Write};

use serde::Deserialize;
use serde_json::value::RawValue;

/// Largest message accepted from the server (completion lists on big projects stay far
/// below this).
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// Writes one framed message.
pub fn write_message(w: &mut impl Write, body: &[u8]) -> io::Result<()> {
    let mut header = [0u8; 40];
    let mut cur = io::Cursor::new(&mut header[..]);
    write!(cur, "Content-Length: {}\r\n\r\n", body.len())?;
    let n = cur.position() as usize;
    w.write_all(&header[..n])?;
    w.write_all(body)?;
    w.flush()
}

/// Reads one framed message into `buf` (reused across calls). `Ok(false)` at a clean end
/// of stream before any header byte.
pub fn read_message(r: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<bool> {
    let mut len: Option<usize> = None;
    let mut line = Vec::with_capacity(64);
    let mut first = true;
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        if n == 0 {
            return if first {
                Ok(false)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "stream ended inside a header",
                ))
            };
        }
        first = false;
        let l = line.strip_suffix(b"\n").unwrap_or(&line);
        let l = l.strip_suffix(b"\r").unwrap_or(l);
        if l.is_empty() {
            if len.is_some() {
                break;
            }
            continue; // stray blank line between messages
        }
        if let Some(v) = strip_header(l, b"content-length:") {
            let v = std::str::from_utf8(v)
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .ok_or_else(|| invalid("bad Content-Length"))?;
            if v > MAX_MESSAGE {
                return Err(invalid("message too large"));
            }
            len = Some(v);
        }
    }
    let len = len.unwrap_or(0);
    buf.clear();
    buf.resize(len, 0);
    r.read_exact(buf)?;
    Ok(true)
}

fn strip_header<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    (line.len() >= name.len() && line[..name.len()].eq_ignore_ascii_case(name))
        .then(|| &line[name.len()..])
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
}

/// A JSON-RPC request ID: a number (ours always are) or a string (allowed for the server).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, serde::Serialize)]
#[serde(untagged)]
pub enum Id {
    /// Numeric ID.
    Num(i64),
    /// String ID.
    Str(String),
}

/// A JSON-RPC error object.
#[derive(Clone, Debug, Deserialize)]
pub struct ResponseError {
    /// Error code (LSP: -32800 cancelled, -32801 content modified, ...).
    pub code: i64,
    /// Message.
    #[serde(default)]
    pub message: String,
}

/// Any incoming message, parsed only as far as its envelope. `params` and `result` stay raw
/// JSON and are parsed once, into their final type, by whoever handles them.
#[derive(Debug, Deserialize)]
pub struct Envelope {
    /// Request or response ID.
    #[serde(default)]
    pub id: Option<Id>,
    /// Request or notification method.
    #[serde(default)]
    pub method: Option<String>,
    /// Request or notification parameters.
    #[serde(default)]
    pub params: Option<Box<RawValue>>,
    /// Response result (`None` also for `"result": null`).
    #[serde(default)]
    pub result: Option<Box<RawValue>>,
    /// Response error.
    #[serde(default)]
    pub error: Option<ResponseError>,
}

impl Envelope {
    /// Parses a message body.
    pub fn parse(body: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let mut out = Vec::new();
        write_message(&mut out, br#"{"a":1}"#).unwrap();
        write_message(&mut out, "{\"é\":2}".as_bytes()).unwrap();
        assert!(out.starts_with(b"Content-Length: 7\r\n\r\n{\"a\":1}"));
        let mut r = io::BufReader::new(&out[..]);
        let mut buf = Vec::new();
        assert!(read_message(&mut r, &mut buf).unwrap());
        assert_eq!(buf, br#"{"a":1}"#);
        assert!(read_message(&mut r, &mut buf).unwrap());
        assert_eq!(buf, "{\"é\":2}".as_bytes());
        assert!(!read_message(&mut r, &mut buf).unwrap());
    }

    #[test]
    fn extra_headers_and_case() {
        let raw = b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}";
        let mut r = io::BufReader::new(&raw[..]);
        let mut buf = Vec::new();
        assert!(read_message(&mut r, &mut buf).unwrap());
        assert_eq!(buf, b"{}");
    }

    #[test]
    fn truncated_is_an_error() {
        let mut buf = Vec::new();
        let raw = b"Content-Length: 10\r\n\r\n{}";
        assert!(read_message(&mut io::BufReader::new(&raw[..]), &mut buf).is_err());
        let raw = b"Content-Length: 10\r\n";
        assert!(read_message(&mut io::BufReader::new(&raw[..]), &mut buf).is_err());
        let raw = b"Content-Length: x\r\n\r\n";
        assert!(read_message(&mut io::BufReader::new(&raw[..]), &mut buf).is_err());
    }

    #[test]
    fn envelope_kinds() {
        let e = Envelope::parse(br#"{"jsonrpc":"2.0","id":3,"result":null}"#).unwrap();
        assert_eq!(e.id, Some(Id::Num(3)));
        assert!(e.result.is_none() && e.error.is_none() && e.method.is_none());
        let e = Envelope::parse(br#"{"jsonrpc":"2.0","id":"x","method":"m","params":{"a":[1]}}"#)
            .unwrap();
        assert_eq!(e.id, Some(Id::Str("x".into())));
        assert_eq!(e.params.unwrap().get(), r#"{"a":[1]}"#);
        let e =
            Envelope::parse(br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32800,"message":"c"}}"#)
                .unwrap();
        assert_eq!(e.error.unwrap().code, -32800);
    }
}
