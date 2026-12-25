//! The audio engine on top of ffmpeg: formats, probing, waveforms, cutting and joining.

use crate::downloader::get_ffmpeg_path;
use crate::files::{same_file, PartialFile};
use crate::i18n::t;
use crate::process::{background_command, run_capture, run_lines, ProcessError};
use once_cell::sync::Lazy;
use regex::Regex;
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// What CDs use. Old stereos and car units play it, 48 kHz is not a given there.
pub const SAMPLE_RATE: u32 = 44100;

/// Shorter selections are not worth a file, and some encoders fail on them.
pub const MIN_CLIP_SECONDS: f64 = 0.1;

/// Windows loads a preview into memory as a whole, so an hour-long mix is cut here.
const MAX_PREVIEW_SECONDS: f64 = 600.0;

/// Marks the picture as front cover, otherwise some players ignore it.
pub const COVER_ARGS: [&str; 6] = [
    "-disposition:v:0",
    "attached_pic",
    "-metadata:s:v",
    "title=Album cover",
    "-metadata:s:v",
    "comment=Cover (front)",
];

pub struct AudioFormat {
    /// Also the file extension.
    pub key: &'static str,
    pub label: &'static str,
    /// Qualities in kbps, best first. Empty for formats with a fixed quality.
    pub bitrates: &'static [&'static str],
    /// Whether the file can hold cover art.
    pub cover: bool,
    encoder: &'static [&'static str],
    /// Which stream yt-dlp should pick.
    pub ytdlp_source: &'static str,
    /// A download with this codec is repackaged as it is instead of being encoded again.
    pub copied_codec: Option<&'static str>,
}

/// The formats that speakers, car stereos and phones commonly play.
pub static AUDIO_FORMATS: [AudioFormat; 4] = [
    AudioFormat {
        key: "mp3",
        label: "MP3",
        bitrates: &["320", "192", "128"],
        cover: true,
        encoder: &["-c:a", "libmp3lame"],
        ytdlp_source: "bestaudio/best",
        copied_codec: Some("mp3"),
    },
    AudioFormat {
        key: "m4a",
        label: "M4A (AAC)",
        bitrates: &[],
        cover: true,
        encoder: &["-c:a", "aac", "-b:a", "256k"],
        // The site's own AAC stream, so nothing is compressed a second time.
        ytdlp_source: "bestaudio[ext=m4a]/bestaudio/best",
        copied_codec: Some("aac"),
    },
    AudioFormat {
        key: "flac",
        label: "FLAC",
        bitrates: &[],
        cover: true,
        encoder: &["-c:a", "flac", "-sample_fmt", "s16"],
        ytdlp_source: "bestaudio/best",
        copied_codec: None,
    },
    AudioFormat {
        key: "wav",
        label: "WAV",
        bitrates: &[],
        cover: false,
        encoder: &["-c:a", "pcm_s16le"],
        ytdlp_source: "bestaudio/best",
        copied_codec: None,
    },
];

pub fn audio_format(key: &str) -> Option<&'static AudioFormat> {
    AUDIO_FORMATS.iter().find(|format| format.key == key)
}

pub fn is_mp3_bitrate(bitrate: &str) -> bool {
    AUDIO_FORMATS[0].bitrates.contains(&bitrate)
}

impl AudioFormat {
    pub fn encoder_args(&self, bitrate: &str) -> Vec<String> {
        let mut args: Vec<String> = self.encoder.iter().map(|arg| arg.to_string()).collect();
        if !self.bitrates.is_empty() {
            args.extend(["-b:a".to_string(), format!("{bitrate}k")]);
        }
        args.extend(["-ar".to_string(), SAMPLE_RATE.to_string()]);
        args
    }

    /// Title and artist, left alone when empty.
    pub fn tag_args(&self, title: &str, artist: &str) -> Vec<String> {
        let mut args = Vec::new();
        if self.key == "mp3" {
            // Car stereos often cannot read ID3v2.4, which ffmpeg writes by default.
            args.extend(["-id3v2_version", "3", "-write_id3v1", "1"].map(String::from));
        }
        for (key, value) in [("title", title), ("artist", artist)] {
            if !value.is_empty() {
                args.extend(["-metadata".to_string(), format!("{key}={value}")]);
            }
        }
        args
    }
}

static DURATION: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"Duration:\s*(\d+:\d+:\d+(?:\.\d+)?)").unwrap());

static AUDIO_CODEC: Lazy<Regex> = Lazy::new(|| Regex::new(r"Stream #.*Audio: (\w+)").unwrap());

static TAG: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^\s{4}(\w+)\s*:\s?(.*)$").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub struct AudioInfo {
    pub duration: f64,
    pub title: String,
    pub artist: String,
    pub has_cover: bool,
    /// ffmpeg's name for the codec, such as "mp3", "aac" or "opus".
    pub codec: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipSpec {
    pub path: String,
    pub start: f64,
    pub end: f64,
}

impl ClipSpec {
    pub fn new<S: Into<String>>(path: S, start: f64, end: f64) -> Self {
        Self {
            path: path.into(),
            start,
            end,
        }
    }

    pub fn length(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportOptions {
    /// A key from `AUDIO_FORMATS`.
    pub format: String,
    pub bitrate: String,
    pub fade_in: f64,
    pub fade_out: f64,
    pub gain_db: f64,
    pub crossfade: f64,
    pub normalize: bool,
    pub title: String,
    pub artist: String,
    /// Takes the cover of the first clip along. Only set this when it has one.
    pub keep_cover: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: "mp3".to_string(),
            bitrate: "320".to_string(),
            fade_in: 0.0,
            fade_out: 0.0,
            gain_db: 0.0,
            crossfade: 0.0,
            normalize: false,
            title: String::new(),
            artist: String::new(),
            keep_cover: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    Cancelled,
    NoClips,
    /// The chosen file is one of the clips.
    SameFile,
    FfmpegMissing,
    Failed(String),
}

impl ExportError {
    /// The reason in the current interface language.
    pub fn message(&self) -> String {
        match self {
            ExportError::Cancelled => t("ed_export_cancelled", &[]),
            ExportError::NoClips => t("ed_err_no_clips", &[]),
            ExportError::SameFile => t("ed_err_same_file", &[]),
            ExportError::FfmpegMissing => t("err_no_ffmpeg", &[]),
            ExportError::Failed(reason) => t("ed_err_export", &[("error", reason)]),
        }
    }
}

pub fn format_time(seconds: f64, precise: bool) -> String {
    let seconds = if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    };
    // Round once, before splitting: 119.97 s is "2:00.0" and not "1:60.0".
    let text = if precise {
        format!("{seconds:.1}")
    } else {
        format!("{}", seconds.floor())
    };
    let (whole, tenths) = text.split_once('.').unwrap_or((&text, ""));
    let whole: u64 = whole.parse().unwrap_or(0);
    let (hours, minutes, secs) = (whole / 3600, whole / 60 % 60, whole % 60);

    let mut result = if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    };
    if precise {
        result.push('.');
        result.push_str(tenths);
    }
    result
}

/// Reads "1:23.5", "83,5" or "1:02:03" as seconds.
pub fn parse_time(text: &str) -> Result<f64, String> {
    let cleaned = text.trim().replace(',', ".");
    let parts: Vec<&str> = cleaned.split(':').collect();
    if parts.len() > 3 {
        return Err(text.to_string());
    }

    let mut total = 0.0;
    for part in parts {
        // `parse` also takes "nan" and "inf", which no later range check would catch.
        let value: f64 = part.parse().map_err(|_| text.to_string())?;
        if !value.is_finite() || value < 0.0 {
            return Err(text.to_string());
        }
        total = total * 60.0 + value;
    }
    Ok(total)
}

pub fn effective_crossfade(clips: &[ClipSpec], crossfade: f64) -> f64 {
    if clips.len() < 2 || crossfade <= 0.0 {
        return 0.0;
    }
    let min_len = clips
        .iter()
        .map(|c| c.length())
        .fold(f64::INFINITY, f64::min);
    crossfade.min(min_len / 2.0 - 0.05).max(0.0)
}

pub fn output_duration(clips: &[ClipSpec], crossfade: f64) -> f64 {
    let total: f64 = clips.iter().map(|c| c.length()).sum();
    let joins = clips.len().saturating_sub(1) as f64;
    (total - effective_crossfade(clips, crossfade) * joins).max(0.0)
}

pub fn probe<P: AsRef<Path>>(path: P) -> Result<AudioInfo, String> {
    let ffmpeg = get_ffmpeg_path().ok_or_else(|| t("err_no_ffmpeg", &[]))?;
    probe_with(&ffmpeg, path.as_ref())
}

pub fn probe_with(ffmpeg: &Path, path: &Path) -> Result<AudioInfo, String> {
    let output = background_command(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    // Without an output file ffmpeg always ends with an error, so its exit code says nothing.
    parse_probe(&String::from_utf8_lossy(&output.stderr))
}

fn parse_probe(report: &str) -> Result<AudioInfo, String> {
    let codec = AUDIO_CODEC
        .captures(report)
        .map(|found| found[1].to_string());
    let duration = DURATION
        .captures(report)
        .and_then(|found| parse_time(&found[1]).ok());
    let (Some(codec), Some(duration)) = (codec, duration) else {
        return Err(t("ed_err_not_audio", &[]));
    };

    let header = report.split("Stream #").next().unwrap_or("");
    let tag = |name: &str| {
        TAG.captures_iter(header)
            .filter(|found| found[1].eq_ignore_ascii_case(name))
            .last()
            .map(|found| found[2].trim().to_string())
            .unwrap_or_default()
    };
    Ok(AudioInfo {
        duration,
        title: tag("title"),
        artist: tag("artist"),
        has_cover: report.contains("(attached pic)"),
        codec,
    })
}

/// Loudness over time in `buckets` equal steps, scaled so that the loudest one is 1.
pub fn load_peaks<P: AsRef<Path>>(
    path: P,
    duration: f64,
    buckets: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, String> {
    let ffmpeg = get_ffmpeg_path().ok_or_else(|| t("err_no_ffmpeg", &[]))?;
    let rate = (2_000_000.0 / duration.max(1.0))
        .round()
        .clamp(400.0, 8000.0) as u32;

    let mut command = background_command(ffmpeg);
    command
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path.as_ref())
        .args(["-vn", "-ac", "1", "-ar", &rate.to_string()])
        .args(["-f", "s16le", "-"]);
    let (finished, bytes) = run_capture(&mut command, cancel).map_err(|e| e.to_string())?;
    if bytes.len() < 2 && !finished.status.success() {
        return Err(finished.reason("ffmpeg"));
    }
    Ok(peaks_of(&bytes, buckets))
}

fn peaks_of(pcm: &[u8], buckets: usize) -> Vec<f32> {
    let (samples, _) = pcm.as_chunks::<2>();
    let count = buckets.min(samples.len());
    let mut peaks: Vec<f32> = (0..count)
        .map(|i| {
            let range = i * samples.len() / count..(i + 1) * samples.len() / count;
            samples[range]
                .iter()
                .map(|bytes| f32::from(i16::from_le_bytes(*bytes)).abs())
                .fold(0.0, f32::max)
        })
        .collect();

    let top = peaks.iter().copied().fold(0.0, f32::max);
    if top > 0.0 {
        for peak in &mut peaks {
            *peak /= top;
        }
    }
    peaks
}

/// The ffmpeg arguments for cutting, joining and encoding `clips` into `out_path`.
pub fn build_export_args(
    clips: &[ClipSpec],
    out_path: &Path,
    options: &ExportOptions,
) -> Result<Vec<OsString>, ExportError> {
    if clips.is_empty() {
        return Err(ExportError::NoClips);
    }
    let format = audio_format(&options.format)
        .ok_or_else(|| ExportError::Failed(format!("format: {}", options.format)))?;

    let mut args: Vec<String> = ["-hide_banner", "-v", "error", "-nostdin", "-y"]
        .map(String::from)
        .to_vec();
    for clip in clips {
        args.extend([
            "-ss".to_string(),
            format!("{:.3}", clip.start),
            "-t".to_string(),
            format!("{:.3}", clip.length()),
            "-i".to_string(),
            clip.path.clone(),
        ]);
    }

    let mut filters = Vec::new();
    for i in 0..clips.len() {
        filters.push(format!(
            "[{}:a:0]aresample={},aformat=sample_fmts=fltp:channel_layouts=stereo,asetnsamples=n=1024:p=0[c{}]",
            i, SAMPLE_RATE, i
        ));
    }

    let xf = effective_crossfade(clips, options.crossfade);
    let joined = if clips.len() == 1 {
        "c0".to_string()
    } else if xf > 0.0 {
        let mut prev = "c0".to_string();
        for i in 1..clips.len() {
            let next_tag = format!("x{}", i);
            filters.push(format!(
                "[{}][c{}]acrossfade=d={:.3}:c1=tri:c2=tri[{}]",
                prev, i, xf, next_tag
            ));
            prev = next_tag;
        }
        prev
    } else {
        let mut inputs = String::new();
        for i in 0..clips.len() {
            inputs.push_str(&format!("[c{}]", i));
        }
        filters.push(format!("{}concat=n={}:v=0:a=1[j]", inputs, clips.len()));
        "j".to_string()
    };

    let total = output_duration(clips, options.crossfade);
    let mut effects = Vec::new();

    if options.fade_in > 0.0 {
        effects.push(format!(
            "afade=t=in:st=0:d={:.3}",
            options.fade_in.min(total)
        ));
    }
    if options.fade_out > 0.0 {
        let length = options.fade_out.min(total);
        effects.push(format!(
            "afade=t=out:st={:.3}:d={length:.3}",
            (total - length).max(0.0),
        ));
    }
    if options.gain_db.abs() > 0.001 {
        effects.push(format!("volume={:+.1}dB", options.gain_db));
    }
    if options.normalize {
        effects.push("loudnorm=I=-14:TP=-1.5:LRA=11".to_string());
    }
    // loudnorm raises the sample rate to 192 kHz, so bring it back at the end.
    effects.push(format!("aresample={}", SAMPLE_RATE));

    filters.push(format!("[{}]{}[out]", joined, effects.join(",")));

    args.extend(["-filter_complex".to_string(), filters.join(";")]);
    args.extend(["-map", "[out]"].map(String::from));
    if options.keep_cover && format.cover {
        args.extend(["-map", "0:v:0?", "-c:v", "copy"].map(String::from));
        args.extend(COVER_ARGS.map(String::from));
    }
    args.extend(format.encoder_args(&options.bitrate));
    args.extend(["-map_metadata", "-1", "-map_chapters", "-1"].map(String::from));
    args.extend(format.tag_args(&options.title, &options.artist));
    args.extend(["-progress", "pipe:1", "-nostats"].map(String::from));

    let mut args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
    args.push(out_path.into());
    Ok(args)
}

/// Exports to `target`. The file only takes that name once it is complete: a failed or
/// cancelled export leaves nothing behind and keeps an older file with that name.
pub fn export_audio(
    clips: &[ClipSpec],
    target: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    on_progress: impl FnMut(f64),
) -> Result<(), ExportError> {
    let ffmpeg = get_ffmpeg_path().ok_or(ExportError::FfmpegMissing)?;
    export_with(&ffmpeg, clips, target, options, cancel, on_progress)
}

pub fn export_with(
    ffmpeg: &Path,
    clips: &[ClipSpec],
    target: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f64),
) -> Result<(), ExportError> {
    if clips
        .iter()
        .any(|clip| same_file(Path::new(&clip.path), target))
    {
        return Err(ExportError::SameFile);
    }

    let folder = target.parent().unwrap_or(Path::new(""));
    let partial = PartialFile::new(folder, &options.format);
    let args = build_export_args(clips, partial.path(), options)?;
    let total = output_duration(clips, options.crossfade);

    let mut command = background_command(ffmpeg);
    command.args(args);
    let finished = run_lines(&mut command, cancel, |line| {
        let done = line
            .strip_prefix("out_time=")
            .and_then(|time| parse_time(time).ok());
        if let Some(done) = done.filter(|_| total > 0.0) {
            on_progress((done / total).min(1.0));
        }
    })
    .map_err(|error| match error {
        ProcessError::Cancelled => ExportError::Cancelled,
        other => ExportError::Failed(format!("ffmpeg: {other}")),
    })?;
    if !finished.status.success() {
        return Err(ExportError::Failed(finished.reason("ffmpeg")));
    }

    partial
        .save_as(target)
        .map_err(|e| ExportError::Failed(format!("{}: {e}", target.display())))
}

/// Writes the selected part to a WAV file for listening, without effects. Returns its length.
pub fn render_preview(clip: &ClipSpec, wav: &Path, cancel: &AtomicBool) -> Result<f64, String> {
    let ffmpeg = get_ffmpeg_path().ok_or_else(|| t("err_no_ffmpeg", &[]))?;
    let length = clip.length().min(MAX_PREVIEW_SECONDS);
    let mut command = background_command(ffmpeg);
    command
        .args(["-v", "error", "-nostdin", "-y"])
        .args(["-ss", &format!("{:.3}", clip.start)])
        .args(["-t", &format!("{length:.3}")])
        .args(["-i", &clip.path])
        .args(["-vn", "-ac", "2", "-ar", &SAMPLE_RATE.to_string()])
        .args(["-c:a", "pcm_s16le"])
        .arg(wav);
    let finished = run_lines(&mut command, cancel, |_| {}).map_err(|e| e.to_string())?;
    if finished.status.success() {
        Ok(length)
    } else {
        Err(finished.reason("ffmpeg"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_time() {
        assert_eq!(format_time(83.25, true), "1:23.2");
        assert_eq!(format_time(3723.0, true), "1:02:03.0");
        assert_eq!(format_time(213.4, false), "3:33");
        assert_eq!(format_time(-5.0, true), "0:00.0");
        assert_eq!(format_time(f64::NAN, true), "0:00.0");
    }

    #[test]
    fn test_format_time_rounds_into_the_next_minute() {
        assert_eq!(format_time(119.97, true), "2:00.0");
        assert_eq!(format_time(3599.96, true), "1:00:00.0");
        assert_eq!(format_time(119.97, false), "1:59");
    }

    #[test]
    fn test_parse_time() {
        assert_eq!(parse_time("1:23.5").unwrap(), 83.5);
        assert_eq!(parse_time("83,5").unwrap(), 83.5);
        assert_eq!(parse_time("1:02:03").unwrap(), 3723.0);
        assert_eq!(parse_time(" 7 ").unwrap(), 7.0);

        assert!(parse_time("").is_err());
        assert!(parse_time("abc").is_err());
        assert!(parse_time("1:2:3:4").is_err());
        assert!(parse_time("-1").is_err());
    }

    #[test]
    fn test_crossfade_calculations() {
        let clips = vec![ClipSpec::new("a", 0.0, 10.0), ClipSpec::new("b", 0.0, 3.0)];
        let xf = effective_crossfade(&clips, 5.0);
        assert!((xf - 1.45).abs() < 1e-4);

        assert_eq!(effective_crossfade(&clips[..1], 5.0), 0.0);
        assert!((output_duration(&clips, 1.0) - 12.0).abs() < 1e-4);
        assert!((output_duration(&clips, 0.0) - 13.0).abs() < 1e-4);
    }
    #[test]
    fn test_parse_time_rejects_what_is_not_a_time() {
        for text in ["nan", "inf", "-inf", "1:nan", "infinity", ":", "1:"] {
            assert!(parse_time(text).is_err(), "{text}");
        }
    }

    #[test]
    fn test_output_duration_without_clips() {
        assert_eq!(output_duration(&[], 2.0), 0.0);
    }

    #[test]
    fn test_parse_probe_reads_tags_codec_and_cover() {
        let report = "Input #0, mp3, from 'x.mp3':
  Metadata:
    title           : Nơi Này Có Anh
    artist          : SƠN TÙNG M-TP
    comment         : a : b
  Duration: 00:04:20.05, start: 0.025057, bitrate: 321 kb/s
  Stream #0:0: Audio: mp3 (mp3float), 44100 Hz, stereo, fltp, 320 kb/s
      Metadata:
        title           : not this one
  Stream #0:1: Video: mjpeg (Baseline), yuvj420p, 600x600, 90k tbr (attached pic)";
        let info = parse_probe(report).unwrap();
        assert!((info.duration - 260.05).abs() < 1e-9);
        assert_eq!(info.title, "Nơi Này Có Anh");
        assert_eq!(info.artist, "SƠN TÙNG M-TP");
        assert_eq!(info.codec, "mp3");
        assert!(info.has_cover);
    }

    #[test]
    fn test_parse_probe_rejects_files_without_sound() {
        let picture = "Input #0, png_pipe, from 'x.png':
  Duration: N/A, bitrate: N/A
  Stream #0:0: Video: png, rgba(pc), 64x64, 25 fps";
        assert!(parse_probe(picture).is_err());
        let silent_video = "Input #0, mov, from 'x.mp4':
  Duration: 00:00:05.00, start: 0.000000, bitrate: 90 kb/s
  Stream #0:0(und): Video: h264 (High), yuv420p, 640x360";
        assert!(parse_probe(silent_video).is_err());
        assert!(parse_probe("x.mp3: No such file or directory").is_err());
    }

    #[test]
    fn test_peaks_are_scaled_to_the_loudest_one() {
        let quiet: Vec<u8> = [100i16, -400, 50, 200]
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        assert_eq!(peaks_of(&quiet, 2), [1.0, 0.5]);
        assert_eq!(peaks_of(&quiet, 4), [0.25, 1.0, 0.125, 0.5]);
        assert_eq!(peaks_of(&quiet, 100).len(), 4);
        assert_eq!(peaks_of(&[0; 8], 2), [0.0, 0.0]);
        assert!(peaks_of(&[], 10).is_empty());
    }

    #[test]
    fn test_format_table() {
        let mp3 = audio_format("mp3").unwrap();
        assert_eq!(
            mp3.encoder_args("192").join(" "),
            "-c:a libmp3lame -b:a 192k -ar 44100"
        );
        let flac = audio_format("flac").unwrap();
        assert_eq!(
            flac.encoder_args("192").join(" "),
            "-c:a flac -sample_fmt s16 -ar 44100"
        );
        assert!(audio_format("ogg").is_none());
        assert!(is_mp3_bitrate("128") && !is_mp3_bitrate("999"));
    }

    #[test]
    fn test_export_needs_clips_and_a_known_format() {
        let out = Path::new("out.mp3");
        let options = ExportOptions::default();
        assert_eq!(
            build_export_args(&[], out, &options),
            Err(ExportError::NoClips)
        );
        let odd = ExportOptions {
            format: "ogg".to_string(),
            ..options
        };
        let clips = [ClipSpec::new("a.mp3", 0.0, 1.0)];
        assert!(matches!(
            build_export_args(&clips, out, &odd),
            Err(ExportError::Failed(_))
        ));
    }

    #[test]
    fn test_export_never_overwrites_one_of_its_clips() {
        let tmp = tempfile::tempdir().unwrap();
        let song = tmp.path().join("song.mp3");
        std::fs::write(&song, "original").unwrap();
        let clips = [
            ClipSpec::new("other.mp3", 0.0, 1.0),
            ClipSpec::new(song.to_string_lossy(), 0.0, 1.0),
        ];
        // The check comes before anything runs, so this needs no ffmpeg.
        let result = export_with(
            Path::new("no-such-ffmpeg"),
            &clips,
            &song,
            &ExportOptions::default(),
            &AtomicBool::new(false),
            |_| {},
        );
        assert_eq!(result, Err(ExportError::SameFile));
        assert_eq!(std::fs::read_to_string(&song).unwrap(), "original");
    }
}
