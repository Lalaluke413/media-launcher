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

## Directory coordinates and movement

The transparent directory surface consists of egui drawing commands. Each
column's x origin is the sum of its preceding measured widths. Rows and the
single selection cursor share column-local content coordinates, with a row
height of 52 egui points. The vertical camera subtracts its position from both
before column clipping. The horizontal camera translates the directory within
the screen viewport. Hit testing uses these same positions for live active rows.

Keyboard and controller selection update immediately. The next scroll target
starts from the previous target and moves only far enough to restore the
[configured margin](configuration.md#settings), subject to content bounds.
The wheel adjusts that target independently. Each column remembers its target.

Cursor and vertical camera positions use the same timestamp and 100 ms cubic
ease-out. Equal movement cancels on screen. A changed target starts from the
current interpolated position. An unchanged target keeps its original timing.
The horizontal camera uses the same interpolation with a 200 ms duration.

The destination viewport reserves 480 egui points for the active column, or
the entire viewport if narrower. It fits the longest suffix of whole ancestors
in the remaining space. The active column fills all leftover space, using the
destination rather than the moving camera position. Only directory names
determine cached ancestor widths. For three 300-point ancestors at a width of
1280 points, the first scrolls out and the active column gets 680 points.

## Column appearance

Each directory path has a chronological history of active, ancestor and absent
roles. A role's weight is the fraction of the preceding 150 ms spent in that
role. Startup roles extend indefinitely into the past. Changes retain their
original times even during rapid reversals. Selection, scroll, geometry and
content changes never add role intervals.

Each visible label is drawn once per column. Active and ancestor weights scale
the respective foreground and highlight colors in egui's premultiplied sRGBA
space. Absence contributes transparent black. Separators use the combined
visible weight. Overflow attenuates glyph vertices over the final 48 points,
independently of the background. A cursor fill is drawn behind the labels.

The browser view keeps the visible label slice and current geometry for each
column. A removed directory retains its last displayed slice, cursor and
vertical offset in directory coordinates. It travels with the horizontal camera
and has no input or layout role. Re-entry reuses the same path's history.
Expired absent columns are discarded.

Departures paint in directory path order, then live columns paint from root
to active. Overlaps use ordinary source-over blending, giving live content
visual priority. Text from distinct directories may briefly overlap during a
fade. This approximates a crossfade at intersecting primitives. No historical
pixel buffers, custom shaders or browser-specific GL resources are required.
