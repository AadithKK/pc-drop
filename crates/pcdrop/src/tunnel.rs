//! Windows' network adapter on the AWDL link, by way of Wintun.

use std::ffi::c_void;
use std::io;
use std::net::Ipv6Addr;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

use owly_awdl::driver::Netif;
use owly_awdl::{Ipv6Packet, MacAddr};
use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_BUFFER_OVERFLOW, ERROR_NO_MORE_ITEMS, ERROR_NOT_FOUND,
    ERROR_OBJECT_ALREADY_EXISTS, GetLastError, HANDLE, HMODULE, NO_ERROR, WAIT_OBJECT_0,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceLuidToIndex, CreateUnicastIpAddressEntry, DeleteUnicastIpAddressEntry,
    FreeMibTable, GetIpInterfaceEntry, GetUnicastIpAddressTable, InitializeIpInterfaceEntry,
    InitializeUnicastIpAddressEntry, MIB_IPINTERFACE_ROW, MIB_UNICASTIPADDRESS_ROW,
    SetIpInterfaceEntry,
};
use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET6, IN6_ADDR, IN6_ADDR_0, IpDadStatePreferred, LinkLocalDelayed,
    RouterDiscoveryDisabled,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows_sys::core::{GUID, PCWSTR};

use crate::{filter, wide};

pub const ADAPTER_NAME: &str = "PC Drop";
/// Always the same, so Windows sees the same network each time.
const ADAPTER_ID: GUID = GUID::from_u128(0x3c1b8f2e_6a47_4d0b_a5c9_7e20d94b61fa);
const RING_BYTES: u32 = 4 << 20;
/// What fits in one frame with AWDL's headers. Apple devices use the same.
const MTU: u32 = 1450;
const PREFIX: u8 = 64;

type Adapter = *mut c_void;
type Session = *mut c_void;

/// The functions of `wintun.dll` used here, as its `wintun.h` has them.
struct Api {
    create: unsafe extern "system" fn(PCWSTR, PCWSTR, *const GUID) -> Adapter,
    close: unsafe extern "system" fn(Adapter),
    luid: unsafe extern "system" fn(Adapter, *mut NET_LUID_LH),
    start: unsafe extern "system" fn(Adapter, u32) -> Session,
    end: unsafe extern "system" fn(Session),
    read_event: unsafe extern "system" fn(Session) -> HANDLE,
    receive: unsafe extern "system" fn(Session, *mut u32) -> *mut u8,
    release: unsafe extern "system" fn(Session, *const u8),
    allocate: unsafe extern "system" fn(Session, u32) -> *mut u8,
    send: unsafe extern "system" fn(Session, *const u8),
}

impl Api {
    fn load() -> io::Result<Api> {
        // Only from beside the program: this runs as SYSTEM, and so would
        // whatever it loads.
        let name = wide("wintun.dll");
        // SAFETY: `name` ends in a zero.
        let dll = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_APPLICATION_DIR,
            )
        };
        if dll.is_null() {
            let e = io::Error::last_os_error();
            return Err(io::Error::new(e.kind(), format!("wintun.dll: {e}")));
        }
        // SAFETY: the types are those of `wintun.h`.
        unsafe {
            Ok(Api {
                create: symbol(dll, b"WintunCreateAdapter\0")?,
                close: symbol(dll, b"WintunCloseAdapter\0")?,
                luid: symbol(dll, b"WintunGetAdapterLUID\0")?,
                start: symbol(dll, b"WintunStartSession\0")?,
                end: symbol(dll, b"WintunEndSession\0")?,
                read_event: symbol(dll, b"WintunGetReadWaitEvent\0")?,
                receive: symbol(dll, b"WintunReceivePacket\0")?,
                release: symbol(dll, b"WintunReleaseReceivePacket\0")?,
                allocate: symbol(dll, b"WintunAllocateSendPacket\0")?,
                send: symbol(dll, b"WintunSendPacket\0")?,
            })
        }
    }
}

/// # Safety
///
/// `F` must be the function's type.
unsafe fn symbol<F: Copy>(dll: HMODULE, name: &[u8]) -> io::Result<F> {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: `name` ends in a zero, and the caller vouches for the type.
    unsafe {
        let f = GetProcAddress(dll, name.as_ptr()).ok_or_else(io::Error::last_os_error)?;
        Ok(std::mem::transmute_copy(&f))
    }
}

/// An adapter with a session on it, ended and removed when dropped.
struct Open {
    api: Api,
    adapter: Adapter,
    session: Session,
}

// SAFETY: Wintun's sessions may be used from several threads at once.
unsafe impl Send for Open {}
unsafe impl Sync for Open {}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: each ended once, the session first.
        unsafe {
            if !self.session.is_null() {
                (self.api.end)(self.session);
            }
            if !self.adapter.is_null() {
                (self.api.close)(self.adapter);
            }
        }
    }
}

struct Event(HANDLE);

// SAFETY: a handle can be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: created by us, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// How programs reach the link: the adapter's index and address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Interface {
    pub index: u32,
    pub addr: Ipv6Addr,
}

pub struct Tunnel {
    interface: Interface,
    packets: mpsc::Receiver<io::Result<Vec<u8>>>,
    stop: Arc<Event>,
    pump: Option<JoinHandle<()>>,
    open: Arc<Open>,
}

impl Tunnel {
    /// Creates the adapter, with the address that belongs to `mac`: peers
    /// work each other's out from there, without asking.
    pub fn open(mac: MacAddr) -> io::Result<Tunnel> {
        let api = Api::load()?;
        let (name, kind) = (wide(ADAPTER_NAME), wide("PC Drop"));
        // SAFETY: zero-terminated names, and handles that `Open` ends.
        let open = unsafe {
            let adapter = (api.create)(name.as_ptr(), kind.as_ptr(), &ADAPTER_ID);
            let mut open = Open {
                api,
                adapter,
                session: null_mut(),
            };
            if adapter.is_null() {
                return Err(failed("create the network adapter", GetLastError()));
            }
            open.session = (open.api.start)(adapter, RING_BYTES);
            if open.session.is_null() {
                return Err(failed("start the network adapter", GetLastError()));
            }
            Arc::new(open)
        };
        let addr = mac.link_local();
        let index = configure(&open, addr)?;

        // SAFETY: an unnamed manual-reset event.
        let stop = unsafe { CreateEventW(null(), 1, 0, null()) };
        if stop.is_null() {
            return Err(io::Error::last_os_error());
        }
        let stop = Arc::new(Event(stop));
        // Few, so that packets wait in Windows' queue rather than here.
        let (tx, packets) = mpsc::channel(8);
        let pump = std::thread::Builder::new().name("tunnel".into()).spawn({
            let (open, stop) = (open.clone(), stop.clone());
            move || pump(&open, &stop, &tx)
        })?;
        Ok(Tunnel {
            interface: Interface { index, addr },
            packets,
            stop,
            pump: Some(pump),
            open,
        })
    }

    pub fn interface(&self) -> Interface {
        self.interface
    }
}

fn failed(what: &str, code: u32) -> io::Error {
    let e = io::Error::from_raw_os_error(code as i32);
    io::Error::new(e.kind(), format!("can't {what}: {e}"))
}

/// Passes on what Windows sends, until told to stop.
fn pump(open: &Open, stop: &Event, out: &mpsc::Sender<io::Result<Vec<u8>>>) {
    // SAFETY: the session outlives this thread, by `Tunnel::drop`.
    let ready = unsafe { (open.api.read_event)(open.session) };
    loop {
        let mut len = 0;
        // SAFETY: a packet is `len` bytes until it's released.
        let packet = unsafe {
            let p = (open.api.receive)(open.session, &mut len);
            if p.is_null() {
                match GetLastError() {
                    ERROR_NO_MORE_ITEMS => {
                        let events = [stop.0, ready];
                        if WaitForMultipleObjects(2, events.as_ptr(), 0, INFINITE)
                            == WAIT_OBJECT_0
                        {
                            return;
                        }
                        continue;
                    }
                    e => {
                        let _ = out.blocking_send(Err(failed("read from the adapter", e)));
                        return;
                    }
                }
            }
            let copy = std::slice::from_raw_parts(p, len as usize).to_vec();
            (open.api.release)(open.session, p);
            copy
        };
        if filter::lets_out(&packet) && out.blocking_send(Ok(packet)).is_err() {
            return;
        }
    }
}

impl Netif for Tunnel {
    async fn recv(&mut self) -> io::Result<Ipv6Packet> {
        loop {
            match self.packets.recv().await {
                Some(Ok(data)) => {
                    if let Some(p) = Ipv6Packet::from_ip(data) {
                        return Ok(p);
                    }
                }
                Some(Err(e)) => return Err(e),
                None => return Err(io::Error::other("the network adapter closed")),
            }
        }
    }

    fn deliver(&mut self, packet: Ipv6Packet) {
        if !filter::lets_in(&packet.data) {
            return;
        }
        // SAFETY: Wintun gives a buffer of the length asked for, or null.
        unsafe {
            let p = (self.open.api.allocate)(self.open.session, packet.data.len() as u32);
            if p.is_null() {
                let e = GetLastError();
                if e != ERROR_BUFFER_OVERFLOW {
                    tracing::warn!("{}", failed("write to the adapter", e));
                }
                return;
            }
            p.copy_from_nonoverlapping(packet.data.as_ptr(), packet.data.len());
            (self.open.api.send)(self.open.session, p);
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // The pump may be waiting for either.
        self.packets.close();
        // SAFETY: our own event.
        unsafe { SetEvent(self.stop.0) };
        if let Some(t) = self.pump.take() {
            let _ = t.join();
        }
    }
}

/// Sets the adapter up for IPv6 on AWDL, and returns its index.
fn configure(open: &Open, addr: Ipv6Addr) -> io::Result<u32> {
    // SAFETY: plain structs, initialised by Windows, for our own adapter.
    unsafe {
        let mut luid = NET_LUID_LH::default();
        (open.api.luid)(open.adapter, &mut luid);

        // Windows takes a moment to notice a new adapter.
        let start = Instant::now();
        loop {
            match interface_row(luid) {
                Ok(_) => break,
                Err(ERROR_NOT_FOUND) if start.elapsed() < Duration::from_secs(5) => {
                    sleep(Duration::from_millis(50));
                }
                Err(ERROR_NOT_FOUND) => {
                    return Err(io::Error::other(
                        "Windows has IPv6 switched off, and AirDrop needs it",
                    ));
                }
                Err(e) => return Err(failed("find the adapter", e)),
            }
        }
        // One at a time: Windows refuses a whole row for one setting it
        // doesn't like, without saying which.
        change(luid, "the packet size", |r| r.NlMtu = MTU)
            .map_err(|e| failed("set the adapter's packet size", e))?;
        // The rest it can do without. There are no routers, and addresses
        // follow from hardware ones, so there's nobody to ask about either.
        let _ = change(luid, "no routers", |r| {
            r.RouterDiscoveryBehavior = RouterDiscoveryDisabled;
        });
        let _ = change(luid, "no address checks", |r| r.DadTransmits = 0);
        // Last choice for anything not meant for this link.
        let _ = change(luid, "the metric", |r| {
            r.UseAutomaticMetric = false;
            r.Metric = 9000;
        });
        // Windows shouldn't make up an address of its own, which peers
        // couldn't answer; `keep_only` removes one that it makes all the same.
        let _ = change(luid, "no address of its own", |r| {
            r.LinkLocalAddressBehavior = LinkLocalDelayed;
        });

        let mut entry = MIB_UNICASTIPADDRESS_ROW::default();
        InitializeUnicastIpAddressEntry(&mut entry);
        entry.InterfaceLuid = luid;
        entry.Address.Ipv6.sin6_family = AF_INET6;
        entry.Address.Ipv6.sin6_addr = IN6_ADDR {
            u: IN6_ADDR_0 {
                Byte: addr.octets(),
            },
        };
        entry.OnLinkPrefixLength = PREFIX;
        entry.DadState = IpDadStatePreferred;
        match CreateUnicastIpAddressEntry(&entry) {
            NO_ERROR | ERROR_OBJECT_ALREADY_EXISTS => {}
            e => return Err(failed("give the adapter its address", e)),
        }
        let mut index = 0;
        match ConvertInterfaceLuidToIndex(&luid, &mut index) {
            NO_ERROR => {}
            e => return Err(failed("find the adapter's index", e)),
        }
        keep_only(Interface { index, addr });
        Ok(index)
    }
}

/// The adapter's IPv6 settings, or Windows' error code.
fn interface_row(luid: NET_LUID_LH) -> Result<MIB_IPINTERFACE_ROW, u32> {
    let mut row = MIB_IPINTERFACE_ROW::default();
    // SAFETY: a plain struct, initialised by Windows.
    let e = unsafe {
        InitializeIpInterfaceEntry(&mut row);
        row.Family = AF_INET6;
        row.InterfaceLuid = luid;
        GetIpInterfaceEntry(&mut row)
    };
    if e == NO_ERROR { Ok(row) } else { Err(e) }
}

/// Changes one of the adapter's settings.
fn change(
    luid: NET_LUID_LH,
    what: &str,
    f: impl Fn(&mut MIB_IPINTERFACE_ROW),
) -> Result<(), u32> {
    let mut result = Ok(());
    // Some versions of Windows refuse the site prefix length they gave.
    for site in [None, Some(0)] {
        let mut row = interface_row(luid)?;
        f(&mut row);
        if let Some(n) = site {
            row.SitePrefixLength = n;
        }
        // SAFETY: a row from Windows, changed.
        match unsafe { SetIpInterfaceEntry(&mut row) } {
            NO_ERROR => {
                tracing::debug!("the adapter took {what} (site prefix {site:?})");
                return Ok(());
            }
            e => {
                tracing::info!("the adapter refused {what} (site prefix {site:?}): error {e}");
                result = Err(e);
            }
        }
    }
    result
}

/// Removes any other address Windows gave the adapter, which it may do at any
/// time. Programs might send from it, and peers couldn't answer.
pub fn keep_only(on: Interface) {
    // SAFETY: the table holds `NumEntries` rows until it's freed.
    unsafe {
        let mut table = null_mut();
        if GetUnicastIpAddressTable(AF_INET6, &mut table) != NO_ERROR {
            return;
        }
        let rows = (&raw const (*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>();
        for i in 0..(*table).NumEntries as usize {
            let row = rows.add(i);
            let addr = Ipv6Addr::from((*row).Address.Ipv6.sin6_addr.u.Byte);
            if (*row).InterfaceIndex == on.index && addr != on.addr {
                let e = DeleteUnicastIpAddressEntry(row);
                tracing::info!("removed Windows' own address from the adapter ({e})");
            }
        }
        FreeMibTable(table.cast());
    }
}
