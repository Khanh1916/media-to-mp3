//! Drives the whole window without a screen: real frames, real mouse and keyboard events,
//! and a downloader that never touches the network.

use eframe::egui::{
    accesskit::Role, Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2,
    ViewportCommand, ViewportEvent, ViewportId,
};
use eframe::App;
use media_to_mp3::audio::{probe, AUDIO_FORMATS};
use media_to_mp3::config::{load_settings, Settings};
use media_to_mp3::downloader::{
    get_ffmpeg_path, DownloadError, DownloadEvent, DownloadRequest, Downloader,
};
use media_to_mp3::gui::{AppParts, MediaToMp3App};
use media_to_mp3::i18n::t;
use media_to_mp3::process::background_command;
use media_to_mp3::queue::{CANCELLED, DONE, ERROR, PENDING};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Remembers every request. Links with "wait" run until they are cancelled.
#[derive(Default)]
struct StubDownloader {
    requests: Mutex<Vec<DownloadRequest>>,
}

impl Downloader for StubDownloader {
    fn download(
        &self,
        request: &DownloadRequest,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(DownloadEvent),
    ) -> Result<PathBuf, DownloadError> {
        self.requests.lock().unwrap().push(request.clone());
        if request.url.contains("wait") {
            on_event(DownloadEvent::Title("Bài đang tải".to_string()));
            on_event(DownloadEvent::Downloading {
                percent: 45.6,
                speed: 1536 * 1024,
                eta: 75,
            });
            while !cancel.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(1));
            }
            return Err(DownloadError::Cancelled);
        }
        if request.url.contains("fail") {
            return Err(DownloadError::Failed("HTTP Error 403".to_string()));
        }
        Ok(request.output_dir.join("song.mp3"))
    }
}

struct Window {
    ctx: Context,
    app: MediaToMp3App,
    frame: eframe::Frame,
    /// Role, text and place of everything on screen.
    nodes: Vec<(Role, String, Rect)>,
    commands: Vec<ViewportCommand>,
    time: f64,
    size: Vec2,
    downloader: Arc<StubDownloader>,
    dir: tempfile::TempDir,
}

impl Window {
    fn open() -> Self {
        Self::with_size(Vec2::new(960.0, 680.0))
    }

    fn with_size(size: Vec2) -> Self {
        Self::with_folder(size, "")
    }

    /// Saves into a folder with this name below the temp folder of the test.
    fn with_folder(size: Vec2, folder: &str) -> Self {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let dir = tempfile::tempdir().unwrap();
        let downloader = Arc::new(StubDownloader::default());
        let app = MediaToMp3App::with_parts(
            &ctx,
            AppParts {
                settings: Settings {
                    download_dir: dir.path().join(folder).to_string_lossy().into_owned(),
                    ..Default::default()
                },
                settings_path: dir.path().join("settings.json"),
                downloader: downloader.clone(),
                watch_clipboard: false,
            },
        );
        let mut window = Self {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            nodes: Vec::new(),
            commands: Vec::new(),
            time: 0.0,
            size,
            downloader,
            dir,
        };
        window.settle();
        window
    }

    /// Draws a few frames: egui needs more than one until everything is in its place.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn run(&mut self, events: Vec<Event>) {
        let input = RawInput {
            events,
            ..Default::default()
        };
        self.run_input(input);
    }

    fn run_input(&mut self, mut input: RawInput) {
        self.time += 1.0 / 60.0;
        input.time = Some(self.time);
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
        let mut output = self.ctx.run_ui(input, |ui| {
            self.app.logic(&ui.ctx().clone(), &mut self.frame);
            self.app.ui(ui, &mut self.frame);
        });
        // Nothing is painted here, and egui insists that somebody takes care of these.
        output.textures_delta.clear();
        self.commands = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|root| root.commands.clone())
            .unwrap_or_default();
        if let Some(update) = output.platform_output.accesskit_update {
            self.nodes = update
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let text = node.label().or(node.value()).unwrap_or_default();
                    let bounds = node.bounds()?;
                    let rect = Rect::from_min_max(
                        Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                        Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
                    );
                    Some((node.role(), text.to_string(), rect))
                })
                .collect();
        }
    }

    /// Runs frames until `condition` holds, for work that happens on other threads.
    fn wait_until(&mut self, what: &str, condition: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.run(Vec::new());
            if condition(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting: {what}\n{:#?}",
                self.nodes
                    .iter()
                    .map(|(_, text, _)| text)
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.nodes.iter().any(|(_, shown, _)| shown.contains(text))
    }

    /// Everything on screen with this text, from top to bottom.
    fn places_of(&self, text: &str) -> Vec<Rect> {
        let mut places: Vec<Rect> = self
            .nodes
            .iter()
            .filter(|(role, shown, _)| {
                shown.contains(text) && !matches!(role, Role::TextRun | Role::Window)
            })
            .map(|(_, _, rect)| *rect)
            .collect();
        places.sort_by(|a, b| a.top().total_cmp(&b.top()));
        places
    }

    fn place_of(&self, text: &str) -> Rect {
        match self.places_of(text).first() {
            Some(place) => *place,
            None => panic!("{text:?} is not on screen: {:#?}", self.nodes),
        }
    }

    fn press(&mut self, position: Pos2, pressed: bool) {
        self.run(vec![
            Event::PointerMoved(position),
            Event::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }

    fn click_at(&mut self, position: Pos2) {
        let screen = Rect::from_min_size(Pos2::ZERO, self.size);
        assert!(screen.contains(position), "{position:?} is off the screen");
        self.press(position, true);
        self.press(position, false);
        self.settle();
    }

    fn click(&mut self, text: &str) {
        self.click_at(self.place_of(text).center());
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.press(from, true);
        for step in 1..=5 {
            let position = from + (to - from) * (step as f32 / 5.0);
            self.run(vec![Event::PointerMoved(position)]);
        }
        self.press(to, false);
        self.settle();
    }

    /// The input fields from top to bottom, then left to right.
    fn fields(&self) -> Vec<Rect> {
        let mut fields: Vec<Rect> = self
            .nodes
            .iter()
            .filter(|(role, _, _)| *role == Role::TextInput)
            .map(|(_, _, rect)| *rect)
            .collect();
        fields.sort_by_key(|rect| (rect.top() as i32, rect.left() as i32));
        fields
    }

    fn type_into(&mut self, field: Rect, text: &str) {
        self.click_at(field.center());
        self.run(vec![key(Key::A, Modifiers::COMMAND)]);
        self.run(vec![Event::Paste(text.to_string())]);
        self.run(vec![key(Key::Enter, Modifiers::NONE)]);
        self.settle();
    }

    /// As if the user had copied a link somewhere. Returns whether it is worth asking about.
    fn copy_link(&mut self, link: &str) -> bool {
        let is_new = self.app.offer_link(link.into(), "YouTube".into());
        self.settle();
        is_new
    }

    fn ask_to_close(&mut self) {
        let mut input = RawInput::default();
        if let Some(root) = input.viewports.get_mut(&ViewportId::ROOT) {
            root.events.push(ViewportEvent::Close);
        }
        self.run_input(input);
    }

    fn links(&self) -> Vec<String> {
        let items = self.app.queue().items();
        items.into_iter().map(|item| item.url).collect()
    }

    fn requests(&self) -> Vec<DownloadRequest> {
        self.downloader.requests.lock().unwrap().clone()
    }

    fn close(mut self) {
        self.app.on_exit(None);
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn test_all_pasted_links_are_queued() {
    let mut window = Window::open();
    let pasted = "https://youtu.be/one\nhttps://youtu.be/two, https://fb.watch/three";
    window.type_into(window.fields()[0], pasted);
    assert_eq!(
        window.links(),
        [
            "https://youtu.be/one",
            "https://youtu.be/two",
            "https://fb.watch/three"
        ]
    );
    assert!(window.shows(&t("msg_added", &[("n", "3")])));

    window.type_into(window.fields()[0], "không có link");
    assert!(window.shows(&t("dlg_missing_link_msg", &[])));
    assert_eq!(window.links().len(), 3);
    window.close();
}

#[test]
fn test_copied_links_wait_for_a_yes_and_use_the_current_settings() {
    let mut window = Window::open();
    let link = "https://youtu.be/copied";
    assert!(window.copy_link(link));
    assert!(!window.copy_link(link), "one question is enough");
    assert!(window.shows(link));
    assert!(window.links().is_empty(), "nothing may start by itself");

    window.click("FLAC");
    window.click(&t("btn_ignore", &[]));
    assert!(!window.shows(link));
    assert!(window.links().is_empty());

    assert!(window.copy_link(link));
    window.click(&format!("+ {}", t("btn_add_queue", &[])));
    window.wait_until("the download", |w| w.app.queue().counts().done == 1);
    let requests = window.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].format, "flac");
    assert_eq!(requests[0].output_dir, window.dir.path());
    assert!(!window.shows(&t("btn_ignore", &[])));
    window.close();
}

#[test]
fn test_several_copied_links_can_be_added_together() {
    let mut window = Window::open();
    for name in ["wait", "b", "c"] {
        assert!(window.copy_link(&format!("https://youtu.be/{name}")));
    }
    window.click(&t("btn_add_all", &[("n", "3")]));
    assert_eq!(window.links().len(), 3);
    assert!(!window.shows(&t("btn_ignore", &[])));
    // What is already on its way is not offered again.
    assert!(!window.copy_link("https://youtu.be/wait"));

    assert!(window.copy_link("https://youtu.be/d") && window.copy_link("https://youtu.be/e"));
    window.click(&t("btn_ignore_all", &[]));
    assert!(!window.shows("https://youtu.be/d") && !window.shows("https://youtu.be/e"));
    assert_eq!(window.links().len(), 3);
    window.close();
}

#[test]
fn test_queue_shows_title_progress_and_errors() {
    let mut window = Window::open();
    window.type_into(
        window.fields()[0],
        "https://youtu.be/fail https://youtu.be/wait https://youtu.be/later",
    );
    window.wait_until("progress", |w| w.shows("45.6%"));
    assert!(window.shows("Bài đang tải"));
    assert!(window.shows("1.5 MB/s"));
    assert!(window.shows("1:15"));
    let error = t("err_prefix", &[("msg", "HTTP Error 403")]);
    assert_eq!(
        window
            .nodes
            .iter()
            .filter(|(role, text, _)| *role == Role::Label && text.contains("HTTP Error 403"))
            .map(|(_, text, _)| text.as_str())
            .collect::<Vec<_>>(),
        [error.as_str()]
    );

    // The last card is the waiting one. It can be taken off the list.
    let items = window.app.queue().items();
    assert_eq!(items[0].status, ERROR);
    assert_eq!(items[2].status, PENDING);
    let remove = t("btn_remove", &[]);
    let last_remove = *window.places_of(&remove).last().unwrap();
    window.click_at(last_remove.center());
    assert_eq!(window.links().len(), 2);

    window.click(&t("btn_cancel_current", &[]));
    window.wait_until("cancel", |w| w.app.queue().items()[1].status == CANCELLED);
    window.close();
}

#[test]
fn test_long_titles_do_not_push_the_buttons_out() {
    let mut window = Window::with_size(Vec2::new(800.0, 560.0));
    let link = format!("https://youtu.be/{}", "x".repeat(400));
    window.type_into(window.fields()[0], &link);
    window.wait_until("the download", |w| w.app.queue().counts().done == 1);
    for button in ["btn_edit", "btn_play", "btn_open_folder"] {
        let place = *window.places_of(&t(button, &[])).last().unwrap();
        assert!(place.left() >= 0.0 && place.right() <= 800.0, "{button}");
    }
    window.close();
}

#[test]
fn test_long_folder_leaves_room_in_the_status_bar() {
    let folder = "Nhạc tải về từ YouTube và Facebook ".repeat(5);
    let window = Window::with_folder(Vec2::new(800.0, 560.0), folder.trim());
    let clipboard = window.place_of(&t("clipboard_on", &[]));
    let button = window.place_of("📁");
    assert!(
        clipboard.right() <= button.left(),
        "{clipboard:?} {button:?}"
    );
    assert!(button.right() <= 800.0);
    window.close();
}

#[test]
fn test_choices_are_saved() {
    let mut window = Window::open();
    window.click("192 kbps");
    window.click(&t("chk_parse", &[]));
    window.click(&t("switch_clipboard", &[]));
    let saved = load_settings(Some(&window.dir.path().join("settings.json")));
    assert_eq!(saved.bitrate, "192");
    assert!(!saved.parse_metadata && !saved.clipboard_monitor);
    window.close();
}

#[test]
fn test_every_format_has_a_hint() {
    let mut window = Window::open();
    for format in &AUDIO_FORMATS {
        window.click(format.label);
        let key = format!("fmt_hint_{}", format.key);
        let hint = t(&key, &[]);
        assert_ne!(hint, key);
        assert!(window.shows(&hint), "{key}");
    }
    window.close();
}

#[test]
fn test_closing_asks_while_something_is_running() {
    let mut window = Window::open();
    window.ask_to_close();
    assert!(!window.commands.contains(&ViewportCommand::CancelClose));

    window.type_into(window.fields()[0], "https://youtu.be/wait");
    window.wait_until("start", |w| w.app.queue().is_busy());
    window.ask_to_close();
    assert!(window.commands.contains(&ViewportCommand::CancelClose));
    window.run(Vec::new());
    assert!(window.shows(&t("dlg_quit_msg", &[])));

    window.click(&t("btn_stay", &[]));
    window.run(Vec::new());
    assert!(!window.shows(&t("dlg_quit_msg", &[])));
    assert!(window.app.queue().is_busy());

    window.ask_to_close();
    window.run(Vec::new());
    let quit = window.place_of(&t("btn_quit", &[])).center();
    window.press(quit, true);
    window.press(quit, false);
    assert!(window.commands.contains(&ViewportCommand::Close));
    window.ask_to_close();
    assert!(!window.commands.contains(&ViewportCommand::CancelClose));

    window.app.on_exit(None);
    assert!(!window.app.queue().is_busy());
}

#[test]
fn test_missing_file_is_reported() {
    let mut window = Window::open();
    window.type_into(window.fields()[0], "https://youtu.be/ok");
    window.wait_until("the download", |w| w.app.queue().items()[0].status == DONE);
    // The stub never wrote the file, as if the user had deleted it.
    window.click(&t("btn_edit", &[]));
    assert!(window.shows(&t("file_not_found", &[])));
    window.close();
}

/// Makes a test tone with the real ffmpeg. None when it is not installed.
fn tone(folder: &Path, name: &str, seconds: f64) -> Option<PathBuf> {
    let file = folder.join(name);
    let status = background_command(get_ffmpeg_path()?)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args(["-metadata", "title=Bài thử", "-metadata", "artist=Ca sĩ"])
        .arg(&file)
        .status();
    status.is_ok_and(|status| status.success()).then_some(file)
}

fn waveform(window: &Window) -> Rect {
    // The waveform itself has no text. It lies between its title and the time fields.
    let top = window.place_of(&t("ed_wave_hint", &[])).bottom();
    let bottom = window.place_of(&t("ed_start", &[])).top();
    Rect::from_min_max(
        Pos2::new(window.place_of(&t("ed_wave_title", &[])).left(), top + 8.0),
        Pos2::new(
            window.place_of(&t("ed_preview", &[])).right(),
            bottom - 12.0,
        ),
    )
}

#[test]
fn test_editor_cuts_joins_and_exports() {
    let mut window = Window::with_size(Vec2::new(960.0, 900.0));
    let folder = window.dir.path().to_path_buf();
    let files = [("a.wav", 10.0), ("b.wav", 4.0), ("tiny.wav", 0.04)];
    let mut paths = Vec::new();
    for (name, seconds) in files {
        let Some(path) = tone(&folder, name, seconds) else {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        };
        paths.push(path);
    }

    window.app.open_in_editor(&paths[0]);
    window.wait_until("the clip", |w| w.shows("1. a.wav"));
    window.wait_until("the waveform", |w| !w.shows(&t("ed_loading", &[])));
    assert!(window.shows("0:10.0"));
    let title_field = window.fields()[2];
    assert!(window
        .nodes
        .iter()
        .any(|(_, text, rect)| *rect == title_field && text == "Bài thử"));

    // Drag out a new selection from 20% to 70%.
    let wave = waveform(&window);
    let at = |part: f32| Pos2::new(wave.left() + part * wave.width(), wave.center().y);
    window.drag(at(0.2), at(0.7));
    assert!(window.shows("[0:02.0 → 0:07.0]"), "{:#?}", window.nodes);

    // Type exact times. Half a time or nonsense must not move anything.
    let times = window.fields();
    window.type_into(times[0], "abc");
    assert!(window.shows(&t("ed_err_time", &[("value", "abc")])));
    window.type_into(times[0], "0:01.5");
    window.type_into(times[1], "5,5");
    assert!(window.shows("[0:01.5 → 0:05.5]   (0:04.0)"));

    // Join a second one, and make it the first.
    window.app.open_in_editor(&paths[1]);
    window.wait_until("the second clip", |w| w.shows("2. b.wav"));
    assert!(window.shows(&t("ed_total", &[("total", "0:08.0")])));
    let lower_arrow = *window.places_of("▲").last().unwrap();
    window.click_at(lower_arrow.center());
    assert!(window.shows("1. b.wav") && window.shows("2. a.wav"));

    // Exporting over one of the clips is refused, any other name works.
    window.app.export_to(paths[0].clone());
    window.wait_until("the refusal", |w| w.shows(&t("ed_err_same_file", &[])));
    let target = folder.join("Đã ghép.mp3");
    window.app.export_to(target.clone());
    window.wait_until("the export", |w| w.shows(&t("ed_play_export", &[])));
    let info = probe(&target).unwrap();
    assert!((info.duration - 8.0).abs() < 0.15, "{info:?}");
    assert_eq!(
        (info.title.as_str(), info.artist.as_str()),
        ("Bài thử", "Ca sĩ")
    );

    // A file shorter than the shortest selection used to close the app.
    window.app.open_in_editor(&paths[2]);
    window.wait_until("the short clip", |w| w.shows("3. tiny.wav"));
    window.drag(at(0.1), at(0.9));
    window.click_at(at(0.5));
    window.type_into(window.fields()[0], "0:09");
    assert!(window.shows("3. tiny.wav"));

    window.click(&t("ed_clear", &[]));
    assert!(window.shows(&t("ed_empty", &[])));
    window.close();
}

#[test]
fn test_unreadable_file_is_named_in_the_error() {
    let mut window = Window::open();
    let file = window.dir.path().join("hỏng.mp3");
    std::fs::write(&file, "this is not music").unwrap();
    window.app.open_in_editor(&file);
    window.wait_until("the error", |w| w.shows("hỏng.mp3"));
    assert!(window.shows(&t("ed_empty", &[])));
    window.close();
}
