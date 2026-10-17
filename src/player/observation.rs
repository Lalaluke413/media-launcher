//! Bounded developer evidence, independent of playback decisions and UI state.
#![allow(dead_code)] // Fields are retained for the internal inspection API.
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Instant,
};

pub const MESSAGE: &[u8] = b"media-launcher/observer-v1";
const CAPACITY: usize = 256;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LuaMessage {
    pub version: u8,
    pub kind: String,
    pub entry: Option<i64>,
    pub hook: Option<String>,
    pub status: Option<i32>,
    pub killed: Option<bool>,
    pub error: Option<String>,
    pub stderr: Option<String>,
    pub extractor: Option<String>,
    pub title: Option<String>,
    pub formats: Option<String>,
}
impl LuaMessage {
    pub fn parse(payload: &[u8]) -> Option<Self> {
        if payload.len() > 8192 {
            return None;
        }
        let mut m: Self = serde_json::from_slice(payload).ok()?;
        if m.version != 1
            || !matches!(
                m.kind.as_str(),
                "ready" | "extraction" | "extraction-unobserved"
            )
        {
            return None;
        }
        if m.kind != "ready" && m.entry.is_none() {
            return None;
        }
        if m.kind == "extraction" && !matches!(m.hook.as_deref(), Some("on_load" | "on_load_fail"))
        {
            return None;
        }
        m.sanitize();
        Some(m)
    }
    fn sanitize(&mut self) {
        for s in [
            &mut self.error,
            &mut self.stderr,
            &mut self.extractor,
            &mut self.title,
            &mut self.formats,
        ]
        .into_iter()
        .flatten()
        {
            *s = diagnostic(s);
        }
    }
}
pub(super) use super::sanitize::diagnostic;
#[derive(Debug, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
    Unknown(i32),
}
impl From<i32> for EndReason {
    fn from(value: i32) -> Self {
        match value {
            0 => Self::Eof,
            2 => Self::Stop,
            3 => Self::Quit,
            4 => Self::Error,
            5 => Self::Redirect,
            other => Self::Unknown(other),
        }
    }
}
#[derive(Debug)]
pub enum Kind {
    Submitted,
    FileStarted {
        entry: i64,
    },
    FileLoaded,
    PlaybackRestart,
    Seek,
    End {
        reason: EndReason,
        error: i32,
        entry: i64,
    },
    Extraction(LuaMessage),
    ExtractionUnobserved {
        entry: i64,
    },
    Property {
        name: &'static str,
        value: i64,
    },
    Log {
        prefix: String,
        severity: String,
        text: String,
    },
    CommandFailed {
        request: u64,
        error: i32,
    },
    Shutdown,
    Instrumentation(String),
}
#[derive(Debug)]
pub struct Observation {
    pub attempt_id: Option<u64>,
    pub timestamp: Instant,
    pub position: Option<f64>,
    pub event: Kind,
}
#[derive(Default)]
pub struct Timeline {
    next: u64,
    pub current: Option<u64>,
    pub file: Option<i64>,
    pub position: Option<f64>,
    entries: HashMap<i64, u64>,
    extracted: HashSet<i64>,
    properties: HashMap<&'static str, i64>,
    observations: VecDeque<Observation>,
    pub sink: Option<std::fs::File>,
    pub diagnostics: super::diagnostics::Interpreter,
}
impl Timeline {
    pub fn with_sink(file: std::fs::File) -> Self {
        Self {
            sink: Some(file),
            ..Self::default()
        }
    }
    pub fn submit(&mut self) {
        self.next += 1;
        self.current = Some(self.next);
        self.file = None;
        self.position = None;
        self.properties.clear();
        self.record(self.current, Kind::Submitted);
    }
    pub fn start(&mut self, entry: i64) {
        if self.entries.len() >= CAPACITY {
            self.entries.clear();
            self.extracted.clear();
        }
        if let Some(id) = self.current {
            self.entries.insert(entry, id);
        }
        self.file = Some(entry);
        self.properties.clear();
        self.record(self.current, Kind::FileStarted { entry });
    }
    pub fn for_entry(&self, entry: i64) -> Option<u64> {
        self.entries.get(&entry).copied()
    }
    pub fn lua(&mut self, m: LuaMessage) {
        let Some(entry) = m.entry else {
            return;
        };
        let Some(id) = self.for_entry(entry) else {
            return;
        };
        if self.extracted.insert(entry) {
            let event = if m.kind == "extraction" {
                Kind::Extraction(m)
            } else {
                Kind::ExtractionUnobserved { entry }
            };
            self.record(Some(id), event);
        }
    }
    pub fn property(&mut self, name: &'static str, value: i64) {
        if self.file.is_some() && self.properties.insert(name, value) != Some(value) {
            self.record(self.current, Kind::Property { name, value });
        }
    }
    pub fn record(&mut self, attempt_id: Option<u64>, mut event: Kind) {
        // Sanitize at the shared storage boundary as well as Lua validation, so
        // future producers cannot accidentally log raw diagnostics first.
        match &mut event {
            Kind::Extraction(m) => m.sanitize(),
            Kind::Log {
                prefix,
                severity,
                text,
            } => {
                *prefix = diagnostic(prefix);
                *severity = diagnostic(severity);
                *text = diagnostic(text);
            }
            Kind::Instrumentation(text) => *text = diagnostic(text),
            _ => {}
        }
        let observation = Observation {
            attempt_id,
            timestamp: Instant::now(),
            position: self.position,
            event,
        };
        self.diagnostics.observe(&observation);
        eprintln!(
            "[attempt {:?} pos={:?}] {:?}",
            observation.attempt_id, observation.position, observation.event
        );
        if self.observations.len() == CAPACITY {
            self.observations.pop_front();
        }
        self.observations.push_back(observation);
        if let Some(file) = &mut self.sink {
            use std::io::{Seek, Write};
            // The developer file is a bounded snapshot, like the in-memory ring.
            let _ = file.rewind();
            let _ = file.set_len(0);
            for item in &self.observations {
                let _ = writeln!(
                    file,
                    "[attempt {:?} pos={:?}] {:?} {:?}",
                    item.attempt_id, item.position, item.timestamp, item.event
                );
            }
        }
    }
    #[allow(dead_code)] // Internal inspection seam; no UI or external-backend contract.
    pub fn drain(&mut self) -> impl Iterator<Item = Observation> + '_ {
        self.observations.drain(..)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn extraction(entry: i64) -> LuaMessage {
        LuaMessage::parse(
            format!(
                r#"{{"version":1,"kind":"extraction","entry":{entry},"hook":"on_load","status":0}}"#
            )
            .as_bytes(),
        )
        .unwrap()
    }
    #[test]
    fn validates_and_redacts_messages() {
        for payload in [
            "",
            "null",
            "{}",
            r#"{"version":2,"kind":"ready"}"#,
            r#"{"version":1,"kind":"extraction","entry":1}"#,
        ] {
            assert!(LuaMessage::parse(payload.as_bytes()).is_none());
        }
        assert!(LuaMessage::parse(&vec![b' '; 8193]).is_none());
        assert_eq!(
            diagnostic("HTTP 403\nhttps://host/?secret=abc\nCookie: private"),
            "HTTP 403\n[redacted]\n[redacted]"
        );
        assert!(diagnostic(&"é".repeat(2000)).len() <= 1024);
    }
    #[test]
    fn late_messages_remain_with_old_attempt_and_duplicates_are_ignored() {
        let mut t = Timeline::default();
        t.submit();
        t.start(10);
        t.submit();
        t.start(11);
        t.lua(extraction(10));
        t.lua(extraction(10));
        t.lua(extraction(999));
        t.lua(extraction(11));
        let records: Vec<_> = t.drain().collect();
        let extractions: Vec<_> = records
            .iter()
            .filter(|r| matches!(r.event, Kind::Extraction(_)))
            .collect();
        assert_eq!(extractions.len(), 2);
        assert_eq!(extractions[0].attempt_id, Some(1));
        assert_eq!(extractions[1].attempt_id, Some(2));
        assert!(records.windows(2).all(|w| w[0].timestamp <= w[1].timestamp));
    }
    #[test]
    fn storage_and_property_transitions_are_bounded() {
        let mut t = Timeline::default();
        t.submit();
        t.start(1);
        t.property("seeking", 0);
        t.property("seeking", 0);
        assert_eq!(t.drain().count(), 3);
        for n in 0..1000 {
            t.record(
                None,
                Kind::CommandFailed {
                    request: n,
                    error: -1,
                },
            );
        }
        assert_eq!(t.drain().count(), CAPACITY);
    }
}

#[cfg(test)]
mod sanitization_tests {
    use super::*;
    #[test]
    fn storage_boundary_sanitizes_before_snapshot_and_interpretation() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut t = Timeline::with_sink(file.reopen().unwrap());
        t.record(None, Kind::Log { prefix:"ffmpeg".into(), severity:"error".into(), text:"Could not open https://media.invalid/shows/private?token=SECRET: HTTP 403 Forbidden".into() });
        let snapshot = std::fs::read_to_string(file.path()).unwrap();
        assert!(snapshot.contains("HTTP 403 Forbidden"));
        assert!(!snapshot.contains("SECRET") && !snapshot.contains("shows/private"));
        assert!(!format!("{:?}", t.drain().next().unwrap()).contains("SECRET"));
    }
}
