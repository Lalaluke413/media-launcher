# Browser compositing

The browser paints one opaque screen-space background. Both panels use transparent
frames. The phone area and errors stay outside the animated content.

## Header

Each presentation is a transparent egui vector surface laid out at the full
content width. The stream keeps the latest fully revealed presentation and every
subsequent presentation from the last 200 ms. Adjacent clips select exactly one
presentation at each pixel, so a blank region exposes the background. Each active
edge gets a two-point foreground bar after the strips are painted. Rendering
`Content` alone gives the immediate presentation.

## Directory

Browser layout computes column positions from zero and sizes the current column
against the destination viewport. The moving camera affects visibility, final
placement and live hit testing. It never changes the samples. Translation snaps
to physical pixels to preserve glyph sharpness.

The renderer emits transparent drawing commands into sparse 512 × 256 physical
pixel tiles. Each tile has its own history, including the empty list for
transparent space. A tile's weight for each distinct interval is its duration
within the trailing 150 ms divided by 150 ms. The initial sample covers all
earlier time. Equal consecutive commands do not start a new interval. Repeated
states within a tile share storage and their weights add. Changing viewport
size or scale starts a fresh directory history. Scrolling horizontally preserves
history even for uncached tiles.

The Glow callback rasterizes each distinct visible tile state with ordinary
source-over into transparent RGBA8, using egui's glyph atlas coverage. Overflow
attenuates both RGB and alpha. The shader converts straight sRGB to linear RGB
and premultiplies again before adding weighted samples into RGBA16F. Empty
samples contribute zero without renormalizing the remaining weights. The result
is converted back to premultiplied sRGB and composited once. A single full-weight
state takes a direct path. Within-state painting and final source-over follow
egui's gamma-space convention. Only the temporal average is linear-light.
RGBA8 quantization and half-float accumulation limit numerical precision.

The texture cache and spare pool together hold at most 128 RGBA8 tiles (64 MiB).
One extra RGBA8 scratch tile and one RGBA16F sum tile take 1.5 MiB. Uncached
states can be rendered again from their commands without changing the average.
The browser releases GL resources while hidden by playback or panels and on
shutdown. The callback relies on egui_glow's post-callback state restoration
and restores draw framebuffer, texture and array-buffer bindings explicitly.

The shader path targets desktop OpenGL 3.1+ or GLES 3 with a float or half-float
color buffer extension. Older contexts draw the current tile commands directly
through egui without directory temporal blending. The header and camera still
animate. Run the opt-in native pixel check with
`cargo test --locked --bin media-launcher glow_linear -- --ignored`.
