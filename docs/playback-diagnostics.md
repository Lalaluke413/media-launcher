# Pipeline-aware playback failures

This slice interprets the existing embedded observations and uses the existing
`browser.error` display. It adds no playback policy, retries, authentication handling,
UI controls, routes, or phone API fields. mpv still owns yt-dlp and streaming. The
external backend's implementation and string errors are unchanged.

## Files changed

- `src/player/diagnostics.rs`: public failure types, separate Display implementation,
  bounded internal interpreter, and synthetic regression tests.
- `src/player/sanitize.rs`: shared bounded sanitization and extractor-prefix recognition.
- `src/player/observation.rs`: sanitize before storage/logging, feed summaries before
  ring eviction, and retain entry IDs for extraction-unobserved records.
- `src/player/embedded.rs`: typed failure handoff, nonblocking evidence grace period,
  and guards against stale entry/command completions affecting a newer attempt.
- `src/player.rs`: public diagnostics module and `Player::take_failure()` accessor.
- `src/main.rs`: format the typed poll failure for the existing `browser.error` string.
- `src/player/scripts/media_launcher_observer.lua`: bound diagnostic transport while
  preserving text for shared Rust sanitization. Hook/extraction behavior is unchanged.
- `src/player/embedded_instrumentation_tests.rs`, `tests/lua_observer.lua`: native
  classification, delayed delivery, HTTP 403, and transport regression fixtures.
- `docs/mpv-instrumentation.md` and this report: updated documentation.

## Types and rules

`PlaybackFailure` exposes `stage`, attempt/entry IDs, yt-dlp status, native mpv error
code, sanitized diagnostic text, and developer log path. Classification does not call
Display and Display does not classify. Callers can match `FailureStage` directly.

| Stage | Required evidence |
| --- | --- |
| `YtDlp(Invocation)` | Failed/non-successful subprocess result with structured `error_string == "init"`. |
| `YtDlp(Extractor { name })` | Nonzero subprocess status and a recognizable `ERROR: [IE_NAME]` stderr prefix. |
| `YtDlp(Other)` | Failed subprocess result without sufficient invocation/extractor evidence. |
| `MpvLoading` | Native end-file Error before initial playback is established (FILE_LOADED then PLAYBACK_RESTART), with no confirmed upstream extraction failure. |
| `MpvPlayback` | Native end-file Error after FILE_LOADED and the initial PLAYBACK_RESTART, with no confirmed upstream extraction failure. |
| `Unknown` | Command, rendering, shutdown, or other failure without sufficient correlated pipeline evidence. |
| `MpvIntegration` | Reserved; current evidence does not reliably prove translation/consumption failures, so this slice never emits it. |

The structured subprocess init marker is the same one used by
[mpv 0.41.0's built-in hook](https://github.com/mpv-player/mpv/blob/v0.41.0/player/lua/ytdl_hook.lua)
for an executable that could not be started. Arbitrary exit statuses, including 127,
do not prove invocation failure. Cancellation does not prove extraction failure.
Status 0 never becomes a yt-dlp failure, including when the resulting media is unusable.

A confirmed upstream extraction failure for the failed entry takes precedence over
its downstream native media-open error. Successful or redirected entries cannot lend
failed extraction evidence or playback boundaries to a different entry. Native EOF,
Stop, Quit, Redirect and other non-error endings do not create failures. Subsequent
playback restarts after seeks do not reset the initial-start boundary.

Extractor identity is **best-effort diagnostic parsing**, not a structured yt-dlp API:
only an anchored `ERROR: [name]` convention is accepted, with a short ASCII identifier
and whitespace after the closing bracket. Arbitrary brackets, numeric/malformed names,
generic log prefixes, and sanitization placeholders are rejected. No identity is
inferred from URL, title, domain, installed plugin list, or success metadata.

Loading/playback boundaries, subprocess status, native error code and init marker
come from **structured observations**. No English mpv log text determines a stage.
HTTP evidence is supplemental text only; HTTP 403 never implies missing authentication.

## Observation lifecycle and application handoff

`Timeline::record()` sanitizes first, feeds the small interpreter, then logs and
updates the existing ring/snapshot. Inspection/draining and eviction do not remove
the interpreter's critical evidence. At most sixteen attempt summaries are retained,
each holding only the current and failed entry, lifecycle flags and bounded extraction
evidence. Existing entry-ID correlation routes late Lua messages to their original
attempt. Unknown/expired IDs are ignored; general mpv logs remain unassigned and are
not included as attributed evidence in user-facing failures.

Polling drains all queued events before interpretation. On an error, playback becomes
inactive, existing stop/cleanup runs, and controls remain available immediately. If
an initialized companion has not yet supplied an extraction outcome, **only the error
report** waits up to 100 ms, nonblockingly, with a scheduled repaint. A result or an
explicit extraction-unobserved message ends that wait. Missing instrumentation uses
immediate native/generic fallback reporting. Deferred reports retain their attempt ID;
reporting an old failure never stops or classifies newer playback. The report queue
is bounded (at eight queued reports it stops waiting and releases the oldest).

`Player::poll()` keeps its `Option<Result<(), String>>` contract and normal success
completion. Immediately after an embedded error, `Player::take_failure()` provides the
typed result once. `main.rs` formats that value into the existing `browser.error`;
if none exists, it uses the existing string. Rendering errors have an Unknown typed
fallback; startup/launch errors retain their existing usable string path. External
polling still returns the original external error and no typed interpretation.

## Sanitization

Lua no longer discards whole URL-bearing lines: doing so lost extractor and HTTP
information. It transports only bounded fields (stderr up to 4096 bytes, small metadata,
never stdout/JSON). Rust's shared sanitizer runs during message validation and again
at the timeline storage boundary, before any application diagnostic logging. The
interpreter and fallback error messages use the same sanitizer.

The sanitizer removes yt-dlp's private video-ID/path prefix, URL/path/query/assignment
tokens (including relative and Windows paths and quoted paths with spaces), common
credential/header text and folded header continuation lines. It preserves surrounding
error prose and line breaks, strips terminal/control/bidirectional formatting, and
limits output to 1024 UTF-8 bytes and input scanning to 16,384 characters. When a
credential-bearing line also contains recognizable HTTP evidence, only its HTTP prefix
and three status digits survive; arbitrary text after the status is not trusted.
Sanitization placeholders cannot become extractor identities. The timeline file and
in-memory observations receive the same safe text.

Filtering arbitrary free text cannot guarantee discovery of every possible secret.
Bounded excerpts may omit a late diagnostic, and conservative filtering can remove
useful text. Explicit user-configured mpv logging, direct third-party stderr, and the
unchanged external backend are outside this embedded sanitized timeline.

## Regression results

Case A, synthetic/private extractor failure through `on_load_fail`, status 1 and
native error -17, produces:

```text
stage = YtDlp(Extractor { name: Some("LxhereSite") })
yt_dlp_status = 1; mpv_error = -17

yt-dlp extractor failed: LxhereSite
ERROR: [LxhereSite] Unable to download JSON metadata: HTTP Error 403: Forbidden
mpv error: -17
Log: <developer timeline path>
```

No relative private path, query/session token, or authentication claim survives.
A native fixture also verifies named extraction failure delivered **after END_FILE**
through the actual Lua bridge and `Player::poll()` / `take_failure()` boundary.

Case B, YouTube extraction metadata with status 0 followed by a media-open error,
produces `MpvLoading`, with status 0 and native error retained. When safe attributed
HTTP evidence is supplied to the pure interpreter, an example display is:

```text
mpv could not load the media
Could not open stream: HTTP Error 403: Forbidden
mpv error: -17
Log: <developer timeline path>
```

That example is synthetic; the exact native code depends on mpv. In the controlled
native HTTP 403 stream test, the heading is likewise mpv loading, while the display
uses libmpv's actual native error description/code. Status-bearing HTTP messages, when mpv emits them, remain in the unassigned
developer timeline and are not copied into the display by assuming a log belongs
to the current file. On this installed build, warning/error-level mpv logs reported
only a sanitized “Failed to open” for this fixture, without the numeric HTTP status;
the test verifies that the server actually served HTTP 403 rather than fabricating
missing telemetry. Successful extraction is therefore distinctly observable from
the downstream stream failure, even though both regression cases involve HTTP 403.

## Verification

On Linux with mpv 0.41.0, Lua, yt-dlp and the existing desktop/OpenGL environment:

- `cargo test --offline`: 55 passed, seven native/desktop tests intentionally ignored.
- `cargo test --offline -- --include-ignored`: 62 passed, including native delayed Lua,
  newer-attempt isolation, successful extraction followed by a controlled HTTP 403,
  existing external extractor plugins, and desktop controls/rendering/resume playback.
- `lua tests/lua_observer.lua src/player/scripts/media_launcher_observer.lua`: passed.
- `cargo clippy --offline --lib -- -D warnings`: passed.
- Strict all-target Clippy reports the pre-existing `unnecessary_lazy_evaluations` at
  `src/browser.rs:64`; all targets pass with only that lint allowed explicitly:
  `cargo clippy --offline --all-targets -- -D warnings -A clippy::unnecessary_lazy_evaluations`.
- `cargo fmt --check` and `git diff --check`: passed.

Pure tests cover both requested regressions, invocation evidence, general failures,
loading/startup/playback boundaries and seek restarts, normal endings, redirects,
consecutive attempts, late extraction, ring eviction/draining, unassigned logs,
unavailable instrumentation, misleading prefixes, cancellation, query/header/path
redaction, snapshot safety, Unicode and bounds. Native fixtures use controlled
executables invoked by mpv and local/data-URL media; no live site is required.

## Remaining limits

- There is no reliable structured MpvIntegration signal yet. Generic ytdl_hook errors
  remain evidence in developer logs, not proof of integration failure.
- Unassigned mpv logs cannot safely supply a file-specific HTTP diagnosis. They remain
  available chronologically in the developer snapshot.
- Evidence arriving after a report is delivered does not revise the displayed error.
  It remains correctly correlated in developer observations while retained. Missing,
  malformed, cancelled, oversized or truncated Lua evidence can reduce attribution.
- Extractor-prefix conventions can change or be imitated; identity is best-effort.
  mpv's private hook property/cleanup behavior remains tied to verified 0.41.0.
- No Windows/macOS execution was performed. No recovery, cause policy, authentication,
  phone API, playback configuration or UI redesign is included.
