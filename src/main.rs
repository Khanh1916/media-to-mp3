#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::builder::PossibleValuesParser;
use clap::Parser;
use indicatif::{ProgressBar, ProgressStyle};
use media_to_mp3::audio::AUDIO_FORMATS;
use media_to_mp3::clipboard::ClipboardMonitor;
use media_to_mp3::config::load_settings;
use media_to_mp3::downloader::{
    default_download_dir, DownloadEvent, DownloadRequest, Downloader, MediaDownloader,
};
use media_to_mp3::gui::{format_eta, format_speed, MediaToMp3App};
use media_to_mp3::i18n::{self, t};
use media_to_mp3::selftest::run_selftest;
use media_to_mp3::version::VERSION;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(
    name = "media-to-mp3",
    about = "Media to MP3 Converter in Rust (YouTube & Facebook)",
    version = VERSION
)]
struct Args {
    /// One or more video URLs to download (CLI mode)
    #[arg(name = "URL")]
    urls: Vec<String>,

    /// Display language, the saved one by default
    #[arg(long, value_parser = ["vi", "en"])]
    lang: Option<String>,

    /// Self-check FFmpeg and functions without network
    #[arg(long)]
    check: bool,

    /// Output folder
    #[arg(short = 'o', long = "output")]
    output: Option<PathBuf>,

    /// Audio format
    #[arg(
        short = 'f',
        long = "format",
        default_value = "mp3",
        ignore_case = true,
        value_parser = PossibleValuesParser::new(AUDIO_FORMATS.iter().map(|f| f.key))
    )]
    format: String,

    /// MP3 quality in kbps
    #[arg(
        short = 'b',
        long = "bitrate",
        default_value = "320",
        value_parser = PossibleValuesParser::new(AUDIO_FORMATS[0].bitrates)
    )]
    bitrate: String,

    /// Do not embed thumbnail
    #[arg(long = "no-thumbnail")]
    no_thumbnail: bool,

    /// Do not detect Artist - Title from the title
    #[arg(long = "no-tags")]
    no_tags: bool,

    /// Run in command-line mode
    #[arg(long)]
    cli: bool,

    /// Print links as they are copied to the clipboard
    #[arg(long = "monitor")]
    monitor: bool,

    /// Force launch graphical user interface (GUI)
    #[arg(long = "gui")]
    gui: bool,
}

fn main() {
    #[cfg(target_os = "windows")]
    if std::env::args().len() > 1 {
        unsafe {
            #[link(name = "kernel32")]
            extern "system" {
                fn AttachConsole(dwProcessId: u32) -> i32;
            }
            AttachConsole(0xFFFF_FFFF);
        }
    }

    let args = Args::parse();
    match &args.lang {
        Some(lang) => i18n::set_language(lang),
        None => i18n::set_language(&load_settings(None::<&Path>).language),
    }

    if args.check {
        if let Err(e) = run_selftest() {
            eprintln!("Selftest error: {}", e);
            std::process::exit(1);
        }
    } else if args.monitor {
        print_copied_links();
    } else if !args.urls.is_empty() {
        std::process::exit(download_all(&args));
    } else if args.cli && !args.gui {
        eprintln!("{}", t("cli_need_url", &[]));
        std::process::exit(2);
    } else {
        run_gui(args.lang);
    }
}

fn print_copied_links() {
    println!("{}", t("cli_monitoring", &[]));
    let _monitor = ClipboardMonitor::new(
        |url, platform| {
            let found = t("dlg_detect_title", &[("platform", &platform)]);
            println!("{found}: {url}");
        },
        Duration::from_millis(800),
    );
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Set by the first Ctrl+C. The running download then stops its tools and deletes its
/// temporary files. A second Ctrl+C ends the program right away.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn catch_interrupts() {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    unsafe extern "system" fn on_interrupt(_event: u32) -> i32 {
        i32::from(!INTERRUPTED.swap(true, Ordering::SeqCst))
    }
    // SAFETY: the handler only touches an atomic and lives as long as the program.
    unsafe { SetConsoleCtrlHandler(Some(on_interrupt), 1) };
}

#[cfg(unix)]
fn catch_interrupts() {
    extern "C" fn on_interrupt(signal: libc::c_int) {
        INTERRUPTED.store(true, Ordering::SeqCst);
        // SAFETY: resetting a handler is allowed inside a handler.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    let handler = on_interrupt as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only does what is allowed inside a signal handler.
    unsafe { libc::signal(libc::SIGINT, handler) };
}

/// Downloads the links one after another. Returns the exit code: 0 only when all worked.
fn download_all(args: &Args) -> i32 {
    catch_interrupts();
    let output_dir = args.output.clone().unwrap_or_else(default_download_dir);
    let total = args.urls.len();
    let mut done = 0;

    for (index, url) in args.urls.iter().enumerate() {
        let format = args.format.to_lowercase();
        println!(
            "\n[{}/{total}] {}",
            index + 1,
            t("cli_downloading", &[("url", url)])
        );
        println!("{}", t("cli_format", &[("fmt", &format)]));
        println!(
            "{}",
            t("cli_save_dir", &[("dir", &output_dir.to_string_lossy())])
        );

        let request = DownloadRequest {
            url: url.clone(),
            format,
            bitrate: args.bitrate.clone(),
            output_dir: output_dir.clone(),
            embed_thumbnail: !args.no_thumbnail,
            parse_metadata: !args.no_tags,
        };
        let bar = progress_bar();
        let result = MediaDownloader::new().download(&request, &INTERRUPTED, &mut |event| {
            show_event(&bar, event);
        });
        bar.finish_and_clear();

        match result {
            Ok(path) => {
                done += 1;
                println!("{}", t("cli_done", &[("path", &path.to_string_lossy())]));
            }
            Err(error) => eprintln!("{}", t("err_prefix", &[("msg", &error.message())])),
        }
        if INTERRUPTED.load(Ordering::SeqCst) {
            break;
        }
    }

    println!(
        "\n{}",
        t(
            "cli_summary",
            &[("done", &done.to_string()), ("total", &total.to_string())]
        )
    );
    i32::from(done < total)
}

fn progress_bar() -> ProgressBar {
    let bar = ProgressBar::new(100);
    let template = "{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}% {msg}";
    if let Ok(style) = ProgressStyle::with_template(template) {
        bar.set_style(style.progress_chars("#>-"));
    }
    bar.set_message(t("st_connecting", &[]));
    bar.enable_steady_tick(Duration::from_millis(120));
    bar
}

fn show_event(bar: &ProgressBar, event: DownloadEvent) {
    match event {
        DownloadEvent::Title(title) => bar.println(title),
        DownloadEvent::Downloading {
            percent,
            speed,
            eta,
        } => {
            bar.set_position(percent as u64);
            bar.set_message(format!("{} · ETA {}", format_speed(speed), format_eta(eta)));
        }
        DownloadEvent::Converting => {
            bar.set_position(100);
            bar.set_message(t("cli_converting", &[]));
        }
    }
}

fn run_gui(language: Option<String>) {
    let icon_data = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).ok();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([960.0, 680.0])
        .with_min_inner_size([800.0, 560.0])
        .with_title("Media to MP3 - YouTube & Facebook");

    if let Some(icon) = icon_data {
        viewport = viewport.with_icon(icon);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let _ = eframe::run_native(
        "Media to MP3",
        native_options,
        Box::new(|cc| Ok(Box::new(MediaToMp3App::new(cc, language)))),
    );
}
