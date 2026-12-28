mod document;
#[cfg(target_os = "macos")]
mod platform;

#[cfg(target_os = "macos")]
fn main() {
    if std::env::var_os("GRIFFO_CI_DRAW_MARKER").is_some() {
        std::process::abort();
    }
    platform::macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Griffo requires macOS.");
}
