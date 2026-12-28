mod document;
#[cfg(target_os = "macos")]
mod platform;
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
