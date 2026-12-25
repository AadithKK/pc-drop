//! The Wi-Fi card as AWDL's radio.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

use ac3168::win::{DeviceMemory, RegisterDriver};
use ac3168::{Device, FIRMWARE, TxFrame, TxRate};
use owly_awdl::channel::SLOTS;
use owly_awdl::driver::{Air, Received};
use owly_awdl::tlv::Advert;
use owly_awdl::{BSSID, Frame, MacAddr, frame};
use tokio::sync::mpsc;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

use crate::bundle::{self, Orderer, Wish};
use crate::setup;
use crate::trace::{Heard, Trace};

/// The channel every Apple device visits, and where sending is allowed
/// everywhere. Phones give it a slot or two in sixteen, though.
pub const MEETING: u8 = 6;

/// AWDL's channels on 5 GHz. Phones spend several slots on one of them, and
/// far more fits into each, but the rules differ by country.
const FAST: [u8; 2] = [149, 44];

/// The first byte of an 802.11 acknowledgement.
const ACK: u8 = 0xd4;

/// How often to look for frames. AWDL times its slots by when frames arrive,
/// so this is also how far off that can be.
const POLL_EVERY: Duration = Duration::from_micros(500);
const REPORT_EVERY: Duration = Duration::from_secs(10);
/// How long to listen for where we are before settling on a channel.
const SURVEY: Duration = Duration::from_millis(2500);

/// A phone heard at least this well, in dBm, is in the same room.
const NEAR: i8 = -60;
/// Data frames within one report that are more than small talk.
const BURST: u32 = 30;
/// No more than small talk for this long: a moment to change the radio's setup in.
const QUIET: Duration = Duration::from_secs(15);

pub struct CardAir {
    device: Arc<Mutex<Option<Device>>>,
    frames: mpsc::UnboundedReceiver<io::Result<Received>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    channel: u8,
    heard: Arc<AtomicU64>,
    /// Data frames sent to one device alone.
    answers: Arc<AtomicU64>,
    /// Apple devices were about while looking for a channel.
    company: bool,
}

/// What a moment's listening on [`MEETING`] tells.
#[derive(Debug, Default)]
struct Survey {
    /// Access points, and the country each names.
    countries: HashMap<[u8; 6], [u8; 2]>,
    /// Apple devices, and the channels they go to.
    plans: HashMap<MacAddr, [u8; SLOTS]>,
}

impl Survey {
    fn take(&mut self, frame: &[u8]) {
        if let Some((from, plan)) = plan(frame) {
            self.plans.insert(from, plan);
        } else if let Some((from, country)) = beacon_country(frame) {
            self.countries.insert(from, country);
        }
    }

    /// The country most access points name. One that's set up wrong, or
    /// brought from elsewhere, mustn't decide alone against others.
    fn country(&self) -> Option<[u8; 2]> {
        let mut votes: HashMap<[u8; 2], usize> = HashMap::new();
        for &c in self.countries.values() {
            *votes.entry(c).or_default() += 1;
        }
        let (&country, &n) = votes.iter().max_by_key(|&(c, n)| (n, c))?;
        (n * 2 > self.countries.len()).then_some(country)
    }

    /// The best channel among those we may send on.
    fn channel(&self, allowed: impl Fn(u8) -> bool) -> u8 {
        let slots = |c: u8| -> usize {
            let on = |p: &[u8; SLOTS]| p.iter().filter(|&&s| s == c).count();
            self.plans.values().map(on).sum()
        };
        FAST.into_iter()
            .filter(|&c| allowed(c))
            // Somewhere nobody goes is no use, unless nobody's here to tell.
            .filter(|&c| self.plans.is_empty() || slots(c) > 0)
            .rev()
            .max_by_key(|&c| slots(c))
            .unwrap_or(MEETING)
    }
}

/// The channel a device's AWDL frame says it's on in each slot.
fn plan(bytes: &[u8]) -> Option<(MacAddr, [u8; SLOTS])> {
    match frame::parse(bytes) {
        Ok(frame::Received::Action { header, tlvs, .. }) => {
            let sequence = Advert::parse(tlvs).ok()?.sequence?;
            Some((header.src, sequence.channels()))
        }
        _ => None,
    }
}

/// The country an access point's beacon names.
fn beacon_country(b: &[u8]) -> Option<([u8; 6], [u8; 2])> {
    const BEACON: u8 = 0x80;
    const COUNTRY: u8 = 7;
    if *b.first()? != BEACON {
        return None;
    }
    let from = b.get(16..22)?.try_into().ok()?;
    let mut rest = b.get(36..)?;
    while let [id, len, tail @ ..] = rest {
        let value = tail.get(..usize::from(*len))?;
        if *id == COUNTRY {
            let c: [u8; 2] = value.get(..2)?.try_into().ok()?;
            return c.iter().all(u8::is_ascii_uppercase).then_some((from, c));
        }
        rest = &tail[usize::from(*len)..];
    }
    None
}

fn start(country: Option<[u8; 2]>) -> io::Result<Device> {
    let driver = RegisterDriver::open()?;
    let memory = DeviceMemory::new()?;
    Ok(Device::start(Box::new(driver), Box::new(memory), FIRMWARE, country)?)
}

impl CardAir {
    /// Brings the card up, answering to `mac`, on the best channel it may use
    /// here; with `only_meeting`, on the one that always works.
    pub fn open(mac: MacAddr, only_meeting: bool) -> io::Result<CardAir> {
        let mut device = start(None)?;
        device.listen(MEETING, mac.0)?;
        let mut survey = Survey::default();
        let mut channel = MEETING;
        // The survey's own setup is the plain one.
        let mut tuned = false;
        if !only_meeting {
            let begin = Instant::now();
            while begin.elapsed() < SURVEY {
                device.poll()?;
                while let Some(r) = device.receive() {
                    survey.take(&r.bytes);
                }
                sleep(Duration::from_millis(1));
            }
            tracing::info!(
                "{} access points, country {:?}; {} Apple devices",
                survey.countries.len(),
                survey.country().map(|c| String::from_utf8_lossy(&c).into_owned()),
                survey.plans.len(),
            );
            for plan in survey.plans.values() {
                tracing::debug!("one is on {plan:?}");
            }
            if let Some(country) = survey.country() {
                // The firmware wants to know before it tunes to anything.
                device.stop()?;
                device = start(Some(country))?;
                let rules = [6, 44, 149].map(|c| format!("{c}: {:#x}", device.rules(c)));
                tracing::info!("the card's rules there: {}", rules.join(", "));
                tracing::info!("it may start sending on {:?}", device.open_channels());
                channel = survey.channel(|c| device.may_transmit(c));
                let (setup, _) = setup::current();
                tracing::info!("the radio's setup: {setup:?}");
                if let Err(e) = device.listen_as(channel, mac.0, BSSID.0, setup) {
                    setup::next(&format!("the card doesn't take it: {e}"));
                    return Err(e.into());
                }
                tuned = true;
            }
        }
        if !device.may_transmit(channel) {
            tracing::warn!("the card's rules don't allow sending on channel {channel}");
        }
        tracing::info!("the card listens on channel {channel}");
        CardAir::run(device, mac, channel, !survey.plans.is_empty(), tuned)
    }

    pub fn channel(&self) -> u8 {
        self.channel
    }

    /// Counts the AWDL frames heard so far.
    pub fn heard(&self) -> Arc<AtomicU64> {
        self.heard.clone()
    }

    /// Whether Apple devices were about when the channel was chosen.
    pub fn had_company(&self) -> bool {
        self.company
    }

    fn run(
        device: Device,
        mac: MacAddr,
        channel: u8,
        company: bool,
        tuned: bool,
    ) -> io::Result<CardAir> {
        let device = Arc::new(Mutex::new(Some(device)));
        let stop = Arc::new(AtomicBool::new(false));
        let heard = Arc::new(AtomicU64::new(0));
        let answers = Arc::new(AtomicU64::new(0));
        let (tx, frames) = mpsc::unbounded_channel();
        let mut poller = Poller {
            mac,
            out: tx,
            heard: heard.clone(),
            answers: answers.clone(),
            trace: Trace::default(),
            to_us: 0,
            order: Orderer::default(),
            bundles: tuned && setup::current().1,
            company,
            begin: Instant::now(),
            last_burst: Instant::now(),
            burst: 0,
            acks: 0,
            bad: None,
            plans: HashMap::new(),
            reported: Instant::now(),
        };
        let thread = std::thread::Builder::new().name("radio".into()).spawn({
            let (device, stop) = (device.clone(), stop.clone());
            move || {
                // SAFETY: the pseudo handle of this thread is always valid.
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
                while !stop.load(Ordering::Relaxed) {
                    if let Some(dev) = lock(&device).as_mut() {
                        if let Err(e) = poller.turn(dev) {
                            if poller.bundles && e.to_string().contains("firmware") {
                                setup::next("the card failed");
                            }
                            let _ = poller.out.send(Err(e));
                            return;
                        }
                    } else {
                        return;
                    }
                    sleep(POLL_EVERY);
                }
            }
        })?;
        Ok(CardAir {
            device,
            frames,
            stop,
            thread: Some(thread),
            channel,
            heard,
            answers,
            company,
        })
    }
}

fn lock(device: &Mutex<Option<Device>>) -> MutexGuard<'_, Option<Device>> {
    device.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The radio thread's side of things.
struct Poller {
    mac: MacAddr,
    out: mpsc::UnboundedSender<io::Result<Received>>,
    heard: Arc<AtomicU64>,
    answers: Arc<AtomicU64>,
    trace: Trace,
    /// Frames sent to us alone.
    to_us: u64,
    order: Orderer,
    /// Phones may bundle their frames.
    bundles: bool,
    company: bool,
    begin: Instant,
    /// When data last came at a rate that's more than small talk.
    last_burst: Instant,
    /// Data frames since the last report.
    burst: u32,
    /// Acknowledgements heard that were for us.
    acks: u64,
    /// Why the setup is no good, until there's a quiet moment to change it.
    bad: Option<&'static str>,
    plans: HashMap<MacAddr, ([u8; SLOTS], Instant)>,
    reported: Instant,
}

impl Poller {
    fn turn(&mut self, dev: &mut Device) -> io::Result<()> {
        dev.poll()?;
        let now = Instant::now();
        let mut ready = Vec::new();
        while let Some(r) = dev.receive() {
            let b = &r.bytes;
            self.acks += u64::from(b[0] == ACK && b.get(4..10) == Some(&self.mac.0));
            if self.order.take_request(b, self.mac, now, &mut ready) || !is_ours(b, self.mac) {
                continue;
            }
            self.heard.fetch_add(1, Ordering::Relaxed);
            self.to_us += u64::from(b[4] & 1 == 0);
            self.note_plan(b, now);
            self.note_data(&r, now);
            match bundle::wish(b, self.mac) {
                Some(Wish::Start { from, tid, ssn }) => {
                    let near = r.rssi.is_some_and(|s| s >= NEAR);
                    // Not handed on, it goes unanswered, and the phone sends
                    // its frames one by one.
                    if !self.start_bundles(dev, from, tid, ssn, near, &mut ready)? {
                        continue;
                    }
                }
                Some(Wish::End { from, tid }) => {
                    tracing::info!("{from} ends its bundles of class {tid}");
                    self.order.end(from, tid, &mut ready);
                    dev.end_block_ack(from.0, tid)?;
                }
                None => {}
            }
            let frame = Received {
                bytes: r.bytes,
                rssi: r.rssi,
            };
            self.order.take(frame, now, &mut ready);
        }
        if let Some(line) = self.trace.tick(self.answers.load(Ordering::Relaxed), now) {
            tracing::info!("{line}");
        }
        let broken = self.order.tick(now, &mut ready);
        for &(peer, tid) in &broken {
            self.end_session(dev, peer, tid)?;
        }
        if !broken.is_empty() && self.bad.is_none() {
            self.give_up(dev, "bundled frames don't get through", &mut ready)?;
        }
        let heard = self.heard.load(Ordering::Relaxed);
        if self.bundles && setup::is_deaf(now.duration_since(self.begin), heard, self.company) {
            self.give_up(dev, "it hears nothing", &mut ready)?;
        }
        // A phone whose bundles don't reach us goes silent in the middle of
        // things. Without the session it sends its frames one by one again.
        for (peer, tid) in self.order.silent(now) {
            tracing::info!("{peer} went silent: ending its bundles of class {tid}");
            self.order.end(peer, tid, &mut ready);
            self.end_session(dev, peer, tid)?;
        }
        for frame in ready {
            let _ = self.out.send(Ok(frame));
        }
        if let Some(why) = self.bad
            && now.duration_since(self.last_burst) >= QUIET
        {
            setup::next(why);
            return Err(io::Error::other("trying another radio setup"));
        }
        if self.reported.elapsed() >= REPORT_EVERY {
            self.reported = now;
            self.burst = 0;
            tracing::info!(
                "heard {} AWDL frames, {} to us, {} again, {} acknowledgements; {:?}",
                self.heard.load(Ordering::Relaxed),
                self.to_us,
                self.order.repeats,
                self.acks,
                dev.stats()
            );
        }
        Ok(())
    }

    fn start_bundles(
        &mut self,
        dev: &mut Device,
        from: MacAddr,
        tid: u8,
        ssn: u16,
        near: bool,
        ready: &mut Vec<Received>,
    ) -> io::Result<bool> {
        if !self.bundles {
            tracing::info!("{from} would bundle class {tid} from {ssn} on");
            return Ok(false);
        }
        let ok = dev.start_block_ack(from.0, tid, ssn)?;
        tracing::info!("{from} bundles its frames of class {tid} from {ssn} on: {ok}, near: {near}");
        if ok {
            self.order.start(from, tid, ssn, near, ready);
        } else {
            self.give_up(dev, "the card won't answer bundles", ready)?;
        }
        Ok(ok)
    }

    /// Goes without bundles from here on, which every phone can, and leaves
    /// the setup when nobody is sending anything.
    fn give_up(
        &mut self,
        dev: &mut Device,
        why: &'static str,
        ready: &mut Vec<Received>,
    ) -> io::Result<()> {
        tracing::warn!("doing without bundles: {why}; {:?}", dev.stats());
        self.bundles = false;
        self.bad = Some(why);
        for (peer, tid) in self.order.sessions() {
            self.order.end(peer, tid, ready);
            self.end_session(dev, peer, tid)?;
        }
        Ok(())
    }

    fn end_session(&mut self, dev: &mut Device, peer: MacAddr, tid: u8) -> io::Result<()> {
        dev.end_block_ack(peer.0, tid)?;
        let bytes = bundle::end_frame(self.mac, peer, tid, 0);
        // Said a few times, as it may not be confirmed.
        for _ in 0..3 {
            dev.send(TxFrame {
                bytes: &bytes,
                rate: TxRate::Ofdm12,
                ack: false,
            })?;
        }
        Ok(())
    }

    /// Notes how the data sent to us alone comes in.
    fn note_data(&mut self, r: &ac3168::Received, now: Instant) {
        let b = &r.bytes;
        if b[0] & 0x0c != 0x08 || b[4] & 1 != 0 {
            return;
        }
        self.burst += 1;
        if self.burst >= BURST {
            self.last_burst = now;
        }
        let heard = Heard {
            from: MacAddr(b[10..16].try_into().expect("six bytes")),
            len: b.len(),
            signal: r.rssi,
            at: r.at,
            rate: r.rate,
            first: r.first,
            again: b[1] & 0x08 != 0,
        };
        let answers = self.answers.load(Ordering::Relaxed);
        if let Some(line) = self.trace.take(heard, answers, now) {
            tracing::info!("{line}");
        }
    }

    /// Logs where a device spends its slots, which decides how fast it is.
    fn note_plan(&mut self, frame: &[u8], now: Instant) {
        const SETTLE: Duration = Duration::from_secs(2);
        const MOST: usize = 32;
        let Some((from, plan)) = plan(frame) else {
            return;
        };
        let news = match self.plans.get(&from) {
            Some((old, at)) => *old != plan && now.duration_since(*at) >= SETTLE,
            None => true,
        };
        if news {
            if self.plans.len() >= MOST {
                self.plans.clear();
            }
            self.plans.insert(from, (plan, now));
            tracing::debug!("{from} is on {plan:?}");
        }
    }
}

/// Whether a frame is AWDL's and meant for us. The card hears everyone's
/// Wi-Fi; the rest is dropped here, unread.
fn is_ours(frame: &[u8], mac: MacAddr) -> bool {
    frame.len() > 24
        && frame[16..22] == BSSID.0
        && (frame[4] & 1 != 0 || frame[4..10] == mac.0)
        && frame[10..16] != mac.0
}

fn rate(r: owly_awdl::TxRate) -> TxRate {
    match r {
        owly_awdl::TxRate::Ht { mcs, sgi } if mcs < 8 => TxRate::Ht { mcs, short_gi: sgi },
        owly_awdl::TxRate::Legacy(12) => TxRate::Ofdm6,
        owly_awdl::TxRate::Legacy(18) => TxRate::Ofdm9,
        owly_awdl::TxRate::Legacy(36) => TxRate::Ofdm18,
        owly_awdl::TxRate::Legacy(48) => TxRate::Ofdm24,
        owly_awdl::TxRate::Legacy(72) => TxRate::Ofdm36,
        owly_awdl::TxRate::Legacy(96) => TxRate::Ofdm48,
        owly_awdl::TxRate::Legacy(108) => TxRate::Ofdm54,
        _ => TxRate::Ofdm12,
    }
}

impl Air for CardAir {
    async fn recv(&mut self) -> io::Result<Received> {
        match self.frames.recv().await {
            Some(r) => r,
            None => Err(io::Error::other("the radio thread ended")),
        }
    }

    fn send(&mut self, frame: Frame) -> Result<(), Frame> {
        let mut guard = lock(&self.device);
        // Gone: `recv` says why.
        let Some(dev) = guard.as_mut() else {
            return Ok(());
        };
        let tx = TxFrame {
            bytes: &frame.bytes,
            rate: rate(frame.rate),
            ack: !frame.no_ack && !frame.to.is_multicast(),
        };
        match dev.send(tx) {
            Ok(true) => {
                if !frame.is_action() && !frame.to.is_multicast() {
                    self.answers.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }
            Ok(false) => Err(frame),
            Err(e) => {
                tracing::warn!("couldn't send a frame: {e}");
                Ok(())
            }
        }
    }
}

impl Drop for CardAir {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(dev) = lock(&self.device).take() {
            tracing::info!("stopping the card: {:?}", dev.stats());
            if let Err(e) = dev.stop() {
                tracing::warn!("couldn't stop the card cleanly: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_awdl_meant_for_us() {
        let me = MacAddr([2, 1, 2, 3, 4, 5]);
        let peer = [6, 9, 9, 9, 9, 9];
        let frame = |to: [u8; 6], from: [u8; 6], bssid: [u8; 6]| {
            let mut f = vec![0x08, 0, 0, 0];
            f.extend(to);
            f.extend(from);
            f.extend(bssid);
            f.extend([0; 20]);
            f
        };
        assert!(is_ours(&frame(me.0, peer, BSSID.0), me));
        assert!(is_ours(&frame([0xff; 6], peer, BSSID.0), me));
        assert!(is_ours(&frame([0x33, 0x33, 0, 0, 0, 0xfb], peer, BSSID.0), me));
        assert!(!is_ours(&frame([4; 6], peer, BSSID.0), me), "another's");
        assert!(!is_ours(&frame([0xff; 6], peer, [4; 6]), me), "Wi-Fi's");
        assert!(!is_ours(&frame([0xff; 6], me.0, BSSID.0), me), "our own");
        assert!(!is_ours(&[0; 24], me));
    }

    fn beacon(ap: u8, country: &[u8]) -> Vec<u8> {
        let mut f = vec![0x80, 0, 0, 0];
        f.extend([0xff; 6]);
        f.extend([ap; 6]);
        f.extend([ap; 6]);
        f.extend([0; 14]);
        f.extend([0, 4, b'h', b'o', b'm', b'e']);
        f.extend([7, country.len() as u8]);
        f.extend(country);
        f
    }

    #[test]
    fn asks_the_neighbours_which_country_it_is() {
        let mut s = Survey::default();
        assert_eq!(s.country(), None);
        s.take(&beacon(1, b"US \x01\x0b\x14"));
        s.take(&beacon(1, b"US \x01\x0b\x14"));
        assert_eq!(s.country(), Some(*b"US"));
        s.take(&beacon(2, b"DE "));
        assert_eq!(s.country(), None, "a draw decides nothing");
        s.take(&beacon(3, b"US "));
        assert_eq!(s.country(), Some(*b"US"));
        // Garbage, and beacons cut short.
        s.take(&beacon(4, b"\0\0"));
        s.take(&beacon(5, b"U"));
        s.take(&beacon(6, b"GB ")[..44]);
        assert_eq!(s.countries.len(), 3);
    }

    #[test]
    fn chooses_a_channel() {
        let mut s = Survey::default();
        let plan = |slots: &[(u8, usize)]| {
            let mut p = [0; SLOTS];
            let all = slots.iter().flat_map(|&(c, n)| std::iter::repeat_n(c, n));
            p.iter_mut().zip(all).for_each(|(a, b)| *a = b);
            p
        };
        assert_eq!(s.channel(|_| true), 149, "nobody to ask");
        assert_eq!(s.channel(|c| c == 44), 44);
        assert_eq!(s.channel(|_| false), 6);
        s.plans.insert(MacAddr([1; 6]), plan(&[(6, 2), (44, 7)]));
        assert_eq!(s.channel(|_| true), 44);
        assert_eq!(s.channel(|c| c != 44), 6, "nobody goes to 149");
        s.plans.insert(MacAddr([2; 6]), plan(&[(6, 1), (149, 9)]));
        assert_eq!(s.channel(|_| true), 149);
    }

    #[test]
    fn rates() {
        assert_eq!(rate(owly_awdl::TxRate::BASIC), TxRate::Ofdm12);
        for (mbps, r) in [(6, TxRate::Ofdm6), (24, TxRate::Ofdm24), (54, TxRate::Ofdm54)] {
            assert_eq!(rate(owly_awdl::TxRate::Legacy(mbps * 2)), r);
        }
    }
}
