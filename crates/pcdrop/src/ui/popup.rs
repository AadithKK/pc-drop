//! The one thing there is to see: a small piece of glass that springs out of
//! the icon near the clock when something comes in, says how it goes, and
//! springs back.
//!
//! It only knows what it's told and what to draw. [`super::App`] does what
//! its [`Action`]s ask for.

use super::anim::{Spring, ease, lerp};
use super::gfx::{Backdrop, Canvas, Color, Face, Glass, Gpu, Picture, Rect, Style, Target};
use super::sound::Sound;
use crate::offer::{self, Description, Kind};

pub const WIDTH: f32 = 328.0;
/// With nothing but the two lines.
const LOW: f32 = 76.0;
const RADIUS: f32 = 30.0;
const PAD: f32 = 12.0;
const THUMB: f32 = LOW - 2.0 * PAD;
/// What it is as it leaves the icon and goes back into it.
const BEAD: f32 = 18.0;

/// Clicks count only once the question could be read.
const GUARD: f32 = 0.5;
const DONE_STAY: f32 = 2.6;
const FAILED_STAY: f32 = 7.0;
const HELLO_STAY: f32 = 3.2;
/// A breath in before it leaves.
const SWELL: f32 = 0.12;
/// Flying back, and the bounce at the end.
const LEAVE: f32 = 0.74;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Accept(u64),
    /// And everything else this device sends.
    Always(u64),
    Decline(u64),
    Stop(u64),
    /// `asked` is false when it opens by itself.
    Open { id: u64, asked: bool },
}

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    /// `always` if the device can be recognised another time.
    Asking { always: bool, doubt: bool },
    Moving,
    Done { said: String },
    Failed { why: String },
    /// Not about a transfer.
    Hello { title: String, text: String },
}

struct Item {
    id: u64,
    offer: Description,
    stage: Stage,
    picture: Option<Picture>,
    bytes: u64,
    /// When how much was there.
    history: Vec<(f32, u64)>,
    /// The part shown, on its way to the real one.
    shown: f32,
    /// Seconds in this stage.
    age: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Motion {
    /// In the icon.
    Away,
    Here,
    /// For this long.
    Leaving(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    Accept,
    Always,
    Decline,
    /// All of it, but for what else is on it.
    Body,
    Stop,
}

/// Where it lives in its window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place {
    /// The icon near the clock.
    pub icon: (f32, f32),
    /// Where its corner rests: the lower right one, or the upper right one
    /// when the taskbar is at the top.
    pub corner: (f32, f32),
    pub down: bool,
}

pub struct Popup {
    items: Vec<Item>,
    motion: Motion,
    place: Place,
    x: Spring,
    y: Spring,
    w: Spring,
    h: Spring,
    /// 1 when it can be seen; only fades when animations are off.
    seen: f32,
    /// How much of the words shows.
    words: f32,
    /// Whom the words are about, to fade others in.
    about: Option<(u64, u8)>,
    mouse: Option<(f32, f32)>,
    pressed: Option<Button>,
    /// Without animations, as Windows is set.
    pub calm: bool,
    /// 1 for light glass with dark letters.
    light: f32,
    light_to: f32,
    /// How much of the screen behind it is there.
    behind: f32,
    pub sounds: Vec<Sound>,
    pub actions: Vec<Action>,
}

const TITLE: Style = Style::new(Face::Text, 14.0, 600);
const TEXT: Style = Style::new(Face::Text, 13.0, 400);
const LABEL: Style = Style::new(Face::Text, 13.0, 600).center();

impl Popup {
    pub fn new(calm: bool, light: bool) -> Popup {
        let l = if light { 1.0 } else { 0.0 };
        Popup {
            items: Vec::new(),
            motion: Motion::Away,
            place: Place::default(),
            x: Spring::new(0.0, 2.0, 0.66),
            y: Spring::new(0.0, 2.3, 0.58),
            w: Spring::new(BEAD, 2.3, 0.60),
            h: Spring::new(BEAD, 2.7, 0.52),
            seen: 0.0,
            words: 0.0,
            about: None,
            mouse: None,
            pressed: None,
            calm,
            light: l,
            light_to: l,
            behind: 0.0,
            sounds: Vec::new(),
            actions: Vec::new(),
        }
    }

    pub fn place(&mut self, place: Place) {
        self.place = place;
    }

    /// Nothing to show any more.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.motion == Motion::Away
    }

    fn find(&mut self, id: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    fn put(&mut self, id: u64, offer: Description, stage: Stage, picture: Option<Picture>) {
        // One that's on its way out makes room.
        if matches!(self.motion, Motion::Leaving(_)) {
            self.items.clear();
        }
        self.items.push(Item {
            id,
            offer,
            stage,
            picture,
            bytes: 0,
            history: Vec::new(),
            shown: 0.0,
            age: 0.0,
        });
        self.motion = match self.motion {
            Motion::Away => Motion::Away,
            _ => Motion::Here,
        };
    }

    // ---- What happens ----

    /// Someone else's device asks. `always` if it could be recognised
    /// another time, `doubt` if it has the name of one of the user's.
    pub fn ask(
        &mut self,
        id: u64,
        offer: Description,
        picture: Option<Picture>,
        always: bool,
        doubt: bool,
    ) {
        self.put(id, offer, Stage::Asking { always, doubt }, picture);
        self.sounds.push(Sound::Ask);
    }

    /// Something comes in without a question.
    pub fn take(&mut self, id: u64, offer: Description, picture: Option<Picture>) {
        self.put(id, offer, Stage::Moving, picture);
        self.sounds.push(Sound::Arrive);
    }

    /// Says something for a moment.
    pub fn say(&mut self, title: &str, text: &str) {
        self.items.retain(|i| !matches!(i.stage, Stage::Hello { .. }));
        let offer = Description {
            who: String::new(),
            what: String::new(),
            name: String::new(),
            count: 0,
            total: None,
            links: false,
            program: false,
            kind: Kind::File,
        };
        let stage = Stage::Hello {
            title: title.into(),
            text: text.into(),
        };
        self.put(0, offer, stage, None);
    }

    fn change(&mut self, id: u64, stage: Stage) {
        if let Some(i) = self.find(id) {
            (i.stage, i.age) = (stage, 0.0);
        }
    }

    pub fn accepted(&mut self, id: u64) {
        self.change(id, Stage::Moving);
    }

    pub fn progress(&mut self, id: u64, bytes: u64) {
        if let Some(i) = self.find(id) {
            i.bytes = i.bytes.max(bytes);
            i.history.push((i.age, bytes));
            let now = i.age;
            i.history.retain(|h| now - h.0 < 6.0);
        }
    }

    /// Everything is there. `opens` if it's to open by itself.
    pub fn arrived(&mut self, id: u64, said: String, opens: bool) {
        if self.find(id).is_none() {
            return;
        }
        self.change(id, Stage::Done { said });
        self.sounds.push(Sound::Done);
        // A nudge from within.
        if self.motion == Motion::Here && !self.calm {
            self.w.speed += 260.0;
            self.h.speed += 210.0;
        }
        if opens {
            self.actions.push(Action::Open { id, asked: false });
        }
    }

    pub fn failed(&mut self, id: u64, why: String) {
        if self.find(id).is_some() {
            self.change(id, Stage::Failed { why });
            self.sounds.push(Sound::Fail);
        }
    }

    /// Taken back, declined or stopped.
    pub fn gone(&mut self, id: u64) {
        let unfinished = |i: &Item| matches!(i.stage, Stage::Asking { .. } | Stage::Moving);
        if self.items.iter().any(|i| i.id == id && unfinished(i)) {
            self.dismiss(id);
        }
    }

    /// Takes one away, and goes with the last.
    fn dismiss(&mut self, id: u64) {
        if self.items.len() > 1 {
            self.items.retain(|i| i.id != id);
        } else if self.motion == Motion::Here {
            // Its words stay for the way out.
            self.motion = Motion::Leaving(0.0);
        } else if self.motion == Motion::Away {
            self.items.clear();
        }
    }

    pub fn set_picture(&mut self, id: u64, picture: Picture) {
        if let Some(i) = self.find(id) {
            i.picture = Some(picture);
        }
    }

    /// The graphics card they were on is gone.
    pub fn forget_pictures(&mut self) {
        for i in &mut self.items {
            i.picture = None;
        }
    }

    pub fn sender(&self, id: u64) -> Option<&str> {
        let i = self.items.iter().find(|i| i.id == id)?;
        Some(&i.offer.who)
    }

    /// The question on show, for the menu: what it's about, and whether it
    /// can be answered for good.
    pub fn question(&self) -> Option<(u64, String, bool)> {
        let i = self.current()?;
        match i.stage {
            Stage::Asking { always, .. } if self.motion != Motion::Leaving(0.0) => {
                Some((i.id, format!("{} from {}", i.offer.what, i.offer.who), always))
            }
            _ => None,
        }
    }

    /// Questions come first, then what's under way, then news.
    fn current(&self) -> Option<&Item> {
        let rank = |i: &Item| match i.stage {
            Stage::Asking { .. } => 0,
            Stage::Done { .. } | Stage::Failed { .. } => 1,
            Stage::Moving => 2,
            Stage::Hello { .. } => 3,
        };
        self.items.iter().min_by_key(|i| rank(i))
    }

    // ---- The mouse ----

    pub fn mouse(&mut self, at: Option<(f32, f32)>) {
        self.mouse = at;
    }

    pub fn covers(&self, x: f32, y: f32) -> bool {
        self.motion == Motion::Here && self.seen > 0.5 && self.body().contains(x, y)
    }

    fn body(&self) -> Rect {
        let (w, h) = (self.w.at.max(2.0), self.h.at.max(2.0));
        Rect::new(self.x.at - w / 2.0, self.y.at - h / 2.0, w, h)
    }

    /// Where everything goes, from the corner of the glass at rest.
    fn buttons(&self) -> Vec<(Button, Rect)> {
        let Some(i) = self.current() else {
            return Vec::new();
        };
        let (_, high) = self.size();
        match i.stage {
            Stage::Asking { always, .. } => {
                let (y, gap) = (high - PAD - 34.0, 8.0);
                let whole = WIDTH - 2.0 * PAD;
                if always {
                    let (small, large) = (82.0, whole - 2.0 * (82.0 + gap));
                    vec![
                        (Button::Decline, Rect::new(PAD, y, small, 34.0)),
                        (Button::Accept, Rect::new(PAD + small + gap, y, small, 34.0)),
                        (Button::Always, Rect::new(PAD + 2.0 * (small + gap), y, large, 34.0)),
                    ]
                } else {
                    let half = (whole - gap) / 2.0;
                    vec![
                        (Button::Decline, Rect::new(PAD, y, half, 34.0)),
                        (Button::Accept, Rect::new(PAD + half + gap, y, half, 34.0)),
                    ]
                }
            }
            Stage::Moving => vec![(Button::Stop, Rect::new(WIDTH - 60.0, 14.0, 48.0, 48.0))],
            _ => vec![(Button::Body, Rect::new(0.0, 0.0, WIDTH, high))],
        }
    }

    fn under(&self) -> Option<Button> {
        let (x, y) = self.mouse?;
        if !self.covers(x, y) {
            return None;
        }
        let b = self.body();
        let (x, y) = (x - b.x, y - b.y);
        let all = self.buttons();
        all.iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| *b)
    }

    pub fn wants_hand(&self) -> bool {
        self.under().is_some()
    }

    pub fn press(&mut self) {
        self.pressed = self.under();
    }

    pub fn release(&mut self) {
        let Some(button) = self.pressed.take() else {
            return;
        };
        if self.under() != Some(button) {
            return;
        }
        let Some(i) = self.current() else { return };
        let (id, age) = (i.id, i.age);
        let action = match button {
            Button::Accept | Button::Always | Button::Decline if age < GUARD => return,
            Button::Accept => Action::Accept(id),
            Button::Always => Action::Always(id),
            Button::Decline => Action::Decline(id),
            Button::Stop => Action::Stop(id),
            Button::Body => {
                if matches!(i.stage, Stage::Done { .. }) {
                    self.actions.push(Action::Open { id, asked: true });
                }
                return self.dismiss(id);
            }
        };
        self.actions.push(action);
    }

    // ---- Time ----

    fn size(&self) -> (f32, f32) {
        let high = match self.current().map(|i| &i.stage) {
            Some(Stage::Asking { .. }) => {
                let lines = self.current().map_or(0, |i| usize::from(third(i).is_some()));
                LOW + 34.0 + PAD - 2.0 + 17.0 * lines as f32
            }
            Some(Stage::Failed { .. }) => LOW + 16.0,
            _ => LOW,
        };
        (WIDTH, high)
    }

    fn rest(&self) -> (f32, f32) {
        let (w, h) = self.size();
        let up = if self.place.down { h / 2.0 } else { -h / 2.0 };
        (self.place.corner.0 - w / 2.0, self.place.corner.1 + up)
    }

    /// How light it is behind the glass, 0 to 1. It changes sides only when
    /// that's clear, or it would flicker.
    pub fn lit(&mut self, lightness: f32) {
        let border = if self.light_to > 0.5 { 0.42 } else { 0.56 };
        self.light_to = if lightness > border { 1.0 } else { 0.0 };
        if self.seen < 0.05 || self.motion == Motion::Away {
            self.light = self.light_to;
        }
    }

    pub fn step(&mut self, dt: f32) {
        for i in &mut self.items {
            i.age += dt;
            let part = match i.stage {
                Stage::Done { .. } => 1.0,
                _ => i.offer.total.map_or(0.0, |t| (i.bytes as f64 / t as f64).min(1.0) as f32),
            };
            i.shown = lerp(i.shown, part, 1.0 - (-dt * 9.0).exp());
        }
        if self.motion == Motion::Away {
            if self.items.is_empty() {
                return;
            }
            // Out of the icon.
            self.motion = Motion::Here;
            (self.words, self.about) = (0.0, None);
            let at = if self.calm { self.rest() } else { self.place.icon };
            self.x.jump(at.0);
            self.y.jump(at.1);
            let size = if self.calm { self.size() } else { (BEAD, BEAD) };
            self.w.jump(size.0);
            self.h.jump(size.1);
        }

        // What has been read goes, but not from under the mouse.
        let held = self.mouse.is_some_and(|(x, y)| self.covers(x, y));
        if self.motion == Motion::Here
            && !held
            && let Some(i) = self.current()
        {
            let stay = match i.stage {
                Stage::Done { .. } => DONE_STAY,
                Stage::Failed { .. } => FAILED_STAY,
                Stage::Hello { .. } => HELLO_STAY,
                _ => f32::INFINITY,
            };
            if i.age > stay {
                self.dismiss(i.id);
            }
        }

        let (w, h) = self.size();
        let (rest, icon) = (self.rest(), self.place.icon);
        let mut words = 1.0;
        match &mut self.motion {
            Motion::Leaving(t) => {
                *t += dt;
                let t = *t;
                words = 0.0;
                if self.calm {
                    self.seen = (self.seen - dt / 0.16).max(0.0);
                } else if t < SWELL {
                    (self.w.to, self.h.to) = (w * 1.05, h * 1.10);
                } else {
                    (self.x.to, self.y.to) = icon;
                    (self.w.to, self.h.to) = (BEAD, BEAD);
                    self.seen = 1.0 - ease(t, LEAVE - 0.12, LEAVE);
                }
                if self.seen <= 0.0 && t > SWELL {
                    self.motion = Motion::Away;
                    self.items.clear();
                    self.behind = 0.0;
                    return;
                }
            }
            _ => {
                (self.x.to, self.y.to) = rest;
                (self.w.to, self.h.to) = (w, h);
                let quick = if self.calm { 0.16 } else { 0.07 };
                self.seen = (self.seen + dt / quick).min(1.0);
                // Not before there's room for them.
                if self.w.at < w * 0.55 {
                    words = 0.0;
                }
            }
        }
        if self.calm {
            for s in [&mut self.x, &mut self.y, &mut self.w, &mut self.h] {
                s.jump(s.to);
            }
        } else {
            for s in [&mut self.x, &mut self.y, &mut self.w, &mut self.h] {
                s.step(dt);
            }
            self.w.at = self.w.at.max(BEAD * 0.7);
            self.h.at = self.h.at.max(BEAD * 0.7);
        }

        let now = self.current().map(|i| {
            let stage = match i.stage {
                Stage::Asking { .. } => 0,
                Stage::Moving => 1,
                Stage::Done { .. } => 2,
                Stage::Failed { .. } => 3,
                Stage::Hello { .. } => 4,
            };
            (i.id, stage)
        });
        if self.about != now {
            // The ring turns into its tick without a break.
            let goes_on = matches!((self.about, now), (Some((a, 1)), Some((b, 2))) if a == b);
            if !goes_on {
                self.words = 0.0;
            }
            self.about = now;
        }
        let pace = if words > self.words { 9.0 } else { 26.0 };
        self.words = lerp(self.words, words, 1.0 - (-dt * pace).exp());
        self.light = lerp(self.light, self.light_to, 1.0 - (-dt * 14.0).exp());
    }

    // ---- Looks ----

    /// The glass in pixels, to look behind it.
    pub fn covered(&self, scale: f32) -> Rect {
        let b = self.body();
        Rect::new(b.x * scale, b.y * scale, b.w * scale, b.h * scale)
    }

    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        behind: Option<&Backdrop>,
        scale: f32,
    ) -> windows::core::Result<()> {
        // Fades in if it comes late, as after a change of the screen.
        self.behind = match behind {
            None => 0.0,
            Some(_) if self.behind == 0.0 && self.words < 0.05 => 1.0,
            Some(_) => (self.behind + 0.1).min(1.0),
        };
        let b = self.body();
        let glass = Glass {
            view: [target.width as f32, target.height as f32, scale, self.seen],
            body: [
                (b.x + b.w / 2.0) * scale,
                (b.y + b.h / 2.0) * scale,
                b.w / 2.0 * scale,
                b.h / 2.0 * scale,
            ],
            form: [RADIUS * scale, 20.0 * scale, 52.0 * scale, 9.0 * scale],
            look: [self.light, self.behind, 1.0, 0.0],
        };
        gpu.frame(target, &glass, behind, scale, |c| {
            let shown = self.words * self.seen;
            let Some(i) = self.current() else { return };
            if shown < 0.01 {
                return;
            }
            // The words sit on the glass, and stretch with it.
            let (w, h) = self.size();
            let zoom = (b.w / w).min(b.h / h * 1.15).clamp(0.3, 1.12);
            let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
            let from = Rect::new(x - w / 2.0, y - h / 2.0, w, h);
            c.zoomed(zoom, x, y, || self.words(c, i, from, shown));
        })
    }

    /// The letters' colour, and that of less important ones.
    pub fn ink(&self) -> (Color, Color) {
        let ink = Color::hex(0xffffff).mix(Color::hex(0x08090c), self.light);
        (ink, ink.alpha(0.82))
    }

    fn blue(&self) -> Color {
        Color::hex(0x64b5ff).mix(Color::hex(0x0058d0), self.light)
    }

    fn words(&self, c: &Canvas, i: &Item, r: Rect, shown: f32) {
        let (ink, soft) = self.ink();
        let (ink, soft) = (ink.alpha(shown), soft.alpha(shown));
        let faint = ink.alpha(0.14);

        // What it is, on the left.
        let thumb = Rect::new(r.x + PAD, r.y + PAD, THUMB, THUMB);
        let round = RADIUS - PAD;
        match (&i.picture, &i.stage) {
            (Some(p), _) => {
                c.picture(p, thumb, round, shown);
                c.outline(thumb.inset(0.5), round, 1.0, Color(1.0, 1.0, 1.0, 0.22 * shown));
            }
            (None, stage) => {
                let icon = match (stage, i.offer.kind) {
                    (Stage::Hello { .. }, _) => "\u{e896}",
                    (_, Kind::Photo) => "\u{eb9f}",
                    (_, Kind::Video) => "\u{e714}",
                    (_, Kind::Folder) => "\u{e8b7}",
                    (_, Kind::Link) => "\u{e71b}",
                    (_, Kind::File) => "\u{e8a5}",
                };
                c.fill(thumb, round, faint);
                c.text(icon, thumb, Style::new(Face::Icon, 22.0, 400).center(), ink);
            }
        }

        let left = thumb.x + THUMB + 12.0;
        let wide = r.x + r.w - left;
        let line = |n: f32, room: f32| Rect::new(left, r.y + 18.0 + n * 20.0, room, 20.0);
        match &i.stage {
            Stage::Asking { doubt, .. } => {
                let room = wide - 18.0;
                c.text(&i.offer.who, line(0.0, room), TITLE, ink);
                let verb = if i.offer.links { "share" } else { "send" };
                let size = i.offer.total.map_or(String::new(), |t| format!(", {}", offer::size(t)));
                let what = match doubt {
                    true => format!("Not recognised, wants to {verb} {}", i.offer.what),
                    false => format!("Wants to {verb} {}{size}", i.offer.what),
                };
                c.text(&what, line(1.0, room), TEXT, soft);
                if let Some(more) = third(i) {
                    c.text(&more, line(1.9, room), TEXT, ink);
                }
                for (b, at) in self.buttons() {
                    self.button(c, b, at.moved(r.x, r.y), shown);
                }
            }
            Stage::Moving => {
                let room = wide - 66.0;
                c.text(&i.offer.who, line(0.0, room), TITLE, ink);
                c.text(&i.about(), line(1.0, room), TEXT, soft);
                let (x, y) = (r.x + r.w - 36.0, r.y + LOW / 2.0);
                c.arc(x, y, 13.0, 1.0, 3.0, ink.alpha(0.20));
                c.arc(x, y, 13.0, i.shown, 3.0, self.blue().alpha(shown));
                if self.under() == Some(Button::Stop) {
                    let k = if self.pressed == Some(Button::Stop) { 3.2 } else { 4.0 };
                    c.line((x - k, y - k), (x + k, y + k), 1.8, ink);
                    c.line((x - k, y + k), (x + k, y - k), 1.8, ink);
                }
            }
            Stage::Done { said } => {
                let room = wide - 66.0;
                c.text(said, line(0.0, room), TITLE, ink);
                c.text(&format!("From {}", i.offer.who), line(1.0, room), TEXT, soft);
                let (x, y) = (r.x + r.w - 36.0, r.y + LOW / 2.0);
                // The ring closes, fills up and is ticked.
                let full = if self.calm { 1.0 } else { ease(i.age, 0.05, 0.22) };
                c.arc(x, y, 13.0, i.shown.max(full), 3.0, self.blue().alpha(shown));
                let disc = 14.5 * full;
                c.ellipse(x, y, disc, disc, self.blue().alpha(shown * full));
                let mark = if self.calm { 1.0 } else { ease(i.age, 0.16, 0.36) };
                let tick = Color::hex(0x06162c).mix(Color::hex(0xffffff), self.light).alpha(shown);
                let (a, b, d) = ((x - 5.6, y + 0.4), (x - 1.7, y + 4.4), (x + 5.8, y - 4.4));
                let to = |p: (f32, f32), q: (f32, f32), t: f32| (lerp(p.0, q.0, t), lerp(p.1, q.1, t));
                if mark > 0.01 {
                    c.line(a, to(a, b, (mark / 0.35).min(1.0)), 2.2, tick);
                }
                if mark > 0.35 {
                    c.line(b, to(b, d, (mark - 0.35) / 0.65), 2.2, tick);
                }
            }
            Stage::Failed { why } => {
                let room = wide - 18.0;
                let what = format!("Couldn’t receive {}", i.offer.what);
                c.text(&what, line(0.0, room), TITLE, ink);
                let two = Rect::new(left, r.y + 39.0, room, 36.0);
                c.text(why, two, TEXT.wrap(), soft);
            }
            Stage::Hello { title, text } => {
                let room = wide - 18.0;
                c.text(title, line(0.0, room), TITLE, ink);
                c.text(text, line(1.0, room), TEXT, soft);
            }
        }
    }

    fn button(&self, c: &Canvas, b: Button, r: Rect, shown: f32) {
        let (ink, _) = self.ink();
        let (over, down) = (self.under() == Some(b), self.pressed == Some(b));
        let r = if down { r.inset(1.0) } else { r };
        let label = match b {
            Button::Accept => "Accept",
            Button::Always => "Always accept",
            _ => "Decline",
        };
        if b == Button::Always {
            let blue = Color::hex(0x0a5fd6).mix(Color::hex(0x0a6cf0), if over { 1.0 } else { 0.0 });
            c.fill(r, r.h / 2.0, blue.alpha(shown));
            c.text(label, r, LABEL, Color::hex(0xffffff).alpha(shown));
        } else {
            let strength = if over { 0.24 } else { 0.15 };
            c.fill(r, r.h / 2.0, ink.alpha(strength * shown));
            c.text(label, r, LABEL, ink.alpha(shown));
        }
    }
}

/// The third line of a question: what to know before saying yes.
fn third(i: &Item) -> Option<String> {
    match i.stage {
        Stage::Asking { .. } if i.offer.program => Some(format!("{} is a program", i.offer.name)),
        Stage::Asking { .. } if !i.offer.name.is_empty() => Some(i.offer.name.clone()),
        _ => None,
    }
}

impl Item {
    /// What comes in, and for how much longer once that can be told.
    fn about(&self) -> String {
        self.time_left()
            .unwrap_or_else(|| format!("Sending {}", self.offer.what))
    }

    fn time_left(&self) -> Option<String> {
        let (&(t0, b0), &(t1, b1)) = (self.history.first()?, self.history.last()?);
        if t1 - t0 < 1.5 || b1 <= b0 {
            return None;
        }
        let rate = (b1 - b0) as f32 / (t1 - t0);
        let left = self.offer.total?.saturating_sub(self.bytes) as f32 / rate;
        Some(match left {
            s if s < 4.0 => "Almost there".into(),
            s if s < 50.0 => format!("{} seconds left", ((s / 5.0).round() * 5.0).max(5.0)),
            s if s < 90.0 => "A minute left".into(),
            s if s < 5400.0 => format!("{} minutes left", (s / 60.0).round()),
            s => format!("{} hours left", (s / 3600.0).round()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo() -> Description {
        Description {
            who: "My iPhone".into(),
            what: "a photo".into(),
            name: String::new(),
            count: 1,
            total: Some(1000),
            links: false,
            program: false,
            kind: Kind::Photo,
        }
    }

    fn popup() -> Popup {
        let mut p = Popup::new(false, false);
        p.place(Place {
            icon: (300.0, 280.0),
            corner: (440.0, 240.0),
            down: false,
        });
        p
    }

    fn run(p: &mut Popup, seconds: f32, mut each: impl FnMut(&Popup)) {
        for _ in 0..(seconds * 120.0) as usize {
            p.step(1.0 / 120.0);
            each(p);
        }
    }

    #[test]
    fn springs_out_and_back() {
        let mut p = popup();
        p.take(1, photo(), None);
        let (mut widest, mut first) = (0.0f32, None);
        run(&mut p, 1.5, |p| {
            widest = widest.max(p.w.at);
            first.get_or_insert((p.x.at, p.y.at));
        });
        let (x, y) = first.unwrap();
        assert!((x - 300.0).abs() < 4.0 && (y - 280.0).abs() < 4.0, "from the icon");
        assert!(widest > WIDTH * 1.04 && widest < WIDTH * 1.2, "bounces: {widest}");
        let b = p.body();
        assert!((b.x + b.w - 440.0).abs() < 1.0 && (b.y + b.h - 240.0).abs() < 1.0, "{b:?}");

        p.arrived(1, "Photo saved".into(), true);
        assert_eq!(p.actions, [Action::Open { id: 1, asked: false }]);
        let mut end = (0.0, 0.0);
        let (mut swell, mut past) = (0.0f32, 0.0f32);
        run(&mut p, DONE_STAY + 0.05, |_| {});
        run(&mut p, LEAVE + 0.2, |p| {
            if !p.is_empty() {
                end = (p.x.at, p.y.at);
                swell = swell.max(p.w.at);
                past = past.max(p.y.at);
            }
        });
        assert!(p.is_empty(), "gone by itself");
        assert!(swell > WIDTH * 1.01, "{swell}");
        assert!(past > 281.0, "bounces in the icon: {past}");
        assert!((end.0 - 300.0).abs() < 12.0 && (end.1 - 280.0).abs() < 8.0, "{end:?}");
    }

    #[test]
    fn comes_back_for_more() {
        let mut p = popup();
        p.take(1, photo(), None);
        run(&mut p, 1.0, |_| {});
        p.gone(1);
        run(&mut p, 0.3, |_| {});
        p.take(2, photo(), None);
        run(&mut p, 2.0, |p| assert!(!p.is_empty()));
        assert!((p.w.at - WIDTH).abs() < 1.0);
        // One of two leaves the other.
        p.take(3, photo(), None);
        p.gone(2);
        run(&mut p, 3.0, |p| assert!(!p.is_empty()));
        p.gone(3);
        run(&mut p, 2.0, |_| {});
        assert!(p.is_empty());
    }

    fn click(p: &mut Popup, which: Button) {
        let b = p.body();
        let all = p.buttons();
        let (_, r) = all.iter().find(|(x, _)| *x == which).unwrap();
        p.mouse(Some((b.x + r.x + r.w / 2.0, b.y + r.y + r.h / 2.0)));
        p.press();
        p.release();
        p.mouse(None);
    }

    #[test]
    fn answers_when_clicked() {
        let mut p = popup();
        p.ask(1, photo(), None, true, false);
        run(&mut p, 0.4, |_| {});
        click(&mut p, Button::Always);
        assert!(p.actions.is_empty(), "too soon to have been read");
        run(&mut p, 1.0, |_| {});
        for (b, a) in [
            (Button::Decline, Action::Decline(1)),
            (Button::Accept, Action::Accept(1)),
            (Button::Always, Action::Always(1)),
        ] {
            click(&mut p, b);
            assert_eq!(p.actions.pop(), Some(a));
        }
        p.accepted(1);
        run(&mut p, 1.0, |_| {});
        click(&mut p, Button::Stop);
        assert_eq!(p.actions.pop(), Some(Action::Stop(1)));
    }

    #[test]
    fn stays_while_pointed_at() {
        let mut p = popup();
        p.say("PC Drop is on", "x");
        run(&mut p, 1.0, |_| {});
        p.mouse(Some((400.0, 200.0)));
        run(&mut p, 6.0, |p| assert_eq!(p.motion, Motion::Here));
        p.mouse(None);
        run(&mut p, 2.0, |_| {});
        assert!(p.is_empty());
    }

    #[test]
    fn stands_still_when_asked_to() {
        let mut p = popup();
        p.calm = true;
        p.take(1, photo(), None);
        let mut places = Vec::new();
        run(&mut p, 0.5, |p| places.push((p.x.at, p.w.at)));
        assert!(places.iter().all(|v| *v == places[0]), "it only fades");
        p.gone(1);
        run(&mut p, 0.5, |_| {});
        assert!(p.is_empty());
    }

    /// Letters have to be readable whatever the screen shows, and the glass
    /// has to be glass.
    #[test]
    fn glass_bends_and_blurs_and_can_be_read_on() {
        const W: u32 = 460;
        const H: u32 = 300;
        let gpu = Gpu::new().unwrap();
        let target = gpu.offscreen(W, H).unwrap();
        let shot = |light: Option<bool>, f: &dyn Fn(u32, u32) -> [u8; 3]| {
            let mut mean = 0.0;
            let mut bgra = Vec::new();
            for y in 0..H {
                for x in 0..W {
                    let [r, g, b] = f(x, y);
                    mean += (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0;
                    bgra.extend([b, g, r, 255]);
                }
            }
            let back = gpu.backdrop(W, H, Some(&bgra)).unwrap();
            let mut p = popup();
            p.put(1, photo(), Stage::Moving, None);
            p.lit(light.map_or(mean / (W * H) as f32, |l| f32::from(u8::from(l))));
            run(&mut p, 2.0, |_| {});
            // The glass alone, where there can be letters.
            p.words = 0.0;
            p.draw(&gpu, &target, Some(&back), 1.0).unwrap();
            (gpu.read(&target).unwrap(), p.body(), p.ink())
        };
        let at = |v: &[u8], x: u32, y: u32| {
            let i = ((y * W + x) * 4) as usize;
            Color(f32::from(v[i + 2]) / 255.0, f32::from(v[i + 1]) / 255.0, f32::from(v[i]) / 255.0, 1.0)
        };

        let hard: [(&str, &dyn Fn(u32, u32) -> [u8; 3]); 7] = [
            ("white", &|_, _| [255; 3]),
            ("black", &|_, _| [0; 3]),
            ("grey", &|_, _| [128; 3]),
            ("halves", &|x, _| if x < 276 { [255; 3] } else { [0; 3] }),
            ("stripes", &|_, y| if y / 24 % 2 == 0 { [255; 3] } else { [10; 3] }),
            ("yellow", &|_, _| [255, 230, 0]),
            ("blue", &|_, _| [0, 60, 255]),
        ];
        for (name, f) in hard {
            let (v, b, (ink, soft)) = shot(None, f);
            for y in (b.y as u32 + 18)..(b.y + b.h) as u32 - 18 {
                for x in (b.x as u32 + 18)..(b.x + b.w) as u32 - 18 {
                    let back = at(&v, x, y);
                    for c in [ink, soft] {
                        let c = back.mix(Color(c.0, c.1, c.2, 1.0), c.3);
                        let (a, b) = (c.luminance() + 0.05, back.luminance() + 0.05);
                        let contrast = a.max(b) / a.min(b);
                        assert!(contrast >= 4.5, "{name} at {x},{y}: {contrast} on {back:?}");
                    }
                }
            }
        }

        // Fine stripes melt together in the middle.
        let (v, b, _) = shot(Some(false), &|x, _| if x / 3 % 2 == 0 { [255; 3] } else { [0; 3] });
        let y = (b.y + b.h / 2.0) as u32;
        let middle: Vec<f32> = (200..320).map(|x| at(&v, x, y).luminance()).collect();
        let (lo, hi) = middle.iter().fold((1.0f32, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(hi - lo < 0.03, "blurs: {lo} to {hi}");

        // On a ramp, colour says where the light comes from. A line of it is
        // compared with the same glass on an even grey.
        let ramp = |x: u32| ((x.saturating_sub(100)) * 255 / 360).min(255) as u8;
        let (v, b, _) = shot(Some(false), &|x, _| [ramp(x); 3]);
        let near = |x: u32| {
            let (flat, _, _) = shot(Some(false), &|_, _| [ramp(x); 3]);
            at(&flat, b.x as u32 + 4, y).1
        };
        let edge = b.x as u32 + 4;
        let seen = at(&v, edge, y).1;
        let from = (edge..edge + 60).find(|&x| near(x) >= seen).expect("from further in");
        assert!(from >= edge + 6, "bends: {edge} shows {from}");
    }
}
