//! The card on Windows: its registers through the register driver (see
//! `driver/`), and memory for it from Windows' physical page allocator.

use std::ffi::c_void;
use std::io;
use std::ptr::{NonNull, null, null_mut};
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_LOCK_MEMORY_NAME,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Memory::{
    AllocateUserPhysicalPages, FreeUserPhysicalPages, MEM_COMMIT, MEM_LARGE_PAGES, MEM_RELEASE,
    MEM_RESERVE, MapUserPhysicalPages, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::core::GUID;

use crate::dma::{Dma, DmaAllocator, MAX_PHYS, PAGE};
use crate::mmio::{Mmio, Op};

/// VirtualAlloc: a window for physical pages mapped by hand (AWE).
const MEM_PHYSICAL: u32 = 0x0040_0000;

/// The register driver's device interface.
pub const INTERFACE: GUID = GUID::from_u128(0x5f1d9a52_8c0b_4d6e_9b37_41c2e07fa3d8);

const DRIVER_VERSION: u32 = 1;
const fn ctl(function: u32) -> u32 {
    // FILE_DEVICE_UNKNOWN, METHOD_BUFFERED, FILE_ANY_ACCESS
    0x22 << 16 | function << 2
}
const IOCTL_INFO: u32 = ctl(0x800);
const IOCTL_BATCH: u32 = ctl(0x801);
const IOCTL_CLOSE_OPS: u32 = ctl(0x802);

/// The register driver, opened. Only one process can have it open.
pub struct RegisterDriver(HANDLE);

// SAFETY: a file handle can be used from any thread.
unsafe impl Send for RegisterDriver {}

impl RegisterDriver {
    /// Whether the driver runs the card right now.
    pub fn is_present() -> bool {
        interface_path().is_ok()
    }

    pub fn open() -> io::Result<RegisterDriver> {
        let path = interface_path()?;
        // SAFETY: `path` ends in a zero.
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let driver = RegisterDriver(h);
        // Version, register window length, its address, and how it's mapped.
        let mut info = [0u32; 5];
        let n = driver.ioctl(IOCTL_INFO, null(), 0, info.as_mut_ptr().cast(), 20)?;
        if n != 20 || info[0] != DRIVER_VERSION {
            return Err(io::Error::other(format!(
                "the register driver is version {}, not {DRIVER_VERSION}: reinstall it",
                info[0]
            )));
        }
        if info[1] < 0x2000 {
            return Err(io::Error::other("the card's register window is too small"));
        }
        tracing::debug!("register window of {:#x} bytes", info[1]);
        Ok(driver)
    }

    fn ioctl(
        &self,
        code: u32,
        input: *const c_void,
        in_len: usize,
        output: *mut c_void,
        out_len: usize,
    ) -> io::Result<usize> {
        let mut done = 0;
        // SAFETY: the callers pass buffers of the lengths they say.
        let ok = unsafe {
            DeviceIoControl(
                self.0,
                code,
                input,
                in_len as u32,
                output,
                out_len as u32,
                &mut done,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(done as usize)
    }
}

impl Mmio for RegisterDriver {
    fn batch(&mut self, ops: &mut [Op]) -> io::Result<()> {
        if ops.is_empty() {
            return Ok(());
        }
        let len = size_of_val(ops);
        let p = ops.as_mut_ptr().cast::<c_void>();
        // The I/O manager copies the input before anything writes the output,
        // so one buffer serves for both.
        let n = self.ioctl(IOCTL_BATCH, p, len, p, len)?;
        if n != len {
            return Err(io::Error::other("the register driver's answer was short"));
        }
        Ok(())
    }

    fn set_close_ops(&mut self, ops: &[Op]) -> io::Result<()> {
        self.ioctl(
            IOCTL_CLOSE_OPS,
            ops.as_ptr().cast(),
            size_of_val(ops),
            null_mut(),
            0,
        )?;
        Ok(())
    }
}

impl Drop for RegisterDriver {
    fn drop(&mut self) {
        // SAFETY: opened by us, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// The path of the driver's device, zero-terminated.
fn interface_path() -> io::Result<Vec<u16>> {
    let missing = || {
        io::Error::new(
            io::ErrorKind::NotFound,
            "the Wi-Fi card isn't set up for AirDrop (its register driver isn't running)",
        )
    };
    let mut len = 0;
    // SAFETY: plain out-parameters, and a buffer of the length given.
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(
            &mut len,
            &INTERFACE,
            null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
            || len < 2
        {
            return Err(missing());
        }
        let mut list = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(
            &INTERFACE,
            null(),
            list.as_mut_ptr(),
            len,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Err(missing());
        }
        // Zero-terminated strings, then an empty one. The first will do.
        let end = list.iter().position(|&c| c == 0).unwrap_or(0);
        if end == 0 {
            return Err(missing());
        }
        list.truncate(end + 1);
        Ok(list)
    }
}

/// Page frames that are this process's until this is dropped.
struct Frames(Vec<usize>);

impl Frames {
    fn allocate(wanted: usize) -> io::Result<Frames> {
        let mut count = wanted;
        let mut frames = vec![0usize; wanted];
        // SAFETY: `frames` has room for the `count` asked for.
        unsafe {
            if AllocateUserPhysicalPages(GetCurrentProcess(), &mut count, frames.as_mut_ptr()) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        // It may give fewer.
        frames.truncate(count);
        Ok(Frames(frames))
    }

    /// Gives back all but those in `keep`, which is sorted.
    fn keep_only(&mut self, keep: &[usize]) {
        let (keep, rest) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|f| keep.binary_search(f).is_ok());
        self.0 = keep;
        drop(Frames(rest));
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        let mut n = self.0.len();
        if n > 0 {
            // SAFETY: allocated by us, and not mapped any more.
            unsafe { FreeUserPhysicalPages(GetCurrentProcess(), &mut n, self.0.as_ptr()) };
        }
    }
}

/// Memory that stays put in RAM and whose addresses there are known, for as
/// long as this lives.
struct LockedPages {
    base: *mut u8,
    /// In the order they're mapped at `base`.
    frames: Frames,
    used: Vec<bool>,
}

// SAFETY: a plain mapping, usable from any thread.
unsafe impl Send for LockedPages {}

/// Stretches of neighbouring frames that weren't enough last time.
static FOUND: Mutex<Frames> = Mutex::new(Frames(Vec::new()));
/// The memory of the last device. After some days Windows' memory is so
/// scattered that this may be hard to find again, so it's kept.
static SPARE: Mutex<Option<LockedPages>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Memory for one [`crate::Device`] at a time. Needs the "lock pages in
/// memory" right, which services running as SYSTEM have.
pub struct DeviceMemory(Option<LockedPages>);

impl DeviceMemory {
    pub fn new() -> io::Result<DeviceMemory> {
        if let Some(spare) = lock(&SPARE).take() {
            return Ok(DeviceMemory(Some(spare)));
        }
        allow_locking()?;
        let frames = gather()?;
        tracing::debug!("{} pages of memory for the card", frames.0.len());
        Ok(DeviceMemory(Some(LockedPages::map(frames)?)))
    }
}

impl Drop for DeviceMemory {
    fn drop(&mut self) {
        if let Some(mut pages) = self.0.take() {
            pages.used.fill(false);
            *lock(&SPARE) = Some(pages);
        }
    }
}

// SAFETY: the pages stay locked and mapped until this is dropped, and `used`
// sees to it that each is given out once.
unsafe impl DmaAllocator for DeviceMemory {
    fn alloc(&mut self, len: usize) -> io::Result<Dma> {
        self.0.as_mut().expect("there until dropped").alloc(len)
    }
}

/// Finds memory for a device, holding on to more and more of the PC's until
/// there are enough neighbours in it, then giving back the rest.
fn gather() -> io::Result<Frames> {
    let mut found = lock(&FOUND);
    let mut all = Frames(std::mem::take(&mut found.0));
    let mut taken = 0;
    for mib in [8, 24, 96, 128, 256, 512, 512, 512] {
        // Leave the other programs plenty.
        if available() < (mib + 1024) << 20 {
            break;
        }
        if mib > 24 {
            make_room();
        }
        let mut more = Frames::allocate((mib << 20) / PAGE)?;
        taken += mib;
        all.0.append(&mut more.0);
        all.0.sort_unstable();
        let (choice, runs) = choose(&all.0);
        if let Some(choice) = choice {
            all.keep_only(&choice);
            return Ok(all);
        }
        tracing::debug!("{taken} MiB of memory has {runs} of {RUNS} blocks for the card");
    }
    let runs = runs(&all.0);
    all.keep_only(&runs);
    found.0 = std::mem::take(&mut all.0);
    Err(io::Error::other(
        "the PC's memory is too scattered for the card; closing big programs helps",
    ))
}

/// Physical memory that's free or quickly made so, in bytes.
fn available() -> usize {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a structure that knows its size.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullAvailPhys as usize
}

/// Has Windows move things in memory to make some large pages, each 512
/// neighbouring frames, and gives those back for [`Frames::allocate`] to
/// find. If that fails, nothing is lost.
fn make_room() {
    const LARGE: usize = 2 << 20;
    let mut blocks = Vec::new();
    // SAFETY: fresh allocations, each freed once and never used.
    unsafe {
        for _ in 0..8 {
            let p = VirtualAlloc(
                null(),
                LARGE,
                MEM_RESERVE | MEM_COMMIT | MEM_LARGE_PAGES,
                PAGE_READWRITE,
            );
            if p.is_null() {
                break;
            }
            blocks.push(p);
        }
        for &p in &blocks {
            VirtualFree(p, 0, MEM_RELEASE);
        }
    }
    tracing::debug!("Windows made {} large pages", blocks.len());
}

/// What a device's blocks need: four of eight pages, one of five, and some
/// 530 single ones.
const RUNS: usize = 5;
const RUN: usize = 8;
const SINGLES: usize = 560;

/// Up to [`RUNS`] stretches of [`RUN`] neighbours in sorted frames.
fn runs(frames: &[usize]) -> Vec<usize> {
    let mut used = vec![false; frames.len()];
    let mut out = Vec::new();
    while out.len() < RUNS * RUN
        && let Some(at) = find_run(frames, &used, RUN)
    {
        used[at..at + RUN].fill(true);
        out.extend_from_slice(&frames[at..at + RUN]);
    }
    out
}

/// The frames for a device out of sorted ones, sorted, if there are enough;
/// and how many stretches there are.
fn choose(frames: &[usize]) -> (Option<Vec<usize>>, usize) {
    let mut out = runs(frames);
    let n = out.len() / RUN;
    if n < RUNS {
        return (None, n);
    }
    let reachable = |f: usize| (f as u64 + 1) * PAGE as u64 <= MAX_PHYS;
    let singles: Vec<usize> = frames
        .iter()
        .copied()
        .filter(|&f| reachable(f) && out.binary_search(&f).is_err())
        .take(SINGLES)
        .collect();
    if singles.len() < SINGLES {
        return (None, n);
    }
    out.extend(singles);
    out.sort_unstable();
    (Some(out), n)
}

/// The first free stretch of `n` neighbouring frames the card can reach.
fn find_run(frames: &[usize], used: &[bool], n: usize) -> Option<usize> {
    let mut start = 0;
    for i in 0..frames.len() {
        let usable = !used[i] && ((frames[i] as u64 + 1) * PAGE as u64) <= MAX_PHYS;
        if !usable {
            start = i + 1;
            continue;
        }
        if i > start && frames[i] != frames[i - 1] + 1 {
            start = i;
        }
        if i + 1 - start == n {
            return Some(start);
        }
    }
    None
}

impl LockedPages {
    /// Mapped in order of address, neighbours in RAM are neighbours here.
    fn map(mut frames: Frames) -> io::Result<LockedPages> {
        frames.0.sort_unstable();
        let count = frames.0.len();
        let mut pages = LockedPages {
            base: null_mut(),
            used: vec![false; count],
            frames,
        };
        // SAFETY: a fresh reservation of the pages' size, then those pages.
        unsafe {
            pages.base = VirtualAlloc(
                null(),
                count * PAGE,
                MEM_RESERVE | MEM_PHYSICAL,
                PAGE_READWRITE,
            )
            .cast();
            if pages.base.is_null()
                || MapUserPhysicalPages(pages.base.cast(), count, pages.frames.0.as_ptr()) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(pages)
    }

    fn alloc(&mut self, len: usize) -> io::Result<Dma> {
        let n = len.div_ceil(PAGE).max(1);
        let at = find_run(&self.frames.0, &self.used, n).ok_or_else(|| {
            io::Error::other(format!("no {n} neighbouring pages are free for the card"))
        })?;
        self.used[at..at + n].fill(true);
        // SAFETY: inside the mapping, and marked as given out.
        unsafe {
            let virt = NonNull::new_unchecked(self.base.add(at * PAGE));
            let mut dma = Dma::new(virt, self.frames.0[at] as u64 * PAGE as u64, n * PAGE);
            dma.zero();
            Ok(dma)
        }
    }
}

impl Drop for LockedPages {
    fn drop(&mut self) {
        // SAFETY: undoes what `map` did, as far as it got. The frames go
        // after this.
        unsafe {
            if !self.base.is_null() {
                MapUserPhysicalPages(self.base.cast(), self.frames.0.len(), null());
                VirtualFree(self.base.cast(), 0, MEM_RELEASE);
            }
        }
    }
}

/// Turns on this process's right to lock memory, if it has it.
fn allow_locking() -> io::Result<()> {
    // SAFETY: plain out-parameters; the token is closed on every path.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut luid = LUID::default();
        let mut result = Ok(());
        if LookupPrivilegeValueW(null(), SE_LOCK_MEMORY_NAME, &mut luid) == 0 {
            result = Err(io::Error::last_os_error());
        } else {
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let ok = AdjustTokenPrivileges(token, 0, &privileges, 0, null_mut(), null_mut());
            // It "succeeds" even when the right isn't there to turn on.
            let last = GetLastError();
            if ok == 0 {
                result = Err(io::Error::from_raw_os_error(last as i32));
            } else if last == ERROR_NOT_ALL_ASSIGNED {
                result = Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "this has to run as the Windows service, which may lock memory",
                ));
            }
        }
        CloseHandle(token);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_neighbouring_frames() {
        let frames = [3, 5, 6, 9, 10, 11, 12];
        let mut used = [false; 7];
        assert_eq!(find_run(&frames, &used, 1), Some(0));
        assert_eq!(find_run(&frames, &used, 2), Some(1));
        assert_eq!(find_run(&frames, &used, 4), Some(3));
        assert_eq!(find_run(&frames, &used, 5), None);
        used[4] = true;
        assert_eq!(find_run(&frames, &used, 2), Some(1));
        used[1] = true;
        assert_eq!(find_run(&frames, &used, 2), Some(5));
        // Beyond what the card can address.
        let high = 1usize << 24;
        assert_eq!(find_run(&[high - 1, high, high + 1], &[false; 3], 1), Some(0));
        assert_eq!(find_run(&[high, high + 1], &[false; 2], 1), None);
    }

    /// Hands out a device's blocks from the chosen frames, as it asks.
    fn serves_a_device(frames: &[usize]) {
        let mut used = vec![false; frames.len()];
        for n in [8, 8, 8, 8, 5].into_iter().chain([1; 524]) {
            let at = find_run(frames, &used, n).unwrap();
            assert_eq!(frames[at + n - 1], frames[at] + n - 1);
            used[at..at + n].fill(true);
        }
    }

    #[test]
    fn chooses_memory_for_a_device() {
        let good: Vec<usize> = (1000..9000).collect();
        let (chosen, _) = choose(&good);
        let chosen = chosen.unwrap();
        assert_eq!(chosen.len(), RUNS * RUN + SINGLES);
        serves_a_device(&chosen);
        assert!(choose(&good[..500]).0.is_none());

        // Seven neighbours at most, but for a few places.
        let mut scattered: Vec<usize> = (0..40_000).filter(|i| i % 8 != 0).collect();
        assert_eq!(choose(&scattered), (None, 0));
        scattered.extend([800, 8000, 16_000, 24_000]);
        scattered.sort_unstable();
        assert_eq!(choose(&scattered), (None, 4));
        // What was found is worth keeping: with one more it's enough.
        let mut kept = runs(&scattered);
        assert_eq!(kept.len(), 32);
        kept.extend((50_000..60_000).filter(|i| i % 8 != 0 || *i == 56_000));
        serves_a_device(&choose(&kept).0.unwrap());

        let high: Vec<usize> = (1 << 24..(1 << 24) + 1000).collect();
        assert_eq!(choose(&high), (None, 0));
    }

    #[test]
    fn ioctl_codes() {
        assert_eq!(IOCTL_INFO, 0x0022_2000);
        assert_eq!(IOCTL_BATCH, 0x0022_2004);
        assert_eq!(size_of::<Op>(), 12);
    }
}
