//! PC Drop: receive AirDrop from iPhones and Macs on Windows.
//!
//! AirDrop runs over AWDL, Apple's own link between nearby devices, which
//! needs a Wi-Fi card to itself. So there are two programs:
//!
//! - `pcdrop-service` runs as a Windows service. It drives the Wi-Fi card
//!   ([`radio`]), joins the AWDL link and gives Windows a network adapter on
//!   it ([`tunnel`]). It never sees a file.
//! - `pcdrop` runs as the user, in the notification area. It announces the PC
//!   on that adapter, takes what the user's own devices send, asks about the
//!   rest, and saves files ([`receive`], [`trust`], [`ui`]).
//!
//! The second learns from the first how the radio is doing over a pipe
//! ([`status`]).

#![cfg(windows)]

pub mod bundle;
pub mod files;
pub mod filter;
pub mod home;
pub mod link;
pub mod log;
pub mod offer;
pub mod radio;
pub mod receive;
pub mod setup;
pub mod status;
pub mod trace;
pub mod trust;
pub mod tunnel;
pub mod ui;

/// The port AirDrop is received on. The firewall rule and [`filter`] let in
/// nothing else.
pub const AIRDROP_PORT: u16 = 8771;

/// How host names on the link start, which [`filter`] knows them by.
pub const HOST_PREFIX: &str = "pcdrop-";

pub(crate) fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}

pub(crate) fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(std::io::Error::other)?;
    Ok(b)
}

/// Chooses the cryptography TLS uses. Every program and test does this once.
pub fn install_crypto() {
    // Deprecated for having no post-quantum key exchange, which AirDrop
    // doesn't offer either.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
