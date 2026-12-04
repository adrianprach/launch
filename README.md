# Launch

A small, fast launcher written in Rust with [Rune](https://github.com/anomalyco/rune). It runs on macOS for now; Windows and Linux are on the list. Think Raycast, but local-only: no account, no sync, no telemetry, and it doesn't phone home. It sits at zero CPU when idle and never spawns child processes.

MIT licensed.

> **Heads up:** this is a passion project I build in my spare time. It's free, there's nothing to buy, and it's still rough around the edges. Expect bugs and unpolished corners. Issues and PRs are welcome.

## What it does

Hit `Option+Space` and start typing.

- **Apps**: fuzzy search, opens on Enter.
- **Calculator**: `20% of 150`, `10 km in miles`, `0xff to bin`, `sqrt(144)`.
- **Dates and time**: `next friday`, `days until dec 25`, `in 2h 30m`, `time in tokyo`, `now in london + 14h`. Type `calendar` for a month view.
- **Clipboard history** (`Option+Shift+V`): the last 500 items, searchable and pinnable. Password managers are skipped.
- **Snippets**: text with placeholders like `{date}` and `{clipboard}`, plus optional keyword expansion and hotkeys.
- **Quicklinks**: saved URL templates and `!bang` web searches.
- **Notes**: a floating sticky note on a hotkey.
- **Caffeinate**: keep the Mac awake for a while.
- **Virtual notch**: status and toasts drawn around the camera notch.

It also ships with a few themes and can load any Ghostty theme, or follow your Ghostty config. You can bring over snippets and quicklinks from Raycast's JSON exports.

Everything lives in `~/Library/Application Support/Launch`.

## Install

Grab the latest `.dmg` from [Releases](https://github.com/adrianprach/launch/releases), open it, and drag Launch into Applications.

The app isn't signed or notarized (that needs a paid Apple developer account), so macOS will block it the first time. To open it anyway:

- Try opening it once, then go to **System Settings → Privacy & Security** and click **Open Anyway**, or
- If macOS says the app is "damaged", run `xattr -dr com.apple.quarantine /Applications/Launch.app` in Terminal.

You only need to do this once. Launch lives in the menu bar; press `Option+Space` to bring it up.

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
| `core` | shared types, preferences, themes, Raycast import parsing |
| `search` | app catalog, fuzzy matching, calculator, date engine |
| `clipboard`, `snippets`, `notes`, `quicklinks` | one crate per feature, no UI |
| `macos-ffi` | the only crate allowed `unsafe`, kept to a few AppKit calls |
| `app` | the UI, Settings window and menu-bar icon |

Every crate except `macos-ffi` forbids `unsafe`. `macos-ffi` only does notch hover tracking and screen/Space change notifications, and each `unsafe` block carries a `// SAFETY:` comment.
