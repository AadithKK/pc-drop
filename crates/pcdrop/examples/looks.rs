//! Saves pictures of the pop-up at chosen moments, on made-up backgrounds
//! and without a window, and the sounds.
//!
//! `cargo run -p pcdrop --example looks -- <folder> [name…]`

use std::path::Path;

use pcdrop::offer::{Description, Kind};
use pcdrop::ui::anim::Pixels;
use pcdrop::ui::gfx::{Backdrop, Gpu};
use pcdrop::ui::popup::{Place, Popup};
use pcdrop::ui::sound::{RATE, Sound, render};

const W: u32 = 458;
const H: u32 = 340;
const SCALE: f32 = 2.0;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("a folder");
    let only: Vec<String> = args.collect();
    let wanted = |name: &str| only.is_empty() || only.contains(&name.to_string());
    if wanted("sounds") {
        for s in Sound::ALL {
            wav(&Path::new(&dir).join(format!("{s:?}.wav")), &render(s));
        }
    }
    let gpu = Gpu::new().unwrap();
    let grounds: Vec<(&str, Pixels)> = vec![
        ("sunset", beach(W * 2, H * 2)),
        ("text", page(W * 2, H * 2, false)),
        ("code", page(W * 2, H * 2, true)),
        ("grid", grid(W * 2, H * 2)),
    ];
    for (name, moments, run) in stories() {
        if !wanted(name) {
            continue;
        }
        let rows: Vec<Vec<Vec<u8>>> = grounds
            .iter()
            .map(|(_, g)| {
                let back = gpu.backdrop(g.width, g.height, Some(&g.bgra)).unwrap();
                strip(&gpu, &back, g, &moments, &*run)
            })
            .collect();
        save(&rows, &Path::new(&dir).join(format!("{name}.png")));
    }
}

type Run = Box<dyn Fn(&mut Popup, &Gpu, u32)>;

/// What happens at each 60th of a second, and when to look.
fn stories() -> Vec<(&'static str, Vec<f32>, Run)> {
    let mb = 1u64 << 20;
    let photo = |gpu: &Gpu| {
        let p = beach(540, 405);
        gpu.picture(p.width, p.height, &p.bgra).unwrap()
    };
    let shot = move || offer("a photo", "", Some(6 * mb), Kind::Photo);
    vec![
        (
            "in",
            vec![0.05, 0.12, 0.20, 0.30, 0.42, 0.9],
            Box::new(move |p, gpu, n| {
                if n == 0 {
                    p.take(1, shot(), Some(photo(gpu)));
                }
            }),
        ),
        (
            "out",
            vec![2.72, 2.80, 2.88, 2.96, 3.08, 3.25],
            Box::new(move |p, gpu, n| {
                if n == 0 {
                    p.take(1, shot(), Some(photo(gpu)));
                    p.arrived(1, "Photo saved".into(), true);
                }
            }),
        ),
        (
            "states",
            vec![1.5, 4.0, 5.0, 7.0, 9.0, 11.0],
            Box::new(move |p, gpu, n| match n {
                0 => p.ask(1, shot(), Some(photo(gpu)), true, false),
                100 => p.accepted(1),
                101..=239 => p.progress(1, u64::from(n - 100) * mb / 40),
                255 => p.arrived(1, "Photo saved".into(), true),
                330 => {
                    p.take(2, offer("a file", "report.pdf", Some(mb), Kind::File), None);
                    p.failed(2, "Alex’s iPhone stopped sending. Keep it close by and send it again.".into());
                }
                430 => {
                    let link = offer("a link", "https://www.apple.com/newsroom/2026/iphone", None, Kind::Link);
                    p.ask(3, link, None, true, false);
                }
                550 => {
                    p.gone(3);
                    p.ask(4, offer("a file", "holiday.pdf", Some(90 * mb), Kind::File), None, false, true);
                }
                _ => {}
            }),
        ),
    ]
}

fn offer(what: &str, name: &str, total: Option<u64>, kind: Kind) -> Description {
    Description {
        who: "Alex’s iPhone".into(),
        what: what.into(),
        name: name.into(),
        count: 1,
        total,
        links: kind == Kind::Link,
        program: false,
        kind,
    }
}

/// The pop-up at each moment, over the background.
fn strip(gpu: &Gpu, back: &Backdrop, g: &Pixels, moments: &[f32], run: &dyn Fn(&mut Popup, &Gpu, u32)) -> Vec<Vec<u8>> {
    let mut p = Popup::new(false, false);
    p.place(Place {
        icon: (338.0, H as f32 - 24.0),
        corner: (W as f32 - 14.0, H as f32 - 62.0),
        down: false,
    });
    let light: f32 = g.bgra.chunks_exact(4).skip((g.width * g.height / 2) as usize).map(|p| f32::from(p[1])).sum::<f32>()
        / (g.width * g.height / 2) as f32
        / 255.0;
    p.lit(light);
    let target = gpu.offscreen(g.width, g.height).unwrap();
    let mut out = Vec::new();
    let mut n = 0u32;
    while out.len() < moments.len() {
        run(&mut p, gpu, n);
        p.step(1.0 / 60.0);
        if n == 0 {
            p.draw(gpu, &target, Some(back), SCALE).unwrap();
        }
        n += 1;
        if n as f32 / 60.0 >= moments[out.len()] {
            p.draw(gpu, &target, Some(back), SCALE).unwrap();
            let v = gpu.read(&target).unwrap();
            let mut rgb = Vec::with_capacity(v.len() / 4 * 3);
            for (a, b) in v.chunks_exact(4).zip(g.bgra.chunks_exact(4)) {
                let left = 1.0 - f32::from(a[3]) / 255.0;
                for c in [2, 1, 0] {
                    rgb.push((f32::from(a[c]) + f32::from(b[c]) * left).min(255.0) as u8);
                }
            }
            out.push(rgb);
        }
    }
    out
}

fn save(rows: &[Vec<Vec<u8>>], to: &Path) {
    let (w, h) = ((W * 2) as usize, (H * 2) as usize);
    let mut all = Vec::new();
    for row in rows {
        for y in 0..h {
            for one in row {
                all.extend_from_slice(&one[y * w * 3..(y + 1) * w * 3]);
            }
        }
    }
    let file = std::fs::File::create(to).unwrap();
    let mut e = png::Encoder::new(file, (w * rows[0].len()) as u32, (h * rows.len()) as u32);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&all).unwrap();
    println!("{}", to.display());
}

/// Straight lines, which show what's bent.
fn grid(width: u32, height: u32) -> Pixels {
    let mut bgra = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let on = x % 48 < 5 || y % 48 < 5;
            let v = if on { [255, 255, 255] } else { [(x * 200 / width) as u8 + 20, 70, 190] };
            bgra.extend([v[2], v[1], v[0], 255]);
        }
    }
    Pixels { width, height, bgra }
}

/// Something like a page of writing.
fn page(width: u32, height: u32, dark: bool) -> Pixels {
    let mut bgra = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let (line, col) = (y / 34, x / 9);
            let word = (line * 7919 + col / 6 * 104_729) % 11;
            let ink = y % 34 > 10 && y % 34 < 24 && word > 2 && col % 6 != 5 && x % 9 < 6 && (x + y) % 5 != 0;
            let v: [u8; 3] = match (dark, ink) {
                (false, false) => [250, 250, 250],
                (false, true) => [40, 40, 44],
                (true, false) => [30, 30, 34],
                (true, true) => [[120, 200, 255], [220, 160, 230], [150, 230, 150]][(word % 3) as usize],
            };
            bgra.extend([v[2], v[1], v[0], 255]);
        }
    }
    Pixels { width, height, bgra }
}

/// A sunset, painted by numbers.
fn beach(width: u32, height: u32) -> Pixels {
    let mut bgra = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
            let sun = ((u - 0.66).powi(2) * 1.8 + (v - 0.42).powi(2)).sqrt();
            let (r, g, b) = if v < 0.56 {
                let k = v / 0.56;
                (0.35 + 0.6 * k, 0.22 + 0.36 * k, 0.45 - 0.12 * k)
            } else if v < 0.8 {
                let k = (v - 0.56) / 0.24;
                let glint = ((x as f32 * 0.4 + (y * y) as f32 * 0.09).sin() * 0.5 + 0.5)
                    * (1.0 - (u - 0.66).abs() * 3.0).max(0.0);
                (0.45 - 0.2 * k + glint * 0.5, 0.30 + glint * 0.35, 0.42 + glint * 0.1)
            } else {
                (0.30, 0.20, 0.16)
            };
            let s = (1.0 - (sun - 0.075).max(0.0) * 3.2).clamp(0.0, 1.0).powi(3);
            let mix = |c: f32, to: f32| ((c + (to - c) * s).clamp(0.0, 1.0) * 255.0) as u8;
            bgra.extend([mix(b, 0.62), mix(g, 0.88), mix(r, 1.0), 255]);
        }
    }
    Pixels {
        width,
        height,
        bgra,
    }
}

fn wav(to: &Path, samples: &[i16]) {
    let n = samples.len() as u32 * 2;
    let mut b = b"RIFF".to_vec();
    b.extend((36 + n).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend([1, 0, 2, 0]);
    b.extend(RATE.to_le_bytes());
    b.extend((RATE * 4).to_le_bytes());
    b.extend([4, 0, 16, 0]);
    b.extend(b"data");
    b.extend(n.to_le_bytes());
    b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(to, b).unwrap();
}
