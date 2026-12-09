//! Per-project log persistence: append-only writes + compact-to-half at the
//! 1MB cap + startup backfill.
//!
//! Files are human-readable plain text (`logs/<project_id>.log`, one per
//! project); users can `tail` them directly or paste a whole file to an
//! Agent for debugging. Line format: `YYYY-MM-DD HH:MM:SS [OUT|ERR] text`.
//! Size control: append only; once a write pushes past the cap, the file is
//! rewritten to keep the newest half — no multi-file rotation, no
//! time-based expiry (a size cap naturally keeps only the recent tail;
//! ancient logs carry no value anyway).

use crate::ring::RingBuffer;
use crate::types::{LogLine, LogStream};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Per-project log file cap: exceeded → compact to half (keep the newest half)
pub const LIMIT_BYTES: u64 = 1024 * 1024;

pub struct LogPersistor {
    path: PathBuf,
    /// Serializes appends/compaction for one project (the stdout+stderr
    /// pipe tasks write concurrently)
    lock: Mutex<()>,
    /// Persistent append handle: open/close per line is wasted work for
    /// chatty services (vite dev etc.); set to None after compaction /
    /// truncation / deletion, reopened on the next append.
    /// Lock order is always lock → file, ruling out cross deadlocks
    file: Mutex<Option<File>>,
}

impl LogPersistor {
    pub fn new(dir: &Path, project_id: &str) -> Self {
        Self {
            path: dir.join(format!("{project_id}.log")),
            lock: Mutex::new(()),
            file: Mutex::new(None),
        }
    }

    /// Appends one line; compacts to half when the file exceeds the cap.
    /// IO failures degrade silently — persistence must never affect the
    /// main process-management flow.
    pub fn append(&self, line: &LogLine) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut slot = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
        }
        let Some(f) = slot.as_mut() else {
            return;
        };
        if writeln!(f, "{}", format_line(line)).is_err() {
            return;
        }
        // fstat on the handle: saves a path resolution vs. stat by path
        if f.metadata().map(|m| m.len()).unwrap_or(0) > LIMIT_BYTES {
            drop(slot.take()); // release the handle before the compaction rewrite; reopened on next append
            compact(&self.path);
        }
    }

    /// Backfills persisted history into the in-memory ring (called at app
    /// startup; the ring handles its own capacity eviction). Each line takes
    /// its sequence number from the `seq` counter, shared with live lines to
    /// keep it globally monotonic
    pub fn load_into(&self, ring: &RingBuffer, seq: &AtomicU64) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(f) = File::open(&self.path) else {
            return;
        };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if let Some(mut l) = parse_line(&line) {
                l.seq = seq.fetch_add(1, Ordering::SeqCst) + 1;
                ring.push(l);
            }
        }
    }

    /// Truncates the log file (UI "Clear" semantics: the caller clears the
    /// in-memory ring as well)
    pub fn truncate(&self) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = fs::write(&self.path, b"");
    }

    /// Removes the log file (called on project deletion; a no-op if missing)
    pub fn remove_file(&self) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = fs::remove_file(&self.path);
    }
}

/// Compact to half: keep the second (newest) half of the file's lines.
/// Pure function on content, easy to unit test.
fn compact_string(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let keep_from = lines.len() - lines.len() / 2;
    lines[keep_from..].join("\n") + "\n"
}

fn compact(path: &Path) {
    let Ok(content) = fs::read_to_string(path) else {
        return;
    };
    let tmp = path.with_extension("log.tmp");
    if fs::write(&tmp, compact_string(&content)).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

/// `2026-09-17 21:24:01 [OUT] vite ready` (local timezone)
fn format_line(line: &LogLine) -> String {
    let ts = match jiff::Timestamp::from_millisecond(line.ts_ms as i64) {
        Ok(ts) => ts,
        Err(_) => jiff::Timestamp::now(),
    };
    let zoned = ts.to_zoned(jiff::tz::TimeZone::system());
    let tag = match line.stream {
        LogStream::Out => "OUT",
        LogStream::Err => "ERR",
    };
    format!(
        "{} [{tag}] {}",
        zoned.strftime("%Y-%m-%d %H:%M:%S"),
        line.text
    )
}

/// Parse a line into a LogLine; times fold back to epoch via the local
/// timezone. Unparseable lines are skipped silently (fallback for manual
/// edits / future format changes).
fn parse_line(s: &str) -> Option<LogLine> {
    let (date, rest) = s.split_once(' ')?;
    let (time, rest) = rest.split_once(' ')?;
    let (tag, text) = rest.split_once(' ')?;
    let stream = match tag {
        "[OUT]" => LogStream::Out,
        "[ERR]" => LogStream::Err,
        _ => return None,
    };
    let parsed = jiff::fmt::strtime::parse("%Y-%m-%d %H:%M:%S", format!("{date} {time}")).ok()?;
    let zoned = parsed
        .to_datetime()
        .ok()?
        .to_zoned(jiff::tz::TimeZone::system());
    let ts_ms = match zoned {
        Ok(z) => z.timestamp().as_millisecond() as u64,
        Err(_) => return None,
    };
    Some(LogLine {
        ts_ms,
        seq: 0, // real sequence number assigned by load_into from the shared counter
        stream,
        text: text.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::now_ms;

    fn line(text: &str, stream: LogStream, ts_ms: u64) -> LogLine {
        LogLine {
            ts_ms,
            seq: 0,
            stream,
            text: text.into(),
        }
    }

    #[test]
    fn format_parse_round_trip() {
        let original = line("listening on 0.0.0.0:7700", LogStream::Err, now_ms());
        let parsed = parse_line(&format_line(&original)).expect("should parse");
        assert_eq!(parsed.stream, LogStream::Err);
        assert_eq!(parsed.text, original.text);
        // Time truncated to seconds (file-format precision); the
        // millisecond part does not round-trip
        assert_eq!(parsed.ts_ms / 1000, original.ts_ms / 1000);
    }

    #[test]
    fn parse_skips_unparseable() {
        assert!(parse_line("not a valid log line").is_none());
        assert!(parse_line("2026-09-17 [MAYBE] x").is_none());
    }

    #[test]
    fn compact_keeps_newest_half() {
        let content = "l1\nl2\nl3\nl4\n";
        assert_eq!(compact_string(content), "l3\nl4\n");
    }

    #[test]
    fn append_replay_round_trip() {
        let dir = std::env::temp_dir().join(format!("noterm-logfile-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let persistor = LogPersistor::new(&dir, "p1");
        let ring = RingBuffer::new(100);
        let seq = std::sync::atomic::AtomicU64::new(0);
        persistor.append(&line("first", LogStream::Out, now_ms()));
        persistor.append(&line("second", LogStream::Err, now_ms()));
        persistor.load_into(&ring, &seq);
        let got = ring.last_n(10);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].text, "first");
        assert_eq!(got[1].stream, LogStream::Err);
        persistor.remove_file();
        assert!(!dir.join("p1.log").exists());
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn truncate_empties_file() {
        let dir =
            std::env::temp_dir().join(format!("noterm-logfile-test-t-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let persistor = LogPersistor::new(&dir, "p2");
        persistor.append(&line("x", LogStream::Out, now_ms()));
        persistor.truncate();
        let ring = RingBuffer::new(10);
        persistor.load_into(&ring, &std::sync::atomic::AtomicU64::new(0));
        assert_eq!(ring.last_n(10).len(), 0);
        persistor.remove_file();
        let _ = fs::remove_dir(&dir);
    }
}
