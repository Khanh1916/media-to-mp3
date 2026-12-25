//! The editor tab: clip list, waveform, effects and export.

use super::{
    card, format_picker, row_from_right, AMBER, CARD_FILL, FAINT, GREEN, INDIGO, MUTED, RED,
};
use crate::audio::{self, audio_format, ExportError, ExportOptions};
use crate::editor::{
    default_export_name, forget_preview, openable_extensions, with_format_extension, Clip,
    ClipList, EditorEvent, EditorJobs, Grab,
};
use crate::i18n::t;
use crate::platform::{open_path_in_explorer, play_audio_file, AudioPlayer};
use eframe::egui::{
    self, Align, Button, Color32, DragValue, Label, Layout, Pos2, ProgressBar, Rect, RichText,
    Sense, Stroke, TextEdit, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How close to a cut mark the mouse has to be to take hold of it.
const GRAB_PIXELS: f32 = 8.0;
const PLAYHEAD: Color32 = Color32::from_rgb(250, 204, 21);

pub struct EditorTab {
    clips: ClipList,
    jobs: EditorJobs,
    player: AudioPlayer,
    preview: Preview,
    times: TimeFields,
    grab: Option<Grab>,
    options: ExportOptions,
    export_progress: f64,
    /// How the last export ended, with the colour to show it in.
    export_result: Option<(String, Color32)>,
    last_export: Option<PathBuf>,
    message: Option<(String, bool)>,
}

#[derive(Default)]
enum Preview {
    #[default]
    Off,
    Rendering,
    /// The file being played and the time in the clip where it begins.
    Playing(PathBuf, f64),
}

/// The typed start and end. They only count once the user is done typing, half a time such
/// as "1:" would make the marks jump around.
#[derive(Default)]
struct TimeFields {
    clip: Option<usize>,
    start: String,
    end: String,
}

impl TimeFields {
    fn of(clip: &Clip) -> Self {
        Self {
            clip: Some(clip.id),
            start: audio::format_time(clip.start, true),
            end: audio::format_time(clip.end, true),
        }
    }

    /// Moves the marks to the typed times. An unchanged field keeps the exact position,
    /// which is finer than the text shows. Returns the text that is not a time.
    fn apply_to(&self, clip: &mut Clip) -> Result<(), String> {
        let shown = Self::of(clip);
        let typed = |text: &String, shown: &String, current: f64| {
            if text == shown {
                Ok(current)
            } else {
                audio::parse_time(text)
            }
        };
        let start = typed(&self.start, &shown.start, clip.start)?;
        let end = typed(&self.end, &shown.end, clip.end)?;
        clip.select(start, end);
        Ok(())
    }
}

impl EditorTab {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            clips: ClipList::default(),
            jobs: EditorJobs::new(wake),
            player: AudioPlayer::default(),
            preview: Preview::Off,
            times: TimeFields::default(),
            grab: None,
            options: ExportOptions {
                keep_cover: true,
                ..Default::default()
            },
            export_progress: 0.0,
            export_result: None,
            last_export: None,
            message: None,
        }
    }

    pub fn open_files(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.jobs.load(paths);
    }

    pub fn is_exporting(&self) -> bool {
        self.jobs.is_exporting()
    }

    /// Text for the status bar, and whether it is an error.
    pub fn take_message(&mut self) -> Option<(String, bool)> {
        self.message.take()
    }

    pub fn close(&mut self, limit: Duration) {
        self.stop_preview();
        self.jobs.close(limit);
    }

    /// Takes in what the background threads have finished.
    pub fn poll(&mut self) {
        while let Some(event) = self.jobs.poll() {
            match event {
                EditorEvent::Loaded { id, path, result } => match result {
                    Ok(info) => {
                        self.leave_selected_clip();
                        let starts_new_song = self.clips.is_empty();
                        self.clips.add(id, path, info);
                        if let Some(first) = self.clips.first().filter(|_| starts_new_song) {
                            self.options.title = if first.info.title.is_empty() {
                                let stem = first.path.file_stem().unwrap_or_default();
                                stem.to_string_lossy().into_owned()
                            } else {
                                first.info.title.clone()
                            };
                            self.options.artist = first.info.artist.clone();
                        }
                    }
                    Err(error) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.report_error(t("ed_err_load", &[("name", &name), ("error", &error)]));
                    }
                },
                EditorEvent::Peaks { id, peaks } => {
                    if let Some(clip) = self.clips.get_mut(id) {
                        clip.peaks = Some(peaks);
                    }
                }
                EditorEvent::PreviewReady { wav, start, length } => {
                    if self.player.play(&wav, length) {
                        self.preview = Preview::Playing(wav, start);
                    } else {
                        self.preview = Preview::Off;
                        self.report_error(t("ed_err_player", &[]));
                    }
                }
                EditorEvent::PreviewFailed(error) => {
                    self.preview = Preview::Off;
                    self.report_error(t("ed_err_preview", &[("error", &error)]));
                }
                EditorEvent::ExportProgress(fraction) => self.export_progress = fraction,
                EditorEvent::ExportFinished(result) => self.show_export_result(result),
            }
        }
    }

    fn report_error(&mut self, text: String) {
        self.message = Some((text, true));
    }

    fn show_export_result(&mut self, result: Result<PathBuf, ExportError>) {
        let (text, color) = match result {
            Ok(path) => {
                let text = t("ed_export_done", &[("path", &path.to_string_lossy())]);
                self.last_export = Some(path);
                (text, GREEN)
            }
            Err(error @ ExportError::Cancelled) => (error.message(), AMBER),
            Err(error) => (error.message(), RED),
        };
        self.message = Some((text.clone(), color == RED));
        self.export_result = Some((text, color));
    }

    /// Takes over typed times and stops the preview, before another clip is shown.
    fn leave_selected_clip(&mut self) {
        self.apply_typed_times();
        self.stop_preview();
        self.grab = None;
    }

    fn apply_typed_times(&mut self) {
        let times = std::mem::take(&mut self.times);
        let Some(clip) = times.clip.and_then(|id| self.clips.get_mut(id)) else {
            return;
        };
        if let Err(text) = times.apply_to(clip) {
            self.report_error(t("ed_err_time", &[("value", &text)]));
        }
    }

    fn start_preview(&mut self) {
        self.apply_typed_times();
        self.stop_preview();
        if let Some(clip) = self.clips.selected() {
            self.jobs.preview(clip.spec());
            self.preview = Preview::Rendering;
        }
    }

    fn stop_preview(&mut self) {
        self.jobs.cancel_preview();
        self.player.stop();
        if let Preview::Playing(wav, _) = std::mem::take(&mut self.preview) {
            forget_preview(&wav);
        }
    }

    /// Where the preview is right now, as a time in the clip.
    fn playhead(&mut self) -> Option<f64> {
        let Preview::Playing(_, start) = &self.preview else {
            return None;
        };
        let start = *start;
        match self.player.position() {
            Some(position) => Some(start + position),
            None => {
                self.stop_preview();
                None
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, output_dir: &Path) {
        // Small windows cannot show everything at once.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                card(ui, CARD_FILL, 8, 12.0, |ui| {
                    self.render_clips(ui, output_dir)
                });
                if self.clips.is_empty() {
                    return;
                }
                ui.add_space(10.0);
                card(ui, CARD_FILL, 8, 12.0, |ui| self.render_waveform(ui));
                ui.add_space(10.0);
                card(ui, CARD_FILL, 8, 12.0, |ui| self.render_effects(ui));
                ui.add_space(10.0);
                card(ui, CARD_FILL, 8, 12.0, |ui| {
                    self.render_export(ui, output_dir)
                });
            });
    }

    fn render_clips(&mut self, ui: &mut egui::Ui, output_dir: &Path) {
        ui.horizontal(|ui| {
            ui.strong(t("ed_clips_title", &[]));
            if self.jobs.is_loading() {
                ui.spinner();
                ui.colored_label(MUTED, t("ed_loading", &[]));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let clear = Button::new(t("ed_clear", &[]));
                if ui.add_enabled(!self.clips.is_empty(), clear).clicked() {
                    self.leave_selected_clip();
                    self.clips.clear();
                }
                if ui
                    .button(format!("📁 {}", t("ed_add_files", &[])))
                    .clicked()
                {
                    let files = rfd::FileDialog::new()
                        .set_directory(output_dir)
                        .add_filter(t("ed_audio_files", &[]), &openable_extensions())
                        .add_filter(t("ed_all_files", &[]), &["*"])
                        .pick_files();
                    self.open_files(files.into_iter().flatten());
                }
            });
        });
        ui.add_space(4.0);

        if self.clips.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.colored_label(FAINT, t("ed_empty", &[])));
            ui.add_space(12.0);
            return;
        }

        let selected = self.clips.selected().map(|clip| clip.id);
        let rows: Vec<(usize, String, String)> = self
            .clips
            .iter()
            .enumerate()
            .map(|(index, clip)| {
                let (start, end) = (
                    audio::format_time(clip.start, true),
                    audio::format_time(clip.end, true),
                );
                let length = audio::format_time(clip.length(), true);
                let name = format!("{}. {}", index + 1, clip.name());
                (clip.id, name, format!("[{start} → {end}]   ({length})"))
            })
            .collect();
        egui::ScrollArea::vertical()
            .id_salt("clip_list")
            .max_height(130.0)
            .show(ui, |ui| {
                for (index, (id, name, times)) in rows.iter().enumerate() {
                    ui.push_id(id, |ui| {
                        self.render_clip_row(ui, index, name, times, Some(*id) == selected);
                    });
                }
            });
    }

    fn render_clip_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        name: &str,
        times: &str,
        selected: bool,
    ) {
        let last = self.clips.len().saturating_sub(1);
        row_from_right(ui, |ui| {
            if ui.small_button("✕").clicked() {
                self.leave_selected_clip();
                self.clips.remove(index);
                return;
            }
            if ui
                .add_enabled(index < last, Button::new("▼").small())
                .clicked()
            {
                self.clips.move_down(index);
            }
            if ui
                .add_enabled(index > 0, Button::new("▲").small())
                .clicked()
            {
                self.clips.move_up(index);
            }
            ui.add_space(8.0);
            ui.colored_label(MUTED, times);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let row = Button::selectable(selected, name).truncate();
                if ui.add(row).clicked() && !selected {
                    self.leave_selected_clip();
                    self.clips.select(index);
                }
            });
        });
    }

    fn render_waveform(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(t("ed_wave_title", &[]));
            ui.colored_label(FAINT, t("ed_wave_hint", &[]));
        });
        ui.add_space(4.0);

        let playhead = self.playhead();
        if playhead.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        let Some(clip) = self.clips.selected_mut() else {
            return;
        };

        let size = Vec2::new(ui.available_width(), 90.0);
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let view = WaveView {
            rect: response.rect,
            duration: clip.info.duration,
        };

        let changed = move_marks(ui, &response, &view, clip, &mut self.grab);
        view.draw(&painter, clip, playhead);
        if changed {
            self.times = TimeFields::default();
            self.stop_preview();
        }

        ui.add_space(8.0);
        self.render_times(ui);
    }

    fn render_times(&mut self, ui: &mut egui::Ui) {
        let Some(clip) = self.clips.selected() else {
            return;
        };
        if self.times.clip != Some(clip.id) {
            self.times = TimeFields::of(clip);
        }
        let length = audio::format_time(clip.length(), true);

        ui.horizontal(|ui| {
            ui.colored_label(GREEN, t("ed_start", &[]));
            let start = ui.add(TextEdit::singleline(&mut self.times.start).desired_width(70.0));
            ui.add_space(12.0);
            ui.colored_label(RED, t("ed_end", &[]));
            let end = ui.add(TextEdit::singleline(&mut self.times.end).desired_width(70.0));
            if start.lost_focus() || end.lost_focus() {
                self.apply_typed_times();
            }
            ui.add_space(12.0);
            ui.colored_label(MUTED, t("ed_length", &[("length", &length)]));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if matches!(self.preview, Preview::Off) {
                    let play = Button::new(format!("▶ {}", t("ed_preview", &[])));
                    if ui.add(play).clicked() {
                        self.start_preview();
                    }
                } else if ui.button(format!("■ {}", t("ed_stop", &[]))).clicked() {
                    self.stop_preview();
                }
                if ui.button(t("ed_select_all", &[])).clicked() {
                    self.stop_preview();
                    self.times = TimeFields::default();
                    if let Some(clip) = self.clips.selected_mut() {
                        clip.select_all();
                    }
                }
            });
        });
    }

    fn render_effects(&mut self, ui: &mut egui::Ui) {
        ui.strong(t("ed_effects_title", &[]));
        ui.add_space(4.0);
        let seconds = |value| DragValue::new(value).speed(0.1).range(0.0..=30.0);
        ui.horizontal(|ui| {
            ui.label(t("ed_fade_in", &[]));
            ui.add(seconds(&mut self.options.fade_in));
            ui.add_space(12.0);
            ui.label(t("ed_fade_out", &[]));
            ui.add(seconds(&mut self.options.fade_out));
            ui.add_space(12.0);
            ui.add_enabled_ui(self.clips.len() > 1, |ui| {
                ui.label(t("ed_crossfade", &[]));
                ui.add(seconds(&mut self.options.crossfade));
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(t("ed_volume", &[]));
            ui.add(
                DragValue::new(&mut self.options.gain_db)
                    .speed(0.5)
                    .range(-20.0..=20.0),
            );
            ui.add_space(12.0);
            ui.checkbox(&mut self.options.normalize, t("ed_normalize", &[]));
        });
    }

    fn render_export(&mut self, ui: &mut egui::Ui, output_dir: &Path) {
        ui.horizontal(|ui| {
            ui.label(t("ed_title", &[]));
            ui.add(TextEdit::singleline(&mut self.options.title).desired_width(200.0));
            ui.add_space(12.0);
            ui.label(t("ed_artist", &[]));
            ui.add(TextEdit::singleline(&mut self.options.artist).desired_width(160.0));
            ui.add_space(12.0);
            let cover_possible = audio_format(&self.options.format).is_some_and(|f| f.cover)
                && self.clips.first().is_some_and(|clip| clip.info.has_cover);
            let keep = egui::Checkbox::new(&mut self.options.keep_cover, t("ed_keep_cover", &[]));
            ui.add_enabled(cover_possible, keep);
        });
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            format_picker(ui, &mut self.options.format, &mut self.options.bitrate);
        });
        ui.add_space(8.0);

        let exporting = self.is_exporting();
        row_from_right(ui, |ui| {
            if exporting {
                if ui
                    .button(format!("■ {}", t("ed_cancel_export", &[])))
                    .clicked()
                {
                    self.jobs.cancel_export();
                }
            } else {
                let export = Button::new(format!("💾 {}", t("ed_export", &[]))).fill(INDIGO);
                if ui.add(export).clicked() {
                    self.ask_where_to_export(output_dir);
                }
            }
            self.render_last_export(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.render_export_state(ui, exporting);
            });
        });
    }

    fn render_last_export(&mut self, ui: &mut egui::Ui) {
        let Some(file) = self.last_export.clone().filter(|file| file.is_file()) else {
            return;
        };
        let shown = if ui.button(t("ed_play_export", &[])).clicked() {
            play_audio_file(&file)
        } else if ui.button(t("ed_open_folder", &[])).clicked() {
            open_path_in_explorer(&file)
        } else {
            true
        };
        if !shown {
            self.report_error(t("file_not_found", &[]));
        }
    }

    fn render_export_state(&self, ui: &mut egui::Ui, exporting: bool) {
        if exporting {
            let percent = format!("{:.0}", self.export_progress * 100.0);
            ui.add(
                ProgressBar::new(self.export_progress as f32)
                    .desired_width(ui.available_width())
                    .text(t("ed_exporting", &[("percent", &percent)])),
            );
        } else if let Some((text, color)) = &self.export_result {
            ui.add(Label::new(RichText::new(text).color(*color)).truncate());
        } else {
            let total = audio::output_duration(&self.clips.specs(), self.options.crossfade);
            let total = audio::format_time(total, true);
            ui.colored_label(MUTED, t("ed_total", &[("total", &total)]));
        }
    }

    fn ask_where_to_export(&mut self, output_dir: &Path) {
        self.apply_typed_times();
        let Some(first) = self.clips.first() else {
            return;
        };
        let format = self.options.format.clone();
        let label = audio_format(&format).map_or("", |format| format.label);
        let chosen = rfd::FileDialog::new()
            .set_directory(output_dir)
            .set_file_name(default_export_name(&self.options.title, first, &format))
            .add_filter(label, &[&format])
            .save_file();
        if let Some(target) = chosen {
            self.export_to(with_format_extension(target, &format));
        }
    }

    pub fn export_to(&mut self, target: PathBuf) {
        let mut options = self.options.clone();
        options.title = options.title.trim().to_string();
        options.artist = options.artist.trim().to_string();
        // Without this check the picture of a video file would be taken for cover art.
        options.keep_cover &= self.clips.first().is_some_and(|clip| clip.info.has_cover);
        self.export_progress = 0.0;
        self.export_result = None;
        self.jobs.export(self.clips.specs(), target, options);
    }
}

/// Applies clicks and drags on the waveform. Returns whether a mark moved.
fn move_marks(
    ui: &egui::Ui,
    response: &egui::Response,
    view: &WaveView,
    clip: &mut Clip,
    grab: &mut Option<Grab>,
) -> bool {
    let reach = view.seconds_per_pixel() * f64::from(GRAB_PIXELS);
    if let Some(pointer) = response.hover_pos() {
        let on_mark = !matches!(clip.grab_at(view.time_at(pointer.x), reach), Grab::New(_));
        if on_mark || grab.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }

    if response.drag_started() {
        // Where the button went down, not where the mouse was when it became a drag.
        let origin = ui.input(|i| i.pointer.press_origin());
        *grab = origin.map(|origin| clip.grab_at(view.time_at(origin.x), reach));
    }
    let pointer = response.interact_pointer_pos();
    let changed = match (pointer, *grab) {
        (Some(pointer), Some(held)) if response.dragged() => {
            clip.drag(held, view.time_at(pointer.x));
            true
        }
        (Some(pointer), _) if response.clicked() => {
            clip.click(view.time_at(pointer.x));
            true
        }
        _ => false,
    };
    if response.drag_stopped() {
        *grab = None;
    }
    changed
}

/// Converts between positions on the waveform and times in the clip, and draws it.
struct WaveView {
    rect: Rect,
    duration: f64,
}

impl WaveView {
    fn seconds_per_pixel(&self) -> f64 {
        self.duration / f64::from(self.rect.width().max(1.0))
    }

    fn time_at(&self, x: f32) -> f64 {
        let x = f64::from(x - self.rect.left());
        (x * self.seconds_per_pixel()).clamp(0.0, self.duration)
    }

    fn x_at(&self, seconds: f64) -> f32 {
        let fraction = if self.duration > 0.0 {
            seconds / self.duration
        } else {
            0.0
        };
        self.rect.left() + fraction as f32 * self.rect.width()
    }

    fn draw(&self, painter: &egui::Painter, clip: &Clip, playhead: Option<f64>) {
        painter.rect_filled(self.rect, 4.0, Color32::from_rgb(16, 19, 26));
        match &clip.peaks {
            Some(peaks) => self.draw_peaks(painter, clip, peaks),
            None => {
                painter.text(
                    self.rect.center(),
                    egui::Align2::CENTER_CENTER,
                    t("ed_wave_loading", &[]),
                    egui::FontId::proportional(13.0),
                    FAINT,
                );
            }
        }
        self.draw_line(painter, clip.start, GREEN);
        self.draw_line(painter, clip.end, RED);
        if let Some(playhead) = playhead {
            self.draw_line(painter, playhead, PLAYHEAD);
        }
    }

    fn draw_peaks(&self, painter: &egui::Painter, clip: &Clip, peaks: &[f32]) {
        let step = self.rect.width() / peaks.len().max(1) as f32;
        for (i, peak) in peaks.iter().enumerate() {
            let x = self.rect.left() + (i as f32 + 0.5) * step;
            let time = (i as f64 + 0.5) / peaks.len() as f64 * self.duration;
            let color = if (clip.start..=clip.end).contains(&time) {
                INDIGO
            } else {
                Color32::from_rgb(51, 65, 85)
            };
            let half = (peak * (self.rect.height() - 8.0)).max(2.0) / 2.0;
            let center = self.rect.center().y;
            painter.line_segment(
                [Pos2::new(x, center - half), Pos2::new(x, center + half)],
                Stroke::new(step.max(1.0), color),
            );
        }
    }

    fn draw_line(&self, painter: &egui::Painter, seconds: f64, color: Color32) {
        let x = self.x_at(seconds);
        painter.line_segment(
            [
                Pos2::new(x, self.rect.top()),
                Pos2::new(x, self.rect.bottom()),
            ],
            Stroke::new(2.0_f32, color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioInfo;

    fn clip(duration: f64) -> Clip {
        let info = AudioInfo {
            duration,
            title: String::new(),
            artist: String::new(),
            has_cover: false,
            codec: "mp3".to_string(),
        };
        let mut clips = ClipList::default();
        clips.add(7, PathBuf::from("song.mp3"), info);
        clips.selected().unwrap().clone()
    }

    #[test]
    fn test_typed_times_move_the_marks() {
        let mut clip = clip(300.0);
        let mut times = TimeFields::of(&clip);
        assert_eq!(
            (times.start.as_str(), times.end.as_str()),
            ("0:00.0", "5:00.0")
        );

        times.start = "1:23.5".to_string();
        times.end = "2:00".to_string();
        times.apply_to(&mut clip).unwrap();
        assert_eq!((clip.start, clip.end), (83.5, 120.0));

        // A start behind the old end moves the end along.
        let mut times = TimeFields::of(&clip);
        times.start = "4:00".to_string();
        times.apply_to(&mut clip).unwrap();
        assert_eq!((clip.start, clip.end), (240.0, 240.1));
    }

    #[test]
    fn test_untouched_times_keep_the_exact_position() {
        let mut clip = clip(300.0);
        clip.select(10.123, 20.987);
        TimeFields::of(&clip).apply_to(&mut clip).unwrap();
        assert_eq!((clip.start, clip.end), (10.123, 20.987));
    }

    #[test]
    fn test_nonsense_times_change_nothing() {
        let mut clip = clip(0.05);
        let mut times = TimeFields::of(&clip);
        for text in ["abc", "nan", ""] {
            times.end = text.to_string();
            assert_eq!(times.apply_to(&mut clip), Err(text.to_string()));
        }
        times = TimeFields::of(&clip);
        times.start = "9:00".to_string();
        times.apply_to(&mut clip).unwrap();
        assert_eq!((clip.start, clip.end), (0.0, 0.05));
    }

    #[test]
    fn test_waveform_positions() {
        let view = WaveView {
            rect: Rect::from_min_size(Pos2::new(100.0, 0.0), Vec2::new(200.0, 90.0)),
            duration: 50.0,
        };
        assert_eq!(view.time_at(200.0), 25.0);
        assert_eq!(view.time_at(0.0), 0.0);
        assert_eq!(view.time_at(999.0), 50.0);
        assert_eq!(view.x_at(25.0), 200.0);

        let empty = WaveView {
            rect: Rect::from_min_size(Pos2::ZERO, Vec2::ZERO),
            duration: 0.0,
        };
        assert_eq!(empty.time_at(5.0), 0.0);
        assert_eq!(empty.x_at(5.0), 0.0);
    }
}
