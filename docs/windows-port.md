# Windows port: conventions

Branch `windows-support` (from `dev`), spike issue #8. Target: Windows 10 22H2 and Windows 11,
`x86_64-pc-windows-msvc` first, `aarch64-pc-windows-msvc` next. Read this before changing
anything for Windows. Building, packaging and the manual test checklist for a real Windows
machine are in [windows.md](windows.md).

## Where Windows code goes

Follow the Linux port's shape, so the app keeps calling one cross-platform API:

- **System calls live in `crates/macos-ffi` (`launch-macos-ffi`)**, despite the name. It is
  the crate that may use `unsafe`, and it already holds the Linux backends (`linux.rs`,
  `linux_audio.rs`, `linux_logind.rs`). Add Windows backends as `windows_*.rs` modules there,
  each declared `#[cfg(target_os = "windows")] mod windows_<area>;` in `lib.rs`. Extend the
  existing public functions with a `#[cfg(target_os = "windows")]` arm next to the macOS and
  Linux arms, and narrow the fallback arm to
  `#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]`.
  Don't change the public types unless the shape truly differs; if it does, change the
  macOS and Linux arms to match in the same commit.
- **`unsafe` rules** (the crate sets `unsafe_code = "deny"`): put `#[allow(unsafe_code)]` on
  the narrowest item that needs it, give every `unsafe` block a `// SAFETY:` comment, keep
  the public API 100 % safe (plain values, closures, RAII guards that clean up on drop), and
  be a no-op or return `None` / empty off Windows. Never call into the real system from unit
  tests or headless runs (`rune::is_headless()`).
- **Win32/WinRT bindings**: the `windows` crate, version `0.62` (the one Rune uses, so it is
  compiled once). It is declared under `[target.'cfg(target_os = "windows")'.dependencies]`
  in `crates/macos-ffi/Cargo.toml`; add the features you need one per line, sorted, so
  parallel branches merge cleanly. Safe crates (`windows-registry`, plain `std`) may be used
  directly where no `unsafe` is needed.
- **App code** (`crates/app`, `crates/clipboard`, `crates/snippets`, `crates/search`, ...)
  stays `unsafe_code = "forbid"`. Add Windows behaviour behind `cfg(target_os = "windows")`
  in the module that already does it for macOS/Linux (for example a `#[cfg(target_os =
  "windows")] mod platform` beside the macOS one). Keep edits to `crates/app/src/main.rs`
  small and local.

## Rules carried over from AGENTS.md (not tracked in git)

- **No child processes** started by Launch: no `std::process::Command`, `cmd`, `powershell`,
  `explorer.exe`, `taskkill`, `shutdown.exe`. Asking the shell to open something
  (`ShellExecuteExW`, `IApplicationActivationManager`) is fine, the same as NSWorkspace on
  macOS.
- **No new network calls.** The only network use is the existing opt-in currency rates (ECB, ExchangeRate-API), Quick AI and update check (GitHub).
- **Data isolation:** tests and dev runs set `LAUNCH_DATA_DIR` to a temp dir and never touch
  the real data dir. On Windows the real one is `%APPDATA%\Launch`.
- **macOS and Linux behaviour must not change.**

## Verify before each commit

```bash
export LAUNCH_DATA_DIR=$(mktemp -d)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features launch-app/tooling -- -D warnings
cargo test --workspace --release
scripts/check-windows.sh check     # cross-check for Windows from macOS
scripts/check-windows.sh clippy    # Windows clippy, both feature sets
scripts/check-linux.sh check       # make sure Linux still builds
```

`scripts/check-windows.sh` needs `rustup target add x86_64-pc-windows-msvc` and
`brew install llvm`; `scripts/check-linux.sh` needs `rustup target add
x86_64-unknown-linux-gnu` and `brew install llvm openssl`. Nothing here links or runs on
Windows: the owner tests on a real Windows machine, so every change ends with a note of what
to try there.

## Earlier attempt

A first round of delegates (old base, before Linux landed) left unverified work on the
branches `win/foundation`, `win/apps`, `win/clipboard`, `win/system`, `win/media` and `win/ci`
(each ends in a `wip(windows): ...` commit). The code moved a lot since, so don't merge those
branches. Read them for ideas (`git show win/apps -- crates/`), then write the change fresh on
the current code.

## Decisions

- Data lives in `%APPDATA%\Launch` (clipboard history in `%APPDATA%\Launch\clipboard`);
  `LAUNCH_DATA_DIR` still wins (`launch_core::DataDir`).
- The default launcher hotkey is `alt+space`, as on the other platforms: the registered hotkey
  wins over the window menu, while Ctrl+Space is often swallowed by input methods and apps
  with keyboard hooks. If PowerToys Run already holds Alt+Space, Launch reports the clash and
  the user picks another in Settings. Clipboard and snippets keep `alt+shift+v` / `alt+shift+s`.
  Hotkeys register through Rune's `RegisterHotKey` backend. A single-instance guard
  (`Local\LaunchInstance-<key>` named mutex + `HWND_MESSAGE` IPC window in
  `windows_single_instance.rs`) routes `--toggle`, `--clipboard`, `--snippets`, `--panel`,
  and bare re-launches (`Show`) to the running copy while granting foreground permission;
  starting without `--background` or a command flag opens the launcher immediately, whereas
  Launch at login (`Run` registry value) passes `--background`.
- Ctrl acts as Cmd: Rune sets both `mods.cmd` and `mods.ctrl` when Ctrl is held off macOS,
  so in-app shortcut helpers allow `mods.ctrl == mods.cmd` rather than rejecting `mods.ctrl`.
  Shortcut hints use Rune's Windows words joined with `+` ("Ctrl+Space"), and UI keycaps map
  to `Ctrl`, `Alt`, and `Del`.
- The launcher is a borderless, transparent, topmost tool window (no taskbar or Alt-Tab
  entry) that takes focus when shown (`WindowsWindowOptions::tool_window`, no `no_activate`).
- Time zones: jiff's `tzdb-bundle-platform` bundles the tzdb only where there's no system
  copy (Windows). `crates/search/data/tzdb/{zone.tab,iso3166.tab}` (tzdata 2026f, public
  domain) are embedded and used when no zoneinfo directory exists, so country and city
  lookups work there.
- Clipboard history listens for `WM_CLIPBOARDUPDATE` (`AddClipboardFormatListener` on a
  message-only window, `launch_macos_ffi::clipboard`, retrying `OpenClipboard` up to ~600 ms
  for slow image producers); a worker thread reads and saves each copy. Order: `CF_HDROP`
  files, images (`PNG`/`image/png`, `GIF`/`image/gif`, `JFIF`/`image/jpeg`/`image/jpg`,
  `image/webp`, `CF_DIBV5`/`CF_DIB`, `CF_BITMAP` via `GetDIBits`, `CF_TIFF`, transcoded to
  PNG where needed), falling back to `CF_UNICODETEXT` if image conversion fails; text wins
  over the picture Office/Excel add (`Rich Text Format`, `Csv`, `XML Spreadsheet`, `Biff*`).
  A copy is skipped (with Skip concealed on) when it carries
  `ExcludeClipboardContentFromMonitorProcessing` or `Clipboard Viewer Ignore`, or when
  `CanIncludeInClipboardHistory` is 0 (`CanUploadToCloudClipboard` is ignored since Launch
  never syncs to the cloud). The source app is the foreground window's executable
  (`notepad.exe`); default clipboard blacklist uses password-manager `.exe` names
  (`1Password.exe`, `Bitwarden.exe`, `KeePassXC.exe`, `KeePass.exe`).
- Native file, folder, and app pickers use Rune's `native-file-dialog` feature (`rfd`);
  `Launcher::picking_file` suppresses focus-loss auto-hide while the modal Win32 dialog is
  open, and blocked-app selection resolves `.lnk` shortcuts to `.exe` names when needed.
- Dictionary: offline StarDict dictionaries from `%STARDICT_DATA_DIR%\dic`,
  `%USERPROFILE%\.stardict\dic`, `<data_dir>\stardict\dic`, and `%APPDATA%\stardict\dic`.
- Tray icon: `windows_session::taskbar_is_light` reads `SystemUsesLightTheme` so the
  monochrome tray glyph adapts cleanly to light and dark taskbars.
- Paste into the previous app: the foreground window (`GetForegroundWindow`) is kept in the
  `i32` slot macOS uses for a pid (window handles are 32-bit significant). Launch copies through
  Rune, hides, gives the window focus back (`SetForegroundWindow`; if the foreground lock refuses,
  one retry with `AttachThreadInput`), waits for Shift/Alt/Win to be released and sends Ctrl+V
  with `SendInput`. An elevated target (UIPI) or a refused `SendInput` leaves the item copied with
  a "Copied ·" toast. Windows has no Accessibility permission, so paste access reports granted;
  snippets don't restore the old clipboard afterwards (as on Linux) and their own copies stay out
  of history. Snippet keyword expansion is unavailable on Windows (status page says so).
- The notch is an "island" (160×24 pt, `notch_host::ISLAND`) at the top centre of the
  primary display, placed as if it were a hardware notch (`Anchor::Notch`). It is a Rune
  overlay (topmost, no taskbar button) with `KeyPolicy::None`, so it never takes focus: hover
  (the overlay's pointer enter/leave) and the notch hotkey open it, without arrow-key
  navigation. The display is re-read on each hotkey toggle (no display-change event yet).
  My Schedule is hidden (macOS calendar only), as on Linux.
- Notch media: volume from Core Audio's default render endpoint (`windows_audio.rs`);
  brightness of the primary display over DDC/CI, else WMI for a laptop panel
  (`windows_display.rs`); now playing, thumbnails and transport from WinRT's
  `GlobalSystemMediaTransportControlsSessionManager`, whose change events refresh the card
  (`windows_media.rs`, `now_playing::Player::Session`).
- Displays (`displays/win32.rs`): `QueryDisplayConfig` lists the monitors; their own controls go
  over DDC/CI (`dxva2`), a laptop panel's over WMI. Gamma and colour temperature use
  `SetDeviceGammaRamp`, which Windows limits to about half brightness, so software dimming uses a
  click-through layered window instead. Windows keeps a gamma table after the program that set it
  ends; Launch puts the old one back when it quits.
- Apps: Start Menu shortcuts (`*.lnk` under `%ProgramData%` then `%APPDATA%`
  `\Microsoft\Windows\Start Menu\Programs`) plus the `shell:AppsFolder` list (Store/UWP apps)
  when a default Start Menu folder is searched. The walk, the `.lnk` target read (MS-SHLLINK, in
  plain Rust), the uninstaller/help/website filter and the dedupe (target + arguments, then
  name; shortcuts beat AppsFolder) live in `launch_search::windows_apps`; only the AppsFolder
  enumeration is COM (`launch_macos_ffi::apps_folder_entries`). A Store app is the path
  `shell:AppsFolder\<AUMID>` in the existing `Action::OpenPath` / `IconRef::AppBundle`, so
  launch-core has no Windows-only variants; it has no Reveal or Copy Path.
- App icons come from the shell (`IShellItemImageFactory`, icon only, 48 px) on a worker
  thread (`crates/app/src/windows_icons.rs`); rows draw the letter tile until an icon is ready.
  Rune's own Windows `app_icon` reads only `.exe`/`.ico` files, so it can't do shortcuts or
  Store apps.
- Launching: shortcuts and `.exe` files through Rune's `Tx::open_path` (`ShellExecuteW` on its
  worker); Store apps through `IApplicationActivationManager::ActivateApplication` (packaged
  `Family!App` IDs), falling back to `ShellExecuteExW("shell:AppsFolder\<id>")`. Reveal is
  Rune's `Tx::reveal_path` (`SHOpenFolderAndSelectItems`).
- Links: `url_open` uses `ShellExecuteExW` (`launch_macos_ffi::shell_open`), because Rune's
  `Tx::open_url` takes only `http`, `https` and `mailto`. A link must name a scheme (so it is
  never read as a program or a drive path). A quicklink's application is an `.exe` path or an
  App Paths name (`chrome.exe`); the target is passed as its one quoted argument.
