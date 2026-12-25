//! The service that runs the radio.
//!
//! `pcdrop-service bind-driver <inf>` gives the Wi-Fi card to the register
//! driver, which the installer uses.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::mpsc;
use std::time::Duration;
use std::{io, process};

use pcdrop::link::{self, Command};
use pcdrop::status::{self, Status};
use tokio::sync::watch;
use windows_service::service::{
    PowerEventParam, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
    ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    INSTALLFLAG_FORCE, INSTALLFLAG_NONINTERACTIVE, UpdateDriverForPlugAndPlayDevicesW,
};

const NAME: &str = "PCDrop";
/// The hardware ID the driver's INF matches.
const CARD: &str = r"PCI\VEN_8086&DEV_24FB&CC_0280";

define_windows_service!(ffi_service_main, service_main);

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let result = match args.first().and_then(|a| a.to_str()) {
        None => service_dispatcher::start(NAME, ffi_service_main).map_err(|e| {
            format!("this is started by Windows, as the service {NAME} ({e})")
        }),
        Some("bind-driver") if args.len() == 2 => {
            bind_driver(Path::new(&args[1])).map_err(|e| e.to_string())
        }
        Some("status") => match status::read() {
            Ok(s) => {
                println!("{s:?}");
                Ok(())
            }
            Err(e) => Err(format!("the service isn't running: {e}")),
        },
        _ => Err("usage: pcdrop-service [bind-driver <inf> | status]".into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        process::exit(1);
    }
}

fn bind_driver(inf: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain([0]).collect() };
    let inf = wide(std::path::absolute(inf)?.as_os_str());
    let card = wide(CARD.as_ref());
    let mut reboot = 0;
    // SAFETY: zero-terminated strings.
    let ok = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            null_mut(),
            card.as_ptr(),
            inf.as_ptr(),
            // Windows ranks Intel's driver higher.
            INSTALLFLAG_FORCE | INSTALLFLAG_NONINTERACTIVE,
            &mut reboot,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    println!("{}", if reboot != 0 { "restart needed" } else { "ok" });
    Ok(())
}

fn service_main(_: Vec<OsString>) {
    let log = std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
        .join(r"PC Drop\service.log");
    let _ = pcdrop::log::to_file(&log);
    std::panic::set_hook(Box::new(|p| tracing::error!("{p}")));
    if let Err(e) = serve() {
        tracing::error!("the service failed: {e}");
    }
}

fn serve() -> windows_service::Result<()> {
    let (commands, rx) = mpsc::channel();
    let control = service_control_handler::register(NAME, move |event| {
        let command = match event {
            ServiceControl::Stop | ServiceControl::Shutdown => Command::Stop,
            ServiceControl::PowerEvent(PowerEventParam::Suspend) => Command::Sleep,
            ServiceControl::PowerEvent(PowerEventParam::ResumeAutomatic) => Command::Wake,
            ServiceControl::PowerEvent(_) | ServiceControl::Interrogate => {
                return ServiceControlHandlerResult::NoError;
            }
            _ => return ServiceControlHandlerResult::NotImplemented,
        };
        let _ = commands.send(command);
        ServiceControlHandlerResult::NoError
    })?;
    let report = |state, accepted, wait| {
        control.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: accepted,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: wait,
            process_id: None,
        })
    };
    report(
        ServiceState::Running,
        ServiceControlAccept::STOP
            | ServiceControlAccept::SHUTDOWN
            | ServiceControlAccept::POWER_EVENT,
        Duration::ZERO,
    )?;
    tracing::info!("PC Drop service {}", env!("CARGO_PKG_VERSION"));

    let (status_tx, status_rx) = watch::channel(Status::default());
    let pipes = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(|rt| rt.block_on(status::serve(status_rx)))
    });
    link::run(&rx, &status_tx);
    // It answers until the process ends.
    drop(pipes);
    tracing::info!("stopped");
    report(
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        Duration::ZERO,
    )
}
