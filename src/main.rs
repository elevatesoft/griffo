#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod arguments;
mod colors;
mod document;
mod edits;
mod find;
mod fonts;
mod math;
mod outline;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod platform;
mod reader;
#[cfg(target_os = "macos")]
mod view;

#[cfg(target_os = "macos")]
fn main() {
    platform::macos::run();
}

#[cfg(target_os = "windows")]
fn main() {
    platform::windows::run();
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    platform::linux::run()
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!("Griffo requires macOS, Windows or Linux.");
}
