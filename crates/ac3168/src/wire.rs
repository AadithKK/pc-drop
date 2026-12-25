//! What goes to the firmware and what comes back, as bytes.
//!
//! Commands are built field by field rather than from C-like structs, and
//! their sizes are checked against the ones a C compiler gives for the
//! reference header's structs.

use crate::device::{RxRate, TxRate};
use crate::firmware::Firmware;
use crate::regs::*;

/// Little-endian bytes, appended to.
#[derive(Default)]
pub struct Buf(pub Vec<u8>);

impl Buf {
    pub fn u8(mut self, v: u8) -> Buf {
        self.0.push(v);
        self
    }
    pub fn u16(mut self, v: u16) -> Buf {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn u32(mut self, v: u32) -> Buf {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn bytes(mut self, v: &[u8]) -> Buf {
        self.0.extend(v);
        self
    }
    pub fn zeros(mut self, n: usize) -> Buf {
        self.0.resize(self.0.len() + n, 0);
        self
    }
    fn done(self, len: usize) -> Vec<u8> {
        assert_eq!(self.0.len(), len, "a command came out the wrong size");
        self.0
    }
}

/// Our only MAC and radio contexts: number 0, colour 0.
const CTX: u32 = 0;

pub fn bt_config() -> Vec<u8> {
    Buf::default()
        .u32(BT_COEX_WIFI)
        .u32(BT_COEX_HIGH_BAND_RET)
        .done(8)
}

pub fn tx_antennas(fw: &Firmware) -> Vec<u8> {
    Buf::default().u32(fw.tx_antennas()).done(4)
}

pub fn phy_config(fw: &Firmware, image: &crate::Image) -> Vec<u8> {
    Buf::default()
        .u32(fw.phy_config)
        .u32(image.calib_flow)
        .u32(image.calib_event)
        .done(12)
}

/// Smart FIFO: how long the card may sit on received frames before handing
/// them over.
pub fn smart_fifo(on: bool) -> Vec<u8> {
    let mut b = Buf::default()
        .u32(if on { SF_FULL_ON } else { SF_INIT_OFF })
        .u32(SF_W_MARK_SCAN)
        .u32(if on { SF_W_MARK_LEGACY } else { SF_W_MARK_MIMO2 });
    for _ in 0..SF_NUM_SCENARIO * 2 {
        b = b.u32(SF_LONG_DELAY_AGING_TIMER);
    }
    // The short timers, even when on: AWDL's timing matters more than the
    // few interrupts the longer ones would save.
    for _ in 0..SF_NUM_SCENARIO {
        b = b
            .u32(SF_SINGLE_UNICAST_AGING_TIMER_DEF)
            .u32(SF_SINGLE_UNICAST_IDLE_TIMER_DEF);
    }
    b.done(92)
}

pub fn nvm_read(section: u32, offset: u16, len: u16) -> Vec<u8> {
    Buf::default()
        .u8(0) // read
        .u8(0) // from the cache
        .u16(section as u16)
        .u16(offset)
        .u16(len)
        .done(8)
}

pub fn dqa_enable() -> Vec<u8> {
    Buf::default().u32(DQA_CMD_QUEUE).done(4)
}

/// Gives a transmit queue to a station.
pub fn queue_config(sta: u8, queue: u8, fifo: u32) -> Vec<u8> {
    Buf::default()
        .u8(0)
        .u8(sta)
        .u8(MAX_TID_COUNT as u8)
        .u8(queue)
        .u8(1) // enable
        .u8(0) // no aggregation
        .u8(fifo as u8)
        .u8(FRAME_LIMIT as u8)
        .u16(0) // from sequence number 0
        .u16(0)
        .done(12)
}

/// A station without a peer: the auxiliary one, or the one that owns the
/// injection queue.
pub fn add_station(sta: u8, mac_ctx: u32, addr: [u8; 6], queue: u8, flags_mask: u32) -> Vec<u8> {
    Buf::default()
        .u8(0) // add
        .u8(0)
        .u16(0xffff) // no aggregation on any traffic class
        .u32(mac_ctx)
        .bytes(&addr)
        .u16(0)
        .u8(sta)
        .u8(0)
        .u16(0)
        .u32(0)
        .u32(flags_mask)
        .zeros(12)
        .u32(1 << queue)
        .done(44)
}

/// A station for a nearby device, so that the card keeps account of the
/// bundled frames it sends us. We send to it through the injection queue all
/// the same, unless `queue` is given: then frames may go to it as itself.
pub fn add_peer(sta: u8, addr: [u8; 6], queue: Option<u8>) -> Vec<u8> {
    let caps = STA_FLG_FAT_EN_MSK | STA_FLG_MIMO_EN_MSK;
    if let Some(queue) = queue {
        return add_station(sta, CTX, addr, queue, caps);
    }
    station(0, sta, addr, 0, 0xffff, caps, |b| b.u8(0).u8(0).u16(0))
}

/// Starts answering bundles on a traffic class, from sequence number `ssn`.
pub fn start_block_ack(sta: u8, tid: u8, ssn: u16) -> Vec<u8> {
    let modify = STA_MODIFY_ADD_BA_TID as u8;
    station(1, sta, [0; 6], modify, 0, 0, |b| b.u8(tid).u8(0).u16(ssn))
}

pub fn end_block_ack(sta: u8, tid: u8) -> Vec<u8> {
    let modify = STA_MODIFY_REMOVE_BA_TID as u8;
    station(1, sta, [0; 6], modify, 0, 0, |b| b.u8(0).u8(tid).u16(0))
}

fn station(
    mode: u8,
    sta: u8,
    addr: [u8; 6],
    modify: u8,
    no_aggregation: u16,
    flags_mask: u32,
    block_ack: impl FnOnce(Buf) -> Buf,
) -> Vec<u8> {
    let b = Buf::default()
        .u8(mode)
        .u8(0)
        .u16(no_aggregation)
        .u32(CTX)
        .bytes(&addr)
        .u16(0)
        .u8(sta)
        .u8(modify)
        .u16(0)
        .u32(0)
        .u32(flags_mask);
    block_ack(b).zeros(12).done(44)
}

pub fn remove_station(sta: u8) -> Vec<u8> {
    Buf::default().u8(sta).zeros(3).done(4)
}

pub fn phy_context(fw: &Firmware, id: u32, modify: bool, channel: u8) -> Vec<u8> {
    let rx = fw.rx_antennas() << PHY_RX_CHAIN_VALID_POS
        | 1 << PHY_RX_CHAIN_CNT_POS
        | 1 << PHY_RX_CHAIN_MIMO_CNT_POS;
    Buf::default()
        .u32(id)
        .u32(if modify {
            FW_CTXT_ACTION_MODIFY
        } else {
            FW_CTXT_ACTION_ADD
        })
        .u32(0) // now
        .u32(0)
        .u8(if channel <= 14 {
            PHY_BAND_24 as u8
        } else {
            PHY_BAND_5 as u8
        })
        .u8(channel)
        .u8(PHY_VHT_CHANNEL_MODE20 as u8)
        .u8(PHY_VHT_CTRL_POS_1_BELOW as u8)
        .u32(fw.tx_antennas())
        .u32(rx)
        .u32(0)
        .u32(0)
        .done(36)
}

/// How the card is told to take part. All of them hear everything on the
/// channel and acknowledge single frames; they may differ in the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// As a station that isn't associated, rather than a listener.
    pub station: bool,
    /// Say that this is 802.11n.
    pub ht: bool,
    /// Send what's to be acknowledged to a known device as to a station.
    pub through_peer: bool,
}

impl Setup {
    /// The first that worked.
    pub const PLAIN: Setup = Setup {
        station: false,
        ht: false,
        through_peer: false,
    };
}

/// Listens to everything on the channel, and answers as `mac`: the card
/// itself acknowledges frames sent to that address.
pub fn mac_context(modify: bool, mac: [u8; 6], bssid: [u8; 6], setup: Setup) -> Vec<u8> {
    let mut b = Buf::default()
        .u32(CTX)
        .u32(if modify {
            FW_CTXT_ACTION_MODIFY
        } else {
            FW_CTXT_ACTION_ADD
        })
        .u32(if setup.station {
            FW_MAC_TYPE_BSS_STA
        } else {
            FW_MAC_TYPE_LISTENER
        })
        .u32(TSF_ID_A)
        .bytes(&mac)
        .u16(0)
        .bytes(if setup.station { &bssid } else { &[0xff; 6] })
        .u16(0)
        .u32(0) // no CCK acknowledgements: AWDL is OFDM only
        .u32(0x15) // acknowledge at 6, 12 and 24 Mbit/s
        .u32(0)
        .u32(0)
        .u32(0x10) // short slots
        .u32(
            MAC_FILTER_IN_PROMISC
                | MAC_FILTER_IN_CONTROL_AND_MGMT
                | MAC_FILTER_ACCEPT_GRP
                | MAC_FILTER_IN_BEACON
                | MAC_FILTER_IN_PROBE_REQUEST
                | MAC_FILTER_IN_CRC32,
        )
        .u32(MAC_QOS_FLG_UPDATE_EDCA | if setup.ht { MAC_QOS_FLG_TGN } else { 0 });
    // By FIFO: background, best effort, video, voice, and one unused.
    for (fifo, cw_min, cw_max, aifsn, txop) in [
        (TX_FIFO_BK, 15, 1023, 7, 0),
        (TX_FIFO_BE, 15, 1023, 3, 0),
        (TX_FIFO_VI, 7, 15, 2, 94 * 32),
        (TX_FIFO_VO, 3, 7, 2, 47 * 32),
    ] {
        b = b
            .u16(cw_min)
            .u16(cw_max)
            .u8(aifsn)
            .u8(1 << fifo)
            .u16(txop);
    }
    b = b.zeros(8);
    if setup.station {
        // Not associated; beacons, if there were any, every 100 units.
        let (every, reciprocal) = (100, u32::MAX / 100);
        b = b.zeros(16);
        for v in [every, reciprocal, every, reciprocal] {
            b = b.u32(v);
        }
        return b.zeros(16).done(148);
    }
    b.zeros(48).done(148)
}

pub fn binding() -> Vec<u8> {
    let mut b = Buf::default().u32(CTX).u32(FW_CTXT_ACTION_ADD).u32(CTX);
    for _ in 1..MAX_MACS_IN_BINDING {
        b = b.u32(FW_CTXT_INVALID);
    }
    b.u32(CTX).done(24)
}

/// All of the radio's time to our one context.
pub fn time_quota() -> Vec<u8> {
    let mut b = Buf::default().u32(CTX).u32(MAX_QUOTA).u32(0);
    for _ in 1..MAX_BINDINGS {
        b = b.u32(FW_CTXT_INVALID).u32(0).u32(0);
    }
    b.done(48)
}

pub fn multicast_pass_all() -> Vec<u8> {
    Buf::default()
        .bytes(&[1, 0, 0, 1])
        .bytes(&[0xff; 6])
        .u16(0)
        .done(12)
}

/// No power saving for our context: it has to hear every slot.
pub fn mac_power() -> Vec<u8> {
    Buf::default()
        .u32(CTX)
        .u16(0)
        .u16(25) // keep-alive, in seconds; the firmware wants one
        .zeros(32)
        .done(40)
}

/// Asks the firmware to apply the regulatory rules it knows for the country
/// that access points nearby name, or, for none, the ones that hold
/// everywhere.
pub fn country(heard: Option<[u8; 2]>) -> Vec<u8> {
    let (alpha2, source) = match heard {
        Some(c) => (c, MCC_SOURCE_WIFI),
        None => (*b"ZZ", MCC_SOURCE_GET_CURRENT),
    };
    Buf::default()
        .u16(u16::from(alpha2[0]) << 8 | u16::from(alpha2[1]))
        .u8(source as u8)
        .u8(0)
        .zeros(24)
        .done(28)
}

/// A transmit command's fixed part.
pub const TX_CMD_LEN: usize = 56;

pub struct TxCmd {
    pub frame_len: u16,
    pub header_len: usize,
    pub rate: TxRate,
    pub ack: bool,
    pub management: bool,
    /// The station it's sent to, or as.
    pub station: u8,
    /// Where the command's scratch area is on the bus.
    pub scratch: u64,
}

pub fn tx(c: &TxCmd) -> Vec<u8> {
    let mut flags = TX_CMD_FLG_BT_DIS;
    let mut assist = 0;
    if c.ack {
        flags |= TX_CMD_FLG_ACK;
    }
    if !c.header_len.is_multiple_of(4) {
        flags |= TX_CMD_FLG_MH_PAD;
        assist |= TX_CMD_OFFLD_PAD;
    }
    Buf::default()
        .u16(c.frame_len)
        .u16(assist as u16)
        .u32(flags)
        .u32(0) // scratch
        .u32(rate_word(c.rate))
        .u8(c.station)
        .u8(0) // in the clear
        .u8(0)
        .u8(0)
        .zeros(16)
        .u32(0)
        .u32(TX_CMD_LIFE_TIME_INFINITE)
        .u32(c.scratch as u32)
        .u8((c.scratch >> 32) as u8)
        .u8(RTS_DFAULT_RETRY_LIMIT as u8)
        .u8(if c.management {
            MGMT_DFAULT_RETRY_LIMIT as u8
        } else {
            DEFAULT_TX_RETRY as u8
        })
        .u8(if c.management {
            MAX_TID_COUNT as u8
        } else {
            TID_NON_QOS as u8
        })
        .u16(if c.management { 2 } else { 0 })
        .u16(0)
        .done(TX_CMD_LEN)
}

fn rate_word(rate: TxRate) -> u32 {
    RATE_MCS_ANT_A_MSK
        | match rate {
            TxRate::Ofdm6 => RATE_6M_PLCP,
            TxRate::Ofdm9 => RATE_9M_PLCP,
            TxRate::Ofdm12 => RATE_12M_PLCP,
            TxRate::Ofdm18 => RATE_18M_PLCP,
            TxRate::Ofdm24 => RATE_24M_PLCP,
            TxRate::Ofdm36 => RATE_36M_PLCP,
            TxRate::Ofdm48 => RATE_48M_PLCP,
            TxRate::Ofdm54 => RATE_54M_PLCP,
            TxRate::Ht { mcs, short_gi } => {
                RATE_MCS_HT_MSK
                    | u32::from(mcs.min(7))
                    | if short_gi { RATE_MCS_SGI_MSK } else { 0 }
            }
        }
}

/// The entry telling the transmit scheduler how long a frame is.
pub fn scheduler_entry(sta: u8, len: usize, words: bool) -> u16 {
    let len = len + (TX_CRC_SIZE + TX_DELIMITER_SIZE) as usize;
    let len = if words { len.div_ceil(4) } else { len };
    u16::from(sta) << 12 | (len as u16 & 0xfff)
}

/// A transfer descriptor: up to twenty (address, length) pairs.
pub const TFD_LEN: usize = 128;

pub fn tfd(parts: &[(u64, usize)]) -> [u8; TFD_LEN] {
    let mut t = [0; TFD_LEN];
    t[3] = parts.len() as u8;
    for (i, &(addr, len)) in parts.iter().enumerate() {
        assert!(len < 0x1000 && addr < crate::dma::MAX_PHYS);
        let at = 4 + 6 * i;
        t[at..at + 4].copy_from_slice(&(addr as u32).to_le_bytes());
        let hi = (addr >> 32) as u16 | (len as u16) << 4;
        t[at + 4..at + 6].copy_from_slice(&hi.to_le_bytes());
    }
    t
}

/// One message from the card.
#[derive(Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub code: u8,
    pub flags: u8,
    pub idx: u8,
    pub qid: u8,
    pub payload: &'a [u8],
}

impl Packet<'_> {
    /// Whether it answers a command, rather than being the firmware's idea.
    pub fn is_response(&self) -> bool {
        self.qid & 0x80 == 0
    }
}

/// Splits a receive buffer into the messages in it.
pub fn packets(buf: &[u8]) -> impl Iterator<Item = Packet<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let head = buf.get(at..at + 8)?;
        let len_flags = u32::from_le_bytes(head[..4].try_into().unwrap());
        let len = (len_flags & FH_RSCSR_FRAME_SIZE_MSK) as usize;
        if len_flags == FH_RSCSR_FRAME_INVALID || (head[4], head[6], head[7]) == (0, 0, 0) && len == 0
        {
            return None;
        }
        // The length counts from the header on.
        let payload = buf.get(at + 8..at + 4 + len)?;
        at += (4 + len).next_multiple_of(FH_RSCSR_FRAME_ALIGN as usize);
        Some(Packet {
            code: head[4],
            flags: head[5],
            idx: head[6],
            qid: head[7],
            payload,
        })
    })
}

pub fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

pub fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// What the firmware says once it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alive {
    pub ok: bool,
    pub error_table: u32,
    pub scheduler_base: u32,
}

impl Alive {
    pub fn parse(p: &[u8]) -> Option<Alive> {
        // Three versions, told apart by size; what's needed only moved once.
        let (errors, scheduler) = match p.len() {
            44 | 64 => (20, 40),
            68 => (20, 40),
            _ => return None,
        };
        Some(Alive {
            ok: u32::from(u16_at(p, 0)?) == ALIVE_STATUS_OK,
            error_table: u32_at(p, errors)?,
            scheduler_base: u32_at(p, scheduler)?,
        })
    }
}

/// The strongest antenna's signal in dBm, from the message that comes before
/// a frame.
pub fn signal(phy: &[u8]) -> Option<i8> {
    let word = u32_at(phy, 24 + 4 * RX_INFO_ENERGY_ANT_ABC_IDX as usize)?;
    word.to_le_bytes()[..3]
        .iter()
        .filter(|&&e| e != 0)
        .map(|&e| (-i16::from(e)).max(-128) as i8)
        .max()
}

/// Whether a transmission was a bundle of frames (an A-MPDU), from the same
/// message.
pub fn is_bundle(phy: &[u8]) -> bool {
    u16_at(phy, 20).is_some_and(|flags| flags & 1 << 7 != 0)
}

/// When a frame came by the card's clock, and how fast, from the same message.
pub fn timing(phy: &[u8]) -> (u32, RxRate) {
    let word = |at| u32_at(phy, at).unwrap_or(0);
    let rate = word(56);
    let rate = match rate & RATE_MCS_HT_MSK {
        0 => RxRate::Other,
        _ => RxRate::Ht((rate & 0x1f) as u8),
    };
    (word(4), rate)
}

/// The 802.11 frame in a message, if it arrived whole. The card may leave
/// the checksum on; it's removed when it is there.
pub fn received_frame(p: &[u8]) -> Option<&[u8]> {
    let len = u16_at(p, 0)? as usize;
    let frame = p.get(4..4 + len)?;
    let status = u32_at(p, 4 + len)?;
    let good = RX_MPDU_RES_STATUS_CRC_OK | RX_MPDU_RES_STATUS_OVERRUN_OK;
    if status & good != good {
        return None;
    }
    let (body, fcs) = frame.split_at_checked(len.checked_sub(4)?)?;
    if crc32(body).to_le_bytes() == fcs {
        return Some(body);
    }
    Some(frame)
}

/// 802.11's (and Ethernet's) checksum.
pub fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    !bytes.iter().fold(!0, |c, &b| {
        TABLE[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fw() -> Firmware {
        Firmware::parse(crate::FIRMWARE).unwrap()
    }

    /// Offsets a C compiler gives for the reference header's structs.
    #[test]
    fn commands_have_the_reference_layout() {
        let mac = [2, 1, 2, 3, 4, 5];
        let m = mac_context(false, mac, [9; 6], Setup::PLAIN);
        assert_eq!(&m[16..22], &mac);
        assert_eq!(u32_at(&m, 8), Some(FW_MAC_TYPE_LISTENER));
        assert_eq!(u32_at(&m, 36), Some(0x15), "OFDM acknowledgement rates");
        assert_eq!(u32_at(&m, 52).unwrap() & 1, 1, "promiscuous");
        assert_eq!(u32_at(&m, 56), Some(MAC_QOS_FLG_UPDATE_EDCA));
        // Entry 1 is best effort's: AIFSN 3, FIFO bit 1.
        assert_eq!(&m[68..76], &[15, 0, 0xff, 3, 3, 2, 0, 0]);
        assert_eq!(m[100..], [0; 48]);

        let s = add_station(2, 0, [0xff; 6], 2, 7);
        assert_eq!((s[16], u32_at(&s, 24), u32_at(&s, 40)), (2, Some(7), Some(4)));

        let peer = [6, 9, 8, 7, 6, 5];
        let s = add_peer(3, peer, Some(2));
        assert_eq!((s[0], s[16], u32_at(&s, 40)), (0, 3, Some(4)));
        let s = add_peer(3, peer, None);
        assert_eq!(u32_at(&s, 40), Some(0));
        assert_eq!((s[0], &s[8..14], s[16], s[17]), (0, &peer[..], 3, 0));
        assert_eq!(u32_at(&s, 40), Some(0), "no queue of its own");
        let s = start_block_ack(3, 6, 0x123);
        assert_eq!((s[0], s[16], s[17]), (1, 3, 8));
        assert_eq!(s[28..32], [6, 0, 0x23, 0x01]);
        let s = end_block_ack(3, 6);
        assert_eq!((s[17], &s[28..32]), (16, &[0, 6, 0, 0][..]));

        let p = phy_context(&fw(), 0, true, 6);
        assert_eq!(&p[16..20], &[1, 6, 0, 0]);
        assert_eq!(u32_at(&p, 20), Some(1));
        assert_eq!(u32_at(&p, 24), Some(2 | 1 << 10 | 1 << 12));
        assert_eq!(phy_context(&fw(), 0, true, 149)[16..18], [0, 149]);

        let t = tx(&TxCmd {
            station: MONITOR_STA_ID,
            frame_len: 300,
            header_len: 26,
            rate: TxRate::Ofdm12,
            ack: true,
            management: false,
            scratch: 0x3_1234_5678,
        });
        assert_eq!(u16_at(&t, 0), Some(300));
        assert_eq!(u32_at(&t, 12), Some(0x4005));
        assert_eq!(t[16], MONITOR_STA_ID);
        assert_eq!(u32_at(&t, 40), Some(u32::MAX));
        assert_eq!((u32_at(&t, 44), t[48]), (Some(0x1234_5678), 3));
        assert_eq!((t[50], t[51]), (15, 0));
        let flags = u32_at(&t, 4).unwrap();
        assert_ne!(flags & TX_CMD_FLG_ACK, 0);
        assert_ne!(flags & TX_CMD_FLG_MH_PAD, 0);
    }

    /// Every command builds: each checks its own size.
    #[test]
    fn every_command_builds() {
        let fw = fw();
        bt_config();
        tx_antennas(&fw);
        phy_config(&fw, &fw.init);
        smart_fifo(true);
        smart_fifo(false);
        nvm_read(1, 0, 2048);
        dqa_enable();
        queue_config(1, 1, TX_FIFO_MCAST);
        binding();
        time_quota();
        multicast_pass_all();
        mac_power();
        assert_eq!(country(None)[..3], [b'Z', b'Z', 0x10]);
        assert_eq!(country(Some(*b"US"))[..3], [b'S', b'U', 5]);
        assert_eq!(remove_station(4), [4, 0, 0, 0]);
    }

    #[test]
    fn tells_when_and_how_fast() {
        let mut phy = vec![0; 68];
        phy[4..8].copy_from_slice(&123_456u32.to_le_bytes());
        phy[56..60].copy_from_slice(&(RATE_MCS_HT_MSK | 0x4007).to_le_bytes());
        assert_eq!(timing(&phy), (123_456, RxRate::Ht(7)));
        phy[56..60].copy_from_slice(&0x4005u32.to_le_bytes());
        assert_eq!(timing(&phy), (123_456, RxRate::Other));
        assert_eq!(timing(&[]), (0, RxRate::Other));
    }

    #[test]
    fn rates() {
        assert_eq!(rate_word(TxRate::Ofdm54), 0x4003);
        assert_eq!(
            rate_word(TxRate::Ht {
                mcs: 7,
                short_gi: true
            }),
            0x6107
        );
    }

    #[test]
    fn descriptors_and_scheduler_entries() {
        let t = tfd(&[(0x2_8000_0010, 16), (0x1000, 0x60)]);
        assert_eq!(t[3], 2);
        assert_eq!(t[4..10], [0x10, 0, 0, 0x80, 0x02, 0x01]);
        assert_eq!(t[10..16], [0, 0x10, 0, 0, 0, 0x06]);
        // 100 bytes and 8 of overhead are 27 words.
        assert_eq!(scheduler_entry(2, 100, true), 0x201b);
        assert_eq!(scheduler_entry(2, 100, false), 0x206c);
    }

    fn message(code: u8, idx: u8, qid: u8, payload: &[u8]) -> Vec<u8> {
        let mut m = ((payload.len() + 4) as u32).to_le_bytes().to_vec();
        m.extend([code, 0, idx, qid]);
        m.extend(payload);
        m.resize(m.len().next_multiple_of(64), 0);
        m
    }

    #[test]
    fn splits_receive_buffers() {
        let mut b = message(0xc0, 1, 0x80, &[1; 68]);
        b.extend(message(0xc1, 2, 0x80, &[2; 61]));
        b.extend(FH_RSCSR_FRAME_INVALID.to_le_bytes());
        b.resize(4096, 0xaa);
        let p: Vec<_> = packets(&b).collect();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].code, p[0].payload.len()), (0xc0, 68));
        assert_eq!((p[1].idx, p[1].payload), (2, &[2; 61][..]));
        assert!(!p[1].is_response());
        // One that claims to run past the buffer ends it.
        let mut bad = message(1, 0, 0, &[0; 8]);
        bad[0..4].copy_from_slice(&5000u32.to_le_bytes());
        assert_eq!(packets(&bad).count(), 0);
        assert_eq!(packets(&[0; 4096]).count(), 0);
        assert_eq!(packets(&[]).count(), 0);
    }

    #[test]
    fn unwraps_frames() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let body = [7u8; 40];
        let wrap = |frame: &[u8], status: u32| {
            let mut p = (frame.len() as u16).to_le_bytes().to_vec();
            p.extend([0, 0]);
            p.extend(frame);
            p.extend(status.to_le_bytes());
            p
        };
        let mut with_fcs = body.to_vec();
        with_fcs.extend(crc32(&body).to_le_bytes());
        assert_eq!(received_frame(&wrap(&with_fcs, 3)), Some(&body[..]));
        assert_eq!(received_frame(&wrap(&body, 3)), Some(&body[..]));
        assert_eq!(received_frame(&wrap(&with_fcs, 2)), None, "bad checksum");
        assert_eq!(received_frame(&wrap(&with_fcs, 1)), None, "overrun");
        assert_eq!(received_frame(&[200, 0, 0, 0, 1]), None);
        assert_eq!(received_frame(&[]), None);
    }

    #[test]
    fn reads_signal_and_alive() {
        let mut phy = [0; 68];
        assert_eq!(signal(&phy), None);
        phy[28] = 55;
        phy[29] = 70;
        assert_eq!(signal(&phy), Some(-55));
        assert_eq!(signal(&phy[..20]), None);

        let mut a = [0; 68];
        a[..2].copy_from_slice(&0xcafe_u16.to_le_bytes());
        a[20..24].copy_from_slice(&0x80_1234_u32.to_le_bytes());
        a[40..44].copy_from_slice(&0x80_abcd_u32.to_le_bytes());
        assert_eq!(
            Alive::parse(&a),
            Some(Alive {
                ok: true,
                error_table: 0x80_1234,
                scheduler_base: 0x80_abcd
            })
        );
        assert_eq!(Alive::parse(&a[..30]), None);
    }
}
