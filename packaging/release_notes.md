## What's new in 2.1.0

Version 2.0.0 has a security hole on Windows: a crafted video title could run commands when Play was pressed. Update to 2.1.0 to close it.

- Songs with accents in the title download on Windows. Two songs with the same title are both kept.
- The queue shows the title and the real speed, cancel works at once, and an error says what went wrong.
- The editor joins several files with a crossfade, plays the selected part and can cancel an export.
- A copied link is shown in a banner first. Nothing downloads before a click.
- A link to a whole playlist downloads its first video. Version 2.0.0 downloaded every video.
- The command line exits with 1 when a download fails.

The full list is in [CHANGELOG.md](https://github.com/Khanh1916/media-to-mp3/blob/v2.1.0/CHANGELOG.md).

## Download

| OS | File |
|---|---|
| **Windows 10 / 11** (64-bit) | `media-to-mp3-windows-x64.zip` |
| **Linux** (64-bit: Ubuntu 22.04+, Debian 12+, Fedora 36+, Mint 21+...) | `media-to-mp3-linux-x64.tar.gz` |
| **macOS** (Apple Silicon M1/M2/M3/M4) | `media-to-mp3-macos-arm64.tar.gz` |
| **macOS** (Intel x86_64) | `media-to-mp3-macos-x64.tar.gz` |

Compact native binary built in pure Rust (~8 MB) with instant startup (<0.2s) and low memory footprint (~55 MB RAM at idle).

### Requirements
The app calls FFmpeg and yt-dlp, install them once:
- Windows: `winget install yt-dlp.yt-dlp` (brings FFmpeg and Deno along)
- Ubuntu / Debian: `sudo apt install ffmpeg pipx`, `pipx install "yt-dlp[default]"`, then `pipx ensurepath` and open a new terminal
- macOS: `brew install yt-dlp ffmpeg`

### Windows
1. Download `media-to-mp3-windows-x64.zip` and extract it.
2. Double-click `media-to-mp3.exe` (or `run.bat`).
3. If SmartScreen shows *"Windows protected your PC"* (the binary is not code-signed), click **More info -> Run anyway**.

### Linux / macOS
```bash
tar xzf media-to-mp3-linux-x64.tar.gz
./run.sh
```

### Quick self-check
Run offline diagnostics without network:
```bash
media-to-mp3 --check
```

---

## Tiếng Việt

### Có gì mới trong 2.1.0

Bản 2.0.0 có một lỗ hổng trên Windows: tiêu đề video được tạo có chủ đích có thể chạy lệnh trên máy khi bấm Nghe. Cập nhật lên 2.1.0 để vá lỗ hổng này.

- Tải được bài có dấu tiếng Việt trên Windows. Hai bài trùng tên đều được giữ lại.
- Hàng đợi hiện tên bài và tốc độ thật, hủy là dừng ngay, khi lỗi thì báo rõ nguyên nhân.
- Tab Cắt & ghép nhạc ghép được nhiều file và chuyển mượt giữa các đoạn, nghe thử được đoạn chọn, hủy được khi đang xuất.
- Link vừa copy hiện trên một thanh hỏi trước, chưa bấm thì chưa tải.
- Link của cả playlist chỉ tải video đầu tiên. Bản 2.0.0 tải toàn bộ video.
- Dòng lệnh trả về exit code 1 khi có bài tải lỗi.

Danh sách đầy đủ nằm trong [CHANGELOG.md](https://github.com/Khanh1916/media-to-mp3/blob/v2.1.0/CHANGELOG.md).

### Tải về

| Hệ điều hành | File |
|---|---|
| **Windows 10 / 11** (64-bit) | `media-to-mp3-windows-x64.zip` |
| **Linux** (64-bit: Ubuntu 22.04+, Debian 12+, Fedora 36+, Mint 21+...) | `media-to-mp3-linux-x64.tar.gz` |
| **macOS** (Apple Silicon M1/M2/M3/M4) | `media-to-mp3-macos-arm64.tar.gz` |
| **macOS** (Intel x86_64) | `media-to-mp3-macos-x64.tar.gz` |

Ứng dụng Rust thuần gọn nhẹ (~8 MB), khởi động tức thì (<0.2s), ngốn ít RAM (~55 MB khi rảnh).

Trước khi chạy, cài ffmpeg và yt-dlp một lần. Trên Windows chạy `winget install yt-dlp.yt-dlp`, lệnh này tự kéo theo ffmpeg và Deno. Trên Ubuntu / Debian chạy `sudo apt install ffmpeg pipx`, `pipx install "yt-dlp[default]"`, rồi `pipx ensurepath` và mở terminal mới. Trên macOS chạy `brew install yt-dlp ffmpeg`.

**Windows:** Tải file `.zip`, giải nén rồi chạy `media-to-mp3.exe` (hoặc `run.bat`). Nếu SmartScreen cảnh báo, chọn **More info -> Run anyway**.

**Linux / macOS:** Giải nén rồi chạy `./run.sh` hoặc `./media-to-mp3`.

**Kiểm tra nhanh hệ thống:** Chạy `media-to-mp3 --check` để kiểm tra FFmpeg, bộ giải mã và tính năng cắt ghép âm thanh offline.
