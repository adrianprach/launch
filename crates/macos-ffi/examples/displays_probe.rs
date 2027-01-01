//! Lists the connected displays and what each answers, changing nothing:
//! `cargo run -p launch-macos-ffi --example displays_probe`. For finding out why a monitor
//! can't be controlled.

use launch_macos_ffi::displays::{Control, Displays};

fn main() {
    let mut displays = Displays::new();
    for d in displays.refresh() {
        println!("{} [{}] {}", d.name, d.connection, d.key);
        println!("  own controls: {:?}", d.hardware);
        println!("  gamma table: {}, overlay: {}", d.ramp, d.shade);
        for control in [Control::Brightness, Control::Contrast] {
            let level = displays.read(&d.key, control);
            println!("  {control:?}: {level:?}");
        }
    }
}
