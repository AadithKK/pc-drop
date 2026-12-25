//! Finding out how the card answers bundled frames.
//!
//! The firmware takes our wishes in several setups, but doesn't say in which
//! it really answers a phone's bundles, and in the plainest one it doesn't.
//! So they're tried in turn, judged by what phones do, down to the one that
//! is known to work and goes without bundles.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ac3168::Setup;

/// In the order to try them in. After the last comes [`Setup::PLAIN`]. As a
/// station and through peers, the firmware crashes (0x21a0).
const TRIALS: [Setup; 3] = [
    Setup { station: true, ht: true, through_peer: false },
    Setup { station: false, ht: true, through_peer: false },
    Setup { station: false, ht: true, through_peer: true },
];
/// To change with the list, so that the search starts over.
const LIST: &str = "3";
/// A setup in which nothing is heard for this long is no good.
const DEAF: Duration = Duration::from_secs(40);

static AT: AtomicUsize = AtomicUsize::new(usize::MAX);

fn note() -> PathBuf {
    std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
        .join(r"PC Drop\radio-setup.txt")
}

fn read(text: &str) -> usize {
    match text.split_whitespace().collect::<Vec<_>>()[..] {
        [LIST, at] => at.parse().unwrap_or(0).min(TRIALS.len()),
        _ => 0,
    }
}

fn at() -> usize {
    if AT.load(Ordering::Relaxed) == usize::MAX {
        let at = std::fs::read_to_string(note()).map_or(0, |t| read(&t));
        AT.store(at, Ordering::Relaxed);
    }
    AT.load(Ordering::Relaxed)
}

/// The setup to use now, and whether phones may bundle in it.
pub fn current() -> (Setup, bool) {
    match TRIALS.get(at()) {
        Some(s) => (*s, true),
        None => (Setup::PLAIN, false),
    }
}

/// Gives up on the setup in use, for good.
pub fn next(why: &str) {
    let to = (at() + 1).min(TRIALS.len());
    AT.store(to, Ordering::Relaxed);
    tracing::info!("radio setup {} is no good: {why}; on to {to}", to - 1);
    if let Err(e) = std::fs::write(note(), format!("{LIST} {to}\n")) {
        tracing::warn!("couldn't note the radio setup: {e}");
    }
}

/// Whether the card is deaf in this setup. The rest shows only when a phone
/// sends something: the card says phones don't confirm our answers even when
/// they plainly took them.
pub fn is_deaf(up: Duration, heard: u64, company: bool) -> bool {
    company && heard == 0 && up >= DEAF
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_silence() {
        let s = Duration::from_secs;
        assert!(is_deaf(s(40), 0, true));
        assert!(!is_deaf(s(39), 0, true));
        assert!(!is_deaf(s(40), 1, true));
        assert!(!is_deaf(s(40), 0, false), "nobody's here");
    }

    #[test]
    fn reads_its_note() {
        assert_eq!(read("3 2\n"), 2);
        assert_eq!(read("3 99"), TRIALS.len());
        for old in ["", "1 2", "3", "3 x", "3 2 3"] {
            assert_eq!(read(old), 0, "{old:?}");
        }
    }
}
