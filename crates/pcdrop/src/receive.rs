//! Receives AirDrops for as long as the service has the link up.

use std::io;
use std::net::SocketAddrV6;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use owly_airdrop::driver::mdns::{Mdns, Registration};
use owly_airdrop::driver::receiver::{Options, Receiver, ReceiverEvent};
use owly_airdrop::driver::tls::Identity;
use owly_airdrop::proto::mdns::{Burst, RECEIVER_FLAGS, Service, service_id};
use owly_airdrop::proto::receiver::Config;
use tokio::sync::watch;
use windows_sys::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW,
};

use crate::status::{self, Radio};
use crate::tunnel::Interface;
use crate::ui::Out;
use crate::{AIRDROP_PORT, HOST_PREFIX, random};

/// How often to ask the service how it's doing.
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// How long someone has to answer, about as long as a phone waits.
const ASK_TIMEOUT: Duration = Duration::from_secs(60);
/// A radio that stays on one channel meets each phone there only now and
/// then, so the announcement is repeated through a whole round of slots.
const BURST: Burst = Burst {
    count: 64,
    interval: Duration::from_micros(16_384),
    pause: Duration::from_secs(3),
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The service isn't running.
    NoService,
    /// This PC has no card for AirDrop: installed for Fast send alone.
    NoRadio,
    Starting,
    /// Phones and Macs nearby can see the PC.
    Ready { nearby: usize },
    /// Switched off by the user.
    Hidden,
    Failed(String),
}

#[derive(Debug)]
pub enum Event {
    State(State),
    Receiver(ReceiverEvent),
    /// Over the home network.
    Home(crate::home::News),
}

/// The PC's name, as phones show it.
pub fn computer_name() -> String {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `len` is the buffer's length.
    let ok = unsafe {
        GetComputerNameExW(ComputerNamePhysicalDnsHostname, buf.as_mut_ptr(), &mut len)
    };
    match String::from_utf16_lossy(&buf[..len as usize]) {
        name if ok != 0 && !name.is_empty() => name,
        _ => "Windows PC".into(),
    }
}

/// Whether the radio's program was installed next to this one.
pub fn has_radio() -> bool {
    let program = std::env::current_exe().ok();
    program.is_some_and(|p| p.with_file_name("pcdrop-service.exe").exists())
}

/// How the PC presents itself and what it does with files.
#[derive(Debug, Clone)]
pub struct Settings {
    pub name: String,
    pub inbox: PathBuf,
    pub data: PathBuf,
}

/// Runs until `visible` is dropped, telling `out` what happens.
pub async fn run(
    settings: Settings,
    mut visible: watch::Receiver<bool>,
    out: Arc<Out>,
) {
    let mut current: Option<(Interface, Listening)> = None;
    let mut last = None;
    loop {
        let shown = *visible.borrow_and_update();
        let status = tokio::task::spawn_blocking(status::read).await;
        let (mut state, wanted) = match status {
            _ if !shown => (State::Hidden, None),
            Ok(Ok(s)) => match s.radio {
                Radio::On(i) => (State::Ready { nearby: s.nearby }, Some(i)),
                Radio::Starting | Radio::Asleep => (State::Starting, None),
                Radio::Failed(why) => (State::Failed(why), None),
            },
            _ if !has_radio() => (State::NoRadio, None),
            _ => (State::NoService, None),
        };
        if current.as_ref().map(|c| c.0) != wanted {
            if let Some((_, old)) = current.take() {
                old.stop().await;
            }
            if let Some(interface) = wanted {
                match Listening::start(&settings, interface, out.clone()).await {
                    Ok(l) => current = Some((interface, l)),
                    // Tried again at the next check.
                    Err(e) => {
                        tracing::warn!("can't listen yet: {e}");
                        state = State::Failed(e.to_string());
                    }
                }
            }
        }
        if last.as_ref() != Some(&state) {
            tracing::info!("{state:?}");
            out(Event::State(state.clone()));
            last = Some(state);
        }
        tokio::select! {
            () = tokio::time::sleep(CHECK_EVERY) => {}
            changed = visible.changed() => if changed.is_err() { break },
        }
    }
    if let Some((_, old)) = current.take() {
        old.stop().await;
    }
}

/// A receiver, announced on one interface.
pub struct Listening {
    registration: Registration,
    events: tokio::task::JoinHandle<()>,
}

impl Listening {
    pub async fn start(
        settings: &Settings,
        on: Interface,
        out: Arc<Out>,
    ) -> io::Result<Listening> {
        let identity = Identity::load_or_generate(&settings.data)?;
        let mut config = Config::new(settings.name.clone());
        config.model_name = "Windows".into();
        config.ask_timeout = ASK_TIMEOUT;
        let addr = SocketAddrV6::new(on.addr, AIRDROP_PORT, 0, on.index);
        let options = Options::new(config, settings.inbox.clone());
        let (receiver, mut events) = Receiver::bind(addr, &identity, options).await?;

        let id = service_id(random()?);
        let service = Service {
            host: format!("{HOST_PREFIX}{id}"),
            instance: id,
            port: AIRDROP_PORT,
            addr: on.addr,
            flags: RECEIVER_FLAGS,
        };
        let registration = Mdns::new(on.index)
            .with_burst(Some(BURST))
            .register(service)
            .await?;
        tokio::spawn(receiver.run());
        let events = tokio::spawn(async move {
            while let Some(e) = events.recv().await {
                out(Event::Receiver(e));
            }
        });
        tracing::info!("receiving as {:?} on [{}]", settings.name, on.addr);
        Ok(Listening {
            registration,
            events,
        })
    }

    pub async fn stop(self) {
        let goodbye = self.registration.withdraw();
        let _ = tokio::time::timeout(Duration::from_secs(1), goodbye).await;
        // Dropping its events ends the receiver.
        self.events.abort();
    }
}
