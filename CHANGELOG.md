# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [2.1.0] - 2026-12-25

### Security
- A crafted video title could run commands on Windows when you pressed Play. File names and links no longer pass through `cmd`.

### Added
- The editor joins files. Add several, put them in order with ▲ ▼ and set a crossfade between them.
- Play the selected part before you export it, and cancel an export while it runs.
- Copied links appear in a banner where you add or ignore them. Nothing downloads before you agree.
- Paste a text with several links and each one goes into the queue.
- The status bar shows whether yt-dlp is ready, next to FFmpeg. `--check` reports both.
- The command line shows the real speed and time left, and cleans up after Ctrl+C. Without `--lang` it uses the language you picked in the window.

### Changed
- Exports and downloads are 44.1 kHz / 16-bit, as the README always said. M4A copies the AAC stream and MP3 copies the MP3 stream when the source has one.
- A video link from inside a playlist downloads only that video. A link to a whole playlist downloads its first video.
- The command line exits with 1 when a download fails. It used to exit with 0. An unknown format, bitrate or language is refused with 2.
- `run.bat` and `run.sh` build what has changed before they start the app, so they no longer run an old build.
- **GUI Toolkit Upgrade**: Upgraded `eframe` / `egui` from 0.29 to 0.37. The app now implements `eframe::App::ui`, uses `egui::Panel` for the header and status bar, and `CornerRadius` for the existing 6 px / 8 px corners. The Obsidian/Slate palette and Indigo accent are unchanged.
- **Renderer**: Stays on `glow` (OpenGL). eframe 0.37 switched its default to `wgpu`, which raised idle RAM from about 55 MB to about 420 MB in testing, so eframe's default features are off and only the needed ones are enabled (`accesskit`, `clipboard`, `default_fonts`, `glow`, `system_fonts`, `wayland`, `x11`). The Windows release binary is about 8.2 MB.
- **Emoji & Icons**: egui 0.37 no longer bundles emoji fonts. The `system_fonts` feature draws icons such as ✂ 📁 ⏱ 💾 from the OS emoji fonts, now in colour.
- **MSRV**: Raised the minimum supported Rust version from 1.80 to 1.95, as required by egui 0.37.

### Fixed
- Songs with accents in the title failed to download on Windows.
- The second of two videos with the same title was reported as done but never saved. It is now saved as `Title (2).mp3`.
- An export over its own source file could destroy the source. The app now refuses to do that, and an output only gets its real name once it is complete.
- Downloads and exports hung when yt-dlp or FFmpeg printed a lot of messages.
- Console windows popped up while the app was working.
- The "Open folder" button opened Documents when the path had spaces.
- Titles are split into artist and song again. The queue shows the title and the real speed. It used to show the link and a fixed 0.5 MB/s.
- Errors say what went wrong (private video, removed video, blocked by the site, or the message from yt-dlp and FFmpeg). They used to show only "code Some(1)", and a failed export showed nothing.
- Cancel works at once and also stops the processes that yt-dlp has started.
- A song could stay in the queue as "waiting" forever when you added it just as the previous one finished.
- Editing the times of a file shorter than 0.1 seconds crashed the app.
- `--monitor` prints the link you copied. It used to print only the name of the site.
- **Duplicate Folder Icon**: The "Open folder" buttons showed two folder icons (`📁 📂`). The icon now comes only from the translation string.

## [2.0.0] - 2026-11-22

### Changed (Complete Architecture Rewrite)
- **100% Pure Rust Rewrite**: Completely replaced the legacy Python engine, Tkinter GUI, and PyInstaller build pipeline with a native Rust application.
- **Binary Footprint**: Reduced packaged application size from ~45 MB to ~5.8 MB.
- **Instant Launch**: Eliminated Python interpreter and virtualenv startup latency (< 0.2s launch).
- **Modern Native GUI**: Re-engineered desktop GUI in `eframe` / `egui 0.29` with Obsidian/Slate dark palette (`#0f1117`, `#181c26`), Indigo accents (`#6366f1`), and an interactive draggable waveform canvas.
- **Native OS Dialogs**: Replaced custom file dialogs with native system pickers via `rfd`.

### Added
- **Multi-Platform AI Agent Ecosystem**: Added `AGENTS.md`, `.cursorrules`, `.github/copilot-instructions.md`, and `.gemini/GEMINI.md`.
- **Professional GitHub Infrastructure**: Added automated multi-platform CI/CD (`.github/workflows/ci.yml`, `release.yml`), Issue & PR templates, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, and `SECURITY.md`.
- **Audio Processing Pipeline**: Direct FFmpeg stream extraction, loudnorm EBU R128 normalization, volume gain, fade in/out, and raw PCM waveform peaks.
- **Automated Test Suite**: Added 23 comprehensive unit and integration tests (`tests/test_rust_suite.rs`).
- **Headless CLI & Self-Test**: Added comprehensive CLI commands and an automated offline diagnostic engine (`--check`).

---

## [1.0.0] - 2026-11-02
- Legacy standalone single-file release in Python/CustomTkinter with yt-dlp and embedded FFmpeg.
