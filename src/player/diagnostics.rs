//! Pipeline attribution from correlated evidence, independent of UI and log prose.
use super::{
    observation::{EndReason, Kind, LuaMessage, Observation},
    sanitize::{diagnostic, extractor_prefix},
};
use std::{collections::VecDeque, fmt, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YtDlpFailure {
    /// mpv's structured subprocess error_string is exactly "init".
    Invocation,
    /// Best-effort yt-dlp ERROR: [IE_NAME] diagnostic convention.
    Extractor {
        name: Option<String>,
    },
    Other,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureStage {
    YtDlp(YtDlpFailure),
    /// Reserved: current observations do not prove a translation/integration error.
    MpvIntegration,
    MpvLoading,
    MpvPlayback,
    Unknown,
}
#[derive(Clone, Debug)]
pub struct PlaybackFailure {
    pub attempt_id: Option<u64>,
    pub entry_id: Option<i64>,
    pub stage: FailureStage,
    pub yt_dlp_status: Option<i32>,
    pub mpv_error: Option<i32>,
    pub diagnostic: String,
    pub log_path: Option<PathBuf>,
}
impl PlaybackFailure {
    pub(super) fn unknown(attempt_id: Option<u64>, message: &str, log_path: PathBuf) -> Self {
        Self {
            attempt_id,
            entry_id: None,
            stage: FailureStage::Unknown,
            yt_dlp_status: None,
            mpv_error: None,
            diagnostic: diagnostic(message),
            log_path: Some(log_path),
        }
    }
}
impl fmt::Display for PlaybackFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.stage {
            FailureStage::YtDlp(YtDlpFailure::Invocation) => {
                write!(f, "yt-dlp could not be started")?
            }
            FailureStage::YtDlp(YtDlpFailure::Extractor { name: Some(name) }) => {
                write!(f, "yt-dlp extractor failed: {name}")?
            }
            FailureStage::YtDlp(YtDlpFailure::Extractor { name: None }) => {
                write!(f, "yt-dlp extractor failed")?
            }
            FailureStage::YtDlp(YtDlpFailure::Other) => write!(f, "yt-dlp failed")?,
            FailureStage::MpvIntegration => write!(f, "mpv could not use the extraction result")?,
            FailureStage::MpvLoading => write!(f, "mpv could not load the media")?,
            FailureStage::MpvPlayback => write!(f, "mpv playback failed")?,
            FailureStage::Unknown => write!(f, "Playback failed")?,
        }
        if !self.diagnostic.is_empty() {
            write!(f, "\n{}", self.diagnostic)?;
        }
        if let Some(code) = self.mpv_error {
            write!(f, "\nmpv error: {code}")?;
        }
        if let Some(path) = &self.log_path {
            write!(f, "\nLog: {}", path.display())?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Extraction {
    status: Option<i32>,
    failure: Option<YtDlpFailure>,
    detail: String,
}
impl From<&LuaMessage> for Extraction {
    fn from(m: &LuaMessage) -> Self {
        let detail = diagnostic(
            m.stderr
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(m.error.as_deref())
                .unwrap_or_default(),
        );
        let failed = m.killed != Some(true)
            && m.status != Some(0)
            && (m.status.is_some_and(|s| s != 0) || m.error.as_deref() == Some("init"));
        let failure = if !failed {
            None
        } else if m.error.as_deref() == Some("init") {
            Some(YtDlpFailure::Invocation)
        } else if let Some(name) = detail
            .lines()
            .find_map(|l| extractor_prefix(l).map(|(name, _)| name.to_owned()))
        {
            Some(YtDlpFailure::Extractor { name: Some(name) })
        } else {
            Some(YtDlpFailure::Other)
        };
        Self {
            status: m.status,
            failure,
            detail,
        }
    }
}
#[derive(Clone, Debug, Default)]
struct EntryEvidence {
    id: i64,
    loaded: bool,
    started: bool,
    extraction_observed: bool,
    extraction: Option<Extraction>,
    error: Option<i32>,
}
#[derive(Default)]
struct Attempt {
    id: u64,
    current: Option<EntryEvidence>,
    failed: Option<EntryEvidence>,
}
/// A compact summary fed directly by Timeline::record, before ring eviction.
/// Only the current and failed entry are needed; redirected/successful entries
/// cannot supply a failed child's extraction evidence. No uncorrelated logs enter it.
#[derive(Default)]
pub(super) struct Interpreter {
    attempts: VecDeque<Attempt>,
}
impl Interpreter {
    pub fn observe(&mut self, observation: &Observation) {
        let Some(id) = observation.attempt_id else {
            return;
        };
        if matches!(observation.event, Kind::Submitted) {
            if self.attempts.len() == 16 {
                self.attempts.pop_front();
            }
            self.attempts.push_back(Attempt {
                id,
                ..Attempt::default()
            });
        }
        let Some(attempt) = self.attempts.iter_mut().find(|a| a.id == id) else {
            return;
        };
        match &observation.event {
            Kind::FileStarted { entry } => {
                attempt.current = Some(EntryEvidence {
                    id: *entry,
                    ..EntryEvidence::default()
                })
            }
            Kind::FileLoaded => {
                if let Some(e) = &mut attempt.current {
                    e.loaded = true;
                }
            }
            Kind::PlaybackRestart => {
                if let Some(e) = &mut attempt.current {
                    e.started |= e.loaded;
                }
            }
            Kind::Extraction(m) => {
                for e in [&mut attempt.current, &mut attempt.failed]
                    .into_iter()
                    .flatten()
                {
                    if Some(e.id) == m.entry && !e.extraction_observed {
                        e.extraction = Some(Extraction::from(m));
                        e.extraction_observed = true;
                    }
                }
            }
            Kind::ExtractionUnobserved { entry } => {
                for e in [&mut attempt.current, &mut attempt.failed]
                    .into_iter()
                    .flatten()
                {
                    if e.id == *entry {
                        e.extraction_observed = true;
                    }
                }
            }
            Kind::End {
                reason,
                error,
                entry,
            } => {
                if *reason == EndReason::Error {
                    let mut e = if attempt.current.as_ref().is_some_and(|e| e.id == *entry) {
                        attempt.current.take().unwrap()
                    } else {
                        EntryEvidence {
                            id: *entry,
                            ..EntryEvidence::default()
                        }
                    };
                    e.error = Some(*error);
                    attempt.failed = Some(e);
                } else if attempt.current.as_ref().is_some_and(|e| e.id == *entry) {
                    attempt.current = None;
                }
            }
            _ => {}
        }
    }
    pub fn awaiting_extraction(&self, id: u64) -> bool {
        self.attempts
            .iter()
            .find(|a| a.id == id)
            .and_then(|a| a.failed.as_ref())
            .is_some_and(|e| !e.extraction_observed)
    }
    pub fn failure(&self, id: u64, description: &str, log: PathBuf) -> Option<PlaybackFailure> {
        let e = self.attempts.iter().find(|a| a.id == id)?.failed.as_ref()?;
        let extraction = e.extraction.as_ref();
        let upstream = extraction.and_then(|e| e.failure.clone());
        let stage = if let Some(f) = upstream {
            FailureStage::YtDlp(f)
        } else if e.started {
            FailureStage::MpvPlayback
        } else {
            FailureStage::MpvLoading
        };
        let detail = if matches!(stage, FailureStage::YtDlp(_)) {
            extraction.map(|e| e.detail.clone()).unwrap_or_default()
        } else {
            diagnostic(description)
        };
        Some(PlaybackFailure {
            attempt_id: Some(id),
            entry_id: Some(e.id),
            stage,
            yt_dlp_status: extraction.and_then(|e| e.status),
            mpv_error: e.error,
            diagnostic: detail,
            log_path: Some(log),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::observation::Timeline;
    fn timeline() -> Timeline {
        let mut t = Timeline::default();
        t.submit();
        t.start(10);
        t
    }
    fn extraction(entry: i64, status: i32, stderr: &str, error: &str) -> LuaMessage {
        LuaMessage::parse(serde_json::json!({"version":1,"kind":"extraction","entry":entry,"hook":"on_load_fail","status":status,"stderr":stderr,"error":error,"extractor":"youtube"}).to_string().as_bytes()).unwrap()
    }
    fn end(t: &mut Timeline, entry: i64, reason: EndReason) {
        t.record(
            t.current,
            Kind::End {
                reason,
                error: -17,
                entry,
            },
        );
    }
    fn failure(t: &Timeline) -> PlaybackFailure {
        t.diagnostics
            .failure(
                t.current.unwrap(),
                "Failed to recognize file format",
                "test.log".into(),
            )
            .unwrap()
    }
    const PRIVATE: &str = "ERROR: [LxhereSite] shows/private/movie?session=SECRET: Unable to download JSON metadata: HTTP Error 403: Forbidden";
    #[test]
    fn named_extractor_failure_precedes_downstream_mpv_error() {
        let mut t = timeline();
        t.lua(extraction(10, 1, PRIVATE, ""));
        end(&mut t, 10, EndReason::Error);
        let f = failure(&t);
        assert_eq!(
            f.stage,
            FailureStage::YtDlp(YtDlpFailure::Extractor {
                name: Some("LxhereSite".into())
            })
        );
        assert_eq!(f.yt_dlp_status, Some(1));
        assert_eq!(f.mpv_error, Some(-17));
        let display = f.to_string();
        for wanted in [
            "LxhereSite",
            "Unable to download JSON metadata",
            "HTTP Error 403: Forbidden",
            "test.log",
        ] {
            assert!(display.contains(wanted));
        }
        for unwanted in [
            "SECRET",
            "shows/",
            "authentication",
            "sign in",
            "Failed to recognize",
        ] {
            assert!(!display.contains(unwanted));
        }
    }
    #[test]
    fn successful_extraction_then_stream_failure_is_loading() {
        let mut t = timeline();
        t.lua(extraction(10, 0, "HTTP Error 403: Forbidden", ""));
        end(&mut t, 10, EndReason::Error);
        let f = t
            .diagnostics
            .failure(
                1,
                "Could not open stream: HTTP Error 403: Forbidden",
                "test.log".into(),
            )
            .unwrap();
        assert_eq!(f.stage, FailureStage::MpvLoading);
        assert_eq!(f.yt_dlp_status, Some(0));
        assert!(f.to_string().contains("HTTP Error 403"));
    }
    #[test]
    fn invocation_requires_explicit_subprocess_init_error() {
        for (status, error, stage) in [
            (1, "", YtDlpFailure::Other),
            (127, "", YtDlpFailure::Other),
            (-3, "init", YtDlpFailure::Invocation),
        ] {
            let mut t = timeline();
            t.lua(extraction(10, status, "", error));
            end(&mut t, 10, EndReason::Error);
            assert_eq!(failure(&t).stage, FailureStage::YtDlp(stage));
        }
    }
    #[test]
    fn misleading_prefixes_and_success_metadata_do_not_identify_failure() {
        for stderr in [
            "[LxhereSite] failed",
            "note: [LxhereSite] failed",
            "ERROR: [download] failed",
            "ERROR: [403] failed",
            "ERROR: [A/B] failed",
            "WARNING: [Site] failed",
            "ERROR: [Site]failed",
            "\0[Site]\0 failure",
        ] {
            let mut t = timeline();
            t.lua(extraction(10, 1, stderr, ""));
            end(&mut t, 10, EndReason::Error);
            assert_eq!(failure(&t).stage, FailureStage::YtDlp(YtDlpFailure::Other));
        }
    }
    #[test]
    fn established_playback_requires_loaded_and_initial_restart() {
        for (loaded, restart, expected) in [
            (false, false, FailureStage::MpvLoading),
            (true, false, FailureStage::MpvLoading),
            (false, true, FailureStage::MpvLoading),
            (true, true, FailureStage::MpvPlayback),
        ] {
            let mut t = timeline();
            if loaded {
                t.record(Some(1), Kind::FileLoaded);
            }
            if restart {
                t.record(Some(1), Kind::PlaybackRestart);
                t.record(Some(1), Kind::Seek);
                t.record(Some(1), Kind::PlaybackRestart);
            }
            end(&mut t, 10, EndReason::Error);
            assert_eq!(failure(&t).stage, expected);
        }
    }
    #[test]
    fn non_error_ends_never_become_failures_even_with_bad_extraction() {
        for reason in [
            EndReason::Eof,
            EndReason::Stop,
            EndReason::Quit,
            EndReason::Redirect,
            EndReason::Unknown(99),
        ] {
            let mut t = timeline();
            t.lua(extraction(10, 1, PRIVATE, ""));
            end(&mut t, 10, reason);
            assert!(
                t.diagnostics
                    .failure(1, "error", "test.log".into())
                    .is_none()
            );
        }
    }
    #[test]
    fn redirect_entries_do_not_mix_boundaries_or_extraction_results() {
        let mut t = timeline();
        t.lua(extraction(10, 1, PRIVATE, ""));
        t.record(Some(1), Kind::FileLoaded);
        t.record(Some(1), Kind::PlaybackRestart);
        end(&mut t, 10, EndReason::Redirect);
        t.start(11);
        end(&mut t, 11, EndReason::Error);
        assert_eq!(failure(&t).stage, FailureStage::MpvLoading);
        assert_eq!(failure(&t).entry_id, Some(11));
    }
    #[test]
    fn late_extraction_after_end_is_still_primary_and_does_not_cross_attempts() {
        let mut t = timeline();
        end(&mut t, 10, EndReason::Error);
        assert!(t.diagnostics.awaiting_extraction(1));
        t.submit();
        t.start(11);
        end(&mut t, 11, EndReason::Error);
        t.lua(extraction(10, 1, PRIVATE, ""));
        assert_eq!(failure(&t).stage, FailureStage::MpvLoading);
        assert!(!t.diagnostics.awaiting_extraction(1));
        assert!(matches!(
            t.diagnostics
                .failure(1, "error", "test.log".into())
                .unwrap()
                .stage,
            FailureStage::YtDlp(YtDlpFailure::Extractor { .. })
        ));
    }
    #[test]
    fn summary_survives_ring_eviction_and_inspection() {
        let mut t = timeline();
        t.lua(extraction(10, 1, PRIVATE, ""));
        for n in 0..600 {
            t.record(
                Some(1),
                Kind::Property {
                    name: "cache",
                    value: n,
                },
            );
        }
        assert_eq!(t.drain().count(), 256);
        end(&mut t, 10, EndReason::Error);
        assert!(matches!(
            failure(&t).stage,
            FailureStage::YtDlp(YtDlpFailure::Extractor { .. })
        ));
    }
    #[test]
    fn instrumentation_unavailability_and_uncorrelated_logs_do_not_invent_a_stage() {
        let mut t = timeline();
        t.record(None, Kind::Instrumentation("missing script".into()));
        t.record(
            None,
            Kind::Log {
                prefix: "ytdl_hook".into(),
                severity: "error".into(),
                text: PRIVATE.into(),
            },
        );
        end(&mut t, 10, EndReason::Error);
        assert_eq!(failure(&t).stage, FailureStage::MpvLoading);
        let unknown = PlaybackFailure::unknown(None, "Rendering failed", "test.log".into());
        assert_eq!(unknown.stage, FailureStage::Unknown);
        assert!(unknown.to_string().contains("Rendering failed"));
    }
    #[test]
    fn absent_extraction_stops_waiting_without_implying_extraction_failure() {
        let mut t = timeline();
        end(&mut t, 10, EndReason::Error);
        let m = LuaMessage::parse(br#"{"version":1,"kind":"extraction-unobserved","entry":10}"#)
            .unwrap();
        t.lua(m);
        assert!(!t.diagnostics.awaiting_extraction(1));
        assert_eq!(failure(&t).stage, FailureStage::MpvLoading);
    }
    #[test]
    fn cancellation_and_contradictory_success_do_not_prove_extraction_failure() {
        for (status, error, killed) in [(0, "init", false), (1, "", true)] {
            let mut t = timeline();
            let mut m = extraction(10, status, PRIVATE, error);
            m.killed = Some(killed);
            t.lua(m);
            end(&mut t, 10, EndReason::Error);
            assert_eq!(failure(&t).stage, FailureStage::MpvLoading);
        }
    }
}
