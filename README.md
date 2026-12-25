# Media to MP3 Downloader

[![CI](https://github.com/Khanh1916/media-to-mp3/actions/workflows/ci.yml/badge.svg)](https://github.com/Khanh1916/media-to-mp3/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Khanh1916/media-to-mp3)](https://github.com/Khanh1916/media-to-mp3/releases)
[![Rust](https://img.shields.io/badge/Rust-1.95%2B-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)](https://github.com/Khanh1916/media-to-mp3)

[English](README.md) | [Tiếng Việt](README_VI.md)

A high-performance, standalone desktop application and command-line utility built in pure Rust. Media to MP3 downloads video streams from YouTube and Facebook as high-fidelity audio (MP3, M4A, FLAC, WAV) and provides an integrated waveform audio editor for trimming, concatenating, and normalizing audio tracks.

Engineered with eframe and egui, the application compiles into a single, compact binary (~8 MB) with instant launch and a small memory footprint (about 55 MB RAM at idle). It calls two command-line tools, FFmpeg and yt-dlp, which you install once (see [Installation](#installation)).

Built for two distinct workflows:
- **Everyday Users**: Download the archive for your system, extract it and double-click `media-to-mp3` to open the window. On Windows a single `winget` command installs the two tools it needs.
- **Developers & Tech Users**: Clone the repository to build from source and run the headless CLI (`media-to-mp3 <URL> -f mp3 -b 320`) for automation pipelines and headless servers.

Author: **KhanhNN (Cao Thanh Lam)**

---

## Features

- **Pure Native Rust**: Compiled directly to machine code with link-time optimization (LTO) and binary stripping. Zero Python runtime or virtual environment required.
- **Utilitarian Desktop GUI**: Built using an immediate-mode architecture with an Obsidian and Slate dark palette. Provides high-contrast typography, responsive layout, and native system dialogs via `rfd`.
- **Integrated Waveform Editor**: Visualizes audio amplitude using downsampled PCM data. Supports interactive draggable start and end markers, sub-second precision inputs, playing the selection, joining several files with an optional crossfade, fade in/out curves, volume gain, and EBU R128 loudness normalization. The source files are never overwritten.
- **Automated Clipboard Listener**: Monitors the system clipboard in a background thread to detect YouTube and Facebook URLs, then asks whether to add them to the queue. Nothing downloads before you agree.
- **Thread-Safe Download Queue**: Asynchronous processing queue with individual progress tracking, speed estimation, cancellation, and retry handling. Each link is one song: a video link from inside a playlist downloads only that video, and a link to a whole playlist downloads its first video. Two videos with the same title are saved as `Title.mp3` and `Title (2).mp3`.
- **Metadata and Cover Art Pipeline**: Cleanses noisy video titles (removing bracketed descriptors such as official video, lyric video, remastered) into structured Artist and Title metadata, embedding square JPEG artwork and ID3v2.3 tags.
- **Bilingual Interface**: Instant switching between English and Vietnamese without restarting the application.
- **Dual Operating Modes**: Full desktop GUI by default, or headless CLI for terminal environments and automated scripts.

---

## Supported Audio Formats

Audio is converted to 44.1 kHz / 16-bit (CD standard), which every player accepts. When the source already has the right codec (AAC for M4A, MP3 for MP3), the stream is copied without encoding it again:

| Format | Bitrate / Mode | Typical Target | Compatibility Notes |
|---|---|---|---|
| MP3 | 320 / 192 / 128 kbps | Car stereos, legacy players, mobile | Universal ID3v2.3 support; compatible with older automotive head units. |
| M4A (AAC) | Source passthrough / AAC | Modern smartphones, Apple devices | Preserves source AAC streams without re-encoding quality loss. Sources without AAC are encoded at 256 kbps. |
| WAV | 1411 kbps uncompressed | Audio hardware, DAWs, legacy decks | Raw PCM audio. Universal decoding; does not support embedded cover art. |
| FLAC | Bit-perfect lossless | Audiophile setups, modern receivers | Free Lossless Audio Codec; full tag and metadata retention. |

---

## Installation

### 1. FFmpeg and yt-dlp

The app calls these two tools, so install them first. yt-dlp fetches the audio stream and the cover art, FFmpeg cuts, filters and converts.

| System | Command |
|---|---|
| Windows 10 / 11 | `winget install yt-dlp.yt-dlp` (brings FFmpeg and Deno along) |
| Ubuntu / Debian | `sudo apt install ffmpeg pipx`, `pipx install "yt-dlp[default]"`, then `pipx ensurepath` and open a new terminal |
| macOS (Homebrew) | `brew install yt-dlp ffmpeg` |

You can also download both programs yourself and put them in the same folder as the app. The status bar at the bottom of the window shows which tools are ready and which are missing.

### 2. The App

Download the archive from the [latest release](https://github.com/Khanh1916/media-to-mp3/releases/latest), extract it and run `media-to-mp3`:

| System | File |
|---|---|
| Windows 10 / 11 (64-bit) | `media-to-mp3-windows-x64.zip` |
| Linux (64-bit) | `media-to-mp3-linux-x64.tar.gz` |
| macOS (Apple Silicon) | `media-to-mp3-macos-arm64.tar.gz` |
| macOS (Intel) | `media-to-mp3-macos-x64.tar.gz` |

The Windows binary is not code-signed. If SmartScreen shows a warning, click **More info**, then **Run anyway**.

### Building from Source

Needs the Rust toolchain, version 1.95 or newer:

```bash
# Clone the repository
git clone https://github.com/Khanh1916/media-to-mp3.git
cd media-to-mp3

# Build optimized production binary
cargo build --release

# Run GUI
cargo run --release
```

`run.bat` (Windows) and `run.sh` (Linux, macOS) build whatever has changed and then start the app, so they always run the current source.

---

## Usage

### Graphical Interface

Launch `media-to-mp3` without arguments to open the desktop application:

1. **Download Queue Tab**:
   - Paste one or more video URLs into the input field.
   - Select your target format pill (MP3 320k, 192k, 128k, M4A, FLAC, WAV).
   - Click **Add to Queue**. Completed items display action buttons to open the enclosing directory, play the track in the default OS player, or send the file directly to the Audio Editor.
   - With **Auto-detect copied links** turned on, copied links appear at the top of the window, where you add or ignore them.

2. **Audio Editor Tab**:
   - Click **Add audio files...** (several at once if you like) or transfer a file from the download queue.
   - Drag on the interactive waveform canvas to select the part to keep, or type exact times. **Play selection** plays it.
   - To join several files, put them in order with the ▲ ▼ buttons. They are joined from top to bottom.
   - Configure optional processing: Fade In (seconds), Fade Out (seconds), Crossfade between clips (seconds), Volume Gain (dB), and Loudness Normalization.
   - Click **Export...** to choose the output destination.

3. **Status Bar & Header**:
   - Live indicators display the status of FFmpeg, yt-dlp and the background clipboard listener.
   - Click the language selector in the upper right header to switch between English and Vietnamese.

### Command-Line Interface

Pass target URLs directly to the binary for headless batch processing:

```bash
# Download a track as 320 kbps MP3 into default Music directory:
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=dQw4w9WgXcQ"

# Batch download multiple links sequentially:
./target/release/media-to-mp3 "https://youtu.be/LINK1" "https://youtu.be/LINK2"

# Specify audio format and bitrate:
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=..." -f flac
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=..." -b 192

# Specify custom destination directory:
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=..." -o "D:/Music"

# Run offline self-diagnostic suite (verifies FFmpeg codecs and audio filters):
./target/release/media-to-mp3 --check

# Print YouTube and Facebook links as they are copied (prints only, downloads nothing):
./target/release/media-to-mp3 --monitor
```

The exit code is 0 when every link was downloaded, 1 when one failed and 2 for wrong arguments. On Windows, PowerShell does not wait for the app to finish. Add `| Out-Host` to the command when you need it to wait or want to read `$LASTEXITCODE`.

---

## Automated Verification

The tests run offline and cover audio processing, timecode parsing, settings, the download queue, title parsing, and the window itself (they click buttons and drag on the waveform). yt-dlp and FFmpeg are replaced by stand-ins. When the real FFmpeg is installed, cutting, joining and converting are tested with it as well:

```bash
# Run full unit and integration test suite
cargo test --all-targets

# Run strict linter check
cargo clippy --all-targets -- -D warnings

# Verify source formatting
cargo fmt -- --check
```

---

## Multi-Platform AI Agent Instructions

This repository provides standardized context and instruction files for autonomous coding agents:

- **[AGENTS.md](AGENTS.md)**: Universal agent guide covering architecture, threading discipline, and code style.
- **[CLAUDE.md](CLAUDE.md)**: Anthropic Claude Code developer instructions and commands.
- **[.cursorrules](.cursorrules)**: Coding standards for Cursor AI IDE.
- **[.github/copilot-instructions.md](.github/copilot-instructions.md)**: Instructions for GitHub Copilot Workspace.
- **[.gemini/GEMINI.md](.gemini/GEMINI.md)**: Agent instructions for Gemini CLI and Google Antigravity.

---

## Repository Structure

```
media-to-mp3/
├── .github/
│   ├── workflows/
│   │   ├── ci.yml               # Automated CI for Linux, Windows, and macOS
│   │   └── release.yml          # Automated multi-platform release builder
│   ├── ISSUE_TEMPLATE/
│   │   ├── bug_report.md
│   │   ├── feature_request.md
│   │   └── config.yml
│   ├── PULL_REQUEST_TEMPLATE.md
│   ├── copilot-instructions.md
│   └── dependabot.yml
├── Cargo.toml                   # Crate manifest and release profile configurations
├── Cargo.lock
├── rustfmt.toml                 # Code formatting rules
├── clippy.toml                  # Linter MSRV settings
├── AGENTS.md                    # Universal AI agent instructions
├── CLAUDE.md                    # Claude Code instructions
├── .cursorrules                 # Cursor rules
├── CONTRIBUTING.md              # Contributor guidelines
├── CODE_OF_CONDUCT.md          # Contributor Covenant 2.1
├── SECURITY.md                  # Vulnerability disclosure policy
├── CHANGELOG.md                 # Semantic version history
├── run.bat                      # Builds what changed and starts the app (Windows)
├── run.sh                       # Same for Linux and macOS
├── src/
│   ├── main.rs                  # Application entry point and CLI dispatcher
│   ├── lib.rs                   # Library root
│   ├── gui.rs                   # eframe/egui window, download tab and queue
│   ├── gui/
│   │   └── editor_tab.rs        # Editor tab: clip list, waveform, effects, export
│   ├── editor.rs                # Editor rules and background work, without drawing code
│   ├── audio.rs                 # Format table, FFmpeg probing, filters and export
│   ├── downloader.rs            # yt-dlp wrapper and title cleansing regexes
│   ├── queue.rs                 # Thread-safe download queue
│   ├── process.rs               # Runs FFmpeg and yt-dlp: no console window, quick cancel
│   ├── files.rs                 # Safe file names, temporary folders, complete-or-nothing saves
│   ├── clipboard.rs             # Cross-platform clipboard listener
│   ├── config.rs                # Safe atomic JSON settings persistence
│   ├── i18n.rs                  # Bilingual localization loader
│   ├── platform.rs              # OS file explorer and audio preview integration
│   ├── selftest.rs              # Offline diagnostic test runner
│   ├── version.rs               # Version constant
│   └── strings.json             # English and Vietnamese dictionary
├── tests/
│   ├── external_tools.rs        # Downloads and exports with stand-in and real tools
│   ├── gui.rs                   # Drives the window without a screen
│   └── test_rust_suite.rs       # Audio, settings, link and title tests
├── LICENSE                      # MIT License
├── README.md                    # English documentation
└── README_VI.md                 # Vietnamese documentation
```

---

## License

This project is licensed under the [MIT License](LICENSE).
