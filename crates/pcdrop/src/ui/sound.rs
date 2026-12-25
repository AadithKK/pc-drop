//! Sounds, made here rather than recorded: small glasses, softly struck.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use windows_sys::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
    waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutUnprepareHeader, waveOutWrite,
};

/// What there is to hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    /// Something from the user's own device starts coming in.
    Arrive,
    /// Someone else asks.
    Ask,
    Done,
    Fail,
}

impl Sound {
    pub const ALL: [Sound; 4] = [Sound::Arrive, Sound::Ask, Sound::Done, Sound::Fail];
}

pub const RATE: u32 = 44_100;

struct Mix {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Mix {
    fn new(seconds: f32) -> Mix {
        let n = (seconds * RATE as f32) as usize;
        Mix {
            left: vec![0.0; n],
            right: vec![0.0; n],
        }
    }

    /// Adds `f` of the seconds since `at`. `pan` is -1 for left to 1.
    fn add(&mut self, at: f32, pan: f32, mut f: impl FnMut(f32) -> f32) {
        let from = (at * RATE as f32) as usize;
        let (l, r) = (((1.0 - pan) / 2.0).sqrt(), ((1.0 + pan) / 2.0).sqrt());
        for i in from..self.left.len() {
            let v = f((i - from) as f32 / RATE as f32);
            self.left[i] += v * l;
            self.right[i] += v * r;
        }
    }

    /// A small glass touched with something soft: `ring` is how long it
    /// goes on.
    fn glass(&mut self, at: f32, freq: f32, ring: f32, gain: f32, pan: f32) {
        // How a cup rings: its overtones aren't a string's.
        for (partial, much, dies) in [(1.0, 1.0, 1.0), (2.32, 0.16, 2.1), (4.25, 0.05, 4.0)] {
            self.add(at, pan, |t| {
                (TAU * freq * partial * t).sin()
                    * (1.0 - (-t * 260.0).exp())
                    * (-t * dies / ring).exp()
                    * gain
                    * much
            });
        }
    }

    /// A room around it.
    fn room(&mut self, wet: f32) {
        for (side, combs) in [
            (&mut self.left, [1557, 1277, 1422, 1116]),
            (&mut self.right, [1580, 1300, 1445, 1139]),
        ] {
            let dry = side.clone();
            let mut sum = vec![0.0f32; dry.len()];
            for delay in combs {
                let mut line = vec![0.0f32; delay];
                let mut dull = 0.0f32;
                for (i, d) in dry.iter().enumerate() {
                    let out = line[i % delay];
                    dull += (out - dull) * 0.55;
                    line[i % delay] = d + dull * 0.80;
                    sum[i] += out * 0.25;
                }
            }
            for delay in [225, 556] {
                let mut line = vec![0.0f32; delay];
                for (i, s) in sum.iter_mut().enumerate() {
                    let old = line[i % delay];
                    let v = *s + old * 0.5;
                    line[i % delay] = v;
                    *s = old - v * 0.5;
                }
            }
            for (v, s) in side.iter_mut().zip(sum) {
                *v += s * wet;
            }
        }
    }

    /// Ends quietly, at most `peak` loud, as Windows takes it.
    fn finish(mut self, peak: f32) -> Vec<i16> {
        let n = self.left.len();
        let fade = (n / 5).max(1);
        for i in 0..fade {
            let k = i as f32 / fade as f32;
            self.left[n - 1 - i] *= k;
            self.right[n - 1 - i] *= k;
        }
        let most = self
            .left
            .iter()
            .chain(&self.right)
            .fold(1e-6f32, |m, v| m.max(v.abs()));
        let gain = peak / most * f32::from(i16::MAX);
        self.left
            .iter()
            .zip(&self.right)
            .flat_map(|(l, r)| [(l * gain) as i16, (r * gain) as i16])
            .collect()
    }
}

/// Left and right by turns, at [`RATE`].
pub fn render(sound: Sound) -> Vec<i16> {
    let (mut m, peak) = match sound {
        Sound::Arrive => {
            let mut m = Mix::new(0.9);
            m.glass(0.0, 880.0, 0.11, 1.0, 0.0);
            (m, 0.20)
        }
        Sound::Ask => {
            let mut m = Mix::new(1.3);
            m.glass(0.0, 880.0, 0.15, 0.9, -0.15);
            m.glass(0.16, 880.0, 0.20, 1.0, 0.15);
            (m, 0.28)
        }
        Sound::Done => {
            let mut m = Mix::new(1.9);
            m.glass(0.0, 880.0, 0.20, 0.8, -0.2);
            m.glass(0.11, 1318.5, 0.36, 1.0, 0.2);
            (m, 0.30)
        }
        Sound::Fail => {
            let mut m = Mix::new(1.3);
            m.glass(0.0, 440.0, 0.16, 1.0, -0.1);
            m.glass(0.17, 349.2, 0.24, 1.0, 0.1);
            (m, 0.28)
        }
    };
    m.room(0.5);
    m.finish(peak)
}

/// Plays sounds, several at once if need be.
pub struct Player(mpsc::Sender<Sound>);

/// More at once than this would only be noise.
const VOICES: usize = 8;

struct Voice {
    device: HWAVEOUT,
    header: Box<WAVEHDR>,
    /// What `header` points to.
    _samples: Arc<Vec<i16>>,
}

impl Voice {
    fn start(samples: &Arc<Vec<i16>>) -> Option<Voice> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let size = size_of::<WAVEHDR>() as u32;
        let mut v = Voice {
            device: std::ptr::null_mut(),
            header: Box::new(WAVEHDR {
                lpData: samples.as_ptr().cast_mut().cast(),
                dwBufferLength: (samples.len() * 2) as u32,
                ..Default::default()
            }),
            _samples: samples.clone(),
        };
        // SAFETY: the header and samples stay put until the device is done
        // with them; see `end`.
        unsafe {
            // No loudspeaker: no sound.
            if waveOutOpen(&mut v.device, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) != 0 {
                return None;
            }
            if waveOutPrepareHeader(v.device, &mut *v.header, size) != 0
                || waveOutWrite(v.device, &mut *v.header, size) != 0
            {
                v.end();
                return None;
            }
        }
        Some(v)
    }

    fn is_done(&self) -> bool {
        // SAFETY: Windows sets the flag from another thread.
        let flags = unsafe { std::ptr::read_volatile(&raw const self.header.dwFlags) };
        flags & WHDR_DONE != 0
    }

    fn end(&mut self) {
        // SAFETY: the device is ours and closed once.
        unsafe {
            waveOutUnprepareHeader(self.device, &mut *self.header, size_of::<WAVEHDR>() as u32);
            waveOutClose(self.device);
        }
    }
}

impl Player {
    pub fn new() -> Player {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("sounds".into())
            .spawn(move || run(&rx));
        Player(tx)
    }

    pub fn play(&self, sound: Sound) {
        let _ = self.0.send(sound);
    }
}

impl Default for Player {
    fn default() -> Player {
        Player::new()
    }
}

fn run(rx: &mpsc::Receiver<Sound>) {
    let mut made: HashMap<Sound, Arc<Vec<i16>>> = HashMap::new();
    // Made ahead, so none comes late.
    for s in Sound::ALL {
        made.insert(s, Arc::new(render(s)));
    }
    let mut voices: Vec<Voice> = Vec::new();
    loop {
        let next = if voices.is_empty() {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(Duration::from_millis(100))
        };
        voices.retain_mut(|v| {
            let done = v.is_done();
            if done {
                v.end();
            }
            !done
        });
        match next {
            Ok(sound) if voices.len() < VOICES => {
                let samples = made
                    .entry(sound)
                    .or_insert_with(|| Arc::new(render(sound)));
                voices.extend(Voice::start(samples));
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            // The last ones play out.
            Err(mpsc::RecvTimeoutError::Disconnected) if voices.is_empty() => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_clean() {
        for s in Sound::ALL {
            let v = render(s);
            let most = v.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!(most > 900 && most < 20_000, "{s:?}: {most}");
            // A jump at either end would click.
            assert!(v[..2].iter().all(|v| v.abs() < 600), "{s:?} starts at {:?}", &v[..2]);
            assert!(v[v.len() - 2..].iter().all(|v| v.abs() < 40), "{s:?}");
            assert!(v.len() < RATE as usize * 2 * 3);
        }
    }

    /// Silent, and needs a loudspeaker: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn windows_plays_them() {
        let silence = Arc::new(vec![0i16; RATE as usize / 5 * 2]);
        let mut voices: Vec<_> = (0..3).map(|_| Voice::start(&silence).expect("a device")).collect();
        let start = std::time::Instant::now();
        while !voices.iter().all(Voice::is_done) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        voices.iter_mut().for_each(Voice::end);
    }
}
