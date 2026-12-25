//! Which phones and Macs are the user's own, so they needn't ask.
//!
//! A name proves nothing: anyone nearby can call their phone the same. Two
//! things a sender shows are harder to come by:
//!
//! - The key of its TLS certificate. The handshake proves that it holds it.
//! - Its "sender record": the Apple account it's signed in to, signed by
//!   Apple. Whoever received one can show it again, so it proves less. Once a
//!   device was recognised by its key, only the key will do.
//!
//! No list of Apple's certificates is needed: the user says once that a
//! device is theirs, and from then on the same key, or the same account
//! signed by the same authority, is the same device.

use std::path::Path;
use std::ptr::{null, null_mut};

use owly_airdrop::proto::plist::{self, Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_STORE_PROV_MSG, CERT_STORE_SIGNATURE_FLAG, CMSG_CONTENT_PARAM,
    CertCloseStore, CertCreateCertificateContext, CertFreeCertificateContext,
    CertGetIssuerCertificateFromStore, CertOpenStore, CryptMsgClose, CryptMsgGetAndVerifySigner,
    CryptMsgGetParam, CryptMsgOpenToDecode, CryptMsgUpdate, PKCS_7_ASN_ENCODING,
    X509_ASN_ENCODING,
};

const ENCODING: u32 = PKCS_7_ASN_ENCODING | X509_ASN_ENCODING;
/// An iPhone's record is about 4 KB.
const RECORD_MAX: usize = 64 << 10;

/// Who a record says its sender is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The key of the authority that vouches for it.
    pub authority: String,
    pub account: String,
}

/// What a sender showed of itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proof {
    pub key: Option<String>,
    pub record: Option<Record>,
}

impl Proof {
    pub fn of(certificate: Option<&[u8]>, record: Option<&[u8]>) -> Proof {
        Proof {
            key: certificate.and_then(certificate_key),
            record: record.and_then(read_record),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_none() && self.record.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub key: Option<String>,
    pub record: Option<Record>,
    /// It came back with the same key, so that's what it is known by.
    #[serde(default)]
    pub keeps_key: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    Yes,
    /// It has the name of one of the user's devices, and nothing to prove it.
    NameOnly,
    No,
}

/// The user's own devices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trusted {
    devices: Vec<Device>,
}

impl Trusted {
    const FILE: &str = "my-devices.json";

    pub fn load(dir: &Path) -> Trusted {
        std::fs::read(dir.join(Trusted::FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        let text = serde_json::to_vec_pretty(self).expect("plain values");
        if let Err(e) = std::fs::write(dir.join(Trusted::FILE), text) {
            tracing::warn!("couldn't keep the list of devices: {e}");
        }
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    /// Whether a sender is one of them. The second is true if there's
    /// something new to save.
    pub fn knows(&mut self, name: &str, proof: &Proof) -> (Known, bool) {
        for d in &mut self.devices {
            if proof.key.is_some() && d.key == proof.key {
                let new = !d.keeps_key;
                d.keeps_key = true;
                tracing::info!("one of the user's devices, by its key");
                return (Known::Yes, new);
            }
        }
        let by_record = |d: &Device| !d.keeps_key && d.record.is_some() && d.record == proof.record;
        if self.devices.iter().any(by_record) {
            tracing::info!("one of the user's devices, by its Apple account");
            return (Known::Yes, false);
        }
        let same_name = self.devices.iter().any(|d| d.name == name);
        (if same_name { Known::NameOnly } else { Known::No }, false)
    }

    pub fn add(&mut self, name: &str, proof: &Proof) {
        if proof.is_empty() {
            return;
        }
        self.devices.retain(|d| d.name != name);
        self.devices.push(Device {
            name: name.into(),
            key: proof.key.clone(),
            record: proof.record.clone(),
            keeps_key: false,
        });
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// # Safety
/// `c` must be a certificate.
unsafe fn key_of(c: *const CERT_CONTEXT) -> String {
    // SAFETY: Windows parsed it, so what it points to is there.
    let key = unsafe {
        let k = &(*(*c).pCertInfo).SubjectPublicKeyInfo.PublicKey;
        std::slice::from_raw_parts(k.pbData, k.cbData as usize)
    };
    hex(&Sha256::digest(key))
}

fn certificate_key(der: &[u8]) -> Option<String> {
    // SAFETY: a buffer with its length, and a context freed after its use.
    unsafe {
        let c = CertCreateCertificateContext(X509_ASN_ENCODING, der.as_ptr(), der.len() as u32);
        if c.is_null() {
            return None;
        }
        let key = key_of(c);
        CertFreeCertificateContext(c);
        Some(key)
    }
}

/// Checks a record's signature and reads whose it is.
fn read_record(data: &[u8]) -> Option<Record> {
    if data.len() > RECORD_MAX {
        return None;
    }
    let Some((content, authority)) = open_signed(data) else {
        tracing::info!("the sender's record isn't signed in a way PC Drop knows");
        return None;
    };
    let account = account(&content)?;
    Some(Record { authority, account })
}

/// What a signed message (CMS) says, and the key of who vouches for the
/// signer: the authority that comes with the message, or the signer itself.
fn open_signed(data: &[u8]) -> Option<(Vec<u8>, String)> {
    // SAFETY: buffers with their lengths. Everything opened is closed.
    unsafe {
        let message = CryptMsgOpenToDecode(ENCODING, 0, 0, 0, null(), null());
        if message.is_null() {
            return None;
        }
        let result = (|| {
            if CryptMsgUpdate(message, data.as_ptr(), data.len() as u32, 1) == 0 {
                return None;
            }
            let mut signer = null_mut();
            let ok = CryptMsgGetAndVerifySigner(message, 0, null(), 0, &mut signer, null_mut());
            if ok == 0 || signer.is_null() {
                return None;
            }
            let store = CertOpenStore(CERT_STORE_PROV_MSG, ENCODING, 0, 0, message);
            let mut flags = CERT_STORE_SIGNATURE_FLAG;
            let issuer = CertGetIssuerCertificateFromStore(store, signer, null(), &mut flags);
            // The flag stays if the signature is wrong.
            let authority = match issuer.is_null() || flags != 0 {
                true => key_of(signer),
                false => key_of(issuer),
            };
            if !issuer.is_null() {
                CertFreeCertificateContext(issuer);
            }
            CertCloseStore(store, 0);
            CertFreeCertificateContext(signer);

            let mut size = 0;
            if CryptMsgGetParam(message, CMSG_CONTENT_PARAM, 0, null_mut(), &mut size) == 0 {
                return None;
            }
            let mut content = vec![0u8; size as usize];
            let to = content.as_mut_ptr().cast();
            if CryptMsgGetParam(message, CMSG_CONTENT_PARAM, 0, to, &mut size) == 0 {
                return None;
            }
            content.truncate(size as usize);
            Some((content, authority))
        })();
        CryptMsgClose(message);
        result
    }
}

/// The account in a record's property list: Apple's number for it or, without
/// one, its mail addresses and phone numbers, which come hashed. Kept hashed.
fn account(content: &[u8]) -> Option<String> {
    const NUMBERS: [&str; 2] = ["altDsID", "encDsID"];
    const LISTS: [&str; 2] = ["ValidatedEmailHashes", "ValidatedPhoneHashes"];
    let found = if let Ok(Value::Dict(d)) = plist::from_bytes(content, &plist::Limits::default()) {
        let names: Vec<_> = d.keys().map(String::as_str).collect();
        tracing::info!("the sender's record has {}", names.join(", ").escape_debug());
        let number = NUMBERS.iter().find_map(|n| {
            let (_, v) = d.iter().find(|(k, _)| k.eq_ignore_ascii_case(n))?;
            match v {
                Value::String(s) if !s.is_empty() => Some(format!("{n} {s}")),
                Value::Data(b) if !b.is_empty() => Some(format!("{n} {}", hex(b))),
                Value::Integer(i) => Some(format!("{n} {i}")),
                _ => None,
            }
        });
        number.or_else(|| {
            let mut all: Vec<String> = LISTS
                .iter()
                .filter_map(|l| d.get(*l)?.as_array())
                .flatten()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Data(b) => Some(hex(b)),
                    _ => None,
                })
                .collect();
            all.sort();
            (!all.is_empty()).then(|| all.join(" "))
        })
    } else {
        let text = std::str::from_utf8(content).ok()?;
        tracing::info!("the sender's record is text, {} long", text.len());
        let number = NUMBERS.iter().find_map(|n| Some(format!("{n} {}", xml_after(text, n)?)));
        number.or_else(|| {
            let mut all: Vec<&str> = LISTS.iter().filter_map(|l| xml_list(text, l)).flatten().collect();
            all.sort_unstable();
            (!all.is_empty()).then(|| all.join(" "))
        })
    };
    if found.is_none() {
        tracing::info!("the sender's record doesn't name an account");
    }
    found.map(|f| hex(&Sha256::digest(f)))
}

/// What comes after `name` in a property list written as text.
fn xml_value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("<key>{}</key>", name.to_ascii_lowercase());
    // Lower case is as long as the original in ASCII.
    let at = text.to_ascii_lowercase().find(&key)? + key.len();
    Some(text[at..].trim_start())
}

fn xml_after<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = xml_value(text, name)?.strip_prefix("<string>")?;
    let value = rest[..rest.find('<')?].trim();
    (!value.is_empty()).then_some(value)
}

fn xml_list<'a>(text: &'a str, name: &str) -> Option<Vec<&'a str>> {
    let rest = xml_value(text, name)?.strip_prefix("<array>")?;
    let list = &rest[..rest.find("</array>")?];
    let items = list.split("<string>").skip(1);
    Some(items.filter_map(|i| Some(i[..i.find('<')?].trim())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made by tests/trust/make.sh.
    const MINE: &[u8] = include_bytes!("../tests/trust/mine.der");
    const RENEWED: &[u8] = include_bytes!("../tests/trust/renewed.der");
    const FORGED: &[u8] = include_bytes!("../tests/trust/forged.der");
    const OTHER: &[u8] = include_bytes!("../tests/trust/other.der");
    const HASHES: &[u8] = include_bytes!("../tests/trust/hashes.der");
    const KEY: &[u8] = include_bytes!("../tests/trust/phone.der");
    const OTHER_KEY: &[u8] = include_bytes!("../tests/trust/stranger.der");

    fn knows(t: &mut Trusted, cert: Option<&[u8]>, record: Option<&[u8]>) -> Known {
        t.knows("My iPhone", &Proof::of(cert, record)).0
    }

    #[test]
    fn knows_a_device_by_its_account() {
        let mut t = Trusted::default();
        assert_eq!(knows(&mut t, None, Some(MINE)), Known::No);
        t.add("My iPhone", &Proof::of(None, Some(MINE)));
        assert_eq!(knows(&mut t, None, Some(MINE)), Known::Yes);
        // Signed again later, by another certificate of the same authority.
        assert_ne!(MINE, RENEWED);
        assert_eq!(knows(&mut t, None, Some(RENEWED)), Known::Yes);
        // The same account, but signed by someone else.
        assert_eq!(knows(&mut t, None, Some(FORGED)), Known::NameOnly);
        // Another account, signed by the same authority.
        assert_eq!(knows(&mut t, None, Some(OTHER)), Known::NameOnly);
        assert_eq!(knows(&mut t, None, None), Known::NameOnly);
        assert_eq!(t.knows("Someone", &Proof::default()).0, Known::No);
    }

    #[test]
    fn changed_records_are_worthless() {
        assert!(read_record(MINE).is_some());
        for at in (0..MINE.len()).step_by(7) {
            let mut bad = MINE.to_vec();
            bad[at] ^= 1;
            // Either refused, or a change outside what is signed.
            if let Some(r) = read_record(&bad) {
                assert_eq!(r.account, read_record(MINE).unwrap().account, "at {at}");
            }
        }
        for cut in [0, 1, 40, MINE.len() - 1] {
            assert_eq!(read_record(&MINE[..cut]), None);
        }
    }

    #[test]
    fn a_kept_key_is_what_counts() {
        let mut t = Trusted::default();
        t.add("My iPhone", &Proof::of(Some(KEY), Some(MINE)));
        // Not seen a second time yet: some devices change theirs.
        assert_eq!(knows(&mut t, Some(OTHER_KEY), Some(MINE)), Known::Yes);
        assert_eq!(t.knows("x", &Proof::of(Some(KEY), None)), (Known::Yes, true));
        assert_eq!(t.knows("x", &Proof::of(Some(KEY), None)), (Known::Yes, false));
        // Now someone showing a record they once got isn't enough.
        assert_eq!(knows(&mut t, Some(OTHER_KEY), Some(MINE)), Known::NameOnly);
        assert_eq!(knows(&mut t, None, Some(MINE)), Known::NameOnly);
    }

    #[test]
    fn reads_both_kinds_of_list() {
        let xml = read_record(HASHES).expect("hashes in text");
        assert_eq!(xml.account.len(), 64);
        let d = |k: &str, v: Value| plist::to_bytes(&Value::Dict([(k.to_string(), v)].into()));
        let a = account(&d("altDsID", "000123-05".to_string().into()));
        assert!(a.is_some());
        assert_ne!(a, account(&d("altDsID", "000124-05".to_string().into())));
        assert_eq!(account(&d("Version", Value::Integer(2))), None);
        assert_eq!(account(b"nonsense"), None);
    }

    #[test]
    fn the_list_lasts() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Trusted::load(dir.path());
        assert!(t.is_empty());
        t.add("nobody", &Proof::default());
        assert!(t.is_empty(), "nothing to know it by");
        t.add("My iPhone", &Proof::of(Some(KEY), Some(MINE)));
        t.save(dir.path());
        assert_eq!(Trusted::load(dir.path()), t);
    }
}
