//! How the service tells the app what the radio is doing: whoever opens the
//! pipe reads one line of JSON.

use std::io::{self, Read};
use std::ptr::null_mut;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::watch;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

use crate::tunnel::Interface;
use crate::wide;

pub const PIPE: &str = r"\\.\pipe\pcdrop-status";

/// SYSTEM and administrators do anything; people signed in at the PC read.
const ACCESS: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;IU)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Radio {
    Starting,
    On(Interface),
    /// Not working, and why. It's tried again by itself.
    Failed(String),
    /// Off while the PC sleeps.
    Asleep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub radio: Radio,
    /// How many Apple devices the link reaches now.
    pub nearby: usize,
}

impl Default for Status {
    fn default() -> Status {
        Status {
            radio: Radio::Starting,
            nearby: 0,
        }
    }
}

/// Reads the service's status. Fails when the service isn't running.
pub fn read() -> io::Result<Status> {
    let mut tries = 0;
    loop {
        match read_from(PIPE) {
            // Between two readers there's a moment without a free pipe, which
            // mustn't look like the service having gone.
            Err(_) if tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(30));
            }
            result => return result,
        }
    }
}

fn read_from(pipe: &str) -> io::Result<Status> {
    let mut text = String::new();
    std::fs::File::open(pipe)?
        .take(64 << 10)
        .read_to_string(&mut text)?;
    serde_json::from_str(&text).map_err(io::Error::other)
}

/// Answers readers until the process ends.
pub async fn serve(status: watch::Receiver<Status>) {
    serve_on(PIPE, ACCESS, status).await;
}

async fn serve_on(pipe: &str, access: &str, status: watch::Receiver<Status>) {
    let mut first = true;
    loop {
        match answer(pipe, access, first, &status).await {
            Ok(()) => first = false,
            Err(e) => {
                tracing::warn!("status pipe: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn answer(
    pipe: &str,
    access: &str,
    first: bool,
    status: &watch::Receiver<Status>,
) -> io::Result<()> {
    let mut server = create(pipe, access, first)?;
    server.connect().await?;
    let line = serde_json::to_vec(&*status.borrow()).map_err(io::Error::other)?;
    // A reader that doesn't read mustn't hold up the next one.
    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_secs(2), server.write_all(&line)).await;
    });
    Ok(())
}

fn create(pipe: &str, access: &str, first: bool) -> io::Result<NamedPipeServer> {
    let sddl = wide(access);
    let mut descriptor = null_mut();
    // SAFETY: the descriptor stays until it's freed below, after its use.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .access_inbound(false)
            // Nobody else may have made the pipe before us.
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(pipe, (&raw mut attributes).cast());
        LocalFree(descriptor);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_gets_the_status_of_the_moment() {
        let pipe = format!(r"\\.\pipe\pcdrop-test-{}", std::process::id());
        assert!(read_from(&pipe).is_err());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, rx) = watch::channel(Status::default());
        let name = pipe.clone();
        // Tests don't run as SYSTEM: let the owner make more pipes.
        let access = format!("{ACCESS}(A;;GA;;;OW)");
        rt.spawn(async move { serve_on(&name, &access, rx).await });
        let read = || {
            for _ in 0..200 {
                match read_from(&pipe) {
                    Ok(s) => return s,
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            panic!("no answer");
        };
        assert_eq!(read(), Status::default());
        let on = Status {
            radio: Radio::On(Interface {
                index: 7,
                addr: "fe80::1".parse().unwrap(),
            }),
            nearby: 2,
        };
        tx.send_replace(on.clone());
        // The pipe made before the change answers with the change too.
        let start = std::time::Instant::now();
        for _ in 0..50 {
            assert_eq!(read(), on);
        }
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
