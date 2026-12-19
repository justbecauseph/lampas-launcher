use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::internal::{DISCARDED_LOG_RECORD, current_time_hms, sanitize_log_text};
use crate::types::{GameLogEntry, GameLogLevel, LogBatch};

#[derive(Debug, Clone, Copy)]
pub struct ProcessLogFramerOptions {
    pub max_line_length: usize,
}

impl Default for ProcessLogFramerOptions {
    fn default() -> Self {
        Self {
            max_line_length: 16_384,
        }
    }
}

pub struct ProcessLogFramer {
    default_level: GameLogLevel,
    on_entry: Box<dyn FnMut(GameLogEntry) + Send>,
    max_line_length: usize,
    utf8_pending: Vec<u8>,
    buffer: String,
    finished: bool,
    discarding: bool,
}

impl ProcessLogFramer {
    pub fn new<F>(
        default_level: GameLogLevel,
        on_entry: F,
        options: Option<ProcessLogFramerOptions>,
    ) -> Self
    where
        F: FnMut(GameLogEntry) + Send + 'static,
    {
        Self {
            default_level,
            on_entry: Box::new(on_entry),
            max_line_length: options.unwrap_or_default().max_line_length,
            utf8_pending: Vec::new(),
            buffer: String::new(),
            finished: false,
            discarding: false,
        }
    }

    pub fn push_chunk(&mut self, chunk: &[u8]) {
        if self.finished {
            return;
        }
        let mut combined;
        let input: &[u8] = if self.utf8_pending.is_empty() {
            chunk
        } else {
            combined = std::mem::take(&mut self.utf8_pending);
            combined.extend_from_slice(chunk);
            &combined
        };

        let mut start = 0;
        while start < input.len() {
            match std::str::from_utf8(&input[start..]) {
                Ok(valid) => {
                    self.process_text(valid);
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        let valid = unsafe {
                            std::str::from_utf8_unchecked(&input[start..start + valid_up_to])
                        };
                        self.process_text(valid);
                    }
                    start += valid_up_to;
                    match err.error_len() {
                        Some(bad_len) => {
                            self.process_text("\u{FFFD}");
                            start += bad_len;
                        }
                        None => {
                            // Incomplete UTF-8 sequence at end of chunk; buffer until next chunk
                            self.utf8_pending.extend_from_slice(&input[start..]);
                            break;
                        }
                    }
                }
            }
        }
    }

    pub fn push_str(&mut self, text: &str) {
        if !self.finished {
            self.process_text(text);
        }
    }

    pub fn finish_once(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.flush();
    }

    pub fn flush(&mut self) {
        if !self.utf8_pending.is_empty() {
            self.utf8_pending.clear();
            self.process_text("\u{FFFD}");
        }
        if self.discarding {
            self.discarding = false;
            self.buffer.clear();
            self.emit_line(DISCARDED_LOG_RECORD);
        } else if !self.buffer.is_empty() {
            let mut line = std::mem::take(&mut self.buffer);
            if line.ends_with('\r') {
                line.pop();
            }
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                self.emit_line(trimmed);
            }
        }
    }

    fn process_text(&mut self, text: &str) {
        let mut start = 0;
        while start < text.len() {
            let rel_nl = text[start..].find('\n');
            let end = match rel_nl {
                Some(idx) => start + idx,
                None => text.len(),
            };
            if !self.discarding {
                let segment = &text[start..end];
                if self.buffer.len() + segment.len() > self.max_line_length {
                    self.buffer.clear();
                    self.discarding = true;
                } else {
                    self.buffer.push_str(segment);
                }
            }
            if rel_nl.is_none() {
                break;
            }
            if self.discarding {
                self.emit_line(DISCARDED_LOG_RECORD);
            } else {
                let trimmed = self.buffer.trim().to_string();
                if !trimmed.is_empty() {
                    self.emit_line(&trimmed);
                }
            }
            self.buffer.clear();
            self.discarding = false;
            start = end + 1;
        }
    }

    fn emit_line(&mut self, message: &str) {
        let level = if self.default_level != GameLogLevel::Info {
            let upper = message.to_ascii_uppercase();
            if upper.contains("ERROR")
                || upper.contains("EXCEPTION")
                || upper.contains("FATAL")
                || upper.contains("CRITICAL")
            {
                GameLogLevel::Error
            } else {
                GameLogLevel::Warn
            }
        } else {
            GameLogLevel::Info
        };

        let sanitized = sanitize_log_text(message);
        (self.on_entry)(GameLogEntry {
            timestamp: current_time_hms(),
            level,
            message: sanitized,
        });
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LogBatchTransportOptions {
    pub interval_ms: u64,
    pub max_batch_size: usize,
    pub max_batch_bytes: usize,
    pub max_queue_capacity: usize,
    pub max_queue_bytes: usize,
}

impl Default for LogBatchTransportOptions {
    fn default() -> Self {
        Self {
            interval_ms: 50,
            max_batch_size: 100,
            max_batch_bytes: 64 * 1024,
            max_queue_capacity: 2_000,
            max_queue_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransportMetrics {
    pub produced_count: u64,
    pub produced_bytes: u64,
    pub dispatched_count: u64,
    pub dispatched_bytes: u64,
    pub acknowledged_count: u64,
    pub acknowledged_bytes: u64,
    pub dropped_count: u64,
    pub dropped_bytes: u64,
}

struct QueuedItem {
    entry: GameLogEntry,
    bytes: usize,
}

struct InFlightBatch {
    batch_id: u64,
    entries_count: u64,
    bytes: u64,
}

struct TransportState {
    queue: VecDeque<QueuedItem>,
    queue_bytes: usize,
    dropped_since_dispatch: u64,
    next_batch_id: u64,
    in_flight: Option<InFlightBatch>,
    closed: bool,
    metrics: TransportMetrics,
}

pub type BatchSender = Arc<dyn Fn(LogBatch) -> bool + Send + Sync>;

pub struct BoundedLogBatchTransport {
    state: Arc<Mutex<TransportState>>,
    sender: BatchSender,
    options: LogBatchTransportOptions,
    timer_armed: Arc<Mutex<bool>>,
}

impl BoundedLogBatchTransport {
    pub fn new(sender: BatchSender, options: Option<LogBatchTransportOptions>) -> Self {
        Self {
            state: Arc::new(Mutex::new(TransportState {
                queue: VecDeque::new(),
                queue_bytes: 0,
                dropped_since_dispatch: 0,
                next_batch_id: 1,
                in_flight: None,
                closed: false,
                metrics: TransportMetrics::default(),
            })),
            sender,
            options: options.unwrap_or_default(),
            timer_armed: Arc::new(Mutex::new(false)),
        }
    }

    pub fn push(&self, entry: GameLogEntry) {
        let entry_bytes = serde_json::to_vec(&entry)
            .map(|b| b.len())
            .unwrap_or(entry.message.len() + 64);

        let should_dispatch_now;
        let should_arm_timer;
        {
            let mut st = self.state.lock().unwrap();
            if st.closed {
                return;
            }
            st.metrics.produced_count += 1;
            st.metrics.produced_bytes += entry_bytes as u64;

            while (st.queue.len() >= self.options.max_queue_capacity
                || st.queue_bytes + entry_bytes > self.options.max_queue_bytes)
                && !st.queue.is_empty()
            {
                if let Some(dropped) = st.queue.pop_front() {
                    st.queue_bytes -= dropped.bytes;
                    st.dropped_since_dispatch += 1;
                    st.metrics.dropped_count += 1;
                    st.metrics.dropped_bytes += dropped.bytes as u64;
                }
            }

            st.queue.push_back(QueuedItem {
                entry,
                bytes: entry_bytes,
            });
            st.queue_bytes += entry_bytes;

            should_dispatch_now =
                st.queue.len() >= self.options.max_batch_size && st.in_flight.is_none();
            should_arm_timer = !should_dispatch_now && st.in_flight.is_none();
        }

        if should_dispatch_now {
            self.dispatch_batch();
        } else if should_arm_timer {
            let mut armed = self.timer_armed.lock().unwrap();
            if !*armed {
                *armed = true;
                let state = Arc::clone(&self.state);
                let sender = Arc::clone(&self.sender);
                let timer_armed = Arc::clone(&self.timer_armed);
                let opts = self.options;
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        tokio::time::sleep(Duration::from_millis(opts.interval_ms)).await;
                        *timer_armed.lock().unwrap() = false;
                        Self::dispatch_with(&state, &sender, &opts);
                    });
                } else {
                    *armed = false;
                }
            }
        }
    }

    pub fn on_ack(&self, batch_id: u64) {
        let should_dispatch;
        {
            let mut st = self.state.lock().unwrap();
            let Some(ref inf) = st.in_flight else {
                return;
            };
            if inf.batch_id != batch_id {
                return;
            }
            let count = inf.entries_count;
            let bytes = inf.bytes;
            st.metrics.acknowledged_count += count;
            st.metrics.acknowledged_bytes += bytes;
            st.in_flight = None;
            should_dispatch = !st.queue.is_empty() && !st.closed;
        }
        if should_dispatch {
            self.dispatch_batch();
        }
    }

    pub fn dispatch_batch(&self) {
        Self::dispatch_with(&self.state, &self.sender, &self.options);
    }

    fn dispatch_with(
        state: &Arc<Mutex<TransportState>>,
        sender: &BatchSender,
        options: &LogBatchTransportOptions,
    ) {
        let (batch, batch_entries_count, batch_bytes) = {
            let mut st = state.lock().unwrap();
            if st.in_flight.is_some() || st.queue.is_empty() || st.closed {
                return;
            }

            let mut entries = Vec::new();
            let mut bytes = 0usize;
            while let Some(front) = st.queue.front() {
                if entries.len() >= options.max_batch_size
                    || bytes + front.bytes > options.max_batch_bytes
                {
                    break;
                }
                let item = st.queue.pop_front().unwrap();
                st.queue_bytes -= item.bytes;
                bytes += item.bytes;
                entries.push(item.entry);
            }

            if entries.is_empty()
                && let Some(item) = st.queue.pop_front()
            {
                st.queue_bytes -= item.bytes;
                bytes += item.bytes;
                entries.push(item.entry);
            }

            let batch_id = st.next_batch_id;
            st.next_batch_id += 1;
            let dropped = st.dropped_since_dispatch;
            st.dropped_since_dispatch = 0;

            let count = entries.len() as u64;
            st.metrics.dispatched_count += count;
            st.metrics.dispatched_bytes += bytes as u64;
            st.in_flight = Some(InFlightBatch {
                batch_id,
                entries_count: count,
                bytes: bytes as u64,
            });

            (
                LogBatch {
                    batch_id,
                    entries,
                    dropped,
                    bytes: Some(bytes as u64),
                },
                count,
                bytes as u64,
            )
        };

        let batch_id = batch.batch_id;
        let dropped = batch.dropped;
        let _ = (batch_entries_count, batch_bytes);
        let sent = sender(batch);
        if !sent {
            let mut st = state.lock().unwrap();
            if st
                .in_flight
                .as_ref()
                .is_some_and(|f| f.batch_id == batch_id)
            {
                st.in_flight = None;
            }
            st.dropped_since_dispatch += dropped;
        }
    }

    pub fn flush_session(&self) {
        self.dispatch_batch();
    }

    pub fn close(&self) {
        self.dispatch_batch();
        let mut st = self.state.lock().unwrap();
        st.closed = true;
        while let Some(item) = st.queue.pop_front() {
            st.dropped_since_dispatch += 1;
            st.metrics.dropped_count += 1;
            st.metrics.dropped_bytes += item.bytes as u64;
        }
        st.queue_bytes = 0;
    }

    pub fn pending_count(&self) -> usize {
        self.state.lock().unwrap().queue.len()
    }

    pub fn pending_bytes(&self) -> usize {
        self.state.lock().unwrap().queue_bytes
    }

    pub fn dropped_count(&self) -> u64 {
        self.state.lock().unwrap().metrics.dropped_count
    }

    pub fn metrics(&self) -> TransportMetrics {
        self.state.lock().unwrap().metrics.clone()
    }
}
