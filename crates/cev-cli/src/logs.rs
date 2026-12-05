//! Per-node and merged rings of captured stdout and stderr.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard};

const RING: usize = 2_000;
const MAX_PARTIAL: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogLine {
    pub node: String,
    pub text: String,
}

struct Inner {
    cap: usize,
    keep_pending: bool,
    drops: u64,
    merged: VecDeque<LogLine>,
    pending: VecDeque<LogLine>,
    nodes: Vec<(String, VecDeque<LogLine>)>,
}

pub(crate) struct LogHub {
    inner: Mutex<Inner>,
}

impl LogHub {
    pub(crate) fn new(nodes: &[String]) -> Self {
        Self::with_capacity(nodes, RING)
    }

    pub(crate) fn with_capacity(nodes: &[String], cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            inner: Mutex::new(Inner {
                cap,
                keep_pending: false,
                drops: 0,
                merged: VecDeque::new(),
                pending: VecDeque::new(),
                nodes: nodes
                    .iter()
                    .map(|name| (name.clone(), VecDeque::new()))
                    .collect(),
            }),
        }
    }

    /// Plain mode prints these. The console reads the rings instead, so it
    /// leaves this off and a fast node cannot grow an unread queue.
    pub(crate) fn retain_pending(&self, yes: bool) {
        self.lock().keep_pending = yes;
    }

    pub(crate) fn spawn_reader(self: &Arc<Self>, node: String, reader: impl Read + Send + 'static) {
        let hub = Arc::clone(self);
        std::thread::spawn(move || hub.pump(&node, reader));
    }

    pub(crate) fn pump(&self, node: &str, mut reader: impl Read) {
        let mut pending = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            for &byte in &buf[..n] {
                if byte == b'\n' {
                    self.flush_line(node, &mut pending);
                } else {
                    pending.push(byte);
                    // shortcut: long lines are split, upgrade if a node emits real binary frames
                    if pending.len() >= MAX_PARTIAL {
                        self.flush_line(node, &mut pending);
                    }
                }
            }
        }
        if !pending.is_empty() {
            self.flush_line(node, &mut pending);
        }
    }

    pub(crate) fn drain_pending(&self) -> Vec<LogLine> {
        self.lock().pending.drain(..).collect()
    }

    pub(crate) fn merged(&self) -> Vec<LogLine> {
        self.lock().merged.iter().cloned().collect()
    }

    pub(crate) fn node_lines(&self, node: &str) -> Vec<String> {
        self.lock()
            .nodes
            .iter()
            .find(|(name, _)| name == node)
            .map(|(_, ring)| ring.iter().map(|line| line.text.clone()).collect())
            .unwrap_or_default()
    }

    pub(crate) fn last_line(&self, node: &str) -> String {
        self.lock()
            .nodes
            .iter()
            .find(|(name, _)| name == node)
            .and_then(|(_, ring)| ring.back().map(|line| line.text.clone()))
            .unwrap_or_default()
    }

    pub(crate) fn drops(&self) -> u64 {
        self.lock().drops
    }

    fn flush_line(&self, node: &str, pending: &mut Vec<u8>) {
        if pending.last() == Some(&b'\r') {
            pending.pop();
        }
        let text = String::from_utf8_lossy(pending).into_owned();
        pending.clear();
        self.push(node, text);
    }

    fn push(&self, node: &str, text: String) {
        let mut inner = self.lock();
        let cap = inner.cap;
        let line = LogLine {
            node: node.to_string(),
            text,
        };
        if inner.merged.len() >= cap {
            inner.merged.pop_front();
            inner.drops += 1;
        }
        inner.merged.push_back(line.clone());
        if let Some((_, ring)) = inner.nodes.iter_mut().find(|(name, _)| name == node) {
            if ring.len() >= cap {
                ring.pop_front();
            }
            ring.push_back(line.clone());
        }
        if inner.keep_pending {
            if inner.pending.len() >= cap {
                inner.pending.pop_front();
            }
            inner.pending.push_back(line);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Cursor;
    use std::process::{Command, Stdio};
    use std::sync::Arc;

    struct OneByte<R>(R);

    impl<R: Read> Read for OneByte<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            self.0.read(&mut buf[..1])
        }
    }

    #[test]
    fn read_lines_tags_splits_and_drops() {
        let hub = Arc::new(LogHub::with_capacity(
            &["perception".into(), "planning".into()],
            8,
        ));
        let mut perception = Command::new("/bin/echo")
            .arg("perception-line")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut planning = Command::new("/bin/echo")
            .arg("planning-line")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        hub.pump("perception", perception.stdout.take().unwrap());
        hub.pump("planning", planning.stdout.take().unwrap());
        let _ = perception.wait();
        let _ = planning.wait();
        let merged = hub.merged();
        assert!(
            merged
                .iter()
                .any(|line| line.node == "perception" && line.text == "perception-line")
        );
        assert!(
            merged
                .iter()
                .any(|line| line.node == "planning" && line.text == "planning-line")
        );

        let split = LogHub::with_capacity(&["perception".into()], 8);
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("printf 'hel'; printf 'lo\\nworld\\n'")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        split.pump("perception", OneByte(child.stdout.take().unwrap()));
        let _ = child.wait();
        assert_eq!(
            split.node_lines("perception"),
            vec!["hello".to_string(), "world".to_string()]
        );

        let drop = LogHub::with_capacity(&["perception".into()], 2);
        drop.pump("perception", Cursor::new(b"one\ntwo\nthree\n"));
        assert_eq!(
            drop.node_lines("perception"),
            vec!["two".to_string(), "three".to_string()]
        );
        assert_eq!(drop.drops(), 1);

        let mut blob = vec![b'x'; MAX_PARTIAL];
        blob.extend_from_slice(b"y\n");
        let long = LogHub::with_capacity(&["perception".into()], 8);
        long.pump("perception", Cursor::new(blob));
        let lines = long.node_lines("perception");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), MAX_PARTIAL);
        assert_eq!(lines[1], "y");
    }
}
