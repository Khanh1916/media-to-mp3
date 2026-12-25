//! Tests for everything that starts another program, without network, yt-dlp or ffmpeg.
//!
//! This test runs without the standard harness, because it plays two roles: a copy of it
//! named `yt-dlp` or `ffmpeg` behaves like that tool. The video link then decides what the
//! fake yt-dlp does, for example `https://fake/flood`.

use media_to_mp3::audio::{
    export_with, load_peaks, probe_with, ClipSpec, ExportError, ExportOptions, AUDIO_FORMATS,
};
use media_to_mp3::downloader::{
    get_ffmpeg_path, DownloadError, DownloadEvent, DownloadRequest, Downloader, MediaDownloader,
};
use media_to_mp3::process::{background_command, run_capture, run_lines, ProcessError};
use media_to_mp3::queue::{DownloadQueue, CANCELLED, DONE, DOWNLOADING};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const TITLE: &str = "SƠN TÙNG M-TP - Nơi Này Có Anh / 100% \"Live\" & more | (Official Video)";
const SAVED_NAME: &str =
    "SƠN TÙNG M-TP - Nơi Này Có Anh ⧸ 100% ＂Live＂ & more ｜ (Official Video)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let program = std::env::current_exe().unwrap();
    match program.file_stem().unwrap().to_str() {
        Some("yt-dlp") => fake_ytdlp(&args),
        Some("ffmpeg") => fake_ffmpeg(&args),
        _ => run_tests(&args),
    }
}

// ---------------------------------------------------------------- the fake tools

fn value_after<'a>(args: &'a [String], option: &str) -> Option<&'a str> {
    let index = args.iter().position(|arg| arg == option)?;
    args.get(index + 1).map(String::as_str)
}

/// More than any pipe holds, so whoever does not read it stops the program.
fn flood_stderr() {
    let mut stderr = std::io::stderr().lock();
    for i in 0..20_000 {
        writeln!(
            stderr,
            "WARNING: something the user never asked about, number {i}"
        )
        .unwrap();
    }
}

/// Keeps running, and shows it by growing a file.
fn run_forever(heartbeat: &Path) -> ! {
    loop {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(heartbeat)
            .unwrap();
        file.write_all(b".").unwrap();
        thread::sleep(Duration::from_millis(20));
    }
}

fn fake_ytdlp(args: &[String]) {
    // The link has to come last and behind "--", so that it can never be an option.
    let [.., dashes, link] = args else { exit(2) };
    if dashes != "--" {
        eprintln!("yt-dlp: error: the link could be taken for an option");
        exit(2);
    }
    for option in ["--no-playlist", "--newline", "--embed-metadata"] {
        if !args.iter().any(|arg| arg == option) {
            eprintln!("ERROR: {option} is missing");
            exit(1);
        }
    }
    let mode = link.rsplit('/').next().unwrap_or("");
    if mode == "old-version" && args.iter().any(|arg| arg == "--js-runtimes") {
        eprintln!("\nyt-dlp: error: no such option: --js-runtimes");
        exit(2);
    }
    match mode {
        "private" => {
            eprintln!("ERROR: [youtube] x: Private video. Sign in if you've been granted access");
            eprintln!("WARNING: a warning after the error");
            exit(1);
        }
        "bot" => {
            eprintln!("ERROR: [youtube] x: Sign in to confirm you’re not a bot. Use --cookies-from-browser or --cookies for the authentication. See https://example.com");
            exit(1);
        }
        "gone" => {
            eprintln!("ERROR: [youtube] x: Video unavailable");
            exit(1);
        }
        "broken" => {
            eprintln!("ERROR: [youtube] x: HTTP Error 403: Forbidden; please report this issue on https://example.com");
            exit(1);
        }
        "no-module" => {
            eprintln!("python: No module named yt_dlp");
            exit(1);
        }
        "silent" => exit(3),
        _ => {}
    }

    let work = PathBuf::from(value_after(args, "-P").unwrap());
    println!("[fake] Extracting: {link}");
    // Only ASCII in the JSON, just like the real one writes it.
    let title: String = TITLE
        .encode_utf16()
        .map(|unit| format!("\\u{unit:04x}"))
        .collect();
    let track = match mode {
        "tagged" => r#", "track": "Tagged Song", "artists": ["One", "Two"]"#,
        _ => "",
    };
    println!(r#"M2M-INFO|{{"title": "{title}", "uploader": "SonTungMTPVEVO"{track}}}"#);
    println!("M2M-PROGRESS|downloading|512|1024|NA|2048.7|3");
    if mode == "flood" {
        flood_stderr();
    }
    if mode.starts_with("hang") {
        // The real one starts ffmpeg, which has to go down together with it.
        let ffmpeg = value_after(args, "--ffmpeg-location").unwrap();
        let mut child = background_command(ffmpeg)
            .arg("heartbeat")
            .arg(Path::new(ffmpeg).with_file_name(mode))
            .spawn()
            .unwrap();
        let _ = fs::write(work.join("audio.webm.part"), "half a song");
        let _ = child.wait();
        exit(1);
    }
    println!("M2M-PROGRESS|finished|1024|1024|NA|NA|NA");

    let wants_cover = args.iter().any(|arg| arg == "--write-thumbnail");
    let audio;
    if let Some(sample) = mode.strip_prefix("sample-") {
        // Real sound and a real picture, for the tests with the real ffmpeg.
        let samples = std::env::current_exe().unwrap().with_file_name("samples");
        audio = work.join(format!("audio.{sample}"));
        fs::copy(samples.join(format!("song.{sample}")), &audio).unwrap();
        if wants_cover {
            fs::copy(samples.join("moving.gif"), work.join("cover.gif")).unwrap();
        }
    } else {
        audio = work.join("audio.webm");
        fs::write(&audio, mode).unwrap();
        if wants_cover {
            fs::write(work.join("cover.webp"), "picture").unwrap();
        }
    }
    println!("M2M-FILE|{}", audio.display());
}

fn fake_ffmpeg(args: &[String]) {
    if args[0] == "heartbeat" {
        run_forever(Path::new(&args[1]));
    }
    if args[0] == "flood" {
        flood_stderr();
        std::io::stdout().write_all(&[7; 300_000]).unwrap();
        exit(0);
    }

    let source = value_after(args, "-i").unwrap();
    let mode = fs::read_to_string(source).unwrap_or_default();
    let output = args.last().unwrap();
    if output == source {
        // Asked for the details of a file. It always complains about the missing output.
        eprintln!("  Duration: 00:01:40.00, start: 0.000000, bitrate: 128 kb/s");
        eprintln!("  Stream #0:0: Audio: {mode}, 48000 Hz, stereo");
        eprintln!("At least one output file must be specified");
        exit(1);
    }

    println!("out_time=00:00:05.000000");
    fs::write(output, args.join("\n")).unwrap();
    let has_cover = args.iter().any(|arg| arg.ends_with("cover.webp"));
    if mode == "convert-fails" || (mode == "bad-cover" && has_cover) {
        eprintln!("[out#0/mp3 @ 000001f0a2b3c4d5] Error writing trailer: No space left on device");
        eprintln!("Conversion failed!");
        exit(1);
    }
    if mode == "convert-hangs" {
        run_forever(&PathBuf::from(output).with_extension("beat"));
    }
}

// ---------------------------------------------------------------- the tests

/// The copies of this program that act as ffmpeg and yt-dlp. All tests share them, because
/// virus scanners take their time with every new program.
fn tools() -> &'static (tempfile::TempDir, PathBuf, PathBuf) {
    static TOOLS: OnceLock<(tempfile::TempDir, PathBuf, PathBuf)> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let copy = |name: &str| {
            let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            let path = dir.path().join(file);
            fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
            path
        };
        let (ffmpeg, ytdlp) = (copy("ffmpeg"), copy("yt-dlp"));
        (dir, ffmpeg, ytdlp)
    })
}

/// The fake tools, and a music folder of its own with a name that needs quoting.
struct Setup {
    dir: tempfile::TempDir,
    ffmpeg: PathBuf,
    ytdlp: PathBuf,
}

impl Setup {
    fn new() -> Self {
        let (_, ffmpeg, ytdlp) = tools();
        Self {
            dir: tempfile::tempdir().unwrap(),
            ffmpeg: ffmpeg.clone(),
            ytdlp: ytdlp.clone(),
        }
    }

    fn music(&self) -> PathBuf {
        self.dir.path().join("Nhạc của tôi & bạn").join("mới")
    }

    fn downloader(&self) -> MediaDownloader {
        MediaDownloader::with_tools(self.ffmpeg.clone(), self.ytdlp.clone())
    }

    fn request(&self, mode: &str) -> DownloadRequest {
        DownloadRequest {
            url: format!("https://fake/{mode}"),
            format: "mp3".to_string(),
            bitrate: "320".to_string(),
            output_dir: self.music(),
            embed_thumbnail: true,
            parse_metadata: true,
        }
    }

    fn download(&self, request: &DownloadRequest) -> Result<PathBuf, DownloadError> {
        self.downloader()
            .download(request, &AtomicBool::new(false), &mut |_| {})
    }

    /// The arguments of the final ffmpeg call, which the fake one writes into its output.
    fn ffmpeg_args(&self, request: &DownloadRequest) -> String {
        fs::read_to_string(self.download(request).unwrap()).unwrap()
    }

    fn saved_files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.music())
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map(|file| file.len()).unwrap_or(0)
}

/// Fails when the program that grows this file is still running.
fn assert_stopped(heartbeat: &Path) {
    let before = size(heartbeat);
    assert!(before > 0, "{} never started", heartbeat.display());
    thread::sleep(Duration::from_millis(300));
    assert_eq!(size(heartbeat), before, "still running");
}

/// Gives `run` an empty temp folder and fails when anything is left in it afterwards. This
/// changes the whole process, so tests that use it run alone.
fn with_own_temp<T>(run: impl FnOnce() -> T) -> T {
    let temp = tempfile::tempdir().unwrap();
    let variable = if cfg!(windows) { "TMP" } else { "TMPDIR" };
    let before = std::env::var_os(variable);
    std::env::set_var(variable, temp.path());
    let result = run();
    match before {
        Some(before) => std::env::set_var(variable, before),
        None => std::env::remove_var(variable),
    }
    let left: Vec<_> = fs::read_dir(temp.path()).unwrap().collect();
    assert!(left.is_empty(), "left behind: {left:?}");
    result
}

fn test_download_with_accents_and_special_characters() {
    let setup = Setup::new();
    let mut events = Vec::new();
    let saved = with_own_temp(|| {
        setup
            .downloader()
            .download(
                &setup.request("ok"),
                &AtomicBool::new(false),
                &mut |event| {
                    events.push(event);
                },
            )
            .unwrap()
    });
    assert_eq!(saved, setup.music().join(format!("{SAVED_NAME}.mp3")));
    assert_eq!(setup.saved_files(), [format!("{SAVED_NAME}.mp3")]);

    assert_eq!(events[0], DownloadEvent::Title(TITLE.to_string()));
    assert_eq!(
        events[1],
        DownloadEvent::Downloading {
            percent: 50.0,
            speed: 2048,
            eta: 3
        }
    );
    assert_eq!(events.last(), Some(&DownloadEvent::Converting));
}

fn test_same_title_twice_keeps_both_files() {
    let setup = Setup::new();
    let first = setup.download(&setup.request("one")).unwrap();
    let second = setup.download(&setup.request("two")).unwrap();
    assert_ne!(first, second);
    assert_eq!(
        setup.saved_files(),
        [format!("{SAVED_NAME} (2).mp3"), format!("{SAVED_NAME}.mp3")]
    );
}

fn test_encoder_settings_for_every_format() {
    let setup = Setup::new();
    let args_for = |format: &str| {
        let mut request = setup.request("opus");
        request.format = format.to_string();
        request.bitrate = "192".to_string();
        setup.ffmpeg_args(&request).replace('\n', " ")
    };
    let mp3 = args_for("mp3");
    assert!(mp3.contains("-c:a libmp3lame -b:a 192k -ar 44100"), "{mp3}");
    assert!(mp3.contains("-id3v2_version 3 -write_id3v1 1"), "{mp3}");
    assert!(mp3.contains("attached_pic"), "{mp3}");
    let flac = args_for("flac");
    assert!(
        flac.contains("-c:a flac -sample_fmt s16 -ar 44100"),
        "{flac}"
    );
    let wav = args_for("wav");
    assert!(wav.contains("-c:a pcm_s16le -ar 44100"), "{wav}");
    assert!(!wav.contains("cover"), "{wav}");
}

fn test_matching_codec_is_copied() {
    let setup = Setup::new();
    let mut request = setup.request("aac");
    request.format = "m4a".to_string();
    let args = setup.ffmpeg_args(&request).replace('\n', " ");
    assert!(args.contains("-c:a copy"), "{args}");
    assert!(!args.contains("-c:a aac"), "{args}");

    request.format = "mp3".to_string();
    let args = setup.ffmpeg_args(&request).replace('\n', " ");
    assert!(args.contains("-c:a libmp3lame"), "{args}");
}

fn test_tags() {
    let setup = Setup::new();
    let mut request = setup.request("plain");
    let args = setup.ffmpeg_args(&request);
    assert!(args.contains("\nartist=SƠN TÙNG M-TP\n"), "{args}");
    assert!(args.contains("\ntitle=Nơi Này Có Anh / 100%"), "{args}");

    // Splitting is off: the full title and the channel.
    request.parse_metadata = false;
    let args = setup.ffmpeg_args(&request);
    assert!(args.contains(&format!("\ntitle={TITLE}\n")), "{args}");
    assert!(args.contains("\nartist=SonTungMTPVEVO\n"), "{args}");

    // The site knows better than any guess from the title.
    let args = setup.ffmpeg_args(&setup.request("tagged"));
    assert!(args.contains("\ntitle=Tagged Song\n"), "{args}");
    assert!(args.contains("\nartist=One, Two\n"), "{args}");
}

fn test_cover_is_optional() {
    let setup = Setup::new();
    let mut request = setup.request("plain");
    request.embed_thumbnail = false;
    assert!(!setup.ffmpeg_args(&request).contains("cover"));
    // A picture that cannot be read does not cost the song.
    assert!(!setup
        .ffmpeg_args(&setup.request("bad-cover"))
        .contains("cover"));
}

fn test_older_ytdlp_without_js_runtimes() {
    let setup = Setup::new();
    assert!(setup.download(&setup.request("old-version")).is_ok());
}

fn test_errors_say_what_went_wrong() {
    let setup = Setup::new();
    let error = |mode: &str| setup.download(&setup.request(mode)).unwrap_err();
    assert_eq!(error("private"), DownloadError::Private);
    assert_eq!(error("gone"), DownloadError::Unavailable);
    assert_eq!(error("bot"), DownloadError::Blocked);
    assert_eq!(error("no-module"), DownloadError::YtdlpMissing);
    assert_eq!(
        error("broken"),
        DownloadError::Failed("[youtube] x: HTTP Error 403: Forbidden".to_string())
    );
    assert_eq!(
        error("convert-fails"),
        DownloadError::Failed("Error writing trailer: No space left on device".to_string())
    );
    assert!(matches!(error("silent"), DownloadError::Failed(text) if text.contains("yt-dlp")));
    assert!(setup.saved_files().is_empty());

    let missing = MediaDownloader::with_tools(setup.ffmpeg.clone(), "no-such-yt-dlp".into());
    let result = missing.download(&setup.request("ok"), &AtomicBool::new(false), &mut |_| {});
    assert_eq!(result, Err(DownloadError::YtdlpMissing));
}

fn test_unusable_output_folder_fails_before_the_download() {
    let setup = Setup::new();
    let file = setup.dir.path().join("not a folder");
    fs::write(&file, "x").unwrap();
    let mut request = setup.request("ok");
    request.output_dir = file;
    let mut events = 0;
    let result = setup
        .downloader()
        .download(&request, &AtomicBool::new(false), &mut |_| events += 1);
    assert!(matches!(result, Err(DownloadError::Failed(_))));
    assert_eq!(events, 0);
}

fn test_much_error_output_does_not_block() {
    let setup = Setup::new();
    assert!(setup.download(&setup.request("flood")).is_ok());

    let mut command = background_command(&setup.ffmpeg);
    let (finished, data) = run_capture(command.arg("flood"), &AtomicBool::new(false)).unwrap();
    assert!(finished.status.success());
    assert_eq!(data, vec![7; 300_000]);
    assert!(finished.stderr.last().unwrap().ends_with("number 19999"));
}

fn test_cancel_stops_every_program_at_once() {
    let setup = Setup::new();
    let heartbeat = setup.ffmpeg.with_file_name("hang-cancel");
    let cancel = AtomicBool::new(false);
    with_own_temp(|| {
        thread::scope(|scope| {
            let download = scope.spawn(|| {
                setup
                    .downloader()
                    .download(&setup.request("hang-cancel"), &cancel, &mut |_| {})
            });
            wait_until("ffmpeg below yt-dlp", || size(&heartbeat) > 0);
            let begin = Instant::now();
            cancel.store(true, Ordering::SeqCst);
            assert_eq!(download.join().unwrap(), Err(DownloadError::Cancelled));
            assert!(begin.elapsed() < Duration::from_secs(5));
        });
    });
    if cfg!(windows) {
        assert_stopped(&heartbeat);
    }
    assert!(setup.saved_files().is_empty());
}

fn test_cancel_during_conversion() {
    let setup = Setup::new();
    let cancel = AtomicBool::new(false);
    let result =
        setup
            .downloader()
            .download(&setup.request("convert-hangs"), &cancel, &mut |event| {
                if event == DownloadEvent::Converting {
                    cancel.store(true, Ordering::SeqCst);
                }
            });
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert!(setup.saved_files().is_empty());
}

fn test_queue_cancels_one_and_finishes_the_next() {
    let setup = Setup::new();
    let queue = DownloadQueue::new(Arc::new(setup.downloader()), None);
    let add = |mode: &str| {
        let mut item = media_to_mp3::queue::QueueItem::new(format!("https://fake/{mode}"));
        item.output_dir = setup.music().to_string_lossy().into_owned();
        let id = item.id;
        assert!(queue.add_item(item));
        id
    };
    let status = |id: usize| queue.get(id).unwrap().status;
    let (hanging, next) = (add("hang-queue"), add("ok"));
    wait_until("progress", || queue.get(hanging).unwrap().percent > 0.0);
    assert_eq!(status(hanging), DOWNLOADING);
    assert_eq!(queue.get(hanging).unwrap().title, TITLE);

    queue.cancel_current();
    wait_until("the next download", || status(next) == DONE);
    assert_eq!(status(hanging), CANCELLED);
    assert_eq!(setup.saved_files(), [format!("{SAVED_NAME}.mp3")]);
}

fn test_export_replaces_the_target_only_when_complete() {
    let setup = Setup::new();
    let clip_of = |mode: &str| {
        let path = setup.dir.path().join(format!("{mode}.mp3"));
        fs::write(&path, mode).unwrap();
        [ClipSpec::new(path.to_string_lossy(), 0.0, 10.0)]
    };
    let target = setup.dir.path().join("old.mp3");
    fs::write(&target, "old").unwrap();
    let files_before = fs::read_dir(setup.dir.path()).unwrap().count();
    let options = ExportOptions::default();
    let never = AtomicBool::new(false);

    let failed = export_with(
        &setup.ffmpeg,
        &clip_of("convert-fails"),
        &target,
        &options,
        &never,
        |_| {},
    );
    let reason = "Error writing trailer: No space left on device".to_string();
    assert_eq!(failed, Err(ExportError::Failed(reason)));
    assert_eq!(fs::read_to_string(&target).unwrap(), "old");
    assert_eq!(
        fs::read_dir(setup.dir.path()).unwrap().count(),
        files_before + 1
    );

    let mut progress = Vec::new();
    let clips = clip_of("fine");
    let done = export_with(&setup.ffmpeg, &clips, &target, &options, &never, |p| {
        progress.push(p)
    });
    assert_eq!(done, Ok(()));
    assert_eq!(progress, [0.5]);
    assert!(fs::read_to_string(&target).unwrap().contains("libmp3lame"));
}

fn test_export_can_be_cancelled() {
    let setup = Setup::new();
    let song = setup.dir.path().join("song.mp3");
    fs::write(&song, "convert-hangs").unwrap();
    let target = setup.dir.path().join("out.mp3");
    let cancel = AtomicBool::new(false);
    let result = export_with(
        &setup.ffmpeg,
        &[ClipSpec::new(song.to_string_lossy(), 0.0, 10.0)],
        &target,
        &ExportOptions::default(),
        &cancel,
        |_| cancel.store(true, Ordering::SeqCst),
    );
    assert_eq!(result, Err(ExportError::Cancelled));
    assert!(!target.exists());
}

fn test_probe() {
    let setup = Setup::new();
    let song = setup.dir.path().join("song.webm");
    fs::write(&song, "opus").unwrap();
    let info = probe_with(&setup.ffmpeg, &song).unwrap();
    assert_eq!((info.duration, info.codec.as_str()), (100.0, "opus"));
}

/// Runs the real ffmpeg and returns what it prints about its work.
fn real_ffmpeg(args: &[&str], file: &Path) -> String {
    let ffmpeg = get_ffmpeg_path().unwrap();
    let output = background_command(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-y"])
        .args(args)
        .arg(file)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Seven seconds of sound in the codecs the sites deliver, and a picture that moves. The
/// folder lies next to the fake yt-dlp, which hands the files out. None without ffmpeg.
fn samples() -> Option<&'static Path> {
    static SAMPLES: OnceLock<Option<PathBuf>> = OnceLock::new();
    SAMPLES
        .get_or_init(|| {
            get_ffmpeg_path()?;
            let folder = tools().0.path().join("samples");
            fs::create_dir_all(&folder).unwrap();
            let tone = [
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=7:sample_rate=48000",
            ];
            for (name, codec) in [("webm", "libopus"), ("m4a", "aac"), ("mp3", "libmp3lame")] {
                let args = [&tone[..], &["-c:a", codec]].concat();
                real_ffmpeg(&args, &folder.join(format!("song.{name}")));
            }
            let picture = "testsrc=size=320x180:rate=5:duration=2";
            real_ffmpeg(&["-f", "lavfi", "-i", picture], &folder.join("moving.gif"));
            Some(folder)
        })
        .as_deref()
}

/// Length in seconds, counted by decoding the whole file. Headers can be wrong.
fn decoded_length(file: &Path) -> f64 {
    let data = load_peaks(file, 100.0, 1, &AtomicBool::new(false)).map(|_| ());
    assert_eq!(data, Ok(()), "{}", file.display());
    let raw = file.with_extension("raw");
    let args = ["-i", file.to_str().unwrap(), "-map", "0:a:0", "-ac", "1"];
    real_ffmpeg(&[&args[..], &["-ar", "8000", "-f", "s16le"]].concat(), &raw);
    let length = size(&raw) as f64 / 16_000.0;
    fs::remove_file(raw).unwrap();
    length
}

/// Checks a finished file and returns ffmpeg's line about its sound.
fn check_song(file: &Path, seconds: f64, has_cover: bool) -> String {
    let length = decoded_length(file);
    assert!(
        (length - seconds).abs() < 0.1,
        "{length}s: {}",
        file.display()
    );
    let info = probe_with(&get_ffmpeg_path().unwrap(), file).unwrap();
    assert!(
        (info.duration - seconds).abs() < 0.1 || info.codec == "flac",
        "{info:?}"
    );
    assert_eq!(info.has_cover, has_cover, "{}", file.display());

    let about = real_ffmpeg(&["-i"], file);
    let line = |kind: &str| {
        about
            .lines()
            .find(|line| line.contains(kind))
            .map(str::trim)
    };
    if has_cover {
        let picture = line("Video:").unwrap();
        assert!(
            picture.contains("mjpeg") && picture.contains("600x600"),
            "{picture}"
        );
    }
    line("Audio:").unwrap().to_string()
}

fn test_real_songs_are_complete_in_every_format() {
    if samples().is_none() {
        return println!("skipped, ffmpeg is not installed");
    }
    let setup = Setup::new();
    let cases = [
        ("webm", "mp3", "44100 Hz", "320 kb/s"),
        ("webm", "m4a", "44100 Hz", "aac"),
        ("webm", "flac", "44100 Hz", "s16"),
        ("webm", "wav", "44100 Hz", "pcm_s16le"),
        // Already the right codec: repackaged, so the sample rate stays.
        ("m4a", "m4a", "48000 Hz", "aac"),
        ("mp3", "mp3", "48000 Hz", "mp3"),
    ];
    for (source, format, rate, detail) in cases {
        let mut request = setup.request(&format!("sample-{source}"));
        request.format = format.to_string();
        let downloader =
            MediaDownloader::with_tools(get_ffmpeg_path().unwrap(), setup.ytdlp.clone());
        let file = downloader
            .download(&request, &AtomicBool::new(false), &mut |_| {})
            .unwrap();
        let sound = check_song(&file, 7.0, format != "wav");
        assert!(sound.contains(rate) && sound.contains(detail), "{sound}");
        let info = probe_with(&get_ffmpeg_path().unwrap(), &file).unwrap();
        assert_eq!(info.artist, "SƠN TÙNG M-TP", "{format}");
        assert!(info.title.starts_with("Nơi Này Có Anh / 100%"), "{format}");
    }
}

fn test_real_exports_are_complete_in_every_format() {
    let Some(samples) = samples() else {
        return println!("skipped, ffmpeg is not installed");
    };
    let setup = Setup::new();
    let ffmpeg = get_ffmpeg_path().unwrap();
    let mut request = setup.request("sample-webm");
    let never = AtomicBool::new(false);
    for source_format in ["mp3", "m4a", "flac"] {
        request.format = source_format.to_string();
        let with_cover = MediaDownloader::with_tools(ffmpeg.clone(), setup.ytdlp.clone())
            .download(&request, &never, &mut |_| {})
            .unwrap();
        for format in &AUDIO_FORMATS {
            let options = ExportOptions {
                format: format.key.to_string(),
                keep_cover: true,
                fade_in: 0.5,
                fade_out: 0.5,
                normalize: true,
                ..Default::default()
            };
            let target = setup
                .dir
                .path()
                .join(format!("{source_format} cut.{}", format.key));
            let clips = [
                ClipSpec::new(with_cover.to_string_lossy(), 2.5, 6.0),
                ClipSpec::new(samples.join("song.m4a").to_string_lossy(), 1.0, 2.5),
            ];
            export_with(&ffmpeg, &clips, &target, &options, &never, |_| {}).unwrap();
            let sound = check_song(&target, 5.0, format.cover);
            assert!(sound.contains("44100 Hz"), "{sound}");
        }
    }
}

fn test_cancelled_before_the_start_runs_nothing() {
    let setup = Setup::new();
    let heartbeat = setup.dir.path().join("beat.txt");
    let mut command = background_command(&setup.ffmpeg);
    command.arg("heartbeat").arg(&heartbeat);
    let result = run_lines(&mut command, &AtomicBool::new(true), |_| {});
    assert!(matches!(result, Err(ProcessError::Cancelled)));
    assert!(!heartbeat.exists());
}

type Test = (&'static str, fn());

macro_rules! tests {
    ($($name:ident),* $(,)?) => { vec![$((stringify!($name), $name as fn())),*] };
}

fn run_tests(args: &[String]) {
    // These change the temp folder of the whole process.
    let mut alone: Vec<Test> = tests![
        test_download_with_accents_and_special_characters,
        test_cancel_stops_every_program_at_once,
    ];
    let mut together: Vec<Test> = tests![
        test_same_title_twice_keeps_both_files,
        test_encoder_settings_for_every_format,
        test_matching_codec_is_copied,
        test_tags,
        test_cover_is_optional,
        test_older_ytdlp_without_js_runtimes,
        test_errors_say_what_went_wrong,
        test_unusable_output_folder_fails_before_the_download,
        test_much_error_output_does_not_block,
        test_cancel_during_conversion,
        test_queue_cancels_one_and_finishes_the_next,
        test_export_replaces_the_target_only_when_complete,
        test_export_can_be_cancelled,
        test_probe,
        test_real_songs_are_complete_in_every_format,
        test_real_exports_are_complete_in_every_format,
        test_cancelled_before_the_start_runs_nothing,
    ];
    // `cargo test some_name` passes the name on, options such as --nocapture start with "-".
    if let Some(filter) = args.iter().find(|arg| !arg.starts_with('-')) {
        alone.retain(|(name, _)| name.contains(filter.as_str()));
        together.retain(|(name, _)| name.contains(filter.as_str()));
    }

    println!();
    let total = alone.len() + together.len();
    let failed = AtomicUsize::new(0);
    let run = |(name, test): Test| {
        let begin = Instant::now();
        let passed = std::panic::catch_unwind(test).is_ok();
        failed.fetch_add(usize::from(!passed), Ordering::SeqCst);
        let result = if passed { "ok" } else { "FAILED" };
        println!(
            "test {name} ... {result} ({:.1}s)",
            begin.elapsed().as_secs_f32()
        );
    };
    alone.into_iter().for_each(run);
    let waiting = Mutex::new(together.into_iter());
    let next = || waiting.lock().unwrap().next();
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(test) = next() {
                    run(test);
                }
            });
        }
    });

    let failed = failed.into_inner();
    println!(
        "\ntest result: {} passed; {failed} failed\n",
        total - failed
    );
    // `exit` skips the destructors, and a static is never dropped anyway.
    let _ = fs::remove_dir_all(tools().0.path());
    exit(i32::from(failed > 0));
}
