//! File helpers: safe names, temporary work folders, and outputs that only take their
//! final name once they are complete.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// Leaves room for " (2).flac" within the 255-byte limit of common file systems.
const MAX_STEM_BYTES: usize = 200;

/// Turns a video title into a file name (without extension) that every system accepts.
pub fn safe_file_stem(title: &str) -> String {
    let replaced: String = title
        .chars()
        .map(|c| match c {
            '/' => '⧸',
            '\\' => '⧹',
            ':' => '：',
            '*' => '＊',
            '?' => '？',
            '"' => '＂',
            '<' => '＜',
            '>' => '＞',
            '|' => '｜',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();

    let mut stem = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = stem.len().min(MAX_STEM_BYTES);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    stem.truncate(end);

    // Windows drops trailing dots and spaces, and a leading dot hides the file elsewhere.
    let stem = stem
        .trim_start_matches(['.', ' '])
        .trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        "audio".to_string()
    } else if is_reserved_on_windows(stem) {
        format!("_{stem}")
    } else {
        stem.to_string()
    }
}

fn is_reserved_on_windows(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem).trim_end();
    let upper = base.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.ends_with(|c: char| ('1'..='9').contains(&c)))
}

/// `dir/stem.ext`, or `dir/stem (2).ext` and so on when that name is already used.
pub fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut number = 2;
    while fs::symlink_metadata(&path).is_ok() {
        path = dir.join(format!("{stem} ({number}).{ext}"));
        number += 1;
    }
    path
}

/// Whether both paths lead to the same existing file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// An output file while it is being written. It is deleted again unless `save_as` runs, so
/// a failed or cancelled job never leaves a broken file and never damages an existing one.
pub struct PartialFile {
    path: PathBuf,
    saved: bool,
}

impl PartialFile {
    /// Picks an unused name in `dir`, which must be on the same drive as the final file.
    pub fn new(dir: &Path, ext: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(1);
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let stem = format!(".media-to-mp3-{}-{number}.part", std::process::id());
        Self {
            path: free_path(dir, &stem, ext),
            saved: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn save_as(mut self, target: &Path) -> io::Result<()> {
        fs::rename(&self.path, target)?;
        self.saved = true;
        Ok(())
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.saved {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A private temporary folder, deleted with everything in it when dropped.
pub struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    pub fn new() -> io::Result<Self> {
        let dir = tempfile::Builder::new().prefix("media-to-mp3-").tempdir()?;
        Ok(Self { path: dir.keep() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        // Windows refuses to delete a file that a virus scanner still has open.
        for _ in 0..10 {
            if fs::remove_dir_all(&self.path).is_ok() || !self.path.exists() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_file_stem_keeps_titles_readable() {
        assert_eq!(
            safe_file_stem("SƠN TÙNG M-TP - Nơi Này Có Anh"),
            "SƠN TÙNG M-TP - Nơi Này Có Anh"
        );
        assert_eq!(
            safe_file_stem("AC/DC: \"Live\" <1991> | what?*"),
            "AC⧸DC： ＂Live＂ ＜1991＞ ｜ what？＊"
        );
        assert_eq!(safe_file_stem("a\tb\r\n  c"), "a b c");
        assert_eq!(safe_file_stem("...To be continued..."), "To be continued");
    }

    #[test]
    fn test_safe_file_stem_never_returns_an_unusable_name() {
        assert_eq!(safe_file_stem(""), "audio");
        assert_eq!(safe_file_stem(" .. "), "audio");
        assert_eq!(safe_file_stem("con"), "_con");
        assert_eq!(safe_file_stem("LPT1.mix"), "_LPT1.mix");
        assert_eq!(safe_file_stem("Concert"), "Concert");

        let long = safe_file_stem(&"ế".repeat(500));
        assert!(long.len() <= MAX_STEM_BYTES);
        assert!(long.chars().all(|c| c == 'ế'));
    }

    #[test]
    fn test_free_path_never_reuses_a_name() {
        let tmp = tempfile::tempdir().unwrap();
        let first = free_path(tmp.path(), "Bài hát", "mp3");
        assert_eq!(first, tmp.path().join("Bài hát.mp3"));

        fs::write(&first, "1").unwrap();
        let second = free_path(tmp.path(), "Bài hát", "mp3");
        assert_eq!(second, tmp.path().join("Bài hát (2).mp3"));

        fs::write(&second, "2").unwrap();
        assert_eq!(
            free_path(tmp.path(), "Bài hát", "mp3"),
            tmp.path().join("Bài hát (3).mp3")
        );
    }

    #[test]
    fn test_same_file_sees_through_different_spellings() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("song.mp3");
        fs::write(&file, "x").unwrap();
        fs::create_dir(tmp.path().join("sub")).unwrap();

        let detour = tmp.path().join("sub").join("..").join("song.mp3");
        assert!(same_file(&file, &detour));
        assert!(!same_file(&file, &tmp.path().join("other.mp3")));
    }

    #[test]
    fn test_partial_file_disappears_unless_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("song.mp3");
        fs::write(&target, "old").unwrap();

        let abandoned = PartialFile::new(tmp.path(), "mp3");
        fs::write(abandoned.path(), "half").unwrap();
        drop(abandoned);
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);

        let finished = PartialFile::new(tmp.path(), "mp3");
        assert_eq!(finished.path().extension().unwrap(), "mp3");
        fs::write(finished.path(), "new").unwrap();
        finished.save_as(&target).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn test_work_dir_is_removed_with_its_files() {
        let work = WorkDir::new().unwrap();
        let path = work.path().to_path_buf();
        fs::write(path.join("audio.webm"), "x").unwrap();
        drop(work);
        assert!(!path.exists());
    }
}
