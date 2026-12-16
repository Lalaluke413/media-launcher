# Browser compositing

The browser paints one opaque screen-space background. Both panels use
transparent frames. The phone area and errors stay outside the animated
content.

## Header

Each presentation is a transparent egui vector surface laid out at the full
content width. The stream keeps the latest fully revealed presentation and every
subsequent presentation from the last 200 ms. Adjacent clips select exactly one
presentation at each pixel, so a blank region exposes the background. Each active
edge gets a two-point foreground bar after the strips are painted. Rendering
`Content` alone gives the immediate presentation.

## Navigation history and ownership

`Browser` owns the live path, selection and scroll targets. Only this path
handles input and playback. `BrowserView` keys one `ColumnView` by directory
path. It holds the current cursor and vertical camera animations and shares
immutable scan results with the browser. A scan replaces the shared entry
slice. A removed directory can still render rows outside its last visible
slice without another scan.

A `Navigation` stores ordered directory identities and their measured widths.
The last directory is active and all preceding directories are ancestors.
Only a change to the logical path begins a new interval. Refresh updates the
current layout in place. Resizing and DPI changes resolve the retained widths
in points against the current viewport and pixel scale. No captured texture
needs resampling. Layouts retain their own active expansion, column boundaries,
text clips and overflow masks.

A directory remains alive while any retained path references it. During
departure it accepts no input and its positions continue toward their last
targets. Re-entry uses the same positions and retargets from their current
values. When the last interval expires, the view releases the directory and
its share of the scan results.

## Spatial movement

Rows have stable content coordinates at multiples of 52 egui points.
Keyboard and controller selection update immediately. The next scroll target
starts from the previous target and moves only far enough to restore the
[configured margin](configuration.md#settings), subject to content bounds.
The wheel adjusts that target independently.

Cursor and vertical camera use 100 ms cubic ease-out. A changed target starts
from the interpolated position. Unchanged targets keep their original timing.
The view samples every retained directory once at the frame timestamp. Every
path uses those same positions. The vertical camera subtracts its offset from
both cursor and rows, so equal motion cancels on screen.

The horizontal camera uses 200 ms cubic ease-out. Its target comes solely
from the live layout. Each path independently reserves 480 points for its
active column, or the full viewport if narrower, and fits the longest suffix
of whole ancestors. Column x origins are sums of preceding measured widths.
The active column fills the remaining destination space. For three 300-point
ancestors at 1280 points, one scrolls out and the active column gets 680 points.
All paths use the same pixel-snapped camera translation at final composition.
Hit testing uses that translation and the live column's current vertical offset.

## Traversal weights

The initial path covers the entire preceding window. Each later path owns the
interval between its introduction and the following change. Its weight is the
duration intersecting the last 150 ms divided by 150 ms. Equal timestamps
collapse to the final state. Repeated identical layouts can share one render
by adding their weights. No interval restarts when another begins.

The earlier tile compositor sampled rendered frames, including old scroll
and cursor positions. This compositor keeps only path intervals. It renders
every contributing layout again from the current spatial sample. A moving
cursor never contributes its previous position. Unoccupied regions contribute
transparent black with their original weight. For a fixed pixel the result is
a convex combination of complete appearances. Identical pixels stay constant,
including aligned semi-transparent highlights belonging to different columns.

## GPU passes and lifetime

Outside traversal, egui draws the live shapes directly. During traversal the
same shapes are tessellated for each contributing layout. A Glow callback
uploads their vertices once per frame and visits only directory-local tiles
intersecting the viewport. Each tile reuses two 1024 × 512 textures, totaling
6 MiB of color storage regardless of hierarchy depth or contributor count.

1. Clear the RGBA8 scratch tile to transparent and rasterize a whole layout
   using ordinary egui premultiplied source-over. Glyphs, separators, clipped
   highlights and foreground-only overflow attenuation all participate.
2. Unpremultiply nonzero alpha, decode sRGB to linear light, premultiply
   again, multiply all channels by the interval weight and add into an
   RGBA16F tile cleared at the start of this tile's contributions.
3. Convert the accumulated color back to premultiplied sRGB, place the tile
   using the current horizontal camera, clip to the directory viewport and
   composite once over the existing background.

Only the weighted average is linear-light. Within-layout drawing and final
source-over follow egui's gamma-space convention. RGBA8 quantization, half-float
addition and final display rounding permit small numerical differences.
No prior frame's pixels are reused. Work during traversal grows with visible
tiles, submitted geometry and simultaneous path layouts. There is no fixed
limit on the number of contributing paths.

The callback restores draw framebuffer, array buffer and texture bindings.
egui_glow restores program, VAO, blending, viewport, scissor and its sRGB
policy. Resources are allocated lazily, reused across transitions and released
when playback or a panel hides the browser and at shutdown. Desktop OpenGL
3.1+ or GLES 3 with a float or half-float color buffer extension enables
traversal blending. Older contexts log a diagnostic and draw the live layout
immediately. The cursor, cameras and header continue to animate.

Run the native pixel probe on a desktop with
`cargo test --locked --bin media-launcher complete_presentations -- --ignored`.
Only the test reads pixels back from GL.
