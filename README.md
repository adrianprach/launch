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
- **Clipboard History (100% Local):** Demand-driven pasteboard watcher (`Option+Shift+V`, `Cmd+Shift+V`, or search `"clipboard"`) rotating the last 500 items under `~/Library/Logs/Launch/clipboard`, with fuzzy search, a type filter dropdown (All, Pinned, Text, Links, Images, Files), detail preview with Information metadata, `⌘K` actions (pin/unpin, copy/paste, delete), `Cmd+1..9` quick-copy, Finder file-copy dedupe, and concealed/password-manager exclusion.
- **Snippets & Custom Shortcuts (100% Local):** Local `snippets.json` under `~/Library/Application Support/Launch` with fuzzy & keyword search, dynamic placeholders (`{date}`, `{time}`, `{clipboard}`, `{uuid}`, `{cursor}`, `{argument name="..." default="..."}`, `{link text="..." url="..."}`), demand-driven macOS keyword auto-expansion (starts only when ≥1 snippet defines a keyword, preserves user clipboard), per-snippet global shortcuts, and live shortcut recorders in Settings.
- **Privacy & Footprint:** Zero cloud sync, zero telemetry, zero background network calls, single native process.

## UI Design & Architecture

Launch uses a clean, Raycast-style interface (superseding the earlier Blueprint aesthetic) driven by a **Ghostty-compatible theme engine** — see [`docs/plan/10-ui-settings-themes.md`](./docs/plan/10-ui-settings-themes.md) for the full design specification.

- **Ghostty-Compatible Themes:** Ships with bundled `Tokyo Night` (default), `Adventure`, `Graphite`, `Light`, and `Night City` themes, loads custom Ghostty `.conf` themes from `<data>/themes`, supports **Follow Ghostty** (`~/.config/ghostty/config`, including `light:X,dark:Y`), **Match system appearance** (independent light/dark pair), and configurable **accent slot (ANSI 1–6)** with contrast-guarded derived surfaces.
- **Floating Launcher Panel (`750×474`):** Available in **Default** and **Compact** modes, with borderless rounded chrome, section headers, hover-filled rows with colored vector tiles, inline calculator & calendar answer cards, a footer action bar, and a searchable **`⌘K` action panel** popover.
- **7-Screen Settings Window (`860×680`):** Separate standard window with a 210pt sidebar covering **General**, **Themes**, **Clipboard History**, **Snippets**, **Commands**, **Advanced**, and **About**.

```text
╭───────────────────────────────────────────────────────────────────────╮
│  2400 * 1.15                                              Calculator  │
├───────────────────────────────────────────────────────────────────────┤
│  ┌─────────────────────────────────────────────────────────────────┐  │
│  │  2400 * 1.15                 →                    2,760         │  │
│  │  Expression                                       Evaluation    │  │
│  └─────────────────────────────────────────────────────────────────┘  │
│  Suggestions                                                          │
│  ╭─────────────────────────────────────────────────────────────────╮  │
│  │  [■] Calculator  Utilities                         Application  │  │
│  ╰─────────────────────────────────────────────────────────────────╯  │
│     [■] Cycle Theme  Switch color theme                   Command     │
├───────────────────────────────────────────────────────────────────────┤
│  Launch · 167 apps                Copy Answer [↵]  │  Actions [⌘][K]  │
╰───────────────────────────────────────────────────────────────────────╯

  crates/core       Item / Action / AnswerCard / Ghostty theme parser / UserPrefs & DataDir
  crates/search     macOS app catalog + nucleo fuzzy matcher + fend-core + jiff calendar
  crates/clipboard  Local pasteboard watcher, store, deduplication & privacy filters
  crates/snippets   Local snippet store, template engine & macOS keyword expansion
  crates/app        Rune accessory launcher, live Ghostty theme cache, 7-screen Settings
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
