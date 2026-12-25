//! The audio editor without its drawing code: the clip list, the rules for moving the cut
//! marks, and the background work (reading files, previews and exports).

use crate::audio::{
    self, AudioInfo, ClipSpec, ExportError, ExportOptions, AUDIO_FORMATS, MIN_CLIP_SECONDS,
};
use crate::files::{free_path, safe_file_stem, WorkDir};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const WAVEFORM_BUCKETS: usize = 600;

#[derive(Debug, Clone)]
pub struct Clip {
    pub id: usize,
    pub path: PathBuf,
    pub info: AudioInfo,
    pub start: f64,
    pub end: f64,
    /// None while the waveform is still being read.
    pub peaks: Option<Vec<f32>>,
}

/// What the mouse holds while dragging on the waveform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grab {
    Start,
    End,
    /// A new selection that began at this time.
    New(f64),
}

impl Clip {
    fn new(id: usize, path: PathBuf, info: AudioInfo) -> Self {
        Self {
            id,
            path,
            start: 0.0,
            end: info.duration,
            info,
            peaks: None,
        }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub fn length(&self) -> f64 {
        self.end - self.start
    }

    pub fn spec(&self) -> ClipSpec {
        ClipSpec::new(self.path.to_string_lossy(), self.start, self.end)
    }

    /// The shortest selection. A file can be shorter than that, then it is the whole file.
    fn shortest(&self) -> f64 {
        MIN_CLIP_SECONDS.min(self.info.duration)
    }

    /// Selects from `start` to `end`. The start wins when both do not fit together.
    pub fn select(&mut self, start: f64, end: f64) {
        let duration = self.info.duration;
        self.start = start.clamp(0.0, duration - self.shortest());
        // Rounding can put the sum a hair past the end of the file, and `clamp` panics then.
        self.end = end.clamp((self.start + self.shortest()).min(duration), duration);
    }

    pub fn select_all(&mut self) {
        self.select(0.0, self.info.duration);
    }

    fn move_start(&mut self, seconds: f64) {
        self.select(seconds.min(self.end - self.shortest()), self.end);
    }

    fn move_end(&mut self, seconds: f64) {
        self.select(self.start, seconds);
    }

    /// What a press at `seconds` takes hold of: a mark within `reach`, or nothing yet.
    pub fn grab_at(&self, seconds: f64, reach: f64) -> Grab {
        let to_start = (seconds - self.start).abs();
        let to_end = (seconds - self.end).abs();
        if to_start.min(to_end) > reach {
            Grab::New(seconds)
        } else if to_start < to_end || (to_start == to_end && seconds < self.start) {
            Grab::Start
        } else {
            Grab::End
        }
    }

    pub fn drag(&mut self, grab: Grab, seconds: f64) {
        match grab {
            Grab::Start => self.move_start(seconds),
            Grab::End => self.move_end(seconds),
            Grab::New(anchor) => self.select(anchor.min(seconds), anchor.max(seconds)),
        }
    }

    /// Moves the nearest mark to `seconds`.
    pub fn click(&mut self, seconds: f64) {
        if (seconds - self.start).abs() <= (seconds - self.end).abs() {
            self.move_start(seconds);
        } else {
            self.move_end(seconds);
        }
    }
}

/// The clips in the order they are joined, and which one the waveform shows.
#[derive(Debug, Default)]
pub struct ClipList {
    clips: Vec<Clip>,
    selected: usize,
}

impl ClipList {
    pub fn iter(&self) -> impl Iterator<Item = &Clip> {
        self.clips.iter()
    }

    pub fn len(&self) -> usize {
        self.clips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }

    pub fn first(&self) -> Option<&Clip> {
        self.clips.first()
    }

    pub fn selected(&self) -> Option<&Clip> {
        self.clips.get(self.selected)
    }

    pub fn selected_mut(&mut self) -> Option<&mut Clip> {
        self.clips.get_mut(self.selected)
    }

    pub fn get_mut(&mut self, id: usize) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|clip| clip.id == id)
    }

    /// Adds a clip at the end and selects it.
    pub fn add(&mut self, id: usize, path: PathBuf, info: AudioInfo) {
        self.clips.push(Clip::new(id, path, info));
        self.selected = self.clips.len() - 1;
    }

    pub fn select(&mut self, index: usize) {
        if index < self.clips.len() {
            self.selected = index;
        }
    }

    /// Swaps the clip with its upper neighbour. The selected clip stays selected.
    pub fn move_up(&mut self, index: usize) {
        if index == 0 || index >= self.clips.len() {
            return;
        }
        self.clips.swap(index - 1, index);
        if self.selected == index {
            self.selected = index - 1;
        } else if self.selected == index - 1 {
            self.selected = index;
        }
    }

    pub fn move_down(&mut self, index: usize) {
        self.move_up(index + 1);
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.clips.len() {
            return;
        }
        self.clips.remove(index);
        if self.selected > index || self.selected == self.clips.len() {
            self.selected = self.selected.saturating_sub(1);
        }
    }

    pub fn clear(&mut self) {
        self.clips.clear();
        self.selected = 0;
    }

    pub fn specs(&self) -> Vec<ClipSpec> {
        self.clips.iter().map(Clip::spec).collect()
    }
}

/// The name offered in the save dialog, always a valid file name.
pub fn default_export_name(title: &str, first: &Clip, format: &str) -> String {
    let base = if title.trim().is_empty() {
        first.path.file_stem().unwrap_or_default().to_string_lossy()
    } else {
        title.into()
    };
    format!("{} (edit).{format}", safe_file_stem(&base))
}

/// Adds the extension of the chosen format when the save dialog did not. The dialog only
/// asked about replacing the name it returned, so the longer name never replaces a file.
pub fn with_format_extension(chosen: PathBuf, format: &str) -> PathBuf {
    let matches = chosen
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(format));
    match (chosen.parent(), chosen.file_name()) {
        (Some(folder), Some(name)) if !matches => {
            free_path(folder, &name.to_string_lossy(), format)
        }
        _ => chosen,
    }
}

/// Extensions the open dialog shows. ffmpeg reads the sound of all of them.
pub fn openable_extensions() -> Vec<&'static str> {
    AUDIO_FORMATS
        .iter()
        .map(|format| format.key)
        .chain(["aac", "ogg", "opus", "webm", "mp4", "wma"])
        .collect()
}

#[derive(Debug)]
pub enum EditorEvent {
    Loaded {
        id: usize,
        path: PathBuf,
        result: Result<AudioInfo, String>,
    },
    Peaks {
        id: usize,
        peaks: Vec<f32>,
    },
    /// The selection from `start` on is ready to play. Stale ones are filtered out.
    PreviewReady {
        wav: PathBuf,
        start: f64,
        length: f64,
    },
    PreviewFailed(String),
    ExportProgress(f64),
    ExportFinished(Result<PathBuf, ExportError>),
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Sends events from the background threads and wakes the window up for each of them.
#[derive(Clone)]
struct Reporter {
    events: Sender<(usize, EditorEvent)>,
    wake: Wake,
}

impl Reporter {
    fn send(&self, ticket: usize, event: EditorEvent) {
        if self.events.send((ticket, event)).is_ok() {
            (self.wake)();
        }
    }
}

/// Runs everything slow outside the window's thread, so the window never freezes.
pub struct EditorJobs {
    reporter: Reporter,
    events: Receiver<(usize, EditorEvent)>,
    files: Option<Sender<(usize, PathBuf)>>,
    next_id: usize,
    loading: usize,
    preview: usize,
    preview_cancel: Arc<AtomicBool>,
    preview_dir: Option<WorkDir>,
    export: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    closing: Arc<AtomicBool>,
}

impl EditorJobs {
    /// `wake` is called from background threads after every event.
    pub fn new(wake: Wake) -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            reporter: Reporter {
                events: sender,
                wake,
            },
            events,
            files: None,
            next_id: 0,
            loading: 0,
            preview: 0,
            preview_cancel: Arc::default(),
            preview_dir: None,
            export: None,
            closing: Arc::default(),
        }
    }

    /// The next event that is still of interest.
    pub fn poll(&mut self) -> Option<EditorEvent> {
        while let Ok((ticket, event)) = self.events.try_recv() {
            match event {
                EditorEvent::Loaded { .. } => self.loading = self.loading.saturating_sub(1),
                EditorEvent::PreviewReady { .. } | EditorEvent::PreviewFailed(_)
                    if ticket != self.preview =>
                {
                    continue;
                }
                EditorEvent::ExportFinished(_) => self.export = None,
                _ => {}
            }
            return Some(event);
        }
        None
    }

    /// Whether files are still waiting to be read.
    pub fn is_loading(&self) -> bool {
        self.loading > 0
    }

    pub fn is_exporting(&self) -> bool {
        self.export.is_some()
    }

    /// Reads the files one after another, in the given order.
    pub fn load(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let files = self.files.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel();
            let reporter = self.reporter.clone();
            let closing = self.closing.clone();
            thread::spawn(move || load_files(&receiver, &reporter, &closing));
            sender
        });
        for path in paths {
            self.next_id += 1;
            if files.send((self.next_id, path)).is_ok() {
                self.loading += 1;
            }
        }
    }

    /// Renders the selection for listening. Replaces a preview that is still being made.
    pub fn preview(&mut self, clip: ClipSpec) {
        self.cancel_preview();
        let ticket = self.preview;
        if self.preview_dir.is_none() {
            match WorkDir::new() {
                Ok(dir) => self.preview_dir = Some(dir),
                Err(e) => {
                    let event = EditorEvent::PreviewFailed(e.to_string());
                    return self.reporter.send(ticket, event);
                }
            }
        }
        let Some(dir) = &self.preview_dir else {
            return;
        };

        let wav = dir.path().join(format!("preview-{ticket}.wav"));
        let cancel = self.preview_cancel.clone();
        let reporter = self.reporter.clone();
        thread::spawn(move || {
            let event = match audio::render_preview(&clip, &wav, &cancel) {
                Ok(length) => EditorEvent::PreviewReady {
                    wav,
                    start: clip.start,
                    length,
                },
                Err(error) => EditorEvent::PreviewFailed(error),
            };
            reporter.send(ticket, event);
        });
    }

    pub fn cancel_preview(&mut self) {
        self.preview_cancel.store(true, Ordering::SeqCst);
        self.preview_cancel = Arc::default();
        self.preview += 1;
    }

    pub fn export(&mut self, clips: Vec<ClipSpec>, target: PathBuf, options: ExportOptions) {
        if self.is_exporting() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let reporter = self.reporter.clone();
        let handle = thread::spawn(move || {
            let result = audio::export_audio(&clips, &target, &options, &flag, |fraction| {
                reporter.send(0, EditorEvent::ExportProgress(fraction));
            });
            reporter.send(0, EditorEvent::ExportFinished(result.map(|()| target)));
        });
        self.export = Some((cancel, handle));
    }

    pub fn cancel_export(&self) {
        if let Some((cancel, _)) = &self.export {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Stops all background work and waits for the export to clean up after itself.
    pub fn close(&mut self, limit: Duration) {
        self.closing.store(true, Ordering::SeqCst);
        self.files = None;
        self.cancel_preview();
        self.cancel_export();
        let deadline = Instant::now() + limit;
        while let Some((_, handle)) = &self.export {
            if handle.is_finished() || Instant::now() >= deadline {
                self.export = None;
            } else {
                thread::sleep(Duration::from_millis(20));
            }
        }
        self.preview_dir = None;
    }
}

fn load_files(files: &Receiver<(usize, PathBuf)>, reporter: &Reporter, closing: &AtomicBool) {
    for (id, path) in files {
        if closing.load(Ordering::SeqCst) {
            return;
        }
        let result = audio::probe(&path);
        let duration = result.as_ref().ok().map(|info| info.duration);
        reporter.send(
            0,
            EditorEvent::Loaded {
                id,
                path: path.clone(),
                result,
            },
        );
        if let Some(duration) = duration {
            // Without a waveform the clip can still be cut by typing the times.
            let peaks = audio::load_peaks(&path, duration, WAVEFORM_BUCKETS, closing);
            let peaks = peaks.unwrap_or_default();
            reporter.send(0, EditorEvent::Peaks { id, peaks });
        }
    }
}

/// Removes an earlier preview that is no longer playing.
pub fn forget_preview(wav: &Path) {
    let _ = std::fs::remove_file(wav);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(duration: f64) -> AudioInfo {
        AudioInfo {
            duration,
            title: String::new(),
            artist: String::new(),
            has_cover: false,
            codec: "mp3".to_string(),
        }
    }

    fn clip(duration: f64) -> Clip {
        Clip::new(1, PathBuf::from("music/song.mp3"), info(duration))
    }

    fn list(names: &[&str]) -> ClipList {
        let mut list = ClipList::default();
        for (id, name) in names.iter().enumerate() {
            list.add(id, PathBuf::from(name), info(10.0));
        }
        list
    }

    fn names(list: &ClipList) -> Vec<String> {
        list.iter().map(Clip::name).collect()
    }

    #[test]
    fn test_marks_stay_inside_the_file_and_apart() {
        let mut clip = clip(10.0);
        clip.select(-5.0, 99.0);
        assert_eq!((clip.start, clip.end), (0.0, 10.0));
        clip.select(4.0, 2.0);
        assert_eq!((clip.start, clip.end), (4.0, 4.1));
        clip.select(50.0, 60.0);
        assert_eq!((clip.start, clip.end), (9.9, 10.0));
    }

    #[test]
    fn test_files_shorter_than_the_shortest_selection() {
        // Clamping to a range that was upside down used to close the whole app here.
        for duration in [0.0, 0.02, 0.05, 0.1] {
            let mut clip = clip(duration);
            clip.click(0.01);
            clip.drag(Grab::Start, 5.0);
            clip.drag(Grab::End, 0.0);
            clip.drag(Grab::New(0.03), 0.01);
            clip.select(1.0, 2.0);
            assert_eq!((clip.start, clip.end), (0.0, duration));
        }
    }

    #[test]
    fn test_no_length_makes_the_marks_panic() {
        for hundredths in 1..2000 {
            let duration = f64::from(hundredths) / 100.0;
            let mut clip = clip(duration);
            clip.select(duration, duration);
            clip.drag(Grab::End, 0.0);
            clip.drag(Grab::Start, duration);
            assert!(clip.start >= 0.0 && clip.end <= duration && clip.start <= clip.end);
        }
    }

    #[test]
    fn test_dragging_near_a_mark_moves_it() {
        let mut clip = clip(100.0);
        clip.select(20.0, 60.0);
        assert_eq!(clip.grab_at(21.0, 2.0), Grab::Start);
        assert_eq!(clip.grab_at(59.0, 2.0), Grab::End);
        assert_eq!(clip.grab_at(40.0, 2.0), Grab::New(40.0));

        clip.drag(Grab::Start, 30.0);
        assert_eq!((clip.start, clip.end), (30.0, 60.0));
        clip.drag(Grab::Start, 90.0);
        assert_eq!((clip.start, clip.end), (59.9, 60.0));
        clip.drag(Grab::End, 10.0);
        assert_eq!((clip.start, clip.end), (59.9, 60.0));
    }

    #[test]
    fn test_marks_lying_together_can_be_pulled_apart_both_ways() {
        let mut clip = clip(100.0);
        clip.select(50.0, 50.1);
        assert_eq!(clip.grab_at(49.5, 1.0), Grab::Start);
        assert_eq!(clip.grab_at(50.6, 1.0), Grab::End);
    }

    #[test]
    fn test_dragging_elsewhere_selects_a_new_range() {
        let mut clip = clip(100.0);
        clip.drag(Grab::New(70.0), 30.0);
        assert_eq!((clip.start, clip.end), (30.0, 70.0));
        clip.drag(Grab::New(70.0), 80.0);
        assert_eq!((clip.start, clip.end), (70.0, 80.0));
    }

    #[test]
    fn test_click_moves_the_nearest_mark() {
        let mut clip = clip(100.0);
        clip.click(20.0);
        assert_eq!((clip.start, clip.end), (20.0, 100.0));
        clip.click(90.0);
        assert_eq!((clip.start, clip.end), (20.0, 90.0));
    }

    #[test]
    fn test_clip_order_and_selection() {
        let mut list = list(&["a", "b", "c"]);
        assert_eq!(list.selected().unwrap().name(), "c");

        list.move_up(2);
        assert_eq!(names(&list), ["a", "c", "b"]);
        assert_eq!(list.selected().unwrap().name(), "c");
        list.move_down(0);
        assert_eq!(names(&list), ["c", "a", "b"]);
        assert_eq!(list.selected().unwrap().name(), "c");

        list.move_up(0);
        list.move_down(2);
        assert_eq!(names(&list), ["c", "a", "b"]);
    }

    #[test]
    fn test_removing_clips_keeps_a_valid_selection() {
        let mut list = list(&["a", "b", "c"]);
        list.select(1);
        list.remove(0);
        assert_eq!(list.selected().unwrap().name(), "b");
        list.select(1);
        list.remove(1);
        assert_eq!(list.selected().unwrap().name(), "b");
        list.remove(5);
        list.remove(0);
        assert!(list.selected().is_none() && list.is_empty());
        list.add(9, PathBuf::from("d"), info(1.0));
        assert_eq!(list.selected().unwrap().name(), "d");
    }

    #[test]
    fn test_default_export_name_is_a_valid_file_name() {
        let clip = clip(1.0);
        assert_eq!(
            default_export_name("AC/DC: Live?", &clip, "flac"),
            "AC⧸DC： Live？ (edit).flac"
        );
        assert_eq!(default_export_name("  ", &clip, "mp3"), "song (edit).mp3");
    }

    #[test]
    fn test_export_always_gets_the_extension_of_its_format() {
        let tmp = tempfile::tempdir().unwrap();
        let path = |name: &str| tmp.path().join(name);
        assert_eq!(
            with_format_extension(path("song.MP3"), "mp3"),
            path("song.MP3")
        );
        assert_eq!(
            with_format_extension(path("vol.2"), "mp3"),
            path("vol.2.mp3")
        );
        // Nobody agreed to replace "vol.2.mp3", so a file with that name is left alone.
        std::fs::write(path("vol.2.mp3"), "x").unwrap();
        assert_eq!(
            with_format_extension(path("vol.2"), "mp3"),
            path("vol.2 (2).mp3")
        );
    }

    #[test]
    fn test_unreadable_file_is_reported() {
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        let mut jobs = EditorJobs::new(Arc::new(move || flag.store(true, Ordering::SeqCst)));
        jobs.load([PathBuf::from("no/such/file.mp3")]);
        assert!(jobs.is_loading());

        let deadline = Instant::now() + Duration::from_secs(20);
        let event = loop {
            if let Some(event) = jobs.poll() {
                break event;
            }
            assert!(Instant::now() < deadline, "no event");
            thread::sleep(Duration::from_millis(2));
        };
        assert!(matches!(event, EditorEvent::Loaded { result: Err(_), .. }));
        assert!(!jobs.is_loading());
        jobs.close(Duration::from_secs(1));
    }
}
