//! Lightweight rotating session log (`session.log` / `session.prev.log`).
//!
//! Release builds use `#![windows_subsystem = "windows"]`, which hides stdout/stderr.
//! This logger writes discrete lifecycle, bridge, radar, audio, mod-install, and periodic
//! health events asynchronously on a dedicated low-overhead thread (capped at 4 MiB).

use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_LOG_BYTES: usize = 4 * 1024 * 1024;
const CHANNEL_CAP: usize = 256;

struct Logger {
    tx: SyncSender<LogEntry>,
    dir: PathBuf,
    path: PathBuf,
    started_at: Instant,
}

struct LogEntry {
    line: String,
    flush_now: bool,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub(crate) fn init() {
    let _ = LOGGER.get_or_init(|| {
        let dir = default_log_dir();
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("session.log");
        let prev = dir.join("session.prev.log");
        if path.is_file() {
            let _ = fs::remove_file(&prev);
            let _ = fs::rename(&path, &prev);
        }

        let (tx, rx) = mpsc::sync_channel::<LogEntry>(CHANNEL_CAP);
        let writer_path = path.clone();
        let _ = thread::Builder::new()
            .name("session-log".to_owned())
            .spawn(move || writer_loop(&writer_path, rx));

        let logger = Logger {
            tx,
            dir,
            path,
            started_at: Instant::now(),
        };
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = logger.tx.try_send(LogEntry {
            line: format!(
                "[0.000s] BOOT version={} unix={} log={}",
                env!("CARGO_PKG_VERSION"),
                unix,
                logger.path.display()
            ),
            flush_now: true,
        });
        logger
    });
}

pub(crate) fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info
            .location()
            .map_or_else(|| "unknown".to_owned(), |l| format!("{}:{}", l.file(), l.line()));
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_owned()
        };
        error("PANIC", &format!("{loc} | {msg}"));
        // Also append synchronously in case the process exits before the writer thread drains.
        if let Some(logger) = LOGGER.get()
            && let Ok(mut f) = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&logger.path)
        {
            let _ = writeln!(f, "[PANIC] {loc} | {msg}");
            let _ = f.flush();
        }
        prev(info);
    }));
}

pub(crate) fn log_dir() -> PathBuf {
    LOGGER
        .get()
        .map(|l| l.dir.clone())
        .unwrap_or_else(default_log_dir)
}

pub(crate) fn info(tag: &str, msg: &str) {
    emit(tag, msg, false);
}

pub(crate) fn warn(tag: &str, msg: &str) {
    emit(&format!("{tag} WARN"), msg, true);
}

pub(crate) fn error(tag: &str, msg: &str) {
    emit(&format!("{tag} ERR"), msg, true);
}

fn emit(tag: &str, msg: &str, flush_now: bool) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let elapsed = logger.started_at.elapsed().as_secs_f64();
    let clean: String = msg
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    let _ = logger.tx.try_send(LogEntry {
        line: format!("[{elapsed:.3}s] {tag} | {clean}"),
        flush_now,
    });
}

fn writer_loop(path: &Path, rx: mpsc::Receiver<LogEntry>) {
    let Ok(file) = File::create(path) else {
        return;
    };
    let mut writer = BufWriter::new(file);
    let mut written = 0usize;
    let mut dirty = false;
    let mut last_flush = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(entry) => {
                if written >= MAX_LOG_BYTES {
                    continue;
                }
                let bytes = entry.line.len() + 1;
                if written + bytes > MAX_LOG_BYTES {
                    let _ = writeln!(writer, "[LOG_CAPPED] reached 4 MiB session limit");
                    let _ = writer.flush();
                    written = MAX_LOG_BYTES;
                    dirty = false;
                    continue;
                }
                if writeln!(writer, "{}", entry.line).is_ok() {
                    written += bytes;
                    dirty = true;
                }
                if entry.flush_now || last_flush.elapsed() >= Duration::from_millis(500) {
                    let _ = writer.flush();
                    dirty = false;
                    last_flush = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if dirty {
                    let _ = writer.flush();
                    dirty = false;
                    last_flush = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if dirty {
                    let _ = writer.flush();
                }
                break;
            }
        }
    }
}

fn default_log_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let probe = dir.join(".dmv_log_probe");
        if fs::write(&probe, b"").is_ok() {
            let _ = fs::remove_file(&probe);
            return dir.join("logs");
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("DeadlockMultiviewer")
            .join("logs");
    }
    PathBuf::from("logs")
}
