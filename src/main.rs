mod colors;
mod document;
mod edits;
mod find;
mod fonts;
mod outline;
#[cfg(target_os = "macos")]
mod platform;
mod reader;
#[cfg(target_os = "macos")]
mod view;

#[cfg(target_os = "macos")]
fn main() {
    platform::macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Griffo requires macOS.");
}
