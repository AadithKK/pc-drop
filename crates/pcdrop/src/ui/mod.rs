//! What the person sees: the icon in the notification area with its menu, and
//! the pop-up that comes out of it while something arrives ([`popup`]).
//! There's no window to open.
//!
//! Everything here runs on the main thread. What takes time happens on
//! others, which send a [`Note`] when they're done.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use owly_airdrop::driver::receiver::{ReceiverEvent, Request, Stopper};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Controls::{LIM_LARGE, LIM_SMALL, LoadIconMetric};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_USER, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    FindWindowW, HICON, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW, MA_NOACTIVATE, MB_ICONERROR,
    MB_OK, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, RegisterWindowMessageW, SetCursor,
    SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_ENTERMENULOOP,
    WM_ERASEBKGND, WM_EXITMENULOOP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_QUIT,
    WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WaitMessage,
};

pub mod anim;
pub mod behind;
pub mod gfx;
pub mod popup;
pub mod sound;
pub mod system;
pub mod thumb;
pub mod window;

use crate::home::{self, News, Server};
use crate::receive::{self, Event, Settings, State};
use crate::trust::{Known, Proof, Trusted};
use crate::{files, log, offer, wide};
use anim::Pixels;
use behind::Behind;
use gfx::Gpu;
use popup::Popup;
use window::Surface;

const WM_TRAY: u32 = WM_APP + 1;
const WM_NOTE: u32 = WM_APP + 2;
/// Asks a running app to say that it's running.
const WM_SHOW: u32 = WM_APP + 3;
const ICON_ID: u32 = 1;
/// The icon's number in the program's resources.
const ICON_RESOURCE: usize = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

const TRAY_CLASS: &str = "PCDrop.Window";
/// The pop-up window's name, by which the rehearsal finds it.
pub const POPUP_CLASS: &str = "PCDrop.Popup";

const MENU_FOLDER: usize = 1;
const MENU_VISIBLE: usize = 2;
const MENU_QUIT: usize = 3;
const MENU_ALWAYS: usize = 4;
const MENU_ACCEPT: usize = 5;
const MENU_DECLINE: usize = 6;
const MENU_SOUNDS: usize = 7;
const MENU_OPEN: usize = 8;
const MENU_FORGET: usize = 9;
const MENU_HOME: usize = 10;
const MENU_CODE: usize = 11;

/// Questions waiting at once. A stranger who asks on and on gets the rest
/// declined.
const MAX_QUESTIONS: usize = 3;
/// What arrived is opened once the pop-up has said so.
const OPEN_AFTER: Duration = Duration::from_millis(350);
/// How long the pop-up waits for the first picture of the screen behind it.
const LOOK_FIRST: Duration = Duration::from_millis(150);

/// What the person chose, kept between starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub sounds: bool,
    /// Open what arrives.
    pub open: bool,
    /// Take files from the home network too.
    pub home: bool,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs {
            sounds: true,
            open: true,
            home: false,
        }
    }
}

impl Prefs {
    const FILE: &str = "preferences.json";

    pub fn load(dir: &Path) -> Prefs {
        std::fs::read(dir.join(Prefs::FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        let text = serde_json::to_vec_pretty(self).expect("plain values");
        if let Err(e) = std::fs::write(dir.join(Prefs::FILE), text) {
            tracing::warn!("couldn't keep the preferences: {e}");
        }
    }
}

/// What other threads tell the interface.
enum Note {
    Event(Event),
    /// A question, with its preview read.
    Ask {
        id: u64,
        offer: offer::Description,
        preview: Option<Pixels>,
        doubt: bool,
    },
    /// The picture of what's arriving, or arrived.
    Picture { id: u64, pixels: Pixels },
    /// Whether Windows may let the home network in.
    Home(bool),
}

type Post = Arc<dyn Fn(Note) + Send + Sync>;

/// What arrived, for opening it.
#[derive(Clone)]
enum Came {
    Files(Vec<PathBuf>),
    Links(Vec<String>),
}

struct App {
    window: HWND,
    settings: Settings,
    prefs: Prefs,
    visible: watch::Sender<bool>,
    notes: mpsc::Receiver<Note>,
    post: Post,
    state: State,
    small_icon: HICON,
    large_icon: HICON,
    taskbar_created: u32,
    player: sound::Player,

    gpu: Option<Gpu>,
    /// Drawing failed this many times in a row, last at this moment.
    trouble: Option<(u32, Instant)>,
    popup: Popup,
    surface: Option<Surface>,
    /// When the surface was made, and when reading the screen last failed.
    since: Instant,
    blind: Option<Instant>,
    last: Option<Instant>,

    trusted: Trusted,
    /// Who asks, and what it showed of itself.
    proofs: HashMap<u64, (String, Proof)>,

    requests: HashMap<u64, Request>,
    previews: HashMap<u64, Pixels>,
    stoppers: HashMap<u64, Stopper>,
    stopped: HashSet<u64>,
    came: HashMap<u64, Came>,

    home: Option<Server>,
    out: Arc<Out>,
}

// The window procedures have nowhere of their own to keep things. Only the
// main thread uses it.
thread_local! {
    static APP: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` on the app, unless it's in the middle of something: Windows
/// sends some messages from within calls the app makes.
fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

/// The window that notes wake.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Shows a message box, for errors that keep the app from starting.
pub fn show_error(text: &str) {
    let (text, title) = (wide(text), wide("PC Drop"));
    // SAFETY: zero-terminated strings.
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// Runs the app until the user quits it. `quietly` starts it without a word,
/// as when signing in to Windows.
pub fn run(quietly: bool) -> io::Result<()> {
    let settings = Settings {
        name: receive::computer_name(),
        inbox: files::inbox()?,
        data: files::app_data()?,
    };
    run_with(settings, !quietly, receive::run)
}

/// Passes on what happens to the app.
pub type Out = Box<dyn Fn(Event) + Send + Sync>;

/// The app, with something else in place of [`receive::run`].
pub fn run_with<F, R>(settings: Settings, show: bool, receive: F) -> io::Result<()>
where
    F: FnOnce(Settings, watch::Receiver<bool>, Arc<Out>) -> R + Send + 'static,
    R: Future<Output = ()>,
{
    // One for each place it keeps its things in.
    let place = settings.data.to_string_lossy().to_lowercase();
    let id = place.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let title = format!("PC Drop {id:016x}");
    let name = wide(format!("Local\\PCDrop.{id:016x}"));
    // SAFETY: zero-terminated strings. The mutex goes with the process.
    unsafe {
        let mutex = CreateMutexW(null(), 0, name.as_ptr());
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            if show {
                let other = FindWindowW(wide(TRAY_CLASS).as_ptr(), wide(&title).as_ptr());
                PostMessageW(other, WM_SHOW, 0, 0);
            }
            return Ok(());
        }
    }
    std::fs::create_dir_all(&settings.data)?;
    let _ = log::to_file(&settings.data.join("app.log"));
    std::panic::set_hook(Box::new(|p| tracing::error!("{p}")));
    crate::install_crypto();

    let (small_icon, large_icon) = (icon(LIM_SMALL), icon(LIM_LARGE));
    window::register(TRAY_CLASS, Some(tray_proc), (large_icon, small_icon));
    window::register(POPUP_CLASS, Some(popup_proc), (large_icon, small_icon));
    // Hidden, but not message-only: those miss "TaskbarCreated".
    let window = window::create(TRAY_CLASS, &title, 0, 0, RECT::default())?;
    WINDOW.store(window as isize, Ordering::Relaxed);

    let (tx, notes) = mpsc::channel();
    let tx = Mutex::new(tx);
    let post: Post = Arc::new(move |note| {
        let _ = tx.lock().unwrap_or_else(PoisonError::into_inner).send(note);
        let window = WINDOW.load(Ordering::Relaxed) as HWND;
        // SAFETY: at worst the window is gone and nothing happens.
        unsafe { PostMessageW(window, WM_NOTE, 0, 0) };
    });
    let for_home = post.clone();
    let (visible, visible_rx) = watch::channel(true);
    // Opened by hand or by the installer, for the first time.
    let first = show && !settings.data.join(Prefs::FILE).exists();
    let mut app = App {
        window,
        prefs: Prefs::load(&settings.data),
        settings: settings.clone(),
        visible,
        notes,
        post: post.clone(),
        state: State::Starting,
        small_icon,
        large_icon,
        // SAFETY: a zero-terminated string.
        taskbar_created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
        player: sound::Player::new(),
        gpu: None,
        trouble: None,
        popup: Popup::new(system::is_calm(), !system::is_dark()),
        surface: None,
        since: Instant::now(),
        blind: None,
        last: None,
        trusted: Trusted::load(&settings.data),
        proofs: HashMap::new(),
        requests: HashMap::new(),
        previews: HashMap::new(),
        stoppers: HashMap::new(),
        stopped: HashSet::new(),
        came: HashMap::new(),
        home: None,
        out: Arc::new(Box::new(move |event| for_home(Note::Event(event)))),
    };
    app.add_icon();
    app.follow_home();
    if first && !receive::has_radio() && home::is_firewall_open() {
        // Fast send is all this PC was set up for.
        app.home_allowed(true);
    } else if show {
        app.say_hello();
    }
    if first {
        app.prefs.save(&app.settings.data);
    }
    APP.set(Some(app));

    let receiver = std::thread::Builder::new()
        .name("receiver".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("a tokio runtime");
            let out: Out = Box::new(move |event| post(Note::Event(event)));
            rt.block_on(receive(settings, visible_rx, Arc::new(out)));
            rt.shutdown_timeout(Duration::from_secs(1));
        })?;

    message_loop();
    // Dropping the app drops `visible`, which ends the receiver once it has
    // said goodbye to the phones.
    if let Some(app) = APP.take() {
        app.remove_icon();
    }
    let _ = receiver.join();
    Ok(())
}

/// Draws while something moves, and sleeps while nothing does.
fn message_loop() {
    // SAFETY: an ordinary message loop.
    unsafe {
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if with_app(App::frame) == Some(true) {
                // Until the screen's next picture.
                if DwmFlush() < 0 {
                    std::thread::sleep(Duration::from_millis(8));
                }
            } else {
                WaitMessage();
            }
        }
    }
}

fn icon(size: i32) -> HICON {
    let mut icon = null_mut();
    // SAFETY: a resource number in place of a name, as MAKEINTRESOURCE does.
    unsafe {
        LoadIconMetric(
            GetModuleHandleW(null()),
            ICON_RESOURCE as *const u16,
            size,
            &mut icon,
        )
    };
    icon
}

// ---- What windows are told ----

unsafe extern "system" fn tray_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lparam as u32 & 0xffff {
                WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => show_menu(),
                _ => {}
            }
            return 0;
        }
        WM_SHOW => {
            with_app(App::say_hello);
            return 0;
        }
        WM_NOTE => {
            with_app(App::take_notes);
            return 0;
        }
        WM_SETTINGCHANGE => {
            with_app(App::follow_settings);
        }
        // The menu runs a message loop of its own.
        WM_ENTERMENULOOP | WM_EXITMENULOOP | WM_TIMER => keep_moving(window, msg),
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        WM_ENDSESSION if wparam != 0 => {
            with_app(|a| a.remove_icon());
            return 0;
        }
        // Explorer restarted, without our icon.
        _ => {
            with_app(|a| {
                if msg == a.taskbar_created {
                    a.add_icon();
                }
            });
        }
    }
    // SAFETY: the arguments Windows gave us.
    unsafe { DefWindowProcW(window, msg, wparam, lparam) }
}

/// Goes on drawing while Windows runs a message loop of its own, for a menu.
fn keep_moving(window: HWND, msg: u32) {
    // SAFETY: a timer of our own window.
    unsafe {
        match msg {
            WM_ENTERMENULOOP => {
                SetTimer(window, 1, 10, None);
            }
            WM_EXITMENULOOP => {
                KillTimer(window, 1);
            }
            _ => {
                with_app(App::frame);
            }
        }
    }
}

fn hand(on: bool) {
    // SAFETY: Windows' own cursors.
    unsafe { SetCursor(LoadCursorW(null_mut(), if on { IDC_HAND } else { IDC_ARROW })) };
}

unsafe extern "system" fn popup_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR => {
            hand(with_app(|a| a.popup.wants_hand()).unwrap_or(false));
            return 1;
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            with_app(|a| {
                let scale = a.surface.as_ref().map_or(1.0, Surface::scale);
                let (x, y) = window::point(lparam);
                a.popup.mouse(Some((x / scale, y / scale)));
                if msg == WM_LBUTTONDOWN {
                    a.popup.press();
                } else {
                    a.popup.release();
                }
            });
            return 0;
        }
        WM_ERASEBKGND => return 1,
        _ => {}
    }
    // SAFETY: the arguments Windows gave us.
    unsafe { DefWindowProcW(window, msg, wparam, lparam) }
}

/// What the icon and menu say.
fn describe(state: &State, name: &str) -> String {
    match state {
        State::NoService => "The PC Drop service isn't running".into(),
        State::NoRadio => "Ready for Fast send".into(),
        State::Starting => "Starting the Wi-Fi radio…".into(),
        State::Ready { nearby: 0 } => format!("Ready to receive as “{name}”"),
        State::Ready { nearby: 1 } => format!("Ready as “{name}”, 1 Apple device nearby"),
        State::Ready { nearby } => {
            format!("Ready as “{name}”, {nearby} Apple devices nearby")
        }
        State::Hidden => "Receiving is off".into(),
        State::Failed(why) => format!("Not working: {why}"),
    }
}

/// What to say about a transfer that broke off, and what helps.
fn explain(reason: &str, who: &str) -> String {
    let r = reason.to_ascii_lowercase();
    if r.contains("os error 112") || r.contains("os error 39") || r.contains("space") {
        "This PC’s disk is full. Make some room and send it again.".into()
    } else if r.contains("os error 5") || r.contains("denied") {
        "Windows didn’t let PC Drop save into Downloads\\AirDrop.".into()
    } else {
        format!("{who} stopped sending. Keep it close by and send it again.")
    }
}

/// What the pop-up says once everything is there.
fn landed(paths: &[PathBuf]) -> String {
    let kind = |p: &PathBuf| {
        offer::kind_of(&p.file_name().unwrap_or_default().to_string_lossy(), p.is_dir())
    };
    let first = paths.first().map(kind);
    let same = paths.iter().all(|p| Some(kind(p)) == first);
    let (one, many) = match first {
        Some(offer::Kind::Photo) if same => ("Photo", "photos"),
        Some(offer::Kind::Video) if same => ("Video", "videos"),
        Some(offer::Kind::Folder) if same => ("Folder", "folders"),
        _ if same => ("File", "files"),
        _ => ("Item", "items"),
    };
    match paths {
        [path] if one == "File" || one == "Folder" => file_name(path),
        [_] => format!("{one} saved"),
        many_paths => format!("{} {many} saved", many_paths.len()),
    }
}

/// Copies text into one of Windows' fixed buffers, cut to fit.
fn put<const N: usize>(to: &mut [u16; N], text: &str) {
    let mut at = 0;
    for ch in text.chars() {
        let mut units = [0; 2];
        let units = ch.encode_utf16(&mut units);
        if at + units.len() >= N {
            break;
        }
        to[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    to[at] = 0;
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    offer::clean(&name, 80)
}

/// Something slow, on a thread of its own.
fn aside(what: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("aside".into()).spawn(what);
}

impl App {
    // ---- The icon ----

    fn icon_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn notify(&self, what: u32, data: &NOTIFYICONDATAW) {
        // SAFETY: a whole structure with its size.
        if unsafe { Shell_NotifyIconW(what, data) } == 0 {
            tracing::debug!("Shell_NotifyIcon {what} failed");
        }
    }

    fn add_icon(&self) {
        let mut d = self.icon_data();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.small_icon;
        put(&mut d.szTip, &self.tip());
        self.notify(NIM_ADD, &d);
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        self.notify(NIM_SETVERSION, &d);
    }

    fn remove_icon(&self) {
        self.notify(NIM_DELETE, &self.icon_data());
    }

    fn tip(&self) -> String {
        format!("PC Drop\n{}", describe(&self.state, &self.settings.name))
    }

    /// For when the pop-up can't be drawn.
    fn announce(&self, title: &str, text: &str) {
        let mut d = self.icon_data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        d.hBalloonIcon = self.large_icon;
        put(&mut d.szInfoTitle, title);
        put(&mut d.szInfo, text);
        self.notify(NIM_MODIFY, &d);
    }

    // ---- News ----

    fn take_notes(&mut self) {
        while let Ok(note) = self.notes.try_recv() {
            match note {
                Note::Event(Event::State(state)) => {
                    self.state = state;
                    let mut d = self.icon_data();
                    d.uFlags = NIF_TIP | NIF_SHOWTIP;
                    put(&mut d.szTip, &self.tip());
                    self.notify(NIM_MODIFY, &d);
                }
                Note::Event(Event::Receiver(event)) => self.receiver_event(event),
                Note::Event(Event::Home(news)) => self.home_news(news),
                Note::Home(yes) => self.home_allowed(yes),
                Note::Ask {
                    id,
                    offer,
                    preview,
                    doubt,
                } => self.ask(id, offer, preview, doubt),
                Note::Picture { id, pixels } => {
                    if let Some(p) = self.picture(&pixels) {
                        self.popup.set_picture(id, p);
                        self.previews.insert(id, pixels);
                    }
                }
            }
        }
    }

    fn receiver_event(&mut self, event: ReceiverEvent) {
        match event {
            ReceiverEvent::Discovered { peer, .. } => tracing::info!("seen by {}", peer.ip()),
            ReceiverEvent::Request(request) => self.request(request),
            ReceiverEvent::Withdrawn { id } => {
                self.requests.remove(&id);
                self.proofs.remove(&id);
                self.popup.gone(id);
            }
            ReceiverEvent::Progress { id, bytes } => self.popup.progress(id, bytes),
            ReceiverEvent::Urls { id, urls } => {
                let links: Vec<_> = urls
                    .into_iter()
                    .filter(|u| offer::is_web(u))
                    .take(5)
                    .collect();
                if links.is_empty() {
                    let why = "It isn’t a web link, so PC Drop left it alone.";
                    return self.popup.failed(id, why.into());
                }
                let said = match links.len() {
                    1 => "Link opened".into(),
                    n => format!("{n} links opened"),
                };
                self.came.insert(id, Came::Links(links));
                // There's nothing else to do with a link.
                self.popup.arrived(id, said, true);
            }
            ReceiverEvent::Received { id, paths } => self.received(id, paths, 0),
            ReceiverEvent::Failed { id, reason } => self.broke_off(id, &reason),
        }
    }

    fn received(&mut self, id: u64, paths: Vec<PathBuf>, broken: usize) {
        for p in &paths {
            files::mark_received(p);
        }
        tracing::info!("received {} items", paths.len());
        let post = self.post.clone();
        if let Some(first) = paths.first().cloned() {
            aside(move || {
                let look = || thumb::of_file(&first, 512);
                if let Some((pixels, true)) = thumb::with_shell(look) {
                    post(Note::Picture { id, pixels });
                }
            });
        }
        let mut said = landed(&paths);
        if broken > 0 {
            said = format!("{said}, {broken} didn’t arrive");
        }
        self.came.insert(id, Came::Files(paths));
        // Programs never start by themselves: only their folder opens.
        self.popup.arrived(id, said, self.prefs.open);
    }

    fn broke_off(&mut self, id: u64, reason: &str) {
        tracing::warn!("a transfer failed: {reason}");
        if !self.stopped.remove(&id) {
            let who = self.popup.sender(id).unwrap_or("The other device").to_owned();
            self.popup.failed(id, explain(reason, &who));
        }
    }

    // ---- The home network ----

    fn home_news(&mut self, news: News) {
        match news {
            News::Started { id, name, count, total } => {
                tracing::info!("{count} from the home network");
                let kind = offer::kind_of(&name, false);
                let what = match (kind, count) {
                    (offer::Kind::Photo, 1) => "a photo".into(),
                    (offer::Kind::Video, 1) => "a video".into(),
                    (_, 1) => "a file".into(),
                    (_, n) => format!("{n} items"),
                };
                let offer = offer::Description {
                    who: "Your phone".into(),
                    what,
                    name: if count == 1 { name.clone() } else { String::new() },
                    count,
                    total,
                    links: false,
                    program: offer::is_program(&name),
                    kind,
                };
                self.popup.take(id, offer, None);
            }
            News::Progress { id, bytes } => self.popup.progress(id, bytes),
            News::Done { id, paths, broken } => self.received(id, paths, broken),
            News::Failed { id, reason } => self.broke_off(id, &reason),
        }
    }

    /// Starts or ends it, as the preferences say.
    fn follow_home(&mut self) {
        self.home = None;
        if !self.prefs.home {
            return;
        }
        let start = home::key(&self.settings.data)
            .and_then(|k| Server::start(&self.settings, k, home::PORT, self.out.clone()));
        match start {
            Ok(s) => self.home = Some(s),
            Err(e) => {
                tracing::error!("can't take files from the home network: {e}");
                self.popup.say("Fast send isn’t working", "Something else uses its port. Restart the PC.");
            }
        }
    }

    fn show_code(&self) {
        if let Ok(key) = home::key(&self.settings.data) {
            aside(move || {
                files::open(home::setup_address(&key));
            });
        }
    }

    fn switch_home(&mut self) {
        if self.prefs.home {
            self.prefs.home = false;
            self.prefs.save(&self.settings.data);
            return self.follow_home();
        }
        let post = self.post.clone();
        aside(move || post(Note::Home(home::is_firewall_open() || home::open_firewall())));
    }

    /// The person answered Windows' question.
    fn home_allowed(&mut self, yes: bool) {
        if !yes {
            let why = "Windows needs your Yes to let the phone in.";
            return self.popup.say("Fast send is still off", why);
        }
        self.prefs.home = true;
        self.prefs.save(&self.settings.data);
        self.follow_home();
        if self.home.is_some() {
            self.show_code();
        }
    }

    fn request(&mut self, request: Request) {
        let (id, offer) = (request.id, offer::describe(&request.ask));
        let ask = &request.ask;
        let proof = Proof::of(request.certificate.as_deref(), ask.sender_record.as_deref());
        tracing::info!(
            "asked, with a key: {}, with an account: {}",
            proof.key.is_some(),
            proof.record.is_some()
        );
        let (known, news) = self.trusted.knows(&offer.who, &proof);
        if news {
            self.trusted.save(&self.settings.data);
        }
        let icon = ask.file_icon.clone();
        let post = self.post.clone();
        if known == Known::Yes {
            tracing::info!("taken without asking");
            self.stoppers.insert(id, request.stopper());
            request.accept();
            self.popup.take(id, offer, None);
            aside(move || {
                if let Some(pixels) = icon.and_then(|i| thumb::preview(&i)) {
                    post(Note::Picture { id, pixels });
                }
            });
            return;
        }
        if self.requests.len() >= MAX_QUESTIONS {
            tracing::warn!("too many questions at once: declined one");
            return request.decline();
        }
        self.requests.insert(id, request);
        self.proofs.insert(id, (offer.who.clone(), proof));
        aside(move || {
            let preview = icon.and_then(|i| thumb::preview(&i));
            post(Note::Ask {
                id,
                offer,
                preview,
                doubt: known == Known::NameOnly,
            });
        });
    }

    fn ask(&mut self, id: u64, offer: offer::Description, preview: Option<Pixels>, doubt: bool) {
        // Taken back in the meantime?
        if !self.requests.contains_key(&id) {
            return;
        }
        let always = self.proofs.get(&id).is_some_and(|(_, p)| !p.is_empty());
        let shown = preview.as_ref().and_then(|p| self.picture(p));
        if let Some(p) = preview {
            self.previews.insert(id, p);
        }
        if self.gpu().is_none() {
            let text = format!("They want to send {}. Click this icon to answer.", offer.what);
            self.announce(&format!("AirDrop from {}", offer.who), &text);
        }
        self.popup.ask(id, offer, shown, always, doubt);
    }

    /// Accepts, and from now on whatever else this device sends.
    fn always(&mut self, id: u64) {
        if let Some((name, proof)) = self.proofs.get(&id) {
            tracing::info!("a device of the user's from now on");
            self.trusted.add(name, proof);
            self.trusted.save(&self.settings.data);
        }
        self.accept(id);
    }

    fn say_hello(&mut self) {
        let text = match &self.state {
            _ if !receive::has_radio() => match self.prefs.home {
                true => "Ready for Fast send".into(),
                false => "Click its icon to switch on Fast send".into(),
            },
            State::Ready { .. } | State::Starting => {
                format!("Your devices see it as {}", self.settings.name)
            }
            other => describe(other, &self.settings.name),
        };
        self.popup.say("PC Drop is on", &text);
    }

    fn accept(&mut self, id: u64) {
        if let Some(request) = self.requests.remove(&id) {
            tracing::info!("accepted");
            self.stoppers.insert(id, request.stopper());
            request.accept();
            self.popup.accepted(id);
        }
    }

    fn decline(&mut self, id: u64) {
        if let Some(request) = self.requests.remove(&id) {
            tracing::info!("declined");
            request.decline();
        }
        self.popup.gone(id);
    }

    fn act(&mut self, action: popup::Action) {
        use popup::Action;
        match action {
            Action::Accept(id) => self.accept(id),
            Action::Always(id) => self.always(id),
            Action::Decline(id) => self.decline(id),
            Action::Stop(id) => {
                if let Some(s) = self.stoppers.remove(&id) {
                    s.stop();
                    self.stopped.insert(id);
                } else if let Some(h) = &self.home {
                    h.stop(id);
                    self.stopped.insert(id);
                }
                self.popup.gone(id);
            }
            Action::Open { id, asked } => {
                let Some(came) = self.came.get(&id).cloned() else {
                    return;
                };
                aside(move || {
                    if !asked {
                        std::thread::sleep(OPEN_AFTER);
                    }
                    match came {
                        Came::Files(paths) => files::open_received(&paths),
                        Came::Links(links) => files::open_links(&links),
                    }
                });
            }
        }
    }

    fn open_folder(&self) {
        let inbox = self.settings.inbox.clone();
        aside(move || {
            let _ = std::fs::create_dir_all(&inbox);
            files::open(&inbox);
        });
    }

    fn follow_settings(&mut self) {
        self.popup.calm = system::is_calm();
    }

    // ---- Drawing ----

    fn gpu(&mut self) -> Option<&Gpu> {
        if self.gpu.is_none() {
            // Not again and again when it doesn't work.
            if let Some((times, when)) = self.trouble
                && when.elapsed() < Duration::from_millis(250 << times.min(6))
            {
                return None;
            }
            match Gpu::new() {
                Ok(g) => self.gpu = Some(g),
                Err(e) => self.lost(&e),
            }
        }
        self.gpu.as_ref()
    }

    fn picture(&mut self, p: &Pixels) -> Option<gfx::Picture> {
        self.gpu()?.picture(p.width, p.height, &p.bgra).ok()
    }

    /// The graphics card went away, as when its driver is updated.
    fn lost(&mut self, e: &windows::core::Error) {
        let times = self.trouble.map_or(0, |t| t.0) + 1;
        tracing::warn!("graphics trouble, number {times}: {e}");
        self.trouble = Some((times, Instant::now()));
        self.popup.forget_pictures();
        if let Some(s) = &mut self.surface {
            (s.target, s.behind) = (None, None);
        }
        self.gpu = None;
        if self.gpu().is_some() {
            for (id, p) in std::mem::take(&mut self.previews) {
                if let Some(picture) = self.picture(&p) {
                    self.popup.set_picture(id, picture);
                }
                self.previews.insert(id, p);
            }
        }
    }

    /// Moves everything on and draws it. Returns whether there's more to
    /// come.
    fn frame(&mut self) -> bool {
        if self.popup.is_empty() && self.surface.is_none() {
            // Nothing to see: let go of the graphics card's memory.
            self.gpu = None;
            self.last = None;
            return false;
        }
        let now = Instant::now();
        let dt = self
            .last
            .replace(now)
            .map_or(1.0 / 60.0, |l| (now - l).as_secs_f32())
            .min(0.1);
        match self.frame_popup(dt) {
            Ok(more) => {
                if self.gpu.is_some() {
                    self.trouble = None;
                }
                if !more {
                    self.last = None;
                }
                more
            }
            Err(e) => {
                self.lost(&e);
                true
            }
        }
    }

    fn play(&self, sounds: Vec<sound::Sound>) {
        if self.prefs.sounds {
            for s in sounds {
                self.player.play(s);
            }
        }
    }

    /// Where the icon is, or the arrow that hides it.
    fn icon_place(&self) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            ..Default::default()
        };
        let mut r = RECT::default();
        // SAFETY: a whole structure with its size, and one to fill in.
        let found = unsafe { Shell_NotifyIconGetRect(&id, &mut r) } >= 0;
        (found && r.right > r.left && r.bottom > r.top).then_some(r)
    }

    /// Reads the screen behind the pop-up. Without it the glass is frosted.
    fn look_behind(&mut self) {
        let icon = self.icon_place();
        let (Some(s), Some(gpu)) = (&mut self.surface, &self.gpu) else {
            return;
        };
        if s.behind.is_none() {
            let wait = self.blind.is_some_and(|b| b.elapsed() < Duration::from_millis(400));
            if !s.hidden || wait {
                return;
            }
            // The screen may have changed.
            self.popup.place(s.arrange(icon));
            match Behind::new(gpu, s.area()) {
                Ok(b) => s.behind = Some(b),
                Err(e) => {
                    tracing::debug!("can't see behind the pop-up: {e}");
                    self.blind = Some(Instant::now());
                    return;
                }
            }
        }
        if let Some(b) = &mut s.behind
            && let Err(e) = b.look(gpu)
        {
            tracing::debug!("lost sight of the screen: {e}");
            s.behind = None;
        }
    }

    fn frame_popup(&mut self, dt: f32) -> windows::core::Result<bool> {
        if self.popup.is_empty() {
            if let Some(s) = self.surface.take() {
                let window = s.window;
                // What it draws with goes first.
                std::mem::drop(s);
                // SAFETY: our own window.
                unsafe { DestroyWindow(window) };
            }
            self.previews.clear();
            self.stoppers.clear();
            self.came.clear();
            self.blind = None;
            return Ok(false);
        }
        if self.surface.is_none() {
            match Surface::new(POPUP_CLASS) {
                Ok(s) => {
                    self.popup.place(s.arrange(self.icon_place()));
                    self.surface = Some(s);
                    self.since = Instant::now();
                }
                Err(e) => {
                    tracing::error!("no window: {e}");
                    return Ok(false);
                }
            }
        }
        // It starts once there's glass to see.
        let ready = self.gpu().is_some();
        self.look_behind();
        let s = self.surface.as_mut().expect("made above");
        let seen = s.behind.as_ref().is_some_and(|b| b.backdrop().is_some());
        if ready && !s.shown && s.behind.is_some() && !seen && self.since.elapsed() < LOOK_FIRST {
            self.last = None;
            return Ok(true);
        }
        let covered = self.popup.covered(s.scale());
        match s.behind.as_ref().filter(|_| seen).map(|b| b.lightness(covered)) {
            Some(Some(light)) => self.popup.lit(light),
            Some(None) => {}
            None => self.popup.lit(if system::is_dark() { 0.0 } else { 1.0 }),
        }

        let mouse = s.mouse();
        s.let_through(!mouse.is_some_and(|(x, y)| self.popup.covers(x, y)));
        self.popup.mouse(mouse);
        self.popup.step(dt);
        let sounds = std::mem::take(&mut self.popup.sounds);
        self.play(sounds);
        for action in std::mem::take(&mut self.popup.actions) {
            self.act(action);
        }
        if !ready {
            // Tried again in a while; answers still work from the menu.
            std::thread::sleep(Duration::from_millis(15));
            return Ok(true);
        }
        let gpu = self.gpu.as_ref().expect("just checked");
        let s = self.surface.as_mut().expect("made above");
        let ((w, h), scale) = (s.size(), s.scale());
        match &mut s.target {
            Some(t) => gpu.resize(t, w, h)?,
            None => s.target = Some(gpu.window(s.window as isize, w, h)?),
        }
        let target = s.target.as_ref().expect("made above");
        let behind = s.behind.as_ref().and_then(Behind::backdrop);
        self.popup.draw(gpu, target, behind, scale)?;
        if !s.shown {
            s.show_quietly();
        }
        Ok(true)
    }
}

fn show_menu() {
    let Some((window, state, text, visible, asking, prefs, mine)) = with_app(|a| {
        let text = describe(&a.state, &a.settings.name);
        let mine = !a.trusted.is_empty() || a.prefs.home;
        (a.window, a.state.clone(), text, *a.visible.borrow(), a.popup.question(), a.prefs.clone(), mine)
    }) else {
        return;
    };
    // The menu runs its own message loop, so nothing may be borrowed here.
    // SAFETY: zero-terminated strings and a menu destroyed after its use.
    let choice = unsafe {
        let menu = CreatePopupMenu();
        let item = |flags, id, text: &str| {
            // An ampersand would underline the next letter.
            AppendMenuW(menu, flags, id, wide(text.replace('&', "&&")).as_ptr())
        };
        let line = || AppendMenuW(menu, MF_SEPARATOR, 0, null());
        item(MF_STRING | MF_GRAYED, 0, &text);
        line();
        // Another way to answer, for the keyboard and screen readers.
        if let Some((_, what, always)) = &asking {
            item(MF_STRING, MENU_ACCEPT, &format!("Accept {what}"));
            if *always {
                item(MF_STRING, MENU_ALWAYS, "Always accept from this device");
            }
            item(MF_STRING, MENU_DECLINE, &format!("Decline {what}"));
            line();
        }
        item(MF_STRING, MENU_FOLDER, "Open received files");
        line();
        let tick = |on: bool| MF_STRING | if on { MF_CHECKED } else { 0 };
        if state != State::NoRadio {
            item(tick(visible), MENU_VISIBLE, "Receive AirDrops");
        }
        item(tick(prefs.home), MENU_HOME, "Fast send over home Wi-Fi");
        if prefs.home {
            item(MF_STRING, MENU_CODE, "Show the code for my iPhone");
        }
        item(tick(prefs.open), MENU_OPEN, "Open what arrives");
        item(tick(prefs.sounds), MENU_SOUNDS, "Sounds");
        let grey = if mine { 0 } else { MF_GRAYED };
        item(MF_STRING | grey, MENU_FORGET, "Forget my devices");
        line();
        item(MF_STRING, MENU_QUIT, "Quit");
        let at = window::cursor();
        // Without this the menu stays when the user clicks elsewhere.
        SetForegroundWindow(window);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            0,
            window,
            null(),
        );
        DestroyMenu(menu);
        choice as usize
    };
    match (choice, asking) {
        (MENU_FOLDER, _) => {
            with_app(|a| a.open_folder());
        }
        (MENU_VISIBLE, _) => {
            with_app(|a| a.visible.send_replace(!visible));
        }
        (MENU_OPEN | MENU_SOUNDS, _) => {
            with_app(|a| {
                let p = &mut a.prefs;
                let which = if choice == MENU_OPEN { &mut p.open } else { &mut p.sounds };
                *which = !*which;
                a.prefs.save(&a.settings.data);
            });
        }
        (MENU_FORGET, _) => {
            with_app(|a| {
                a.trusted = Trusted::default();
                a.trusted.save(&a.settings.data);
                home::forget_key(&a.settings.data);
                a.follow_home();
            });
        }
        (MENU_HOME, _) => {
            with_app(App::switch_home);
        }
        (MENU_CODE, _) => {
            with_app(|a| a.show_code());
        }
        (MENU_ACCEPT, Some((id, ..))) => {
            with_app(|a| a.accept(id));
        }
        (MENU_ALWAYS, Some((id, ..))) => {
            with_app(|a| a.always(id));
        }
        (MENU_DECLINE, Some((id, ..))) => {
            with_app(|a| a.decline(id));
        }
        // SAFETY: our own window, on its own thread.
        (MENU_QUIT, _) => unsafe {
            DestroyWindow(window);
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_to_fit() {
        let mut b = [7u16; 5];
        put(&mut b, "abcdef");
        assert_eq!(b, [97, 98, 99, 100, 0]);
        let mut b = [7u16; 4];
        // No half of a character.
        put(&mut b, "ab😀");
        assert_eq!(b[..3], [97, 98, 0]);
    }

    #[test]
    fn preferences_last() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
        let p = Prefs {
            sounds: false,
            open: true,
            home: true,
        };
        p.save(dir.path());
        assert_eq!(Prefs::load(dir.path()), p);
        std::fs::write(dir.path().join(Prefs::FILE), "{\"open\": false}").unwrap();
        let p = Prefs::load(dir.path());
        assert!(p.sounds && !p.open && !p.home);
        std::fs::write(dir.path().join(Prefs::FILE), "nonsense").unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
    }

    #[test]
    fn says_what_landed() {
        let p = |names: &[&str]| landed(&names.iter().map(PathBuf::from).collect::<Vec<_>>());
        assert_eq!(p(&["a.heic"]), "Photo saved");
        assert_eq!(p(&["a.heic", "b.png"]), "2 photos saved");
        assert_eq!(p(&["report.pdf"]), "report.pdf");
        assert_eq!(p(&["a.heic", "b.pdf"]), "2 items saved");
    }

    #[test]
    fn explains_failures() {
        assert!(explain("There is not enough space on the disk. (os error 112)", "x").contains("full"));
        assert!(explain("connection closed", "My iPhone").starts_with("My iPhone stopped"));
    }
}
