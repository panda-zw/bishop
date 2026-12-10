//! Building blocks shared by every streaming command (deploy, check, setup
//! steps, logs, metrics, terminals):
//!
//! - [`Coalescer`]: batches output so a chatty process sends at most one IPC
//!   event per interval or per `max_bytes`, instead of one per line or 4 KB
//!   read (which froze the webview on `cat bigfile`).
//! - [`read_lines`]: a line reader that survives invalid UTF-8 (the old
//!   `read_line` stopped at the first bad byte, the child then blocked on a
//!   full pipe and the deploy hung).
//! - [`emit_lines`]: drains lines from a channel into batched events, and
//!   optionally into a size-capped [`LogCap`].
//! - [`CancelMap`]: stream id → cancel sender, with entries removed when the
//!   stream ends.

use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{mpsc, oneshot};

/// Line streams: flush at most every 50 ms or 32 KB.
pub const LINE_FLUSH_INTERVAL: Duration = Duration::from_millis(50);
pub const MAX_EVENT_BYTES: usize = 32 * 1024;
/// A "line" without a newline is cut here so one runaway line can't grow
/// without bound.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Accumulates output and decides when to flush it as one event.
#[derive(Debug)]
pub struct Coalescer {
    buf: Vec<u8>,
    max_bytes: usize,
    interval: Duration,
    deadline: Option<Instant>,
}

impl Coalescer {
    pub fn new(max_bytes: usize, interval: Duration) -> Self {
        Self { buf: Vec::new(), max_bytes, interval, deadline: None }
    }

    /// Append raw bytes. Returns a batch to emit right away when the buffer
    /// reached `max_bytes`.
    pub fn push(&mut self, data: &[u8], now: Instant) -> Option<Vec<u8>> {
        if self.buf.is_empty() {
            self.deadline = Some(now + self.interval);
        }
        self.buf.extend_from_slice(data);
        if self.buf.len() >= self.max_bytes { self.take() } else { None }
    }

    /// Append one line; lines in a batch are joined with `\n` (no trailing
    /// newline), which is the payload format of line-stream events.
    pub fn push_line(&mut self, line: &str, now: Instant) -> Option<Vec<u8>> {
        if !self.buf.is_empty() {
            self.buf.push(b'\n');
        }
        self.push(line.as_bytes(), now)
    }

    /// When the pending batch must be flushed, if anything is pending.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn is_due(&self, now: Instant) -> bool {
        self.deadline.map(|d| now >= d).unwrap_or(false)
    }

    pub fn take(&mut self) -> Option<Vec<u8>> {
        self.deadline = None;
        if self.buf.is_empty() { None } else { Some(std::mem::take(&mut self.buf)) }
    }
}

/// Keeps the first `head_max` and the last `tail_max` bytes of a log (in
/// whole lines), with a marker for what was dropped in between. Bounds the
/// memory, SQLite row and IPC payload of a deploy log.
#[derive(Debug)]
pub struct LogCap {
    head: String,
    head_max: usize,
    tail: VecDeque<String>,
    tail_bytes: usize,
    tail_max: usize,
    dropped_bytes: usize,
    head_full: bool,
}

impl LogCap {
    pub const DEPLOY_HEAD: usize = 200 * 1024;
    pub const DEPLOY_TAIL: usize = 800 * 1024;

    pub fn new(head_max: usize, tail_max: usize) -> Self {
        Self {
            head: String::new(),
            head_max,
            tail: VecDeque::new(),
            tail_bytes: 0,
            tail_max,
            dropped_bytes: 0,
            head_full: false,
        }
    }

    pub fn push_line(&mut self, line: &str) {
        let n = line.len() + 1;
        if !self.head_full && self.head.len() + n <= self.head_max {
            self.head.push_str(line);
            self.head.push('\n');
            return;
        }
        self.head_full = true;
        self.tail.push_back(format!("{}\n", line));
        self.tail_bytes += n;
        while self.tail_bytes > self.tail_max {
            match self.tail.pop_front() {
                Some(old) => {
                    self.tail_bytes -= old.len();
                    self.dropped_bytes += old.len();
                }
                None => break,
            }
        }
    }

    pub fn finish(self) -> String {
        let mut out = self.head;
        if self.dropped_bytes > 0 {
            out.push_str(&format!("[… {} bytes truncated …]\n", self.dropped_bytes));
        }
        for l in self.tail {
            out.push_str(&l);
        }
        out
    }
}

fn trim_eol(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\n') { buf.pop(); }
    if buf.last() == Some(&b'\r') { buf.pop(); }
}

/// Read `r` line by line, decoding lossily, and send each line (with
/// `prefix`) to `tx`. Stops at EOF, on a read error, or when the receiver
/// is gone.
pub async fn read_lines<R: AsyncRead + Unpin>(r: R, prefix: &'static str, tx: mpsc::UnboundedSender<String>) {
    let mut reader = BufReader::new(r);
    let mut line: Vec<u8> = Vec::new();
    loop {
        let (consumed, complete) = {
            let avail = match reader.fill_buf().await {
                Ok(b) => b,
                Err(_) => break,
            };
            if avail.is_empty() {
                break;
            }
            match avail.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    line.extend_from_slice(&avail[..=i]);
                    (i + 1, true)
                }
                None => {
                    line.extend_from_slice(avail);
                    (avail.len(), line.len() >= MAX_LINE_BYTES)
                }
            }
        };
        reader.consume(consumed);
        if complete {
            trim_eol(&mut line);
            let text = format!("{}{}", prefix, String::from_utf8_lossy(&line));
            line.clear();
            if tx.send(text).is_err() {
                return;
            }
        }
    }
    if !line.is_empty() {
        trim_eol(&mut line);
        let _ = tx.send(format!("{}{}", prefix, String::from_utf8_lossy(&line)));
    }
}

/// Where a stream's batched payloads go (normally one Tauri event name).
pub type Sink = Arc<dyn Fn(String) + Send + Sync>;

/// A [`Sink`] that emits each payload as `event`.
pub fn event_sink(app: &AppHandle, event: String) -> Sink {
    let app = app.clone();
    Arc::new(move |payload: String| {
        let _ = app.emit(&event, payload);
    })
}

/// Drain `rx` into `sink`, batching lines with a [`Coalescer`]. Returns the
/// captured log (when `log` is given) once every sender is dropped.
pub async fn emit_lines(
    sink: Sink,
    mut rx: mpsc::UnboundedReceiver<String>,
    mut log: Option<LogCap>,
) -> Option<String> {
    let mut co = Coalescer::new(MAX_EVENT_BYTES, LINE_FLUSH_INTERVAL);
    let emit = |batch: Vec<u8>| sink(String::from_utf8_lossy(&batch).into_owned());
    loop {
        let deadline = co.deadline();
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(line) => {
                    if let Some(l) = log.as_mut() { l.push_line(&line); }
                    if let Some(b) = co.push_line(&line, Instant::now()) { emit(b); }
                }
                None => break,
            },
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now).into()), if deadline.is_some() => {
                if let Some(b) = co.take() { emit(b); }
            }
        }
    }
    if let Some(b) = co.take() { emit(b); }
    log.map(LogCap::finish)
}

/// Registry of cancel senders for one kind of stream.
#[derive(Default, Clone)]
pub struct CancelMap {
    inner: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>,
}

/// Removes its stream id from the [`CancelMap`] when dropped (stream ended).
pub struct Registration {
    map: CancelMap,
    id: String,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.map.inner.lock().remove(&self.id);
    }
}

impl CancelMap {
    /// Register `id`. Fails when the id is already in use.
    pub fn register(&self, id: &str) -> Result<(oneshot::Receiver<()>, Registration), String> {
        let mut m = self.inner.lock();
        if m.contains_key(id) {
            return Err(format!("stream id {} is already in use", id));
        }
        let (tx, rx) = oneshot::channel();
        m.insert(id.to_string(), tx);
        Ok((rx, Registration { map: self.clone(), id: id.to_string() }))
    }

    /// Ask the stream to stop. Unknown ids (already finished) are ignored.
    pub fn cancel(&self, id: &str) {
        if let Some(tx) = self.inner.lock().remove(id) {
            let _ = tx.send(());
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner.lock().len()
    }
}

/// Wait for a cancel request. Resolves only on an explicit `cancel`; a
/// dropped sender (registry cleanup) never counts as one.
pub async fn cancelled(rx: &mut oneshot::Receiver<()>) {
    if rx.await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalescer_flushes_on_size() {
        let t = Instant::now();
        let mut c = Coalescer::new(8, Duration::from_millis(16));
        assert!(c.push(b"abcd", t).is_none());
        assert_eq!(c.push(b"efgh", t).unwrap(), b"abcdefgh");
        assert!(c.take().is_none());
        assert!(c.deadline().is_none());
    }

    #[test]
    fn coalescer_deadline_is_from_first_byte() {
        let t = Instant::now();
        let mut c = Coalescer::new(1024, Duration::from_millis(16));
        c.push(b"a", t);
        c.push(b"b", t + Duration::from_millis(10));
        assert_eq!(c.deadline(), Some(t + Duration::from_millis(16)));
        assert!(!c.is_due(t + Duration::from_millis(15)));
        assert!(c.is_due(t + Duration::from_millis(16)));
        assert_eq!(c.take().unwrap(), b"ab");
    }

    #[test]
    fn coalescer_joins_lines() {
        let t = Instant::now();
        let mut c = Coalescer::new(1024, Duration::from_millis(50));
        c.push_line("one", t);
        c.push_line("", t);
        c.push_line("three", t);
        assert_eq!(c.take().unwrap(), b"one\n\nthree");
        c.push_line("next", t);
        assert_eq!(c.take().unwrap(), b"next");
    }

    #[test]
    fn log_cap_keeps_head_and_tail() {
        let mut l = LogCap::new(10, 10);
        for i in 0..10 { l.push_line(&format!("l{}", i)); }
        let out = l.finish();
        // head: "l0\nl1\nl2\n" (9 bytes), tail: last 3 lines (9 bytes)
        assert!(out.starts_with("l0\nl1\nl2\n[… "), "{}", out);
        assert!(out.ends_with("l7\nl8\nl9\n"), "{}", out);
        assert!(out.contains("12 bytes truncated"), "{}", out);
    }

    #[test]
    fn log_cap_small_log_untouched() {
        let mut l = LogCap::new(100, 100);
        l.push_line("a");
        l.push_line("b");
        assert_eq!(l.finish(), "a\nb\n");
    }

    #[test]
    fn log_cap_bounds_memory() {
        let mut l = LogCap::new(LogCap::DEPLOY_HEAD, LogCap::DEPLOY_TAIL);
        let line = "x".repeat(999);
        for _ in 0..5000 { l.push_line(&line); }
        let out = l.finish();
        assert!(out.len() <= LogCap::DEPLOY_HEAD + LogCap::DEPLOY_TAIL + 64);
        assert!(out.contains("bytes truncated"));
    }

    #[tokio::test]
    async fn read_lines_survives_invalid_utf8_and_crlf() {
        let data: &[u8] = b"ok\r\nbad \xff\xfe bytes\nlast";
        let (tx, mut rx) = mpsc::unbounded_channel();
        read_lines(data, "> ", tx).await;
        let mut got = vec![];
        while let Some(l) = rx.recv().await { got.push(l); }
        assert_eq!(got, vec!["> ok".to_string(), "> bad \u{fffd}\u{fffd} bytes".to_string(), "> last".to_string()]);
    }

    #[tokio::test]
    async fn read_lines_caps_runaway_lines() {
        let data = vec![b'a'; MAX_LINE_BYTES * 2 + 10];
        let (tx, mut rx) = mpsc::unbounded_channel();
        read_lines(&data[..], "", tx).await;
        let mut total = 0;
        let mut n = 0;
        while let Some(l) = rx.recv().await { assert!(l.len() <= MAX_LINE_BYTES + 8192); total += l.len(); n += 1; }
        assert_eq!(total, data.len());
        assert!(n >= 3);
    }

    #[tokio::test]
    async fn cancel_map_cleans_up_and_rejects_duplicates() {
        let m = CancelMap::default();
        let (mut rx, reg) = m.register("a").unwrap();
        assert!(m.register("a").is_err());
        m.cancel("a");
        cancelled(&mut rx).await;
        drop(reg);
        assert_eq!(m.len(), 0);
        let (_rx, reg) = m.register("a").unwrap();
        assert_eq!(m.len(), 1);
        drop(reg);
        assert_eq!(m.len(), 0);
    }
}
