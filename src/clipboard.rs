//! Watches the clipboard for copied YouTube and Facebook links.

use crate::downloader::{identify_platform, trim_link};
use arboard::Clipboard;
use once_cell::sync::Lazy;
use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

static VIDEO_LINK: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"(?i)https?://(?:",
        r"(?:www\.|m\.|music\.)?(?:youtube\.com/(?:watch\?v=|shorts/|live/|embed/)|youtu\.be/)",
        r"|(?:www\.|m\.|web\.)?(?:facebook\.com/(?:watch/?\?v=|reel/|[^/\s]+/videos/|share/(?:v|r)/)|fb\.watch/)",
        r#")[a-zA-Z0-9_-]+[^\s"'<>]*"#,
    ))
    .unwrap()
});

/// Every YouTube or Facebook video link in the text, together with the name of its site.
pub fn extract_supported_urls(text: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for link in VIDEO_LINK.find_iter(text) {
        let link = trim_link(link.as_str());
        if !found.iter().any(|(known, _)| known == link) {
            found.push((link.to_string(), identify_platform(link).to_string()));
        }
    }
    found
}

pub struct ClipboardMonitor {
    enabled: Arc<AtomicBool>,
    /// Dropping the sender ends the thread at once, even in the middle of its pause.
    running: Option<Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl ClipboardMonitor {
    /// Calls `on_detected` with the link and its site, from a background thread.
    pub fn new<F>(on_detected: F, check_interval: Duration) -> Self
    where
        F: Fn(String, String) + Send + Sync + 'static,
    {
        let enabled = Arc::new(AtomicBool::new(true));
        let is_enabled = enabled.clone();
        let (running, stopped) = mpsc::channel::<()>();

        let handle = thread::spawn(move || {
            let mut watch = ClipboardWatch::default();
            loop {
                if is_enabled.load(Ordering::SeqCst) {
                    if let Some(text) = watch.changed_to(read_clipboard()) {
                        for (url, platform) in extract_supported_urls(&text) {
                            on_detected(url, platform);
                        }
                    }
                } else {
                    watch = ClipboardWatch::default();
                }
                if stopped.recv_timeout(check_interval) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });

        Self {
            enabled,
            running: Some(running),
            handle: Some(handle),
        }
    }

    pub fn set_enabled(&self, val: bool) {
        self.enabled.store(val, Ordering::SeqCst);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn stop(&mut self) {
        self.running = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for ClipboardMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_clipboard() -> Option<String> {
    let text = Clipboard::new().ok()?.get_text().ok()?;
    Some(text.trim().to_string())
}

/// Remembers the clipboard. What was copied before watching began is not news.
#[derive(Default)]
struct ClipboardWatch {
    started: bool,
    last: String,
}

impl ClipboardWatch {
    fn changed_to(&mut self, text: Option<String>) -> Option<String> {
        let was_started = std::mem::replace(&mut self.started, true);
        let text = text.filter(|text| !text.is_empty() && *text != self.last)?;
        self.last.clone_from(&text);
        was_started.then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_youtube_url() {
        let text = "Check out this song: https://www.youtube.com/watch?v=dQw4w9WgXcQ it is great";
        assert_eq!(
            extract_supported_urls(text),
            [(
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string(),
                "YouTube".to_string()
            )]
        );
        assert_eq!(
            extract_supported_urls("https://music.youtube.com/watch?v=abc").len(),
            1
        );
    }

    #[test]
    fn test_extract_facebook_url() {
        let found = extract_supported_urls("Video: https://fb.watch/xyz123456/ watch now");
        assert_eq!(
            found,
            [(
                "https://fb.watch/xyz123456/".to_string(),
                "Facebook".to_string()
            )]
        );
    }

    #[test]
    fn test_extract_several_urls_once_each() {
        let text = "https://youtu.be/one\nhttps://fb.watch/two https://youtu.be/one";
        let links: Vec<String> = extract_supported_urls(text)
            .into_iter()
            .map(|(url, _)| url)
            .collect();
        assert_eq!(links, ["https://youtu.be/one", "https://fb.watch/two"]);
    }

    #[test]
    fn test_text_around_a_link_is_not_part_of_it() {
        for text in [
            "(https://youtu.be/dQw4w9WgXcQ).",
            "[Rick](https://youtu.be/dQw4w9WgXcQ)",
            r#"<a href="https://youtu.be/dQw4w9WgXcQ">Rick</a>"#,
            "https://youtu.be/dQw4w9WgXcQ, https://youtu.be/dQw4w9WgXcQ",
        ] {
            let found = extract_supported_urls(text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].0, "https://youtu.be/dQw4w9WgXcQ", "{text}");
        }
    }

    #[test]
    fn test_unsupported_url() {
        assert!(extract_supported_urls("https://example.com/not-media").is_empty());
        assert!(extract_supported_urls("").is_empty());
    }

    #[test]
    fn test_only_text_copied_while_watching_counts() {
        let text = |t: &str| Some(t.to_string());
        let mut watch = ClipboardWatch::default();
        assert_eq!(watch.changed_to(text("copied earlier")), None);
        assert_eq!(watch.changed_to(text("copied earlier")), None);
        assert_eq!(watch.changed_to(text("new")), text("new"));
        assert_eq!(watch.changed_to(None), None);
        assert_eq!(watch.changed_to(text("new")), None);

        let mut empty_at_first = ClipboardWatch::default();
        assert_eq!(empty_at_first.changed_to(None), None);
        assert_eq!(empty_at_first.changed_to(text("first")), text("first"));
    }

    #[test]
    fn test_stop_does_not_wait_for_the_pause() {
        let mut monitor = ClipboardMonitor::new(|_, _| {}, Duration::from_secs(60));
        monitor.set_enabled(false);
        let begin = std::time::Instant::now();
        monitor.stop();
        assert!(begin.elapsed() < Duration::from_secs(10));
    }
}
