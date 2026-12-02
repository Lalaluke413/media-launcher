use super::{mpv, sanitize::diagnostic};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubtitleTrack {
    pub id: i64,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubtitleState {
    pub entry: i64,
    pub selected: Option<i64>,
    pub tracks: Vec<SubtitleTrack>,
}

#[derive(Clone, Copy)]
pub struct SubtitleSelection {
    pub entry: i64,
    pub track: Option<i64>,
}

/// Called while the mpv-owned node and all its children are still live.
pub(super) unsafe fn tracks(node: &mpv::Node) -> Vec<SubtitleTrack> {
    // SAFETY: libmpv owns each child and the root is live for this entire call.
    unsafe {
        node.array()
            .iter()
            .filter_map(|track| {
                if track.field(c"type")?.string()?.to_bytes() != b"sub" {
                    return None;
                }
                let id = track.field(c"id")?.integer().filter(|id| *id > 0)?;
                let lang = label(track.field(c"lang"));
                let title = label(track.field(c"title"));
                let label = track_label(id, lang, title);
                Some(SubtitleTrack { id, label })
            })
            .collect()
    }
}

unsafe fn label(node: Option<&mpv::Node>) -> Option<String> {
    // SAFETY: the caller keeps the node and its string alive for this copy.
    safe_label(&unsafe { node?.string()? }.to_string_lossy())
}

fn safe_label(value: &str) -> Option<String> {
    let safe = diagnostic(value);
    if safe.contains("[redacted]") {
        return None;
    }
    let label: String = safe.lines().next()?.chars().take(80).collect();
    (!label.is_empty()).then_some(label)
}

fn track_label(id: i64, lang: Option<String>, title: Option<String>) -> String {
    match (lang, title) {
        (Some(lang), Some(title)) if !lang.eq_ignore_ascii_case(&title) => {
            format!("{lang} — {title}")
        }
        (Some(label), _) | (_, Some(label)) => label,
        _ => format!("Track {id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_fall_back_when_metadata_is_missing_or_contains_addresses() {
        assert_eq!(track_label(3, None, None), "Track 3");
        let title = safe_label("English https://example.invalid/caption?token=secret");
        assert_eq!(track_label(3, safe_label("en"), title), "en");
        assert_eq!(safe_label("日本語").as_deref(), Some("日本語"));
    }
}
