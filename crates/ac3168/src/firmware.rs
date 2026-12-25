//! The firmware file: a header, then a list of typed records.

use crate::regs::*;

const MAGIC: u32 = 0x0a4c_5749;
/// Ends the part of an image meant for the first processor.
const CPU1_CPU2_SEPARATOR: u32 = 0xffff_cccc;
const PAGING_SEPARATOR: u32 = 0xaaaa_bbbb;

mod tlv {
    pub const FLAGS: u32 = 18;
    pub const SEC_RT: u32 = 19;
    pub const SEC_INIT: u32 = 20;
    pub const DEF_CALIB: u32 = 22;
    pub const PHY_SKU: u32 = 23;
    pub const API_CHANGES_SET: u32 = 29;
    pub const ENABLED_CAPABILITIES: u32 = 30;
    pub const PAGING: u32 = 32;
}

/// One stretch of the card's memory to fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub addr: u32,
    pub data: Vec<u8>,
}

/// One of the firmware's two programs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Image {
    pub sections: Vec<Section>,
    /// Which calibrations run as part of the flow, and on which events.
    pub calib_flow: u32,
    pub calib_event: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Firmware {
    pub name: String,
    /// Reads the card's own data and calibrates the radio.
    pub init: Image,
    /// Runs the radio.
    pub runtime: Image,
    pub phy_config: u32,
    pub flags: u32,
    api: [u32; 4],
    capa: [u32; 4],
}

impl Firmware {
    pub fn parse(file: &[u8]) -> Result<Firmware, String> {
        let mut r = Reader(file);
        let short = || "the firmware file is cut short".to_string();
        if r.u32() != Some(0) || r.u32() != Some(MAGIC) {
            return Err("this isn't an Intel Wi-Fi firmware file".into());
        }
        let name = r.take(64).ok_or_else(short)?;
        let mut fw = Firmware {
            name: String::from_utf8_lossy(name.split(|&b| b == 0).next().unwrap_or_default())
                .into_owned(),
            ..Firmware::default()
        };
        // Version, build and a field nothing uses.
        r.take(16).ok_or_else(short)?;
        while !r.0.is_empty() {
            let (kind, len) = (r.u32().ok_or_else(short)?, r.u32().ok_or_else(short)?);
            let data = r.take(len as usize).ok_or_else(short)?;
            // Records are padded to four bytes; the last may not be.
            let pad = (len as usize).next_multiple_of(4) - len as usize;
            r.0 = r.0.get(pad..).unwrap_or_default();
            fw.record(kind, data)
                .ok_or_else(|| format!("the firmware's record {kind} is malformed"))?;
        }
        for image in [&mut fw.init, &mut fw.runtime] {
            // The 3168 has one processor: what follows a separator is for a
            // second one.
            if let Some(end) = image
                .sections
                .iter()
                .position(|s| matches!(s.addr, CPU1_CPU2_SEPARATOR | PAGING_SEPARATOR))
            {
                image.sections.truncate(end);
            }
            if image.sections.is_empty() {
                return Err("the firmware lacks one of its two programs".into());
            }
        }
        if fw.phy_config == 0 {
            return Err("the firmware lacks its radio configuration".into());
        }
        Ok(fw)
    }

    fn record(&mut self, kind: u32, data: &[u8]) -> Option<()> {
        let mut r = Reader(data);
        match kind {
            tlv::SEC_RT | tlv::SEC_INIT => {
                let addr = r.u32()?;
                let image = if kind == tlv::SEC_RT {
                    &mut self.runtime
                } else {
                    &mut self.init
                };
                image.sections.push(Section {
                    addr,
                    data: r.0.to_vec(),
                });
            }
            tlv::DEF_CALIB => {
                let image = match r.u32()? {
                    0 => &mut self.runtime,
                    1 => &mut self.init,
                    // Wake-on-LAN's, which isn't used.
                    _ => return Some(()),
                };
                image.calib_flow = r.u32()?;
                image.calib_event = r.u32()?;
            }
            tlv::PHY_SKU => self.phy_config = r.u32()?,
            tlv::FLAGS => self.flags = r.u32()?,
            tlv::API_CHANGES_SET | tlv::ENABLED_CAPABILITIES => {
                let (word, bits) = (r.u32()? as usize, r.u32()?);
                let set = if kind == tlv::API_CHANGES_SET {
                    &mut self.api
                } else {
                    &mut self.capa
                };
                // Later firmware may define more than this knows of.
                if let Some(w) = set.get_mut(word) {
                    *w |= bits;
                }
            }
            tlv::PAGING if r.u32()? != 0 => return None,
            _ => {}
        }
        Some(())
    }

    pub fn has_api(&self, bit: u32) -> bool {
        has(&self.api, bit)
    }

    pub fn has_capa(&self, bit: u32) -> bool {
        has(&self.capa, bit)
    }

    /// The antennas it may send on, as a mask.
    pub fn tx_antennas(&self) -> u32 {
        (self.phy_config & FW_PHY_CFG_TX_CHAIN) >> FW_PHY_CFG_TX_CHAIN_POS
    }

    pub fn rx_antennas(&self) -> u32 {
        (self.phy_config & FW_PHY_CFG_RX_CHAIN) >> FW_PHY_CFG_RX_CHAIN_POS
    }

    /// Whether the transmit scheduler counts words rather than bytes.
    pub fn counts_words(&self) -> bool {
        self.flags & (1 << 4) != 0
    }
}

fn has(set: &[u32; 4], bit: u32) -> bool {
    set.get(bit as usize / 32)
        .is_some_and(|w| w & (1 << (bit % 32)) != 0)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against an independent parser's reading of the same file.
    #[test]
    fn reads_the_3168_firmware() {
        let fw = Firmware::parse(crate::FIRMWARE).unwrap();
        let layout = |i: &Image| -> Vec<(u32, usize)> {
            i.sections.iter().map(|s| (s.addr, s.data.len())).collect()
        };
        assert_eq!(
            layout(&fw.runtime),
            [(0x80_0000, 98304), (0, 196_608), (0x4_0000, 69268)]
        );
        assert_eq!(
            layout(&fw.init),
            [(0x80_0000, 98304), (0, 196_608), (0x4_0000, 27988)]
        );
        assert_eq!(fw.phy_config, 0x0011_0018);
        assert_eq!((fw.tx_antennas(), fw.rx_antennas()), (1, 1));
        assert_eq!(
            (fw.runtime.calib_flow, fw.runtime.calib_event),
            (0x008c_15fb, 0x0000_9133)
        );
        assert_eq!((fw.init.calib_flow, fw.init.calib_event), (0x008c_15fb, 0));
        assert!(fw.counts_words());
        assert!(fw.has_capa(UCODE_TLV_CAPA_DQA_SUPPORT));
        assert!(fw.has_capa(UCODE_TLV_CAPA_LAR_SUPPORT));
        assert!(fw.has_capa(UCODE_TLV_CAPA_LAR_SUPPORT_V3));
        assert!(fw.has_capa(UCODE_TLV_CAPA_CT_KILL_BY_FW));
        assert!(!fw.has_api(UCODE_TLV_API_STA_TYPE));
        assert!(!fw.has_api(UCODE_TLV_API_QUOTA_LOW_LATENCY));
    }

    #[test]
    fn refuses_damaged_files() {
        assert!(Firmware::parse(&[]).is_err());
        assert!(Firmware::parse(&[0; 200]).is_err());
        // Cut anywhere, it's either refused or whole images short.
        for cut in [4, 70, 100, 5000, crate::FIRMWARE.len() / 2] {
            assert!(Firmware::parse(&crate::FIRMWARE[..cut]).is_err(), "{cut}");
        }
    }
}
