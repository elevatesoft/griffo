mod colors;
mod document;
mod edits;
mod find;
mod fonts;
mod outline;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod platform;
mod reader;
#[cfg(target_os = "macos")]
mod view;

#[cfg(target_os = "macos")]
fn main() {
    platform::macos::run();
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    platform::linux::run()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("Griffo requires macOS.");
}
