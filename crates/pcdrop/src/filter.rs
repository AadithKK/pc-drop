//! What may cross the AWDL link.
//!
//! Anyone nearby can join it, so the PC's other services (file sharing,
//! remote desktop) mustn't answer there, whatever the firewall says, and what
//! Windows asks its networks about by itself mustn't go out for strangers to
//! hear. Only AirDrop passes.

use crate::{AIRDROP_PORT, HOST_PREFIX};

const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMPV6: u8 = 58;
const MDNS: u16 = 5353;

/// Echo request and reply, neighbour solicitation and advertisement.
const ICMP_TYPES: [u8; 4] = [128, 129, 135, 136];

/// Splits an IPv6 packet into its protocol and payload. Extension headers
/// come up as a protocol nothing below lets through.
fn split(packet: &[u8]) -> Option<(u8, &[u8])> {
    let payload = packet.get(40..)?;
    (packet[0] >> 4 == 6).then_some((packet[6], payload))
}

fn ports(payload: &[u8]) -> Option<(u16, u16)> {
    let p = payload.get(..4)?;
    Some((
        u16::from_be_bytes([p[0], p[1]]),
        u16::from_be_bytes([p[2], p[3]]),
    ))
}

/// Whether a packet from a peer goes to Windows.
pub fn lets_in(packet: &[u8]) -> bool {
    let Some((protocol, payload)) = split(packet) else {
        return false;
    };
    match protocol {
        ICMPV6 => payload.first().is_some_and(|t| ICMP_TYPES.contains(t)),
        TCP => ports(payload).is_some_and(|(_, to)| to == AIRDROP_PORT),
        UDP => ports(payload).is_some_and(|(_, to)| to == MDNS),
        _ => false,
    }
}

/// Whether a packet from Windows goes out to peers.
pub fn lets_out(packet: &[u8]) -> bool {
    let Some((protocol, payload)) = split(packet) else {
        return false;
    };
    match protocol {
        ICMPV6 => payload.first().is_some_and(|t| ICMP_TYPES.contains(t)),
        TCP => ports(payload).is_some_and(|(from, _)| from == AIRDROP_PORT),
        // Windows' own responder uses this port too; ours names AirDrop or
        // our host.
        UDP => {
            ports(payload).is_some_and(|(from, _)| from == MDNS)
                && (contains(payload, b"_airdrop") || contains(payload, HOST_PREFIX.as_bytes()))
        }
        _ => false,
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(protocol: u8, from: u16, to: u16, body: &[u8]) -> Vec<u8> {
        let mut p = vec![0; 40];
        p[0] = 0x60;
        p[6] = protocol;
        p.extend(from.to_be_bytes());
        p.extend(to.to_be_bytes());
        p.extend([0; 4]);
        p.extend(body);
        p
    }

    #[test]
    fn only_airdrop_comes_in() {
        assert!(lets_in(&packet(TCP, 50000, 8771, b"")));
        assert!(lets_in(&packet(UDP, 5353, 5353, b"")));
        for port in [22, 135, 139, 445, 3389, 5357, 5985] {
            assert!(!lets_in(&packet(TCP, 50000, port, b"")), "{port}");
            // Not even by coming from AirDrop's port.
            assert!(!lets_in(&packet(TCP, 8771, port, b"")), "{port}");
        }
        assert!(!lets_in(&packet(UDP, 5353, 5355, b"")));
        // A fragment or routing header hides what's behind it.
        assert!(!lets_in(&packet(44, 50000, 8771, b"")));
        assert!(!lets_in(&[0x60; 39]));
        let mut v4 = packet(TCP, 50000, 8771, b"");
        v4[0] = 0x45;
        assert!(!lets_in(&v4));
    }

    #[test]
    fn windows_chatter_stays_in() {
        assert!(lets_out(&packet(TCP, 8771, 50000, b"")));
        assert!(lets_out(&packet(UDP, 5353, 5353, b"\x08_airdrop\x04_tcp")));
        assert!(lets_out(&packet(UDP, 5353, 5353, b"\x0apcdrop-1a2\x05local")));
        assert!(!lets_out(&packet(UDP, 5353, 5353, b"\x07printer\x05local")));
        assert!(!lets_out(&packet(UDP, 60000, 5355, b"\x04wpad")));
        assert!(!lets_out(&packet(UDP, 60000, 1900, b"M-SEARCH")));
        assert!(!lets_out(&packet(TCP, 60000, 445, b"")));
        let mut ping = packet(ICMPV6, 0, 0, b"");
        ping[40] = 128;
        assert!(lets_out(&ping) && lets_in(&ping));
        ping[40] = 134; // a router advertisement
        assert!(!lets_in(&ping));
        ping[40] = 143; // which groups Windows listens to
        assert!(!lets_out(&ping));
    }
}
