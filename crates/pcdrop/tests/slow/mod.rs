//! A connection as slow as a phone's, that can be cut.

use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

pub struct Slow {
    pub addr: SocketAddrV6,
    cut: Arc<Notify>,
}

impl Slow {
    /// Passes connections on to `to`, at `rate` bytes a second.
    pub async fn new(to: SocketAddrV6, rate: usize) -> Slow {
        let listener = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await.unwrap();
        let SocketAddr::V6(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let cut = Arc::new(Notify::new());
        let cutter = cut.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let cut = cutter.clone();
                tokio::spawn(async move {
                    let server = TcpStream::connect(to).await.unwrap();
                    let (mut cr, mut cw) = client.into_split();
                    let (mut sr, mut sw) = server.into_split();
                    let there = async {
                        let mut buf = vec![0; (rate / 50).max(1)];
                        while let Ok(n @ 1..) = cr.read(&mut buf).await {
                            if sw.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_secs_f64(n as f64 / rate as f64)).await;
                        }
                        let _ = sw.shutdown().await;
                    };
                    let back = tokio::io::copy(&mut sr, &mut cw);
                    tokio::select! {
                        _ = async { tokio::join!(there, back) } => {}
                        () = cut.notified() => {}
                    }
                });
            }
        });
        Slow { addr, cut }
    }

    /// Everything under way ends at once.
    #[allow(dead_code)]
    pub fn cut(&self) {
        self.cut.notify_waiters();
    }
}
