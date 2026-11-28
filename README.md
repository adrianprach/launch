# Launch

A fast, open-source (MIT), local-first macOS launcher written in pure Rust and [Rune](https://github.com/anomalyco/rune), designed for minimal RAM, zero idle CPU, and zero runtime child processes.

## Current Capabilities

- **Instant Accessory Panel & App Search:** `Option+Space` global shortcut, cursor-display placement, fuzzy matching via `nucleo-matcher`, lazy bounded app-icon cache, virtualized results, and `NSWorkspace` launches with zero child processes.
- **Pure-Rust Calculator (`fend-core`):** Arithmetic, percentages (`20% of 150`, `15% off 80`), unit conversions (`10 km in miles`, `72 F to C`), base conversions (`0xff to bin`), math functions/constants (`sqrt(144)`, `pi`), and a 5 ms interrupt guard so runaway inputs never stall typing. Strict input gating prevents hijacking app names or codes like `2fa`, `safari`, or `mp3`.
- **Natural-Language Calendar, Dates & Offline World Clock (`jiff`):**
  - Relative dates and ranges: `today`, `tomorrow`, `next week`, `last week`, `this weekend`, `next month`, `end of month`, `end of year`.
  - Weekdays & offsets: `next monday`, `last wednesday`, `in 2 weeks`, `in 2h 30m`, `10 business days from now`, `today + 2 weeks`, `dec 25 - 2 weeks`.
  - Countdowns & diffs: `days until dec 25`, `weeks until 2027-01-01`, `business days until dec 4`, `dec 25 - today`.
  - Inline mini-calendar preview: `calendar`, `december 2026`, `jan 2027`, plus live highlighted date/week/weekend grids alongside date answers.
  - Timestamps & world clock: `week number`, `day of year`, `unix`, `epoch 1700000000`, `time in tokyo`, `time in london`.
- **Clipboard History (100% Local):** Demand-driven pasteboard watcher (`Option+Shift+V`, `Cmd+Shift+V`, or search `"clipboard"`) rotating the last 500 items under `~/Library/Logs/Launch/clipboard`, with fuzzy search, type filters (`ALL`/`PIN`/`TXT`/`URL`/`IMG`/`FILE`), image thumbnail preview, pin/delete, `Cmd+1..9` quick-copy, Finder file-copy dedupe, and concealed/password-manager exclusion.
- **Snippets & Custom Shortcuts (100% Local):** Local `snippets.json` under `~/Library/Application Support/Launch` with fuzzy & keyword search, dynamic placeholders (`{date}`, `{time}`, `{clipboard}`, `{uuid}`, `{cursor}`, `{argument name="..." default="..."}`, `{link text="..." url="..."}`), demand-driven macOS keyword auto-expansion (starts only when ≥1 snippet defines a keyword, preserves user clipboard), per-snippet global shortcuts, and live Blueprint shortcut recorders in Settings.
- **Privacy & Footprint:** Zero cloud sync, zero telemetry, zero background network calls, single native process.

## UI Blueprint & Architecture

Launch uses a draft-table **Blueprint** aesthetic (`Blueprint` dark cyanotype default, `Vellum` light drafting paper, `System`, `Graphite`, `Paper`), with hairline vector grid lines, corner registration marks, and ASCII/monospace metadata badges:

```text
+-----------------------------------------------------------------------+
| >  2400 * 1.15                                            [BLUEPRINT] |
+-----------------------------------------------------------------------+
| +-------------------------------------------------------------------+ |
| | [MATH] 2760                                        [Enter] Copy   | |
| | Evaluation · f64                                                  | |
| +-------------------------------------------------------------------+ |
| >  [Theme] Theme: Vellum                             Light · Paper    |
|    [App]   Calculator                                /System/Apps     |
+-----------------------------------------------------------------------+
| 167 / 167 apps | Cmd+Shift+T Cycle Theme · Cmd+, Settings · Enter Run |
+-----------------------------------------------------------------------+

  crates/core      Item / Action / AnswerCard / UserPrefs & DataDir
  crates/search    macOS app catalog + nucleo + fend-core + jiff calendar
  crates/app       Rune accessory launcher, live theme engine, Settings
```

## Build & Run

Requires the pinned Rust toolchain in [`rust-toolchain.toml`](./rust-toolchain.toml) (`1.99.1`):

```bash
# Run tests and lints
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --release

# Build and run Launch in accessory (menu-bar) mode
cargo build --release -p launch-app
./target/release/launch

# Headless snapshot / accessibility inspection (with tooling feature)
cargo run --release --features launch-app/tooling -p launch-app -- --window launcher --scene calendar --snap target/snaps/calendar.png
```
