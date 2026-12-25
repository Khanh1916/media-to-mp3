# AGENTS.md: Universal Agent Instructions & Developer Guide

Welcome, autonomous agent! This document is the unified guide for AI coding agents (including Anthropic Claude Code, OpenAI Codex, Google Antigravity / Gemini CLI, Cursor, and GitHub Copilot) working in this repository.

---

## 1. Project Overview

**Media to MP3** is a high-performance, lightweight, pure **Rust** desktop application and CLI tool that downloads video audio from YouTube and Facebook as MP3 (up to 320 kbps), M4A, WAV, or FLAC, with an integrated interactive audio editor (cut & join).

- **Language & Edition**: Rust 2021 (MSRV: 1.95+)
- **GUI Framework**: `eframe` / `egui 0.37` (Immediate mode GUI rendered through `glow` / OpenGL; eframe's default `wgpu` renderer is turned off because it raised idle RAM to ~420 MB)
- **External CLI Engines**: `ffmpeg` (audio decoding, filtering, encoding, waveform analysis) and `yt-dlp` (metadata and stream extraction)
- **Binary Size**: ~8.2 MB release binary on Windows (optimized with LTO & strip), ~55 MB RAM at idle
- **Zero Python Runtime**: All legacy Python code has been completely replaced with native Rust.

---

## 2. Repository Layout & Architecture

```
media-to-mp3/
├── Cargo.toml            # Rust manifest, dependencies, optimized release profiles
├── rustfmt.toml          # Code formatting rules
├── clippy.toml           # Linter configuration (MSRV 1.95.0)
├── AGENTS.md             # Universal AI Agent Specification
├── CLAUDE.md             # Claude Code development guidelines
├── .cursorrules          # Cursor AI IDE rules
├── run.bat               # Builds what changed, then starts the app (Windows)
├── run.sh                # Same for Linux / macOS
├── src/
│   ├── main.rs           # Entry point: CLI dispatching & GUI bootstrap
│   ├── lib.rs            # Library root exporting all submodules
│   ├── gui.rs            # Native eframe/egui window, download tab & queue
│   ├── gui/editor_tab.rs # Editor tab: clip list, waveform, effects, export
│   ├── editor.rs         # Editor rules & background work, without drawing code
│   ├── audio.rs          # AUDIO_FORMATS table & FFmpeg engine: probe, load_peaks, export
│   ├── downloader.rs     # yt-dlp wrapper & title cleansing / regex parser
│   ├── queue.rs          # Thread-safe download queue (Arc<Mutex<...>>)
│   ├── process.rs        # Runs ffmpeg & yt-dlp: no console window, no hang, quick cancel
│   ├── files.rs          # Safe file names, temp folders, complete-or-nothing saves
│   ├── clipboard.rs      # Cross-platform clipboard listener thread
│   ├── config.rs         # Safe atomic JSON settings storage
│   ├── i18n.rs           # Bilingual translation engine (VI/EN)
│   ├── platform.rs       # Native OS file reveal & audio playback
│   ├── selftest.rs       # Offline self-diagnostic suite
│   ├── version.rs        # Semantic version definition
│   └── strings.json      # Embedded bilingual dictionary
├── tests/
│   ├── external_tools.rs # Downloads & exports with stand-in tools (and the real ffmpeg)
│   ├── gui.rs            # Drives the window without a screen
│   └── test_rust_suite.rs # Audio, settings, link & title tests
└── .github/              # CI/CD workflows, issue & PR templates
```

### Module Responsibilities
- **`src/main.rs`**: Evaluates CLI arguments. If URLs or flags like `--check`, `--monitor`, `--cli` are supplied, it runs in headless CLI mode; otherwise, it boots `gui::run_gui()`.
- **`src/gui.rs`**: Implements `eframe::App`. Features an Obsidian/Slate dark palette (`#0f1117`, `#181c26`), custom tab routing (Download Queue vs Audio Editor), the banner that asks about copied links, and native file dialogs via `rfd`. `logic` also runs while the window is minimized, `ui` only when something is drawn.
- **`src/gui/editor_tab.rs`** and **`src/editor.rs`**: The editor. The tab draws the clip list, the draggable waveform markers and the export row. `editor.rs` holds the rules (where a marker may go, how clips are ordered) and does the slow work on background threads.
- **`src/audio.rs`**: Holds the `AUDIO_FORMATS` table and executes FFmpeg commands. Extracts audio peaks as raw PCM s16le for waveform rendering, manages audio cutting/joining, applies `afade`, `volume`, and EBU R128 `loudnorm` filters.
- **`src/downloader.rs`**: Cleanses noisy titles into clean `Artist – Title` tags and turns a link into a file. `yt-dlp` downloads into a temporary folder, one FFmpeg pass encodes (or copies) the stream and adds tags and cover, then the finished file moves into the user's folder.
- **`src/process.rs`**: The only place that starts `ffmpeg` and `yt-dlp`. It opens no console window, reads stdout and stderr at the same time (a full pipe would block the tool), and stops the whole process tree on cancel.
- **`src/files.rs`**: Safe file names, temporary folders, and `PartialFile`, which gives an output its real name only once it is complete.
- **`src/queue.rs`**: Manages background download concurrency, progress tracking, status transitions (`pending` -> `downloading` -> `converting` -> `done`/`error`/`cancelled`), retry, and cancellation.

---

## 3. Essential Commands

### Build & Check
```bash
# Check syntax and types rapidly
cargo check

# Run all unit and integration tests
cargo test

# Run linter (must pass with 0 warnings)
cargo clippy -- -D warnings

# Check code formatting
cargo fmt -- --check

# Format code automatically
cargo fmt

# Compile optimized release binary
cargo build --release
```

### Running the Application
```bash
# Launch native GUI
cargo run --release

# Run offline diagnostic self-check
cargo run -- --check

# Download directly via CLI
cargo run -- "https://www.youtube.com/watch?v=..." -f mp3 -b 320
```

---

## 4. Coding Conventions & Quality Guidelines

When contributing code, you MUST adhere to the following principles:

1. **Idiomatic Rust**:
   - Prefer `Result<T, E>` and `Option<T>` over panics.
   - Do NOT use `.unwrap()` or `.expect()` in library routines (`audio.rs`, `downloader.rs`, `queue.rs`, `config.rs`). Use proper `?` propagation or map errors into clear user-facing messages.
   - Follow standard Rust naming conventions (`snake_case` for functions/variables, `PascalCase` for structs/enums).

2. **Concurrency & Thread Safety**:
   - The queue and downloader operate across background threads.
   - Always minimize mutex lock durations. Do NOT perform blocking network calls, FFmpeg commands, or file I/O while holding a mutex lock guard.
   - Use `std::sync::atomic` types (`AtomicBool`, `AtomicUsize`) for simple state flags.
   - Start external tools through `process::background_command` with `run_lines` or `run_capture`. Never pass a title, link or file name through a shell.

3. **User Interface (GUI) Guidelines**:
   - Respect the established design language: professional Obsidian/Slate theme (`#0f1117`, `#181c26`), subtle Indigo accents (`#6366f1`), high contrast text.
   - Do NOT introduce generic, tacky AI aesthetics (e.g., loud neon glow, rainbow gradients, non-standard bloated animations).
   - Use native file dialogs (`rfd`) for opening and saving files.
   - Ensure all UI strings are localized through `crate::i18n::t("key", &[...])`.

4. **Testing Requirements**:
   - Every new feature or bug fix must include corresponding unit tests in the module or integration tests in `tests/`.
   - Do not use `-frames:v` or `-shortest` when attaching a cover: FFmpeg then ends the song together with the picture.
   - Tests must run offline without requiring external network connections.

---

## 5. Adding New Capabilities

### Adding a new UI Language
1. Add new language keys and translations in `src/strings.json`.
2. Update the language selector in `src/gui.rs`.
3. Verify with `cargo test`.

### Adding a new Audio Format
1. Add an entry to `AUDIO_FORMATS` in `src/audio.rs`. The GUI, the CLI and the downloader read that table.
2. Add a `fmt_hint_<key>` text to `src/strings.json` for each language.
3. Add the format to the cases in `tests/external_tools.rs`.
