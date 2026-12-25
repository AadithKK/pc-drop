//! The home network's page, over real connections on this PC.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pcdrop::home::{self, News, Server};
use pcdrop::receive::{Event, Settings};
use pcdrop::ui::Out;

const KEY: &str = "0123456789abcdef0123456789abcdef";

fn start(dir: &Path) -> (Server, mpsc::Receiver<News>) {
    let settings = Settings { name: "TestPC".into(), inbox: dir.join("inbox"), data: dir.into() };
    let (tx, rx) = mpsc::sync_channel(10_000);
    let out: Out = Box::new(move |e| {
        if let Event::Home(n) = e {
            tx.send(n).unwrap();
        }
    });
    (Server::start(&settings, KEY.into(), 0, Arc::new(out)).unwrap(), rx)
}

fn ask(port: u16, request: &[u8]) -> String {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.write_all(request).unwrap();
    c.shutdown(std::net::Shutdown::Write).unwrap();
    let mut s = Vec::new();
    let _ = c.read_to_end(&mut s);
    String::from_utf8_lossy(&s).into_owned()
}

fn post(query: &str, name: &str, body: &[u8]) -> Vec<u8> {
    let mut r = format!(
        "POST /{KEY}/send{query} HTTP/1.1\r\nHost: x\r\nX-Name: {name}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    r.extend(body);
    r
}

/// The next that isn't about progress.
fn next(rx: &mpsc::Receiver<News>) -> News {
    loop {
        match rx.recv_timeout(Duration::from_secs(15)).unwrap() {
            News::Progress { .. } => {}
            n => return n,
        }
    }
}

#[test]
fn takes_a_group_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (s, rx) = start(dir.path());
    let photo = [b"\xff\xd8\xff\xe0".as_slice(), &vec![7; 3 << 20]].concat();
    // Two on one connection with one name, then one that's far bigger.
    let two = [
        post("?batch=1&count=3&total=9", "IMG%201.jpg", &photo),
        post("?batch=1&count=3&total=9", "IMG%201.jpg", &photo),
    ];
    let said = ask(s.port, &two.concat());
    assert_eq!(said.matches("200 OK").count(), 2, "{said}");
    let big = vec![9; 200 << 20];
    let request = post("?batch=1&count=3&total=9", "clip.mov", &big);
    let began = Instant::now();
    assert!(ask(s.port, &request).contains("200 OK"));
    println!("200 MB in {:?}", began.elapsed());
    let News::Started { id, name, count: 3, total: Some(9) } = next(&rx) else { panic!() };
    assert_eq!(name, "IMG 1.jpg");
    let News::Done { id: same, paths, broken: 0 } = next(&rx) else { panic!() };
    assert_eq!(id, same);
    let names: Vec<_> = paths.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, ["IMG 1.jpg", "IMG 1 (1).jpg", "clip.mov"]);
    assert_eq!(std::fs::read(&paths[1]).unwrap(), photo);
    assert!(std::fs::read(&paths[2]).unwrap() == big);
    assert_eq!(std::fs::read_dir(dir.path().join("inbox")).unwrap().count(), 3, "nothing left over");
}

/// As the Shortcuts app may send: no names, in pieces.
#[test]
fn takes_nameless_ones_in_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let (s, rx) = start(dir.path());
    let head = format!("POST /{KEY}/send HTTP/1.1\r\nTransfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n");
    let body = "4\r\n\0\0\0\x18\r\n8;x=y\r\nftypheic\r\n5\r\nabcde\r\n0\r\n\r\n";
    for _ in 0..2 {
        assert!(ask(s.port, (head.clone() + body).as_bytes()).contains("200 OK"));
    }
    assert!(matches!(next(&rx), News::Started { total: None, .. }));
    let News::Done { paths, .. } = next(&rx) else { panic!() };
    assert_eq!(paths.len(), 2, "they belong together");
    assert!(paths[0].ends_with("From iPhone.heic"));
    assert_eq!(std::fs::read(&paths[1]).unwrap(), b"\0\0\0\x18ftypheicabcde");
}

#[test]
fn lets_nobody_in_without_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let (s, rx) = start(dir.path());
    let get = |path: &str| ask(s.port, format!("GET {path} HTTP/1.1\r\n\r\n").as_bytes());
    let wrong = KEY.replace('0', "1");
    for path in ["/", "/setup", &format!("/{wrong}/"), &format!("/{}/", &KEY[1..])] {
        assert!(get(path).starts_with("HTTP/1.1 404"), "{path}");
    }
    let send = format!("POST /{wrong}/send HTTP/1.1\r\nContent-Length: 1\r\n\r\nx");
    assert!(!ask(s.port, send.as_bytes()).contains("200"));
    assert!(ask(s.port, b"\x16\x03\x01nonsense\r\n\r\n").contains("400"));
    let page = get(&format!("/{KEY}/"));
    assert!(page.contains("Send to TestPC") && !page.contains("{{"));
    let setup = get(&format!("/{KEY}/setup"));
    assert!(setup.contains("<svg") && setup.contains(KEY) && !setup.contains("{{"));
    assert!(rx.try_recv().is_err());
    // It can't be made to write elsewhere.
    ask(s.port, &post("", "..%2F..%2Fevil.exe", b"MZ and more of it"));
    next(&rx);
    let News::Done { paths, .. } = next(&rx) else { panic!() };
    assert_eq!(paths, [dir.path().join("inbox").join("evil.exe")]);
    let _ = home::setup_address(KEY);
}

#[test]
fn says_when_one_breaks_off() {
    let dir = tempfile::tempdir().unwrap();
    let (s, rx) = start(dir.path());
    let mut half = post("?batch=5&count=1&total=100", "a.jpg", &[1; 100]);
    half.truncate(half.len() - 50);
    assert!(!ask(s.port, &half).contains("200"));
    next(&rx);
    assert!(matches!(next(&rx), News::Failed { .. }));
    assert_eq!(std::fs::read_dir(dir.path().join("inbox")).unwrap().count(), 0);
    // And the person can break it off here.
    let port = s.port;
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.write_all(&post("?batch=6&count=1&total=9", "b.jpg", &[1; 1 << 20])[..500 << 10]).unwrap();
    let News::Started { id, .. } = next(&rx) else { panic!() };
    s.stop(id);
    c.write_all(&[1; 200 << 10]).unwrap();
    assert!(matches!(next(&rx), News::Failed { .. }));
}
