# NixOS packaging

The flake targets x86_64 Linux. Enable `nix-command` and `flakes` in your Nix
configuration if needed. On NixOS, set
`nix.settings.experimental-features = [ "nix-command" "flakes" ];`.
Use a desktop with working OpenGL drivers (normally `hardware.graphics.enable = true;`).

## Run or install

From a checkout containing the Nix package and its lockfile:

```sh
nix run . -- --root "$HOME/Videos"
nix profile install .
media-launcher --show-paths
```

Once the packaging is on the repository's default branch, you can use GitHub
directly.

```sh
nix run github:Lalaluke413/media-launcher -- --root "$HOME/Videos"
nix profile install github:Lalaluke413/media-launcher
```

Use `nix profile list` and `nix profile upgrade <name>` to update a GitHub
profile install. For a local checkout, update the checkout before upgrading.
For a declarative installation, update the input and rebuild your system or
Home Manager configuration.

Add this input to your configuration flake. Pass `inputs` to your NixOS
modules via `specialArgs = { inherit inputs; };`, or to standalone Home
Manager via `extraSpecialArgs = { inherit inputs; };`.

```nix
inputs.media-launcher.url = "github:Lalaluke413/media-launcher";
```

In a NixOS module:

```nix
{ inputs, ... }:
{
  environment.systemPackages = [
    inputs.media-launcher.packages.x86_64-linux.media-launcher
  ];
}
```

In a Home Manager module:

```nix
{ inputs, ... }:
{
  home.packages = [
    inputs.media-launcher.packages.x86_64-linux.media-launcher
  ];
}
```

With a compatible nixpkgs, you can also use
`pkgs.callPackage ./packaging/nix/package.nix { }` from a copy of the repository.

For Steam, add `/run/current-system/sw/bin/media-launcher` as a non-Steam
game after declarative system installation. Set **Start In** to
`/run/current-system/sw/bin`, leave Proton disabled, and use Steam's launch
options to pass arguments such as `--root "/home/you/Videos"`. Disable Steam
Input for the shortcut when testing direct controller input.

## Maintenance

`nix develop` shares the package's build inputs and adds rustfmt, Clippy,
and the playback executables. The shell supplies the library search path
needed by binaries built with standalone Cargo. The installed executable
has its own ELF RUNPATH.

```sh
nix flake update nixpkgs
nix flake check -L
nix build -L
nix develop --command rustc --version
```

Review and commit the generated `flake.lock`. The intended input is
`nixos-unstable`, whose default Rust is 1.99 at the time of static review.
Verify the actual compiler after updating. Cargo's lockfile supplies the crate
versions and checksums. The package version comes from `Cargo.toml`.

`pkg-config` discovers libudev for gilrs at build time. The package adds
`mpv-unwrapped`'s library output, GLVND, Wayland, libxkbcommon, and the
X11/XCB libraries to the installed binary's RUNPATH after ELF fixup.
The package checks that this mpv output contains `libmpv.so.2`. GLVND
uses the NixOS host graphics drivers. The wrapper appends Nix mpv, yt-dlp,
and Deno to PATH, preserving existing command lookup precedence and explicit
paths. Nixpkgs' yt-dlp also includes its EJS component and defaults to Deno.
The package reuses the desktop entry's themed icon and installs the example
configuration and license under `share/`. The application keeps its normal
per-user configuration and runtime state locations.

## NixOS acceptance test

### A. Build and launch

Nix was unavailable on the Arch implementation machine. This stage is the
first Nix evaluation, build, and runtime check.

The implementation branch is `packaging/nixos`. It starts locally on the
Arch laptop. To transfer the branch before it is published, run this there
and copy the bundle to the NixOS desktop.

```sh
git bundle create /tmp/media-launcher-nixos.bundle packaging/nixos
```

On NixOS:

```sh
git clone https://github.com/Lalaluke413/media-launcher.git
cd media-launcher
git fetch /path/to/media-launcher-nixos.bundle packaging/nixos:packaging/nixos
git switch packaging/nixos
```

If the branch has been published, use
`git clone --branch packaging/nixos https://github.com/Lalaluke413/media-launcher.git`
instead. Generate and commit the lockfile if it is missing. Committing it
lets Git-backed flake inputs read it on the next step.

```sh
nix flake lock
git add flake.lock
git commit -m "Lock nixpkgs for Media Launcher"
```

```sh
nix flake show
nix flake check -L
nix build -L .#media-launcher
nix develop --command rustc --version
env -u LD_LIBRARY_PATH PATH= ./result/bin/media-launcher --help
./result/bin/media-launcher --root "$HOME/Videos"
nix run . -- --root "$HOME/Videos"
```

Expect the default app and shell and both package names under x86_64-linux,
passing build and install checks, Rust 1.99 or newer, and the same launcher
window from both launch commands. Inspect installed assets and the runtime
closure with:

```sh
find -L result/bin result/share -type f
nix path-info -r ./result | grep -E 'mpv|yt-dlp|deno|udev|glvnd|wayland|xkbcommon'
```

### B. Application functionality

1. Browse a directory and play a local video. Confirm video and audio work,
   then pause, seek, and stop. Repeat with a physical controller.
2. Run `./result/bin/media-launcher --player-backend external --root "$HOME/Videos"`.
   Play the same file and confirm mpv opens its own window and exits normally.
3. In embedded mode, open the phone page at the address shown by the launcher.
   Submit a known-working remote URL and verify playback. Repeat with a URL
   handled by your own yt-dlp plugin if configured.
4. Run `./result/bin/media-launcher --show-paths`. Verify that your user
   config, mpv options, and plugin settings still apply. If you use explicit
   overrides, repeat the relevant playback test with your `--libmpv`,
   `--mpv`, or `--yt-dlp` path.

### C. Graphics and windowing

Run the following from a Wayland session, then play a local video. The
window and video should render with X11 unavailable to the application.

```sh
env -u DISPLAY ./result/bin/media-launcher --root "$HOME/Videos"
```

Run the X11 test from an X11 session or under XWayland with a valid DISPLAY.

```sh
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET ./result/bin/media-launcher --root "$HOME/Videos"
```

To verify hardware decoding in embedded playback, copy your launcher config
to a temporary file in the same directory and add `--hwdec=auto` and
`--log-file=/tmp/media-launcher-hwdec.log` to its `[player].args` array.
Launch with `--config /path/to/temporary-config.toml` and play a local clip
in a codec your GPU supports.

```sh
grep -Ei 'Using hardware decoding|Using software decoding|hwdec' /tmp/media-launcher-hwdec.log
```

Expect `Using hardware decoding (...)` when the decoder is active. If it
falls back, compare the same clip with
`nix develop --command mpv --hwdec=auto /path/to/test-video.mp4`.
Use a local clip for this check because raw mpv logs can contain media paths
and URLs. Return to your normal config afterward.

### D. Declarative installation and Steam

Use the NixOS module above. For this unpublished branch on the desktop,
point the configuration flake at your checked-out Git repository:

```nix
inputs.media-launcher.url = "git+file:///home/you/media-launcher?ref=packaging/nixos";
```

Replace the absolute path with your checkout's path. After the branch is
published, use `github:Lalaluke413/media-launcher/packaging/nixos`. Apply
your configuration with your normal `nixos-rebuild switch --flake` command.
Then run:

```sh
/run/current-system/sw/bin/media-launcher --root "$HOME/Videos"
```

Open **Media Launcher** from your desktop's app menu. Add the same stable
system executable to Steam with the settings above. Launch it from Steam,
play a video, control it with the physical controller, then quit and confirm
Steam returns to its library or Big Picture view.

### Troubleshooting

Check paths with `media-launcher --show-paths` and read the playback log
reported on stderr or in the playback error. If a library fails to load, run:

```sh
LD_DEBUG=libs ./result/bin/media-launcher --root "$HOME/Videos" 2>/tmp/media-launcher-loader.log
grep -E 'libmpv|libEGL|libGLX|libwayland|libX11|libxkbcommon' /tmp/media-launcher-loader.log
ls -l /run/opengl-driver/lib
```

Check the installed wrapper's PATH and test the bundled tools in the shell:

```sh
head -n 8 "$(readlink -f ./result/bin/media-launcher)"
nix develop --command sh -c 'mpv --version && yt-dlp --version && deno --version'
ls -l /dev/input/by-id/ /dev/input/event*
```

If a controller appears but is unavailable, check its event device's read
permissions for your desktop user. If Steam alone fails, compare a normal
terminal launch of the same system executable with a Steam launch using
`%command% > /tmp/media-launcher-steam.log 2>&1` in Launch Options. Check
whether Proton or Steam Input is enabled and inspect the first error in the log.
