//! The phone remote: a tiny web server on the local network that serves one
//! page with transport buttons and the counter. A phone opens it by scanning
//! a QR code with the address and a secret; every request but the page itself
//! needs that secret, so nobody else on the network can drive the deck.
//!
//! Plain HTTP/1.1 on std's TCP, one short-lived thread per connection, every
//! connection closed after one answer. No internet needed: a phone and the Mac
//! on the same Wi-Fi (or on the Mac's own network, see `wifi`) are enough.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tape_core::remote::Remote;

/// Ports tried in order; the first free one is used.
pub const PORTS: std::ops::RangeInclusive<u16> = 7474..=7484;

const PAGE: &str = include_str!("remote.html");
/// The home-screen icon, for "Add to Home Screen".
const ICON: &[u8] = include_bytes!("../../../web/public/apple-touch-icon.png");
/// A tiny silent video: playing it keeps a phone's screen on where the page
/// can't ask for that (plain http over Wi-Fi isn't a "secure" page).
const AWAKE: &[u8] = include_bytes!("../../../assets/awake.mp4");
/// Commands not collected yet are dropped past this many.
const QUEUE_MAX: usize = 32;
/// Longest request read (the phone's requests are a few hundred bytes).
const REQUEST_MAX: usize = 8 * 1024;

struct State {
    token: String,
    events: Mutex<VecDeque<Remote>>,
    /// The JSON the page polls for: counter, transport, locate points.
    status: Mutex<String>,
    /// When a phone last asked for the status.
    seen: Mutex<Option<Instant>>,
    quit: AtomicBool,
}

/// The phone remote's server; stops when dropped.
pub struct WebRemote {
    state: Arc<State>,
    port: u16,
    thread: Option<JoinHandle<()>>,
}

impl WebRemote {
    /// Start serving on all interfaces, on the first free port in `PORTS`.
    pub fn start(token: &str) -> Result<Self, String> {
        let listener = PORTS
            .clone()
            .find_map(|p| TcpListener::bind((Ipv4Addr::UNSPECIFIED, p)).ok())
            .ok_or_else(|| format!("ports {}–{} are all in use", PORTS.start(), PORTS.end()))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let state = Arc::new(State {
            token: token.to_string(),
            events: Mutex::new(VecDeque::new()),
            status: Mutex::new("{}".into()),
            seen: Mutex::new(None),
            quit: AtomicBool::new(false),
        });
        let st = state.clone();
        let thread = std::thread::Builder::new()
            .name("tape-web".into())
            .spawn(move || {
                // Sleeps in accept until a phone connects: no polling. Drop
                // wakes it with a connection of its own.
                for stream in listener.incoming() {
                    if st.quit.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = stream else {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    };
                    let st = st.clone();
                    let _ = std::thread::Builder::new().name("tape-web-conn".into()).spawn(move || serve(stream, &st));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(WebRemote { state, port, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The address a phone opens, with the secret, for `ip`.
    pub fn url(&self, ip: Ipv4Addr) -> String {
        format!("http://{ip}:{}/?k={}", self.port, self.state.token)
    }

    /// Commands pressed on the phone since the last call.
    pub fn take(&self) -> Vec<Remote> {
        lock(&self.state.events).drain(..).collect()
    }

    /// What the page shows: a JSON object (see `remote.html`).
    pub fn set_status(&self, json: String) {
        *lock(&self.state.status) = json;
    }

    /// Whether a phone has the page open (it polls several times a second).
    pub fn phone_connected(&self) -> bool {
        lock(&self.state.seen).is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }
}

impl Drop for WebRemote {
    fn drop(&mut self) {
        self.state.quit.store(true, Ordering::Release);
        // Wake the accept: if that fails, leave the thread rather than hang.
        let woke = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_secs(1)).is_ok();
        if let Some(t) = self.thread.take()
            && woke
        {
            let _ = t.join();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new random secret for the remote's address: 96 bits as hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 12];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok();
    if !ok {
        // Not expected on macOS; still never a fixed secret.
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        bytes.copy_from_slice(&(t ^ ((std::process::id() as u128) << 64)).to_le_bytes()[..12]);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// This Mac's IPv4 addresses a phone could reach, best first: real network
/// addresses, then self-assigned ones (169.254, as on the Mac's own Wi-Fi
/// network), with Wi-Fi and Ethernet (`en…`) before others. No loopback.
pub fn addresses() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, freed below; entries are read only while it lives.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return out;
    }
    let mut p = list;
    while !p.is_null() {
        let ifa = unsafe { &*p };
        p = ifa.ifa_next;
        let up = ifa.ifa_flags & (libc::IFF_UP as u32) != 0;
        let loopback = ifa.ifa_flags & (libc::IFF_LOOPBACK as u32) != 0;
        if !up || loopback || ifa.ifa_addr.is_null() || unsafe { (*ifa.ifa_addr).sa_family } as i32 != libc::AF_INET {
            continue;
        }
        let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
        let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
        let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
        out.push((name, ip));
    }
    unsafe { libc::freeifaddrs(list) };
    out.sort_by_key(|(name, ip)| (ip.is_link_local(), !name.starts_with("en"), name.clone()));
    out
}

/// Answer one connection: read the request, answer, close.
fn serve(mut stream: TcpStream, st: &State) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < REQUEST_MAX {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let (status, kind, body) = respond(&String::from_utf8_lossy(&buf), st);
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

/// The answer to a request: (status line, content type, body).
fn respond(request: &str, st: &State) -> (&'static str, &'static str, Vec<u8>) {
    const TEXT: &str = "text/plain; charset=utf-8";
    let mut words = request.lines().next().unwrap_or("").split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let param = |name: &str| {
        query.split('&').find_map(|kv| kv.strip_prefix(name).and_then(|v| v.strip_prefix('='))).unwrap_or("")
    };
    match (method, path) {
        ("GET", "/") => ("200 OK", "text/html; charset=utf-8", PAGE.into()),
        ("GET", "/icon.png") => ("200 OK", "image/png", ICON.into()),
        ("GET", "/awake.mp4") => ("200 OK", "video/mp4", AWAKE.into()),
        (_, "/state" | "/cmd") if !same(param("k"), &st.token) => {
            ("403 Forbidden", TEXT, b"Scan the QR code in Tejp again (w).".into())
        }
        ("GET", "/state") => {
            *lock(&st.seen) = Some(Instant::now());
            ("200 OK", "application/json", lock(&st.status).clone().into())
        }
        ("POST", "/cmd") => match Remote::from_name(param("c")) {
            Some(cmd) => {
                let mut events = lock(&st.events);
                if events.len() < QUEUE_MAX {
                    events.push_back(cmd);
                }
                ("204 No Content", TEXT, Vec::new())
            }
            None => ("400 Bad Request", TEXT, b"unknown command".into()),
        },
        _ => ("404 Not Found", TEXT, b"not here".into()),
    }
}

/// Compare secrets without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(port: u16, line: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "{line} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        // The head is text; an image or video body need not be.
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn serves_the_page_and_takes_commands_only_with_the_secret() {
        let token = new_token();
        assert_eq!(token.len(), 24);
        let web = WebRemote::start(&token).unwrap();
        let port = web.port();
        assert!(web.url(Ipv4Addr::new(10, 0, 0, 2)).starts_with("http://10.0.0.2:"));

        assert!(request(port, "GET /").contains("<!DOCTYPE html>"));
        assert!(request(port, "GET /icon.png").contains("Content-Type: image/png"));
        assert!(request(port, "GET /awake.mp4").contains("Content-Type: video/mp4"));
        web.set_status(r#"{"pos":5}"#.into());
        assert!(!web.phone_connected());
        assert!(request(port, &format!("GET /state?k={token}")).ends_with(r#"{"pos":5}"#));
        assert!(web.phone_connected());

        assert!(request(port, "POST /cmd?k=wrong&c=play").starts_with("HTTP/1.1 403"));
        assert!(request(port, &format!("GET /cmd?k={token}&c=play")).starts_with("HTTP/1.1 404"), "only POST");
        assert!(request(port, &format!("POST /cmd?k={token}&c=nope")).starts_with("HTTP/1.1 400"));
        assert!(web.take().is_empty());
        assert!(request(port, &format!("POST /cmd?c=play&k={token}")).starts_with("HTTP/1.1 204"));
        assert!(request(port, &format!("POST /cmd?k={token}&c=p2")).starts_with("HTTP/1.1 204"));
        assert_eq!(web.take(), [Remote::Play, Remote::LocatePoint(1)]);
    }

    #[test]
    fn stopping_wakes_the_idle_server_at_once() {
        let web = WebRemote::start(&new_token()).unwrap();
        std::thread::sleep(Duration::from_millis(50)); // asleep in accept
        let t = Instant::now();
        drop(web);
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    }

    #[test]
    fn addresses_skip_loopback() {
        assert!(addresses().iter().all(|(_, ip)| !ip.is_loopback()));
    }
}
