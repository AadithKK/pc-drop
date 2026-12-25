//! The fast way in: over the home network instead of AWDL.
//!
//! The radio's card makes AirDrop slow, and phones don't AirDrop over other
//! networks. But the PC has a cable and the phone has Wi-Fi, so a page served
//! here takes files at whatever those do. A phone gets to it by a code on the
//! PC's screen, which holds the key that every address starts with.
//!
//! It's off until the person switches it on, which also adds the firewall's
//! rule: this program, this port, home networks only. It's plain HTTP, as
//! phones refuse certificates nobody signed, so the Wi-Fi's own encryption is
//! what others on the outside are up against.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use owly_airdrop::driver::staging::Staging;
use owly_airdrop::proto::archive::extract::RelPath;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::time::timeout;

use crate::receive::{Event, Settings};
use crate::ui::Out;
use crate::{offer, random};

/// Where the page is. The firewall's rule names it.
pub const PORT: u16 = 8772;
const KEY_FILE: &str = "home-key.txt";
/// Transfers have numbers of their own, far from AirDrop's.
const FIRST_ID: u64 = 1 << 40;

const MAX_LINE: u64 = 8 << 10;
const MAX_HEADERS: usize = 64;
const MAX_CONNECTIONS: usize = 16;
/// Nothing for this long, and the phone is gone.
const SILENCE: Duration = Duration::from_secs(30);
/// Files that come one by one belong together if the next starts this soon.
const TOGETHER: Duration = Duration::from_millis(1200);
const REPORT_EVERY: u64 = 256 << 10;

/// What happens to a transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// The total is known if the phone said.
    Started { id: u64, name: String, count: usize, total: Option<u64> },
    Progress { id: u64, bytes: u64 },
    /// Everything that came, and how many broke off.
    Done { id: u64, paths: Vec<PathBuf>, broken: usize },
    Failed { id: u64, reason: String },
}

// ---- The key ----

/// The key, made the first time.
pub fn key(data: &Path) -> io::Result<String> {
    let file = data.join(KEY_FILE);
    if let Ok(k) = std::fs::read_to_string(&file)
        && k.len() == 32
        && k.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(k);
    }
    let k: String = random::<16>()?.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(&file, &k)?;
    Ok(k)
}

/// The phones that have the key no longer get in.
pub fn forget_key(data: &Path) {
    let _ = std::fs::remove_file(data.join(KEY_FILE));
}

/// Compares in a time that doesn't tell how much was right.
fn is_key(given: &str, key: &str) -> bool {
    given.len() == key.len() && given.bytes().zip(key.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// This PC's address at home. Nothing is sent to find it out.
fn address() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(a) if a.is_private() => Some(a),
        _ => None,
    }
}

/// The page that shows the code, for this PC's own browser.
pub fn setup_address(key: &str) -> String {
    format!("http://127.0.0.1:{PORT}/{key}/setup")
}

/// Runs PowerShell without a window and returns what it said.
fn powershell(command: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Whether the firewall's rule is there, as the installer leaves it.
pub fn is_firewall_open() -> bool {
    let ask = "(Get-NetFirewallRule -Name 'PCDrop-Home' -ErrorAction SilentlyContinue).Enabled";
    powershell(ask).as_deref() == Some("True")
}

/// Windows takes the network for a public one, where nobody is let in.
fn is_public() -> bool {
    let ask = "(Get-NetConnectionProfile | Where-Object IPv4Connectivity -eq 'Internet').NetworkCategory";
    powershell(ask).is_some_and(|s| s.contains("Public") && !s.contains("Private"))
}

/// Lets this program be reached on its port from the home network, which
/// Windows asks the person about. Returns whether they said yes.
pub fn open_firewall() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};

    let Ok(program) = std::env::current_exe() else {
        return false;
    };
    let arguments = crate::wide(rule(&program.to_string_lossy()));
    let (verb, shell) = (crate::wide("runas"), crate::wide("powershell.exe"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: shell.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: 0,
        ..Default::default()
    };
    let mut code = 1;
    // SAFETY: a whole structure with zero-terminated strings, and a process
    // handle that's closed after its use.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return false;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    code == 0
}

fn rule(program: &str) -> String {
    let program = program.replace('\'', "''");
    format!(
        "-NoProfile -NonInteractive -Command \"$ErrorActionPreference='Stop'; \
         Get-NetFirewallRule -Name 'PCDrop-Home' -ErrorAction SilentlyContinue | Remove-NetFirewallRule; \
         New-NetFirewallRule -Name 'PCDrop-Home' -DisplayName 'PC Drop (fast send at home)' \
         -Direction Inbound -Action Allow -Program '{program}' -Protocol TCP -LocalPort {PORT} \
         -RemoteAddress LocalSubnet -Profile Private | Out-Null\""
    )
}

// ---- The server ----

/// Runs until it's dropped.
pub struct Server {
    _stop: oneshot::Sender<()>,
    home: Arc<Home>,
    pub port: u16,
}

impl Server {
    pub fn start(settings: &Settings, key: String, port: u16, out: Arc<Out>) -> io::Result<Server> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (stop, stopped) = oneshot::channel::<()>();
        let home = Arc::new(Home {
            name: settings.name.clone(),
            inbox: settings.inbox.clone(),
            key,
            port,
            out,
            batch: Mutex::new(None),
            stopped: AtomicU64::new(0),
        });
        let same = home.clone();
        std::thread::Builder::new().name("home".into()).spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => rt,
                Err(e) => return tracing::error!("no runtime for the home network: {e}"),
            };
            rt.block_on(async {
                tokio::select! {
                    r = home.run(listener) => tracing::error!("the home network's page ended: {r:?}"),
                    _ = stopped => {}
                }
            });
            rt.shutdown_timeout(Duration::from_secs(1));
        })?;
        tracing::info!("taking files from the home network on port {port}");
        Ok(Server { _stop: stop, home: same, port })
    }

    /// Breaks a transfer off.
    pub fn stop(&self, id: u64) {
        self.home.stopped.store(id, Ordering::Relaxed);
    }
}

/// Files that came together.
struct Batch {
    id: u64,
    /// As the phone's page names it. Other senders don't.
    name: Option<String>,
    expected: usize,
    active: usize,
    ended: usize,
    bytes: u64,
    reported: u64,
    paths: Vec<PathBuf>,
    broken: usize,
    reason: String,
    /// Counts what happens, to see whether anything did since.
    ticks: u64,
}

struct Home {
    name: String,
    inbox: PathBuf,
    key: String,
    port: u16,
    out: Arc<Out>,
    batch: Mutex<Option<Batch>>,
    /// The one the person broke off.
    stopped: AtomicU64,
}

struct Request {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        found.map(|(_, v)| v.as_str())
    }

    fn query(&self, name: &str) -> Option<&str> {
        self.query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

async fn line(from: &mut (impl AsyncBufRead + Unpin)) -> io::Result<String> {
    let mut l = Vec::new();
    timeout(SILENCE, from.take(MAX_LINE).read_until(b'\n', &mut l)).await??;
    if l.pop() != Some(b'\n') {
        return Err(if l.is_empty() { io::ErrorKind::UnexpectedEof.into() } else { bad("a line too long") });
    }
    if l.last() == Some(&b'\r') {
        l.pop();
    }
    String::from_utf8(l).map_err(|_| bad("not text"))
}

async fn read_request(from: &mut (impl AsyncBufRead + Unpin)) -> io::Result<Request> {
    let first = line(from).await?;
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some(v)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(bad("not a request"));
    };
    if !v.starts_with("HTTP/1.") {
        return Err(bad("not HTTP"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut r = Request {
        method: method.into(),
        path: path.into(),
        query: query.into(),
        headers: Vec::new(),
    };
    loop {
        let l = line(from).await?;
        if l.is_empty() {
            return Ok(r);
        }
        let (name, value) = l.split_once(':').ok_or_else(|| bad("a bad header"))?;
        r.headers.push((name.into(), value.trim().into()));
        if r.headers.len() > MAX_HEADERS {
            return Err(bad("too many headers"));
        }
    }
}

/// How much body is left.
enum Body {
    Length(u64),
    /// In pieces, with this much left of the current one.
    Chunked { left: u64, first: bool },
}

impl Body {
    fn of(r: &Request) -> io::Result<Body> {
        match (r.header("transfer-encoding"), r.header("content-length")) {
            (Some(t), None) if t.eq_ignore_ascii_case("chunked") => Ok(Body::Chunked { left: 0, first: true }),
            (None, Some(n)) if n.bytes().all(|b| b.is_ascii_digit()) => {
                Ok(Body::Length(n.parse().map_err(|_| bad("a bad length"))?))
            }
            _ => Err(bad("no length")),
        }
    }

    /// The next part of it, 0 at the end.
    async fn read(&mut self, from: &mut (impl AsyncBufRead + Unpin), to: &mut [u8]) -> io::Result<usize> {
        if let Body::Chunked { left: left @ 0, first } = self {
            if !std::mem::replace(first, false) && !line(from).await?.is_empty() {
                return Err(bad("a bad chunk"));
            }
            let size = line(from).await?;
            let size = size.split(';').next().unwrap_or("").trim();
            *left = u64::from_str_radix(size, 16).map_err(|_| bad("a bad chunk"))?;
            if *left == 0 {
                while !line(from).await?.is_empty() {}
                *self = Body::Length(0);
            }
        }
        let (Body::Length(left) | Body::Chunked { left, .. }) = self;
        if *left == 0 {
            return Ok(0);
        }
        let most = to.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
        let n = timeout(SILENCE, from.read(&mut to[..most])).await??;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        *left -= n as u64;
        Ok(n)
    }
}

async fn respond(to: &mut (impl AsyncWrite + Unpin), status: &str, kind: &str, body: &str) -> io::Result<()> {
    let close = if status.starts_with('2') { "" } else { "Connection: close\r\n" };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\n{close}\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n\
         X-Content-Type-Options: nosniff\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
        body.len()
    );
    to.write_all(head.as_bytes()).await?;
    to.write_all(body.as_bytes()).await?;
    to.flush().await
}

fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = |at: usize| b.get(at).and_then(|&c| (c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a file is, by how it starts, for those that come without a name.
fn extension(start: &[u8], kind: &str) -> &'static str {
    let brand = if start.get(4..8) == Some(b"ftyp") { start.get(8..12) } else { None };
    match (start, brand) {
        (_, Some(b"heic" | b"heix" | b"mif1" | b"msf1" | b"heim" | b"heis")) => "heic",
        (_, Some(b"qt  ")) => "mov",
        (_, Some(_)) => "mp4",
        ([0xff, 0xd8, 0xff, ..], _) => "jpg",
        ([0x89, b'P', b'N', b'G', ..], _) => "png",
        ([b'G', b'I', b'F', b'8', ..], _) => "gif",
        ([b'%', b'P', b'D', b'F', ..], _) => "pdf",
        ([b'P', b'K', 3, 4, ..], _) => "zip",
        _ if kind.starts_with("text/plain") => "txt",
        _ => "bin",
    }
}

/// A name that's safe to create.
fn file_name(wanted: &str, start: &[u8], kind: &str) -> RelPath {
    let wanted = wanted.rsplit(['/', '\\']).next().unwrap_or("");
    let mut name = offer::clean(wanted, 120).trim().to_owned();
    if name.is_empty() {
        name = "From iPhone".into();
    }
    if !name.contains('.') {
        name = format!("{name}.{}", extension(start, kind));
    }
    RelPath::file_name(&name).unwrap_or_else(|_| {
        let name = format!("From iPhone.{}", extension(start, kind));
        RelPath::file_name(&name).expect("a plain name")
    })
}

impl Home {
    async fn run(self: &Arc<Self>, listener: std::net::TcpListener) -> io::Result<()> {
        let listener = TcpListener::from_std(listener)?;
        let room = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            let (stream, from) = match listener.accept().await {
                Ok(c) => c,
                Err(e) => {
                    tracing::debug!("no connection: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            // Whatever the firewall says.
            let near = |a: IpAddr| matches!(a, IpAddr::V4(a) if a.is_private() || a.is_loopback());
            let Ok(permit) = room.clone().try_acquire_owned() else { continue };
            if !near(from.ip()) {
                continue;
            }
            let home = self.clone();
            tokio::spawn(async move {
                if let Err(e) = home.serve(stream, from).await {
                    tracing::debug!("the home network: {e}");
                }
                drop(permit);
            });
        }
    }

    async fn serve(self: &Arc<Self>, stream: TcpStream, from: SocketAddr) -> io::Result<()> {
        let _ = stream.set_nodelay(true);
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::with_capacity(256 << 10, read);
        loop {
            let r = match read_request(&mut read).await {
                Ok(r) => r,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    return respond(&mut write, "400 Bad Request", "text/plain", "").await;
                }
                Err(_) => return Ok(()),
            };
            let mut parts = r.path.trim_start_matches('/').splitn(2, '/');
            let (key, what) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            if !is_key(key, &self.key) {
                return respond(&mut write, "404 Not Found", "text/plain", "").await;
            }
            match (r.method.as_str(), what) {
                ("GET", "") => respond(&mut write, "200 OK", "text/html", &self.page()).await?,
                ("GET", "ping") => respond(&mut write, "200 OK", "text/plain", "here").await?,
                ("GET", "setup") if from.ip().is_loopback() => {
                    let public = tokio::task::spawn_blocking(is_public).await.unwrap_or(false);
                    respond(&mut write, "200 OK", "text/html", &self.setup_page(public)).await?;
                }
                ("POST" | "PUT", "send") => {
                    let Ok(body) = Body::of(&r) else {
                        return respond(&mut write, "411 Length Required", "text/plain", "").await;
                    };
                    if r.header("expect").is_some() {
                        write.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
                    }
                    match self.take(&r, body, &mut read).await {
                        Ok(()) => respond(&mut write, "200 OK", "text/plain", "saved").await?,
                        Err(e) => {
                            tracing::warn!("a file from the home network broke off: {e}");
                            let why = "It didn’t arrive.";
                            return respond(&mut write, "500 Internal Server Error", "text/plain", why).await;
                        }
                    }
                }
                _ => return respond(&mut write, "404 Not Found", "text/plain", "").await,
            }
        }
    }

    // ---- Taking files ----

    async fn take(
        self: &Arc<Self>,
        r: &Request,
        mut body: Body,
        from: &mut (impl AsyncBufRead + Unpin),
    ) -> io::Result<()> {
        let mut buf = vec![0; 256 << 10];
        // Enough to tell what it is.
        let mut have = 0;
        while have < 16 {
            match body.read(from, &mut buf[have..]).await? {
                0 => break,
                n => have += n,
            }
        }
        if have == 0 {
            return Err(bad("an empty file"));
        }
        let name = file_name(
            &percent_decoded(r.header("x-name").unwrap_or("")),
            &buf[..have],
            r.header("content-type").unwrap_or(""),
        );
        let size = match &body {
            Body::Length(left) => Some(have as u64 + left),
            Body::Chunked { .. } => None,
        };
        let id = self.begin(r, &name.to_string(), size);
        // Dropped with the connection, this still counts as broken off.
        let mut part = Part { home: self.clone(), id, result: Err("the phone stopped".into()) };
        let saved = async {
            let mut staging = Staging::new(&self.inbox).await?;
            staging.create_file(&name).await?;
            while have > 0 {
                staging.write(&buf[..have]).await?;
                self.progress(id, have as u64)?;
                have = body.read(from, &mut buf).await?;
            }
            staging.finish().await
        };
        match saved.await {
            Ok(paths) => {
                part.result = Ok(paths);
                Ok(())
            }
            Err(e) => {
                part.result = Err(e.to_string());
                Err(e)
            }
        }
    }

    fn batch(&self) -> std::sync::MutexGuard<'_, Option<Batch>> {
        self.batch.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, news: News) {
        (self.out)(Event::Home(news));
    }

    /// One more file, in a new batch if it doesn't belong to the last.
    fn begin(&self, r: &Request, name: &str, size: Option<u64>) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(FIRST_ID);
        let given = r.query("batch").map(str::to_owned);
        let number = |what| r.query(what).and_then(|n| n.parse::<u64>().ok());
        let mut batch = self.batch();
        if let Some(b) = &mut *batch
            && b.name == given
        {
            b.active += 1;
            b.ticks += 1;
            return b.id;
        }
        if let Some(old) = batch.take() {
            self.finish(old);
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let expected = if given.is_some() { number("count").unwrap_or(1).clamp(1, 10_000) as usize } else { 0 };
        *batch = Some(Batch {
            id,
            name: given,
            expected,
            active: 1,
            ended: 0,
            bytes: 0,
            reported: 0,
            paths: Vec::new(),
            broken: 0,
            reason: String::new(),
            ticks: 0,
        });
        self.tell(News::Started {
            id,
            name: name.into(),
            count: expected.max(1),
            total: if expected > 0 { number("total").or(size) } else { None },
        });
        id
    }

    fn progress(&self, id: u64, bytes: u64) -> io::Result<()> {
        if self.stopped.load(Ordering::Relaxed) == id {
            return Err(io::Error::other("stopped on the PC"));
        }
        let mut batch = self.batch();
        if let Some(b) = batch.as_mut().filter(|b| b.id == id) {
            b.bytes += bytes;
            if b.bytes >= b.reported + REPORT_EVERY {
                b.reported = b.bytes;
                self.tell(News::Progress { id, bytes: b.bytes });
            }
        }
        Ok(())
    }

    fn end(self: &Arc<Self>, id: u64, result: Result<Vec<PathBuf>, String>) {
        let mut batch = self.batch();
        let Some(b) = batch.as_mut().filter(|b| b.id == id) else {
            // Another batch has begun since. The file is there all the same.
            return;
        };
        (b.active, b.ended, b.ticks) = (b.active - 1, b.ended + 1, b.ticks + 1);
        match result {
            Ok(paths) => b.paths.extend(paths),
            Err(why) => (b.broken, b.reason) = (b.broken + 1, why),
        }
        if b.active > 0 {
            return;
        }
        if b.expected > 0 && b.ended >= b.expected {
            let b = batch.take().expect("just seen");
            return self.finish(b);
        }
        // The next may be on its way. A page says how many it has, so for the
        // rest of those it's worth waiting longer.
        let wait = if b.expected > 0 { TOGETHER * 8 } else { TOGETHER };
        let (home, ticks) = (self.clone(), b.ticks);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let mut batch = home.batch();
            if batch.as_ref().is_some_and(|b| b.id == id && b.ticks == ticks) {
                let b = batch.take().expect("just seen");
                home.finish(b);
            }
        });
    }

    fn finish(&self, b: Batch) {
        self.tell(if b.paths.is_empty() {
            News::Failed { id: b.id, reason: b.reason }
        } else {
            News::Done { id: b.id, paths: b.paths, broken: b.broken.max(b.expected.saturating_sub(b.ended)) }
        });
    }

    // ---- Pages ----

    fn page(&self) -> String {
        include_str!("home/phone.html")
            .replace("{{name}}", &escaped(&self.name))
            .replace("{{key}}", &self.key)
            .replace("{{port}}", &self.port.to_string())
    }

    fn setup_page(&self, public: bool) -> String {
        let host = address().map_or_else(|| format!("{}.local", self.name), |a| a.to_string());
        let link = format!("http://{host}:{}/{}/", self.port, self.key);
        include_str!("home/setup.html")
            .replace("{{name}}", &escaped(&self.name))
            .replace("{{public}}", if public { "" } else { "hidden" })
            .replace("{{link}}", &escaped(&link))
            .replace("{{code}}", &code(&link))
    }
}

struct Part {
    home: Arc<Home>,
    id: u64,
    result: Result<Vec<PathBuf>, String>,
}

impl Drop for Part {
    fn drop(&mut self) {
        let result = std::mem::replace(&mut self.result, Ok(Vec::new()));
        self.home.end(self.id, result);
    }
}

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// The link as a code for the camera, with the white edge it needs.
fn code(link: &str) -> String {
    use qrcodegen::{QrCode, QrCodeEcc};
    let Ok(qr) = QrCode::encode_text(link, QrCodeEcc::Medium) else {
        return String::new();
    };
    let (n, mut path) = (qr.size(), String::new());
    for y in 0..n {
        for x in (0..n).filter(|&x| qr.get_module(x, y)) {
            path += &format!("M{} {}h1v1h-1z", x + 4, y + 4);
        }
    }
    let side = n + 8;
    format!(
        "<svg viewBox=\"0 0 {side} {side}\" role=\"img\" aria-label=\"Code to scan\" shape-rendering=\"crispEdges\">\
         <path fill=\"#fff\" d=\"M0 0h{side}v{side}H0z\"/><path fill=\"#000\" d=\"{path}\"/></svg>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe() {
        let name = |n: &str| file_name(n, b"\xff\xd8\xff\xe0", "").to_string();
        assert_eq!(name("IMG_1.HEIC"), "IMG_1.HEIC");
        assert_eq!(name("../../a.jpg"), "a.jpg");
        assert_eq!(name("C:\\x\\b.jpg"), "b.jpg");
        assert_eq!(name(".."), "From iPhone.jpg");
        assert_eq!(name(""), "From iPhone.jpg");
        assert_eq!(name("IMG_2"), "IMG_2.jpg");
        assert_eq!(name("a:b.jpg"), "a_b.jpg");
        assert_eq!(percent_decoded("a%20b%E2%80%99%zz%4"), "a b’%zz%4");
        assert_eq!(extension(b"\0\0\0\x18ftypheic", ""), "heic");
        assert_eq!(extension(b"\0\0\0\x14ftypqt  ", ""), "mov");
    }

    #[test]
    fn keeps_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let k = key(dir.path()).unwrap();
        assert_eq!((k.len(), key(dir.path()).unwrap()), (32, k.clone()));
        assert!(is_key(&k, &k) && !is_key("", &k) && !is_key(&k[1..], &k));
        forget_key(dir.path());
        assert_ne!(key(dir.path()).unwrap(), k);
    }
}
