//! Prints what `launch-macos-ffi` sees: `cargo run -p launch-macos-ffi --example probe`.
fn main() {
    for screen in launch_macos_ffi::screens() {
        println!("{screen:?}");
    }
}
