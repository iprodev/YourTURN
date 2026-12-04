//! A tiny logger that keeps recent lines in memory (for the GUI), can echo
//! them to stderr (for the CLI) and can write them to a file per day (for
//! servers). Messages from the protocol libraries are limited to warnings
//! unless verbose mode is on.
//!
//! Text that came from the network (a user name, a library's description of
//! a malformed packet) can't forge log lines or steer a terminal: control
//! characters are escaped. A flood of such messages can't fill the log
//! either: see [`Throttle`].

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use jiff::civil::Date;
use log::{Level, LevelFilter, Log, Metadata, Record};

/// Maximum number of lines kept in memory.
pub const MAX_LINES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Position in the log: the [`generation`] right after it was added.
    pub seq: u64,
    /// Local time, `HH:MM:SS`.
    pub time: String,
    pub level: Level,
    pub message: String,
}

/// What changed in the log since an earlier [`generation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogDelta {
    pub generation: u64,
    /// The earlier copy can't be extended (the log was cleared, or lines the
    /// caller never saw were already dropped): `lines` holds the whole log.
    pub reset: bool,
    /// New lines, oldest first.
    pub lines: Vec<LogLine>,
}

impl LogLine {
    pub fn to_text(&self) -> String {
        format!("{} {:<5} {}", self.time, self.level, self.message)
    }
}

struct Buffer {
    lines: VecDeque<LogLine>,
    /// Incremented on every change so readers can cheaply detect updates.
    generation: u64,
    /// Generation of the last [`clear`].
    cleared_at: u64,
}

type Listener = Box<dyn Fn() + Send + Sync>;

struct Logger {
    buffer: Mutex<Buffer>,
    echo: AtomicBool,
    verbose: AtomicBool,
    listener: Mutex<Option<Listener>>,
    file: Mutex<Option<DailyFile>>,
    /// Limits what the protocol libraries can write.
    libraries: Throttle,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

fn logger() -> &'static Logger {
    LOGGER.get_or_init(|| Logger {
        buffer: Mutex::new(Buffer {
            lines: VecDeque::with_capacity(256),
            generation: 0,
            cleared_at: 0,
        }),
        echo: AtomicBool::new(false),
        verbose: AtomicBool::new(false),
        listener: Mutex::new(None),
        file: Mutex::new(None),
        libraries: Throttle::new(LIBRARY_BURST, LIBRARY_WINDOW),
    })
}

/// The protocol libraries report every packet they can't parse. Anyone can
/// send such packets, so only this many of their messages are kept per
/// [`LIBRARY_WINDOW`]; the next kept one says how many were left out.
const LIBRARY_BURST: u32 = 5;
const LIBRARY_WINDOW: Duration = Duration::from_secs(60);

/// Longest message kept, in characters.
const MAX_MESSAGE_CHARS: usize = 2000;
/// Longest piece of network-supplied text shown inside a message.
const MAX_PRINTABLE_CHARS: usize = 96;
/// Daily log files older than this are deleted.
pub const KEEP_LOG_DAYS: i64 = 14;

/// Lets `burst` events through per `window` and counts the rest, so a
/// repeated event (a rejected login, a refused connection) can be logged
/// without letting whoever causes it fill the log.
pub struct Throttle {
    burst: u32,
    window: Duration,
    state: Mutex<ThrottleState>,
}

struct ThrottleState {
    window_start: Option<Instant>,
    used: u32,
    skipped: u64,
}

impl Throttle {
    pub const fn new(burst: u32, window: Duration) -> Self {
        Self {
            burst,
            window,
            state: Mutex::new(ThrottleState {
                window_start: None,
                used: 0,
                skipped: 0,
            }),
        }
    }

    /// `Some(n)`: log this event; `n` earlier ones were left out since the
    /// last logged one. `None`: leave it out.
    pub fn check(&self) -> Option<u64> {
        let mut state = lock(&self.state);
        let now = Instant::now();
        if state
            .window_start
            .is_none_or(|start| now.duration_since(start) >= self.window)
        {
            state.window_start = Some(now);
            state.used = 0;
        }
        if state.used < self.burst {
            state.used += 1;
            Some(std::mem::take(&mut state.skipped))
        } else {
            state.skipped += 1;
            None
        }
    }
}

/// Text from the network (a user name), made safe to show inside a log
/// message: one line, no control characters, not too long.
pub fn printable(text: &str) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == MAX_PRINTABLE_CHARS {
            out.push('…');
            break;
        }
        push_escaped(&mut out, c, false);
    }
    out
}

/// Whether `c` could change how other text is displayed: control
/// characters and the Unicode direction overrides.
fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn push_escaped(out: &mut String, c: char, keep_newlines: bool) {
    match c {
        // A continuation line is indented, so it can't pass for a new entry.
        '\n' if keep_newlines => out.push_str("\n    "),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push(' '),
        c if is_unsafe(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
        c => out.push(c),
    }
}

/// A whole message. Our own messages may have several lines; text from the
/// libraries is kept on one.
fn clean(message: &str, own: bool) -> String {
    let message = message.trim_end_matches(['\n', '\r']);
    let mut out = String::with_capacity(message.len());
    for (i, c) in message.chars().enumerate() {
        if i == MAX_MESSAGE_CHARS {
            out.push('…');
            break;
        }
        push_escaped(&mut out, c, own);
    }
    out
}

/// A log file per day: `yourturn-2026-12-02.log`.
struct DailyFile {
    dir: PathBuf,
    day: Date,
    file: File,
}

impl DailyFile {
    fn open(dir: &Path, day: Date) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(log_file_name(day)))?;
        remove_old_logs(dir, day);
        Ok(Self {
            dir: dir.to_owned(),
            day,
            file,
        })
    }

    fn write(&mut self, now: &jiff::Zoned, line: &str) -> io::Result<()> {
        let day = now.date();
        if day != self.day {
            *self = Self::open(&self.dir, day)?;
        }
        writeln!(self.file, "{line}")
    }
}

pub fn log_file_name(day: Date) -> String {
    // A date prints as 2026-12-02.
    format!("yourturn-{day}.log")
}

/// Deletes daily log files older than [`KEEP_LOG_DAYS`]. Other files in the
/// directory are left alone.
fn remove_old_logs(dir: &Path, today: Date) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let day = name
            .to_str()
            .and_then(|n| n.strip_prefix("yourturn-"))
            .and_then(|n| n.strip_suffix(".log"))
            .and_then(|d| d.parse::<Date>().ok());
        let oldest_kept = today.saturating_sub(jiff::Span::new().days(KEEP_LOG_DAYS));
        if day.is_some_and(|day| day < oldest_kept) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Also writes every line to a file per day in `dir`; `None` stops that.
pub fn set_log_dir(dir: Option<&Path>) -> io::Result<()> {
    let file = match dir {
        Some(dir) => Some(DailyFile::open(dir, jiff::Zoned::now().date())?),
        None => None,
    };
    *lock(&logger().file) = file;
    Ok(())
}

/// Installs the logger (idempotent).
///
/// * `echo` – also print every line to stderr (CLI mode).
/// * `verbose` – include debug output and library info messages.
pub fn init(echo: bool, verbose: bool) {
    let l = logger();
    l.echo.store(echo, Ordering::Relaxed);
    l.verbose.store(verbose, Ordering::Relaxed);
    // Ignore the error if a logger is already installed (e.g. in tests).
    let _ = log::set_logger(l);
    log::set_max_level(if verbose {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    });
}

/// Registers a callback invoked after each new line (the GUI uses it to
/// request a repaint).
pub fn set_listener(listener: impl Fn() + Send + Sync + 'static) {
    *lock(&logger().listener) = Some(Box::new(listener));
}

/// Current generation counter; changes whenever lines are added or cleared.
pub fn generation() -> u64 {
    lock(&logger().buffer).generation
}

/// A copy of the buffered lines together with the generation they belong to.
pub fn snapshot() -> (u64, Vec<LogLine>) {
    let buffer = lock(&logger().buffer);
    (buffer.generation, buffer.lines.iter().cloned().collect())
}

/// The lines added after generation `since`, so a reader can keep its copy
/// up to date without copying the whole log every time.
pub fn since(since: u64) -> LogDelta {
    let buffer = lock(&logger().buffer);
    let generation = buffer.generation;
    if since == generation {
        return LogDelta {
            generation,
            reset: false,
            lines: Vec::new(),
        };
    }
    let oldest = buffer.lines.front().map_or(generation, |l| l.seq);
    // Lines between `since` and the oldest kept one were dropped unseen.
    let missed = buffer.lines.len() == MAX_LINES && oldest > since + 1;
    let reset = since > generation || buffer.cleared_at > since || missed;
    let lines = buffer
        .lines
        .iter()
        .filter(|l| reset || l.seq > since)
        .cloned()
        .collect();
    LogDelta {
        generation,
        reset,
        lines,
    }
}

/// All buffered lines as plain text.
pub fn text() -> String {
    let buffer = lock(&logger().buffer);
    buffer
        .lines
        .iter()
        .map(LogLine::to_text)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn clear() {
    let mut buffer = lock(&logger().buffer);
    buffer.lines.clear();
    buffer.generation += 1;
    buffer.cleared_at = buffer.generation;
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// YourTURN itself, including the Android bridge (`yourturn_android`).
fn is_own_target(target: &str) -> bool {
    target.starts_with("yourturn")
}

/// The STUN/TURN protocol libraries; their warnings are relevant to users.
fn is_protocol_target(target: &str) -> bool {
    let krate = target.split("::").next().unwrap_or_default();
    matches!(krate, "turn" | "stun" | "webrtc_util")
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let verbose = self.verbose.load(Ordering::Relaxed);
        let target = metadata.target();
        let max = if is_own_target(target) {
            if verbose {
                Level::Debug
            } else {
                Level::Info
            }
        } else if is_protocol_target(target) {
            if verbose {
                Level::Info
            } else {
                Level::Warn
            }
        } else if verbose {
            // Windowing/graphics libraries are noisy; keep them quiet.
            Level::Warn
        } else {
            Level::Error
        };
        metadata.level() <= max
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let own = is_own_target(record.target());
        let mut skipped = 0;
        if !own && !self.verbose.load(Ordering::Relaxed) {
            match self.libraries.check() {
                Some(n) => skipped = n,
                None => return,
            }
        }
        let now = jiff::Zoned::now();
        let mut message = clean(&record.args().to_string(), own);
        if !own {
            let crate_name = record.target().split("::").next().unwrap_or_default();
            message = format!("[{crate_name}] {message}");
            if skipped > 0 {
                message.push_str(&format!(" (+{skipped} more library messages not shown)"));
            }
        }

        let echo = self.echo.load(Ordering::Relaxed);
        let mut file = lock(&self.file);
        if echo || file.is_some() {
            let line = format!(
                "{} {:<5} {}",
                now.strftime("%Y-%m-%d %H:%M:%S"),
                record.level(),
                message
            );
            if echo {
                let _ = writeln!(std::io::stderr().lock(), "{line}");
            }
            if let Some(sink) = file.as_mut() {
                if let Err(e) = sink.write(&now, &line) {
                    let dir = sink.dir.display().to_string();
                    *file = None;
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "Could not write the log file in {dir}: {e}. Log files are off."
                    );
                }
            }
        }
        drop(file);

        {
            let mut buffer = lock(&self.buffer);
            if buffer.lines.len() >= MAX_LINES {
                buffer.lines.pop_front();
            }
            buffer.generation += 1;
            let seq = buffer.generation;
            buffer.lines.push_back(LogLine {
                seq,
                time: now.strftime("%H:%M:%S").to_string(),
                level: record.level(),
                message,
            });
        }

        if let Some(listener) = lock(&self.listener).as_ref() {
            listener();
        }
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_text_cannot_forge_lines_or_steer_the_terminal() {
        let name = "mallory\n12:00:00 INFO  New relay session\r\x1b[2J\u{202e}x\u{7}";
        let shown = printable(name);
        assert_eq!(
            shown,
            "mallory\\n12:00:00 INFO  New relay session\\r\\u{1b}[2J\\u{202e}x\\u{7}"
        );
        assert!(!shown.chars().any(is_unsafe));
        // Ordinary text is left alone, in any script.
        assert_eq!(printable("علی‌رضا 🙂 \"q\""), "علی‌رضا 🙂 \"q\"");
        // Long names are cut.
        let long = printable(&"x".repeat(5000));
        assert_eq!(long.chars().count(), MAX_PRINTABLE_CHARS + 1);
        assert!(long.ends_with('…'));

        // A library's message stays on one line; ours may continue, indented.
        assert_eq!(
            clean("bad packet\nfrom \x1b[31mx", false),
            "bad packet\\nfrom \\u{1b}[31mx"
        );
        assert_eq!(clean("first\nsecond\n", true), "first\n    second");
        assert_eq!(
            clean(&"y".repeat(9000), true).chars().count(),
            MAX_MESSAGE_CHARS + 1
        );
    }

    #[test]
    fn a_flood_is_counted_instead_of_logged() {
        let throttle = Throttle::new(3, Duration::from_millis(200));
        let passed: Vec<_> = (0..10).map(|_| throttle.check()).collect();
        assert_eq!(&passed[..3], [Some(0), Some(0), Some(0)]);
        assert!(passed[3..].iter().all(Option::is_none));
        std::thread::sleep(Duration::from_millis(250));
        // The next one says what was left out.
        assert_eq!(throttle.check(), Some(7));
        assert_eq!(throttle.check(), Some(0));
    }

    #[test]
    fn daily_files_are_written_and_old_ones_removed() {
        let dir = std::env::temp_dir().join(format!("yourturn-logs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let today = jiff::Zoned::now().date();
        let days_ago = |days: i64| today.saturating_sub(jiff::Span::new().days(days));
        let old = dir.join(log_file_name(days_ago(KEEP_LOG_DAYS + 1)));
        let recent = dir.join(log_file_name(days_ago(KEEP_LOG_DAYS)));
        let other = dir.join("notes.txt");
        for file in [&old, &recent, &other] {
            fs::write(file, "x").unwrap();
        }

        init(false, false);
        set_log_dir(Some(&dir)).unwrap();
        log::info!("written to the daily file");
        set_log_dir(None).unwrap();
        log::info!("not written any more");

        let text = fs::read_to_string(dir.join(log_file_name(today))).unwrap();
        assert!(text.contains("INFO  written to the daily file"), "{text}");
        assert!(!text.contains("not written any more"));
        assert!(!old.exists(), "older than {KEEP_LOG_DAYS} days");
        assert!(recent.exists() && other.exists());
        // A directory that can't be made is reported, not ignored.
        assert!(set_log_dir(Some(&other.join("sub"))).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn buffers_lines_and_filters_libraries() {
        init(false, false);
        let before = generation();
        log::info!("hello from test");
        log::info!(target: "yourturn_android", "from the android bridge");
        log::info!(target: "turn::server", "noisy library info");
        log::warn!(target: "turn::server", "library warning");
        log::warn!(target: "winit::platform", "windowing noise");
        let (generation, lines) = snapshot();
        assert!(generation > before);
        let text: Vec<_> = lines.iter().map(|l| l.message.as_str()).collect();
        assert!(text.contains(&"hello from test"));
        assert!(text.contains(&"from the android bridge"));
        assert!(!text.iter().any(|t| t.contains("noisy library info")));
        assert!(!text.iter().any(|t| t.contains("windowing noise")));
        assert!(text.contains(&"[turn] library warning"));

        // Only new lines (other tests may log at the same time), then a
        // reset after clearing.
        let before = super::generation();
        log::info!("first new line");
        log::info!("second new line");
        let delta = since(before);
        assert!(!delta.reset);
        assert!(delta.lines.iter().all(|l| l.seq > before));
        let new: Vec<_> = delta
            .lines
            .iter()
            .map(|l| l.message.as_str())
            .filter(|m| m.ends_with("new line"))
            .collect();
        assert_eq!(new, ["first new line", "second new line"]);
        let unchanged = since(delta.generation);
        assert!(unchanged.lines.iter().all(|l| l.seq > delta.generation));
        clear();
        log::info!("after clearing");
        let delta = since(delta.generation);
        assert!(delta.reset);
        assert!(delta.lines.iter().any(|l| l.message == "after clearing"));
        assert!(since(u64::MAX).reset);
    }
}
