//! The home network's page alone, on port 8799, for looking at it. Ends by
//! itself. `cargo run -p pcdrop --example home -- <folder>`

use std::sync::Arc;
use std::time::Duration;

use pcdrop::receive::{Settings, computer_name};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args_os().nth(1).expect("a folder"));
    let settings = Settings { name: computer_name(), inbox: dir.join("inbox"), data: dir };
    let out: pcdrop::ui::Out = Box::new(|e| println!("{e:?}"));
    let _s = pcdrop::home::Server::start(&settings, "0".repeat(32), 8799, Arc::new(out)).unwrap();
    std::thread::sleep(Duration::from_secs(600));
}
