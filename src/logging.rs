//! Local, size-limited log files. Nothing is sent anywhere: the logs stay
//! on the user's machine until they choose to attach one to a report.
//!
//! The file is `$XDG_STATE_HOME/veriscan/logs/veriscan.log` (by default
//! `~/.local/state/...`). When it would grow past [`MAX_FILE_BYTES`], it is
//! renamed to `veriscan.log.1`, older files move up one number, and only
//! [`KEEP_FILES`] files are kept in all.
//!
//! `VERISCAN_LOG` sets the level (`error`, `warn`, `info`, `debug`, `trace`
//! or `off`; `info` by default). `VERISCAN_LOG_STDERR=1` also writes each
//! line to stderr.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use log::{LevelFilter, Log, Metadata, Record};

/// Size limit of one log file.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Files kept in all: the current one and the rotated ones.
pub const KEEP_FILES: usize = 3;
const FILE_NAME: &str = "veriscan.log";
/// Records from other crates are kept only from this level up.
const DEPENDENCY_LEVEL: LevelFilter = LevelFilter::Warn;

/// `$XDG_STATE_HOME/veriscan/logs`, or `~/.local/state/veriscan/logs`.
pub fn default_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("veriscan").join("logs"))
}

/// Parses a `VERISCAN_LOG` value.
pub fn parse_level(value: &str) -> Option<LevelFilter> {
    value.trim().parse().ok()
}

/// A log file that rotates before it grows past a size limit.
pub struct RotatingFile {
    dir: PathBuf,
    max_bytes: u64,
    keep: usize,
    file: File,
    size: u64,
}

impl RotatingFile {
    /// Opens `dir/veriscan.log` for appending, creating `dir` if needed.
    pub fn open(dir: &Path, max_bytes: u64, keep: usize) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = Self::open_current(dir)?;
        let size = file.metadata()?.len();
        Ok(Self {
            dir: dir.to_owned(),
            max_bytes,
            keep: keep.max(1),
            file,
            size,
        })
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn open_current(dir: &Path) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(FILE_NAME))
    }

    fn numbered(&self, n: usize) -> PathBuf {
        self.dir.join(format!("{FILE_NAME}.{n}"))
    }

    /// Appends `line`, rotating first if it would pass the size limit. A
    /// line longer than the limit still goes into a file of its own.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64 + 1;
        if self.size > 0 && self.size + len > self.max_bytes {
            self.rotate()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.size += len;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        if self.keep == 1 {
            self.file = File::create(self.path())?;
            self.size = 0;
            return Ok(());
        }
        let _ = fs::remove_file(self.numbered(self.keep - 1));
        for n in (1..self.keep - 1).rev() {
            let from = self.numbered(n);
            if from.exists() {
                fs::rename(&from, self.numbered(n + 1))?;
            }
        }
        fs::rename(self.path(), self.numbered(1))?;
        self.file = Self::open_current(&self.dir)?;
        self.size = 0;
        Ok(())
    }
}

struct Logger {
    level: LevelFilter,
    file: Mutex<RotatingFile>,
    stderr: bool,
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let limit = if metadata.target().starts_with("veriscan") {
            self.level
        } else {
            self.level.min(DEPENDENCY_LEVEL)
        };
        metadata.level() <= limit
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_record(record);
        if self.stderr {
            eprintln!("{line}");
        }
        if let Ok(mut file) = self.file.lock() {
            // A logging failure must never stop the app.
            let _ = file.write_line(&line);
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.file.flush();
        }
    }
}

/// `2026-12-10T14:03:22.123+01:00 INFO  [thread] target: message`.
fn format_record(record: &Record) -> String {
    let time = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z");
    let thread = std::thread::current();
    format!(
        "{time} {:<5} [{}] {}: {}",
        record.level(),
        thread.name().unwrap_or("?"),
        record.target(),
        record.args()
    )
}

/// Starts logging to `dir` (or [`default_dir`]) and logs panics. Returns the
/// path of the log file, or `None` when logging is off or the file cannot
/// be opened; the app runs either way.
pub fn init(dir: Option<PathBuf>) -> Option<PathBuf> {
    let level = std::env::var("VERISCAN_LOG")
        .ok()
        .and_then(|v| parse_level(&v))
        .unwrap_or(LevelFilter::Info);
    if level == LevelFilter::Off {
        return None;
    }
    let dir = dir.or_else(default_dir)?;
    let file = match RotatingFile::open(&dir, MAX_FILE_BYTES, KEEP_FILES) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("veriscan: cannot write logs in {}: {error}", dir.display());
            return None;
        }
    };
    let path = file.path();
    let stderr = std::env::var_os("VERISCAN_LOG_STDERR").is_some_and(|v| v == "1");
    let logger = Logger {
        level,
        file: Mutex::new(file),
        stderr,
    };
    log::set_boxed_logger(Box::new(logger)).ok()?;
    log::set_max_level(level);
    install_panic_hook();
    Some(path)
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!(target: "veriscan::panic", "{info}");
        log::logger().flush();
        previous(info);
    }));
}

/// App version and system details, for the log header and bug reports.
pub fn system_details() -> Vec<(&'static str, String)> {
    let os = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_owned())
        })
        .unwrap_or_else(|| std::env::consts::OS.to_owned());
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|_| "unknown".into());
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| "unset".into());
    vec![
        ("version", env!("CARGO_PKG_VERSION").to_owned()),
        ("os", os),
        ("kernel", kernel),
        ("arch", std::env::consts::ARCH.to_owned()),
        (
            "packaging",
            if std::env::var_os("APPIMAGE").is_some() {
                "AppImage".into()
            } else {
                "source build".into()
            },
        ),
        ("session", env("XDG_SESSION_TYPE")),
        ("desktop", env("XDG_CURRENT_DESKTOP")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("veriscan-logging-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn rotation_keeps_the_size_limit_and_file_count() {
        let dir = temp_dir("rotation");
        let mut log = RotatingFile::open(&dir, 100, 3).unwrap();
        for i in 0..50 {
            log.write_line(&format!("line {i:03} ............"))
                .unwrap();
        }
        assert_eq!(
            files(&dir),
            ["veriscan.log", "veriscan.log.1", "veriscan.log.2"]
        );
        for name in files(&dir) {
            assert!(
                fs::metadata(dir.join(&name)).unwrap().len() <= 100,
                "{name}"
            );
        }
        let current = fs::read_to_string(dir.join("veriscan.log")).unwrap();
        assert!(current.ends_with("line 049 ............\n"));
        let older = fs::read_to_string(dir.join("veriscan.log.1")).unwrap();
        assert!(older.lines().last().unwrap() < current.lines().next().unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reopening_appends_and_counts_the_existing_size() {
        let dir = temp_dir("reopen");
        RotatingFile::open(&dir, 40, 2)
            .unwrap()
            .write_line("first run, 30 bytes in all...")
            .unwrap();
        let mut log = RotatingFile::open(&dir, 40, 2).unwrap();
        log.write_line("second run").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("veriscan.log.1")).unwrap(),
            "first run, 30 bytes in all...\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("veriscan.log")).unwrap(),
            "second run\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_single_file_is_truncated_instead_of_rotated() {
        let dir = temp_dir("single");
        let mut log = RotatingFile::open(&dir, 20, 1).unwrap();
        log.write_line("0123456789").unwrap();
        log.write_line("abcdefghij").unwrap();
        assert_eq!(files(&dir), ["veriscan.log"]);
        assert_eq!(
            fs::read_to_string(dir.join("veriscan.log")).unwrap(),
            "abcdefghij\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn levels_parse_case_insensitively() {
        assert_eq!(parse_level("debug"), Some(LevelFilter::Debug));
        assert_eq!(parse_level(" WARN "), Some(LevelFilter::Warn));
        assert_eq!(parse_level("off"), Some(LevelFilter::Off));
        assert_eq!(parse_level("loud"), None);
    }

    #[test]
    fn system_details_name_the_version() {
        let details = system_details();
        assert!(details.contains(&("version", env!("CARGO_PKG_VERSION").to_owned())));
    }
}
