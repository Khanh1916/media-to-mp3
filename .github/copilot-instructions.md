# GitHub Copilot Instructions for media-to-mp3

This repository is **Media to MP3**, a high-performance native desktop tool and CLI utility built in **pure Rust** for downloading and editing audio from YouTube and Facebook.

## Tech Stack
- **Rust 2021 Edition** (MSRV 1.95+)
- **GUI**: `eframe` / `egui 0.37`
- **File Dialogs**: `rfd 0.18`
- **CLI Parser**: `clap 4.5` (derive)
- **External CLI Tools**: `ffmpeg`, `yt-dlp`

## Core Architecture
- `src/main.rs`: CLI parser and entry point. Automatically switches between GUI mode and headless CLI mode based on arguments.
- `src/gui.rs`: Native desktop GUI with Obsidian/Slate dark theme, multi-tab routing, download tab, queue, and status bar.
- `src/gui/editor_tab.rs`: Editor tab with clip list, interactive draggable waveform canvas, effects, and export.
- `src/editor.rs`: Clip list, cut mark rules, and background work of the editor, without drawing code.
- `src/audio.rs`: The `AUDIO_FORMATS` table and the FFmpeg pipeline for audio cutting, joining, waveform peak extraction, and filter chains (`afade`, `volume`, `loudnorm`).
- `src/downloader.rs`: yt-dlp execution pipeline, metadata cleansing with regexes, cover art embedding.
- `src/queue.rs`: Thread-safe multi-status download queue with cancellation and progress reporting.
- `src/process.rs`: Starts `ffmpeg` and `yt-dlp` without a console window, reads both pipes, and stops child processes on cancel. Use it for every external tool.
- `src/files.rs`: Safe file names, temporary folders, and outputs that only get their final name once complete.
- `src/clipboard.rs`: Cross-platform clipboard polling thread for YouTube and Facebook links.
- `src/config.rs`: Atomic JSON configuration storage in standard OS directories.
- `src/i18n.rs`: Bilingual translation engine (English and Vietnamese).

## Development Rules
- Use `cargo test` to verify changes.
- Ensure `cargo clippy -- -D warnings` and `cargo fmt -- --check` pass without any warnings or diffs.
- Avoid `.unwrap()` in production library code. Always handle errors gracefully.
- Do NOT add Python dependencies or scripts back into the project.
- Respect the existing Slate/Obsidian UI aesthetic and avoid flashy AI-style designs.
