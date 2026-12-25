//! Received files, once they're in place.

use std::fs;
use std::io;
use std::time::Duration;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_LocalAppData, ILCreateFromPathW, ILFindLastID, ILFree,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHGetKnownFolderPath,
    SHOpenFolderAndSelectItems, ShellExecuteExW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL,
};
use windows_sys::core::GUID;

use crate::offer;
use crate::wide;

fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut p = null_mut();
    // SAFETY: on success `p` is a zero-terminated string for us to free.
    unsafe {
        let hr = SHGetKnownFolderPath(id, 0, null_mut(), &mut p);
        let result = if hr < 0 || p.is_null() {
            Err(io::Error::from_raw_os_error(hr))
        } else {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, len));
            Ok(s.into())
        };
        CoTaskMemFree(p.cast());
        result
    }
}

/// Where received files go.
pub fn inbox() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Downloads)?.join("AirDrop"))
}

/// The app's own data: its certificate and log.
pub fn app_data() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_LocalAppData)?.join("PC Drop"))
}

/// Marks files as having come from elsewhere, as browsers do, so Windows and
/// Office are careful with programs and documents among them.
pub fn mark_received(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            mark_received(&entry.path());
        }
        return;
    }
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    // Drives without NTFS have nowhere to keep it.
    if let Err(e) = fs::write(&stream, "[ZoneTransfer]\r\nZoneId=3\r\n") {
        tracing::debug!("couldn't mark {}: {e}", path.display());
    }
}

/// Runs `f` with COM, which Explorer's functions need.
fn with_com(f: impl FnOnce()) {
    // SAFETY: paired with its end, on this thread.
    unsafe {
        let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        f();
        if com >= 0 {
            CoUninitialize();
        }
    }
}

/// Opens Explorer on the folder of `paths`, with them selected.
pub fn reveal(paths: &[PathBuf]) {
    let Some(folder) = paths.first().and_then(|p| p.parent()) else {
        return;
    };
    with_com(|| {
        // SAFETY: zero-terminated paths, and item lists freed after their
        // use.
        unsafe {
            let list = |p: &Path| ILCreateFromPathW(wide(p).as_ptr());
            let folder = list(folder);
            let items: Vec<_> = paths
                .iter()
                .take(200)
                .map(|p| list(p))
                .filter(|i| !i.is_null())
                .collect();
            if !folder.is_null() {
                let selected: Vec<_> = items.iter().map(|&i| ILFindLastID(i).cast_const()).collect();
                SHOpenFolderAndSelectItems(folder, selected.len() as u32, selected.as_ptr(), 0);
                ILFree(folder);
            }
            for i in items {
                ILFree(i);
            }
        }
    });
}

/// Opens a file with its app, a folder, or a web link that
/// [`crate::offer::is_web`] let through. Returns whether something could.
pub fn open(target: impl AsRef<std::ffi::OsStr>) -> bool {
    let (verb, target) = (wide("open"), wide(target));
    let mut opened = false;
    with_com(|| {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread may end right after.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb.as_ptr(),
            lpFile: target.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: a whole structure with zero-terminated strings.
        opened = unsafe { ShellExecuteExW(&mut info) } != 0;
    });
    opened
}

/// The most that is opened by itself at once.
const OPEN_MAX: usize = 15;
/// Between two of them: apps drop requests that come all at once.
const OPEN_GAP: Duration = Duration::from_millis(400);

/// Which of the files that just arrived to open with their apps. The rest is
/// shown in its folder: programs, which are never started by themselves
/// whoever sent them, what Windows wouldn't know how to open, and what's
/// more than [`OPEN_MAX`].
pub fn to_open(paths: &[PathBuf]) -> Vec<PathBuf> {
    let opens = |p: &&PathBuf| {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        // Windows only knows what opens a file by its extension.
        !offer::is_program(&name) && (p.is_dir() || p.extension().is_some())
    };
    paths.iter().filter(opens).take(OPEN_MAX).cloned().collect()
}

/// Lets what is opened next come to the front. Windows only allows that to a
/// program the user just did something with, and nobody clicked here: they
/// sent something from their phone. An empty mouse event, which moves and
/// presses nothing, counts.
fn come_forward() {
    let nothing = INPUT {
        r#type: INPUT_MOUSE,
        ..Default::default()
    };
    // SAFETY: one whole structure with its size.
    unsafe {
        SendInput(1, &nothing, size_of::<INPUT>() as i32);
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// Opens web links in the browser.
pub fn open_links(links: &[String]) {
    come_forward();
    for l in links {
        open(l);
    }
}

/// Opens everything that arrived, and shows what can't be in its folder.
/// Takes a moment: not for the interface's own thread.
pub fn open_received(paths: &[PathBuf]) {
    let mut opened = Vec::new();
    for (i, p) in to_open(paths).into_iter().enumerate() {
        if i > 0 {
            std::thread::sleep(OPEN_GAP);
        }
        come_forward();
        if open(&p) {
            opened.push(p);
        }
    }
    tracing::info!("opened {} of {}", opened.len(), paths.len());
    let rest: Vec<_> = paths.iter().filter(|p| !opened.contains(p)).cloned().collect();
    if !rest.is_empty() {
        reveal(&rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_whole_folders() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("a/b");
        fs::create_dir_all(&sub).unwrap();
        let file = sub.join("photo.jpeg");
        fs::write(&file, b"x").unwrap();
        mark_received(dir.path());
        assert_eq!(fs::read(&file).unwrap(), b"x");
        let mut stream = file.into_os_string();
        stream.push(":Zone.Identifier");
        assert!(fs::read_to_string(stream).unwrap().contains("ZoneId=3"));
    }

    #[test]
    fn opens_what_is_safe_to_open() {
        let dir = tempfile::tempdir().unwrap();
        let files = |names: &[&str]| -> Vec<PathBuf> {
            names
                .iter()
                .map(|n| {
                    let p = dir.path().join(n);
                    fs::write(&p, b"x").unwrap();
                    p
                })
                .collect()
        };
        let opens = |names: &[&str]| -> Vec<String> {
            to_open(&files(names))
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        for all in [&["a.heic"][..], &["b.pdf"], &["1.jpg", "2.png", "3.heic"], &["1.jpg", "2.mov"]] {
            assert_eq!(opens(all), all);
        }
        for program in ["a.exe", "a.lnk", "a.js", "photo.jpg.exe", "a.url", "a.iso", "README"] {
            assert!(opens(&[program]).is_empty(), "{program}");
        }
        assert_eq!(opens(&["1.jpg", "2.exe", "3.jpg"]), ["1.jpg", "3.jpg"]);
        let many: Vec<String> = (0..40).map(|i| format!("{i}.jpg")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(opens(&many), many[..OPEN_MAX]);
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        assert_eq!(to_open(&[folder.clone()]), [folder]);
    }

    #[test]
    fn finds_the_folders() {
        assert!(inbox().unwrap().ends_with("AirDrop"));
        assert!(app_data().unwrap().is_absolute());
    }
}
