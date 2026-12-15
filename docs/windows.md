# Building and testing Launch on Windows

This guide covers a real Windows 10 22H2 or Windows 11 machine, x64 or Arm64. The Windows port
lives on the `windows-support` branch. [windows-port.md](windows-port.md) has its rules and
decisions.

## Prerequisites

1. **Git for Windows**: `winget install Git.Git`. The repo's `.gitattributes` keeps LF line
   endings in the checkout, so the Git setting for line endings doesn't matter.
2. **Visual Studio 2022 Build Tools** with the **Desktop development with C++** workload. It
   brings the MSVC compiler and linker, the assembler and a **Windows 10/11 SDK** (`rc.exe`,
   which `crates/app/build.rs` uses to embed the icon and version info in `launch.exe`):

   ```powershell
   winget install Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   ```

   On an Arm64 PC, also tick **MSVC v143 ARM64/ARM64EC build tools** in the Visual Studio
   Installer.
3. **Rust through rustup**: `winget install Rustlang.Rustup`, then open a new terminal.
   `rust-toolchain.toml` pins the toolchain (currently **1.99.1** with clippy and rustfmt),
   and rustup installs it the first time you run `cargo` in the repo. `rustup show` inside
   the repo should list it as active.

## Get the code

```powershell
git clone https://github.com/adrianprach/launch.git
cd launch
git checkout windows-support
```

## Build and run

```powershell
cargo run --release -p launch-app
```

The exe is `target\release\launch.exe`, and `cargo build --release -p launch-app` builds it
without starting it. On Arm64 Windows, rustup picks the native `aarch64-pc-windows-msvc`
toolchain, so the same commands work.

For a run that can't touch your real data, point Launch at a scratch folder:

```powershell
$env:LAUNCH_DATA_DIR = Join-Path $env:TEMP "launch-dev"
cargo run --release -p launch-app
```

To keep an installed copy up to date with this checkout, run the update script. It builds,
quits the running Launch, copies `launch.exe` to `%LOCALAPPDATA%\Programs\Launch` (the MSI's
folder), adds a Start Menu shortcut the first time and starts the new build:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\update-app.ps1   # -NoLaunch, -SkipBuild, -Background, -Dest <dir>
```

## Where data lives

- Normally `%APPDATA%\Launch` (`C:\Users\<you>\AppData\Roaming\Launch`): settings, recents,
  snippets, quicklinks, notes, Quick AI history and logs. Clipboard history is in
  `%APPDATA%\Launch\clipboard`.
- `LAUNCH_DATA_DIR` overrides it completely. Tests and dev runs should always set it.
- To start from scratch, quit Launch from the tray and delete `%APPDATA%\Launch`.

## Checks and tests

```powershell
$env:LAUNCH_DATA_DIR = Join-Path $env:TEMP ("launch-test-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $env:LAUNCH_DATA_DIR | Out-Null

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features launch-app/tooling -- -D warnings
cargo test --workspace --release
```

CI runs the same commands on `windows-latest` (the `windows` job in
`.github/workflows/ci.yml`) and uploads `launch.exe` as the `launch-windows-x86_64` artifact.
The `windows-arm64` job builds `launch-windows-aarch64` on GitHub's Arm64 runner. Either one
can be downloaded from the run's summary page for testing.

## Cross-checking from a Mac

`scripts/check-windows.sh` type-checks the whole workspace for Windows from macOS. It only
checks and doesn't link, so it catches compile errors and lints, not runtime bugs:

```bash
rustup target add x86_64-pc-windows-msvc   # once
brew install llvm                          # once
scripts/check-windows.sh check             # cargo check
scripts/check-windows.sh clippy            # clippy -D warnings, both feature sets
```

The icon/version resource step in `build.rs` runs only on a Windows host, so the cross-check
skips it.

## Packaging

Releases (`.github/workflows/release.yml`, on a `v*` tag) add the following to the GitHub
Release that the macOS job creates:

- `Launch-<version>-windows-x86_64.zip`, a portable build: `launch.exe`, `README.md`,
  `LICENSE`.
- `Launch-<version>-windows-x86_64.msi`, a per-user installer (no admin prompt). It installs
  to `%LOCALAPPDATA%\Programs\Launch` and adds a Start Menu shortcut. It's built by
  `cargo-wix` from `crates/app/wix/main.wxs`.
- `SHA256SUMS-windows.txt`.

To build the MSI locally:

```powershell
winget install WiXToolset.WiXToolset --version 3.14.1   # WiX v3; cargo-wix needs candle/light
cargo install cargo-wix --version 0.3.9 --locked
cargo build --release -p launch-app
cargo wix --package launch-app --no-build --nocapture
# -> target\wix\launch-app-<version>-x86_64.msi
```

**Signing** is optional. When the repository secrets `WINDOWS_CERT_PFX_BASE64` (the .pfx,
base64-encoded) and `WINDOWS_CERT_PASSWORD` are set, the release job signs `launch.exe` and
the MSI with `signtool`. `WINDOWS_TIMESTAMP_URL` is optional and defaults to DigiCert's
timestamp server. Without the secrets the steps are skipped and the files ship unsigned, so
SmartScreen shows "Windows protected your PC" on first run: click **More info → Run anyway**.

**Package managers**: `packaging/winget/` (version, installer and locale manifests) and
`packaging/scoop/launch.json` are templates. For winget, set the version and fill the MSI
SHA256 and ProductCode for each release, or run
`wingetcreate update AdrianPrach.Launch --version <v> --urls <msi url>`, then submit to
microsoft/winget-pkgs. The Scoop manifest's `checkver`/`autoupdate` read the latest GitHub
release and take the hash from `SHA256SUMS-windows.txt`, so only the first version needs a
hand-filled hash. It can live in your own bucket repo.

## Manual test checklist

Run a release build (`cargo run --release -p launch-app`, a CI artifact, or the MSI/ZIP) and
work through the list. Note anything that fails along with the Windows version, and whether
it's x64 or Arm64.

**Launcher**
- [ ] **Alt+Space** shows the launcher, and it takes keyboard focus straight away (typing
      goes into the search field). Alt+Space again, Esc, or clicking another window hides
      it. There's no taskbar button and no Alt+Tab entry.
- [ ] **Search**: typing filters apps, commands, snippets and quicklinks as you type. Arrow
      keys move the selection and Enter runs the selected item.
- [ ] **Launching apps**: a classic Start Menu app (Notepad, an installed program from a
      `.lnk`) and a **Store app** (Calculator, Settings, Windows Terminal) both open, with no
      console window flashing up.
- [ ] **App icons** look right for Start Menu apps and Store apps, and stay sharp at 100 %
      and at 150 %+ display scaling.
- [ ] **Resizing**: dragging the launcher's left or right edge changes its width, the width
      stays within sensible limits, and it's remembered after a restart.

**Built-in results**
- [ ] **Calculator**: `2+2*3`, `sqrt 16`, `10 km in miles`.
- [ ] **Currency** (after turning on rates in Settings): `100 usd to eur`.
- [ ] **World clock**: `time in usa`, `time in london`, `time in tokyo` show the right local
      times (this uses the time zone data bundled for Windows).
- [ ] **Emoji**: search for an emoji and paste it into Notepad.

**Clipboard and paste**
- [ ] **Clipboard history** (Alt+Shift+V): copy text and an image in other apps, and they show
      up in the history.
- [ ] Pasting an entry into **Notepad** inserts it.
- [ ] Pasting into an **admin (elevated) terminal** can't type into it (Windows blocks input
      into elevated windows). Expect the copy-only fallback: the entry is on the clipboard,
      so Ctrl+V pastes it by hand, and Launch doesn't hang or crash.
- [ ] **Snippets** (Alt+Shift+S or from search): a snippet pastes into Notepad, with its
      placeholders filled in.

**System**
- [ ] **System Monitor** shows live CPU and memory figures and a process list.
- [ ] **Open Ports** lists listening ports along with the process that owns each one.
- [ ] **Caffeinate** keeps the PC from sleeping while it's on (check with
      `powercfg /requests` in a terminal), and normal sleep comes back when it's turned off
      or Launch quits.
- [ ] **Lock** locks the session and **Sleep** puts the PC to sleep.
- [ ] **Volume**: changing it from Launch moves the Windows volume slider, and the other way
      round.
- [ ] **Brightness** works on a laptop's built-in screen. On an external monitor it does
      nothing, without errors.

**Notch island and media**
- [ ] With **Spotify** playing, the island shows the title, artist and artwork, and
      play/pause, next and previous work.
- [ ] The same with **YouTube Music** in Edge or Chrome.

**App lifecycle**
- [ ] The **tray icon** shows Launch's icon (adapting to light/dark taskbar themes), and its
      menu opens Launch, opens Settings and quits.
- [ ] **Single instance**: launching `launch.exe` manually opens Launch cleanly; running it
      a second time activates the already-running instance rather than starting a duplicate
      tray icon.
- [ ] **Native pickers**: choosing folders or files in Settings / Quicklinks opens a Windows
      picker without closing the app underneath it.
- [ ] **Launch at login**: turn it on in Settings, sign out and back in, and Launch is
      running. Turn it off and it no longer starts. It's listed in Task Manager → Startup
      apps.
- [ ] **Settings persistence**: change the theme, a hotkey and a toggle, quit from the tray,
      start again, and the changes are still there (in `%APPDATA%\Launch`, or
      `LAUNCH_DATA_DIR` if set).
- [ ] **Quick AI** (after setting an endpoint and key in Settings): a question streams an
      answer, and the chat shows up in history after a restart.

**Packaging** (on a release build)
- [ ] `launch.exe` → Properties → Details shows the product name "Launch" and the release
      version, and Explorer shows the Launch icon.
- [ ] The MSI installs without an admin prompt into `%LOCALAPPDATA%\Programs\Launch`, adds a
      Start Menu entry "Launch", upgrades in place when a newer MSI is installed, and is
      removed cleanly from Settings → Apps. Data in `%APPDATA%\Launch` is kept.
- [ ] The portable ZIP runs from any folder.
