//! Keeps the AWDL link up: the service's work.

use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use owly_awdl::channel::Channel;
use owly_awdl::driver::Running;
use owly_awdl::{Config, MacAddr, PeerInfo, Presence, RadioConstraints};
use tokio::sync::watch;
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};

use crate::radio::{CardAir, MEETING};
use crate::random;
use crate::status::{Radio, Status};
use crate::tunnel::{self, Interface, Tunnel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Stop,
    /// The PC is about to sleep.
    Sleep,
    Wake,
}

const CHECK_EVERY: Duration = Duration::from_millis(250);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(60);
/// How long to wait for a sign of life on a fast channel, when there were
/// some on the meeting one.
const QUIET: Duration = Duration::from_secs(30);
/// Up this long, a failure is a new one, not the last one again.
const STEADY: Duration = Duration::from_secs(60);

/// Runs until told to stop, starting over when the radio fails.
pub fn run(commands: &Receiver<Command>, status: &watch::Sender<Status>) {
    // AWDL's slots are 16 ms long; Windows' timers come every 15.6 ms unless
    // asked for better.
    // SAFETY: undone below.
    unsafe { timeBeginPeriod(1) };
    let mut retry = FIRST_RETRY;
    let mut asleep = false;
    let mut only_meeting = false;
    loop {
        let mut wait = Duration::from_secs(3600);
        if !asleep {
            set(status, Radio::Starting);
            let start = Instant::now();
            match session(commands, status, &mut only_meeting) {
                Ok(Command::Stop) => break,
                Ok(Command::Sleep) => asleep = true,
                Ok(Command::Wake) => continue,
                Err(e) if e.kind() == io::ErrorKind::HostUnreachable => {
                    tracing::info!("{e}");
                    continue;
                }
                Err(e) => {
                    if start.elapsed() > STEADY {
                        retry = FIRST_RETRY;
                    }
                    tracing::warn!("the link is down: {e}; trying again in {retry:?}");
                    set(status, Radio::Failed(e.to_string()));
                    wait = retry;
                    retry = (retry * 2).min(LAST_RETRY);
                }
            }
        }
        if asleep {
            set(status, Radio::Asleep);
        }
        match commands.recv_timeout(wait) {
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Command::Sleep) => asleep = true,
            Ok(Command::Wake) => {
                asleep = false;
                // Perhaps somewhere else by now.
                only_meeting = false;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    // SAFETY: matches the call above.
    unsafe { timeEndPeriod(1) };
}

fn set(status: &watch::Sender<Status>, radio: Radio) {
    status.send_replace(Status { radio, nearby: 0 });
}

/// One stretch with the radio on, until a command or a failure ends it.
fn session(
    commands: &Receiver<Command>,
    status: &watch::Sender<Status>,
    only_meeting: &mut bool,
) -> io::Result<Command> {
    let (peers_tx, peers) = watch::channel(Vec::new());
    let mac = address()?;
    let air = CardAir::open(mac, *only_meeting)?;
    let heard = (air.channel() != MEETING && air.had_company()).then(|| air.heard());
    let (link, interface) = start(air, mac, peers_tx)?;
    let begin = Instant::now();
    tracing::info!("the link is up at {} on {}", interface.addr, interface.index);
    set(status, Radio::On(interface));
    let failed = link.failed();
    loop {
        match commands.recv_timeout(CHECK_EVERY) {
            // Waking without having been told of sleep: the card lost power.
            Ok(command) => {
                link.stop();
                return Ok(command);
            }
            Err(RecvTimeoutError::Disconnected) => {
                link.stop();
                return Ok(Command::Stop);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(why) = failed.borrow().clone() {
            link.stop();
            return Err(io::Error::other(why));
        }
        if let Some(heard) = &heard
            && begin.elapsed() > QUIET
            && heard.load(Ordering::Relaxed) == 0
        {
            link.stop();
            *only_meeting = true;
            return Err(io::Error::new(
                io::ErrorKind::HostUnreachable,
                "nobody comes to the fast channel: going back to the meeting one",
            ));
        }
        tunnel::keep_only(interface);
        let nearby = peers.borrow().len();
        status.send_if_modified(|s| std::mem::replace(&mut s.nearby, nearby) != nearby);
    }
}

/// A new address each time, like Apple's, so nobody can follow the PC by it.
/// "Locally administered", not a group's.
fn address() -> io::Result<MacAddr> {
    let mut mac: [u8; 6] = random()?;
    mac[0] = mac[0] & !1 | 2;
    Ok(MacAddr(mac))
}

fn start(
    air: CardAir,
    mac: MacAddr,
    peers: watch::Sender<Vec<PeerInfo>>,
) -> io::Result<(Running, Interface)> {
    let mut config = Config::new(
        mac,
        "PC",
        RadioConstraints {
            channel: Channel(air.channel()),
            presence: Presence::Fixed,
        },
    );
    // One small antenna: take on phones across a room, too.
    config.rssi_threshold = Some(-78);
    // [`CardAir`] keeps back the requests it can't fulfil.
    config.accept_addba = true;
    let (tx, rx) = std::sync::mpsc::channel();
    let link = owly_awdl::driver::spawn(
        config,
        move || {
            // This runs on the link's own thread, whose timers matter.
            // SAFETY: the pseudo handle of this thread is always valid.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
            let tunnel = Tunnel::open(mac)?;
            let _ = tx.send(tunnel.interface());
            Ok((air, tunnel))
        },
        peers,
    )?;
    let interface = rx.recv().map_err(io::Error::other)?;
    Ok((link, interface))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no driver installed: it says so, and still obeys.
    #[test]
    fn fails_politely_without_the_card() {
        if ac3168::win::RegisterDriver::is_present() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (status_tx, status) = watch::channel(Status::default());
        let t = std::thread::spawn(move || run(&rx, &status_tx));
        let until = |want: fn(&Radio) -> bool| {
            let start = Instant::now();
            while !want(&status.borrow().radio) {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        until(|r| matches!(r, Radio::Failed(why) if why.contains("isn't set up")));
        tx.send(Command::Sleep).unwrap();
        until(|r| *r == Radio::Asleep);
        tx.send(Command::Wake).unwrap();
        until(|r| matches!(r, Radio::Failed(_)));
        tx.send(Command::Stop).unwrap();
        t.join().unwrap();
    }
}
