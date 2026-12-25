//! A user-mode radio for the Intel Dual Band Wireless-AC 3168.
//!
//! Windows' own driver can't send the raw frames AirDrop's radio link needs,
//! so this crate runs the card itself: it loads Intel's firmware, calibrates
//! the radio, tunes to one channel, hands over every frame it hears and sends
//! the ones it's given.
//!
//! [`Device`] is plain logic over two traits, so it can be tested without a
//! card: [`Mmio`] reaches the card's registers and [`DmaAllocator`] provides
//! memory both the card and we can see. [`win`] implements both on Windows.

mod device;
mod dma;
mod firmware;
mod mmio;
mod phydb;
pub mod regs;
mod wire;
#[cfg(windows)]
pub mod win;

pub use device::{Device, Error, Nvm, Received, RxRate, Stats, TxFrame, TxRate};
pub use dma::{Dma, DmaAllocator};
pub use firmware::{Firmware, Image, Section};
pub use mmio::{Mmio, Op, OpKind};
pub use wire::Setup;

/// Intel's firmware for the 3168, version 29 (see `firmware/`).
pub const FIRMWARE: &[u8] = include_bytes!("../firmware/iwlwifi-3168-29.ucode");

/// The PCI IDs this crate drives.
pub const PCI_VENDOR: u16 = 0x8086;
pub const PCI_DEVICE: u16 = 0x24fb;
