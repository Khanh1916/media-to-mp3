# Media to MP3

[![CI](https://github.com/Khanh1916/media-to-mp3/actions/workflows/ci.yml/badge.svg)](https://github.com/Khanh1916/media-to-mp3/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Khanh1916/media-to-mp3?display_name=tag)](https://github.com/Khanh1916/media-to-mp3/releases)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)](https://github.com/Khanh1916/media-to-mp3)

[English](README.md) | Tiếng Việt

Media to MP3 là app tải âm thanh từ video YouTube và Facebook, xuất ra file MP3, M4A, WAV hoặc FLAC kèm công cụ cắt và ghép nhạc trực quan. Dự án ban đầu tôi viết bằng Python, sau đó viết lại hoàn toàn bằng Rust thành một file binary duy nhất nặng khoảng 8 MB. App khởi động ngay, tốn khoảng 55 MB RAM khi rảnh, không cần cài Python hay virtualenv.

Dự án phục vụ cả hai nhu cầu:
- Người dùng bình thường: tải bản dựng sẵn ở trang release, giải nén rồi nhấp đúp là mở giao diện đồ họa. Máy cần có ffmpeg và yt-dlp, trên Windows chỉ tốn một lệnh `winget` (xem phần [Cài đặt](#cài-đặt)).
- Dân kỹ thuật: clone mã nguồn về dùng bản CLI trong terminal (`media-to-mp3 <URL> -f mp3 -b 320`), chạy trên máy chủ không có màn hình hoặc gắn vào script tự động hóa.

Ta có thể đổi qua lại giữa tiếng Việt và tiếng Anh ngay trên thanh tiêu đề mà không cần khởi động lại.

Tác giả: KhanhNN (a.k.a Cao Thanh Lam)

## Tính năng

- Tự động bắt link từ clipboard: khi bạn copy link video YouTube hoặc Facebook từ trình duyệt hay bất kỳ đâu, app tự nhận diện và hỏi có đưa vào hàng đợi tải hay không.
- Hàng đợi tải nhiều link: paste một hoặc nhiều link cùng lúc, app tải lần lượt từng bài kèm thanh tiến trình riêng, đo tốc độ, có nút hủy, thử lại, mở thư mục lưu và nghe thử trực tiếp.
- Mỗi link là một bài. Link video nằm trong playlist chỉ tải đúng video đó, còn link của cả playlist chỉ tải bài đầu tiên. Hai bài trùng tên được lưu thành `Tên bài.mp3` và `Tên bài (2).mp3`.
- Xuất chuẩn 44.1 kHz / 16-bit (chuẩn CD) để phát tốt trên mọi loa thùng, dàn âm thanh và đầu xe hơi. Nguồn đã đúng codec cần xuất thì app chép thẳng luồng gốc, không nén lại.
- Tự động lấy ảnh bìa vuông và bóc tách tên ca sĩ, tên bài hát từ tiêu đề video bằng regex, loại bỏ các đoạn rác như `(Official Video)`, `[Lyrics]`, `| MV`.
- Cắt và ghép nhạc trực quan: kéo chọn đoạn cần giữ trực tiếp trên dạng sóng âm (waveform), hoặc gõ mốc thời gian chính xác tới phần mười giây. Thêm nhiều file, xếp thứ tự là ghép được thành một bài.
- Nghe thử đoạn đã chọn ngay trong app trước khi xuất file.
- Bộ lọc âm thanh tiện lợi: fade in, fade out, chuyển mượt giữa các đoạn (crossfade), tăng giảm âm lượng (gain dB) và cân bằng độ to tự động theo chuẩn EBU R128 (loudnorm).
- Giao diện Slate tối giản, dịu mắt, dùng hộp thoại chọn file gốc của hệ điều hành qua `rfd`.
- Hỗ trợ chế độ dòng lệnh (CLI) cho server không có màn hình hoặc khi ta muốn chạy script tự động.

## Định dạng âm thanh

| Format | Bitrate / Chế độ | Thiết bị phù hợp | Ghi chú |
| --- | --- | --- | --- |
| MP3 | 320 / 192 / 128 kbps | Loa, đài, đầu xe hơi, điện thoại | Ghi thẻ ID3v2.3 để các đầu phát đời cũ vẫn đọc đúng tên bài và ca sĩ. |
| M4A (AAC) | Giữ nguyên gốc từ video | iPhone, Android, loa Bluetooth đời mới | Giữ nguyên luồng AAC gốc từ nguồn phát, không nén lại nên không hao hụt chất lượng. Nguồn không có AAC thì app nén sang AAC 256 kbps. |
| WAV | 1411 kbps (PCM không nén) | Thiết bị âm thanh, phần mềm dựng nhạc | Đài nào cũng đọc được, nhưng file nặng (khoảng 10 MB mỗi phút) và không chứa ảnh bìa. |
| FLAC | Lossless (nén không mất dữ liệu) | Dàn âm thanh chất lượng cao, đầu xe đời mới | Giữ trọn vẹn chất lượng gốc kèm đầy đủ thẻ tag và ảnh bìa. |

Opus và OGG không được đưa vào danh sách xuất vì nhiều thiết bị phần cứng và đầu đọc trên ô tô không hỗ trợ.

## Cài đặt

### Cài ffmpeg và yt-dlp

App gọi hai công cụ dòng lệnh này để làm việc, nên ta cài chúng trước. `yt-dlp` lấy luồng âm thanh và ảnh bìa từ YouTube, Facebook. `ffmpeg` cắt ghép, chạy bộ lọc và convert định dạng.

| Hệ điều hành | Lệnh cài |
| --- | --- |
| Windows 10 / 11 | `winget install yt-dlp.yt-dlp` (tự kéo theo ffmpeg và Deno) |
| Ubuntu / Debian | `sudo apt install ffmpeg pipx`, `pipx install "yt-dlp[default]"`, rồi `pipx ensurepath` và mở terminal mới |
| macOS (Homebrew) | `brew install yt-dlp ffmpeg` |

Không muốn dùng các lệnh trên thì bạn tải file chạy của hai công cụ về, đặt chung thư mục với app là được. Thanh trạng thái ở cuối cửa sổ cho biết công cụ nào đã sẵn sàng, công cụ nào còn thiếu.

### Tải app

App chạy thẳng, không có bước cài đặt. Bạn tải file ở [trang release mới nhất](https://github.com/Khanh1916/media-to-mp3/releases/latest):

| Hệ điều hành | File tải về | Cách chạy |
| --- | --- | --- |
| Windows 10 / 11 (64-bit) | `media-to-mp3-windows-x64.zip` | Giải nén rồi nhấp đúp `media-to-mp3.exe`. |
| Linux 64-bit | `media-to-mp3-linux-x64.tar.gz` | Giải nén rồi chạy `./media-to-mp3`. |
| macOS (Apple Silicon) | `media-to-mp3-macos-arm64.tar.gz` | Giải nén rồi chạy `./media-to-mp3`. |
| macOS (Intel) | `media-to-mp3-macos-x64.tar.gz` | Giải nén rồi chạy `./media-to-mp3`. |

Nếu Windows SmartScreen hiện cảnh báo do file chưa mua chứng chỉ chữ ký số thương mại, bạn bấm `More info` rồi chọn `Run anyway` là mở được bình thường.

## Tự build

Bạn cần cài sẵn Rust 1.95 trở lên:

```bash
git clone https://github.com/Khanh1916/media-to-mp3.git
cd media-to-mp3
cargo build --release
```

File binary sau khi build nằm tại `target/release/media-to-mp3` (trên Windows là `media-to-mp3.exe`).

Repo có sẵn hai script `run.bat` (Windows) và `run.sh` (Linux, macOS). Script build lại phần mã vừa thay đổi rồi mở app, nên ta luôn chạy đúng bản mới nhất.

## Cách dùng

### Giao diện đồ họa (GUI)

Mở app trực tiếp mà không truyền tham số:

1. Tab Tải nhạc:
   - Paste một hoặc nhiều link video vào ô nhập.
   - Chọn format cần xuất (MP3 320k, 192k, 128k, M4A, FLAC, WAV).
   - Bấm `Thêm vào hàng đợi`. Khi bài tải xong, ta có thể bấm nút `Thư mục` để mở vị trí file, bấm `Nghe` để phát thử, hoặc bấm `Cắt ghép` để chuyển bài sang tab biên tập.
   - Bật `Tự động nhận diện khi Copy` thì link vừa copy hiện ngay đầu cửa sổ, ta chọn thêm hoặc bỏ qua.

2. Tab Cắt & ghép nhạc:
   - Bấm `Thêm file nhạc...` (chọn được nhiều file một lần) hoặc chuyển bài hát từ tab Tải nhạc sang.
   - Kéo trên dạng sóng để chọn đoạn cần giữ, kéo hai mốc để chỉnh lại, hoặc nhập mốc thời gian cụ thể (ví dụ `0:15.5`). Bấm `Nghe đoạn chọn` để nghe thử.
   - Khi ghép nhiều file, bấm ▲ ▼ để xếp thứ tự. App nối các đoạn từ trên xuống.
   - Chọn thêm hiệu ứng nếu cần: fade in, fade out, chuyển mượt giữa các đoạn, chỉnh gain dB, cân bằng độ to tự động.
   - Sửa tên bài, ca sĩ rồi bấm `Xuất file...`. File gốc giữ nguyên, app không cho lưu đè lên file đang cắt.

3. Đổi ngôn ngữ:
   - Bấm nút ngôn ngữ ở góc trên bên phải màn hình để chuyển qua lại giữa Tiếng Việt và English.

### Dòng lệnh (CLI)

Tiện khi làm việc trong terminal hoặc chạy trên máy chủ không có màn hình:

```bash
# Tải MP3 320 kbps mặc định vào thư mục Music của máy:
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=dQw4w9WgXcQ"

# Tải nhiều link cùng lúc:
./target/release/media-to-mp3 "https://youtu.be/LINK1" "https://youtu.be/LINK2"

# Chọn format và bitrate:
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=..." -f flac
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=..." -f mp3 -b 192

# Chỉ định thư mục lưu file:
./target/release/media-to-mp3 "https://www.youtube.com/watch?v=..." -o "D:/Music"

# Tự kiểm tra hệ thống và codec offline:
./target/release/media-to-mp3 --check

# In ra link YouTube, Facebook mỗi khi ta copy (chỉ in, không tải):
./target/release/media-to-mp3 --monitor
```

Exit code là 0 khi mọi link đều tải xong, 1 khi có link lỗi, 2 khi sai tham số. Trên Windows, PowerShell không đợi app chạy xong. Ta thêm `| Out-Host` vào cuối lệnh khi cần đợi hoặc cần đọc `$LASTEXITCODE`.

## Cài đặt lưu ở đâu

Cấu hình của app (thư mục tải, format đã chọn, bitrate, ngôn ngữ) được lưu tự động dạng file JSON:
- Windows: `%APPDATA%\MediaToMP3\settings.json`
- Linux: `~/.config/media-to-mp3/settings.json`
- macOS: `~/Library/Application Support/MediaToMP3/settings.json`

Muốn đưa app về trạng thái mặc định ban đầu, ta chỉ cần xóa file này đi.

## Khắc phục lỗi khi tải

YouTube hay thay đổi cấu trúc trang. Nếu yt-dlp cũ hoặc máy thiếu JavaScript runtime thì việc tải có thể bị chậm hoặc dính lỗi HTTP Error 403:
- Cập nhật yt-dlp lên bản mới nhất. Cài bằng winget thì chạy `winget upgrade yt-dlp.yt-dlp`, cài bằng pipx thì chạy `pipx upgrade yt-dlp`, tải file chạy về thì chạy `yt-dlp -U`.
- Cài Deno (từ bản 2.3) hoặc Node.js (từ bản 22) để yt-dlp giải được chữ ký của YouTube. Lệnh winget ở trên đã kèm Deno.
- Chạy `media-to-mp3 --check` để app kiểm tra ffmpeg, yt-dlp và các bộ lọc.

## Kiểm thử

Bộ test chạy offline, kiểm tra xử lý âm thanh, parse mốc thời gian, cấu hình, hàng đợi, regex bóc tách tên bài và cả cửa sổ app (test tự bấm nút, kéo dạng sóng). yt-dlp và ffmpeg được thay bằng bản giả. Máy có sẵn ffmpeg thì test chạy thêm phần cắt ghép và convert thật:

```bash
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo fmt -- --check
```

## Cấu trúc thư mục

| Đường dẫn | Nội dung |
| --- | --- |
| `src/main.rs` | Điểm khởi chạy chính, điều phối chế độ CLI và GUI. |
| `src/gui.rs` | Cửa sổ eframe/egui: thanh tiêu đề, thanh trạng thái, tab Tải nhạc và hàng đợi. |
| `src/gui/editor_tab.rs` | Tab Cắt & ghép: danh sách đoạn nhạc, dạng sóng, hiệu ứng và xuất file. |
| `src/editor.rs` | Phần xử lý của tab Cắt & ghép: quy tắc dời mốc, đọc file, nghe thử và xuất ở luồng nền. |
| `src/audio.rs` | Bảng định dạng và xử lý âm thanh qua FFmpeg: lấy peak vẽ sóng, cắt ghép, fade in/out, gain và loudnorm. |
| `src/downloader.rs` | Gọi yt-dlp, tải luồng video, lấy ảnh bìa và dùng regex bóc tách tên ca sĩ, bài hát. |
| `src/queue.rs` | Hàng đợi tải chạy ở luồng nền, theo dõi tiến trình và hủy tải an toàn. |
| `src/process.rs` | Chạy ffmpeg và yt-dlp: không hiện cửa sổ console, không treo, hủy là dừng cả tiến trình con. |
| `src/files.rs` | Đặt tên file an toàn, thư mục tạm, chỉ đặt tên thật cho file khi đã ghi xong. |
| `src/clipboard.rs` | Tiến trình nền lắng nghe clipboard để tự phát hiện link media. |
| `src/config.rs` | Lưu và đọc cấu hình JSON nguyên tử (atomic write). |
| `src/i18n.rs` | Bộ nạp từ điển song ngữ tiếng Việt và tiếng Anh. |
| `src/platform.rs` | Mở thư mục lưu file, gọi trình phát nhạc mặc định và phát đoạn nghe thử. |
| `src/selftest.rs` | Kiểm tra chẩn đoán offline FFmpeg và các bộ lọc. |
| `tests/` | Test tích hợp: `external_tools.rs` (yt-dlp và ffmpeg giả), `gui.rs` (cửa sổ app), `test_rust_suite.rs`. |
| `.github/` | Workflow CI tự động test trên Linux, Windows, macOS và workflow release. |
| `AGENTS.md` | Tài liệu hướng dẫn cho các AI coding agent. |
| `CLAUDE.md` | Hướng dẫn phát triển dành riêng cho Claude Code. |

## Đóng góp

Bạn cứ thoải mái mở issue hoặc gửi pull request. Nhớ đọc [CONTRIBUTING.md](CONTRIBUTING.md) trước khi làm, và xem [SECURITY.md](SECURITY.md) nếu phát hiện lỗ hổng bảo mật. Ai tham gia cũng cần tuân thủ [Code of Conduct](CODE_OF_CONDUCT.md).

Tài liệu dành cho coding agent (OpenAI Codex, Claude Code, Antigravity, Cursor) nằm tại [AGENTS.md](AGENTS.md) và [CLAUDE.md](CLAUDE.md).

## Giấy phép

Mã nguồn phát hành theo [license MIT](LICENSE).
