//! Bundled frames (802.11's A-MPDUs): keeping what arrives in order.
//!
//! A phone that has agreed on a Block Ack session sends many frames in one
//! go, and the card answers them all at once. Frames lost on the way come
//! again later, so for a moment there are gaps; TCP would take those for
//! congestion and slow down, so frames after a gap wait here for it to fill.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use owly_awdl::{BSSID, MacAddr};

const WINDOW: u16 = 64;
/// How long a gap may hold up what came after it.
const HOLD: Duration = Duration::from_millis(120);
/// Frames after which a session is judged.
const TRIAL: u32 = 200;
/// How long a phone in the middle of something may be silent, and how many
/// frames make it that.
const SILENT: Duration = Duration::from_millis(2500);
const BUSY: u32 = 8;
/// Frames missing before a session is judged by them, and the most that a
/// phone can have skipped rather than started its numbers over.
const LOST: u32 = 12;
const SKIP_MAX: u16 = 512;
/// Senders remembered for telling repeats.
const SENDERS_MAX: usize = 32;
/// Gaps given up on that may still be filled.
const MISSED_MAX: usize = 128;

const QOS_DATA: u8 = 0x88;
const BLOCK_ACK_REQUEST: u8 = 0x84;
const ACTION: u8 = 0xd0;

/// Sequence numbers count to 4096 and start over.
fn ahead(seq: u16, of: u16) -> u16 {
    seq.wrapping_sub(of) & 0xfff
}

/// A phone's wish to start or end a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    Start { from: MacAddr, tid: u8, ssn: u16 },
    End { from: MacAddr, tid: u8 },
}

fn mac(frame: &[u8], at: usize) -> Option<MacAddr> {
    Some(MacAddr(frame.get(at..at + 6)?.try_into().ok()?))
}

fn le16(frame: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(frame.get(at..at + 2)?.try_into().ok()?))
}

/// Reads a Block Ack action frame sent to `me`.
pub fn wish(frame: &[u8], me: MacAddr) -> Option<Wish> {
    if *frame.first()? != ACTION || mac(frame, 4)? != me || mac(frame, 16)? != BSSID {
        return None;
    }
    let from = mac(frame, 10)?;
    match frame.get(24..26)? {
        [3, 0] => Some(Wish::Start {
            from,
            tid: (le16(frame, 27)? >> 2 & 0xf) as u8,
            ssn: le16(frame, 31)? >> 4,
        }),
        [3, 2] => {
            let params = le16(frame, 26)?;
            // Only the sender's side of a session is ours to answer.
            (params & 1 << 11 != 0).then_some(Wish::End {
                from,
                tid: (params >> 12) as u8,
            })
        }
        _ => None,
    }
}

/// The frame that ends a session from our side.
pub fn end_frame(me: MacAddr, peer: MacAddr, tid: u8, seq: u16) -> Vec<u8> {
    let mut f = vec![ACTION, 0, 0, 0];
    f.extend(peer.0);
    f.extend(me.0);
    f.extend(BSSID.0);
    f.extend((seq << 4).to_le_bytes());
    f.extend([3, 2]);
    f.extend((u16::from(tid) << 12).to_le_bytes());
    f.extend(39u16.to_le_bytes()); // "timed out"
    f
}

struct Session<T> {
    /// The next sequence number to hand on.
    head: u16,
    /// What came after a gap, by distance from `head`.
    waiting: VecDeque<Option<T>>,
    since: Option<Instant>,
    /// The last frame, and how many came shortly before it.
    last: Option<Instant>,
    recent: u32,
    /// Given up on. A phone away on another channel can send them seconds
    /// later, and won't again.
    missed: VecDeque<u16>,
    frames: u32,
    repeats: u32,
    /// Never came, as far as we know.
    lost: u32,
    /// The phone is close by. One that isn't loses frames in any case.
    near: bool,
}

impl<T> Session<T> {
    fn new(ssn: u16) -> Session<T> {
        Session {
            head: ssn & 0xfff,
            waiting: VecDeque::new(),
            since: None,
            last: None,
            recent: 0,
            missed: VecDeque::new(),
            frames: 0,
            repeats: 0,
            lost: 0,
            near: false,
        }
    }

    fn push(&mut self, seq: u16, frame: T, now: Instant, out: &mut Vec<T>) {
        self.frames += 1;
        self.recent = match self.last {
            Some(l) if now.duration_since(l) < SILENT => self.recent + 1,
            _ => 1,
        };
        self.last = Some(now);
        let mut at = ahead(seq, self.head);
        if at >= 2048 {
            match self.missed.iter().position(|&m| m == seq) {
                Some(i) => {
                    self.missed.remove(i);
                    self.lost = self.lost.saturating_sub(1);
                    out.push(frame);
                }
                None => self.repeats += 1,
            }
            return;
        }
        if at >= WINDOW {
            let by = at - WINDOW + 1;
            self.advance(by, out);
            at -= by;
        }
        let at = usize::from(at);
        if self.waiting.len() <= at {
            self.waiting.resize_with(at + 1, || None);
        }
        if self.waiting[at].is_some() {
            self.repeats += 1;
            return;
        }
        self.waiting[at] = Some(frame);
        self.release(now, out);
    }

    /// Moves on by `by`, handing on what's there and giving up on the rest.
    fn advance(&mut self, by: u16, out: &mut Vec<T>) {
        for i in 0..by.min(WINDOW) {
            match self.waiting.pop_front() {
                Some(Some(f)) => out.push(f),
                _ => {
                    self.missed.push_back(self.head.wrapping_add(i) & 0xfff);
                    self.lost += 1;
                }
            }
        }
        while self.missed.len() > MISSED_MAX {
            self.missed.pop_front();
        }
        self.head = self.head.wrapping_add(by) & 0xfff;
    }

    /// Hands on everything up to the first gap.
    fn release(&mut self, now: Instant, out: &mut Vec<T>) {
        let before = self.head;
        while let Some(Some(_)) = self.waiting.front() {
            self.advance(1, out);
        }
        if self.waiting.is_empty() {
            self.since = None;
        } else if self.since.is_none() || self.head != before {
            self.since = Some(now);
        }
    }

    fn tick(&mut self, now: Instant, out: &mut Vec<T>) {
        if self.since.is_some_and(|s| now.duration_since(s) >= HOLD) {
            let gap = self.waiting.iter().take_while(|f| f.is_none()).count();
            self.advance(gap as u16, out);
            self.since = None;
            self.release(now, out);
        }
    }

    /// Many frames came, and then none. Phones come by once a second.
    fn is_silent(&self, now: Instant) -> bool {
        self.recent >= BUSY && self.last.is_some_and(|l| now.duration_since(l) >= SILENT)
    }

    /// Hands on all of it, gaps or not.
    fn settle(&mut self, out: &mut Vec<T>) {
        self.advance(self.waiting.len() as u16, out);
        self.since = None;
    }

    /// The session that follows this one from `ssn` on. What the phone
    /// numbered in between never came.
    fn next(&self, ssn: u16) -> Session<T> {
        let end = self.head.wrapping_add(self.waiting.len() as u16);
        let skipped = match ahead(ssn, end) {
            n @ 0..SKIP_MAX => u32::from(n),
            _ => 0,
        };
        Session {
            frames: self.frames,
            repeats: self.repeats,
            lost: self.lost + skipped,
            ..Session::new(ssn)
        }
    }

    /// Every bundle coming again means our answers don't reach the phone;
    /// more missing than there, that its bundles don't reach us.
    fn is_broken(&self) -> bool {
        self.frames >= TRIAL && self.repeats * 2 > self.frames
            || self.near && self.lost >= LOST && self.lost > self.frames
    }
}

/// Puts frames in order and leaves out repeats.
#[derive(Default)]
pub struct Orderer {
    sessions: HashMap<(MacAddr, u8), Session<Received>>,
    /// Those that ended, which others may follow.
    past: HashMap<(MacAddr, u8), Session<Received>>,
    /// The last frame of each sender without a session.
    last: HashMap<(MacAddr, u8), u16>,
    pub repeats: u64,
}

type Received = owly_awdl::driver::Received;

impl Orderer {
    /// `near` is whether the phone's wish was heard loud and clear.
    pub fn start(
        &mut self,
        from: MacAddr,
        tid: u8,
        ssn: u16,
        near: bool,
        out: &mut Vec<Received>,
    ) {
        self.end(from, tid, out);
        let mut new = match self.past.remove(&(from, tid)) {
            Some(old) => old.next(ssn),
            None => Session::new(ssn),
        };
        new.near = near;
        self.sessions.insert((from, tid), new);
    }

    pub fn end(&mut self, from: MacAddr, tid: u8, out: &mut Vec<Received>) {
        if let Some(mut old) = self.sessions.remove(&(from, tid)) {
            old.settle(out);
            if self.past.len() >= SENDERS_MAX {
                self.past.clear();
            }
            self.past.insert((from, tid), old);
        }
    }

    pub fn silent(&self, now: Instant) -> Vec<(MacAddr, u8)> {
        let silent = self.sessions.iter().filter(|(_, s)| s.is_silent(now));
        silent.map(|(k, _)| *k).collect()
    }

    pub fn sessions(&self) -> Vec<(MacAddr, u8)> {
        self.sessions.keys().copied().collect()
    }

    pub fn has_sessions(&self) -> bool {
        !self.sessions.is_empty()
    }

    /// Takes a frame, and puts what may now be handed on into `out`.
    pub fn take(&mut self, frame: Received, now: Instant, out: &mut Vec<Received>) {
        let b = &frame.bytes;
        let (Some(to), Some(from)) = (mac(b, 4), mac(b, 10)) else {
            return out.push(frame);
        };
        if to.is_multicast() || b[0] != QOS_DATA || b.len() < 26 {
            return out.push(frame);
        }
        let tid = b[24] & 0xf;
        let control = u16::from_le_bytes([b[22], b[23]]);
        if let Some(s) = self.sessions.get_mut(&(from, tid)) {
            let before = s.repeats;
            s.push(control >> 4, frame, now, out);
            self.repeats += u64::from(s.repeats - before);
            return;
        }
        let again = b[1] & 0x08 != 0;
        if self.last.len() >= SENDERS_MAX && !self.last.contains_key(&(from, tid)) {
            self.last.clear();
        }
        if self.last.insert((from, tid), control) == Some(control) && again {
            self.repeats += 1;
            return;
        }
        out.push(frame);
    }

    /// Takes a Block Ack Request to `me`: the phone gave up on what's before
    /// the number in it. Says whether the frame was one.
    pub fn take_request(
        &mut self,
        b: &[u8],
        me: MacAddr,
        now: Instant,
        out: &mut Vec<Received>,
    ) -> bool {
        if b.first() != Some(&BLOCK_ACK_REQUEST) || mac(b, 4) != Some(me) {
            return false;
        }
        if let (Some(from), Some(control), Some(start)) = (mac(b, 10), le16(b, 16), le16(b, 18))
            && let Some(s) = self.sessions.get_mut(&(from, (control >> 12) as u8))
        {
            let by = ahead(start >> 4, s.head);
            if by < 2048 {
                s.advance(by, out);
                s.release(now, out);
            }
        }
        true
    }

    /// Lets go of what has waited too long. Returns the sessions that don't
    /// work, which are over.
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Received>) -> Vec<(MacAddr, u8)> {
        let mut broken = Vec::new();
        for (key, s) in &mut self.sessions {
            s.tick(now, out);
            if s.is_broken() {
                broken.push(*key);
            }
        }
        for &(from, tid) in &broken {
            self.end(from, tid, out);
        }
        broken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: MacAddr = MacAddr([2, 0, 0, 0, 0, 1]);
    const PHONE: MacAddr = MacAddr([6, 0, 0, 0, 0, 2]);

    fn run(ssn: u16, seqs: &[u16]) -> (Session<u16>, Vec<u16>) {
        let mut s = Session::new(ssn);
        let mut out = Vec::new();
        let now = Instant::now();
        for &q in seqs {
            s.push(q, q, now, &mut out);
        }
        (s, out)
    }

    #[test]
    fn fills_gaps() {
        assert_eq!(run(10, &[10, 12, 13, 11, 14]).1, [10, 11, 12, 13, 14]);
        // Around the end of the numbers.
        assert_eq!(run(4094, &[4095, 0, 4094, 1]).1, [4094, 4095, 0, 1]);
    }

    #[test]
    fn drops_repeats() {
        let (s, out) = run(0, &[0, 0, 1, 3, 3, 2, 1]);
        assert_eq!(out, [0, 1, 2, 3]);
        assert_eq!(s.repeats, 3);
        assert!(!s.is_broken());
    }

    #[test]
    fn a_gap_only_holds_up_so_long() {
        let (mut s, mut out) = run(0, &[0, 2, 3, 5]);
        let now = Instant::now();
        s.tick(now, &mut out);
        assert_eq!(out, [0]);
        s.tick(now + HOLD * 2, &mut out);
        assert_eq!(out, [0, 2, 3]);
        s.tick(now + HOLD * 4, &mut out);
        assert_eq!(out, [0, 2, 3, 5]);
        assert_eq!(s.head, 6);
        // Late is better than never, but only once.
        for seq in [4, 1, 1, 0] {
            s.push(seq, seq, now, &mut out);
        }
        assert_eq!(out, [0, 2, 3, 5, 4, 1]);
    }

    #[test]
    fn moves_on_with_the_phone() {
        // Far ahead: what was waiting goes, and the window follows.
        let (s, out) = run(0, &[1, 70]);
        assert_eq!(out, [1]);
        assert_eq!(s.head, 7);
        let (s, out) = run(0, &[1, 2000]);
        assert_eq!((s.head, out), (1937, vec![1]));
        assert_eq!(s.waiting.len(), 64);
    }

    #[test]
    fn notices_unanswered_bundles() {
        let mut s = Session::new(0);
        let mut out = Vec::new();
        for i in 0..TRIAL as u16 {
            s.push(i / 4, (), Instant::now(), &mut out);
        }
        assert!(s.is_broken());
    }

    #[test]
    fn notices_a_phone_gone_silent() {
        let mut o = Orderer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        o.start(PHONE, 5, 0, true, &mut out);
        for seq in 0..BUSY as u16 {
            assert!(o.silent(now + SILENT * 2).is_empty(), "small talk");
            o.take(data(seq, false), now, &mut out);
        }
        assert!(o.silent(now + SILENT / 2).is_empty());
        assert_eq!(o.silent(now + SILENT), [(PHONE, 5)]);
    }

    #[test]
    fn notices_bundles_that_never_come() {
        // As on 2026-12-25: single frames came, and then hardly any.
        let mut o = Orderer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        o.start(PHONE, 5, 158, true, &mut out);
        for seq in 158..162 {
            o.take(data(seq, false), now, &mut out);
        }
        o.end(PHONE, 5, &mut out);
        assert!(o.tick(now, &mut out).is_empty());
        o.start(PHONE, 5, 186, false, &mut out);
        assert!(o.tick(now, &mut out).is_empty(), "far away");
        o.start(PHONE, 5, 186, true, &mut out);
        assert_eq!(o.tick(now, &mut out), [(PHONE, 5)]);

        // Losing a tenth is life, and numbers may start over.
        let mut s: Session<u16> = Session::new(4000);
        let mut kept = Vec::new();
        for q in (0..400).filter(|q| q % 10 != 3) {
            let q = (4000 + q) & 0xfff;
            s.push(q, q, now, &mut kept);
        }
        assert!(s.lost >= 30 && !s.is_broken());
        assert_eq!(s.next(0).lost, s.lost);
    }

    fn data(seq: u16, again: bool) -> Received {
        let mut b = vec![QOS_DATA, if again { 8 } else { 0 }, 0, 0];
        b.extend(ME.0);
        b.extend(PHONE.0);
        b.extend(BSSID.0);
        b.extend((seq << 4).to_le_bytes());
        b.extend([5, 0, 1, 2, 3]);
        Received { bytes: b, rssi: None }
    }

    fn seqs(out: &[Received]) -> Vec<u16> {
        out.iter().map(|r| le16(&r.bytes, 22).unwrap() >> 4).collect()
    }

    #[test]
    fn orders_only_within_a_session() {
        let mut o = Orderer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        for (seq, again) in [(7, false), (7, true), (9, false), (8, false)] {
            o.take(data(seq, again), now, &mut out);
        }
        assert_eq!((seqs(&out), o.repeats), (vec![7, 9, 8], 1));

        out.clear();
        o.start(PHONE, 5, 20, true, &mut out);
        o.take(data(21, false), now, &mut out);
        o.take(data(23, false), now, &mut out);
        assert!(out.is_empty());
        // The phone says it won't send 20 again.
        let mut bar = vec![BLOCK_ACK_REQUEST, 0, 0, 0];
        bar.extend(ME.0);
        bar.extend(PHONE.0);
        bar.extend((5u16 << 12 | 5).to_le_bytes());
        bar.extend((21u16 << 4).to_le_bytes());
        assert!(o.take_request(&bar, ME, now, &mut out));
        assert_eq!(seqs(&out), [21]);
        o.end(PHONE, 5, &mut out);
        assert_eq!(seqs(&out), [21, 23]);
        assert!(!o.has_sessions());
        assert!(!o.take_request(&bar, PHONE, now, &mut out), "another's");
    }

    #[test]
    fn reads_wishes() {
        let mut f = vec![ACTION, 0, 0, 0];
        f.extend(ME.0);
        f.extend(PHONE.0);
        f.extend(BSSID.0);
        f.extend([0, 0]);
        let head = f.clone();
        f.extend([3, 0, 9]);
        f.extend((64u16 << 6 | 6 << 2 | 2).to_le_bytes());
        f.extend([0, 0]);
        f.extend((1234u16 << 4).to_le_bytes());
        let want = Wish::Start { from: PHONE, tid: 6, ssn: 1234 };
        assert_eq!(wish(&f, ME), Some(want));
        assert_eq!(wish(&f, PHONE), None);
        assert_eq!(wish(&f[..30], ME), None);
        let mut end = head;
        end.extend([3, 2]);
        end.extend((6u16 << 12 | 1 << 11).to_le_bytes());
        end.extend([1, 0]);
        assert_eq!(wish(&end, ME), Some(Wish::End { from: PHONE, tid: 6 }));
        // Ours, seen from the phone, ends its session as the sender of it.
        let ours = end_frame(ME, PHONE, 6, 5);
        assert_eq!(ours.len(), 30);
        assert_eq!(wish(&ours, PHONE), None);
    }
}
