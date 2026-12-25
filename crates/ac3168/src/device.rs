//! The card, from power-on to frames in and out.
//!
//! The order of things follows OpenBSD's `iwm` driver for the 7000 family.
//! There are no interrupts here: the card writes how far it got into shared
//! memory, and [`Device::poll`] looks there.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::dma::{self, Dma, DmaAllocator, PAGE};
use crate::firmware::{Firmware, Image};
use crate::mmio::{Mmio, Op, OpKind, Regs};
use crate::phydb::PhyDb;
use crate::regs::*;
use crate::wire::Setup;
use crate::wire::{self, Alive, Packet, TxCmd};

const RX_BUFFERS: usize = 256;
const RING: usize = TFD_QUEUE_SIZE_MAX as usize;
/// The scheduler's length table: 320 entries of 16 bits for each queue.
const SCHED_QUEUE_LEN: usize = 640;
const QUEUES: usize = 31;
const CMD_QUEUE: usize = DQA_CMD_QUEUE as usize;
const AUX_QUEUE: usize = DQA_AUX_QUEUE as usize;
const TX_QUEUE: usize = DQA_INJECT_MONITOR_QUEUE as usize;
/// Commands go one at a time, so a few buffers do.
const CMD_BUFFERS: usize = 8;
/// Frames handed to the card and not yet sent. More would only grow stale
/// there: the sender has its own queue, which knows the peers' schedules.
const MAX_IN_FLIGHT: usize = 24;
/// Firmware goes over in pieces this big.
const LOAD_CHUNK: usize = PAGE;
/// Where a frame's body goes in its buffer, after the command and header.
const BODY_AT: usize = 256;
const FIRST_PART: usize = 16;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
const ALIVE_TIMEOUT: Duration = Duration::from_secs(2);
const CALIBRATION_TIMEOUT: Duration = Duration::from_secs(4);
/// The card has stopped sending if a frame takes this long.
const TX_TIMEOUT: Duration = Duration::from_secs(3);
/// How often to look for trouble the card doesn't write to memory.
const HEALTH_EVERY: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub enum Error {
    /// The driver, or memory for the card, failed.
    Io(io::Error),
    /// The card or its firmware misbehaved.
    Card(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => e.fmt(f),
            Error::Card(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}

impl From<Error> for io::Error {
    fn from(e: Error) -> io::Error {
        match e {
            Error::Io(e) => e,
            e => io::Error::other(e),
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

fn card(why: impl Into<String>) -> Error {
    Error::Card(why.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxRate {
    Ofdm6,
    Ofdm9,
    Ofdm12,
    Ofdm18,
    Ofdm24,
    Ofdm36,
    Ofdm48,
    Ofdm54,
    /// An 802.11n rate on one stream and 20 MHz, MCS 0 to 7.
    Ht {
        mcs: u8,
        short_gi: bool,
    },
}

/// A frame to send, from its 802.11 header on, without the checksum.
#[derive(Debug, Clone, Copy)]
pub struct TxFrame<'a> {
    pub bytes: &'a [u8],
    pub rate: TxRate,
    /// Expect an acknowledgement, and send again without one.
    pub ack: bool,
}

/// A frame heard, without its checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub bytes: Vec<u8>,
    /// In dBm.
    pub rssi: Option<i8>,
    /// When it came, by the card's clock in microseconds, which starts over.
    pub at: u32,
    pub rate: RxRate,
    /// Not in the same bundle as the frame before.
    pub first: bool,
}

/// How fast a frame came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum RxRate {
    /// 802.11n's step 0 to 31.
    Ht(u8),
    /// Something older, or unknown.
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub rx_frames: u64,
    /// Damaged on the way.
    pub rx_bad: u64,
    /// Transmissions that were bundles, and those of them that no whole or
    /// damaged frame came out of.
    pub rx_bundles: u64,
    pub rx_empty_bundles: u64,
    pub tx_sent: u64,
    /// Given up on: not acknowledged, or refused by the firmware.
    pub tx_failed: u64,
    /// Of those that were to be acknowledged, the ones that were, and not.
    pub tx_confirmed: u64,
    pub tx_unconfirmed: u64,
    /// The last failure's code.
    pub tx_last_failure: u8,
}

/// What the card's own memory says about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nvm {
    /// The address it was made with.
    pub mac: Option<[u8; 6]>,
    /// Flags for each of [`NVM_CHANNELS`].
    channels: Vec<u16>,
}

impl Nvm {
    fn parse(hw: &[u8], regulatory: &[u8]) -> Nvm {
        // Stored as little-endian words, so each pair of bytes is swapped.
        let at = HW_ADDR as usize * 2;
        let mac = hw
            .get(at..at + 6)
            .map(|b| [b[1], b[0], b[3], b[2], b[5], b[4]])
            .filter(|m| m[0] & 1 == 0 && *m != [0; 6]);
        let channels = regulatory
            .chunks_exact(2)
            .take(NVM_CHANNELS.len())
            .map(|w| u16::from_le_bytes([w[0], w[1]]))
            .collect();
        Nvm { mac, channels }
    }

    fn flags(&self, channel: u8) -> u16 {
        NVM_CHANNELS
            .iter()
            .position(|&c| c == channel)
            .and_then(|i| self.channels.get(i).copied())
            .unwrap_or(0)
    }
}

/// Stations 0 to 2 are taken; the firmware has room for sixteen.
const FIRST_PEER_STA: u8 = 3;
const MAX_PEER_STATIONS: usize = 8;
/// Half of the 16 that Linux's driver allows this firmware.
const MAX_SESSIONS: usize = 8;

struct Peer {
    addr: [u8; 6],
    sta: u8,
    used: Instant,
}

/// Whether a channel's flags allow sending without hearing an access point
/// or radar first.
fn may_initiate(flags: u32) -> bool {
    let needed = NVM_CHANNEL_VALID | NVM_CHANNEL_ACTIVE;
    flags & needed == needed && flags & NVM_CHANNEL_RADAR == 0
}

struct Queue {
    ring: Dma,
    /// Empty for a queue that's never sent on.
    buffers: Vec<Dma>,
    /// The next descriptor to fill.
    next: usize,
    /// The oldest one the card still has.
    done: usize,
    since: Instant,
}

impl Queue {
    fn in_flight(&self) -> usize {
        (self.next + RING - self.done) % RING
    }

    fn reset(&mut self) {
        self.ring.zero();
        self.next = 0;
        self.done = 0;
    }
}

struct Response {
    failed: bool,
    payload: Vec<u8>,
}

pub struct Device {
    regs: Regs,
    fw: Firmware,
    nvm: Nvm,
    /// Channel flags the firmware gave for the country, by channel.
    allowed: Vec<(u8, u32)>,

    rx_ring: Dma,
    rx_status: Dma,
    rx_buffers: Vec<Dma>,
    rx_next: usize,
    rx_told: u32,
    keep_warm: Dma,
    sched: Dma,
    load: Dma,
    /// The rings of the queues that are never used.
    unused: Dma,
    queues: [Queue; 3],

    alive: Option<Alive>,
    calibrated: bool,
    phy_db: PhyDb,
    /// The descriptor of the command being waited for.
    waiting: Option<u8>,
    response: Option<Response>,
    last_phy: Vec<u8>,
    /// No frame has come since `last_phy`.
    fresh_phy: bool,
    received: VecDeque<Received>,
    stats: Stats,
    checked: Instant,
    /// Devices the card keeps account of bundled frames for.
    peers: Vec<Peer>,
    /// Their sessions for bundled frames, by traffic class, oldest first.
    sessions: Vec<([u8; 6], u8)>,
    setup: Setup,
    /// By descriptor: frames that are to be acknowledged.
    wants_ack: [bool; RING],
    acked_to: [[u8; 6]; RING],
    /// The card may be using our memory.
    active: bool,

    /// Owns the memory behind every `Dma` above, so it goes last.
    _memory: Box<dyn DmaAllocator>,
}

impl Device {
    /// Brings the card up: loads the firmware, calibrates the radio and
    /// leaves it ready to [`Device::listen`]. Takes a second or two.
    /// `country` is the one that access points nearby name, if it's known;
    /// the firmware decides what it allows there.
    pub fn start(
        io: Box<dyn Mmio>,
        mut memory: Box<dyn DmaAllocator>,
        firmware: &[u8],
        country: Option<[u8; 2]>,
    ) -> Result<Device> {
        let fw = Firmware::parse(firmware).map_err(Error::Card)?;
        for (what, there) in [
            ("queue management", fw.has_capa(UCODE_TLV_CAPA_DQA_SUPPORT)),
            ("version 3 rules", fw.has_capa(UCODE_TLV_CAPA_LAR_SUPPORT_V3)),
            ("short stations", !fw.has_api(UCODE_TLV_API_STA_TYPE)),
            ("short quotas", !fw.has_api(UCODE_TLV_API_QUOTA_LOW_LATENCY)),
        ] {
            if !there {
                return Err(card(format!("this firmware isn't the 3168's: no {what}")));
            }
        }
        // The large blocks first, while there are neighbouring pages for them.
        let mut rings = Vec::new();
        for _ in 0..4 {
            rings.push(memory.alloc(RING * wire::TFD_LEN)?);
        }
        let sched = memory.alloc(QUEUES * SCHED_QUEUE_LEN)?;
        let load = memory.alloc(LOAD_CHUNK)?;
        let mut blocks = |n: usize| -> io::Result<Vec<Dma>> {
            (0..n).map(|_| memory.alloc(PAGE)).collect()
        };
        let rx_buffers = blocks(RX_BUFFERS)?;
        let cmd_buffers = blocks(CMD_BUFFERS)?;
        let tx_buffers = blocks(RING)?;
        let unused = rings.pop().expect("four rings");
        let mut queue = |buffers| Queue {
            ring: rings.pop().expect("four rings"),
            buffers,
            next: 0,
            done: 0,
            since: Instant::now(),
        };
        let queues = [queue(cmd_buffers), queue(Vec::new()), queue(tx_buffers)];
        let mut dev = Device {
            regs: Regs::new(io),
            fw,
            nvm: Nvm::default(),
            allowed: Vec::new(),
            rx_ring: memory.alloc(RX_BUFFERS * 4)?,
            rx_status: memory.alloc(PAGE)?,
            rx_buffers,
            rx_next: 0,
            rx_told: 0,
            keep_warm: memory.alloc(PAGE)?,
            sched,
            load,
            unused,
            queues,
            alive: None,
            calibrated: false,
            phy_db: PhyDb::default(),
            waiting: None,
            response: None,
            last_phy: Vec::new(),
            fresh_phy: false,
            received: VecDeque::new(),
            stats: Stats::default(),
            checked: Instant::now(),
            peers: Vec::new(),
            sessions: Vec::new(),
            setup: Setup::PLAIN,
            wants_ack: [false; RING],
            acked_to: [[0; 6]; RING],
            active: false,
            _memory: memory,
        };
        dev.bring_up(country)?;
        Ok(dev)
    }

    fn bring_up(&mut self, country: Option<[u8; 2]>) -> Result<()> {
        let rev = self.regs.read(CSR_HW_REV)?;
        if rev == u32::MAX {
            return Err(card("the Wi-Fi card doesn't answer"));
        }
        tracing::info!("card revision {rev:#x}, firmware {}", self.fw.name);
        self.regs.set_close_ops(&stop_ops())?;

        self.reset()?;
        let init = std::mem::take(&mut self.fw.init);
        let result = self.calibrate(&init);
        self.fw.init = init;
        result?;
        self.stop_card()?;

        self.reset()?;
        let runtime = std::mem::take(&mut self.fw.runtime);
        let result = self
            .load(&runtime)
            .and_then(|()| self.configure(&runtime, country));
        self.fw.runtime = runtime;
        result
    }

    /// Runs the firmware's INIT image, which reads the card's data and
    /// measures its radio.
    fn calibrate(&mut self, image: &Image) -> Result<()> {
        self.load(image)?;
        self.command(BT_CONFIG, &wire::bt_config())?;
        let hw = self.read_nvm(NVM_SECTION_TYPE_HW)?;
        let regulatory = self.read_nvm(NVM_SECTION_TYPE_REGULATORY_SDP)?;
        self.nvm = Nvm::parse(&hw, &regulatory);
        self.command(REPLY_SF_CFG_CMD, &wire::smart_fifo(false))?;
        self.command(TX_ANT_CONFIGURATION_CMD, &wire::tx_antennas(&self.fw))?;
        self.command(PHY_CONFIGURATION_CMD, &wire::phy_config(&self.fw, image))?;
        self.wait_for(CALIBRATION_TIMEOUT, "finish calibrating", |d| {
            d.calibrated && d.phy_db.is_complete()
        })
    }

    /// Prepares the runtime image, as far as doesn't depend on a channel.
    fn configure(&mut self, image: &Image, country: Option<[u8; 2]>) -> Result<()> {
        self.command(TX_ANT_CONFIGURATION_CMD, &wire::tx_antennas(&self.fw))?;
        for section in self.phy_db.commands() {
            self.command(PHY_DB_CMD, &section)?;
        }
        self.command(PHY_CONFIGURATION_CMD, &wire::phy_config(&self.fw, image))?;
        self.command(BT_CONFIG, &wire::bt_config())?;
        self.command_in(DATA_PATH_GROUP, DQA_ENABLE_CMD, &wire::dqa_enable())?;

        self.enable_queue(AUX_STA_ID, AUX_QUEUE, TX_FIFO_MCAST)?;
        self.add_station(wire::add_station(
            AUX_STA_ID,
            MAC_INDEX_AUX,
            [0; 6],
            AUX_QUEUE as u8,
            0,
        ))?;
        for id in 0..3 {
            self.command(PHY_CONTEXT_CMD, &wire::phy_context(&self.fw, id, false, 1))?;
        }
        // No slowing down for heat, except when the firmware itself says so.
        self.command(REPLY_THERMAL_MNG_BACKOFF, &[0; 4])?;
        if self.fw.has_capa(UCODE_TLV_CAPA_CT_KILL_BY_FW) {
            self.command_in(PHY_OPS_GROUP, TEMP_REPORTING_THRESHOLDS_CMD, &[0; 20])?;
        }
        self.command(POWER_TABLE_CMD, &[0; 4])?;
        if self.fw.has_capa(UCODE_TLV_CAPA_LAR_SUPPORT) {
            let rules = self.command(MCC_UPDATE_CMD, &wire::country(country))?;
            self.allowed = parse_rules(&rules);
        }
        self.enable_queue(MONITOR_STA_ID, TX_QUEUE, TX_FIFO_BE)?;
        self.command(REPLY_BEACON_FILTERING_CMD, &[0; 44])?;
        Ok(())
    }

    /// Tunes to `channel` and hears everything on it, acknowledging what is
    /// sent to `mac`. Once only.
    pub fn listen(&mut self, channel: u8, mac: [u8; 6]) -> Result<()> {
        self.listen_as(channel, mac, [0xff; 6], Setup::PLAIN)
    }

    /// The same in another setup, in the network `bssid`.
    pub fn listen_as(
        &mut self,
        channel: u8,
        mac: [u8; 6],
        bssid: [u8; 6],
        setup: Setup,
    ) -> Result<()> {
        self.setup = setup;
        if !NVM_CHANNELS.contains(&channel) {
            return Err(card(format!("there's no channel {channel}")));
        }
        self.command(PHY_CONTEXT_CMD, &wire::phy_context(&self.fw, 0, true, channel))?;
        self.command(MAC_CONTEXT_CMD, &wire::mac_context(false, mac, bssid, setup))?;
        self.command_status(BINDING_CONTEXT_CMD, &wire::binding(), 0, u32::MAX)?;
        self.add_station(wire::add_station(
            MONITOR_STA_ID,
            0,
            [0xff; 6],
            TX_QUEUE as u8,
            STA_FLG_FAT_EN_MSK | STA_FLG_MIMO_EN_MSK,
        ))?;
        self.command(MAC_CONTEXT_CMD, &wire::mac_context(true, mac, bssid, setup))?;
        self.command(REPLY_SF_CFG_CMD, &wire::smart_fifo(true))?;
        self.command(MCAST_FILTER_CMD, &wire::multicast_pass_all())?;
        self.command(MAC_PM_POWER_TABLE, &wire::mac_power())?;
        self.command(TIME_QUOTA_CMD, &wire::time_quota())?;
        Ok(())
    }

    /// Whether the rules in force let us start sending on `channel`.
    pub fn may_transmit(&self, channel: u8) -> bool {
        match self.allowed.iter().find(|(c, _)| *c == channel) {
            Some(&(_, flags)) => may_initiate(flags),
            None => may_initiate(self.nvm.flags(channel).into()),
        }
    }

    /// The channels the rules in force let us start sending on.
    pub fn open_channels(&self) -> Vec<u8> {
        let open = |c: &u8| self.may_transmit(*c);
        NVM_CHANNELS.into_iter().filter(open).collect()
    }

    /// What the rules in force say about `channel`, for the log.
    pub fn rules(&self, channel: u8) -> u32 {
        match self.allowed.iter().find(|(c, _)| *c == channel) {
            Some(&(_, flags)) => flags,
            None => self.nvm.flags(channel).into(),
        }
    }

    /// Has the card answer bundles of frames (A-MPDUs) that `peer` sends on
    /// traffic class `tid`, from sequence number `ssn`. Says `false` when the
    /// firmware won't.
    ///
    /// The firmware has room for few of these sessions, and crashes when
    /// they run out, so one that's asked for again is ended first, and the
    /// one unused for longest makes way for a new one.
    pub fn start_block_ack(&mut self, peer: [u8; 6], tid: u8, ssn: u16) -> Result<bool> {
        let tid = tid & 0xf;
        self.end_block_ack(peer, tid)?;
        while self.sessions.len() >= MAX_SESSIONS {
            let (old, tid) = self.sessions[0];
            self.end_block_ack(old, tid)?;
        }
        let sta = match self.peers.iter().find(|p| p.addr == peer) {
            Some(p) => p.sta,
            None => {
                if self.peers.len() >= MAX_PEER_STATIONS {
                    let oldest = (0..self.peers.len())
                        .min_by_key(|&i| self.peers[i].used)
                        .expect("there are some");
                    let addr = self.peers[oldest].addr;
                    while let Some(&(_, tid)) = self.sessions.iter().find(|(a, _)| *a == addr) {
                        self.end_block_ack(addr, tid)?;
                    }
                    let old = self.peers.remove(oldest);
                    self.command(REMOVE_STA, &wire::remove_station(old.sta))?;
                }
                let queue = self.setup.through_peer.then_some(TX_QUEUE as u8);
                let sta = (FIRST_PEER_STA..)
                    .find(|n| self.peers.iter().all(|p| p.sta != *n))
                    .expect("more numbers than stations");
                if !self.try_station(&wire::add_peer(sta, peer, queue))? {
                    return Ok(false);
                }
                self.peers.push(Peer {
                    addr: peer,
                    sta,
                    used: Instant::now(),
                });
                sta
            }
        };
        if let Some(p) = self.peers.iter_mut().find(|p| p.sta == sta) {
            p.used = Instant::now();
        }
        let ok = self.try_station(&wire::start_block_ack(sta, tid, ssn))?;
        if ok {
            self.sessions.push((peer, tid));
        }
        Ok(ok)
    }

    /// Ends a session, if there is one.
    pub fn end_block_ack(&mut self, peer: [u8; 6], tid: u8) -> Result<()> {
        let Some(at) = self.sessions.iter().position(|s| *s == (peer, tid & 0xf)) else {
            return Ok(());
        };
        self.sessions.remove(at);
        if let Some(p) = self.peers.iter().find(|p| p.addr == peer) {
            let command = wire::end_block_ack(p.sta, tid & 0xf);
            self.try_station(&command)?;
        }
        Ok(())
    }

    fn try_station(&mut self, cmd: &[u8]) -> Result<bool> {
        let answer = self.command(ADD_STA, cmd)?;
        let status = wire::u32_at(&answer, 0).unwrap_or(0);
        if status & ADD_STA_STATUS_MASK != ADD_STA_SUCCESS {
            tracing::info!("the firmware answered a station command with {status:#x}");
            return Ok(false);
        }
        Ok(true)
    }

    pub fn nvm(&self) -> &Nvm {
        &self.nvm
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Takes in what the card has done since the last call. Call it often:
    /// it has room for 256 messages. An error is final; start over.
    pub fn poll(&mut self) -> Result<()> {
        self.take_messages()?;
        if self.checked.elapsed() >= HEALTH_EVERY {
            self.check_health()?;
        }
        Ok(())
    }

    /// The next frame heard.
    pub fn receive(&mut self) -> Option<Received> {
        self.received.pop_front()
    }

    /// Whether [`Device::send`] would take another frame.
    pub fn has_room(&self) -> bool {
        self.queues[TX_QUEUE].in_flight() < MAX_IN_FLIGHT
    }

    /// Hands a frame to the card. Says `false`, and doesn't, when it still
    /// has enough to send.
    pub fn send(&mut self, frame: TxFrame) -> Result<bool> {
        if !self.has_room() {
            return Ok(false);
        }
        let bytes = frame.bytes;
        let header_len = match bytes.first() {
            // Data with a quality-of-service field has two more bytes.
            Some(fc) if fc & 0x8c == 0x88 => 26,
            _ => 24,
        };
        if bytes.len() <= header_len || bytes.len() > PAGE - BODY_AT {
            return Err(card(format!("can't send a {}-byte frame", bytes.len())));
        }
        let words = self.fw.counts_words();
        let to = self.peers.iter().find(|p| p.addr == bytes[4..10]);
        let station = match to {
            Some(p) if frame.ack && self.setup.through_peer => p.sta,
            _ => MONITOR_STA_ID,
        };
        let q = &mut self.queues[TX_QUEUE];
        let slot = q.next;
        let phys = q.buffers[slot].phys();

        let mut head = vec![TX_CMD as u8, 0, slot as u8, TX_QUEUE as u8];
        head.extend(wire::tx(&TxCmd {
            frame_len: bytes.len() as u16,
            header_len,
            rate: frame.rate,
            ack: frame.ack,
            station,
            management: bytes[0] & 0x0c == 0,
            // The command's own scratch field: after the header, the length
            // and the flags.
            scratch: phys + 4 + 8,
        }));
        head.extend(&bytes[..header_len]);
        head.resize(head.len().next_multiple_of(4), 0);
        let body = &bytes[header_len..];
        let buffer = &mut q.buffers[slot];
        buffer.write(0, &head);
        buffer.write(BODY_AT, body);
        q.ring.write(
            slot * wire::TFD_LEN,
            &wire::tfd(&[
                (phys, FIRST_PART),
                (phys + FIRST_PART as u64, head.len() - FIRST_PART),
                (phys + BODY_AT as u64, body.len()),
            ]),
        );
        if q.in_flight() == 0 {
            q.since = Instant::now();
        }
        let entry = wire::scheduler_entry(station, bytes.len(), words);
        self.wants_ack[slot] = frame.ack;
        self.acked_to[slot].copy_from_slice(&bytes[4..10]);
        self.kick(TX_QUEUE, entry)?;
        Ok(true)
    }

    /// Stops the card and its access to our memory.
    pub fn stop(mut self) -> Result<()> {
        self.stop_card()
    }

    // ---- Commands ----

    fn command(&mut self, code: u32, payload: &[u8]) -> Result<Vec<u8>> {
        self.command_in(0, code, payload)
    }

    /// Sends a command and waits for its answer.
    fn command_in(&mut self, group: u32, code: u32, payload: &[u8]) -> Result<Vec<u8>> {
        let q = &mut self.queues[CMD_QUEUE];
        let slot = q.next;
        let mut msg = vec![code as u8, group as u8, slot as u8, CMD_QUEUE as u8];
        if group != 0 {
            msg.extend((payload.len() as u16).to_le_bytes());
            msg.extend([0, 0]);
        }
        msg.extend(payload);
        if msg.len() >= PAGE {
            return Err(card(format!("command {code:#x} is too long")));
        }
        let buffer = &mut q.buffers[slot % CMD_BUFFERS];
        buffer.write(0, &msg);
        let phys = buffer.phys();
        q.ring
            .write(slot * wire::TFD_LEN, &wire::tfd(&[(phys, msg.len())]));
        self.waiting = Some(slot as u8);
        self.response = None;
        let entry = wire::scheduler_entry(0, 0, self.fw.counts_words());
        self.kick(CMD_QUEUE, entry)?;
        let what = format!("answer command {code:#x}");
        self.wait_for(COMMAND_TIMEOUT, &what, |d| d.response.is_some())?;
        self.waiting = None;
        let r = self.response.take().expect("just waited for it");
        if r.failed {
            return Err(card(format!("the firmware refused command {code:#x}")));
        }
        Ok(r.payload)
    }

    /// Sends a command that answers with a status, which must be `good`.
    fn command_status(&mut self, code: u32, payload: &[u8], good: u32, mask: u32) -> Result<()> {
        let answer = self.command(code, payload)?;
        match wire::u32_at(&answer, 0) {
            Some(s) if s & mask == good => Ok(()),
            s => Err(card(format!(
                "the firmware answered command {code:#x} with status {s:#x?}"
            ))),
        }
    }

    fn add_station(&mut self, cmd: Vec<u8>) -> Result<()> {
        self.command_status(ADD_STA, &cmd, ADD_STA_SUCCESS, ADD_STA_STATUS_MASK)
    }

    fn enable_queue(&mut self, sta: u8, queue: usize, fifo: u32) -> Result<()> {
        self.regs.write(HBUS_TARG_WRPTR, (queue as u32) << 8)?;
        self.command(SCD_QUEUE_CFG, &wire::queue_config(sta, queue as u8, fifo))?;
        Ok(())
    }

    /// Tells the card about the descriptor just written at `next`.
    fn kick(&mut self, queue: usize, entry: u16) -> Result<()> {
        let q = &mut self.queues[queue];
        let at = queue * SCHED_QUEUE_LEN + q.next * 2;
        self.sched.write_u16(at, entry);
        // The first entries are repeated past the end, so the scheduler can
        // read ahead without wrapping.
        if q.next < TFD_QUEUE_SIZE_BC_DUP as usize {
            self.sched.write_u16(at + RING * 2, entry);
        }
        q.next = (q.next + 1) % RING;
        let pointer = (queue as u32) << 8 | q.next as u32;
        dma::publish();
        self.regs.write(HBUS_TARG_WRPTR, pointer)?;
        Ok(())
    }

    fn read_nvm(&mut self, section: u32) -> Result<Vec<u8>> {
        const CHUNK: u16 = 2048;
        let mut data = Vec::new();
        loop {
            let at = data.len() as u16;
            let answer = self.command(NVM_ACCESS_CMD, &wire::nvm_read(section, at, CHUNK))?;
            let field = |i| wire::u16_at(&answer, i);
            let (Some(offset), Some(len), Some(status)) = (field(0), field(2), field(6)) else {
                return Err(card("the card's data came back cut short"));
            };
            if status != 0 {
                // Reading at a section's exact end isn't an error worth
                // stopping for; a missing section is.
                if at > 0 {
                    return Ok(data);
                }
                return Err(card(format!("can't read the card's data section {section}")));
            }
            let part = answer.get(8..8 + usize::from(len));
            let (Some(part), true) = (part, offset == at) else {
                return Err(card("the card's data came back garbled"));
            };
            data.extend(part);
            if len < CHUNK {
                return Ok(data);
            }
        }
    }

    /// Takes messages until `done`, for at most `limit`.
    fn wait_for(
        &mut self,
        limit: Duration,
        what: &str,
        done: impl Fn(&Device) -> bool,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            let late = start.elapsed() >= limit;
            self.take_messages()?;
            if done(self) {
                return Ok(());
            }
            if late {
                self.check_health()?;
                return Err(card(format!("the Wi-Fi card's firmware didn't {what}")));
            }
            if self.checked.elapsed() >= HEALTH_EVERY {
                self.check_health()?;
            }
            sleep(Duration::from_micros(100));
        }
    }

    // ---- Messages from the card ----

    fn take_messages(&mut self) -> Result<()> {
        // The buffer the card is filling now; those before it are finished.
        let filling = usize::from(self.rx_status.read_u16_sync(0)) % RX_BUFFERS;
        if self.rx_next == filling {
            return Ok(());
        }
        while self.rx_next != filling {
            let buffer = self.rx_buffers[self.rx_next].read(0, PAGE);
            for packet in wire::packets(&buffer) {
                self.handle(packet);
            }
            self.rx_next = (self.rx_next + 1) % RX_BUFFERS;
        }
        // Give them back, in the multiples of eight the card insists on.
        let last = ((filling + RX_BUFFERS - 1) % RX_BUFFERS) as u32 & !7;
        if last != self.rx_told {
            self.rx_told = last;
            self.regs.write(FH_RSCSR_CHNL0_WPTR, last)?;
        }
        Ok(())
    }

    fn handle(&mut self, p: Packet) {
        let queue = usize::from(p.qid & 0x1f);
        // The flags hold a command's group, if it has one.
        let group = u32::from(p.flags) & !CMD_FAILED_MSK;
        match u32::from(p.code) {
            _ if group != 0 => {}
            REPLY_RX_PHY_CMD => {
                if self.fresh_phy && wire::is_bundle(&self.last_phy) {
                    self.stats.rx_empty_bundles += 1;
                }
                self.last_phy.clear();
                self.last_phy.extend(p.payload);
                self.fresh_phy = true;
                if wire::is_bundle(&self.last_phy) {
                    self.stats.rx_bundles += 1;
                }
            }
            REPLY_RX_MPDU_CMD => match wire::received_frame(p.payload) {
                Some(frame) => {
                    self.stats.rx_frames += 1;
                    let (at, rate) = wire::timing(&self.last_phy);
                    self.received.push_back(Received {
                        bytes: frame.to_vec(),
                        rssi: wire::signal(&self.last_phy),
                        at,
                        rate,
                        first: std::mem::take(&mut self.fresh_phy),
                    });
                }
                None => {
                    self.stats.rx_bad += 1;
                    self.fresh_phy = false;
                }
            },
            TX_CMD if queue == TX_QUEUE => self.sent(p.idx, p.payload),
            ALIVE => match Alive::parse(p.payload) {
                Some(a) => self.alive = Some(a),
                None => tracing::warn!("ALIVE of {} bytes", p.payload.len()),
            },
            INIT_COMPLETE_NOTIF => self.calibrated = true,
            CALIB_RES_NOTIF_PHY_DB => {
                if let Err(why) = self.phy_db.store(p.payload) {
                    tracing::warn!("ignored a calibration result {why}");
                }
            }
            REPLY_ERROR => tracing::warn!("the firmware reports an error: {:02x?}", p.payload),
            _ => {}
        }
        if p.is_response() && queue == CMD_QUEUE && self.waiting == Some(p.idx) {
            self.queues[CMD_QUEUE].done = (usize::from(p.idx) + 1) % RING;
            self.response = Some(Response {
                failed: u32::from(p.flags) & CMD_FAILED_MSK != 0,
                payload: p.payload.to_vec(),
            });
        }
    }

    /// The card is done with the frame in descriptor `idx`.
    fn sent(&mut self, idx: u8, payload: &[u8]) {
        let q = &mut self.queues[TX_QUEUE];
        let idx = usize::from(idx);
        // Only one that's actually in flight.
        if (idx + RING - q.done) % RING >= q.in_flight() {
            return;
        }
        q.done = (idx + 1) % RING;
        q.since = Instant::now();
        let status = wire::u16_at(payload, 36).unwrap_or(0) as u32 & TX_STATUS_MSK;
        let ok = matches!(status, TX_STATUS_SUCCESS | TX_STATUS_DIRECT_DONE);
        if self.wants_ack[idx] {
            self.stats.tx_confirmed += u64::from(ok);
            self.stats.tx_unconfirmed += u64::from(!ok);
            tracing::info!(
                "an answer to {:02x?}: status {status:#x}, {:?} tries",
                self.acked_to[idx],
                payload.get(..4)
            );
        }
        if ok {
            self.stats.tx_sent += 1;
        } else {
            self.stats.tx_failed += 1;
            self.stats.tx_last_failure = status as u8;
        }
    }

    /// Looks for trouble that only shows in the registers.
    fn check_health(&mut self) -> Result<()> {
        self.checked = Instant::now();
        let mut ops = [Op::read(CSR_INT), Op::read(CSR_GP_CNTRL)];
        self.regs.batch(&mut ops)?;
        let (causes, control) = (ops[0].value, ops[1].value);
        if causes == u32::MAX || causes & 0xffff_fff0 == 0xa5a5_a5a0 {
            return Err(card("the Wi-Fi card is gone"));
        }
        if causes & (CSR_INT_BIT_SW_ERR | CSR_INT_BIT_HW_ERR) != 0 {
            return Err(card(self.describe_crash(causes)));
        }
        if causes != 0 {
            self.regs.batch(&mut [
                Op::write(CSR_FH_INT_STATUS, u32::MAX),
                Op::write(CSR_INT, causes),
            ])?;
        }
        if control & CSR_GP_CNTRL_REG_FLAG_HW_RF_KILL_SW == 0 {
            return Err(card("the Wi-Fi radio is switched off"));
        }
        let q = &self.queues[TX_QUEUE];
        if q.in_flight() > 0 && q.since.elapsed() > TX_TIMEOUT {
            return Err(card("the Wi-Fi card stopped sending"));
        }
        Ok(())
    }

    fn describe_crash(&mut self, causes: u32) -> String {
        let kind = if causes & CSR_INT_BIT_HW_ERR != 0 {
            "The Wi-Fi card reports a hardware error"
        } else {
            "The Wi-Fi card's firmware crashed"
        };
        let table = self.alive.map_or(0, |a| a.error_table);
        if table >= 0x80_0000
            && let Ok(log) = self.regs.mem_read(table, 31)
            && log[0] != 0
        {
            return format!(
                "{kind} (error {:#x}, data {:#x} {:#x} {:#x}, last command {:#x})",
                log[1], log[7], log[8], log[9], log[23]
            );
        }
        format!("{kind} (causes {causes:#x})")
    }

    // ---- Power and firmware ----

    fn is_ready(&mut self) -> Result<bool> {
        let ready = CSR_HW_IF_CONFIG_REG_BIT_NIC_READY;
        self.regs.set(CSR_HW_IF_CONFIG_REG, ready)?;
        let ok = self
            .regs
            .poll(CSR_HW_IF_CONFIG_REG, ready, ready, Duration::from_micros(50))?;
        if ok {
            self.regs.set(CSR_MBOX_SET_REG, CSR_MBOX_SET_REG_OS_ALIVE)?;
        }
        Ok(ok)
    }

    /// Takes the card over from the PC's management engine, which may be
    /// using it.
    fn take_ownership(&mut self) -> Result<()> {
        if self.is_ready()? {
            return Ok(());
        }
        self.regs
            .set(CSR_DBG_LINK_PWR_MGMT_REG, CSR_RESET_LINK_PWR_MGMT_DISABLED)?;
        sleep(Duration::from_millis(1));
        for _ in 0..10 {
            self.regs
                .set(CSR_HW_IF_CONFIG_REG, CSR_HW_IF_CONFIG_REG_PREPARE)?;
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(150) {
                if self.is_ready()? {
                    return Ok(());
                }
                sleep(Duration::from_micros(200));
            }
            sleep(Duration::from_millis(25));
        }
        Err(card("the Wi-Fi card is in use by something else"))
    }

    /// Resets the card and powers it up.
    fn reset(&mut self) -> Result<()> {
        self.active = true;
        self.take_ownership()?;
        self.regs.write(CSR_RESET, CSR_RESET_REG_FLAG_SW_RESET)?;
        sleep(Duration::from_millis(5));
        self.power_up()?;
        self.regs.write(CSR_INT_MASK, 0)?;
        let control = self.regs.read(CSR_GP_CNTRL)?;
        if control & CSR_GP_CNTRL_REG_FLAG_HW_RF_KILL_SW == 0 {
            return Err(card("the Wi-Fi radio is switched off"));
        }
        Ok(())
    }

    fn power_up(&mut self) -> Result<()> {
        let r = &mut self.regs;
        r.set(
            CSR_GIO_CHICKEN_BITS,
            CSR_GIO_CHICKEN_BITS_REG_BIT_DIS_L0S_EXIT_TIMER,
        )?;
        r.set(
            CSR_GIO_CHICKEN_BITS,
            CSR_GIO_CHICKEN_BITS_REG_BIT_L1A_NO_L0S_RX,
        )?;
        r.set(CSR_DBG_HPET_MEM_REG, CSR_DBG_HPET_MEM_REG_VAL)?;
        r.set(
            CSR_HW_IF_CONFIG_REG,
            CSR_HW_IF_CONFIG_REG_BIT_HAP_WAKE_L1A,
        )?;
        // Despite its name, this bit keeps the link out of L0s, which these
        // cards aren't stable in.
        r.set(CSR_GIO_REG, CSR_GIO_REG_VAL_L0S_ENABLED)?;
        r.set(CSR_GP_CNTRL, CSR_GP_CNTRL_REG_FLAG_INIT_DONE)?;
        let ready = CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY;
        if !r.poll(CSR_GP_CNTRL, ready, ready, Duration::from_millis(25))? {
            return Err(card("the Wi-Fi card's clock didn't start"));
        }
        r.held(|r| r.prph_write(APMG_CLK_EN_REG, APMG_CLK_VAL_DMA_CLK_RQT))?;
        sleep(Duration::from_micros(20));
        r.prph_modify(APMG_PCIDEV_STT_REG, APMG_PCIDEV_STT_VAL_L1_ACT_DIS, 0)?;
        r.held(|r| r.prph_write(APMG_RTC_INT_STT_REG, APMG_RTC_INT_STT_RFKILL))?;
        Ok(())
    }

    /// Loads one of the firmware's programs, starts it and opens the command
    /// queue to it.
    fn load(&mut self, image: &Image) -> Result<()> {
        self.regs.write(CSR_INT, u32::MAX)?;
        self.power_up()?;
        self.regs.prph_modify(
            APMG_PS_CTRL_REG,
            APMG_PS_CTRL_VAL_PWR_SRC_VMAIN,
            APMG_PS_CTRL_MSK_PWR_SRC,
        )?;
        self.set_radio_type()?;
        self.start_receiving()?;
        self.prepare_queues()?;
        self.regs.set(CSR_MAC_SHADOW_REG_CTRL, 0x800f_ffff)?;

        // The firmware must not think the radio is off or commands blocked.
        self.regs
            .write(CSR_UCODE_DRV_GP1_CLR, CSR_UCODE_SW_BIT_RFKILL)?;
        self.regs
            .write(CSR_UCODE_DRV_GP1_CLR, CSR_UCODE_DRV_GP1_BIT_CMD_BLOCKED)?;
        self.regs.write(CSR_INT, u32::MAX)?;
        for _ in 0..2 {
            self.regs
                .write(CSR_UCODE_DRV_GP1_CLR, CSR_UCODE_SW_BIT_RFKILL)?;
        }

        for section in &image.sections {
            for (i, chunk) in section.data.chunks(LOAD_CHUNK).enumerate() {
                self.load_chunk(section.addr + (i * LOAD_CHUNK) as u32, chunk)?;
            }
        }
        self.alive = None;
        self.regs.write(CSR_INT, u32::MAX)?;
        self.regs.write(CSR_RESET, 0)?;
        self.wait_for(ALIVE_TIMEOUT, "start", |d| d.alive.is_some())?;
        let alive = self.alive.expect("just waited for it");
        if !alive.ok {
            return Err(card("the Wi-Fi card's firmware started with an error"));
        }
        self.start_scheduler(alive.scheduler_base)
    }

    fn set_radio_type(&mut self) -> Result<()> {
        let rev = self.regs.read(CSR_HW_REV)?;
        let phy = self.fw.phy_config;
        let bits = (rev & 0xc) >> 2 << CSR_HW_IF_CONFIG_REG_POS_MAC_STEP
            | (rev & 3) << CSR_HW_IF_CONFIG_REG_POS_MAC_DASH
            | (phy & 3) << CSR_HW_IF_CONFIG_REG_POS_PHY_TYPE
            | (phy >> 2 & 3) << CSR_HW_IF_CONFIG_REG_POS_PHY_STEP
            | (phy >> 4 & 3) << CSR_HW_IF_CONFIG_REG_POS_PHY_DASH;
        let mask = CSR_HW_IF_CONFIG_REG_MSK_MAC_DASH
            | CSR_HW_IF_CONFIG_REG_MSK_MAC_STEP
            | CSR_HW_IF_CONFIG_REG_MSK_PHY_STEP
            | CSR_HW_IF_CONFIG_REG_MSK_PHY_DASH
            | CSR_HW_IF_CONFIG_REG_MSK_PHY_TYPE
            | CSR_HW_IF_CONFIG_REG_BIT_RADIO_SI
            | CSR_HW_IF_CONFIG_REG_BIT_MAC_SI;
        let v = self.regs.read(CSR_HW_IF_CONFIG_REG)?;
        self.regs.write(CSR_HW_IF_CONFIG_REG, v & !mask | bits)?;
        self.regs.prph_modify(
            APMG_PS_CTRL_REG,
            APMG_PS_CTRL_EARLY_PWR_OFF_RESET_DIS,
            APMG_PS_CTRL_EARLY_PWR_OFF_RESET_DIS,
        )?;
        Ok(())
    }

    /// Gives the card its receive buffers.
    fn start_receiving(&mut self) -> Result<()> {
        self.rx_status.zero();
        for (i, b) in self.rx_buffers.iter_mut().enumerate() {
            b.zero();
            self.rx_ring.write_u32(i * 4, (b.phys() >> 8) as u32);
        }
        self.rx_next = 0;
        self.rx_told = 0;
        self.last_phy.clear();
        self.stop_receiving()?;
        let ring = (self.rx_ring.phys() >> 8) as u32;
        let status = (self.rx_status.phys() >> 4) as u32;
        dma::publish();
        self.regs.held(|r| {
            r.write(FH_MEM_RCSR_CHNL0_RBDCB_WPTR, 0)?;
            r.write(FH_MEM_RCSR_CHNL0_FLUSH_RB_REQ, 0)?;
            r.write(FH_RSCSR_CHNL0_RDPTR, 0)?;
            r.write(FH_RSCSR_CHNL0_WPTR, 0)?;
            r.write(FH_RSCSR_CHNL0_RBDCB_BASE_REG, ring)?;
            r.write(FH_RSCSR_CHNL0_STTS_WPTR_REG, status)?;
            r.write(
                FH_MEM_RCSR_CHNL0_CONFIG_REG,
                FH_RCSR_RX_CONFIG_CHNL_EN_ENABLE_VAL
                    | FH_RCSR_CHNL0_RX_IGNORE_RXF_EMPTY
                    | FH_RCSR_CHNL0_RX_CONFIG_IRQ_DEST_INT_HOST_VAL
                    | RX_RB_TIMEOUT << FH_RCSR_RX_CONFIG_REG_IRQ_RBTH_POS
                    | FH_RCSR_RX_CONFIG_REG_VAL_RB_SIZE_4K
                    | RX_QUEUE_SIZE_LOG << FH_RCSR_RX_CONFIG_RBDCB_SIZE_POS,
            )?;
            r.write8(CSR_INT_COALESCING, HOST_INT_TIMEOUT_DEF as u8)
        })?;
        // Eight to begin with; reading them hands over the rest.
        self.rx_told = 8;
        self.regs.write(FH_RSCSR_CHNL0_WPTR, 8)?;
        Ok(())
    }

    fn stop_receiving(&mut self) -> Result<()> {
        self.regs.held(|r| {
            r.write(FH_MEM_RCSR_CHNL0_CONFIG_REG, 0)?;
            let idle = FH_RSSR_CHNL0_RX_STATUS_CHNL_IDLE;
            r.poll(FH_MEM_RSSR_RX_STATUS_REG, idle, idle, Duration::from_millis(10))?;
            Ok(())
        })?;
        Ok(())
    }

    /// Tells the card where the transmit queues are.
    fn prepare_queues(&mut self) -> Result<()> {
        self.sched.zero();
        for q in &mut self.queues {
            q.reset();
        }
        let warm = (self.keep_warm.phys() >> 4) as u32;
        let rings: Vec<Op> = (0..QUEUES)
            .map(|i| {
                let ring = self.queues.get(i).map_or(&self.unused, |q| &q.ring);
                Op::write(fh_mem_cbbc_queue(i as u32), (ring.phys() >> 8) as u32)
            })
            .collect();
        dma::publish();
        self.regs.held(|r| {
            r.prph_write(SCD_TXFACT, 0)?;
            r.write(FH_KW_MEM_ADDR_REG, warm)?;
            r.batch(&mut { rings })?;
            r.prph_modify(
                SCD_GP_CTRL,
                SCD_GP_CTRL_AUTO_ACTIVE_MODE | SCD_GP_CTRL_ENABLE_31_QUEUES,
                0,
            )
        })?;
        Ok(())
    }

    fn load_chunk(&mut self, addr: u32, chunk: &[u8]) -> Result<()> {
        self.load.write(0, chunk);
        dma::publish();
        let from = self.load.phys();
        let extended = (FW_MEM_EXTENDED_START..=FW_MEM_EXTENDED_END).contains(&addr);
        let r = &mut self.regs;
        if extended {
            r.prph_modify(LMPM_CHICK, LMPM_CHICK_EXTENDED_ADDR_SPACE, 0)?;
        }
        r.write(CSR_FH_INT_STATUS, CSR_FH_INT_TX_MASK)?;
        r.write(CSR_INT, CSR_INT_BIT_FH_TX)?;
        let config = fh_tcsr_tx_config(FH_SRVC_CHNL);
        r.held(|r| {
            r.batch(&mut [
                Op::write(config, FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_PAUSE),
                Op::write(FH_SRVC_CHNL_SRAM_ADDR, addr),
                Op::write(FH_SRVC_TFDIB_CTRL0, from as u32),
                Op::write(
                    FH_SRVC_TFDIB_CTRL1,
                    ((from >> 32) as u32) << FH_MEM_TFDIB_REG1_ADDR_BITSHIFT | chunk.len() as u32,
                ),
                Op::write(
                    fh_tcsr_tx_buf_sts(FH_SRVC_CHNL),
                    1 << FH_TCSR_CHNL_TX_BUF_STS_REG_POS_TB_NUM
                        | 1 << FH_TCSR_CHNL_TX_BUF_STS_REG_POS_TB_IDX
                        | FH_TCSR_CHNL_TX_BUF_STS_REG_VAL_TFDB_VALID,
                ),
                Op::write(
                    config,
                    FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_ENABLE
                        | FH_TCSR_TX_CONFIG_REG_VAL_DMA_CREDIT_DISABLE
                        | FH_TCSR_TX_CONFIG_REG_VAL_CIRQ_HOST_ENDTFD,
                ),
            ])
        })?;
        let done = r.poll(
            CSR_INT,
            CSR_INT_BIT_FH_TX,
            CSR_INT_BIT_FH_TX,
            Duration::from_secs(1),
        )?;
        if !done {
            let v = r.read(CSR_INT)?;
            return Err(card(format!(
                "the Wi-Fi card didn't take its firmware at {addr:#x} (causes {v:#x})"
            )));
        }
        r.write(CSR_FH_INT_STATUS, CSR_FH_INT_TX_MASK)?;
        r.write(CSR_INT, CSR_INT_BIT_FH_TX)?;
        if extended {
            r.prph_modify(LMPM_CHICK, 0, LMPM_CHICK_EXTENDED_ADDR_SPACE)?;
        }
        Ok(())
    }

    /// Starts the transmit scheduler with the command queue on it.
    fn start_scheduler(&mut self, base: u32) -> Result<()> {
        // From here on the card stays awake: commands need it, and a radio
        // that must hear every slot has no use for sleep.
        self.regs.hold()?;
        let r = &mut self.regs;
        let words = (SCD_TRANS_TBL_MEM_UPPER_BOUND - SCD_CONTEXT_MEM_LOWER_BOUND) as usize / 4;
        r.mem_write(base + SCD_CONTEXT_MEM_LOWER_BOUND, &vec![0; words])?;
        r.prph_write(SCD_DRAM_BASE_ADDR, (self.sched.phys() >> 10) as u32)?;
        r.prph_write(SCD_CHAINEXT_EN, 0)?;

        let q = CMD_QUEUE as u32;
        r.write(HBUS_TARG_WRPTR, q << 8)?;
        r.prph_write(
            scd_queue_status_bits(q),
            1 << SCD_QUEUE_STTS_REG_POS_SCD_ACT_EN,
        )?;
        r.prph_modify(SCD_AGGR_SEL, 0, 1 << q)?;
        r.prph_write(scd_queue_rdptr(q), 0)?;
        r.mem_write(
            base + scd_context_queue_offset(q),
            &[0, FRAME_LIMIT << 16 | FRAME_LIMIT],
        )?;
        r.prph_write(
            scd_queue_status_bits(q),
            1 << SCD_QUEUE_STTS_REG_POS_ACTIVE
                | TX_FIFO_CMD << SCD_QUEUE_STTS_REG_POS_TXF
                | 1 << SCD_QUEUE_STTS_REG_POS_WSL
                | SCD_QUEUE_STTS_REG_MSK,
        )?;
        r.prph_modify(SCD_EN_CTRL, 1 << q, 0)?;

        r.prph_write(SCD_TXFACT, 0xff)?;
        for ch in 0..FH_TCSR_CHNL_NUM {
            r.write(
                fh_tcsr_tx_config(ch),
                FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_ENABLE
                    | FH_TCSR_TX_CONFIG_REG_VAL_DMA_CREDIT_ENABLE,
            )?;
        }
        r.set(FH_TX_CHICKEN_BITS_REG, FH_TX_CHICKEN_BITS_SCD_AUTO_RETRY_EN)?;
        r.prph_modify(APMG_PCIDEV_STT_REG, 0, APMG_PCIDEV_STT_VAL_L1_ACT_DIS)?;
        Ok(())
    }

    /// Stops the card's use of our memory, then the card.
    fn stop_card(&mut self) -> Result<()> {
        self.regs.write(CSR_INT_MASK, 0)?;
        // Past a crash the card may not wake for this; the reset below stops
        // it all the same.
        let quiet = self.regs.held(|r| {
            r.prph_write(SCD_TXFACT, 0)?;
            for ch in 0..FH_TCSR_CHNL_NUM {
                r.write(fh_tcsr_tx_config(ch), 0)?;
                let idle = fh_tssr_chnl_idle(ch);
                r.poll(FH_TSSR_TX_STATUS_REG, idle, idle, Duration::from_millis(4))?;
            }
            Ok(())
        });
        if let Err(e) = quiet {
            tracing::debug!("stopping without waking the card: {e}");
        } else {
            self.stop_receiving()?;
            self.regs
                .held(|r| r.prph_write(APMG_CLK_DIS_REG, APMG_CLK_VAL_DMA_CLK_RQT))?;
            sleep(Duration::from_micros(5));
        }
        self.regs.release_all()?;

        let r = &mut self.regs;
        r.set(CSR_DBG_LINK_PWR_MGMT_REG, CSR_RESET_LINK_PWR_MGMT_DISABLED)?;
        r.set(
            CSR_HW_IF_CONFIG_REG,
            CSR_HW_IF_CONFIG_REG_PREPARE | CSR_HW_IF_CONFIG_REG_ENABLE_PME,
        )?;
        sleep(Duration::from_millis(1));
        r.clear(CSR_DBG_LINK_PWR_MGMT_REG, CSR_RESET_LINK_PWR_MGMT_DISABLED)?;
        sleep(Duration::from_millis(5));
        r.set(CSR_RESET, CSR_RESET_REG_FLAG_STOP_MASTER)?;
        let off = CSR_RESET_REG_FLAG_MASTER_DISABLED;
        if !r.poll(CSR_RESET, off, off, Duration::from_millis(1))? {
            tracing::debug!("the card didn't confirm that it left the bus");
        }
        r.clear(CSR_GP_CNTRL, CSR_GP_CNTRL_REG_FLAG_INIT_DONE)?;
        r.write(CSR_RESET, CSR_RESET_REG_FLAG_SW_RESET)?;
        sleep(Duration::from_millis(5));
        self.active = false;
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // However it ends, the card mustn't write to memory about to be
        // freed. If even this fails, the driver runs the close operations.
        if self.active
            && let Err(e) = self.stop_card()
        {
            tracing::warn!("couldn't stop the Wi-Fi card cleanly: {e}");
        }
    }
}

/// What the driver runs if this process dies: every DMA channel off, then a
/// reset.
fn stop_ops() -> Vec<Op> {
    let mut ops = vec![
        Op::write(CSR_INT_MASK, 0),
        Op::write(FH_MEM_RCSR_CHNL0_CONFIG_REG, 0),
    ];
    ops.extend(
        (0..FH_TCSR_CHNL_NUM)
            .chain([FH_SRVC_CHNL])
            .map(|ch| Op::write(fh_tcsr_tx_config(ch), 0)),
    );
    ops.push(Op::new(
        OpKind::Set,
        CSR_RESET,
        CSR_RESET_REG_FLAG_STOP_MASTER,
    ));
    ops.push(Op::write(CSR_RESET, CSR_RESET_REG_FLAG_SW_RESET));
    ops
}

/// The channels in the firmware's answer about a country.
fn parse_rules(answer: &[u8]) -> Vec<(u8, u32)> {
    let Some(n) = wire::u32_at(answer, 12) else {
        return Vec::new();
    };
    NVM_CHANNELS
        .iter()
        .take(n as usize)
        .enumerate()
        .map_while(|(i, &c)| Some((c, wire::u32_at(answer, 16 + 4 * i)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvm_words_are_byte_swapped() {
        let mut hw = vec![0; 64];
        hw[42..48].copy_from_slice(&[0x11, 0x00, 0x33, 0x22, 0x55, 0x44]);
        let mut reg = Vec::new();
        for i in 0..39u16 {
            // Channels 1 to 14 may be used; 36 on only after listening.
            let flags: u16 = if i < 14 { 0x0f } else { 0x01 };
            reg.extend(flags.to_le_bytes());
        }
        let nvm = Nvm::parse(&hw, &reg);
        assert_eq!(nvm.mac, Some([0x00, 0x11, 0x22, 0x33, 0x44, 0x55]));
        assert!(may_initiate(nvm.flags(6).into()));
        assert!(!may_initiate(nvm.flags(149).into()));
        assert!(!may_initiate(nvm.flags(7 + 160).into()));
        assert_eq!(Nvm::parse(&[], &[]), Nvm::default());
    }

    #[test]
    fn country_rules() {
        let mut a = vec![0; 12];
        a.extend(2u32.to_le_bytes());
        a.extend(9u32.to_le_bytes());
        a.extend(1u32.to_le_bytes());
        assert_eq!(parse_rules(&a), [(1, 9), (2, 1)]);
        assert_eq!(parse_rules(&a[..18]), []);
        assert_eq!(parse_rules(&[]), []);
        assert!(may_initiate(9));
        assert!(!may_initiate(9 | NVM_CHANNEL_RADAR));
    }

    #[test]
    fn close_ops_fit_the_driver() {
        let ops = stop_ops();
        assert!(ops.len() <= 32);
        assert!(ops.iter().all(|o| o.kind != OpKind::Read as u8));
    }
}
