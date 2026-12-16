//! The "Run first" step of a Sleep Schedule routine, and "Write with AI" for it.
//!
//! Launch never starts the script itself (zero child processes):
//! - macOS: the step is a Shortcut's name. Launch sends Shortcuts Events a standard `run`
//!   Apple Event (`srct`/`run `, like `tell application "Shortcuts Events" to run shortcut`)
//!   and waits for it to finish. A Shortcut can hold a "Run Shell Script" action, which is where
//!   a written script goes.
//! - Linux: a shell command line, run by Hyprland (`exec_cmd`) or, elsewhere, as a transient
//!   unit of the user's systemd (`/bin/sh -c …`), the same ways apps are started.
//! - Windows: a `.cmd` / `.bat` file (or anything else), opened by the shell (`ShellExecuteExW`).
//!
//! "Write with AI" asks the user's Quick AI endpoint (only when Quick AI is on and the user
//! clicks Write) for a script for this platform. The answer is only shown; the user reads it
//! and chooses to save it (Linux, Windows) or copy it into a Shortcut (macOS).

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use launch_ai::ChatMessage;
use launch_core::SleepRoutine;

/// macOS: how long to wait for the Shortcut before quitting apps anyway.
pub const RUN_FIRST_TIMEOUT_SECS: i64 = 60;
/// Linux and Windows can't tell when the script is done; it gets this head start.
pub const RUN_FIRST_HEAD_START_SECS: i64 = 5;
/// Folder in the data dir that saved scripts go to.
pub const SCRIPTS_DIR: &str = "scripts";

thread_local! {
    static RECORDED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Whether [`run`] returns only once the step has finished (macOS), not once it started.
pub fn waits_for_finish() -> bool {
    cfg!(target_os = "macos")
}

/// Runs a routine's "run first" step. Blocking (it may wait for the Shortcut): call it off the
/// UI thread. Tests and headless runs only record it.
pub fn run(spec: &str) -> Result<(), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Ok(());
    }
    if cfg!(test) || rune::is_headless() {
        RECORDED.with(|r| r.borrow_mut().push(spec.to_owned()));
        return Ok(());
    }
    platform::run(spec)
}

/// Takes the steps recorded by tests and headless runs.
#[allow(dead_code)]
pub fn take_requests() -> Vec<String> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventSendOptions, NSString};

    use crate::system_cmd::four_cc;

    const SHORTCUTS_EVENTS: &str = "com.apple.shortcuts.events";
    const NOT_PERMITTED: isize = -1743;
    const NO_SUCH_OBJECT: isize = -1728;
    const TIMED_OUT: isize = -1712;

    fn failure(code: isize, name: &str) -> String {
        match code {
            NOT_PERMITTED => "Launch isn't allowed to run Shortcuts: turn it on in System \
                              Settings → Privacy & Security → Automation"
                .to_owned(),
            NO_SUCH_OBJECT => format!("There's no shortcut named “{name}”"),
            TIMED_OUT => format!(
                "“{name}” took longer than {} s",
                super::RUN_FIRST_TIMEOUT_SECS
            ),
            code => format!("“{name}” failed (error {code})"),
        }
    }

    pub(super) fn run(name: &str) -> Result<(), String> {
        autoreleasepool(|_| {
            // shortcut "<name>": an object specifier by name.
            let spec = NSAppleEventDescriptor::recordDescriptor();
            spec.setDescriptor_forKeyword(
                &NSAppleEventDescriptor::descriptorWithTypeCode(four_cc(*b"srct")),
                four_cc(*b"want"),
            );
            spec.setDescriptor_forKeyword(
                &NSAppleEventDescriptor::descriptorWithEnumCode(four_cc(*b"name")),
                four_cc(*b"form"),
            );
            spec.setDescriptor_forKeyword(
                &NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(name)),
                four_cc(*b"seld"),
            );
            spec.setDescriptor_forKeyword(
                &NSAppleEventDescriptor::nullDescriptor(),
                four_cc(*b"from"),
            );
            let spec = spec
                .coerceToDescriptorType(four_cc(*b"obj "))
                .ok_or_else(|| format!("“{name}” couldn't be named for Shortcuts"))?;
            let target = NSAppleEventDescriptor::descriptorWithBundleIdentifier(
                &NSString::from_str(SHORTCUTS_EVENTS),
            );
            let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
                four_cc(*b"srct"),
                four_cc(*b"run "),
                Some(&target),
                -1,
                0,
            );
            event.setParamDescriptor_forKeyword(&spec, four_cc(*b"----"));
            let options = NSAppleEventSendOptions::WaitForReply
                | NSAppleEventSendOptions::CanInteract
                | NSAppleEventSendOptions::DontRecord;
            match event
                .sendEventWithOptions_timeout_error(options, super::RUN_FIRST_TIMEOUT_SECS as f64)
            {
                Ok(reply) => match reply.paramDescriptorForKeyword(four_cc(*b"errn")) {
                    Some(err) if err.int32Value() != 0 => {
                        let message = reply
                            .paramDescriptorForKeyword(four_cc(*b"errs"))
                            .and_then(|d| d.stringValue())
                            .map(|s| s.to_string())
                            .filter(|s| !s.trim().is_empty());
                        Err(message.map_or_else(
                            || failure(err.int32Value() as isize, name),
                            |m| format!("“{name}” failed: {m}"),
                        ))
                    }
                    _ => Ok(()),
                },
                Err(err) => Err(failure(err.code(), name)),
            }
        })
    }
}

#[cfg(target_os = "linux")]
mod platform {
    pub(super) fn run(command: &str) -> Result<(), String> {
        if crate::hyprland::socket().is_some() {
            return crate::hyprland::run(command);
        }
        let argv = ["/bin/sh".to_owned(), "-c".to_owned(), command.to_owned()];
        launch_macos_ffi::linux_session::start_transient("launch-routine", &argv, None)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    pub(super) fn run(target: &str) -> Result<(), String> {
        let target = target.trim().trim_matches('"');
        launch_macos_ffi::shell_open(std::ffi::OsStr::new(target), None)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod platform {
    pub(super) fn run(_spec: &str) -> Result<(), String> {
        Err("Running a step first isn't supported here.".to_owned())
    }
}

/// What "run first" holds on this platform, for the Settings row.
pub fn field_hint() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        (
            "Shortcut name",
            "A Shortcut to run before anything quits; it can run a shell script",
        )
    } else if cfg!(target_os = "windows") {
        (
            "C:\\Scripts\\bedtime.cmd",
            "A .cmd or .bat file to run before anything quits",
        )
    } else {
        (
            "~/bin/wind-down.sh",
            "A shell command to run before anything quits",
        )
    }
}

/// The language the AI is asked for, and the code fence it usually tags it with.
fn language() -> &'static str {
    if cfg!(target_os = "macos") {
        "a zsh script for a Shortcuts “Run Shell Script” action on macOS (osascript is fine \
         for app automation)"
    } else if cfg!(target_os = "windows") {
        "a Windows batch (.cmd) script for Windows 10/11 (it may call `powershell -NoProfile \
         -Command` for things batch can't do)"
    } else {
        "a POSIX sh script for Linux"
    }
}

/// The desktop, for Linux prompts ("Hyprland", "GNOME" …).
fn desktop() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
}

/// The chat to send for "Write with AI": what the user asked for, the platform, and what the
/// routine does by itself afterwards (so the script doesn't repeat it).
pub fn ai_messages(routine: &SleepRoutine, ask: &str) -> Vec<ChatMessage> {
    let mut after = routine.clone();
    after.run_first.clear();
    let platform = match desktop() {
        Some(desktop) => format!("{} on {desktop}", language()),
        None => language().to_owned(),
    };
    let system = format!(
        "You write short, safe scripts for Launch's Sleep Schedule. The script runs unattended \
         at bedtime, right before the routine quits apps and the computer sleeps. Write \
         {platform}.\n\
         Rules:\n\
         - Reply with exactly one fenced code block and nothing else.\n\
         - Start it with a one-line comment saying what it does.\n\
         - No sudo, no prompts or waiting for input, nothing that deletes files or changes \
           system settings for good.\n\
         - Finish within {} seconds, and keep going when one step fails.\n\
         - After the script, Launch will: {}. Don't do those things in the script.",
        RUN_FIRST_TIMEOUT_SECS,
        after.summary().to_lowercase(),
    );
    vec![
        ChatMessage {
            role: "system".to_owned(),
            content: system,
        },
        ChatMessage {
            role: "user".to_owned(),
            content: ask.trim().to_owned(),
        },
    ]
}

/// The script in an AI reply: the first fenced block's body, or the whole reply.
pub fn extract_script(reply: &str) -> String {
    let mut lines = reply.lines();
    if lines.by_ref().any(|l| l.trim_start().starts_with("```")) {
        let body: Vec<&str> = lines
            .take_while(|l| !l.trim_start().starts_with("```"))
            .collect();
        let body = body.join("\n");
        if !body.trim().is_empty() {
            return body.trim_end().to_owned() + "\n";
        }
    }
    reply.trim().to_owned() + "\n"
}

/// Where "Save and use" puts routine `id`'s script (Linux, Windows).
pub fn script_path(data_dir: &Path, id: u64) -> PathBuf {
    let ext = if cfg!(target_os = "windows") {
        "cmd"
    } else {
        "sh"
    };
    data_dir
        .join(SCRIPTS_DIR)
        .join(format!("bedtime-{id}.{ext}"))
}

/// The "run first" entry that runs the script saved at `path`.
pub fn command_for(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(target_os = "windows") {
        raw.into_owned()
    } else {
        format!("sh '{}'", raw.replace('\'', "'\\''"))
    }
}

/// Saves `script` for routine `id` and returns the "run first" entry for it.
pub fn save_script(data_dir: &Path, id: u64, script: &str) -> Result<String, String> {
    if data_dir.as_os_str().is_empty() {
        return Err("No data folder to save the script in".to_owned());
    }
    let path = script_path(data_dir, id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't save the script: {e}"))?;
    }
    let text = if cfg!(target_os = "windows") {
        script.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        script.to_owned()
    };
    std::fs::write(&path, text).map_err(|e| format!("Couldn't save the script: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(command_for(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulls_the_script_out_of_a_reply() {
        let reply =
            "Sure!\n```bash\n# Mute\nosascript -e 'set volume output muted true'\n```\nDone.";
        assert_eq!(
            extract_script(reply),
            "# Mute\nosascript -e 'set volume output muted true'\n"
        );
        assert_eq!(extract_script("  echo hi  "), "echo hi\n");
        assert_eq!(extract_script("```\n```\necho x"), "```\n```\necho x\n");
    }

    #[test]
    fn prompt_names_the_platform_and_what_launch_does_after() {
        let routine = SleepRoutine {
            run_first: "Old".to_owned(),
            ..SleepRoutine::default()
        };
        let msgs = ai_messages(&routine, "  mute the volume ");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1].content, "mute the volume");
        let system = &msgs[0].content;
        assert!(system.contains("quit browsers · pause music · sleep"));
        assert!(!system.contains("Old"));
        if cfg!(target_os = "macos") {
            assert!(system.contains("Run Shell Script"));
        }
    }

    #[test]
    fn saves_scripts_in_the_data_folder() {
        let dir =
            std::env::temp_dir().join(format!("launch-routine-script-{}", std::process::id()));
        let command = save_script(&dir, 4, "echo hi\n").unwrap();
        let path = script_path(&dir, 4);
        assert!(path.starts_with(dir.join(SCRIPTS_DIR)));
        assert!(std::fs::read_to_string(&path).unwrap().contains("echo hi"));
        assert_eq!(command, command_for(&path));
        if !cfg!(target_os = "windows") {
            assert!(command.starts_with("sh '"));
            assert_eq!(command_for(Path::new("/a/it's.sh")), "sh '/a/it'\\''s.sh'");
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(save_script(Path::new(""), 1, "x").is_err());
    }

    #[test]
    fn records_instead_of_running_in_tests() {
        assert!(run("  ").is_ok());
        run("Wind Down").unwrap();
        assert_eq!(take_requests(), vec!["Wind Down".to_owned()]);
    }
}
