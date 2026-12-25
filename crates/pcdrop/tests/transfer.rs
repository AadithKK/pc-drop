//! What the interface hears about a transfer: how far it is, and always how
//! it ended.

use std::net::{Ipv6Addr, SocketAddrV6};
use std::path::Path;
use std::time::Duration;

use owly_airdrop::driver::receiver::{Options, Receiver, ReceiverEvent, Request};
use owly_airdrop::driver::sender::{Payload, Sender};
use owly_airdrop::driver::tls::Identity;
use owly_airdrop::proto::{receiver, sender};
use tokio::sync::mpsc;

mod slow;
use slow::Slow;

const SIZE: usize = 3_000_000;

struct Set {
    dir: tempfile::TempDir,
    slow: Slow,
    events: mpsc::Receiver<ReceiverEvent>,
}

impl Set {
    async fn new() -> Set {
        pcdrop::install_crypto();
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_generate(&dir.path().join("data")).unwrap();
        let mut options = Options::new(receiver::Config::new("PC"), dir.path().join("inbox"));
        options.idle_timeout = Duration::from_secs(5);
        let addr = SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0);
        let (r, events) = Receiver::bind(addr, &identity, options).await.unwrap();
        let slow = Slow::new(r.local_addr().unwrap(), SIZE).await;
        tokio::spawn(r.run());
        // Nothing that can be squeezed.
        let mut x = 1u32;
        let noise: Vec<u8> = (0..SIZE)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        std::fs::write(dir.path().join("photo.jpeg"), noise).unwrap();
        Set { dir, slow, events }
    }

    fn send(&self) -> tokio::task::JoinHandle<String> {
        let payload = Payload::Files(vec![self.dir.path().join("photo.jpeg")]);
        let addr = self.slow.addr;
        tokio::spawn(async move {
            let s = Sender::new(sender::Config::new("Phone", "0123456789ab")).unwrap();
            format!("{:?}", s.send(addr, &payload, 0x89, None).await)
        })
    }

    async fn next(&mut self) -> ReceiverEvent {
        tokio::time::timeout(Duration::from_secs(10), self.events.recv())
            .await
            .expect("an event in time")
            .expect("the receiver runs")
    }

    async fn request(&mut self) -> Request {
        loop {
            if let ReceiverEvent::Request(r) = self.next().await {
                return r;
            }
        }
    }

    /// Nothing is left of a transfer that broke off.
    async fn assert_clean(&self) {
        let inbox = self.dir.path().join("inbox");
        for _ in 0..50 {
            if is_empty(&inbox) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("something was left behind");
    }
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).map_or(true, |mut d| d.next().is_none())
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_goes_from_nothing_to_all() {
    let mut set = Set::new().await;
    let sent = set.send();
    set.request().await.accept();
    let mut seen = Vec::new();
    let paths = loop {
        match set.next().await {
            ReceiverEvent::Progress { bytes, .. } => seen.push(bytes),
            ReceiverEvent::Received { paths, .. } => break paths,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(seen[0], 0);
    assert!(seen.len() >= 5, "{seen:?}");
    assert!(seen.is_sorted() && *seen.last().unwrap() <= SIZE as u64, "{seen:?}");
    assert_eq!(std::fs::metadata(&paths[0]).unwrap().len(), SIZE as u64);
    assert!(sent.await.unwrap().starts_with("Ok"));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_be_stopped() {
    let mut set = Set::new().await;
    let sent = set.send();
    let request = set.request().await;
    let stopper = request.stopper();
    request.accept();
    loop {
        match set.next().await {
            ReceiverEvent::Progress { bytes, .. } if bytes > 0 => stopper.stop(),
            ReceiverEvent::Progress { .. } => {}
            ReceiverEvent::Failed { reason, .. } => break assert!(reason.contains("stopped"), "{reason}"),
            other => panic!("{other:?}"),
        }
    }
    set.assert_clean().await;
    assert!(!sent.await.unwrap().starts_with("Ok(Sent"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_leaves_is_noticed() {
    let mut set = Set::new().await;
    set.send();
    set.request().await.accept();
    loop {
        match set.next().await {
            ReceiverEvent::Progress { bytes, .. } if bytes > 0 => set.slow.cut(),
            ReceiverEvent::Progress { .. } => {}
            ReceiverEvent::Failed { .. } => break,
            other => panic!("{other:?}"),
        }
    }
    set.assert_clean().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_leaves_before_sending_is_noticed() {
    let mut set = Set::new().await;
    set.send();
    let request = set.request().await;
    request.accept();
    set.slow.cut();
    loop {
        match set.next().await {
            ReceiverEvent::Progress { .. } => {}
            ReceiverEvent::Failed { .. } => break,
            other => panic!("{other:?}"),
        }
    }
    set.assert_clean().await;
}
