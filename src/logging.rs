//! A tiny logger that keeps recent lines in memory (for the GUI) and can echo
//! them to stderr (for the CLI). Messages from the protocol libraries are
//! limited to warnings unless verbose mode is on.

use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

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
    })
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
        let now = chrono::Local::now();
        let mut message = record.args().to_string();
        if !is_own_target(record.target()) {
            let crate_name = record.target().split("::").next().unwrap_or_default();
            message = format!("[{crate_name}] {message}");
        }

        if self.echo.load(Ordering::Relaxed) {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(
                err,
                "{} {:<5} {}",
                now.format("%Y-%m-%d %H:%M:%S"),
                record.level(),
                message
            );
        }

        {
            let mut buffer = lock(&self.buffer);
            if buffer.lines.len() >= MAX_LINES {
                buffer.lines.pop_front();
            }
            buffer.generation += 1;
            let seq = buffer.generation;
            buffer.lines.push_back(LogLine {
                seq,
                time: now.format("%H:%M:%S").to_string(),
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
