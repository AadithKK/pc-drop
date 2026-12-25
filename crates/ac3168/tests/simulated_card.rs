//! The device against a simulated card.
//!
//! The simulation knows only what the hardware would: bus addresses written
//! to registers, descriptors in memory, and the firmware's side of the
//! conversation. So it catches a ring at the wrong address, a descriptor
//! packed wrong or a step out of order, though not a fact about the real
//! card that both sides here have wrong.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac3168::{Device, Dma, DmaAllocator, FIRMWARE, Firmware, Mmio, Op, TxFrame, TxRate};

const PAGE: usize = 4096;
/// Bus addresses unlike the pointers, and above 4 GiB, to catch lost bits.
const BUS_BASE: u64 = 0x2_4000_0000;

/// The PC's memory as the card sees it.
#[derive(Clone, Default)]
struct Bus(Arc<Mutex<BTreeMap<u64, (usize, usize)>>>);

impl Bus {
    fn at(&self, addr: u64, len: usize) -> *mut u8 {
        let blocks = self.0.lock().unwrap();
        let (base, (ptr, size)) = blocks.range(..=addr).next_back().expect("a mapped address");
        let off = (addr - base) as usize;
        assert!(off + len <= *size, "the card reached outside its memory");
        (*ptr + off) as *mut u8
    }
    fn read(&self, addr: u64, len: usize) -> Vec<u8> {
        let p = self.at(addr, len);
        // SAFETY: inside a live block, by `at`.
        unsafe { std::slice::from_raw_parts(p, len).to_vec() }
    }
    fn write(&self, addr: u64, bytes: &[u8]) {
        let p = self.at(addr, bytes.len());
        // SAFETY: as above.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len()) }
    }
    fn u32(&self, addr: u64) -> u32 {
        u32::from_le_bytes(self.read(addr, 4).try_into().unwrap())
    }
}

struct Memory {
    bus: Bus,
    blocks: Vec<Vec<u128>>,
    next: u64,
}

// SAFETY: blocks live as long as this and get an address each.
unsafe impl DmaAllocator for Memory {
    fn alloc(&mut self, len: usize) -> io::Result<Dma> {
        let len = len.next_multiple_of(PAGE);
        let mut block = vec![0u128; len / 16];
        let p = block.as_mut_ptr().cast::<u8>();
        self.blocks.push(block);
        let phys = self.next;
        // A gap, so running over an end is noticed.
        self.next += (len + PAGE) as u64;
        self.bus.0.lock().unwrap().insert(phys, (p as usize, len));
        // SAFETY: the vector's buffer stays put when the vector is moved.
        Ok(unsafe { Dma::new(NonNull::new(p).unwrap(), phys, len) })
    }
}

#[derive(Default)]
struct Card {
    bus: Bus,
    regs: HashMap<u32, u32>,
    prph: HashMap<u32, u32>,
    prph_addr: u32,
    /// The card's own memory, by byte address.
    sram: HashMap<u32, u8>,
    sram_addr: u32,
    /// Loads of each address since the last reset, with their lengths.
    loaded: Vec<(u32, usize)>,
    running: Option<Image>,
    boots: Vec<Image>,
    read_ptr: [usize; 31],
    rx_at: usize,
    next_scheduler_base: u32,
    /// Every command: group, code, payload.
    commands: Vec<(Image, u8, u8, Vec<u8>)>,
    /// Every frame sent, with its command.
    sent: Vec<(Vec<u8>, Vec<u8>)>,
    /// Don't report frames as sent.
    jam: bool,
    close_ops: usize,
    dma_off: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Image {
    Init,
    Runtime,
}

const CMD_LEN: u8 = 56;

impl Card {
    fn reg(&self, r: u32) -> u32 {
        self.regs.get(&r).copied().unwrap_or(0)
    }

    fn read(&mut self, r: u32) -> u32 {
        match r {
            // GP_CNTRL: the clock runs once asked to; the radio is on.
            0x24 => {
                let v = self.reg(0x24);
                v | 0x0800_0000 | u32::from(v & 4 != 0)
            }
            0x28 => 0x0000_0220,
            // Transmit and receive channels are always idle when asked.
            0x1eb0 => 0x00ff_0000,
            0x1c44 => 0x0100_0000,
            0x20 => {
                let v = self.reg(0x20);
                v | if v & 0x200 != 0 { 0x100 } else { 0 }
            }
            0x450 => {
                self.awake("a peripheral register");
                self.prph.get(&self.prph_addr).copied().unwrap_or(0)
            }
            0x41c => {
                self.awake("its memory");
                let a = self.sram_addr;
                self.sram_addr += 4;
                (0..4).fold(0, |v, i| {
                    v | u32::from(self.sram.get(&(a + i)).copied().unwrap_or(0)) << (8 * i)
                })
            }
            _ => self.reg(r),
        }
    }

    fn awake(&self, what: &str) {
        assert_ne!(self.reg(0x24) & 8, 0, "reached {what} while it may sleep");
    }

    fn write(&mut self, r: u32, v: u32) {
        match r {
            // Interrupt causes clear when written back.
            0x08 | 0x10 => {
                let old = self.reg(r);
                self.regs.insert(r, old & !v);
                return;
            }
            0x20 if v & 0x80 != 0 => return self.reset(),
            0x20 if v == 0 => {
                self.regs.insert(r, 0);
                return self.boot();
            }
            0x444 | 0x448 => {
                assert_eq!(v >> 24, 3);
                self.prph_addr = v & 0xf_ffff;
            }
            0x44c => {
                self.awake("a peripheral register");
                self.prph.insert(self.prph_addr, v);
            }
            0x40c | 0x410 => self.sram_addr = v,
            0x418 => {
                self.awake("its memory");
                for (i, b) in v.to_le_bytes().into_iter().enumerate() {
                    self.sram.insert(self.sram_addr + i as u32, b);
                }
                self.sram_addr += 4;
            }
            0x460 => return self.write_pointer((v >> 8) as usize, (v & 0xff) as usize),
            // The channel that loads firmware, started.
            0x1e20 if v & 0x8000_0000 != 0 => {
                let ctrl1 = self.reg(0x194c);
                let from = u64::from(self.reg(0x1948)) | u64::from(ctrl1 >> 28) << 32;
                let len = (ctrl1 & 0x0fff_ffff) as usize;
                let to = self.reg(0x19c8);
                if (0x4_0000..0x5_8000).contains(&to) {
                    let chick = self.prph.get(&0x1ff8).copied().unwrap_or(0);
                    assert_eq!(chick & 1, 1, "far memory needs its switch");
                }
                for (i, b) in self.bus.read(from, len).into_iter().enumerate() {
                    self.sram.insert(to + i as u32, b);
                }
                self.loaded.push((to, len));
                let causes = self.reg(8) | 0x0800_0000;
                self.regs.insert(8, causes);
            }
            0x1c00 => self.dma_off = v == 0,
            _ => {}
        }
        self.regs.insert(r, v);
    }

    fn reset(&mut self) {
        self.regs.clear();
        self.prph.clear();
        self.sram.clear();
        self.loaded.clear();
        self.running = None;
        self.read_ptr = [0; 31];
        self.rx_at = 0;
        self.dma_off = true;
    }

    /// The firmware is let go: see which image it is, and that all of it
    /// arrived.
    fn boot(&mut self) {
        let fw = Firmware::parse(FIRMWARE).unwrap();
        let which = [(Image::Init, &fw.init), (Image::Runtime, &fw.runtime)]
            .into_iter()
            .find(|(_, i)| {
                i.sections.iter().all(|s| {
                    let n = s.data.len() as u32;
                    // Every byte near the ends and a sample in between.
                    (0..n)
                        .step_by(997)
                        .chain(n - 64..n)
                        .all(|o| self.sram.get(&(s.addr + o)) == Some(&s.data[o as usize]))
                }) && self.loaded.iter().map(|l| l.1).sum::<usize>()
                    == i.sections.iter().map(|s| s.data.len()).sum::<usize>()
            })
            .expect("a whole firmware image")
            .0;
        self.running = Some(which);
        self.boots.push(which);
        self.next_scheduler_base = 0x80_4000;
        let mut alive = vec![0u8; 68];
        alive[..2].copy_from_slice(&0xcafeu16.to_le_bytes());
        alive[20..24].copy_from_slice(&0x80_1000u32.to_le_bytes());
        alive[40..44].copy_from_slice(&self.next_scheduler_base.to_le_bytes());
        self.message(1, 0, 0, 0x80, &alive);
    }

    /// Puts a message in the next receive buffer.
    fn message(&mut self, code: u8, flags: u8, idx: u8, qid: u8, payload: &[u8]) {
        assert_ne!(self.reg(0x1c00) & 0x8000_0000, 0, "receiving is on");
        let ring = u64::from(self.reg(0x1bc4)) << 8;
        let status = u64::from(self.reg(0x1bc0)) << 4;
        let buffer = u64::from(self.bus.u32(ring + 4 * self.rx_at as u64)) << 8;
        let mut m = (payload.len() as u32 + 4).to_le_bytes().to_vec();
        m.extend([code, flags, idx, qid]);
        m.extend(payload);
        m.resize(m.len().next_multiple_of(64), 0);
        m.extend(0x5555_0000u32.to_le_bytes());
        self.bus.write(buffer, &m);
        self.rx_at = (self.rx_at + 1) % 256;
        self.bus.write(status, &(self.rx_at as u16).to_le_bytes());
    }

    fn cbbc(q: usize) -> u32 {
        match q as u32 {
            q @ 0..=15 => 0x19d0 + 4 * q,
            q @ 16..=19 => 0x1bf0 + 4 * (q - 16),
            q => 0x1b20 + 4 * (q - 20),
        }
    }

    fn write_pointer(&mut self, q: usize, to: usize) {
        let ring = u64::from(self.reg(Card::cbbc(q))) << 8;
        assert_ne!(ring, 0, "queue {q} has a ring");
        while self.read_ptr[q] != to {
            let at = self.read_ptr[q];
            self.read_ptr[q] = (at + 1) % 256;
            self.awake("a queue");
            assert_eq!(self.prph.get(&0x2c10), Some(&0xff), "the scheduler runs");

            let tfd = self.bus.read(ring + 128 * at as u64, 128);
            let parts: Vec<Vec<u8>> = (0..tfd[3] as usize)
                .map(|i| {
                    let e = &tfd[4 + 6 * i..10 + 6 * i];
                    let hi = u16::from_le_bytes([e[4], e[5]]);
                    let addr = u64::from(u32::from_le_bytes(e[..4].try_into().unwrap()))
                        | u64::from(hi & 0xf) << 32;
                    self.bus.read(addr, usize::from(hi >> 4))
                })
                .collect();
            let sched = u64::from(self.prph[&0x2c08]) << 10;
            let entry = |i: usize| self.bus.read(sched + (640 * q + 2 * i) as u64, 2);
            let words = u16::from_le_bytes(entry(at).try_into().unwrap()) & 0xfff;
            if at < 64 {
                assert_eq!(entry(at), entry(256 + at), "repeated past the end");
            }
            let all = parts.concat();
            assert_eq!((all[2] as usize, all[3] as usize), (at, q));
            match q {
                0 => {
                    assert_eq!(words, 2);
                    self.command(&all);
                }
                2 => {
                    assert_eq!(parts[0].len(), 16);
                    self.frame(at, &all, words);
                }
                _ => panic!("nothing should be sent on queue {q}"),
            }
        }
    }

    fn command(&mut self, m: &[u8]) {
        let (code, group, idx) = (m[0], m[1], m[2]);
        let payload = if group == 0 { &m[4..] } else { &m[8..] };
        let running = self.running.expect("commands go to running firmware");
        self.commands.push((running, group, code, payload.to_vec()));
        let answer: Vec<u8> = match (group, code) {
            (0, 0x18) => 1u32.to_le_bytes().to_vec(),
            (0, 0x2b) => vec![0; 4],
            (0, 0x88) => self.nvm(payload),
            (0, 0xc8) => {
                let mut a = vec![0; 12];
                a.extend(39u32.to_le_bytes());
                for i in 0..39u32 {
                    a.extend((if i < 11 { 0x0bu32 } else { 1 }).to_le_bytes());
                }
                a
            }
            _ => vec![],
        };
        self.message(code, group, idx, 0, &answer);
        if running == Image::Init && code == 0x6a && group == 0 {
            // Calibration: results, more than one channel group, and done.
            for (kind, data) in [(1u16, vec![9u8; 40]), (2, vec![8; 1500]), (4, vec![0, 0, 7])] {
                let mut n = kind.to_le_bytes().to_vec();
                n.extend((data.len() as u16).to_le_bytes());
                n.extend(data);
                self.message(0x6b, 0, 0, 0x80, &n);
            }
            self.message(4, 0, 0, 0x80, &[]);
        }
    }

    fn nvm(&self, ask: &[u8]) -> Vec<u8> {
        let field = |i: usize| u16::from_le_bytes([ask[i], ask[i + 1]]) as usize;
        let (section, offset, len) = (field(2), field(4), field(6));
        let mut data = match section {
            0 => vec![0u8; 2100],
            8 => [1u8, 0].repeat(39),
            s => panic!("section {s}"),
        };
        if section == 0 {
            data[42..48].copy_from_slice(&[0x11, 0x00, 0x33, 0x22, 0x55, 0x44]);
        }
        let part = &data[offset.min(data.len())..(offset + len).min(data.len())];
        let mut a = (offset as u16).to_le_bytes().to_vec();
        a.extend((part.len() as u16).to_le_bytes());
        a.extend([section as u8, 0, 0, 0]);
        a.extend(part);
        a
    }

    fn frame(&mut self, at: usize, m: &[u8], words: u16) {
        let cmd = &m[4..4 + CMD_LEN as usize];
        let len = usize::from(u16::from_le_bytes([cmd[0], cmd[1]]));
        assert_eq!(usize::from(words), (len + 8).div_ceil(4));
        let mut frame = m[60..].to_vec();
        if u32::from_le_bytes(cmd[4..8].try_into().unwrap()) & 0x10_0000 != 0 {
            frame.drain(26..28); // the padding after an odd header
        }
        assert_eq!(frame.len(), len);
        self.sent.push((cmd.to_vec(), frame));
        if !self.jam {
            let mut r = vec![0u8; 44];
            r[0] = 1;
            r[36] = 1; // success
            self.message(0x1c, 0, at as u8, 2, &r);
        }
    }

    fn hear(&mut self, frame: &[u8], signal: u8) {
        let mut phy = vec![0u8; 68];
        phy[28] = signal;
        self.message(0xc0, 0, 0, 0x80, &phy);
        let mut p = (frame.len() as u16).to_le_bytes().to_vec();
        p.extend([0, 0]);
        p.extend(frame);
        p.extend(3u32.to_le_bytes());
        self.message(0xc1, 0, 0, 0x80, &p);
    }
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Card>>);

impl Mmio for Shared {
    fn batch(&mut self, ops: &mut [Op]) -> io::Result<()> {
        let mut c = self.0.lock().unwrap();
        for op in ops {
            let (reg, v) = (op.offset, op.value);
            match op.kind {
                0 => op.value = c.read(reg),
                1 => c.write(reg, v),
                2 => {
                    let old = c.read(reg);
                    c.write(reg, old | v);
                }
                _ => {
                    let old = c.read(reg);
                    c.write(reg, old & !v);
                }
            }
        }
        Ok(())
    }
    fn set_close_ops(&mut self, ops: &[Op]) -> io::Result<()> {
        self.0.lock().unwrap().close_ops = ops.len();
        Ok(())
    }
}

const MAC: [u8; 6] = [2, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];

fn start() -> (Device, Arc<Mutex<Card>>) {
    let bus = Bus::default();
    let card = Arc::new(Mutex::new(Card {
        bus: bus.clone(),
        dma_off: true,
        ..Card::default()
    }));
    let memory = Memory {
        bus,
        blocks: Vec::new(),
        next: BUS_BASE,
    };
    let dev = Device::start(
        Box::new(Shared(card.clone())),
        Box::new(memory),
        FIRMWARE,
        Some(*b"US"),
    )
    .unwrap();
    (dev, card)
}

fn frame(n: usize, fc: u8) -> Vec<u8> {
    let mut f = vec![fc, 0, 0, 0];
    f.extend([0xff; 6]);
    f.extend(MAC);
    f.extend([0, 0x25, 0, 0xff, 0x94, 0x73]);
    f.resize(n, 0x5a);
    f
}

#[test]
fn comes_up_listens_and_stops() {
    let (mut dev, card) = start();
    assert_eq!(dev.nvm().mac, Some([0, 0x11, 0x22, 0x33, 0x44, 0x55]));
    assert!(dev.may_transmit(6));
    assert!(!dev.may_transmit(149), "only after hearing someone there");
    dev.listen(6, MAC).unwrap();
    assert!(dev.listen(200, MAC).is_err());
    {
        let c = card.lock().unwrap();
        assert_eq!(c.boots, [Image::Init, Image::Runtime]);
        assert!(c.close_ops > 0 && c.close_ops <= 32);
        // The calibration measured by one image reaches the other, in order.
        let replayed: Vec<_> = c
            .commands
            .iter()
            .filter(|(i, _, code, _)| *i == Image::Runtime && *code == 0x6c)
            .map(|(.., p)| (p[0], p.len()))
            .collect();
        assert_eq!(replayed, [(1, 44), (2, 1504), (4, 7)]);
        // Contexts exist before what refers to them.
        let order: Vec<u8> = c
            .commands
            .iter()
            .filter(|(i, g, ..)| *i == Image::Runtime && *g == 0)
            .map(|(_, _, code, _)| *code)
            .collect();
        let listen = &order[order.len() - 9..];
        assert_eq!(
            listen,
            [0x08, 0x28, 0x2b, 0x18, 0x28, 0xd1, 0xd0, 0xa9, 0x2c]
        );
    }
    dev.stop().unwrap();
    let c = card.lock().unwrap();
    assert!(c.dma_off, "the card no longer writes to our memory");
    assert_eq!(c.running, None);
}

#[test]
fn sends_frames_as_given() {
    let (mut dev, card) = start();
    dev.listen(6, MAC).unwrap();
    // Around the ring more than once, with both header lengths.
    let mut expected = Vec::new();
    for i in 0..600 {
        let f = frame(60 + i * 3, if i % 2 == 0 { 0x08 } else { 0x88 });
        let sent = dev
            .send(TxFrame {
                bytes: &f,
                rate: TxRate::Ofdm12,
                ack: i % 3 == 0,
            })
            .unwrap();
        assert!(sent, "frame {i}");
        dev.poll().unwrap();
        expected.push(f);
    }
    let c = card.lock().unwrap();
    assert!(c.sent.iter().map(|(_, f)| f).eq(expected.iter()));
    for (i, (cmd, _)) in c.sent.iter().enumerate() {
        assert_eq!(cmd[4] & 8 != 0, i % 3 == 0, "acknowledgement asked for");
        assert_eq!(cmd[12..16], 0x4005u32.to_le_bytes());
    }
    assert_eq!((dev.stats().tx_sent, dev.stats().tx_failed), (600, 0));
}

#[test]
fn hears_frames_with_their_signal() {
    let (mut dev, card) = start();
    dev.listen(6, MAC).unwrap();
    // More than the ring holds in all, but not at once.
    let mut n = 0;
    for round in 0..20u8 {
        for i in 0..50u8 {
            let f = frame(100 + usize::from(i), 0xd0);
            card.lock().unwrap().hear(&f, 40 + round);
        }
        dev.poll().unwrap();
        for i in 0..50 {
            let r = dev.receive().expect("a frame");
            assert_eq!(r.bytes, frame(100 + i, 0xd0));
            assert_eq!(r.rssi, Some(-40 - round as i8));
            n += 1;
        }
        assert_eq!(dev.receive(), None);
    }
    assert_eq!(dev.stats().rx_frames, n);
}

/// Frames that want an answer go out as the setup says, and are counted.
#[test]
fn sends_as_its_setup_says() {
    for (through_peer, station) in [(true, 3), (false, 2)] {
        let (mut dev, card) = start();
        let setup = ac3168::Setup { station: true, ht: true, through_peer };
        dev.listen_as(6, MAC, [7; 6], setup).unwrap();
        let peer = [6, 0, 0, 0, 0, 1];
        assert!(dev.start_block_ack(peer, 0, 5).unwrap());
        let mut f = frame(40, 0xd0);
        f[4..10].copy_from_slice(&peer);
        for ack in [true, false] {
            let rate = TxRate::Ofdm12;
            assert!(dev.send(TxFrame { bytes: &f, rate, ack }).unwrap());
        }
        for _ in 0..50 {
            dev.poll().unwrap();
        }
        let s = dev.stats();
        assert_eq!((s.tx_sent, s.tx_confirmed, s.tx_unconfirmed), (2, 1, 0));
        let card = card.lock().unwrap();
        let stations: Vec<u8> = card.sent.iter().map(|(cmd, _)| cmd[16]).collect();
        assert!(stations == [station, 2], "{stations:?}");
        assert_eq!(card.sent.len(), 2);
        let mac = card.commands.iter().find(|(i, _, c, _)| *i == Image::Runtime && *c == 0x28);
        let mac = &mac.expect("a MAC context").3;
        assert_eq!((mac[8], &mac[24..30], mac[56]), (5, &[7; 6][..], 3));
        assert_eq!(mac.len(), 148);
    }
}

/// The firmware crashed after some twenty sessions that nobody had ended.
#[test]
fn never_leaves_sessions_for_bundles_open() {
    let (mut dev, card) = start();
    dev.listen(6, MAC).unwrap();
    let before = card.lock().unwrap().commands.len();
    for round in 0..40u16 {
        for phone in 0..12u8 {
            let addr = [6, 0, 0, 0, 0, phone];
            assert!(dev.start_block_ack(addr, (round % 3) as u8, round).unwrap());
        }
    }
    dev.end_block_ack([6, 0, 0, 0, 0, 11], 0).unwrap();
    dev.end_block_ack([9; 6], 0).unwrap();

    let mut open = std::collections::HashSet::new();
    let mut stations = std::collections::HashSet::new();
    for (_, _, code, p) in &card.lock().unwrap().commands[before..] {
        match code {
            0x18 => {
                let (sta, modify) = (p[16], p[17]);
                match modify {
                    0 => assert!(stations.insert(sta), "station {sta} is there already"),
                    0x08 => assert!(open.insert((sta, p[28])), "open already"),
                    0x10 => assert!(open.remove(&(sta, p[29])), "not open"),
                    m => panic!("modifies {m:#x}"),
                }
                assert!(open.len() <= 8, "{} sessions", open.len());
            }
            0x19 => {
                assert!(open.iter().all(|(s, _)| *s != p[0]), "sessions left");
                assert!(stations.remove(&p[0]));
            }
            _ => {}
        }
    }
}

#[test]
fn a_full_queue_and_a_stuck_card() {
    let (mut dev, card) = start();
    dev.listen(6, MAC).unwrap();
    card.lock().unwrap().jam = true;
    let f = frame(80, 0x08);
    let tx = TxFrame {
        bytes: &f,
        rate: TxRate::Ofdm6,
        ack: false,
    };
    let mut n = 0;
    while dev.send(tx).unwrap() {
        n += 1;
        assert!(n < 100, "never full");
    }
    assert!(n > 4);
    let start = Instant::now();
    let error = loop {
        if let Err(e) = dev.poll() {
            break e.to_string();
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(error, "the Wi-Fi card stopped sending");
}

#[test]
fn reports_a_crash_and_a_card_that_went_away() {
    let (mut dev, card) = start();
    dev.listen(6, MAC).unwrap();
    {
        let mut c = card.lock().unwrap();
        for (i, v) in [(0u32, 1u32), (1, 0x38), (7, 0xabc)] {
            for (k, b) in v.to_le_bytes().into_iter().enumerate() {
                c.sram.insert(0x80_1000 + 4 * i + k as u32, b);
            }
        }
        c.regs.insert(8, 0x0200_0000);
    }
    std::thread::sleep(Duration::from_millis(60));
    let e = dev.poll().unwrap_err().to_string();
    assert!(e.contains("crashed (error 0x38, data 0xabc"), "{e}");

    let (mut dev, card) = start();
    card.lock().unwrap().regs.insert(8, u32::MAX);
    std::thread::sleep(Duration::from_millis(60));
    let e = dev.poll().unwrap_err().to_string();
    assert_eq!(e, "the Wi-Fi card is gone");
}

#[test]
fn refuses_frames_it_cannot_send() {
    let (mut dev, _card) = start();
    dev.listen(6, MAC).unwrap();
    for n in [0, 10, 24, 5000] {
        let f = frame(n, 0x08);
        let f = &f[..n.min(f.len())];
        let tx = TxFrame {
            bytes: f,
            rate: TxRate::Ofdm6,
            ack: false,
        };
        assert!(dev.send(tx).is_err(), "{n} bytes");
    }
}
