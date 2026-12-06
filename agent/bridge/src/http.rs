//! A deliberately small HTTP/1.1 server and client for loopback use only (no keep-alive, no
//! chunked encoding). Requests and responses carry `Content-Length` bodies.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_HEADER: usize = 64 * 1024;
const MAX_BODY: usize = 64 * 1024 * 1024;
const MAX_CONNS: usize = 64;

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub content_type: &'static str,
}

impl Response {
    pub fn json(status: u16, v: &serde_json::Value) -> Response {
        Response { status, body: serde_json::to_vec(v).unwrap_or_default(), content_type: "application/json" }
    }
    pub fn error(status: u16, msg: &str) -> Response {
        Response::json(status, &serde_json::json!({ "ok": false, "error": msg }))
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

#[derive(Debug)]
pub struct ReadError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ReadError {}

/// Read one `\n`-terminated line without allocating more than `max_bytes` bytes.
fn read_line_bounded<R: BufRead>(reader: &mut R, max_bytes: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = reader.take((max_bytes + 1) as u64).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "header line too large"));
    }
    String::from_utf8(buf).map(Some).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

pub fn read_request(stream: &mut TcpStream) -> Result<Request, ReadError> {
    read_request_from(stream)
}

pub(crate) fn read_request_from<R: Read>(src: R) -> Result<Request, ReadError> {
    let bad = |msg: String| ReadError { status: 400, message: msg };
    let mut reader = BufReader::new(src);
    let line = read_line_bounded(&mut reader, MAX_HEADER)
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("empty request".into()))?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    if method.is_empty() || !path.starts_with('/') {
        return Err(bad("malformed request line".into()));
    }
    let mut headers = Vec::new();
    let mut total = line.len();
    loop {
        let remaining = MAX_HEADER.saturating_sub(total);
        let Some(h) = read_line_bounded(&mut reader, remaining).map_err(|e| bad(e.to_string()))? else {
            return Err(bad("headers too large or truncated".into()));
        };
        total += h.len();
        if total > MAX_HEADER {
            return Err(bad("headers too large or truncated".into()));
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let mut req = Request { method, path, headers, body: Vec::new() };
    if req.header("Transfer-Encoding").is_some() {
        return Err(bad("chunked bodies are not supported; send Content-Length".into()));
    }
    let len: usize = match req.header("Content-Length") {
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| bad("invalid Content-Length header".into()))?,
    };
    if len > MAX_BODY {
        return Err(ReadError { status: 413, message: "body too large".into() });
    }
    req.body.resize(len, 0);
    reader.read_exact(&mut req.body).map_err(|e| bad(e.to_string()))?;
    Ok(req)
}

pub fn write_response(stream: &mut TcpStream, r: &Response) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        r.status,
        reason(r.status),
        r.content_type,
        r.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&r.body)?;
    stream.flush()
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Refuse requests that do not come from a local program holding the token: a foreign `Host`
/// header (DNS rebinding), any `Origin` header (web pages), or a missing/wrong bearer token.
pub fn check_access(port: u16, token: &str, req: &Request) -> Option<Response> {
    let host = req.header("Host").unwrap_or("");
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return Some(Response::error(403, "bad Host header"));
    }
    if req.header("Origin").is_some() {
        return Some(Response::error(403, "requests from web pages are not allowed"));
    }
    if !ct_eq(req.header("Authorization").unwrap_or(""), &format!("Bearer {token}")) {
        return Some(Response::error(401, "missing or wrong token (see the discovery file in ~/.velltex/agent/instances)"));
    }
    None
}

pub type Handler = Arc<dyn Fn(Request) -> Response + Send + Sync>;

struct ConnGuard(Arc<AtomicUsize>);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Serve on `listener` (one thread per connection, bounded) until `stop` is set.
pub fn serve(listener: TcpListener, stop: Arc<AtomicBool>, handler: Handler) {
    let active = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut stream) = conn else { continue };
        let prev = active.fetch_add(1, Ordering::SeqCst);
        if prev >= MAX_CONNS {
            active.fetch_sub(1, Ordering::SeqCst);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let _ = write_response(&mut stream, &Response::error(503, "too many concurrent requests"));
            continue;
        }
        let guard = ConnGuard(active.clone());
        let h = handler.clone();
        let _ = std::thread::Builder::new().spawn(move || {
            let _guard = guard;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
            let resp = match read_request(&mut stream) {
                Ok(req) => h(req),
                Err(e) => Response::error(e.status, &e.message),
            };
            let _ = write_response(&mut stream, &resp);
        });
    }
}

/// Marker error indicating `TcpStream::connect_timeout` was refused BEFORE any request bytes were sent.
#[derive(Debug)]
pub struct ConnectRefused(pub std::io::Error);

impl std::fmt::Display for ConnectRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for ConnectRefused {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Send one request to `127.0.0.1:port` and return (status, body).
pub fn request(port: u16, method: &str, path: &str, token: &str, body: Option<&[u8]>, timeout: Duration) -> anyhow::Result<(u16, Vec<u8>)> {
    if method.contains(['\r', '\n', ' ']) || path.contains(['\r', '\n', ' ']) || token.contains(['\r', '\n']) {
        anyhow::bail!("invalid control character in HTTP request header");
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| {
        if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset) {
            anyhow::Error::new(ConnectRefused(e))
        } else {
            anyhow::Error::new(e)
        }
    })?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(Duration::from_secs(30)))?;
    let body = body.unwrap_or(&[]);
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    s.flush()?;
    let mut reader = BufReader::new(s);
    let status_line = read_line_bounded(&mut reader, MAX_HEADER)?
        .ok_or_else(|| anyhow::anyhow!("empty HTTP response"))?;
    let status: u16 = status_line.split_whitespace().nth(1).and_then(|x| x.parse().ok()).ok_or_else(|| anyhow::anyhow!("bad HTTP response"))?;
    let mut len: Option<usize> = None;
    let mut total_hdr = status_line.len();
    loop {
        let remaining = MAX_HEADER.saturating_sub(total_hdr);
        let Some(h) = read_line_bounded(&mut reader, remaining)? else {
            break;
        };
        total_hdr += h.len();
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().ok();
            }
        }
    }
    let mut out = Vec::new();
    match len {
        Some(n) => {
            if n > MAX_BODY {
                anyhow::bail!("HTTP response body exceeds {} byte limit", MAX_BODY);
            }
            out.resize(n, 0);
            reader.read_exact(&mut out)?;
        }
        None => {
            reader.take((MAX_BODY + 1) as u64).read_to_end(&mut out)?;
            if out.len() > MAX_BODY {
                anyhow::bail!("HTTP response body exceeds {} byte limit", MAX_BODY);
            }
        }
    }
    Ok((status, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_checks() {
        let mk = |host: &str, origin: Option<&str>, auth: &str| {
            let mut headers = vec![("Host".to_string(), host.to_string()), ("Authorization".to_string(), auth.to_string())];
            if let Some(o) = origin {
                headers.push(("Origin".to_string(), o.to_string()));
            }
            Request { method: "GET".into(), path: "/v1/hello".into(), headers, body: vec![] }
        };
        let st = |r: Request| check_access(5000, "t", &r).map(|x| x.status);
        assert_eq!(st(mk("evil.example:5000", None, "Bearer t")), Some(403));
        assert_eq!(st(mk("127.0.0.1:5000", Some("https://evil.example"), "Bearer t")), Some(403));
        assert_eq!(st(mk("127.0.0.1:5000", None, "Bearer x")), Some(401));
        assert_eq!(st(mk("127.0.0.1:5000", None, "")), Some(401));
        assert_eq!(st(mk("localhost:5000", None, "Bearer t")), None);
        assert_eq!(st(mk("127.0.0.1:5000", None, "Bearer t")), None);
    }

    #[test]
    fn round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Handler = Arc::new(|r: Request| {
            Response::json(200, &serde_json::json!({ "method": r.method, "path": r.path, "auth": r.header("authorization"), "len": r.body.len() }))
        });
        std::thread::spawn(move || serve(listener, stop, handler));
        let body = vec![b'x'; 200_000];
        let (st, b) = request(port, "POST", "/v1/x", "tok", Some(&body), Duration::from_secs(5)).unwrap();
        assert_eq!(st, 200);
        let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["method"], "POST");
        assert_eq!(v["path"], "/v1/x");
        assert_eq!(v["auth"], "Bearer tok");
        assert_eq!(v["len"], 200_000);
    }

    #[test]
    fn request_rejects_crlf_header_injection() {
        assert!(request(1, "GET\r\nEvil: 1", "/v1/hello", "tok", None, Duration::from_secs(1)).is_err());
        assert!(request(1, "GET", "/v1/hello HTTP/1.1\r\nX: y", "tok", None, Duration::from_secs(1)).is_err());
        assert!(request(1, "GET", "/v1/hello", "tok\r\nX-Injected: 1", None, Duration::from_secs(1)).is_err());
    }

    #[test]
    fn read_line_bounded_enforces_limit_before_allocating() {
        let mut cursor = std::io::BufReader::new(std::io::Cursor::new(vec![b'a'; 100]));
        let err = read_line_bounded(&mut cursor, 32).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let mut ok_cursor = std::io::BufReader::new(std::io::Cursor::new(b"GET /v1/hello HTTP/1.1\r\n".to_vec()));
        assert_eq!(read_line_bounded(&mut ok_cursor, 64).unwrap().as_deref(), Some("GET /v1/hello HTTP/1.1\r\n"));
    }

    #[test]
    fn read_request_returns_400_on_bad_content_length_and_413_on_oversized_body() {
        let bad_cl = b"POST /v1/call HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nContent-Length: nope\r\n\r\n";
        let err = read_request_from(std::io::Cursor::new(&bad_cl[..])).unwrap_err();
        assert_eq!(err.status, 400);

        let huge = format!(
            "POST /v1/call HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        let err = read_request_from(std::io::Cursor::new(huge.as_bytes())).unwrap_err();
        assert_eq!(err.status, 413);
    }
}
