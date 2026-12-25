//! Runs ffmpeg and yt-dlp: no console window, no hang on a chatty stderr, quick cancel.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How often a running tool is checked for cancellation while it prints nothing.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How long to keep reading a pipe that a leftover grandchild still holds open.
const DRAIN_LIMIT: Duration = Duration::from_secs(2);
/// How long a cancelled tool gets to stop by itself before it is killed.
const STOP_LIMIT: Duration = Duration::from_secs(2);
const STDERR_LINES: usize = 60;
const MAX_LINE_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
pub enum ProcessError {
    /// The program could not be started.
    Start(io::Error),
    Io(io::Error),
    Cancelled,
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProcessError::Start(e) | ProcessError::Io(e) => e.fmt(f),
            ProcessError::Cancelled => f.write_str("cancelled"),
        }
    }
}

#[derive(Debug)]
pub struct Finished {
    pub status: ExitStatus,
    /// The last lines of stderr, oldest first.
    pub stderr: Vec<String>,
}

impl Finished {
    /// Why the program failed, in its own words when it said anything useful.
    pub fn reason(&self, program: &str) -> String {
        self.stderr
            .iter()
            .rev()
            .find(|line| *line != "Conversion failed!")
            .map(|line| without_origin(line).to_string())
            .unwrap_or_else(|| format!("{program}: {}", self.status))
    }
}

/// Drops the "[mp3 @ 000001f0a2b3c4d5] " that ffmpeg puts in front of some messages.
fn without_origin(line: &str) -> &str {
    match line.split_once("] ") {
        Some((origin, message)) if origin.starts_with('[') && origin.contains(" @ ") => message,
        _ => line,
    }
}

/// A command that never opens a console window, even when started from the GUI build.
pub fn background_command<S: AsRef<OsStr>>(program: S) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Runs `command` and hands every line of its stdout to `on_line`.
pub fn run_lines(
    command: &mut Command,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str),
) -> Result<Finished, ProcessError> {
    run(command, cancel, send_lines, |line| {
        on_line(String::from_utf8_lossy(line).trim_end_matches(['\r', '\n']))
    })
}

/// Runs `command` and returns everything it wrote to stdout.
pub fn run_capture(
    command: &mut Command,
    cancel: &AtomicBool,
) -> Result<(Finished, Vec<u8>), ProcessError> {
    let mut data = Vec::new();
    let finished = run(command, cancel, send_chunks, |chunk| {
        data.extend_from_slice(chunk)
    })?;
    Ok((finished, data))
}

fn run(
    command: &mut Command,
    cancel: &AtomicBool,
    send_stdout: fn(ChildStdout, SyncSender<Vec<u8>>),
    mut on_data: impl FnMut(&[u8]),
) -> Result<Finished, ProcessError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(ProcessError::Cancelled);
    }

    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut tree = ProcessTree::start(command).map_err(ProcessError::Start)?;

    // Both pipes are read on their own threads. Reading only stdout would block the tool,
    // and then us, as soon as it fills the stderr pipe.
    let (sender, receiver) = mpsc::sync_channel(256);
    if let Some(stdout) = tree.child.stdout.take() {
        thread::spawn(move || send_stdout(stdout, sender));
    }
    let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
    let stderr_reader = tree.child.stderr.take().map(|stderr| {
        let tail = stderr_tail.clone();
        thread::spawn(move || keep_tail(stderr, &tail))
    });

    let mut exited_at = None;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(ProcessError::Cancelled);
        }
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(data) => on_data(&data),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if exited_at.is_none() && tree.try_wait()?.is_some() {
                    exited_at = Some(Instant::now());
                }
                if exited_at.is_some_and(|at: Instant| at.elapsed() > DRAIN_LIMIT) {
                    break;
                }
            }
        }
    }

    let status = loop {
        if let Some(status) = tree.try_wait()? {
            break status;
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(ProcessError::Cancelled);
        }
        thread::sleep(Duration::from_millis(5));
    };
    drop(tree);

    if let Some(reader) = stderr_reader {
        let deadline = Instant::now() + DRAIN_LIMIT;
        while !reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
    }
    let stderr = stderr_tail
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain(..)
        .collect();
    Ok(Finished { status, stderr })
}

/// Reads up to and including the next line break. Overlong lines come back in pieces.
fn read_line(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    match reader
        .by_ref()
        .take(MAX_LINE_BYTES)
        .read_until(b'\n', &mut line)
    {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

fn send_lines(stdout: ChildStdout, sender: SyncSender<Vec<u8>>) {
    let mut reader = BufReader::new(stdout);
    while let Some(line) = read_line(&mut reader) {
        if sender.send(line).is_err() {
            break;
        }
    }
}

fn send_chunks(mut stdout: ChildStdout, sender: SyncSender<Vec<u8>>) {
    let mut buffer = vec![0; 64 * 1024];
    while let Ok(count) = stdout.read(&mut buffer) {
        if count == 0 || sender.send(buffer[..count].to_vec()).is_err() {
            break;
        }
    }
}

fn keep_tail(stderr: impl Read, tail: &Mutex<VecDeque<String>>) {
    let mut reader = BufReader::new(stderr);
    while let Some(line) = read_line(&mut reader) {
        let text = String::from_utf8_lossy(&line).trim().to_string();
        if text.is_empty() {
            continue;
        }
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        if tail.len() == STDERR_LINES {
            tail.pop_front();
        }
        tail.push_back(text);
    }
}

/// A started program together with everything it starts. Dropping it stops them all.
struct ProcessTree {
    child: Child,
    reaped: bool,
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl ProcessTree {
    fn start(command: &mut Command) -> io::Result<Self> {
        let child = command.spawn()?;
        Ok(Self {
            #[cfg(windows)]
            job: job::Job::holding(&child),
            child,
            reaped: false,
        })
    }

    fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError> {
        let status = self.child.try_wait().map_err(ProcessError::Io)?;
        self.reaped |= status.is_some();
        Ok(status)
    }

    #[cfg(unix)]
    fn ask_to_stop(&mut self) {
        // yt-dlp stops its own ffmpeg on SIGINT, a plain kill would leave that one running.
        if let Ok(pid) = libc::pid_t::try_from(self.child.id()) {
            // SAFETY: the child has not been reaped yet, so the pid still belongs to it.
            unsafe { libc::kill(pid, libc::SIGINT) };
        }
        let deadline = Instant::now() + STOP_LIMIT;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.stop_all(STOP_LIMIT);
        }
        if self.reaped {
            return;
        }
        #[cfg(unix)]
        self.ask_to_stop();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
mod job {
    use std::ffi::c_void;
    use std::mem;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr;
    use std::thread;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// A Windows job object. Closing its last handle stops every process inside, so the
    /// tools also end when this app is killed or closed with Ctrl+C.
    pub struct Job(HANDLE);

    impl Job {
        pub fn holding(child: &Child) -> Option<Self> {
            // SAFETY: plain Win32 calls. The handles are valid for the whole block and the
            // limit struct matches the information class passed next to it.
            unsafe {
                let handle = CreateJobObjectW(ptr::null(), ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Self(handle);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let limited = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    ptr::from_ref(&limits).cast::<c_void>(),
                    mem::size_of_val(&limits) as u32,
                );
                if limited == 0 || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0 {
                    return None;
                }
                Some(job)
            }
        }

        /// Stops every process in the job and waits until they are gone, so the files they
        /// had open can be deleted.
        pub fn stop_all(&self, limit: Duration) {
            // SAFETY: the job handle stays open until `self` is dropped.
            unsafe { TerminateJobObject(self.0, 1) };
            let deadline = Instant::now() + limit;
            while self.running() > 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }

        fn running(&self) -> u32 {
            // SAFETY: the struct matches the information class and its size is passed along.
            unsafe {
                let mut usage: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = mem::zeroed();
                let ok = QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    ptr::from_mut(&mut usage).cast::<c_void>(),
                    mem::size_of_val(&usage) as u32,
                    ptr::null_mut(),
                );
                if ok == 0 {
                    0
                } else {
                    usage.ActiveProcesses
                }
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateJobObjectW and is closed only here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished(stderr: &[&str]) -> Finished {
        Finished {
            status: ExitStatus::default(),
            stderr: stderr.iter().map(|line| line.to_string()).collect(),
        }
    }

    #[test]
    fn test_reason_is_the_last_useful_line() {
        let full_disk = finished(&[
            "[out#0/mp3 @ 000001f0a2b3c4d5] Error writing trailer: No space left on device",
            "Conversion failed!",
        ]);
        assert_eq!(
            full_disk.reason("ffmpeg"),
            "Error writing trailer: No space left on device"
        );
        assert_eq!(
            finished(&["[generic] kept as it is"]).reason("yt-dlp"),
            "[generic] kept as it is"
        );
        assert!(finished(&[]).reason("ffmpeg").starts_with("ffmpeg: "));
    }

    #[test]
    fn test_long_output_keeps_only_the_end() {
        let text: String = (0..1000).map(|i| format!("line {i}\r\n")).collect();
        let tail = Mutex::new(VecDeque::new());
        keep_tail(text.as_bytes(), &tail);
        let tail = tail.into_inner().unwrap();
        assert_eq!(tail.len(), STDERR_LINES);
        assert_eq!(tail.back().unwrap(), "line 999");
    }

    #[test]
    fn test_missing_program_is_a_start_error() {
        let mut command = background_command("no-such-program-anywhere");
        let result = run_lines(&mut command, &AtomicBool::new(false), |_| {});
        assert!(matches!(result, Err(ProcessError::Start(_))));
    }
}
