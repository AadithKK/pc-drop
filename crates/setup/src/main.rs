//! PC Drop's installer, in one file.
//!
//! It asks once, then runs itself as administrator. That one unpacks into a
//! new folder where only administrators write, so nobody can swap the scripts
//! before they run, and runs `install.ps1` there. The first one then starts
//! the app as the person who's signed in.
//!
//! `--unpack <folder>` only unpacks, for looking at what's inside.

#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TDCBF_CANCEL_BUTTON,
    TDCBF_CLOSE_BUTTON, TDE_CONTENT, TDF_ALLOW_DIALOG_CANCELLATION, TDF_SHOW_MARQUEE_PROGRESS_BAR,
    TDM_CLICK_BUTTON, TDM_ENABLE_BUTTON, TDM_SET_BUTTON_ELEVATION_REQUIRED_STATE,
    TDM_SET_ELEMENT_TEXT, TDM_SET_PROGRESS_BAR_MARQUEE, TDN_BUTTON_CLICKED, TDN_CREATED,
    TaskDialogIndirect,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_System, IsUserAnAdmin, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDCLOSE, SW_SHOWNORMAL, SendMessageW};

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload"));

const INSTALL: i32 = 100;
const DONE: u32 = 0;
/// Windows' own number for "restart to finish".
const RESTART: u32 = 3010;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    // SAFETY: only Windows' own libraries from here on.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let code = match args.first().and_then(|a| a.to_str()) {
        Some("--install") => install(),
        Some("--unpack") => match args.get(1).map(|to| unpack(PAYLOAD, Path::new(to))) {
            Some(Ok(_)) => 0,
            _ => 1,
        },
        _ => ask(),
    };
    std::process::exit(code as i32);
}

// ---- The person's side ----

fn ask() -> u32 {
    if !is_loaded(PAYLOAD) {
        say("There’s nothing to install", "This copy of the installer was built without its files. Download it again.");
        return 1;
    }
    let text = if has_card() {
        "You get AirDrop and Fast send.\n\n\
         AirDrop needs this PC’s Intel 3168 Wi-Fi card for itself. If the PC is online by cable, \
         PC Drop takes the card over with a driver that it signs on this PC, and Windows is told to \
         trust that signature. The card can’t join Wi-Fi networks until you remove PC Drop.\n\n\
         If the PC is on Wi-Fi through that card, only Fast send is installed and your Wi-Fi stays as it is."
    } else {
        "You get Fast send: scan a code with your iPhone and photos and files come in over your home \
         network.\n\nAirDrop itself needs an Intel Wireless-AC 3168 Wi-Fi card, which this PC doesn’t have."
    };
    if !confirm(text) {
        return 1;
    }
    let program = std::env::current_exe().unwrap_or_default();
    let Some(code) = run_as_administrator(program.as_os_str(), "--install") else {
        say("PC Drop isn’t installed", "Windows needs your Yes to install it. Nothing was changed.");
        return 1;
    };
    if code != DONE && code != RESTART {
        return code;
    }
    if let Some(files) = folder(&FOLDERID_ProgramFiles) {
        start(&files.join("PC Drop").join("pcdrop.exe"));
    }
    if code == RESTART {
        say("Restart to finish", "PC Drop is installed. Restart the PC, and AirDrop is ready.");
    }
    code
}

/// Starts the app, as the person even if this runs as administrator.
fn start(app: &Path) {
    // SAFETY: it takes nothing.
    let raised = unsafe { IsUserAnAdmin() } != 0;
    let started = if raised {
        // Explorer isn't, and starts things as itself.
        let explorer = folder(&FOLDERID_System).and_then(|s| Some(s.parent()?.join("explorer.exe")));
        Command::new(explorer.unwrap_or_default()).arg(app).spawn()
    } else {
        Command::new(app).spawn()
    };
    if started.is_err() {
        say("PC Drop is installed", "Start it from the Start menu.");
    }
}

/// Whether the card has ever been in this PC. The script looks closer.
fn has_card() -> bool {
    let (mut key, path): (HKEY, _) = (null_mut(), wide(r"SYSTEM\CurrentControlSet\Enum\PCI"));
    let mut found = false;
    // SAFETY: a key that's closed after its use, and a buffer of the length
    // given.
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return false;
        }
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let r = RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut());
            if r != 0 {
                break;
            }
            let name = String::from_utf16_lossy(&name[..len as usize]).to_uppercase();
            found |= name.starts_with("VEN_8086&DEV_24FB");
        }
        RegCloseKey(key);
    }
    found
}

fn run_as_administrator(program: &OsStr, arguments: &str) -> Option<u32> {
    let (verb, program, arguments) = (wide("runas"), wide(program), wide(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: program.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    let mut code = 1;
    // SAFETY: a whole structure with zero-terminated strings, and a process
    // handle that's closed after its use.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return None;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    Some(code)
}

// ---- The administrator's side ----

fn install() -> u32 {
    // SAFETY: it takes nothing.
    if unsafe { IsUserAnAdmin() } == 0 {
        return 1;
    }
    let result = with_progress(|step| {
        let files = folder(&FOLDERID_ProgramFiles).ok_or("no Program Files folder")?;
        let mut tail = [0u8; 8];
        getrandom::fill(&mut tail).map_err(|e| e.to_string())?;
        let tail: String = tail.iter().map(|b| format!("{b:02x}")).collect();
        let dir = files.join(format!("PC Drop Setup {tail}"));
        // It mustn't have been there.
        std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let result = unpack(PAYLOAD, &dir)
            .map_err(|e| format!("Its files couldn’t be unpacked: {e}"))
            .and_then(|_| run_script(&dir, step));
        let _ = std::fs::remove_dir_all(&dir);
        result
    });
    match result {
        Ok(code) => code,
        Err(why) => {
            say("PC Drop couldn’t be installed", &why);
            2
        }
    }
}

/// Runs the script, passing on each line it writes.
fn run_script(dir: &Path, step: &dyn Fn(&str)) -> Result<u32, String> {
    let shell = folder(&FOLDERID_System).ok_or("no System32 folder")?;
    let log = dir.join("setup.log");
    let mut child = Command::new(shell.join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(dir.join("install.ps1"))
        .arg("-Elevated")
        .arg("-Log")
        .arg(&log)
        .current_dir(&shell)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let read = || {
        let text = std::fs::read(&log).unwrap_or_default();
        let text = String::from_utf8_lossy(&text).into_owned();
        text.trim_start_matches('\u{feff}').trim().to_owned()
    };
    let mut shown = String::new();
    loop {
        let over = child.try_wait().map_err(|e| e.to_string())?;
        let text = read();
        if let Some(last) = text.lines().last().filter(|l| *l != shown) {
            step(last);
            shown = last.to_owned();
        }
        match over.map(|s| s.code().unwrap_or(1) as u32) {
            None => std::thread::sleep(Duration::from_millis(150)),
            Some(code @ (DONE | RESTART)) => return Ok(code),
            Some(_) if text.is_empty() => return Err("Windows didn’t run the installer’s script.".into()),
            Some(_) => return Err(text),
        }
    }
}

// ---- The files ----

fn is_loaded(payload: &[u8]) -> bool {
    let mut n = [0; 4];
    flate2::read::DeflateDecoder::new(payload).read_exact(&mut n).is_ok() && n != [0; 4]
}

fn unpack(payload: &[u8], to: &Path) -> io::Result<usize> {
    let mut z = flate2::read::DeflateDecoder::new(payload);
    for count in 0.. {
        let mut n = [0; 4];
        z.read_exact(&mut n)?;
        let n = u32::from_le_bytes(n) as usize;
        if n == 0 {
            return Ok(count);
        }
        let mut name = vec![0; n];
        z.read_exact(&mut name)?;
        let name = PathBuf::from(String::from_utf8(name).map_err(io::Error::other)?);
        if !name.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(io::Error::other("a bad name"));
        }
        let mut size = [0; 8];
        z.read_exact(&mut size)?;
        let (path, size) = (to.join(name), u64::from_le_bytes(size));
        std::fs::create_dir_all(path.parent().expect("it's under `to`"))?;
        let written = io::copy(&mut (&mut z).take(size), &mut std::fs::File::create(&path)?)?;
        if written != size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    unreachable!()
}

// ---- Windows ----

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut p = null_mut();
    // SAFETY: on success `p` is a zero-terminated string for us to free.
    unsafe {
        let ok = SHGetKnownFolderPath(id, 0, null_mut(), &mut p) >= 0 && !p.is_null();
        let path = ok.then(|| {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            OsString::from_wide(std::slice::from_raw_parts(p, len)).into()
        });
        CoTaskMemFree(p.cast());
        path
    }
}

/// Shows a dialog and returns the button. `text` lives as long as it does.
fn dialog(title: &str, text: &str, change: impl FnOnce(&mut TASKDIALOGCONFIG)) -> i32 {
    let (window, title, text) = (wide("PC Drop Setup"), wide(title), wide(text));
    // SAFETY: a whole structure whose strings outlive the call, with an icon
    // by its resource number.
    unsafe {
        let mut c: TASKDIALOGCONFIG = std::mem::zeroed();
        c.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
        c.hInstance = GetModuleHandleW(null());
        c.pszWindowTitle = window.as_ptr();
        c.Anonymous1 = TASKDIALOGCONFIG_0 { pszMainIcon: 1 as *const u16 };
        c.pszMainInstruction = title.as_ptr();
        c.pszContent = text.as_ptr();
        c.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
        change(&mut c);
        let mut button = 0;
        TaskDialogIndirect(&c, &mut button, null_mut(), null_mut());
        button
    }
}

fn say(title: &str, text: &str) {
    dialog(title, text, |c| c.dwCommonButtons = TDCBF_CLOSE_BUTTON);
}

fn confirm(text: &str) -> bool {
    let label = wide("Install");
    let buttons = [TASKDIALOG_BUTTON { nButtonID: INSTALL, pszButtonText: label.as_ptr() }];
    let pressed = dialog("Install PC Drop", text, |c| {
        c.cButtons = 1;
        c.pButtons = buttons.as_ptr();
        c.nDefaultButton = INSTALL;
        c.dwCommonButtons = TDCBF_CANCEL_BUTTON;
        c.pfCallback = Some(shield);
    });
    pressed == INSTALL
}

unsafe extern "system" fn shield(window: HWND, what: u32, _: WPARAM, _: LPARAM, _: isize) -> i32 {
    if what as i32 == TDN_CREATED {
        // SAFETY: the dialog's own window.
        unsafe { SendMessageW(window, TDM_SET_BUTTON_ELEVATION_REQUIRED_STATE as u32, INSTALL as usize, 1) };
    }
    S_OK
}

static PROGRESS: AtomicIsize = AtomicIsize::new(0);
static OVER: AtomicBool = AtomicBool::new(false);

/// Runs `f` while a dialog shows the steps it reports.
fn with_progress<T: Send>(f: impl FnOnce(&dyn Fn(&str)) -> Result<T, String> + Send) -> Result<T, String> {
    let result = Mutex::new(None);
    std::thread::scope(|s| {
        s.spawn(|| {
            // The dialog has to be there first. If it never comes, go on.
            for _ in 0..100 {
                if PROGRESS.load(Ordering::Acquire) != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let window = || PROGRESS.load(Ordering::Acquire) as HWND;
            let step = |text: &str| {
                let text = wide(text);
                // SAFETY: a zero-terminated string that outlives the call.
                unsafe { SendMessageW(window(), TDM_SET_ELEMENT_TEXT as u32, TDE_CONTENT as usize, text.as_ptr() as isize) };
            };
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&step)));
            *result.lock().unwrap() = Some(r.unwrap_or_else(|_| Err("The installer had an accident.".into())));
            OVER.store(true, Ordering::Release);
            // SAFETY: at worst the window is gone and nothing happens.
            unsafe { SendMessageW(window(), TDM_CLICK_BUTTON as u32, IDCLOSE as usize, 0) };
        });
        dialog("Installing PC Drop", "Unpacking…", |c| {
            c.dwFlags = TDF_SHOW_MARQUEE_PROGRESS_BAR;
            c.dwCommonButtons = TDCBF_CLOSE_BUTTON;
            c.pfCallback = Some(progress);
        });
    });
    result.into_inner().unwrap().expect("the thread is over")
}

unsafe extern "system" fn progress(window: HWND, what: u32, _: WPARAM, _: LPARAM, _: isize) -> i32 {
    match what as i32 {
        TDN_CREATED => {
            // SAFETY: the dialog's own window.
            unsafe {
                SendMessageW(window, TDM_SET_PROGRESS_BAR_MARQUEE as u32, BST_CHECKED as usize, 30);
                SendMessageW(window, TDM_ENABLE_BUTTON as u32, IDCLOSE as usize, 0);
                SendMessageW(window, TDM_ENABLE_BUTTON as u32, IDCANCEL as usize, 0);
            }
            PROGRESS.store(window as isize, Ordering::Release);
            S_OK
        }
        // Not before it's over.
        TDN_BUTTON_CLICKED if !OVER.load(Ordering::Acquire) => S_FALSE,
        _ => S_OK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        for (name, data) in files {
            z.write_all(&(name.len() as u32).to_le_bytes()).unwrap();
            z.write_all(name.as_bytes()).unwrap();
            z.write_all(&(data.len() as u64).to_le_bytes()).unwrap();
            z.write_all(data).unwrap();
        }
        z.write_all(&[0; 4]).unwrap();
        z.finish().unwrap()
    }

    #[test]
    fn unpacks_what_was_packed() {
        let dir = std::env::temp_dir().join(format!("pcdrop-setup-test-{}", std::process::id()));
        let p = pack(&[("a.txt", b"one"), ("driver\\b.bin", &[7; 100_000])]);
        assert!(is_loaded(&p) && !is_loaded(&pack(&[])));
        assert_eq!(unpack(&p, &dir).unwrap(), 2);
        assert_eq!(std::fs::read(dir.join("driver").join("b.bin")).unwrap(), [7; 100_000]);
        for bad in ["..\\x", "C:\\x", "\\x", "a\\..\\..\\x"] {
            assert!(unpack(&pack(&[(bad, b"x")]), &dir).is_err(), "{bad}");
        }
        assert!(unpack(&p[..p.len() / 2], &dir).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
