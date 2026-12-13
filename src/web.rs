use crate::{api::View, Feed};
use std::{
    io::{Read, Result, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant},
};

macro_rules! asset {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".br"))
    };
}

fn reply(s: &mut TcpStream, status: &str, mime: &str, data: &[u8], compressed: bool) -> Result<()> {
    let mut headers = String::with_capacity(512);
    use std::fmt::Write as _;
    let _=write!(headers,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\nContent-Type: {mime}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n",data.len());
    if compressed {
        headers.push_str("Content-Encoding: br\r\n")
    }
    headers.push_str("\r\n");
    s.write_all(headers.as_bytes())?;
    s.write_all(data)
}

pub enum Mode {
    Dashboard,
    Export(Option<String>),
}
impl Mode {
    pub fn new(export: bool) -> Option<Self> {
        if !export {
            return std::env::var_os("PULSE_EXPORT_TOKEN")
                .is_none()
                .then_some(Self::Dashboard);
        }
        let Some(token) = std::env::var_os("PULSE_EXPORT_TOKEN") else {
            return Some(Self::Export(None));
        };
        let token = token.to_str()?;
        // Do not silently turn off access checks when a value is misconfigured.
        if !(16..=256).contains(&token.len())
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
        {
            return None;
        }
        Some(Self::Export(Some(format!("Bearer {token}"))))
    }
}

fn route<'a>(req: &'a str, origin: &str, mode: &Mode) -> Option<&'a str> {
    let mut lines = req.split("\r\n");
    let line = lines.next()?;
    let path = line.strip_prefix("GET ")?.strip_suffix(" HTTP/1.1")?;
    if !path.starts_with('/') || path.contains(' ') {
        return None;
    }
    let endpoint = path.split('?').next()?;
    let mut host = false;
    let mut custom = false;
    let mut browser = false;
    let mut auth = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (k, v) = line.split_once(':')?;
        if !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        let v = v.trim();
        if k.eq_ignore_ascii_case("host") {
            if host || v != origin.strip_prefix("http://")? {
                return None;
            }
            host = true;
        }
        if k.eq_ignore_ascii_case("origin") {
            browser = true;
            if v != origin {
                return None;
            }
        }
        if k.eq_ignore_ascii_case("sec-fetch-site") {
            browser = true;
            if (endpoint.starts_with("/api/") || endpoint == "/metrics") && v != "same-origin" {
                return None;
            }
        }
        if k.eq_ignore_ascii_case("authorization") && auth.replace(v).is_some() {
            return None;
        }
        if k.eq_ignore_ascii_case("x-pulse") && v == "1" {
            custom = true
        }
        if k.eq_ignore_ascii_case("transfer-encoding")
            || k.eq_ignore_ascii_case("content-length") && v != "0"
        {
            return None;
        }
    }
    if !host {
        return None;
    }
    if let Mode::Export(Some(expected)) = mode {
        if endpoint != "/health" {
            let actual = auth?.as_bytes();
            if actual.len() != expected.len()
                || actual
                    .iter()
                    .zip(expected.as_bytes())
                    .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                    != 0
            {
                return None;
            }
            custom = true;
        }
    }
    if (endpoint.starts_with("/api/") || endpoint == "/metrics" && browser) && !custom {
        return None;
    }
    Some(path)
}
fn query(q: &str, key: &str) -> u64 {
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0)
}
fn respond(
    s: &mut TcpStream,
    origin: &str,
    feed: &RwLock<Feed>,
    contact: &AtomicU64,
    start: Instant,
    buf: &mut String,
    mode: &Mode,
) -> Result<()> {
    let mut bytes = [0; 8192];
    let mut len = 0;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    let deadline = Instant::now() + Duration::from_millis(500);
    while len < bytes.len() {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        s.set_read_timeout(Some(left))?;
        let n = s.read(&mut bytes[len..])?;
        if n == 0 {
            return Ok(());
        }
        len += n;
        if bytes[..len].ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !bytes[..len].ends_with(b"\r\n\r\n") {
        return Ok(());
    }
    let Some(target) = std::str::from_utf8(&bytes[..len])
        .ok()
        .and_then(|r| route(r, origin, mode))
    else {
        return reply(s, "403 Forbidden", "text/plain", b"", false);
    };
    let (path, q) = target.split_once('?').unwrap_or((target, ""));
    let dashboard = matches!(mode, Mode::Dashboard);
    let json = "application/json; charset=utf-8";
    let metrics = "text/plain; version=0.0.4; charset=utf-8";
    let (mime, data): (&str, &[u8]) = match path {
        "/" if dashboard => ("text/html; charset=utf-8", asset!("index.html")),
        "/ui.css" if dashboard => ("text/css; charset=utf-8", asset!("ui.css")),
        "/app.js" if dashboard => ("text/javascript; charset=utf-8", asset!("app.js")),
        "/mark.svg" if dashboard => ("image/svg+xml", asset!("mark.svg")),
        "/health" => {
            return reply(
                s,
                "200 OK",
                "text/plain",
                if dashboard {
                    b"pulse-v2"
                } else {
                    b"pulse-export-v1"
                },
                false,
            )
        }
        _ => {
            let kind = match path {
                "/api/live" if dashboard => None,
                "/api/v1/snapshot" => Some(View::Snapshot),
                "/api/v1/gpus" => Some(View::Gpus),
                "/api/v1/sessions" => Some(View::Sessions),
                "/metrics" => Some(View::Metrics),
                _ => return reply(s, "404 Not Found", "text/plain", b"", false),
            };
            contact.store(start.elapsed().as_secs(), Ordering::Relaxed);
            {
                let frame = feed.read().unwrap();
                match kind {
                    Some(view) => frame.api.render(view, buf),
                    None => frame.response(query(q, "epoch"), query(q, "after"), buf),
                }
            }
            let result = reply(
                s,
                "200 OK",
                if path == "/metrics" { metrics } else { json },
                buf.as_bytes(),
                false,
            );
            if buf.capacity() > 128 * 1024 {
                *buf = String::new()
            }
            return result;
        }
    };
    reply(s, "200 OK", mime, data, true)
}
pub fn serve(
    listener: TcpListener,
    origin: String,
    feed: Arc<RwLock<Feed>>,
    contact: Arc<AtomicU64>,
    start: Instant,
    headless: bool,
    mode: Mode,
) {
    if !headless {
        crate::launch(&origin)
    }
    let mut buf = String::new();
    for mut stream in listener.incoming().flatten() {
        let _ = respond(
            &mut stream,
            &origin,
            &feed,
            &contact,
            start,
            &mut buf,
            &mode,
        );
    }
}
pub fn running(port: u16) -> bool {
    let probe = || -> Result<bool> {
        let mut s =
            TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(1))?;
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        write!(
            s,
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut data = Vec::new();
        s.take(1024).read_to_end(&mut data)?;
        Ok(data.ends_with(b"\r\n\r\npulse-v2"))
    };
    probe().unwrap_or_default()
}
#[test]
fn origin_checks() {
    let origin = "http://127.0.0.1:49731";
    let req = "GET /api/live HTTP/1.1\r\nHost: 127.0.0.1:49731\r\nX-Pulse: 1\r\n";
    assert_eq!(route(req, origin, &Mode::Dashboard), Some("/api/live"));
    for bad in [
        req.replace("GET", "POST"),
        req.replace("127.0.0.1", "test.invalid"),
        req.replace("X-Pulse", "Bad"),
        format!("{req}Origin: https://example.invalid\r\n"),
        format!("{req}Host: 127.0.0.1:49731\r\n"),
    ] {
        assert!(route(&bad, origin, &Mode::Dashboard).is_none());
    }
}
#[test]
fn scrape_and_export_access() {
    let origin = "http://127.0.0.1:49731";
    let req = "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1:49731\r\n";
    let protected = Mode::Export(Some("Bearer test-only-123456789".into()));
    assert_eq!(route(req, origin, &Mode::Dashboard), Some("/metrics"));
    assert!(route(req, origin, &protected).is_none());
    for extra in [
        "Origin: https://example.invalid",
        "Sec-Fetch-Site: cross-site",
        "Sec-Fetch-Site: none",
        "Transfer-Encoding: chunked",
    ] {
        assert!(route(&format!("{req}{extra}\r\n"), origin, &Mode::Dashboard).is_none());
    }
    let req = req.replace("/metrics", "/api/v1/snapshot");
    let auth = "Authorization: Bearer test-only-123456789\r\n";
    assert_eq!(
        route(&format!("{req}{auth}"), origin, &protected),
        Some("/api/v1/snapshot")
    );
    for extra in [
        String::new(),
        "X-Pulse: 1\r\n".into(),
        auth.replace("789", "788"),
        format!("{auth}{auth}"),
        format!("{auth}Origin: null\r\n"),
    ] {
        assert!(route(&format!("{req}{extra}"), origin, &protected).is_none());
    }
}
