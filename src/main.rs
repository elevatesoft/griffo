mod document;
#[cfg(target_os = "macos")]
mod platform;

#[cfg(target_os = "macos")]
fn main() {
    std::hint::black_box(&[0xa5_u8; 4 * 1024 * 1024]);
    platform::macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Griffo requires macOS.");
}
