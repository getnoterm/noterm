//! 每项目日志持久化：追加写 + 1MB 上限截半压实 + 启动回填。
//!
//! 文件为人类可读的纯文本（`logs/<project_id>.log`，每项目一个），用户可以
//! 直接 `tail` 或整份贴给 Agent 排查。行格式：`YYYY-MM-DD HH:MM:SS [OUT|ERR] text`。
//! 大小控制：只追加；单次写入后超限就把文件重写为最新的一半——不搞多文件轮转、
//! 不搞时间过期（大小上限天然只留最近的，久远日志本就无意义）。

use crate::ring::RingBuffer;
use crate::types::{LogLine, LogStream};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// 单项目日志文件上限：超出即截半压实（保留最新一半）
pub const LIMIT_BYTES: u64 = 1024 * 1024;

pub struct LogPersistor {
    path: PathBuf,
    /// 序列化同项目的追加/压实（stdout+stderr 两个管道任务会并发写）
    lock: Mutex<()>,
    /// 常驻追加句柄：话痨服务（vite dev 等）每行 open/close 是无谓开销；
    /// 压实/清空/删除后置 None，下次追加时重开。
    /// 锁序恒为 lock → file，杜绝交叉死锁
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

    /// 追加一行；文件超限时截半压实。IO 失败静默降级——持久化永远不能
    /// 影响进程管理主链路。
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
        // 句柄 fstat：比路径 stat 少一次路径解析
        if f.metadata().map(|m| m.len()).unwrap_or(0) > LIMIT_BYTES {
            drop(slot.take()); // 压实重写前放掉句柄，压实后下次追加重开
            compact(&self.path);
        }
    }

    /// 把持久化的历史输出回填进内存环（应用启动时调用；环自身负责容量淘汰）。
    /// 每行从 `seq` 计数器领序号，与实时行共用同一计数器保持全局单调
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

    /// 清空日志文件（UI「清空」语义：内存环由调用方一并清）
    pub fn truncate(&self) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = fs::write(&self.path, b"");
    }

    /// 删除日志文件（项目删除时调用；不存在则无事发生）
    pub fn remove_file(&self) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = fs::remove_file(&self.path);
    }
}

/// 截半压实：保留文件后半（最新的）行。内容级纯函数，便于单测。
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

/// `2026-09-17 21:24:01 [OUT] vite ready`（本地时区）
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

/// 解析行 → LogLine；时间按本机时区折回 epoch。无法解析的行静默跳过
/// （手工编辑/未来格式变更的兜底）。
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
        seq: 0, // 真实序号由 load_into 从共享计数器分配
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
        let parsed = parse_line(&format_line(&original)).expect("应可解析");
        assert_eq!(parsed.stream, LogStream::Err);
        assert_eq!(parsed.text, original.text);
        // 时间截断到秒（文件格式的精度），毫秒部分不参与往返
        assert_eq!(parsed.ts_ms / 1000, original.ts_ms / 1000);
    }

    #[test]
    fn parse_skips_unparseable() {
        assert!(parse_line("随便什么乱七八糟").is_none());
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
