//! The window: header, status bar, download tab and queue. The editor tab has its own file.

mod editor_tab;

use crate::audio::{self, audio_format, AudioFormat, AUDIO_FORMATS};
use crate::clipboard::ClipboardMonitor;
use crate::config::{config_path, load_settings, save_settings, Settings};
use crate::downloader::{
    default_download_dir, extract_links, get_ffmpeg_path, get_ytdlp_path, identify_platform,
    Downloader, MediaDownloader,
};
use crate::i18n::{self, t};
use crate::platform::{open_path_in_explorer, play_audio_file};
use crate::queue::{
    is_active_status, DownloadQueue, QueueItem, CANCELLED, CONVERTING, DONE, DOWNLOADING, ERROR,
};
use crate::version::VERSION;
use arboard::Clipboard;
use editor_tab::EditorTab;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Label, Layout, ProgressBar, RichText, Stroke,
    ViewportCommand,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CARD_FILL: Color32 = Color32::from_rgb(24, 28, 38);
const ITEM_FILL: Color32 = Color32::from_rgb(26, 30, 42);
const MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const FAINT: Color32 = Color32::from_rgb(100, 116, 139);
const INDIGO: Color32 = Color32::from_rgb(99, 102, 241);
const GREEN: Color32 = Color32::from_rgb(34, 197, 94);
const RED: Color32 = Color32::from_rgb(239, 68, 68);
const BLUE: Color32 = Color32::from_rgb(59, 130, 246);
const AMBER: Color32 = Color32::from_rgb(245, 158, 11);

/// More copied links than this are not worth asking about, the oldest ones go.
const MAX_DETECTED_LINKS: usize = 20;
const VISIBLE_DETECTED_LINKS: usize = 4;

#[derive(PartialEq, Clone, Copy)]
pub enum ActiveTab {
    Download,
    Editor,
}

/// What the window works with. Tests put in their own parts.
pub struct AppParts {
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub downloader: Arc<dyn Downloader>,
    pub watch_clipboard: bool,
}

pub struct MediaToMp3App {
    tab: ActiveTab,
    /// Also the current choices in the download tab. New downloads always read them here.
    settings: Settings,
    settings_path: PathBuf,
    output_dir: PathBuf,

    url_input: String,
    queue: DownloadQueue,
    clipboard_monitor: Option<ClipboardMonitor>,
    copied_links: Receiver<DetectedLink>,
    /// Copied links that wait for the user's decision.
    detected: Vec<DetectedLink>,

    editor: EditorTab,
    tools: ToolStatus,
    toast: Option<Toast>,
    asking_to_quit: bool,
    quit_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct DetectedLink {
    url: String,
    platform: String,
}

struct Toast {
    text: String,
    is_error: bool,
    shown: Instant,
}

impl Toast {
    fn time_left(&self) -> Duration {
        let seconds = if self.is_error { 10 } else { 4 };
        Duration::from_secs(seconds).saturating_sub(self.shown.elapsed())
    }
}

/// Which tools are installed. Looking for them searches the whole PATH, too much for every
/// frame.
struct ToolStatus {
    checked: Instant,
    ffmpeg: bool,
    ytdlp: bool,
}

impl ToolStatus {
    fn check() -> Self {
        Self {
            checked: Instant::now(),
            ffmpeg: get_ffmpeg_path().is_some(),
            ytdlp: get_ytdlp_path().is_some(),
        }
    }
}

impl MediaToMp3App {
    /// `language` wins over the saved one, for a start with `--lang`.
    pub fn new(cc: &eframe::CreationContext<'_>, language: Option<String>) -> Self {
        let mut settings = load_settings(None::<&Path>);
        if let Some(language) = language {
            settings.language = language;
        }
        let parts = AppParts {
            settings,
            settings_path: config_path(),
            downloader: Arc::new(MediaDownloader::new()),
            watch_clipboard: true,
        };
        Self::with_parts(&cc.egui_ctx, parts)
    }

    pub fn with_parts(ctx: &egui::Context, parts: AppParts) -> Self {
        setup_custom_fonts(ctx);
        setup_custom_theme(ctx);
        let settings = parts.settings;
        i18n::set_language(&settings.language);

        let output_dir = if settings.download_dir.is_empty() {
            default_download_dir()
        } else {
            PathBuf::from(&settings.download_dir)
        };

        // Background threads cannot draw, they only wake the window up.
        let wake: Arc<dyn Fn() + Send + Sync> = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };

        let (sender, copied_links) = mpsc::channel();
        let clipboard_monitor = parts.watch_clipboard.then(|| {
            let wake = wake.clone();
            let monitor = ClipboardMonitor::new(
                move |url, platform| {
                    if sender.send(DetectedLink { url, platform }).is_ok() {
                        wake();
                    }
                },
                Duration::from_millis(800),
            );
            monitor.set_enabled(settings.clipboard_monitor);
            monitor
        });

        Self {
            tab: ActiveTab::Download,
            settings,
            settings_path: parts.settings_path,
            output_dir,
            url_input: String::new(),
            queue: DownloadQueue::new(parts.downloader, Some(wake.clone())),
            clipboard_monitor,
            copied_links,
            detected: Vec::new(),
            editor: EditorTab::new(wake),
            tools: ToolStatus::check(),
            toast: None,
            asking_to_quit: false,
            quit_confirmed: false,
        }
    }

    pub fn queue(&self) -> &DownloadQueue {
        &self.queue
    }

    fn show_toast(&mut self, text: String, is_error: bool) {
        self.toast = Some(Toast {
            text,
            is_error,
            shown: Instant::now(),
        });
    }

    fn save_current_settings(&mut self) {
        self.settings.language = i18n::get_language();
        let _ = save_settings(&self.settings, Some(&self.settings_path));
    }

    /// Queues a link with the settings of this moment. False when it is already queued.
    fn enqueue(&mut self, url: &str) -> bool {
        self.detected.retain(|link| link.url != url);
        let mut item = QueueItem::new(url.to_string());
        item.fmt = self.settings.format.clone();
        item.bitrate = self.settings.bitrate.clone();
        item.embed_thumbnail = self.settings.embed_thumbnail;
        item.parse_metadata = self.settings.parse_metadata;
        item.output_dir = self.output_dir.to_string_lossy().into_owned();
        self.queue.add_item(item)
    }

    /// Queues every link in the input field.
    fn add_from_input(&mut self) {
        let links = extract_links(&self.url_input);
        if links.is_empty() {
            self.show_toast(t("dlg_missing_link_msg", &[]), true);
            return;
        }
        let added = links.iter().filter(|link| self.enqueue(link)).count();
        self.url_input.clear();
        self.report_added(added);
    }

    fn report_added(&mut self, added: usize) {
        if added > 0 {
            self.show_toast(t("msg_added", &[("n", &added.to_string())]), false);
        } else {
            self.show_toast(t("msg_already_queued", &[]), true);
        }
    }

    /// Asks about a copied link, unless it is already queued or on screen. Returns whether
    /// there is something new to see.
    pub fn offer_link(&mut self, url: String, platform: String) -> bool {
        let known = self.detected.iter().any(|link| link.url == url)
            || self.queue.contains_unfinished(&url)
            || self.url_input.contains(&url);
        if known {
            return false;
        }
        if self.detected.len() == MAX_DETECTED_LINKS {
            self.detected.remove(0);
        }
        self.detected.push(DetectedLink { url, platform });
        true
    }

    fn is_busy(&self) -> bool {
        self.queue.is_busy() || self.editor.is_exporting()
    }

    pub fn open_in_editor(&mut self, file: &Path) {
        if file.is_file() {
            self.editor.open_files([file.to_path_buf()]);
            self.tab = ActiveTab::Editor;
        } else {
            self.show_toast(t("file_not_found", &[]), true);
        }
    }

    /// Exports the clips in the editor, as after choosing `target` in the save dialog.
    pub fn export_to(&mut self, target: PathBuf) {
        self.editor.export_to(target);
    }

    /// Asks first when closing the window would interrupt a download or an export.
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing && !self.quit_confirmed && self.is_busy() {
            self.asking_to_quit = true;
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }
}

fn setup_custom_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    let candidates = [
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
        "C:\\Windows\\Fonts\\tahoma.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/Library/Fonts/Arial.ttf",
    ];

    for path in &candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "system_unicode".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "system_unicode".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

fn setup_custom_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();

    // Palette: Slate / Obsidian Dark
    visuals.override_text_color = Some(Color32::from_rgb(241, 245, 249));
    visuals.panel_fill = Color32::from_rgb(18, 21, 28);
    visuals.window_fill = Color32::from_rgb(15, 17, 23);
    visuals.faint_bg_color = Color32::from_rgb(24, 28, 38);
    visuals.extreme_bg_color = Color32::from_rgb(12, 14, 18);

    // Widgets styling
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(26, 30, 42);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(45, 52, 70));
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(28, 33, 46);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(48, 56, 76));
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 45, 62);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(99, 102, 241));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = Color32::from_rgb(99, 102, 241); // Accent Indigo
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(129, 140, 248));
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    ctx.set_visuals(visuals);
}

impl eframe::App for MediaToMp3App {
    /// Runs before every frame, and also while the window is minimized.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut anything_new = false;
        while let Ok(link) = self.copied_links.try_recv() {
            anything_new |= self.offer_link(link.url, link.platform);
        }
        if anything_new && !ctx.input(|i| i.focused) {
            // The question waits in the window, so make its taskbar button blink.
            let attention = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(attention));
        }

        self.editor.poll();
        if let Some((text, is_error)) = self.editor.take_message() {
            self.show_toast(text, is_error);
        }
        self.handle_close_request(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.tools.checked.elapsed() > Duration::from_secs(5) {
            self.tools = ToolStatus::check();
        }

        self.render_header(ui);
        self.render_status_bar(ui);
        self.render_detected_links(ui);
        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            ActiveTab::Download => self.render_download_tab(ui),
            ActiveTab::Editor => self.editor.ui(ui, &self.output_dir),
        });
        self.render_toast(ui.ctx());
        if self.asking_to_quit {
            self.render_quit_question(ui.ctx());
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.clipboard_monitor = None;
        // Give the tools time to stop, so no half-finished file stays behind.
        self.queue.close(Duration::from_secs(5));
        self.editor.close(Duration::from_secs(5));
    }
}

impl MediaToMp3App {
    fn render_header(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_header").show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.heading("Media to MP3");
                ui.colored_label(MUTED, format!("v{VERSION}"));
                ui.add_space(24.0);

                for (tab, label) in [
                    (ActiveTab::Download, format!("↓ {}", t("tab_download", &[]))),
                    (ActiveTab::Editor, format!("✂ {}", t("tab_editor", &[]))),
                ] {
                    if ui.selectable_label(self.tab == tab, label).clicked() {
                        self.tab = tab;
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(4.0);
                    let (label, other) = if i18n::get_language() == "vi" {
                        ("VI | Tiếng Việt", "en")
                    } else {
                        ("EN | English", "vi")
                    };
                    if ui.button(label).clicked() {
                        i18n::set_language(other);
                        self.save_current_settings();
                    }
                    if ui.button(t("btn_open_folder", &[])).clicked()
                        && !open_path_in_explorer(&self.output_dir)
                    {
                        self.show_toast(t("file_not_found", &[]), true);
                    }
                });
            });
            ui.add_space(8.0);
        });
    }

    fn render_status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("bottom_status").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                tool_indicator(ui, "FFmpeg", self.tools.ffmpeg, "ffmpeg_missing");
                tool_indicator(ui, "yt-dlp", self.tools.ytdlp, "ytdlp_missing");
                ui.separator();
                if self.settings.clipboard_monitor {
                    ui.colored_label(GREEN, format!("● {}", t("clipboard_on", &[])));
                } else {
                    ui.colored_label(MUTED, format!("○ {}", t("clipboard_off", &[])));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(6.0);
                    let path = self.output_dir.to_string_lossy();
                    let folder = Button::new(format!("📁 {path}")).small().truncate();
                    if ui.add(folder).on_hover_text(path).clicked() {
                        let picked = rfd::FileDialog::new()
                            .set_directory(&self.output_dir)
                            .pick_folder();
                        if let Some(folder) = picked {
                            self.settings.download_dir = folder.to_string_lossy().into_owned();
                            self.output_dir = folder;
                            self.save_current_settings();
                        }
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    /// A message above the status bar. Clicks go through it, and it leaves by itself.
    fn render_toast(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else { return };
        let time_left = toast.time_left();
        if time_left.is_zero() {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(time_left);
        let color = if toast.is_error { RED } else { GREEN };
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -44.0])
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .stroke(Stroke::new(1.0_f32, color))
                    .show(ui, |ui| {
                        ui.set_max_width(640.0);
                        ui.colored_label(color, &toast.text);
                    });
            });
    }

    /// The question about copied links. Nothing is downloaded before the user agrees.
    fn render_detected_links(&mut self, ui: &mut egui::Ui) {
        if self.detected.is_empty() {
            return;
        }
        let links = self.detected.clone();
        egui::Panel::top("detected_links").show(ui, |ui| {
            ui.add_space(6.0);
            for link in links.iter().rev().take(VISIBLE_DETECTED_LINKS) {
                ui.push_id(&link.url, |ui| self.render_detected_link(ui, link));
            }
            if links.len() > 1 {
                let count = links.len().to_string();
                ui.horizontal(|ui| {
                    if ui.button(t("btn_add_all", &[("n", &count)])).clicked() {
                        let added = links.iter().filter(|link| self.enqueue(&link.url)).count();
                        self.report_added(added);
                    }
                    if ui.button(t("btn_ignore_all", &[])).clicked() {
                        self.detected.clear();
                    }
                });
            }
            ui.add_space(6.0);
        });
    }

    fn render_detected_link(&mut self, ui: &mut egui::Ui, link: &DetectedLink) {
        row_from_right(ui, |ui| {
            if ui.button(t("btn_ignore", &[])).clicked() {
                self.detected.retain(|known| known != link);
            }
            let add = Button::new(format!("+ {}", t("btn_add_queue", &[]))).fill(INDIGO);
            if ui.add(add).clicked() {
                let added = usize::from(self.enqueue(&link.url));
                self.report_added(added);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.strong(t("dlg_detect_title", &[("platform", &link.platform)]));
                ui.add(Label::new(RichText::new(&link.url).color(MUTED)).truncate());
            });
        });
    }

    fn render_quit_question(&mut self, ctx: &egui::Context) {
        let modal = egui::Modal::new(egui::Id::unique("quit_question")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.heading(t("dlg_quit_title", &[]));
            ui.add_space(6.0);
            ui.label(t("dlg_quit_msg", &[]));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(t("btn_stay", &[])).clicked() {
                    self.asking_to_quit = false;
                }
                if ui
                    .add(Button::new(t("btn_quit", &[])).fill(RED.gamma_multiply(0.6)))
                    .clicked()
                {
                    self.quit_confirmed = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            });
        });
        if modal.should_close() {
            self.asking_to_quit = false;
        }
    }

    fn render_download_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        card(ui, CARD_FILL, 8, 12.0, |ui| {
            self.render_link_input(ui);
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            self.render_download_options(ui);
        });
        ui.add_space(10.0);

        let counts = self.queue.counts();
        ui.horizontal(|ui| {
            ui.heading(t("queue_title", &[]));
            ui.colored_label(
                MUTED,
                t(
                    "queue_summary",
                    &[
                        ("total", &counts.total.to_string()),
                        ("active", &counts.active.to_string()),
                        ("pending", &counts.pending.to_string()),
                        ("done", &counts.done.to_string()),
                    ],
                ),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(t("btn_clear_done", &[])).clicked() {
                    self.queue.clear_finished();
                }
            });
        });
        ui.add_space(6.0);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let items = self.queue.items();
                if items.is_empty() {
                    ui.add_space(32.0);
                    ui.vertical_centered(|ui| {
                        ui.colored_label(FAINT, t("queue_empty", &[]));
                    });
                }
                for item in items {
                    ui.push_id(item.id, |ui| self.render_queue_card(ui, &item));
                    ui.add_space(6.0);
                }
            });
    }

    fn render_link_input(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(t("url_label", &[]));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let watch = &mut self.settings.clipboard_monitor;
                if ui.checkbox(watch, t("switch_clipboard", &[])).changed() {
                    if let Some(monitor) = &self.clipboard_monitor {
                        monitor.set_enabled(*watch);
                    }
                    self.save_current_settings();
                }
            });
        });
        ui.add_space(4.0);

        row_from_right(ui, |ui| {
            let add = Button::new(format!("+ {}", t("btn_add_queue", &[]))).fill(INDIGO);
            let add_clicked = ui.add(add).clicked();
            if ui.button(t("btn_paste", &[])).clicked() {
                if let Ok(text) = Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
                    self.url_input = text.split_whitespace().collect::<Vec<_>>().join(" ");
                }
            }
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.url_input)
                    .hint_text(t("url_placeholder", &[]))
                    .desired_width(ui.available_width()),
            );
            let entered = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if add_clicked || entered {
                self.add_from_input();
            }
        });
    }

    fn render_download_options(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            changed |= format_picker(ui, &mut self.settings.format, &mut self.settings.bitrate);
        });
        ui.add_space(4.0);
        let hint = format!("fmt_hint_{}", self.settings.format);
        ui.add(Label::new(RichText::new(t(&hint, &[])).color(MUTED).small()).wrap());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let has_cover = audio_format(&self.settings.format).is_some_and(|f| f.cover);
            let cover =
                egui::Checkbox::new(&mut self.settings.embed_thumbnail, t("chk_thumbnail", &[]));
            changed |= ui.add_enabled(has_cover, cover).changed();
            ui.add_space(12.0);
            changed |= ui
                .checkbox(&mut self.settings.parse_metadata, t("chk_parse", &[]))
                .changed();
        });
        if changed {
            self.save_current_settings();
        }
    }

    fn render_queue_card(&mut self, ui: &mut egui::Ui, item: &QueueItem) {
        card(ui, ITEM_FILL, 6, 8.0, |ui| {
            row_from_right(ui, |ui| {
                self.render_queue_buttons(ui, item);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let platform = identify_platform(&item.url);
                    let color = match platform {
                        "YouTube" => RED,
                        "Facebook" => BLUE,
                        _ => MUTED,
                    };
                    ui.colored_label(color, format!("[{platform}]"));
                    let title = if item.title.is_empty() {
                        &item.url
                    } else {
                        &item.title
                    };
                    ui.add(Label::new(RichText::new(title).strong()).truncate());
                });
            });
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.colored_label(FAINT, format_label(item));
                if item.status == DOWNLOADING {
                    let fraction = (item.percent / 100.0).clamp(0.0, 1.0) as f32;
                    ui.add(ProgressBar::new(fraction).desired_width(220.0));
                } else if item.status == CONVERTING {
                    ui.spinner();
                }
                let color = match item.status.as_str() {
                    DONE => GREEN,
                    ERROR => RED,
                    CANCELLED => AMBER,
                    _ => MUTED,
                };
                ui.add(Label::new(RichText::new(status_text(item)).color(color)).truncate());
            });
        });
    }

    fn render_queue_buttons(&mut self, ui: &mut egui::Ui, item: &QueueItem) {
        if item.status == DONE {
            if ui.button(format!("✂ {}", t("btn_edit", &[]))).clicked() {
                self.open_in_editor(Path::new(&item.file_path));
            }
            if ui.button(format!("▶ {}", t("btn_play", &[]))).clicked()
                && !play_audio_file(&item.file_path)
            {
                self.show_toast(t("file_not_found", &[]), true);
            }
            if ui.button(t("btn_open_folder", &[])).clicked()
                && !open_path_in_explorer(&item.file_path)
            {
                self.show_toast(t("file_not_found", &[]), true);
            }
        } else if is_active_status(&item.status) {
            if ui
                .button(format!("■ {}", t("btn_cancel_current", &[])))
                .clicked()
            {
                self.queue.cancel_current();
            }
        } else {
            if ui.button(format!("✕ {}", t("btn_remove", &[]))).clicked() {
                self.queue.remove(item.id);
            }
            if (item.status == ERROR || item.status == CANCELLED)
                && ui.button(format!("↺ {}", t("btn_retry", &[]))).clicked()
            {
                self.queue.retry(item.id);
            }
        }
    }
}

fn card(
    ui: &mut egui::Ui,
    fill: Color32,
    radius: u8,
    margin: f32,
    content: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::group(ui.style())
        .fill(fill)
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

/// A row that is filled from the right. The buttons come first, so they always fit, and the
/// text takes the space that is left.
fn row_from_right(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    // `horizontal` limits the height. On its own the inner layout would take all there is.
    ui.horizontal(|ui| ui.with_layout(Layout::right_to_left(Align::Center), content));
}

fn tool_indicator(ui: &mut egui::Ui, name: &str, found: bool, missing_hint: &str) {
    if found {
        ui.colored_label(GREEN, format!("● {}", t("tool_ready", &[("name", name)])));
    } else {
        ui.colored_label(RED, format!("● {}", t("tool_missing", &[("name", name)])))
            .on_hover_text(t(missing_hint, &[]));
    }
}

/// The format buttons and, for formats that have a choice, the quality buttons. Returns
/// whether something changed.
fn format_picker(ui: &mut egui::Ui, format: &mut String, bitrate: &mut String) -> bool {
    let mut changed = false;
    ui.label(t("format_label", &[]));
    for choice in &AUDIO_FORMATS {
        if ui
            .selectable_label(format.as_str() == choice.key, choice.label)
            .clicked()
        {
            *format = choice.key.to_string();
            changed = true;
        }
    }
    let bitrates = audio_format(format).map_or(&[][..], |format: &AudioFormat| format.bitrates);
    if !bitrates.is_empty() {
        ui.add_space(16.0);
        ui.label(t("quality_label", &[]));
    }
    for &choice in bitrates {
        if ui
            .selectable_label(bitrate.as_str() == choice, format!("{choice} kbps"))
            .clicked()
        {
            *bitrate = choice.to_string();
            changed = true;
        }
    }
    changed
}

fn format_label(item: &QueueItem) -> String {
    match audio_format(&item.fmt) {
        Some(format) if !format.bitrates.is_empty() => {
            format!("{} {} kbps", format.label, item.bitrate)
        }
        Some(format) => format.label.to_string(),
        None => item.fmt.to_uppercase(),
    }
}

fn status_text(item: &QueueItem) -> String {
    match item.status.as_str() {
        DOWNLOADING if item.percent == 0.0 && item.speed == 0 => t("st_connecting", &[]),
        DOWNLOADING => t(
            "st_downloading",
            &[
                ("percent", &format!("{:.1}", item.percent)),
                ("speed", &format_speed(item.speed)),
                ("eta", &format_eta(item.eta)),
            ],
        ),
        CONVERTING => t("st_converting", &[]),
        DONE => format!("{} · {}", t("st_done", &[]), item.file_path),
        ERROR => {
            let reason = item.error.as_ref().map(|error| error.message());
            t("err_prefix", &[("msg", &reason.unwrap_or_default())])
        }
        CANCELLED => t("st_cancelled", &[]),
        _ => t("st_pending", &[]),
    }
}

/// Bytes per second as text, "..." while unknown.
pub fn format_speed(speed: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    match speed as f64 {
        0.0 => "...".to_string(),
        slow if slow < MB / 10.0 => format!("{:.0} KB/s", slow / 1024.0),
        speed => format!("{:.1} MB/s", speed / MB),
    }
}

/// Seconds left as minutes and seconds, "..." while unknown.
pub fn format_eta(eta: u64) -> String {
    if eta == 0 {
        "...".to_string()
    } else {
        audio::format_time(eta as f64, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::DownloadError;

    #[test]
    fn test_speed_and_time_left() {
        assert_eq!(format_speed(0), "...");
        assert_eq!(format_speed(50 * 1024), "50 KB/s");
        assert_eq!(format_speed(1024 * 1024 * 5 / 2), "2.5 MB/s");
        assert_eq!(format_eta(0), "...");
        assert_eq!(format_eta(75), "1:15");
    }

    #[test]
    fn test_an_error_is_shown_once() {
        let mut item = QueueItem::new("https://youtu.be/x".to_string());
        item.status = ERROR.to_string();
        item.error = Some(DownloadError::Failed("HTTP Error 403".to_string()));
        assert_eq!(status_text(&item).matches("HTTP Error 403").count(), 1);
    }

    #[test]
    fn test_quality_is_only_shown_where_it_matters() {
        let mut item = QueueItem::new("https://youtu.be/x".to_string());
        item.bitrate = "192".to_string();
        assert_eq!(format_label(&item), "MP3 192 kbps");
        item.fmt = "flac".to_string();
        assert_eq!(format_label(&item), "FLAC");
    }
}
