//! Finds ffmpeg and yt-dlp, and turns a video link into a tagged audio file.

use crate::audio::{self, audio_format, AudioFormat};
use crate::files::{free_path, safe_file_stem, PartialFile, WorkDir};
use crate::i18n::t;
use crate::process::{background_command, run_lines, Finished, ProcessError};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

static NOISE_WORDS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(official|officiel|music|musical|video|audio|lyrics?|visuali[sz]er|m/?v|clip|remaster(?:ed)?|4k|8k|uhd|hd|hq|\d{3,4}p|full|vietsub|engsub|lời bài hát|loi bai hat)\b").unwrap()
});

static BRACKETS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s*[(\[{【]([^()\[\]{}【】]*)[)\]}】]").unwrap());

static PIPE_SEP: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+[|｜]\s+").unwrap());

static DASH_SEP: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+[-–—~]\s+").unwrap());

static NON_WORD_DIGIT: Lazy<Regex> = Lazy::new(|| Regex::new(r"[\W\d_]+").unwrap());

static OFFICIAL_SUFFIX: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+Official(?:\s+Channel)?$").unwrap());

static SUPPORTED_URL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(https?://)?([a-z0-9-]+\.)*(youtube\.com|youtu\.be|facebook\.com|fb\.watch|tiktok\.com|soundcloud\.com)/[^\s]+$",
    )
    .unwrap()
});

static HTTP_LINK: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?i)https?://[^\s"'<>]+"#).unwrap());

/// Drops what belongs to the text around a link, as in "(see https://youtu.be/x)."
pub fn trim_link(link: &str) -> &str {
    let link = link.trim_end_matches([',', ';', '.']);
    match link.strip_suffix(')') {
        Some(inner) if !inner.contains('(') => inner,
        _ => link,
    }
}

pub fn is_noise(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if !NOISE_WORDS.is_match(trimmed) {
        return false;
    }
    let stripped = NOISE_WORDS.replace_all(trimmed, " ");
    let without_symbols = NON_WORD_DIGIT.replace_all(&stripped, "");
    without_symbols.trim().is_empty()
}

pub fn clean_uploader(uploader: Option<&str>) -> String {
    let mut name = uploader.unwrap_or("").trim().to_string();
    if let Some(pos) = name.rfind(" - Topic") {
        if pos + " - Topic".len() == name.len() {
            name.truncate(pos);
        }
    }
    if name.ends_with("VEVO") {
        name.truncate(name.len() - 4);
        name = name.trim().to_string();
    }
    OFFICIAL_SUFFIX.replace(&name, "").trim().to_string()
}

pub fn parse_artist_title(title: &str, uploader: Option<&str>) -> (String, String) {
    let text = BRACKETS
        .replace_all(title, |caps: &regex::Captures| {
            let inside = caps.get(1).map_or("", |m| m.as_str());
            if is_noise(inside) {
                ""
            } else {
                let m = caps.get(0).unwrap();
                &title[m.start()..m.end()]
            }
        })
        .trim()
        .to_string();

    let pipe_parts: Vec<&str> = PIPE_SEP
        .split(&text)
        .map(|p| p.trim())
        .filter(|p| !p.is_empty() && !is_noise(p))
        .collect();

    let (artist, mut track) = if pipe_parts.len() >= 2 {
        (pipe_parts[0].to_string(), pipe_parts[1].to_string())
    } else {
        let base_text = if !pipe_parts.is_empty() {
            pipe_parts[0]
        } else {
            &text
        };
        // Only the first dash separates: "Artist - Song - Live" keeps "Song - Live".
        let dash_parts: Vec<&str> = DASH_SEP.splitn(base_text, 2).map(|p| p.trim()).collect();
        if dash_parts.len() == 2 && !dash_parts[0].is_empty() && !dash_parts[1].is_empty() {
            (dash_parts[0].to_string(), dash_parts[1].to_string())
        } else {
            (clean_uploader(uploader), base_text.to_string())
        }
    };

    track = track
        .trim_matches(|c| c == ' ' || c == '-' || c == '–' || c == '—' || c == '|')
        .to_string();
    if track.is_empty() {
        track = title.trim().to_string();
    }

    (artist.trim().to_string(), track)
}

pub fn identify_platform(url: &str) -> &'static str {
    let lower = url.to_lowercase();
    if lower.contains("youtube.com") || lower.contains("youtu.be") {
        "YouTube"
    } else if lower.contains("facebook.com") || lower.contains("fb.watch") {
        "Facebook"
    } else if lower.contains("tiktok.com") {
        "TikTok"
    } else if lower.contains("soundcloud.com") {
        "SoundCloud"
    } else {
        "Video Link"
    }
}

pub fn is_valid_url(url: &str) -> bool {
    SUPPORTED_URL.is_match(url.trim())
}

/// Every link in a pasted text, in order and without repeats. Links with http(s) may lead to
/// any site yt-dlp knows, others only count when they lead to a supported one.
pub fn extract_links(text: &str) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let found = match HTTP_LINK.find(word) {
            Some(link) => link.as_str().to_string(),
            None if is_valid_url(word) => format!("https://{word}"),
            None => continue,
        };
        let link = trim_link(&found);
        if !links.iter().any(|known| known == link) {
            links.push(link.to_string());
        }
    }
    links
}

pub fn get_ffmpeg_path() -> Option<PathBuf> {
    find_tool("ffmpeg")
}

pub fn get_ytdlp_path() -> Option<PathBuf> {
    find_tool("yt-dlp")
}

/// Looks on PATH, next to the app, in the working folder, then where installers put it.
fn find_tool(name: &str) -> Option<PathBuf> {
    if let Ok(path) = which::which(name) {
        return Some(path);
    }

    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    app_dir
        .into_iter()
        .chain(std::env::current_dir().ok())
        .flat_map(|dir| [dir.join(&file), dir.join("bin").join(&file)])
        .chain(installed_copies(&file))
        .find(|path| path.is_file())
}

/// Where winget and pip put programs. These folders are often missing on the PATH: pip only
/// prints a warning about it, and winget's change does not reach programs already running.
#[cfg(windows)]
fn installed_copies(file: &str) -> Vec<PathBuf> {
    let folder = |variable: &str| std::env::var_os(variable).map(PathBuf::from);
    let local = folder("LOCALAPPDATA").unwrap_or_default();
    let mut copies = vec![local.join("Microsoft/WinGet/Links").join(file)];
    let roaming = folder("APPDATA").unwrap_or_default();
    for pythons in [local.join("Programs/Python"), roaming.join("Python")] {
        let versions = fs::read_dir(pythons).into_iter().flatten().flatten();
        copies.extend(versions.map(|version| version.path().join("Scripts").join(file)));
    }
    copies
}

#[cfg(not(windows))]
fn installed_copies(_file: &str) -> Vec<PathBuf> {
    Vec::new()
}

pub fn default_download_dir() -> PathBuf {
    if let Some(music) = dirs::audio_dir() {
        if music.exists() {
            return music;
        }
    }
    dirs::download_dir().unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    pub url: String,
    /// A key from `AUDIO_FORMATS`.
    pub format: String,
    /// MP3 quality in kbps, ignored by the other formats.
    pub bitrate: String,
    pub output_dir: PathBuf,
    pub embed_thumbnail: bool,
    /// Split "Artist - Title" out of the video title when the site names no artist.
    pub parse_metadata: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadEvent {
    Title(String),
    /// Percent from 0 to 100, bytes per second, seconds left. Unknown values are 0.
    Downloading {
        percent: f64,
        speed: u64,
        eta: u64,
    },
    Converting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    FfmpegMissing,
    YtdlpMissing,
    /// The video is private or only shown to signed-in users.
    Private,
    Unavailable,
    /// The site takes this computer for a bot, or saw too many requests from it.
    Blocked,
    /// Anything else, in the words of the tool that failed.
    Failed(String),
}

impl DownloadError {
    /// The reason in the current interface language.
    pub fn message(&self) -> String {
        match self {
            DownloadError::Cancelled => t("err_cancelled", &[]),
            DownloadError::FfmpegMissing => t("err_no_ffmpeg", &[]),
            DownloadError::YtdlpMissing => t("err_no_ytdlp", &[]),
            DownloadError::Private => t("err_private", &[]),
            DownloadError::Unavailable => t("err_unavailable", &[]),
            DownloadError::Blocked => t("err_blocked", &[]),
            DownloadError::Failed(reason) => reason.clone(),
        }
    }
}

pub trait Downloader: Send + Sync {
    /// Runs one download to its end on the calling thread and returns the saved file.
    fn download(
        &self,
        request: &DownloadRequest,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(DownloadEvent),
    ) -> Result<PathBuf, DownloadError>;
}

/// Downloads with yt-dlp and converts with ffmpeg.
#[derive(Debug, Clone, Default)]
pub struct MediaDownloader {
    tools: Option<(PathBuf, PathBuf)>,
}

impl MediaDownloader {
    /// Looks the tools up for every download, so installing one needs no restart.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_tools(ffmpeg: PathBuf, ytdlp: PathBuf) -> Self {
        Self {
            tools: Some((ffmpeg, ytdlp)),
        }
    }

    fn find_tools(&self) -> Result<(PathBuf, YtDlp), DownloadError> {
        if let Some((ffmpeg, ytdlp)) = &self.tools {
            return Ok((ffmpeg.clone(), YtDlp::program(ytdlp.clone())));
        }
        let ffmpeg = get_ffmpeg_path().ok_or(DownloadError::FfmpegMissing)?;
        let ytdlp = YtDlp::find().ok_or(DownloadError::YtdlpMissing)?;
        Ok((ffmpeg, ytdlp))
    }
}

impl Downloader for MediaDownloader {
    fn download(
        &self,
        request: &DownloadRequest,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(DownloadEvent),
    ) -> Result<PathBuf, DownloadError> {
        let format = audio_format(&request.format)
            .ok_or_else(|| DownloadError::Failed(format!("format: {}", request.format)))?;
        let (ffmpeg, ytdlp) = self.find_tools()?;
        prepare_output_dir(&request.output_dir)
            .map_err(|e| DownloadError::Failed(format!("{}: {e}", request.output_dir.display())))?;

        // Everything happens in a private folder. Nothing shows up in the user's folder
        // until the finished file does, whatever goes wrong before that.
        let work = WorkDir::new().map_err(|e| DownloadError::Failed(e.to_string()))?;
        let fetched = fetch(&ytdlp, &ffmpeg, request, format, &work, cancel, on_event)?;
        on_event(DownloadEvent::Converting);

        let partial = PartialFile::new(&request.output_dir, format.key);
        convert(&ffmpeg, &fetched, request, format, cancel, partial.path())?;

        let stem = safe_file_stem(&fetched.info.title);
        let target = free_path(&request.output_dir, &stem, format.key);
        partial
            .save_as(&target)
            .map_err(|e| DownloadError::Failed(format!("{}: {e}", target.display())))?;
        Ok(target)
    }
}

/// Creates the folder and proves that files can be written there, before a long download.
fn prepare_output_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let probe = PartialFile::new(dir, "tmp");
    fs::write(probe.path(), b"")
}

/// How to start yt-dlp: its own program, or the Python module when only that is installed.
struct YtDlp {
    program: PathBuf,
    args: &'static [&'static str],
}

impl YtDlp {
    fn program(program: PathBuf) -> Self {
        Self { program, args: &[] }
    }

    fn find() -> Option<Self> {
        get_ytdlp_path().map(Self::program).or_else(|| {
            ["python3", "python"]
                .iter()
                .find_map(|name| which::which(name).ok())
                .map(|program| Self {
                    program,
                    args: &["-m", "yt_dlp"],
                })
        })
    }
}

/// What the site says about the video. Missing details are empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SourceInfo {
    title: String,
    uploader: String,
    track: String,
    artist: String,
}

impl SourceInfo {
    fn from_json(json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(json).ok()?;
        let text = |key: &str| match &value[key] {
            Value::String(text) => text.trim().to_string(),
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        };
        let first_of = |a: &str, b: &str| {
            let text_a = text(a);
            if text_a.is_empty() {
                text(b)
            } else {
                text_a
            }
        };
        Some(Self {
            title: text("title"),
            uploader: first_of("uploader", "channel"),
            track: text("track"),
            artist: first_of("artists", "artist"),
        })
    }

    /// The artist and title tags of the finished file.
    fn tags(&self, parse_title: bool) -> (String, String) {
        if parse_title && self.track.is_empty() && self.artist.is_empty() {
            return parse_artist_title(&self.title, Some(&self.uploader));
        }
        let pick = |a: &String, b: &String| if a.is_empty() { b } else { a }.clone();
        (
            pick(&self.artist, &self.uploader),
            pick(&self.track, &self.title),
        )
    }
}

#[derive(Debug)]
struct Fetched {
    info: SourceInfo,
    audio: PathBuf,
    cover: Option<PathBuf>,
}

const PROGRESS_MARK: &str = "M2M-PROGRESS|";
const INFO_MARK: &str = "M2M-INFO|";
const FILE_MARK: &str = "M2M-FILE|";

#[derive(Debug, PartialEq)]
enum OutputLine {
    Info(SourceInfo),
    Progress { percent: f64, speed: u64, eta: u64 },
    File(PathBuf),
}

fn parse_output_line(line: &str) -> Option<OutputLine> {
    if let Some(json) = line.strip_prefix(INFO_MARK) {
        return SourceInfo::from_json(json).map(OutputLine::Info);
    }
    if let Some(path) = line.strip_prefix(FILE_MARK) {
        return Some(OutputLine::File(PathBuf::from(path)));
    }

    let mut fields = line.strip_prefix(PROGRESS_MARK)?.split('|');
    let finished = fields.next() == Some("finished");
    // yt-dlp prints "NA" for what it does not know.
    let mut number = || {
        fields
            .next()
            .and_then(|field| field.trim().parse::<f64>().ok())
            .filter(|number| number.is_finite() && *number > 0.0)
    };
    let downloaded = number().unwrap_or(0.0);
    let (exact_total, estimated_total) = (number(), number());
    let speed = number().unwrap_or(0.0) as u64;
    let eta = number().unwrap_or(0.0) as u64;
    let percent = match exact_total.or(estimated_total) {
        _ if finished => 100.0,
        Some(total) => (downloaded / total * 100.0).min(100.0),
        None => 0.0,
    };
    Some(OutputLine::Progress {
        percent,
        speed,
        eta,
    })
}

fn fetch_args(
    request: &DownloadRequest,
    format: &AudioFormat,
    ffmpeg: &Path,
    work: &Path,
    js_runtimes: bool,
) -> Vec<OsString> {
    let progress = format!(
        "download:{PROGRESS_MARK}%(progress.status)s|%(progress.downloaded_bytes)s\
         |%(progress.total_bytes)s|%(progress.total_bytes_estimate)s\
         |%(progress.speed)s|%(progress.eta)s"
    );
    let info = format!("before_dl:{INFO_MARK}%(.{{title,uploader,channel,track,artist,artists}})j");
    let file = format!("after_move:{FILE_MARK}%(filepath)s");

    let mut args: Vec<OsString> = [
        // Without this, yt-dlp writes in the system code page and accents get lost.
        "--encoding",
        "utf-8",
        // A link from inside a playlist, or to one, still means one song.
        "--no-playlist",
        "--playlist-items",
        "1",
        "--no-download-archive",
        "--embed-metadata",
        "--newline",
        "--no-quiet",
        "--progress",
        "--progress-template",
        &progress,
        "--print",
        &info,
        "--print",
        &file,
        "-f",
        format.ytdlp_source,
        "-o",
        "audio.%(ext)s",
    ]
    .map(OsString::from)
    .to_vec();
    args.extend(["-P".into(), work.into()]);
    args.extend(["--ffmpeg-location".into(), ffmpeg.into()]);
    if request.embed_thumbnail && format.cover {
        args.extend(["--write-thumbnail", "-o", "thumbnail:cover.%(ext)s"].map(OsString::from));
    }
    if js_runtimes {
        // yt-dlp only turns on deno by itself. Without any runtime, YouTube hides formats.
        for runtime in ["node", "quickjs", "bun"] {
            args.extend(["--js-runtimes", runtime].map(OsString::from));
        }
    }
    // Nothing after "--" is read as an option, whatever the link looks like.
    args.extend(["--".into(), request.url.as_str().into()]);
    args
}

fn fetch(
    ytdlp: &YtDlp,
    ffmpeg: &Path,
    request: &DownloadRequest,
    format: &AudioFormat,
    work: &WorkDir,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(DownloadEvent),
) -> Result<Fetched, DownloadError> {
    let mut info = SourceInfo::default();
    let mut audio = None;
    let mut run = |js_runtimes: bool| {
        let args = fetch_args(request, format, ffmpeg, work.path(), js_runtimes);
        let mut command = background_command(&ytdlp.program);
        command.args(ytdlp.args).args(args);
        run_lines(&mut command, cancel, |line| match parse_output_line(line) {
            Some(OutputLine::Info(found)) => {
                on_event(DownloadEvent::Title(found.title.clone()));
                info = found;
            }
            Some(OutputLine::Progress {
                percent,
                speed,
                eta,
            }) => on_event(DownloadEvent::Downloading {
                percent,
                speed,
                eta,
            }),
            Some(OutputLine::File(path)) => audio = Some(path),
            None => {}
        })
    };

    let mut finished = run(true).map_err(ytdlp_start_error)?;
    let too_old = |line: &String| line.contains("no such option: --js-runtimes");
    if !finished.status.success() && finished.stderr.iter().any(too_old) {
        finished = run(false).map_err(ytdlp_start_error)?;
    }

    match audio.filter(|path: &PathBuf| path.is_file()) {
        Some(audio) if finished.status.success() => Ok(Fetched {
            info,
            audio,
            cover: find_cover(work.path()),
        }),
        _ => Err(ytdlp_error(&finished)),
    }
}

fn find_cover(work: &Path) -> Option<PathBuf> {
    fs::read_dir(work)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.file_stem().is_some_and(|stem| stem == "cover"))
}

fn ytdlp_start_error(error: ProcessError) -> DownloadError {
    match error {
        ProcessError::Cancelled => DownloadError::Cancelled,
        ProcessError::Start(e) if e.kind() == io::ErrorKind::NotFound => {
            DownloadError::YtdlpMissing
        }
        other => DownloadError::Failed(format!("yt-dlp: {other}")),
    }
}

fn ytdlp_error(finished: &Finished) -> DownloadError {
    /// What the `python` placeholder of the Microsoft Store returns when it is not installed.
    const NO_PYTHON: i32 = 9009;
    let lines = &finished.stderr;
    if finished.status.code() == Some(NO_PYTHON)
        || lines.iter().any(|l| l.contains("No module named yt_dlp"))
    {
        return DownloadError::YtdlpMissing;
    }

    // Warnings can follow the error, so take the error itself rather than the last line.
    let Some(error) = lines.iter().find_map(|line| line.strip_prefix("ERROR:")) else {
        return DownloadError::Failed(finished.reason("yt-dlp"));
    };
    explain(error)
}

/// Turns the words of yt-dlp, or of the site it quotes, into a reason of our own.
fn explain(error: &str) -> DownloadError {
    let mentions = |words: &[&str]| words.iter().any(|word| error.contains(word));
    // First, because YouTube words these like a video that needs an account or is gone.
    if mentions(&["not a bot", "captcha", "rate-limited", "Too Many Requests"]) {
        DownloadError::Blocked
    } else if mentions(&[
        "Private video",
        "Sign in",
        "members-only",
        "registered users",
        "--cookies",
    ]) {
        DownloadError::Private
    } else if mentions(&["Video unavailable", "This video is unavailable"])
        && !mentions(&["in your country"])
    {
        DownloadError::Unavailable
    } else {
        let reason = error.split("; please report this issue").next();
        DownloadError::Failed(shorten(reason.unwrap_or(error).trim(), 300))
    }
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut short: String = text.chars().take(limit - 1).collect();
    short.push('…');
    short
}

/// Encodes the downloaded stream, or copies it when it already has the wanted codec, and adds
/// tags and cover in the same pass.
fn convert(
    ffmpeg: &Path,
    fetched: &Fetched,
    request: &DownloadRequest,
    format: &AudioFormat,
    cancel: &AtomicBool,
    output: &Path,
) -> Result<(), DownloadError> {
    let copy = format.copied_codec.is_some_and(|codec| {
        audio::probe_with(ffmpeg, &fetched.audio).is_ok_and(|found| found.codec == codec)
    });
    let tags = fetched.info.tags(request.parse_metadata);
    let run = |cover: Option<&Path>| {
        let mut command = background_command(ffmpeg);
        command.args(convert_args(
            &fetched.audio,
            cover,
            format,
            &request.bitrate,
            copy,
            &tags,
            output,
        ));
        run_lines(&mut command, cancel, |_| {}).map_err(|error| match error {
            ProcessError::Cancelled => DownloadError::Cancelled,
            other => DownloadError::Failed(format!("ffmpeg: {other}")),
        })
    };

    let mut finished = run(fetched.cover.as_deref())?;
    if !finished.status.success() && fetched.cover.is_some() {
        // A picture that ffmpeg cannot read is no reason to lose the song.
        finished = run(None)?;
    }
    if finished.status.success() {
        Ok(())
    } else {
        Err(DownloadError::Failed(finished.reason("ffmpeg")))
    }
}

fn convert_args(
    source: &Path,
    cover: Option<&Path>,
    format: &AudioFormat,
    bitrate: &str,
    copy: bool,
    (artist, title): &(String, String),
    output: &Path,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-hide_banner", "-v", "error", "-nostdin", "-y", "-i"]
        .map(OsString::from)
        .to_vec();
    args.push(source.into());
    if let Some(cover) = cover {
        args.extend(["-i".into(), cover.into()]);
        // Square JPEG, 600x600: small, and every player can show it. Moving pictures are cut
        // to their first frame in the filter. `-frames:v 1` would end the song with it.
        args.extend(
            [
                "-filter_complex",
                "[1:v:0]trim=end_frame=1,crop='min(iw,ih)':'min(iw,ih)',scale=600:600[cover]",
                "-map",
                "0:a:0",
                "-map",
                "[cover]",
                "-c:v",
                "mjpeg",
                "-q:v",
                "3",
            ]
            .map(OsString::from),
        );
        args.extend(audio::COVER_ARGS.map(OsString::from));
    } else {
        args.extend(["-map", "0:a:0"].map(OsString::from));
    }

    if copy {
        args.extend(["-c:a", "copy"].map(OsString::from));
    } else {
        args.extend(format.encoder_args(bitrate).into_iter().map(OsString::from));
    }
    args.extend(
        format
            .tag_args(title, artist)
            .into_iter()
            .map(OsString::from),
    );
    args.push(output.into());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_errors_are_explained_from_the_words_of_the_site() {
        let cases = [
            ("Video unavailable", DownloadError::Unavailable),
            ("This video is unavailable", DownloadError::Unavailable),
            (
                "Video unavailable. This video has been removed by the uploader",
                DownloadError::Unavailable,
            ),
            (
                "Private video. Sign in if you've been granted access to this video",
                DownloadError::Private,
            ),
            (
                "Join this channel to get access to members-only content like this video",
                DownloadError::Private,
            ),
            (
                "This video is only available for registered users. Use --cookies",
                DownloadError::Private,
            ),
            (
                "Sign in to confirm you’re not a bot. Use --cookies",
                DownloadError::Blocked,
            ),
            (
                "Error. YouTube is requiring a captcha challenge before playback",
                DownloadError::Blocked,
            ),
        ];
        for (words, expected) in cases {
            assert_eq!(explain(&format!("[youtube] x: {words}")), expected);
        }

        // The video is there, so only the site's own words are true.
        let country = "[youtube] x: Video unavailable. This video contains content from SME, \
                       who has blocked it in your country on copyright grounds";
        assert_eq!(explain(country), DownloadError::Failed(country.to_string()));
    }

    #[test]
    fn test_parse_artist_title() {
        let (artist, track) = parse_artist_title(
            "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)",
            None,
        );
        assert_eq!(artist, "Rick Astley");
        assert_eq!(track, "Never Gonna Give You Up");

        let (artist2, track2) = parse_artist_title(
            "SƠN TÙNG M-TP | CHÚNG TA CỦA TƯƠNG LAI | OFFICIAL MUSIC VIDEO",
            None,
        );
        assert_eq!(artist2, "SƠN TÙNG M-TP");
        assert_eq!(track2, "CHÚNG TA CỦA TƯƠNG LAI");

        let (artist3, track3) = parse_artist_title("Đen - Bài Này Chill Phết ft. MIN (M/V)", None);
        assert_eq!(artist3, "Đen");
        assert_eq!(track3, "Bài Này Chill Phết ft. MIN");

        let (artist4, track4) =
            parse_artist_title("Shape of You [Official Lyric Video]", Some("Ed Sheeran"));
        assert_eq!(artist4, "Ed Sheeran");
        assert_eq!(track4, "Shape of You");
    }

    #[test]
    fn test_platform_identification() {
        assert_eq!(
            identify_platform("https://www.youtube.com/watch?v=123"),
            "YouTube"
        );
        assert_eq!(identify_platform("https://fb.watch/123"), "Facebook");
        assert_eq!(
            identify_platform("https://tiktok.com/@user/video/123"),
            "TikTok"
        );
    }

    #[test]
    fn test_only_the_first_dash_separates_the_artist() {
        let tags = |title: &str| parse_artist_title(title, Some("Channel"));
        let expected = ("Artist".to_string(), "Song - Live 2024".to_string());
        assert_eq!(tags("Artist - Song - Live 2024"), expected);
        // Dashes inside a word or a name separate nothing.
        let expected = ("Channel".to_string(), "Anti-Hero".to_string());
        assert_eq!(tags("Anti-Hero"), expected);
    }

    fn info(title: &str, uploader: &str, track: &str, artist: &str) -> SourceInfo {
        SourceInfo {
            title: title.to_string(),
            uploader: uploader.to_string(),
            track: track.to_string(),
            artist: artist.to_string(),
        }
    }

    #[test]
    fn test_tags_prefer_what_the_site_knows() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let video = info("Đen - Trốn Tìm (Official MV)", "Đen Vâu Official", "", "");
        assert_eq!(video.tags(true), pair("Đen", "Trốn Tìm"));
        assert_eq!(
            video.tags(false),
            pair("Đen Vâu Official", "Đen - Trốn Tìm (Official MV)")
        );

        let song = info("Đen - Trốn Tìm", "Đen - Topic", "Trốn Tìm", "Đen, MTV Band");
        assert_eq!(song.tags(true), pair("Đen, MTV Band", "Trốn Tìm"));
        assert_eq!(song.tags(false), pair("Đen, MTV Band", "Trốn Tìm"));
        let only_track = info("Whatever - Title", "Channel", "Track", "");
        assert_eq!(only_track.tags(true), pair("Channel", "Track"));
    }

    #[test]
    fn test_source_info_reads_every_shape_of_artist() {
        let read = |json: &str| SourceInfo::from_json(json).unwrap();
        // Missing details are left out by yt-dlp, or null.
        assert_eq!(
            read(r#"{"title": " S\u01a1n ", "channel": "C", "uploader": null}"#),
            info("Sơn", "C", "", "")
        );
        assert_eq!(
            read(r#"{"artists": ["A", "B"], "artist": "X"}"#).artist,
            "A, B"
        );
        assert_eq!(read(r#"{"artists": [], "artist": "X"}"#).artist, "X");
        assert_eq!(SourceInfo::from_json("not json"), None);
    }

    #[test]
    fn test_progress_lines() {
        let progress = |percent: f64, speed: u64, eta: u64| {
            Some(OutputLine::Progress {
                percent,
                speed,
                eta,
            })
        };
        let parse = |fields: &str| parse_output_line(&format!("{PROGRESS_MARK}{fields}"));
        assert_eq!(
            parse("downloading|250|1000|NA|2048.7|3"),
            progress(25.0, 2048, 3)
        );
        assert_eq!(
            parse("downloading|250|NA|500.0|NA|NA"),
            progress(50.0, 0, 0)
        );
        // An estimate can be too low, and a live stream has no total at all.
        assert_eq!(parse("downloading|900|NA|500|NA|NA"), progress(100.0, 0, 0));
        assert_eq!(parse("downloading|900|NA|NA|NA|NA"), progress(0.0, 0, 0));
        assert_eq!(parse("downloading|nan|inf|-5|x"), progress(0.0, 0, 0));
        assert_eq!(parse("finished|900|NA|NA|NA|NA"), progress(100.0, 0, 0));
        assert_eq!(parse_output_line("[download] 12% of 3.4MiB"), None);
        assert_eq!(parse_output_line("M2M-INFO|{broken"), None);
    }

    #[test]
    fn test_one_link_is_one_song_and_never_an_option() {
        let request = DownloadRequest {
            url: "--exec=calc".to_string(),
            format: "mp3".to_string(),
            bitrate: "320".to_string(),
            output_dir: PathBuf::from("music"),
            embed_thumbnail: true,
            parse_metadata: true,
        };
        let args_of = |request: &DownloadRequest, js_runtimes: bool| -> Vec<String> {
            let format = audio_format(&request.format).unwrap();
            fetch_args(
                request,
                format,
                Path::new("ff mpeg"),
                Path::new("work"),
                js_runtimes,
            )
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
        };
        let args = args_of(&request, true);
        assert_eq!(args[args.len() - 2..], ["--", "--exec=calc"]);
        for option in ["--no-playlist", "--write-thumbnail", "--js-runtimes"] {
            assert!(args.iter().any(|arg| arg == option), "{option}");
        }
        assert!(!args_of(&request, false).contains(&"--js-runtimes".to_string()));
        // WAV files hold no picture.
        let wav = DownloadRequest {
            format: "wav".to_string(),
            ..request
        };
        assert!(!args_of(&wav, true).contains(&"--write-thumbnail".to_string()));
    }

    #[test]
    fn test_the_cover_never_ends_the_song() {
        let args: Vec<String> = convert_args(
            Path::new("audio.webm"),
            Some(Path::new("cover.webp")),
            &audio::AUDIO_FORMATS[0],
            "320",
            false,
            &("Artist".to_string(), "Title".to_string()),
            Path::new("out.mp3"),
        )
        .into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect();
        // Both make ffmpeg stop everything after the single frame of the picture.
        assert!(!args.iter().any(|arg| arg.starts_with("-frames")));
        assert!(!args.contains(&"-shortest".to_string()));
    }

    #[test]
    fn test_text_around_a_link_is_dropped() {
        for text in [
            "(https://vimeo.com/5)",
            "xem https://vimeo.com/5; hay",
            "\"https://vimeo.com/5\"",
        ] {
            assert_eq!(extract_links(text), ["https://vimeo.com/5"], "{text}");
        }
        let with_brackets = "https://example.com/watch_(live)";
        assert_eq!(extract_links(with_brackets), [with_brackets]);
    }
}
