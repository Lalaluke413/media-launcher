# Media Launcher

A controller-operated media application for local videos and phone-submitted
URLs, designed for Steam couch setups on Windows and Linux. Video plays inside
the application through libmpv. A separate-window mpv backend remains available.
Native packaging is available for [Arch Linux (AUR)](packaging/arch/README.md),
[Windows](packaging/windows/README.md), and [NixOS](packaging/nix/README.md).
The NixOS and Windows packages await target-machine acceptance testing.

## Install on NixOS

On x86_64 NixOS with flakes enabled, run from a checkout with
`nix run . -- --root "$HOME/Videos"`, or install with `nix profile install .`.
See the [NixOS packaging guide](packaging/nix/README.md) for GitHub flake commands,
declarative installation, and Steam setup.

## Build and run

Install Rust 1.99 or newer with Cargo and a native C/C++ linker. On Windows,
use the MSVC Rust toolchain and Visual Studio Build Tools with the desktop C++
workload and Windows SDK. On Linux, install pkg-config and libudev development
files, plus your desktop's Wayland/X11, libxkbcommon, and OpenGL/EGL libraries.
The application supports both Wayland and X11. Cargo.lock pins Rust dependencies.

For a plain Cargo build, install **libmpv (client API 2)** and **yt-dlp** separately.
The Windows bundle script includes them and Deno; the Arch package declares
system dependencies. Linux builds
look for `libmpv.so.2` or `libmpv.so` beside the executable and then in the system
library search path. On Windows, place `mpv-2.dll` or `libmpv-2.dll` and its native
dependencies beside `media-launcher.exe`, matching its architecture. An explicit
`player.libmpv` path or `--libmpv PATH` can select another installation. Windows
also searches an explicit DLL's containing directory for its dependencies.

For separate-window playback, install mpv and select
`--player-backend external --mpv PATH` instead. A missing libmpv produces an
explanation in the app; it does not silently switch backends. Persistent player and extractor
settings, browser cookies, and plugin directories are described in
[configuration and customization](docs/configuration.md). Existing mpv
customization and resume behavior are preserved; application audio preferences
control volume and mute in embedded playback.

```sh
cargo build --locked --release
cargo run --locked -- --root /path/to/videos
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --check
```

The release executable is `target/release/media-launcher` on Linux and
`target\release\media-launcher.exe` on Windows. Copy it to a stable location,
or install it on PATH with `cargo install --locked --path .`.

Linux example:

```sh
media-launcher --root "$HOME/Videos" --ui-scale 1.5
```

Windows PowerShell example (using explicit paths):

```powershell
.\target\release\media-launcher.exe --root "$env:USERPROFILE\Videos" --libmpv "C:\Tools\mpv\mpv-2.dll" --ui-scale 1.5
```

On first launch, a default per-user `config.toml` and extractor directory are
created. Without a configured library root, the app waits for phone-submitted
URLs. Player defaults to embedded libmpv, the application window to fullscreen,
UI scale to `1.0`, and web listening to `0.0.0.0:8765`. Configuration persists between launches; CLI overrides apply
for one launch. Run `media-launcher --show-paths` to locate customization files.
Relative roots are accepted. `--mpv` accepts an executable path or a command on
PATH for the external backend. `--ui-scale` accepts `0.5`–`4.0` and multiplies
desktop display scaling.
Run `media-launcher --help` for syntax.

On Linux, an optional desktop entry is provided in
[packaging/media-launcher.desktop](packaging/media-launcher.desktop). Copy it to
`~/.local/share/applications/` after installing the executable on PATH. Its
working directory depends on the desktop; specify an absolute `--root` in its
`Exec` line to select your library reliably.

## Steam Big Picture

1. Add the installed executable as a non-Steam game in desktop Steam.
2. Name the shortcut **Media Launcher** and set **Start In** to the executable's
   containing directory.
3. Set **Launch Options** to `--root "PATH TO VIDEOS" --ui-scale 1.5`,
   substituting absolute paths for your platform. With embedded playback, omit
   `--mpv`; add `--libmpv "PATH TO LIBRARY"` if the library is elsewhere. With
   external playback, add `--player-backend external --mpv "PATH TO MPV"` to avoid
   depending on Steam's PATH. Adjust scaling for your TV.
4. Disable Steam Input for this shortcut to use native controller input.
5. On Linux, launch the native executable with compatibility/Proton disabled.

The launcher stays alive during playback so Steam tracks the whole session.
Embedded playback uses Media Launcher's controls in the same window. The external
backend uses the separate mpv installation's own playback/controller bindings.

## Phone URL submission

The video selector shows the phone QR and currently selected address: a large QR
when no library is configured, or a compact sidebar when browsing local files.
The address is shared with the menu's address selection.

When no video is playing, open the menu (Start on a controller or M on a keyboard)
and scan the QR code to open the web UI on your phone. Both devices should be on
the same network. If multiple network addresses are available, select “Next phone
address” to try another.

The initial address prefers `192.168.x.x`, then `10.x.x.x`, then
`172.16.x.x` through `172.31.x.x`, followed by other IPv4 addresses. For an
IPv6 listen address, unique-local addresses (`fc00::/7`) come first. Ties are
sorted numerically. This uses only the address and cannot distinguish LAN
interfaces from VPNs or virtual adapters using the same ranges. Your selected
address is kept across refreshes while it remains available.

While the launcher is running, open `http://COMPUTER-LAN-IP:8765/` on a phone
on the same network and submit an HTTP or HTTPS media URL. Allow the application
through your firewall on the local network if needed. Only one playback can run
at a time. Use `--listen 127.0.0.1:8765` for access from this computer only, or
`--listen IP:PORT` to choose another interface or port. The current endpoint has
no authentication and is intended for a trusted local network. The phone page
also shows playback status and provides pause, seek, volume, mute, and stop
controls for embedded playback. Those commands use the same application actions
as local controls and work while the TV menu is open. The Topcoat page receives
live status over server-sent events, with periodic status checks while the
stream reconnects. The launcher embeds the browser assets in its executable.

During embedded playback, choose **Subtitles** in the TV menu or on the phone
to select a track or turn the primary subtitle track off. Online captions depend
on what the source makes available to mpv and yt-dlp. Local tracks detected by
mpv appear in the same picker.

## Browsing and controls

Lists immediate folders and videos, with folders first. No database, indexing,
or metadata fetching. Dot-prefixed names, broken symlinks, and symlinks outside
the library root are omitted. Supported extensions, case-insensitively:
`mp4 mkv m4v webm avi mov ts m2ts`. Native filesystem paths are retained separately
from display names.

| Controller (physical position) | Keyboard | Action |
| --- | --- | --- |
| D-pad / left stick up/down | Up / Down | Move, clamped at ends |
| A / south | Enter | Open folder / play; retry error |
| B / east | Escape | Parent folder / dismiss error |
| X / west | R | Refresh / retry |
| Start / menu | M | Open application menu |

The stick dead zone is 0.35; repeat starts after 350 ms and repeats every 100 ms.
Controllers can reconnect. Selection and scroll are remembered per directory
for the session; refresh preserves the selected path where possible. Back at
root does nothing. The selected name wraps in the footer.

Embedded playback controls:

| Controller | Keyboard | Action |
| --- | --- | --- |
| A / south | Enter / Space | Play/pause |
| B / east | Escape | Stop and return to launcher |
| D-pad / left stick left/right | Left / Right | Seek −10 / +10 seconds per press |
| D-pad / left stick up/down | Up / Down | Volume up/down |
| Start / menu | M | Open playback menu |
| Y / north | Space | Play/pause (also available while a menu is open) |
| Right stick click | V | Mute/unmute |
| Select / view | F | Toggle application fullscreen |
| — | Q | Exit application |

On-screen buttons support mouse input. EOF and playback errors return to the
launcher with directory selection preserved. Back honors mpv's
`save-position-on-quit` preference by writing its watch-later state before stop.
Window closing during embedded playback shuts down the renderer/player cleanly.
After playback and at startup, controls must be neutral for 200 ms before new
presses are accepted. Start opens a minimal menu containing Resume, Settings,
Stop playback, and Exit application. Opening the menu does not pause playback;
Back closes it. On the launcher, the same menu provides Settings and Exit.

Settings support controller navigation: up/down selects a row, left/right changes
values, and Confirm activates it. Window mode, UI scale, volume, and mute preview
immediately. Save persists these preferences; Cancel restores the previous values.
Controller button assignments can be changed or reset to defaults. Reusing a
button swaps assignments so every action stays reachable. Escape or physical B
cancels button capture. Directional navigation and keyboard bindings remain fixed.

Saving preserves advanced configuration values and original relative paths; CLI
path overrides are not written back. It reformats TOML and preserves the original
annotated file as `config.toml.bak` on the first save. Executable, cookie, and plugin
settings remain available through TOML.

With **external** playback, launcher actions and close requests remain disabled
until mpv exits, and its own bindings handle playback. The separate mpv window
stays above the launcher according to your desktop's window management.

## Errors and diagnostics

Unavailable directories, removed files, failed spawns, and failed player exits
leave the browser usable. Retry with X, dismiss with B, then B again to go back.
The application does not change media ownership or permissions.

External playback writes stdout/stderr per playback; embedded playback writes
libmpv diagnostics per application session. Both use a file named
`media-launcher-<pid>-<timestamp>.log` in the operating system's temporary
directory. Unix logs are created with mode `0600`; Windows logs inherit the
temporary directory's access permissions. The log path appears on stderr and
in unsuccessful-exit errors. Launcher diagnostics also go to stderr.

## Validation

See [validation notes](docs/validation.md) for checks actually performed and
remaining hardware checks. The native Linux rendering/lifecycle test has passed. Embedded playback on
Windows, Steam/controller acceptance, hardware decoding, and Linux Wayland
behavior still require target-machine testing.

The [original v0.1 spec](docs/media-launcher-spec.md) records the historical
single-machine design.

Playback controls and the mouse cursor hide after three seconds without input while video is playing.
Move the mouse or press a keyboard/controller button to reveal them. Controls
stay visible while paused or loading; an explicitly opened menu stays open.
