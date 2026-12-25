//! Opens files and folders with the system's own programs, and plays previews.

use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;
use std::time::Instant;

const PLAYABLE_EXTENSIONS: [&str; 4] = ["mp3", "m4a", "wav", "flac"];

/// Shows a file in the system's file manager, or opens the folder itself. A path that is
/// gone opens its parent folder. Returns false when there is nothing to show.
pub fn open_path_in_explorer<P: AsRef<Path>>(path: P) -> bool {
    let Some(path) = absolute(path.as_ref()) else {
        return false;
    };
    if path.is_file() {
        reveal_file(&path)
    } else if path.is_dir() {
        open_folder(&path)
    } else {
        path.parent()
            .is_some_and(|parent| parent.is_dir() && open_folder(parent))
    }
}

/// Plays an audio file in the user's default player. Returns false when the file is gone.
pub fn play_audio_file<P: AsRef<Path>>(path: P) -> bool {
    let Some(path) = absolute(path.as_ref()) else {
        return false;
    };
    let playable = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| PLAYABLE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
    playable && path.is_file() && open_with_default_app(&path)
}

fn absolute(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    std::path::absolute(path).ok()
}

#[cfg(windows)]
fn reveal_file(file: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    Command::new("explorer")
        .raw_arg(select_argument(file))
        .spawn()
        .is_ok()
}

/// Explorer only understands the quotes around the path itself. The usual quoting puts them
/// around the whole argument, and Explorer then opens Documents instead.
#[cfg(windows)]
fn select_argument(file: &Path) -> std::ffi::OsString {
    let mut argument = std::ffi::OsString::from("/select,\"");
    argument.push(file);
    argument.push("\"");
    argument
}

#[cfg(windows)]
fn open_folder(folder: &Path) -> bool {
    // With the trailing separator, "song" can never be taken for a "song.exe" next to it.
    open_with_default_app(&folder.join(""))
}

/// Hands the path to Windows as it is. Going through `cmd /c start` would run whatever
/// follows an `&` in a file name.
#[cfg(windows)]
fn open_with_default_app(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Documented as "greater than 32 means success".
    result as isize > 32
}

#[cfg(target_os = "macos")]
fn reveal_file(file: &Path) -> bool {
    launch(Command::new("open").arg("-R").arg(file))
}

#[cfg(target_os = "macos")]
fn open_folder(folder: &Path) -> bool {
    open_with_default_app(folder)
}

#[cfg(target_os = "macos")]
fn open_with_default_app(path: &Path) -> bool {
    launch(Command::new("open").arg(path))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn reveal_file(file: &Path) -> bool {
    file.parent().is_some_and(open_folder)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn open_folder(folder: &Path) -> bool {
    open_with_default_app(folder)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn open_with_default_app(path: &Path) -> bool {
    launch(Command::new("xdg-open").arg(path))
}

#[cfg(not(windows))]
fn launch(command: &mut Command) -> bool {
    match command.spawn() {
        Ok(mut child) => {
            // Collect the exit status, otherwise a zombie stays until the app closes.
            std::thread::spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

/// Plays a WAV file inside the app, with a position for the playhead.
#[derive(Default)]
pub struct AudioPlayer {
    playing: Option<Playing>,
}

struct Playing {
    started: Instant,
    length: f64,
    #[cfg(not(windows))]
    child: std::process::Child,
}

impl AudioPlayer {
    /// Starts playing and returns at once. `length` is the duration of the file in seconds.
    pub fn play(&mut self, wav: &Path, length: f64) -> bool {
        self.stop();
        self.playing = start_playing(wav, length);
        self.playing.is_some()
    }

    /// Seconds played so far, or None when stopped or finished.
    pub fn position(&mut self) -> Option<f64> {
        let playing = self.playing.as_mut()?;
        let elapsed = playing.started.elapsed().as_secs_f64();
        #[cfg(windows)]
        let finished = elapsed >= playing.length;
        #[cfg(not(windows))]
        let finished = !matches!(playing.child.try_wait(), Ok(None));
        if finished {
            self.playing = None;
            return None;
        }
        Some(elapsed.min(playing.length))
    }

    pub fn stop(&mut self) {
        if let Some(playing) = self.playing.take() {
            stop_playing(playing);
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn start_playing(wav: &Path, length: f64) -> Option<Playing> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};

    let file: Vec<u16> = wav.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path is NUL-terminated and outlives the call.
    let ok = unsafe {
        PlaySoundW(
            file.as_ptr(),
            ptr::null_mut(),
            SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
        )
    };
    (ok != 0).then(|| Playing {
        started: Instant::now(),
        length,
    })
}

#[cfg(windows)]
fn stop_playing(_playing: Playing) {
    use std::ptr;
    use windows_sys::Win32::Media::Audio::PlaySoundW;
    // SAFETY: a null name stops the current sound, no pointer is read.
    unsafe { PlaySoundW(ptr::null(), ptr::null_mut(), 0) };
}

#[cfg(not(windows))]
fn start_playing(wav: &Path, length: f64) -> Option<Playing> {
    #[cfg(target_os = "macos")]
    const PLAYERS: &[&[&str]] = &[&["afplay"]];
    #[cfg(not(target_os = "macos"))]
    const PLAYERS: &[&[&str]] = &[
        &["paplay"],
        &["pw-play"],
        &["aplay", "-q"],
        &["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet"],
    ];
    PLAYERS.iter().find_map(|player| {
        let child = crate::process::background_command(player[0])
            .args(&player[1..])
            .arg(wav)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        Some(Playing {
            started: Instant::now(),
            length,
            child,
        })
    })
}

#[cfg(not(windows))]
fn stop_playing(mut playing: Playing) {
    let _ = playing.child.kill();
    let _ = playing.child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_missing_paths_are_reported_instead_of_opened() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!open_path_in_explorer(""));
        assert!(!open_path_in_explorer(
            tmp.path().join("no").join("such.mp3")
        ));
        assert!(!play_audio_file(""));
        assert!(!play_audio_file(tmp.path().join("missing.mp3")));
    }

    #[test]
    fn test_only_audio_files_are_played() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("song.bat");
        std::fs::write(&script, "exit").unwrap();
        assert!(!play_audio_file(&script));
    }

    #[cfg(windows)]
    #[test]
    fn test_explorer_argument_quotes_only_the_path() {
        let argument = select_argument(Path::new(r"C:\Nhạc của tôi\a, b & c.mp3"));
        assert_eq!(argument, r#"/select,"C:\Nhạc của tôi\a, b & c.mp3""#);
    }
}
