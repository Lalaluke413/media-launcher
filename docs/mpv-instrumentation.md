# First-pass embedded mpv instrumentation

The subsequent [pipeline failure interpreter](playback-diagnostics.md) builds on this
layer and supersedes the original Lua sanitization and completion-reporting details.

This change collects evidence without changing extraction arguments, stream selection,
playback completion/error semantics, resume handling, UI, phone routes, or recovery.
Rust still delegates extraction and streaming entirely to mpv. No retries are added.
The external backend is unchanged.

## Files

- `src/player/scripts/media_launcher_observer.lua`: bundled extraction observer.
- `src/player/observation.rs`: records, validation, redaction, bounded timeline and tests.
- `src/player/mpv.rs`: client-name/log subscriptions and native event ABI payloads.
- `src/player/embedded.rs`: initialization, event collection, optional properties,
  command correlation, and internal `drain_observations()` inspection seam.
- `src/player/embedded_instrumentation_tests.rs`: controlled native bridge fixtures.
- `src/player.rs`: internal module declaration.
- `Cargo.toml`, `Cargo.lock`: serde_json dependency.
- `tests/lua_observer.lua`: deterministic Lua hook/shape/redaction fixtures.
- This report. The existing local `.gitignore` edit was left alone.

## Registration and transport

The companion is embedded with `include_str!`, written to a private temporary Lua file,
and loaded with `load-script` before renderer creation and before playback is exposed.
The host obtains its real client name with `mpv_client_name()` and supplies it as a
validated Lua string; it does not assume the name is `main`. The installed mpv 0.41.0
successfully delivered messages to this client in the native tests.

Lua sends `script-message-to <client> media-launcher/observer-v1 <JSON>`.
Rust consumes `MPV_EVENT_CLIENT_MESSAGE` (16), requiring exactly two arguments,
the namespaced identifier, version 1, known fields/kinds, an entry ID for file
observations, and a valid hook for extraction records. Invalid payloads produce
an instrumentation diagnostic without affecting playback.

`load-script` does not promise synchronous initialization. Lua sends `ready` only
after registering every hook. Initialization drains events until that message or a
two-second deadline. Script creation/load errors and readiness timeout are recorded;
playback remains usable. Property observers are registered **after** this handshake
so their initial notifications, including the existing resume preference, reach the
normal event loop. A late ready message is reported as late readiness.

Verified against the [mpv 0.41.0 built-in hook](https://github.com/mpv-player/mpv/blob/v0.41.0/player/lua/ytdl_hook.lua):
extraction hooks have priority 10, the result is published in
`user-data/mpv/ytdl/json-subprocess-result`, and cleanup is priority 50 during
`on_after_end_file`. Our reset hook runs at priority 5, capture hooks at priority 30
for both `on_load` and `on_load_fail`, and absence reporting at priority 30 during
`on_after_end_file`. The companion never changes that property or the built-in hook.
See also the [client ABI](https://github.com/mpv-player/mpv/blob/v0.41.0/include/mpv/client.h)
and [event/hook/property documentation](https://github.com/mpv-player/mpv/blob/v0.41.0/DOCS/man/input.rst).

## Signals and correlation

Each accepted launch gets a monotonic attempt ID and submission record. Native
start-file entry IDs map to attempts, including redirected entries within an attempt.
Lua reads the playing playlist entry's ID in the early hook and includes it in each
message. Late extraction messages use that mapping, never the latest attempt ID;
unknown IDs are dropped. One extraction/absence record is accepted per entry.
A pre-existing result at the early hook is conservatively treated as stale rather
than reused. Redirects retain their own end event without completing public playback.

Captured signals:

- Native start-file, file-loaded, playback-restart, seek, end-file and shutdown events.
  Restart is deliberately not called “first playback started”: it also follows seeking.
- End reason (`Eof`, `Stop`, `Quit`, `Error`, `Redirect`, or unknown raw value), native
  error code, and entry ID. EOF is mpv's reported outcome, not proof of a complete download.
- Asynchronous command failure code and unique request ID, associated with the attempt
  that submitted the command. Existing command completion behavior is preserved.
- Extraction exit status, error string, killed flag when published, bounded stderr,
  extractor/title/selected format IDs when present and parseable, and capture hook.
  Exit status 0 is process success; it does not prove the extracted media is playable.
- Optional `paused-for-cache` and `seeking` transitions; buffering occupancy in deciles
  from `cache-buffering-state`. These percentages describe buffering, not download progress.
- Warning/error/fatal mpv log component, level, and sanitized text. No English log text
  becomes an authoritative typed failure. An event-queue overflow is reported as lost evidence.

Records use monotonic Rust receipt timestamps and the latest observed playback position;
position is contextual and can lag a seek. The ring, entry correlation history and
outstanding command history are bounded to 256. Resetting an exhausted correlation
history loses old associations instead of assigning late messages to a newer attempt.
Properties are deduplicated per file and do not record every time-pos update.

The existing embedded diagnostic file path now contains a bounded sanitized timeline
snapshot instead of application-enabled raw mpv log-file output. The same events go to
stderr. Individual free-text fields are capped at 1024 UTF-8 bytes in Rust; Lua bounds
transport (stderr up to 4096 bytes, smaller metadata fields), and payloads above
8192 bytes are rejected. The shared Rust sanitizer runs before interpretation,
logging and storage; it removes paths, queries and credentials while retaining
safe surrounding HTTP/error prose. Lua parses stdout only up to 4 MiB for optional
metadata; it never sends or stores the extraction JSON in the timeline. No input
media URL is included in submission records.
User-configured mpv logging and third-party direct stderr output remain outside this
sanitized timeline; free-text redaction is conservative filtering, not a guarantee
against arbitrary secrets in arbitrary text.

## Limits and compatibility

- mpv skips result publication when the subprocess was killed. `ExtractionUnobserved`
  therefore means **no extraction result observed**, not proof that yt-dlp did not run.
  It also covers local/direct playback, malformed result objects, stale results, and
  unsupported publication behavior. A script initialization failure is reported separately.
- Logs have no entry/request IDs. They are deliberately recorded with no attempt ID;
  their position in the timeline supplies timing context without falsely attaching
  delayed diagnostics to a new attempt. Property notifications are coalesced snapshots,
  not an exact history of every internal transition. Native file lifecycle events
  follow the event queue's ordering; Lua extraction messages have explicit entry IDs.
- Receipt order is not an exact execution trace across mpv's threads. Absence messages
  can arrive after end-file. Shutdown is captured if delivered to the polled client;
  process crashes or final handle destruction cannot guarantee a delivered shutdown event.
- Warning-level logs omit debug extraction internals. Metadata can be absent or shaped
  differently, especially for playlists, live streams, malformed output and large JSON.
- No demuxer-cache-state observer is added in this pass. There is no byte download
  progress, network request tracing, or reliable inference of an HTTP failure category.
- Future mpv changes to hook priorities, publication/cleanup, or playlist ID behavior
  require rerunning the fixture suite. The stable client ABI remains dynamically loaded;
  the companion's private built-in-hook property contract is specific to verified 0.41.0.
- Readiness can delay startup by up to two seconds on failure. Bounded diagnostics
  intentionally evict older evidence. No Windows/macOS native execution was performed.

## Verification

On Linux with installed mpv 0.41.0, Lua, yt-dlp and a working OpenGL display:

- `cargo test --offline`: 40 passed; four native/desktop tests intentionally ignored.
- `cargo test --offline -- --include-ignored`: 44 passed, including the two new native
  bridge tests, existing external extractor/plugin test and existing embedded desktop
  rendering/control/resume/repeated-playback/error/extractor acceptance test.
- `lua tests/lua_observer.lua src/player/scripts/media_launcher_observer.lua`: passed.
- `cargo clippy --offline --lib -- -D warnings`: passed.
- All-target strict Clippy reports an existing `unnecessary_lazy_evaluations` in
  `src/browser.rs:64`; this unrelated line was not changed.
- Formatting and `git diff --check`: passed.

The controlled executable is invoked **by mpv's built-in hook**, never by application
Rust. It emits fixed JSON and diagnostics; a data-URL WAV fixture provides successful
media without network access. A closed loopback endpoint forces the native-open
failure path. Native tests cover success/failure through on_load, success/failure
through on_load_fail, extraction success followed by media-open failure, successive
local/remote attempts, no duplicate/stale extraction records, stopping while loading,
and invalid/no-ready scripts with subsequent playback still usable. Lua fixtures
also cover malformed/absent results, fallback deduplication, stale property rejection,
bounded diagnostics and format-ID selection. Rust tests cover malformed/oversized
messages, redaction, transition deduplication, bounded storage, receipt ordering and
late-message attempt correlation. No automated test depends on live YouTube.

## Example timelines

Condensed from controlled native fixture observations (fields omitted for readability):

```text
[attempt 1] Submitted -> FileStarted entry=1
[attempt 1] Extraction hook=on_load status=0 extractor=fixture formats=test
[attempt 1] FileLoaded -> PlaybackRestart
[attempt 1] End reason=Eof error=0

[attempt 3] Submitted -> FileStarted entry=3
[attempt 3] Extraction hook=on_load status=1 stderr="controlled diagnostic"
[attempt 3] End reason=Error error=-13

[attempt 4] Submitted -> FileStarted entry=4
[attempt 4] Extraction hook=on_load status=0 extractor=fixture title="Bad media"
[attempt 4] End reason=Error error=-17
```

The third timeline distinctly exposes successful extraction-process completion followed
by downstream media-open failure, with no file-loaded or playback-restart observation.
These fixture codes are evidence, not a new classification policy or recovery trigger.
