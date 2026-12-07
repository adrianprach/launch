//! Prints the tab titles of a running app:
//! `cargo run -p launch-macos-ffi --example tabs_probe -- <pid>`.
//! Only tab titles that mention YouTube are printed in full; others are counted.

fn main() {
    let Some(pid) = std::env::args().nth(1).and_then(|a| a.parse::<i32>().ok()) else {
        eprintln!("usage: tabs_probe <pid>");
        return;
    };
    let start = std::time::Instant::now();
    let titles = launch_macos_ffi::tab_titles(pid);
    let youtube: Vec<&String> = titles.iter().filter(|t| t.contains("YouTube")).collect();
    println!(
        "{} tabs in {:?}; YouTube tabs: {:?}",
        titles.len(),
        start.elapsed(),
        youtube
    );
}
