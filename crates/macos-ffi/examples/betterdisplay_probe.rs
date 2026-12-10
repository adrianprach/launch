//! Asks BetterDisplay for the main display's brightness and prints the reply, plus the current
//! output volume: `cargo run -p launch-macos-ffi --example betterdisplay_probe`.
fn main() {
    println!("volume: {:?}", launch_macos_ffi::output_volume());
    let names = [
        "pro.betterdisplay.BetterDisplay",
        "com.betterdisplay.BetterDisplay",
    ];
    let mut keep = Vec::new();
    for prefix in names {
        let p = prefix.to_owned();
        keep.push(launch_macos_ffi::on_distributed_notification(
            &format!("{prefix}.response"),
            move |object| println!("{p}.response: {object:?}"),
        ));
    }
    for id in [1, 2] {
        let req = format!(
            r#"{{"uuid":"probe-display-{id}","commands":["get"],"parameters":{{"displayID":"{id}","brightness":null}}}}"#
        );
        launch_macos_ffi::post_distributed_notification(
            "pro.betterdisplay.BetterDisplay.request",
            &req,
        );
    }
    for prefix in names {
        let req = format!(
            r#"{{"uuid":"probe-{prefix}","commands":["get"],"parameters":{{"displayWithMainStatus":null,"brightness":null}}}}"#
        );
        launch_macos_ffi::post_distributed_notification(&format!("{prefix}.request"), &req);
        let ids = format!(
            r#"{{"uuid":"probe-ids-{prefix}","commands":["get"],"parameters":{{"identifiers":null}}}}"#
        );
        launch_macos_ffi::post_distributed_notification(&format!("{prefix}.request"), &ids);
    }
    // LAUNCH_PROBE_SET=<id>:<level> also sends a set (use the current level to change nothing).
    if let Ok(spec) = std::env::var("LAUNCH_PROBE_SET")
        && let Some((id, level)) = spec.split_once(':')
    {
        let req = format!(
            r#"{{"uuid":"probe-set-{id}","commands":["set"],"parameters":{{"displayID":"{id}","brightness":"{level}"}}}}"#
        );
        launch_macos_ffi::post_distributed_notification(
            "pro.betterdisplay.BetterDisplay.request",
            &req,
        );
    }
    // Replies arrive on the main run loop (macOS only; elsewhere every call above is a no-op).
    #[cfg(target_os = "macos")]
    objc2_foundation::NSRunLoop::currentRunLoop()
        .runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(2.0));
    drop(keep);
}
