//! A rehearsal without a radio: the real app with its pop-up on the real
//! screen, and a pretend iPhone on this PC that sends as slowly as a real
//! one. Clicks through everything, takes pictures and checks what arrived.
//!
//! `cargo run -p pcdrop --example preview -- <folder>`
//!
//! The folder has a `photo.jpg` to send and a `preview.jp2` to show for it.
//! With the name of a program as a second argument, such as `charmap.exe`, it
//! only sends a file of type `.pcdroptest`, which has to open with that one,
//! and checks that it comes to the front.
//!
//! A window with a pattern lies under the pop-up, so nothing else on the
//! screen gets into the pictures.

use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use owly_airdrop::driver::receiver::{Options, Receiver, ReceiverEvent};
use owly_airdrop::driver::sender::{Payload, Sender};
use owly_airdrop::driver::tls::Identity;
use owly_airdrop::proto::{receiver, sender};
use pcdrop::receive::{Event, Settings, State};
use pcdrop::trust::{Proof, Trusted};
use pcdrop::ui::behind::HOLD;
use pcdrop::ui::{Out, POPUP_CLASS, Prefs};
use tokio::time::sleep;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateBitmap, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, GetWindowRect, IsWindowVisible, MSG,
    PostMessageW, SPI_GETWORKAREA, STM_SETIMAGE, SendMessageW, SetWindowDisplayAffinity,
    SystemParametersInfoW, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_CLOSE, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

#[path = "../tests/slow/mod.rs"]
mod slow;
use slow::Slow;

/// Where buttons are, in 1/96 inch from the glass's lower right corner.
const ALWAYS: (f32, f32) = (74.0, 29.0);
const DECLINE: (f32, f32) = (275.0, 29.0);
const STOP: (f32, f32) = (36.0, 38.0);
const ANYWHERE: (f32, f32) = (150.0, 30.0);

/// Whether the pretend iPhone shows its record.
static RECORD: AtomicBool = AtomicBool::new(false);
const MINE: &[u8] = include_bytes!("../tests/trust/mine.der");

struct Stage {
    shots: PathBuf,
    addr: std::net::SocketAddrV6,
    inbox: PathBuf,
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let shots = PathBuf::from(args.next().expect("a folder"));
    let opened = args.next().map(PathBuf::from);
    let scratch = tempfile::tempdir().unwrap();
    let settings = Settings {
        name: "Preview PC".into(),
        inbox: scratch.path().join("inbox"),
        data: scratch.path().join("data"),
    };
    std::fs::create_dir_all(&settings.data).unwrap();
    // Nobody wants a rehearsal's noise, or its photos opened.
    let prefs = Prefs {
        sounds: false,
        open: opened.is_some(),
        home: false,
    };
    prefs.save(&settings.data);
    pcdrop::install_crypto();
    let phone = Identity::generate().unwrap();
    if opened.is_some() {
        let mut t = Trusted::default();
        t.add("Alex’s iPhone", &Proof::of(Some(&phone.cert), None));
        t.save(&settings.data);
    }
    let folder = scratch.path().to_owned();
    if opened.is_none() {
        std::thread::spawn(ground);
        std::thread::sleep(Duration::from_millis(400));
    }

    let result = Arc::new(std::sync::Mutex::new(None));
    let done = result.clone();
    let log = settings.data.join("app.log");
    let show = opened.is_none();
    pcdrop::ui::run_with(settings, show, move |settings, _visible, out| async move {
        let run = tokio::spawn(rehearse(settings, out, shots, folder, opened, phone));
        *done.lock().unwrap() = Some(run.await);
        // SAFETY: a message to this app's own window.
        unsafe { PostMessageW(find("PCDrop.Window"), WM_CLOSE, 0, 0) };
    })
    .unwrap();
    let log = std::fs::read_to_string(log).unwrap_or_default();
    for l in log.lines().filter(|l| ["ERROR", "WARN", "device", "behind", "sight"].iter().any(|w| l.contains(w))) {
        println!("  {l}");
    }
    result.lock().unwrap().take().expect("it ran").expect("it worked");
    println!("all as it should be");
}

async fn rehearse(
    settings: Settings,
    out: Arc<Out>,
    shots: PathBuf,
    folder: PathBuf,
    opened: Option<PathBuf>,
    phone: Identity,
) {
    out(Event::State(State::Ready { nearby: 2 }));
    let identity = Identity::load_or_generate(&settings.data).unwrap();
    let options = Options::new(receiver::Config::new(&settings.name), settings.inbox.clone());
    let local = std::net::SocketAddrV6::new(std::net::Ipv6Addr::LOCALHOST, 0, 0, 0);
    let (receiver, mut events) = Receiver::bind(local, &identity, options).await.unwrap();
    let s = Stage {
        addr: receiver.local_addr().unwrap(),
        shots: shots.clone(),
        inbox: settings.inbox,
    };
    tokio::spawn(receiver.run());
    let icon = std::fs::read(shots.join("preview.jp2")).unwrap();
    tokio::spawn(async move {
        while let Some(mut e) = events.recv().await {
            if let ReceiverEvent::Request(r) = &mut e {
                if format!("{:?}", r.ask.offer).contains("jpg") {
                    r.ask.file_icon = Some(icon.clone());
                }
                if RECORD.load(Ordering::Relaxed) {
                    r.ask.sender_record = Some(MINE.to_vec());
                }
            }
            out(Event::Receiver(e));
        }
    });
    let photo = shots.join("photo.jpg");
    let size = std::fs::metadata(&photo).unwrap().len() as usize;
    let send = || Payload::Files(vec![photo.clone()]);
    let ms = Duration::from_millis;

    if let Some(opened) = opened {
        let file = folder.join("hello there.pcdroptest");
        std::fs::write(&file, vec![9; 40_000]).unwrap();
        let (sent, _slow) = s.send(Payload::Files(vec![file]), size, Some(&phone)).await;
        let start = Instant::now();
        let want = opened.to_string_lossy().to_lowercase();
        let mut there = 0;
        while there < 10 {
            let front = in_front();
            there = if front.ends_with(&want) { there + 1 } else { 0 };
            assert!(start.elapsed() < Duration::from_secs(10), "in front: {front}");
            sleep(ms(50)).await;
        }
        assert!(sent.await.unwrap().starts_with("Ok"));
        println!("what arrives is opened in front, without a click");
        s.wait(false).await;
        return;
    }

    s.wait(true).await;
    sleep(ms(1200)).await;
    s.shot("1-hello").await;
    s.wait(false).await;
    println!("it says it's on, and goes by itself");

    // Never seen before.
    RECORD.store(true, Ordering::Relaxed);
    let (sent, _slow) = s.send(send(), size, Some(&phone)).await;
    s.wait(true).await;
    sleep(ms(1300)).await;
    s.shot("2-ask").await;
    s.click(DECLINE).await;
    assert!(sent.await.unwrap().contains("Declined"));
    s.wait(false).await;
    println!("declining works");

    // The one click there is.
    let (sent, _slow) = s.send(send(), size / 5, Some(&phone)).await;
    s.wait(true).await;
    sleep(ms(1200)).await;
    s.click(ALWAYS).await;
    sleep(ms(3200)).await;
    s.shot("3-moving").await;
    let answer = sent.await.unwrap();
    assert!(answer.starts_with("Ok"), "{answer}");
    sleep(ms(900)).await;
    s.shot("4-done").await;
    s.check(1, &photo);
    s.wait(false).await;
    println!("always accepting works");

    // From now on without. First with another key, as phones may show.
    let other = Identity::generate().unwrap();
    for (n, key) in [(2, &other), (3, &phone)] {
        let (sent, _slow) = s.send(send(), size, Some(key)).await;
        let answer = sent.await.unwrap();
        assert!(answer.starts_with("Ok"), "{answer}");
        s.wait(true).await;
        s.wait(false).await;
        s.check(n, &photo);
    }
    println!("a known device needs no click");

    // The same name, and nothing else.
    RECORD.store(false, Ordering::Relaxed);
    let stranger = Identity::generate().unwrap();
    let (sent, _slow) = s.send(send(), size, Some(&stranger)).await;
    s.wait(true).await;
    sleep(ms(1500)).await;
    assert!(!sent.is_finished(), "let in by its name");
    s.shot("5-stranger").await;
    s.click(DECLINE).await;
    assert!(sent.await.unwrap().contains("Declined"));
    s.wait(false).await;
    s.check(3, &photo);
    println!("a stranger with the same name has to ask");

    // Stopped here.
    let (sent, _slow) = s.send(send(), size / 9, Some(&phone)).await;
    s.wait(true).await;
    sleep(ms(1700)).await;
    s.click(STOP).await;
    let answer = sent.await.unwrap();
    assert!(!answer.starts_with("Ok(Sent"), "{answer}");
    s.wait(false).await;
    s.check(3, &photo);
    println!("stopping works");

    // The phone goes away.
    let (_sent, slow) = s.send(send(), size / 9, Some(&phone)).await;
    s.wait(true).await;
    sleep(ms(2000)).await;
    slow.cut();
    sleep(ms(1500)).await;
    s.shot("6-failed").await;
    s.click(ANYWHERE).await;
    s.wait(false).await;
    println!("a phone that goes away is noticed");

    // A link from someone else, declined: accepting would open the browser.
    let link = vec!["https://www.example.com/a/page".to_owned()];
    let (_sent, _slow) = s.send(Payload::Urls(link), size, None).await;
    s.wait(true).await;
    sleep(ms(1300)).await;
    s.shot("7-link").await;
    s.click((242.0, 29.0)).await; // Decline, without a third button
    s.wait(false).await;
    println!("links from others are asked about");
}

impl Stage {
    async fn send(
        &self,
        payload: Payload,
        rate: usize,
        key: Option<&Identity>,
    ) -> (tokio::task::JoinHandle<String>, Slow) {
        let slow = Slow::new(self.addr, rate).await;
        let addr = slow.addr;
        let key = key.cloned();
        let sent = tokio::spawn(async move {
            let config = sender::Config::new("Alex’s iPhone", "0123456789ab");
            let s = Sender::with_client_identity(config, key.as_ref()).unwrap();
            format!("{:?}", s.send(addr, &payload, 0x89, None).await)
        });
        (sent, slow)
    }

    /// Until the pop-up is there, or gone.
    async fn wait(&self, there: bool) {
        let start = Instant::now();
        loop {
            let w = find(POPUP_CLASS);
            // SAFETY: only asks.
            if (!w.is_null() && unsafe { IsWindowVisible(w) } != 0) == there {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "waited for {there}");
            sleep(Duration::from_millis(15)).await;
        }
    }

    async fn click(&self, from_corner: (f32, f32)) {
        for msg in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            let w = find(POPUP_CLASS);
            // SAFETY: structures to fill in, and messages to this app's own
            // window.
            unsafe {
                let (mut r, mut free) = (RECT::default(), RECT::default());
                GetWindowRect(w, &mut r);
                SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut free).cast(), 0);
                let scale = GetDpiForWindow(w) as f32 / 96.0;
                let x = free.right - r.left - ((from_corner.0 + 14.0) * scale) as i32;
                let y = free.bottom - r.top - ((from_corner.1 + 14.0) * scale) as i32;
                PostMessageW(w, msg, 0, (y << 16 | x) as isize);
            }
            sleep(Duration::from_millis(60)).await;
        }
    }

    /// The pop-up on the screen. It keeps out of such pictures, so it's let
    /// in for a moment, while the glass goes on showing what it last saw.
    async fn shot(&self, name: &str) {
        let w = || find(POPUP_CLASS);
        let pause = || sleep(Duration::from_millis(70));
        let without = picture(w());
        HOLD.store(true, Ordering::Relaxed);
        // SAFETY: this app's own window.
        unsafe { SetWindowDisplayAffinity(w(), WDA_NONE) };
        pause().await;
        let with = picture(w());
        // SAFETY: as above.
        unsafe { SetWindowDisplayAffinity(w(), WDA_EXCLUDEFROMCAPTURE) };
        pause().await;
        HOLD.store(false, Ordering::Relaxed);
        // The glass must not see itself.
        assert!(without.0 != with.0, "{name}: there's no pop-up");
        assert!(without.0 == picture(w()).0, "{name}: it's in what it reads");
        let file = std::fs::File::create(self.shots.join(format!("{name}.png"))).unwrap();
        let mut e = png::Encoder::new(file, with.1, with.2);
        e.set_color(png::ColorType::Rgb);
        e.write_header().unwrap().write_image_data(&with.0).unwrap();
    }

    fn check(&self, count: usize, like: &Path) {
        let all: Vec<_> = std::fs::read_dir(&self.inbox)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(all.len(), count, "{all:?}");
        for p in all {
            assert_eq!(std::fs::read(&p).unwrap(), std::fs::read(like).unwrap());
            let mark = std::fs::read_to_string(format!("{}:Zone.Identifier", p.display()));
            assert!(mark.unwrap().contains("ZoneId=3"));
        }
    }
}

/// The program whose window is in front.
fn in_front() -> String {
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let (mut process, mut name, mut len) = (0, [0u16; 600], 600);
    // SAFETY: only asks, with a buffer and its length.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if QueryFullProcessImageNameW(p, 0, name.as_mut_ptr(), &mut len) == 0 {
            return String::new();
        }
        windows_sys::Win32::Foundation::CloseHandle(p);
    }
    String::from_utf16_lossy(&name[..len as usize]).to_lowercase()
}

/// A window with a pattern in the screen's lower right corner.
fn ground() {
    const W: i32 = 700;
    const H: i32 = 440;
    let mut pixels: Vec<u8> = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let ring = ((x - 420) as f32).hypot((y - 250) as f32) % 60.0 < 7.0;
            let on = x % 40 < 3 || y % 40 < 3;
            let (u, v) = (x as f32 / W as f32, y as f32 / H as f32);
            let c = match (ring, on) {
                (true, _) => [255.0, 214.0, 90.0],
                (_, true) => [235.0, 240.0, 255.0],
                _ => [30.0 + 200.0 * u, 60.0 + 60.0 * v, 200.0 - 90.0 * u],
            };
            pixels.extend([c[2] as u8, c[1] as u8, c[0] as u8, 255]);
        }
    }
    // SAFETY: plain windows of this thread, and a bitmap of the size given.
    unsafe {
        let mut screen = RECT::default();
        let desk = windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow();
        GetWindowRect(desk, &mut screen);
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        const BITMAP: u32 = 0xe;
        let w = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP | WS_VISIBLE | BITMAP,
            screen.right - W,
            screen.bottom - H,
            W,
            H,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        let bitmap = CreateBitmap(W, H, 1, 32, pixels.as_ptr().cast());
        SendMessageW(w, STM_SETIMAGE, 0, bitmap as isize);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

/// This app's window of a kind, not the installed one's.
fn find(class: &str) -> HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
    let class: Vec<u16> = class.encode_utf16().chain([0]).collect();
    let mut w = null_mut();
    loop {
        // SAFETY: zero-terminated strings.
        unsafe {
            w = FindWindowExW(null_mut(), w, class.as_ptr(), null());
            if w.is_null() {
                return w;
            }
            let mut process = 0;
            GetWindowThreadProcessId(w, &mut process);
            if process == std::process::id() {
                return w;
            }
        }
    }
}

/// What the screen shows where a window is, with its size.
fn picture(window: HWND) -> (Vec<u8>, u32, u32) {
    // SAFETY: plain GDI, on buffers of the sizes given.
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(window, &mut r);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        assert!(w > 0 && h > 0, "no window");
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bitmap);
        BitBlt(dc, 0, 0, w, h, screen, r.left, r.top, SRCCOPY | CAPTUREBLT);
        SelectObject(dc, old);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        GetDIBits(dc, bitmap, 0, h as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        let rgb = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        (rgb, w as u32, h as u32)
    }
}
