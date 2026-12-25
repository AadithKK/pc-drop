//! The window the pop-up is drawn in, and what its messages mean.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, ScreenToClient,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GWL_EXSTYLE, GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    HICON, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, LoadCursorW, RegisterClassExW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WNDCLASSEXW, WNDPROC, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::behind::Behind;
use super::gfx::Target;
use super::popup::{self, Place};
use crate::wide;

/// A window and what's drawn into it.
pub struct Surface {
    pub window: HWND,
    pub target: Option<Target>,
    pub shown: bool,
    /// Clicks go to what's behind.
    through: bool,
    /// Kept out of screenshots and of what the glass sees.
    pub hidden: bool,
    pub behind: Option<Behind>,
}

/// Registers a kind of window.
pub fn register(class: &str, proc: WNDPROC, icons: (HICON, HICON)) {
    let class = wide(class);
    // SAFETY: zero-terminated strings and a window procedure of the right
    // type.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icons.0,
            hIconSm: icons.1,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

pub fn create(class: &str, title: &str, ex: u32, style: u32, r: RECT) -> io::Result<HWND> {
    // SAFETY: zero-terminated strings.
    let window = unsafe {
        CreateWindowExW(
            ex,
            wide(class).as_ptr(),
            wide(title).as_ptr(),
            style,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

/// The first screen, and the part of it that windows can take up.
fn screen() -> (RECT, RECT) {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a structure with its size.
    unsafe {
        let first = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        GetMonitorInfoW(first, &mut info)
    };
    (info.rcMonitor, info.rcWork)
}

pub fn cursor() -> POINT {
    let mut p = POINT::default();
    // SAFETY: a structure to fill in.
    unsafe { GetCursorPos(&mut p) };
    p
}

/// A message's mouse position, in pixels from the window's corner.
pub fn point(lparam: LPARAM) -> (f32, f32) {
    (f32::from(lparam as i16), f32::from((lparam >> 16) as i16))
}

/// Room around the glass, for its bounce and shadow.
const ROOM: (f32, f32) = (popup::WIDTH + 130.0, 290.0);
/// From the corner of the screen's free part.
const MARGIN: f32 = 14.0;

/// Where the window goes, in pixels, and the glass in it. `icon` is the one
/// near the clock, if it could be found.
fn arrange(screen: RECT, free: RECT, icon: Option<RECT>, scale: f32) -> (RECT, Place) {
    let at = icon.map_or((screen.right - 40, free.bottom.max(screen.bottom - 20)), |r| {
        ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
    });
    let down = at.1 < (screen.top + screen.bottom) / 2;
    let (w, h) = ((ROOM.0 * scale) as i32, (ROOM.1 * scale) as i32);
    let left = (free.right - w).max(screen.left);
    let r = if down {
        RECT { left, top: screen.top, right: screen.right, bottom: (free.top + h).min(screen.bottom) }
    } else {
        RECT { left, top: (free.bottom - h).max(screen.top), right: screen.right, bottom: screen.bottom }
    };
    let unit = |x: i32, y: i32| ((x - r.left) as f32 / scale, (y - r.top) as f32 / scale);
    let (x, y) = unit(free.right, if down { free.top } else { free.bottom });
    let far = unit(r.right, r.bottom);
    let icon = unit(at.0, at.1);
    let place = Place {
        // A taskbar at the left has it out of reach: the near edge will do.
        icon: (icon.0.clamp(12.0, far.0 - 4.0), icon.1.clamp(4.0, far.1 - 4.0)),
        corner: (x - MARGIN, if down { y + MARGIN } else { y - MARGIN }),
        down,
    };
    (r, place)
}

impl Surface {
    /// The pop-up's window: over everything, never in the way of the
    /// keyboard.
    pub fn new(class: &str) -> io::Result<Surface> {
        let ex = WS_EX_NOREDIRECTIONBITMAP
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_LAYERED
            | WS_EX_TRANSPARENT;
        // On the right screen from the start, for its scale.
        let (screen, _) = screen();
        let r = RECT {
            right: screen.left + 10,
            bottom: screen.top + 10,
            ..screen
        };
        let window = create(class, "AirDrop", ex, WS_POPUP, r)?;
        // SAFETY: our own window. Windows before version 2004 can't keep one
        // out of what's read from the screen.
        let hidden = unsafe {
            SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA);
            SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) != 0
        };
        Ok(Surface {
            window,
            target: None,
            shown: false,
            through: true,
            hidden,
            behind: None,
        })
    }

    /// Puts it over the icon near the clock and next to it.
    pub fn arrange(&self, icon: Option<RECT>) -> Place {
        let (screen, free) = screen();
        let (r, place) = arrange(screen, free, icon, self.scale());
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        // SAFETY: our own window.
        unsafe { SetWindowPos(self.window, HWND_TOPMOST, r.left, r.top, w, h, SWP_NOACTIVATE) };
        place
    }

    /// Its place on the desktop: left, top, right, bottom.
    pub fn area(&self) -> (i32, i32, i32, i32) {
        let mut r = RECT::default();
        // SAFETY: a rectangle to fill in.
        unsafe { GetWindowRect(self.window, &mut r) };
        (r.left, r.top, r.right, r.bottom)
    }

    /// Pixels in 1/96 inch.
    pub fn scale(&self) -> f32 {
        // SAFETY: our own window.
        match unsafe { GetDpiForWindow(self.window) } {
            0 => 1.0,
            dpi => dpi as f32 / 96.0,
        }
    }

    /// In pixels.
    pub fn size(&self) -> (u32, u32) {
        let mut r = RECT::default();
        // SAFETY: a rectangle to fill in.
        unsafe { GetClientRect(self.window, &mut r) };
        (r.right.max(0) as u32, r.bottom.max(0) as u32)
    }

    /// Where the mouse is, in units from the window's corner, if on it.
    pub fn mouse(&self) -> Option<(f32, f32)> {
        let mut p = cursor();
        // SAFETY: our own window.
        unsafe { ScreenToClient(self.window, &mut p) };
        let (w, h) = self.size();
        let on = p.x >= 0 && p.y >= 0 && (p.x as u32) < w && (p.y as u32) < h;
        let scale = self.scale();
        on.then_some((p.x as f32 / scale, p.y as f32 / scale))
    }

    /// Lets clicks through to what's behind, or not.
    pub fn let_through(&mut self, through: bool) {
        if self.through == through {
            return;
        }
        self.through = through;
        // SAFETY: our own window's style.
        unsafe {
            let ex = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT as isize;
            let ex = if through { ex | bit } else { ex & !bit };
            SetWindowLongPtrW(self.window, GWL_EXSTYLE, ex);
        }
    }

    /// Shows it on top without taking the keyboard.
    pub fn show_quietly(&mut self) {
        self.shown = true;
        // SAFETY: our own window.
        unsafe {
            ShowWindow(self.window, SW_SHOWNOACTIVATE);
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            SetWindowPos(self.window, HWND_TOPMOST, 0, 0, 0, 0, keep);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn finds_its_place() {
        let screen = r(0, 0, 1920, 1080);
        // As usual, with the taskbar at the bottom.
        let (w, p) = arrange(screen, r(0, 0, 1920, 1032), Some(r(1600, 1040, 1624, 1072)), 1.0);
        assert_eq!((w.right, w.bottom), (1920, 1080));
        assert_eq!(p.corner.0 + w.left as f32, 1920.0 - MARGIN);
        assert_eq!(p.corner.1 + w.top as f32, 1032.0 - MARGIN);
        assert_eq!((p.icon.0 + w.left as f32, p.icon.1 + w.top as f32), (1612.0, 1056.0));
        assert!(!p.down);
        // At the top, twice as large.
        let (w, p) = arrange(screen, r(0, 80, 1920, 1080), Some(r(1700, 10, 1740, 50)), 2.0);
        assert!(p.down && w.top == 0);
        assert_eq!(p.corner.1 * 2.0, 80.0 + 2.0 * MARGIN);
        // At the left, or no icon to be found.
        for (free, icon) in [
            (r(60, 0, 1920, 1080), Some(r(10, 1000, 40, 1030))),
            (screen, None),
        ] {
            let (w, p) = arrange(screen, free, icon, 1.0);
            let (x, y) = (p.icon.0 + w.left as f32, p.icon.1 + w.top as f32);
            assert!(x >= w.left as f32 && x <= 1920.0 && y <= 1080.0, "{x} {y}");
        }
        // A tiny screen.
        let (w, _) = arrange(r(0, 0, 400, 240), r(0, 0, 400, 200), None, 1.0);
        assert_eq!((w.left, w.top), (0, 0));
    }
}
