//! The download queue: one background worker takes the waiting items in order.

use crate::downloader::{
    default_download_dir, DownloadError, DownloadEvent, DownloadRequest, Downloader,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub const PENDING: &str = "pending";
pub const DOWNLOADING: &str = "downloading";
pub const CONVERTING: &str = "converting";
pub const DONE: &str = "done";
pub const ERROR: &str = "error";
pub const CANCELLED: &str = "cancelled";

pub fn is_active_status(status: &str) -> bool {
    status == DOWNLOADING || status == CONVERTING
}

pub fn is_finished_status(status: &str) -> bool {
    status == DONE || status == ERROR || status == CANCELLED
}

static ID_COUNTER: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub id: usize,
    pub url: String,
    pub fmt: String,
    pub bitrate: String,
    /// Empty means the default music folder.
    pub output_dir: String,
    pub embed_thumbnail: bool,
    pub parse_metadata: bool,
    /// Empty until yt-dlp has read the page.
    pub title: String,
    pub status: String,
    pub percent: f64,
    pub speed: u64,
    pub eta: u64,
    pub file_path: String,
    pub error: Option<DownloadError>,
}

impl QueueItem {
    pub fn new(url: String) -> Self {
        Self {
            id: ID_COUNTER.fetch_add(1, Ordering::SeqCst),
            url,
            fmt: "mp3".to_string(),
            bitrate: "320".to_string(),
            output_dir: String::new(),
            embed_thumbnail: true,
            parse_metadata: true,
            title: String::new(),
            status: PENDING.to_string(),
            percent: 0.0,
            speed: 0,
            eta: 0,
            file_path: String::new(),
            error: None,
        }
    }

    fn set_status(&mut self, status: &str, percent: f64) {
        self.status = status.to_string();
        self.percent = percent;
        self.speed = 0;
        self.eta = 0;
    }

    fn request(&self) -> DownloadRequest {
        DownloadRequest {
            url: self.url.clone(),
            format: self.fmt.clone(),
            bitrate: self.bitrate.clone(),
            output_dir: if self.output_dir.is_empty() {
                default_download_dir()
            } else {
                PathBuf::from(&self.output_dir)
            },
            embed_thumbnail: self.embed_thumbnail,
            parse_metadata: self.parse_metadata,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct QueueCounts {
    pub total: usize,
    pub active: usize,
    pub pending: usize,
    pub done: usize,
    pub error: usize,
}

/// Called after every change, from whichever thread made it.
pub type ChangeCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    items: Vec<QueueItem>,
    /// Set and cleared under the same lock as `items`. The worker can therefore never stop
    /// right after a new item found it "still running" and left the item waiting forever.
    worker_running: bool,
    /// The running item and its own cancel flag, so a cancel never reaches the next item.
    current: Option<(usize, Arc<AtomicBool>)>,
    closing: bool,
}

struct Shared {
    state: Mutex<State>,
    downloader: Arc<dyn Downloader>,
    on_change: Option<ChangeCallback>,
}

#[derive(Clone)]
pub struct DownloadQueue {
    shared: Arc<Shared>,
}

impl DownloadQueue {
    pub fn new(downloader: Arc<dyn Downloader>, on_change: Option<ChangeCallback>) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::default(),
                downloader,
                on_change,
            }),
        }
    }

    pub fn add(&self, url: &str) -> Option<QueueItem> {
        let item = QueueItem::new(url.trim().to_string());
        self.add_item(item.clone()).then_some(item)
    }

    /// Returns false for an empty link or one that is already waiting or running.
    pub fn add_item(&self, mut item: QueueItem) -> bool {
        item.url = item.url.trim().to_string();
        if item.url.is_empty() || self.contains_unfinished(&item.url) {
            return false;
        }
        self.shared.lock().items.push(item);
        self.shared.changed();
        self.start_worker();
        true
    }

    pub fn contains_unfinished(&self, url: &str) -> bool {
        self.shared
            .lock()
            .items
            .iter()
            .any(|item| item.url == url && !is_finished_status(&item.status))
    }

    /// Takes an item off the list. A running one has to be cancelled first.
    pub fn remove(&self, item_id: usize) {
        self.shared
            .lock()
            .items
            .retain(|item| item.id != item_id || is_active_status(&item.status));
        self.shared.changed();
    }

    pub fn retry(&self, item_id: usize) {
        let failed = |item: &QueueItem| item.status == ERROR || item.status == CANCELLED;
        self.shared.update(item_id, |item| {
            if failed(item) {
                item.set_status(PENDING, 0.0);
                item.error = None;
                item.file_path.clear();
            }
        });
        self.start_worker();
    }

    pub fn clear_finished(&self) {
        self.shared
            .lock()
            .items
            .retain(|item| !is_finished_status(&item.status));
        self.shared.changed();
    }

    pub fn cancel_current(&self) {
        if let Some((_, cancel)) = &self.shared.lock().current {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Cancels the running item, starts no other, and waits for the tools to be gone.
    pub fn close(&self, limit: Duration) {
        self.shared.lock().closing = true;
        self.cancel_current();
        let deadline = Instant::now() + limit;
        while self.is_busy() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn is_busy(&self) -> bool {
        self.shared.lock().current.is_some()
    }

    pub fn items(&self) -> Vec<QueueItem> {
        self.shared.lock().items.clone()
    }

    pub fn get(&self, item_id: usize) -> Option<QueueItem> {
        self.shared
            .lock()
            .items
            .iter()
            .find(|item| item.id == item_id)
            .cloned()
    }

    pub fn counts(&self) -> QueueCounts {
        let state = self.shared.lock();
        let mut counts = QueueCounts {
            total: state.items.len(),
            ..Default::default()
        };
        for item in &state.items {
            match item.status.as_str() {
                PENDING => counts.pending += 1,
                DONE => counts.done += 1,
                ERROR => counts.error += 1,
                status if is_active_status(status) => counts.active += 1,
                _ => {}
            }
        }
        counts
    }

    fn start_worker(&self) {
        let mut state = self.shared.lock();
        let waiting = state.items.iter().any(|item| item.status == PENDING);
        if state.worker_running || state.closing || !waiting {
            return;
        }
        state.worker_running = true;
        drop(state);

        let shared = self.shared.clone();
        let started = thread::Builder::new()
            .name("download-queue".to_string())
            .spawn(move || shared.work());
        if started.is_err() {
            self.shared.lock().worker_running = false;
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        if let Some(on_change) = &self.on_change {
            on_change();
        }
    }

    fn update(&self, item_id: usize, change: impl FnOnce(&mut QueueItem)) {
        if let Some(item) = self.lock().items.iter_mut().find(|i| i.id == item_id) {
            change(item);
        }
        self.changed();
    }

    /// Picks the next waiting item. Finding none also marks the worker as stopped, all under
    /// one lock.
    fn next_job(&self) -> Option<(QueueItem, Arc<AtomicBool>)> {
        let mut state = self.lock();
        let closing = state.closing;
        let next = state
            .items
            .iter_mut()
            .find(|item| item.status == PENDING && !closing)
            .map(|item| {
                item.set_status(DOWNLOADING, 0.0);
                item.clone()
            });
        let Some(item) = next else {
            state.worker_running = false;
            return None;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        state.current = Some((item.id, cancel.clone()));
        Some((item, cancel))
    }

    fn work(&self) {
        while let Some((item, cancel)) = self.next_job() {
            self.changed();
            let result = self
                .downloader
                .download(&item.request(), &cancel, &mut |event| {
                    self.update(item.id, |item| match event {
                        DownloadEvent::Title(title) => item.title = title,
                        DownloadEvent::Downloading {
                            percent,
                            speed,
                            eta,
                        } => {
                            item.percent = percent;
                            item.speed = speed;
                            item.eta = eta;
                        }
                        DownloadEvent::Converting => item.set_status(CONVERTING, 100.0),
                    });
                });

            let mut state = self.lock();
            state.current = None;
            if let Some(item) = state.items.iter_mut().find(|i| i.id == item.id) {
                match result {
                    Ok(path) => {
                        item.set_status(DONE, 100.0);
                        item.file_path = path.to_string_lossy().into_owned();
                    }
                    Err(DownloadError::Cancelled) => item.set_status(CANCELLED, 0.0),
                    Err(error) => {
                        item.set_status(ERROR, 0.0);
                        item.error = Some(error);
                    }
                }
            }
            drop(state);
            self.changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for yt-dlp. The link decides what happens.
    struct StubDownloader;

    impl Downloader for StubDownloader {
        fn download(
            &self,
            request: &DownloadRequest,
            cancel: &AtomicBool,
            on_event: &mut dyn FnMut(DownloadEvent),
        ) -> Result<PathBuf, DownloadError> {
            on_event(DownloadEvent::Title(format!("Title of {}", request.url)));
            on_event(DownloadEvent::Downloading {
                percent: 40.0,
                speed: 2048,
                eta: 3,
            });
            if request.url.contains("wait") {
                while !cancel.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(1));
                }
                return Err(DownloadError::Cancelled);
            }
            on_event(DownloadEvent::Converting);
            if request.url.contains("private") {
                return Err(DownloadError::Private);
            }
            Ok(request.output_dir.join("song.mp3"))
        }
    }

    fn queue() -> DownloadQueue {
        DownloadQueue::new(Arc::new(StubDownloader), None)
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting: {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn status(queue: &DownloadQueue, id: usize) -> String {
        queue.get(id).map(|item| item.status).unwrap_or_default()
    }

    #[test]
    fn test_unfinished_links_are_not_added_twice() {
        let queue = queue();
        let first = queue.add(" https://youtu.be/wait1 ").unwrap();
        assert_eq!(first.url, "https://youtu.be/wait1");
        assert!(queue.add("https://youtu.be/wait1").is_none());
        assert!(queue.add("   ").is_none());
        assert_eq!(queue.counts().total, 1);

        wait_until("start", || status(&queue, first.id) == DOWNLOADING);
        queue.cancel_current();
        wait_until("cancel", || status(&queue, first.id) == CANCELLED);
        assert!(queue.add("https://youtu.be/wait1").is_some());
        queue.close(Duration::from_secs(5));
    }

    #[test]
    fn test_finished_item_has_title_and_file() {
        let queue = queue();
        let mut item = QueueItem::new("https://youtu.be/ok".to_string());
        item.output_dir = "music".to_string();
        let id = item.id;
        assert!(queue.add_item(item));
        wait_until("finish", || status(&queue, id) == DONE);

        let done = queue.get(id).unwrap();
        assert_eq!(done.title, "Title of https://youtu.be/ok");
        assert_eq!(
            PathBuf::from(done.file_path),
            PathBuf::from("music").join("song.mp3")
        );
        assert_eq!((done.percent, done.speed, done.eta), (100.0, 0, 0));
    }

    #[test]
    fn test_progress_reaches_the_item() {
        let queue = queue();
        let id = queue.add("https://youtu.be/wait").unwrap().id;
        wait_until("progress", || queue.get(id).unwrap().percent > 0.0);
        let item = queue.get(id).unwrap();
        assert_eq!((item.percent, item.speed, item.eta), (40.0, 2048, 3));
        queue.close(Duration::from_secs(5));
        assert_eq!(status(&queue, id), CANCELLED);
    }

    #[test]
    fn test_cancel_only_stops_the_running_item() {
        let queue = queue();
        let running = queue.add("https://youtu.be/wait").unwrap().id;
        let waiting = queue.add("https://youtu.be/ok").unwrap().id;
        wait_until("start", || status(&queue, running) == DOWNLOADING);
        queue.cancel_current();
        wait_until("next item", || status(&queue, waiting) == DONE);
        assert_eq!(status(&queue, running), CANCELLED);
    }

    #[test]
    fn test_waiting_item_can_be_removed_but_a_running_one_stays() {
        let queue = queue();
        let running = queue.add("https://youtu.be/wait").unwrap().id;
        let waiting = queue.add("https://youtu.be/ok").unwrap().id;
        wait_until("start", || status(&queue, running) == DOWNLOADING);
        queue.remove(waiting);
        queue.remove(running);
        assert!(queue.get(waiting).is_none());
        assert!(queue.get(running).is_some());
        queue.close(Duration::from_secs(5));
    }

    #[test]
    fn test_retry_clears_the_old_error() {
        let queue = queue();
        let id = queue.add("https://youtu.be/private").unwrap().id;
        wait_until("error", || status(&queue, id) == ERROR);
        assert_eq!(queue.get(id).unwrap().error, Some(DownloadError::Private));
        assert_eq!(queue.counts().error, 1);

        // Hold the worker with another item, so the retried one is seen while it waits.
        let blocker = queue.add("https://youtu.be/wait").unwrap().id;
        wait_until("blocker", || status(&queue, blocker) == DOWNLOADING);
        queue.retry(id);
        let retried = queue.get(id).unwrap();
        assert_eq!((retried.status.as_str(), retried.error), (PENDING, None));
        queue.cancel_current();
        wait_until("second error", || status(&queue, id) == ERROR);

        queue.clear_finished();
        assert_eq!(queue.counts().total, 0);
    }

    #[test]
    fn test_items_added_while_the_worker_stops_still_run() {
        // The old queue left an item waiting forever when it was added in the moment between
        // "nothing left to do" and "worker stopped".
        let queue = queue();
        for round in 0..2000 {
            let id = queue.add(&format!("https://youtu.be/{round}")).unwrap().id;
            wait_until("item", || status(&queue, id) == DONE);
        }
    }

    #[test]
    fn test_close_stops_the_running_item_and_starts_no_other() {
        let queue = queue();
        let running = queue.add("https://youtu.be/wait").unwrap().id;
        let waiting = queue.add("https://youtu.be/ok").unwrap().id;
        wait_until("start", || status(&queue, running) == DOWNLOADING);
        queue.close(Duration::from_secs(5));
        assert!(!queue.is_busy());
        assert_eq!(status(&queue, running), CANCELLED);
        assert_eq!(status(&queue, waiting), PENDING);
    }
}
