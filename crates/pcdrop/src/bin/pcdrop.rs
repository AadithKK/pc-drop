//! The app in the notification area. With `--quiet` it starts without
//! saying so.

#![windows_subsystem = "windows"]

fn main() {
    if let Err(e) = pcdrop::ui::run(std::env::args().any(|a| a == "--quiet")) {
        tracing::error!("{e}");
        pcdrop::ui::show_error(&e.to_string());
        std::process::exit(1);
    }
}
