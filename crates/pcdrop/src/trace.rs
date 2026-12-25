//! Notes for the log on how a transfer uses the air: when bundles of frames
//! came, how large and fast they were, and when we answered. Never what was in
//! them.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::{Duration, Instant};

use ac3168::RxRate;
use owly_awdl::MacAddr;

/// Silence that ends a visit to our channel.
const APART: Duration = Duration::from_millis(40);
/// Fewer frames than this are no transfer.
const ENOUGH: u32 = 12;
/// Visits written out in full, until there's been none for a while.
const IN_FULL: u32 = 12;
const FORGET: Duration = Duration::from_secs(20);

struct Bundle {
    /// Microseconds since the visit's first, by the card's clock.
    at: u32,
    frames: u32,
    rate: RxRate,
    /// Answers sent since the bundle before.
    answers: u64,
}

struct Visit {
    from: MacAddr,
    begin: Instant,
    last: Instant,
    clock: u32,
    bundles: Vec<Bundle>,
    bytes: usize,
    again: u32,
    signal: i64,
}

/// What's noted of a data frame sent to us.
pub struct Heard {
    pub from: MacAddr,
    pub len: usize,
    pub signal: Option<i8>,
    pub at: u32,
    pub rate: RxRate,
    pub first: bool,
    /// Sent before, says the sender.
    pub again: bool,
}

#[derive(Default)]
pub struct Trace {
    visit: Option<Visit>,
    ended: Option<Instant>,
    written: u32,
    answers: u64,
}

impl Trace {
    /// Notes a frame. `answers` counts what was sent to anyone alone so far.
    /// Returns a line on the visit before, if this begins another.
    pub fn take(&mut self, h: Heard, answers: u64, now: Instant) -> Option<String> {
        let ended = match &self.visit {
            Some(v) if v.from != h.from || now.duration_since(v.last) >= APART => self.end(answers),
            _ => None,
        };
        let v = self.visit.get_or_insert_with(|| {
            self.answers = answers;
            Visit {
                from: h.from,
                begin: now,
                last: now,
                clock: h.at,
                bundles: Vec::new(),
                bytes: 0,
                again: 0,
                signal: 0,
            }
        });
        v.last = now;
        v.bytes += h.len;
        v.again += u32::from(h.again);
        v.signal += i64::from(h.signal.unwrap_or(0));
        match v.bundles.last_mut() {
            Some(b) if !h.first => b.frames += 1,
            _ => v.bundles.push(Bundle {
                at: h.at.wrapping_sub(v.clock),
                frames: 1,
                rate: h.rate,
                answers: answers - std::mem::replace(&mut self.answers, answers),
            }),
        }
        ended
    }

    /// Ends a visit once it's been silent long enough.
    pub fn tick(&mut self, answers: u64, now: Instant) -> Option<String> {
        let over = |v: &Visit| now.duration_since(v.last) >= APART;
        if self.visit.as_ref().is_some_and(over) {
            return self.end(answers);
        }
        None
    }

    fn end(&mut self, answers: u64) -> Option<String> {
        let v = self.visit.take()?;
        let frames: u32 = v.bundles.iter().map(|b| b.frames).sum();
        if frames < ENOUGH {
            return None;
        }
        let away = self.ended.map(|e| v.begin.saturating_duration_since(e));
        self.ended = Some(v.last);
        if away.is_none_or(|a| a > FORGET) {
            self.written = 0;
        }
        self.written += 1;
        let mut rates: BTreeMap<RxRate, u32> = BTreeMap::new();
        for b in &v.bundles {
            *rates.entry(b.rate).or_default() += b.frames;
        }
        let last = v.bundles.last().map_or(0, |b| b.at);
        let mut line = format!(
            "a visit after {} ms: {} ms, {frames} frames in {} bundles, {} KB, {} sent before, \
             {} dBm, rates {rates:?}, {} answers after the last",
            away.map_or(0, |a| a.as_millis()),
            last / 1000,
            v.bundles.len(),
            v.bytes / 1000,
            v.again,
            v.signal / i64::from(frames),
            answers - self.answers,
        );
        if self.written <= IN_FULL {
            line.push_str("; ms:frames(answers before)");
            for b in &v.bundles {
                let _ = write!(line, " {:.1}:{}({})", f64::from(b.at) / 1000.0, b.frames, b.answers);
            }
        }
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_up_a_visit() {
        let mut t = Trace::default();
        let start = Instant::now();
        let heard = |at, first| Heard {
            from: MacAddr([6; 6]),
            len: 1500,
            signal: Some(-50),
            at,
            rate: RxRate::Ht(7),
            first,
            again: false,
        };
        // Around the end of the card's clock.
        for i in 0..20u32 {
            let at = (u32::MAX - 999).wrapping_add(i / 10 * 3000);
            let now = start + Duration::from_millis(i.into());
            assert_eq!(t.take(heard(at, i % 10 == 0), u64::from(i / 10) * 4, now), None);
        }
        assert_eq!(t.tick(9, start + Duration::from_millis(30)), None);
        let line = t.tick(9, start + Duration::from_millis(70)).unwrap();
        assert!(line.contains("3 ms, 20 frames in 2 bundles, 30 KB, 0 sent before, -50 dBm"), "{line}");
        assert!(line.contains("5 answers after the last"), "{line}");
        assert!(line.ends_with(" 0.0:10(0) 3.0:10(4)"), "{line}");
        // A few frames are nobody's transfer.
        t.take(heard(0, true), 9, start + Duration::from_secs(1));
        assert_eq!(t.tick(9, start + Duration::from_secs(2)), None);
    }
}
