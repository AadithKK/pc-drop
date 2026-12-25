//! The radio's calibration: measured by the firmware's INIT image, kept here,
//! and handed to its runtime image.

use std::collections::BTreeMap;

use crate::regs::*;

#[derive(Default)]
pub struct PhyDb {
    /// By type and channel group, so in the order the firmware wants them.
    sections: BTreeMap<(u16, u16), Vec<u8>>,
}

impl PhyDb {
    /// Takes one calibration result: a type, a length and the data.
    pub fn store(&mut self, notif: &[u8]) -> Result<(), &'static str> {
        let (Some(kind), Some(len)) = (u16_at(notif, 0), u16_at(notif, 2)) else {
            return Err("cut short");
        };
        let data = notif.get(4..4 + len as usize).ok_or("cut short")?;
        let group = match u32::from(kind) {
            PHY_DB_CFG | PHY_DB_CALIB_NCH => 0,
            PHY_DB_CALIB_CHG_PAPD | PHY_DB_CALIB_CHG_TXP => u16_at(data, 0).ok_or("cut short")?,
            _ => return Err("of an unknown type"),
        };
        self.sections.insert((kind, group), data.to_vec());
        Ok(())
    }

    /// Whether both parts the radio can't run without have arrived.
    pub fn is_complete(&self) -> bool {
        [PHY_DB_CFG, PHY_DB_CALIB_NCH]
            .iter()
            .all(|&k| self.sections.contains_key(&(k as u16, 0)))
    }

    /// The commands that replay it: configuration, common calibration, then
    /// each channel group's.
    pub fn commands(&self) -> Vec<Vec<u8>> {
        self.sections
            .iter()
            .filter(|(_, data)| !data.is_empty())
            .map(|((kind, _), data)| {
                let mut c = Vec::with_capacity(4 + data.len());
                c.extend(kind.to_le_bytes());
                c.extend((data.len() as u16).to_le_bytes());
                c.extend(data);
                c
            })
            .collect()
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notif(kind: u32, data: &[u8]) -> Vec<u8> {
        let mut n = (kind as u16).to_le_bytes().to_vec();
        n.extend((data.len() as u16).to_le_bytes());
        n.extend(data);
        n
    }

    #[test]
    fn replays_in_order_and_keeps_the_latest() {
        let mut db = PhyDb::default();
        db.store(&notif(PHY_DB_CALIB_CHG_TXP, &[1, 0, 9])).unwrap();
        db.store(&notif(PHY_DB_CALIB_CHG_PAPD, &[2, 0, 7])).unwrap();
        db.store(&notif(PHY_DB_CALIB_CHG_PAPD, &[0, 0, 6])).unwrap();
        db.store(&notif(PHY_DB_CALIB_NCH, &[5])).unwrap();
        assert!(!db.is_complete());
        db.store(&notif(PHY_DB_CFG, &[1])).unwrap();
        db.store(&notif(PHY_DB_CFG, &[4])).unwrap();
        assert!(db.is_complete());
        assert_eq!(
            db.commands(),
            [
                notif(PHY_DB_CFG, &[4]),
                notif(PHY_DB_CALIB_NCH, &[5]),
                notif(PHY_DB_CALIB_CHG_PAPD, &[0, 0, 6]),
                notif(PHY_DB_CALIB_CHG_PAPD, &[2, 0, 7]),
                notif(PHY_DB_CALIB_CHG_TXP, &[1, 0, 9]),
            ]
        );
    }

    #[test]
    fn refuses_nonsense() {
        let mut db = PhyDb::default();
        assert!(db.store(&[]).is_err());
        assert!(db.store(&[1, 0, 9, 0, 1]).is_err());
        assert!(db.store(&notif(9, &[1, 2])).is_err());
        assert!(db.store(&notif(PHY_DB_CALIB_CHG_TXP, &[1])).is_err());
    }
}
