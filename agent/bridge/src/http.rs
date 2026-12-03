//! A deliberately small HTTP/1.1 server and client for loopback use only (no keep-alive, no
//! chunked encoding). Requests and responses carry `Content-Length` bodies.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_HEADER: usize = 64 * 1024;
const MAX_BODY: usize = 64 * 1024 * 1024;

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

pub fn read_request(stream: &mut TcpStream) -> anyhow::Result<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    if method.is_empty() || !path.starts_with('/') {
        anyhow::bail!("malformed request line");
    }
    let mut headers = Vec::new();
    let mut total = line.len();
    loop {
        let mut h = String::new();
        let n = reader.read_line(&mut h)?;
        total += n;
        if n == 0 || total > MAX_HEADER {
            anyhow::bail!("headers too large or truncated");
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
        anyhow::bail!("chunked bodies are not supported; send Content-Length");
    }
    let len: usize = req.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        anyhow::bail!("body too large");
    }
    req.body.resize(len, 0);
    reader.read_exact(&mut req.body)?;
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

pub type Handler =Arc<dyn Fn(Request) -> Response + Send + Sync>;

/// Serve on `listener` (one thread per connection) until `stop` is set.
pub fn serve(listener: TcpListener, stop: Arc<AtomicBool>, handler: Handler) {
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut stream) = conn else { continue };
        let h = handler.clone();
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
            let resp = match read_request(&mut stream) {
                Ok(req) => h(req),
                Err(e) => Response::error(400, &e.to_string()),
            };
            let _ = write_response(&mut stream, &resp);
        });
    }
}

/// Send one request to `127.0.0.1:port` and return (status, body).
pub fn request(port: u16, method: &str, path: &str, token: &str, body: Option<&[u8]>, timeout: Duration) -> anyhow::Result<(u16, Vec<u8>)> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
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
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status: u16 = status_line.split_whitespace().nth(1).and_then(|x| x.parse().ok()).ok_or_else(|| anyhow::anyhow!("bad HTTP response"))?;
    let mut len: Option<usize> = None;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 {
            break;
        }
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
            out.resize(n, 0);
            reader.read_exact(&mut out)?;
        }
        None => {
            reader.read_to_end(&mut out)?;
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
}
