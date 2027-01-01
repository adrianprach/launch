# Launch

A small, fast launcher written in Rust with [Rune](https://github.com/anomalyco/rune). It runs on macOS, and on Linux (work in progress): Arch + [Hyprland](https://hypr.land/), and Ubuntu/Debian with GNOME. Think Raycast, but local-only: no account, no sync, no telemetry, and it doesn't phone home. It sits at zero CPU when idle and never spawns child processes.

The only network calls are three features you have to turn on yourself: currency rates (from the European Central Bank, plus ExchangeRate-API for the currencies ECB doesn't publish), Quick AI talking to an endpoint you configure, and asking GitHub once a day whether a newer Launch is out. All are off by default.

MIT licensed.

> **Heads up:** this is a passion project I build in my spare time. It's free, there's nothing to buy, and it's still rough around the edges. Expect bugs and unpolished corners. Issues and PRs are welcome.

## What it does

Hit `Option+Space` and start typing.

- **Apps**: fuzzy search, opens on Enter.
- **System Settings** (macOS): jump straight to a pane or section: `wifi`, `night shift`, `full disk access`, `ssh`.
- **Calculator**: `20% of 150`, `10 km in miles`, `0xff to bin`, `sqrt(144)`. With currency conversion turned on, `100 usd to eur`, `2m vnd to usd`, `100k dong in usd`, `₹500 to thb` too.
- **Dates and time**: `next friday`, `days until dec 25`, `in 2h 30m`, `time in tokyo`, `now in london + 14h`, `10am to 5:30pm` (how long between two times). Type `calendar` for a month view.
- **Dictionary** (Define Word): look a word up offline, misspelt or not. macOS uses the dictionaries you've enabled in Dictionary.app; Linux reads StarDict dictionaries.
- **My Schedule**: today's and upcoming Calendar events (read-only).
- **Emoji & symbols**: search and paste emoji by name or category.
- **Quick AI**: ask any OpenAI-compatible endpoint (OpenAI, OpenRouter, Ollama, LM Studio…) and keep a local, searchable chat history. Opt-in.
- **Clipboard history** (`Option+Shift+V`): the last 500 items, searchable and pinnable. Password managers are skipped. Enter pastes straight into the app you were using.
- **Snippets**: text with placeholders like `{date}` and `{clipboard}`, plus optional keyword expansion and hotkeys.
- **Quicklinks**: saved URL templates and `!bang` web searches.
- **Notes**: a floating sticky note on a hotkey.
- **System Monitor / Kill Process / Open Ports**: see what's using CPU and memory, quit apps, and find and stop whatever is listening on a port.
- **Spaces** (with [yabai](https://github.com/koekeishiya/yabai)): your desktops and their windows at a glance, grouped by display. Go to a window or a desktop, send windows between desktops with `Ctrl+1`–`9` or by dragging, and rearrange a desktop's tiling: drag windows beside or onto each other, drag split lines, and rotate, flip or balance.
- **Caffeinate**: keep the Mac awake for a while.
- **Displays**: brightness, contrast, gamma and colour temperature of every connected display, built in, with no other app or tool needed. Shows brightness at first; ⌘E (Ctrl+E on Windows and Linux) brings in the other settings, and Launch remembers which you use. Uses the monitor's own controls (DDC/CI) where they answer, and dims in software where they don't. On Linux the monitor's controls need access to `/dev/i2c-*` (the `i2c-dev` module and the `i2c` group), and the software part needs GNOME or a compositor with `wlr-gamma-control`, such as Hyprland. Intel Macs get the software part only.
- **Virtual notch**: status, toasts, volume and brightness, and a now-playing card for Music, Spotify and YouTube Music in a browser, drawn around the camera notch.

It also ships with a few themes and can load any Ghostty theme, or follow your Ghostty config. On Linux, **Match system appearance** follows your desktop's own colours and changes with them: a palette in your Hyprland config, pywal, your terminal, GTK and others. It also takes your GTK font and your terminal's background opacity. You can bring over snippets and quicklinks from Raycast's JSON exports.

Everything lives in `~/Library/Application Support/Launch`.

### See it in action

Short clips of the real launcher:

| | |
|---|---|
| ![Answers: math, units, currency and dates](docs/demos/answers.gif) | ![Clipboard history](docs/demos/clipboard.gif) |
| ![Snippets](docs/demos/snippets.gif) | ![Dictionary](docs/demos/define.gif) |
| ![Emoji & symbols](docs/demos/emoji.gif) | ![System Monitor](docs/demos/system.gif) |
| ![Open Ports](docs/demos/ports.gif) | ![Themes](docs/demos/themes.gif) |

They're recorded headless with sample data and framed with [fframes](https://github.com/dmtrKovalenko/fframes); [demos/](demos/) has the scripts to make them again.

### Permissions

Pasting into other apps and snippet keyword expansion need **Accessibility**, and keyword expansion also needs **Input Monitoring**. My Schedule can read your **Calendar**. Run **Set Up Permissions** from the launcher (or open Settings → Permissions) and click **Allow All**: Launch asks for everything at once and shows each one's status, so you only have to switch Launch on in each list. If a permission stops working after an update, remove Launch from that list in **System Settings → Privacy & Security** and add it again.

### Spaces and yabai

Spaces needs [yabai](https://github.com/koekeishiya/yabai) installed and running (`brew install koekeishiya/formulae/yabai`, then `yabai --start-service`). Launch talks to it over yabai's own local socket (`/tmp/yabai_$USER.socket`). It never runs the `yabai` command and needs no extra permission. The maps are drawn from window positions with app icons, so no Screen Recording either.

With SIP on, going to another desktop needs yabai 7.1.19 or later, and moving windows between desktops needs 7.1.25 or later. New Desktop and Remove Desktop need yabai's scripting addition; without it Launch shows yabai's reason. Full-screen apps' desktops can't be rearranged or receive windows.

## Install

### macOS

Grab the latest `.dmg` from [Releases](https://github.com/adrianprach/launch/releases), open it, and drag Launch into Applications.

The app isn't signed or notarized (that needs a paid Apple developer account), so macOS will block it the first time. To open it anyway:

- Try opening it once, then go to **System Settings → Privacy & Security** and click **Open Anyway**, or
- If macOS says the app is "damaged", run `xattr -dr com.apple.quarantine /Applications/Launch.app` in Terminal.

You only need to do this once. Launch lives in the menu bar; press `Option+Space` to bring it up.

### Linux

One line installs it on Arch (pacman) and Debian/Ubuntu (apt), x86_64 and aarch64:

```bash
curl -fsSL https://raw.githubusercontent.com/adrianprach/launch/main/packaging/linux/install.sh | bash
```

The old `install-arch.sh` link still works.

That builds from source. To skip the build (x86_64; Arch, Ubuntu 24.04+ or Debian 13+), download `Launch-<version>-linux-x86_64.tar.gz` from [Releases](https://github.com/adrianprach/launch/releases) when the release has one, then:

```bash
tar xzf Launch-*-linux-x86_64.tar.gz
./Launch-*-linux-x86_64/packaging/linux/install.sh
```

#### Ubuntu / Debian (GNOME)

Ubuntu 24.04 LTS or later (26.04 recommended), Debian 13 or later, on a Wayland session. The script:

1. Installs the missing build and runtime packages with `sudo apt-get install` (it asks first), including `rustup` (Debian's own Rust is too old for the pinned toolchain; on a release without a `rustup` package, install it from [rustup.rs](https://rustup.rs) first).
2. Builds and installs `~/.local/bin/launch`, the desktop entry and the icon, and adds Launch to `~/.config/autostart`.
3. Sets up the hotkey. GNOME 48 and later (Ubuntu 25.04+) ask once to allow Launch's shortcuts when it starts. On older GNOME it adds custom shortcuts (Alt+Space, Alt+Shift+V, Alt+Shift+S) that run `launch --toggle` and friends. Alt+Space opens GNOME's window menu by default; the script offers to free it. `LAUNCH_NO_DESKTOP_SETUP=1` skips this step.

What's different on GNOME: apps start through your session's systemd and links through the desktop portal. Clipboard history saves what's on the clipboard each time Launch opens, because GNOME doesn't share each copy with apps. Pasting copies the item and you press Ctrl+V. The notch panel and the Hyprland commands aren't available.

#### Arch Linux (Hyprland)

Hyprland first.

What the script does:

1. Installs the missing build and runtime packages with `sudo pacman -S --needed` (it asks first). If updates are already pending it runs `pacman -Syu` instead, because Arch doesn't support partial upgrades. Nothing is installed if you already have everything.
2. Uses your Rust toolchain if you have one (including one from rustup.rs in `~/.cargo`), otherwise installs `rustup`. The pinned toolchain comes from `rust-toolchain.toml`.
3. Clones `main` into `~/.cache/launch-src` and builds a release binary (a few minutes the first time).
4. Installs `~/.local/bin/launch`, the desktop entry `dev.launch.app.desktop` and the icon, then prints the Hyprland binds.

Then:

- If `~/.local/bin` wasn't on your `PATH`, the script adds it to your shell's startup file (`~/.bashrc`, `~/.zshrc` or fish `conf.d`; `LAUNCH_NO_PATH=1` skips this). Open a new terminal before running `launch`. The binds it prints always use the full path, which works whatever `PATH` Hyprland has.
- Add the key binds, autostart and window rule to your Hyprland config. On Hyprland 0.57+ (`~/.config/hypr/hyprland.lua`), the installer saves this with your path filled in, so one line is enough: `dofile(os.getenv("HOME") .. "/.local/share/launch/hyprland.example.lua")`. Or copy what you want from it:

  ```lua
  -- The full path, because Hyprland's PATH usually lacks ~/.local/bin.
  local launch = os.getenv("HOME") .. "/.local/bin/launch"

  hl.bind("ALT + SPACE", hl.dsp.exec_cmd(launch .. " --toggle"), { description = "Launch" })
  hl.bind("ALT + SHIFT + V", hl.dsp.exec_cmd(launch .. " --clipboard"), { description = "Launch: clipboard history" })
  hl.bind("ALT + SHIFT + S", hl.dsp.exec_cmd(launch .. " --snippets"), { description = "Launch: snippets" })
  hl.bind("ALT + SHIFT + P", hl.dsp.exec_cmd(launch .. " --panel"), { description = "Launch: panel" })

  -- Start with the session.
  hl.on("hyprland.start", function()
      hl.exec_cmd(launch)
  end)

  -- The launcher draws its own rounded panel: float it centred, without Hyprland's border, shadow
  -- or animation. The title keeps Launch's Settings and Notes windows out of the rule.
  hl.window_rule({
      name = "launch-panel",
      match = { class = "^dev\\.launch\\.app$", title = "^Launch$" },
      float = true,
      center = true,
      pin = true,
      border_size = 0,
      no_shadow = true,
      no_anim = true,
  })
  ```

  Older `hyprland.conf` syntax is in [packaging/linux/hyprland-binds.example.conf](packaging/linux/hyprland-binds.example.conf).
- Launch also gives the running Hyprland what an app can't do by itself on Wayland, without touching your config files:
  - The sticky note always floats, opens where you left it and comes to the workspace you're on. `launch --notes` shows or hides it.
  - Hotkeys you set in Launch's Settings are bound in Hyprland. Keys your own config binds stay yours.
  - Snippet keywords expand as you type once you turn on **Settings → Snippets → Let Hyprland watch for keywords**. The matching runs inside Hyprland; Launch only hears which keyword was typed.
  - **Hyprland Settings** in Launch changes gaps, borders, blur, mouse and more with ← and →. Launch sets your changes again when it starts, and can go back to your config or copy a line for it.
  - **Wallpapers** shows previews of the images in your wallpaper folder and sets one through `awww` or `hyprpaper`, on the monitors whose shape it suits. **Next Wallpaper** moves every monitor on to another image.
- Start `launch &` once (it starts by itself from the next login) and press Alt+Space.

Optional extras: `hyprpolkitagent` (Shut Down / Restart ask for your password while another session is open), `hyprsunset` (night light), `hyprpaper` or `awww` (wallpapers), a StarDict dictionary such as `stardict-wordnet` from the AUR or files in `~/.local/share/stardict/dic` (Define Word), `hyprlock` / `hypridle` (lock screen).

Run the same line again to update. Settings for the script:

| Variable | Effect |
| --- | --- |
| `LAUNCH_REF=dev` | Build another branch, tag or commit (default `main`) |
| `LAUNCH_PREFIX=/path` | Install somewhere other than `~/.local` |
| `LAUNCH_SRC=/path/to/clone` | Build an existing checkout instead of cloning |
| `LAUNCH_SKIP_DEPS=1` | Don't install packages (pacman / apt) |
| `LAUNCH_NO_DESKTOP_SETUP=1` | GNOME: no autostart entry or shortcuts |
| `LAUNCH_NO_UPGRADE=1` | Arch: never upgrade the system, even when updates are pending |

For example: `curl -fsSL …/install.sh | LAUNCH_REF=dev bash`. From a clone: `./packaging/linux/install.sh`.

If pacman reports `404` for some packages, your package list is out of date: run `sudo pacman -Syu` (or refresh `/etc/pacman.d/mirrorlist`) and run the installer again.

Data lives in `~/.local/share/launch`.

### Updates

Turn on **Settings → About → Check for updates** (off by default) and Launch asks GitHub once a day whether a newer release is out. If there is one, the home screen says so: pick **Update**, or **Later** to hide it until the next release. Typing `update` finds it too. Nothing is installed until you pick it.

On Linux, Launch then downloads the release, checks it against GitHub's SHA-256 checksum, replaces its own executable and restarts. The old version stays in `~/.local/share/launch/launch-previous`. Only the program is replaced; run `install.sh` again if you want the newest desktop entry and example files. If Launch can't replace itself (it was installed as a system package, or is a development build), and on macOS and Windows, it opens the release page instead.

### Windows

Windows 10 (22H2) or 11, x64. Grab the latest `.msi` from [Releases](https://github.com/adrianprach/launch/releases) and run it. It installs for your user only (no admin prompt) into `%LOCALAPPDATA%\Programs\Launch` and adds a Start Menu entry. The installer isn't code-signed yet, so SmartScreen may warn the first time: click **More info → Run anyway**.

Launch lives in the tray; press `Alt+Space` to bring it up. Data lives in `%APPDATA%\Launch`.

#### From source

You need [Git](https://git-scm.com/download/win), [Rust](https://rustup.rs) (`winget install Rustlang.Rustup`) and the Visual Studio Build Tools with the **Desktop development with C++** workload (`winget install Microsoft.VisualStudio.2022.BuildTools`). The script builds a release `launch.exe`, quits the running Launch, installs it to `%LOCALAPPDATA%\Programs\Launch` (the MSI's folder), adds a Start Menu shortcut the first time and starts it.

PowerShell:

```powershell
git clone https://github.com/adrianprach/launch.git
cd launch
powershell -ExecutionPolicy Bypass -File scripts\update-app.ps1
```

Command Prompt (cmd):

```bat
git clone https://github.com/adrianprach/launch.git
cd launch
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\update-app.ps1
```

Run the last line again after `git pull` to update. Options: `-Background` (start in the tray without opening the window), `-NoLaunch`, `-SkipBuild`, `-Dest <dir>`. More in [docs/windows.md](docs/windows.md).

## Build

You need the Rust toolchain pinned in `rust-toolchain.toml`.

```bash
cargo build --release -p launch-app
./target/release/launch
```

Before sending changes, run:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --release
```

Point `LAUNCH_DATA_DIR` at a temp folder while developing so you don't touch your real data.

macOS ties Accessibility and Input Monitoring to the app's signature, and ad-hoc signatures change on every build. Run `./scripts/make-signing-cert.sh` once to create a local signing certificate; `build-app.sh` and `update-app.sh` then use it automatically and your permissions survive rebuilds.

## Packaging

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin   # once
./scripts/build-app.sh        # universal Launch.app (--host-only is faster)
./scripts/make-dmg.sh         # .dmg, .zip and SHA256SUMS.txt
./scripts/update-app.sh       # build and replace /Applications/Launch.app
```

Builds are ad-hoc signed by default. To sign and notarize, set `LAUNCH_SIGN_IDENTITY`, plus either `LAUNCH_NOTARY_PROFILE` or `APPLE_ID` / `APPLE_TEAM_ID` / `APPLE_APP_PASSWORD`.

Pushing a `v*` tag runs the release workflow. It signs when these repo secrets are set: `MACOS_CERT_P12_BASE64`, `MACOS_CERT_PASSWORD`, `APPLE_ID`, `APPLE_TEAM_ID`, and `APPLE_APP_PASSWORD`. Without them you get an unsigned build.

## Layout

| Crate | What's in it |
|---|---|
| `core` | shared types, preferences, themes, Ghostty theme parsing, Raycast import parsing |
| `search` | app catalog, fuzzy matching, calculator and currency rates, date engine, emoji, dictionary queries |
| `ai` | Quick AI: streaming OpenAI-compatible client, API key storage, chat history |
| `clipboard`, `snippets`, `notes`, `quicklinks` | one crate per feature, no UI |
| `macos-ffi` | the only crate allowed `unsafe`, kept to a short, audited list of system calls |
| `app` | the UI, Settings window, notch and menu-bar icon, and the yabai socket client behind Spaces (macOS) |

Every crate except `macos-ffi` forbids `unsafe`. `macos-ffi` covers notch hover tracking, screen/Space notifications, output volume, read-only CPU/memory and socket counters, Dictionary Services, read-only EventKit, Accessibility tab titles, display brightness and colour, and keeping focus on Hyprland. Each `unsafe` block carries a `// SAFETY:` comment; [AGENTS.md](AGENTS.md) lists everything that's allowed and why.

## Credits and acknowledgements

Launch stands on a lot of other people's work. Thank you.

**Design and ideas**

- [Raycast](https://www.raycast.com): the overall launcher model — command list, action panel, snippets, quicklinks, clipboard history — and the JSON export format Launch can import. Launch isn't affiliated with Raycast.
- [Ghostty](https://ghostty.org) by Mitchell Hashimoto: Launch reads Ghostty's theme and config format, so any Ghostty theme works here.
- [Tokyo Night](https://github.com/enkia/tokyo-night-vscode-theme) by enkia: the default theme's palette.
- [Rosé Pine](https://rosepinetheme.com) and [Catppuccin](https://catppuccin.com): the bundled Rosé Pine and Catppuccin Mocha palettes.
- [Hyprland](https://hypr.land): the cyan-to-green border behind the Hypr Aurora theme.
- [Orchis](https://github.com/vinceliuice/Orchis-theme) by vinceliuice: the GTK theme behind Orchis Dark's colours.
- [iTerm2-Color-Schemes](https://github.com/mbadolato/iTerm2-Color-Schemes): the bundled Adventure palette, and the theme collection Ghostty ships.
- Night City: a cyberpunk palette in the spirit of CD PROJEKT RED's *Cyberpunk 2077*. Not affiliated.
- Apple's Dynamic Island: the idea of living status around the camera housing, behind the virtual notch.
- [DuckDuckGo](https://duckduckgo.com) `!bangs`: the syntax behind Launch's web-search shortcuts.

**Built with**

- [Rune](https://github.com/anomalyco/rune): the UI framework everything is drawn with.
- [objc2](https://github.com/madsmtm/objc2) and the `objc2-*` framework crates: safe Rust bindings to AppKit, Foundation, CoreGraphics, CoreAudio, EventKit and friends.
- [nucleo](https://github.com/helix-editor/nucleo) (from the Helix editor): fuzzy matching.
- [fend](https://github.com/printfn/fend): the calculator and unit conversions.
- [jiff](https://github.com/BurntSushi/jiff): dates, times and time zones.
- [emojis](https://github.com/rossmacarthur/emojis): emoji names and categories, from Unicode's data.
- [ureq](https://github.com/algesten/ureq): the small HTTP client behind currency rates, Quick AI and the update check.
- [image](https://github.com/image-rs/image), [blake3](https://github.com/BLAKE3-team/BLAKE3), [sha2](https://github.com/RustCrypto/hashes), [flate2](https://github.com/rust-lang/flate2-rs), [tar](https://github.com/alexcrichton/tar-rs), [serde](https://serde.rs) and [serde_json](https://github.com/serde-rs/json).
- [JetBrains Mono](https://www.jetbrains.com/lp/mono/) for monospaced text, when installed.

**Data and integrations**

- [European Central Bank](https://www.ecb.europa.eu/stats/policy_and_exchange_rates/euro_reference_exchange_rates/html/index.en.html) euro reference rates, for currency conversion.
- [Rates By Exchange Rate API](https://www.exchangerate-api.com), for the currencies ECB doesn't publish.
- [BetterDisplay](https://github.com/waydabber/BetterDisplay) by waydabber: its integration API powers the notch brightness slider.
- Apple Music and Spotify, through their standard Apple Events, for the now-playing card.

All trademarks belong to their owners. If you see your work here and want it credited differently, or I've missed you, please open an issue.
