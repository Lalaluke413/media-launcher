use crate::browser::{Browser, COLUMN_PADDING_X, Entry, column_width, viewport_offset};
use crate::temporal::{AnimatedPosition, Traversals};
use eframe::egui::{self, Color32, Rect, epaint::ClippedShape, vec2};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

const ROW_HEIGHT: f32 = 52.0;
const LABEL_FADE_WIDTH: f32 = 48.0;
const COLUMN_SLIDE_DURATION: Duration = Duration::from_millis(200);
const ROW_SLIDE_DURATION: Duration = Duration::from_millis(100);

struct RowMotion {
    cursor: AnimatedPosition,
    camera: AnimatedPosition,
}

impl RowMotion {
    fn new(top: f32, scroll: f32) -> Self {
        Self {
            cursor: AnimatedPosition::new(top, ROW_SLIDE_DURATION),
            camera: AnimatedPosition::new(scroll, ROW_SLIDE_DURATION),
        }
    }

    fn update(&mut self, top: f32, scroll: f32, now: f64) {
        self.cursor.retarget(top, now);
        self.camera.retarget(scroll, now);
    }

    fn active(&self, now: f64) -> bool {
        self.camera.active(now) || self.cursor.active(now)
    }
}

mod composite;

struct ColumnView {
    motion: RowMotion,
    entries: Arc<[Entry]>,
    frame: ColumnFrame,
}

// Sampled once per frame, even when the directory occurs in several layouts.
#[derive(Default)]
struct ColumnFrame {
    scroll: f32,
    cursor: Option<f32>,
    first: usize,
    end: usize,
}

impl ColumnView {
    fn sample(&mut self, height: f32, now: f64) {
        let len = self.entries.len();
        let scroll = self.motion.camera.at(now).min(max_scroll(len, height));
        self.frame = ColumnFrame {
            scroll,
            cursor: (len > 0).then(|| self.motion.cursor.at(now) - scroll),
            first: (scroll / ROW_HEIGHT) as usize,
            end: (((scroll + height) / ROW_HEIGHT).ceil() as usize).min(len),
        };
    }

    fn rows(&self, rect: Rect) -> impl Iterator<Item = (usize, Rect)> {
        (self.frame.first..self.frame.end)
            .map(move |i| (i, row_rect(rect, i as f32 * ROW_HEIGHT - self.frame.scroll)))
    }
}

fn row_rect(rect: Rect, y: f32) -> Rect {
    Rect::from_min_size(rect.min + vec2(0.0, y), vec2(rect.width(), ROW_HEIGHT))
}

// Structural data only. The last path element is active. Widths are measured
// at introduction, so a later rescan cannot rewrite another path's layout.
#[derive(PartialEq)]
struct Navigation {
    path: Vec<PathBuf>,
    widths: Vec<f32>,
}

impl Navigation {
    fn target(&self, width: f32) -> f32 {
        viewport_offset(&self.widths, width)
    }

    fn layout(&self, size: egui::Vec2) -> impl Iterator<Item = Rect> + '_ {
        let right = size.x - self.target(size.x);
        let mut x = 0.0;
        self.widths.iter().enumerate().map(move |(i, &measured)| {
            let width = if i + 1 == self.widths.len() {
                (right - x).max(0.0)
            } else {
                measured
            };
            let rect = Rect::from_min_size(egui::pos2(x, 0.0), vec2(width, size.y));
            x += measured;
            rect
        })
    }
}

pub struct BrowserView {
    camera: AnimatedPosition,
    columns: BTreeMap<PathBuf, ColumnView>,
    history: Traversals<Navigation>,
    height: f32,
    pub compositor: composite::Compositor,
}

impl Default for BrowserView {
    fn default() -> Self {
        Self {
            camera: AnimatedPosition::new(0.0, COLUMN_SLIDE_DURATION),
            columns: BTreeMap::new(),
            history: Traversals::new(),
            height: 0.0,
            compositor: Default::default(),
        }
    }
}

impl BrowserView {
    pub fn new(gl: Option<&eframe::glow::Context>) -> Self {
        Self {
            compositor: composite::Compositor::new(gl),
            ..Default::default()
        }
    }

    pub fn advance(&mut self, now: f64) {
        if self.history.advance(now) {
            self.prune();
        }
    }

    fn prune(&mut self) {
        self.columns
            .retain(|path, _| self.history.states().any(|s| s.path.contains(path)));
    }

    fn sync(&mut self, browser: &mut Browser, painter: &egui::Painter, now: f64) {
        let font = egui::FontId::proportional(30.0);
        for column in &mut browser.columns {
            if column.width_pending {
                column.width = column_width(&column.entries, |name| {
                    painter
                        .layout_no_wrap(name.to_owned(), font.clone(), Color32::WHITE)
                        .size()
                        .x
                });
                column.width_pending = false;
            }
        }
        if let Some(state) = self.history.current_mut()
            && state
                .path
                .iter()
                .eq(browser.columns.iter().map(|c| &c.directory))
        {
            for (width, column) in state.widths.iter_mut().zip(&browser.columns) {
                *width = column.width;
            }
        } else {
            self.history.push(
                Navigation {
                    path: browser
                        .columns
                        .iter()
                        .map(|c| c.directory.clone())
                        .collect(),
                    widths: browser.columns.iter().map(|c| c.width).collect(),
                },
                now,
            );
            self.prune();
        }
    }

    fn active(&self, now: f64) -> bool {
        self.camera.active(now)
            || self.history.active()
            || self.columns.values().any(|v| v.motion.active(now))
    }

    fn render(
        &self,
        painter: &egui::Painter,
        nav: &Navigation,
        visible: Rect,
    ) -> Vec<ClippedShape> {
        let mut shapes = vec![];
        for (i, (path, rect)) in nav.path.iter().zip(nav.layout(visible.size())).enumerate() {
            if !rect.intersects(visible) {
                continue;
            }
            let v = &self.columns[path];
            let active = i + 1 == nav.path.len();
            let mut fill = |bounds: Rect, color| {
                shapes.push(ClippedShape {
                    clip_rect: rect,
                    shape: egui::Shape::rect_filled(bounds, 0.0, color),
                })
            };
            if i > 0 {
                fill(
                    Rect::from_min_size(rect.min, vec2(1.0, rect.height())),
                    Color32::from_gray(70),
                );
            }
            if let Some(y) = v.frame.cursor {
                fill(
                    row_rect(rect, y),
                    Color32::from_white_alpha(if active { 43 } else { 10 }),
                );
            }
            let color = if active {
                Color32::WHITE
            } else {
                Color32::from_gray(135)
            };
            for (index, row) in v.rows(rect) {
                let bounds = row.shrink2(vec2(COLUMN_PADDING_X, 0.0));
                let clip = bounds.intersect(rect);
                if !clip.is_positive() || !clip.intersects(visible) {
                    continue;
                }
                let label = v.entries[index].name.to_string_lossy().into_owned();
                let mut galley =
                    painter.layout_no_wrap(label, egui::FontId::proportional(30.0), color);
                if galley.size().x > bounds.width() {
                    for row in &mut Arc::make_mut(&mut galley).rows {
                        for vertex in &mut Arc::make_mut(&mut row.row).visuals.mesh.vertices {
                            let distance = bounds.width() - row.pos.x - vertex.pos.x;
                            vertex.color = vertex.color.gamma_multiply(
                                (distance / LABEL_FADE_WIDTH.min(bounds.width())).clamp(0.0, 1.0),
                            );
                        }
                    }
                }
                let pos = egui::pos2(bounds.left(), bounds.center().y - galley.size().y * 0.5);
                shapes.push(ClippedShape {
                    clip_rect: clip,
                    shape: egui::Shape::galley(pos, galley, color),
                });
            }
        }
        shapes
    }
}
fn max_scroll(count: usize, height: f32) -> f32 {
    (count as f32 * ROW_HEIGHT - height).max(0.0)
}
// Keep the selected row and its full neighbors inside the viewport.
// When the requested margin cannot fit, center the cursor where possible.
fn scroll_target(
    previous: f32,
    selected: usize,
    count: usize,
    height: f32,
    scrolloff: usize,
) -> f32 {
    let height = height.max(0.0);
    let spare = (height - ROW_HEIGHT).max(0.0);
    let margin = (scrolloff as f32 * ROW_HEIGHT).min(spare * 0.5);
    let top = selected as f32 * ROW_HEIGHT;
    let max_scroll = max_scroll(count, height);
    previous
        .max(top - (spare - margin))
        .min(top - margin)
        .clamp(0.0, max_scroll)
}

pub fn show(
    ui: &mut egui::Ui,
    browser: &mut Browser,
    view: &mut BrowserView,
    ensure_visible: bool,
    scrolloff: usize,
) -> Option<usize> {
    let now = ui.input(|i| i.time);
    view.advance(now);
    let viewport = ui.available_rect_before_wrap();
    if !viewport.is_positive() {
        return None;
    }
    view.sync(browser, ui.painter(), now);
    let live = view.history.current().unwrap();
    view.camera.retarget(live.target(viewport.width()), now);
    let scale = ui.ctx().pixels_per_point();
    let camera = (view.camera.at(now) * scale).round() / scale;
    let offset = viewport.min.to_vec2() + vec2(camera, 0.0);
    let resized = view.height != viewport.height();
    view.height = viewport.height();
    let count = browser.columns.len();
    let mut active_rect = None;
    for (i, (column, rect)) in browser
        .columns
        .iter_mut()
        .zip(live.layout(viewport.size()))
        .enumerate()
    {
        let top = column.view.selected as f32 * ROW_HEIGHT;
        let len = column.entries.len();
        let previous = view.columns.get(&column.directory);
        let mut scroll = column.view.scroll;
        if i + 1 == count {
            active_rect = Some(rect);
            let moved = previous.is_none_or(|v| v.motion.cursor.target != top);
            if ensure_visible || resized || moved {
                scroll = scroll_target(scroll, column.view.selected, len, rect.height(), scrolloff);
            }
            let clip = rect.translate(offset).intersect(viewport);
            if clip.is_positive() && ui.rect_contains_pointer(clip) {
                scroll -= ui.input(|i| i.smooth_scroll_delta.y);
            }
        }
        let scroll = scroll.clamp(0.0, max_scroll(len, rect.height()));
        column.view.scroll = scroll;
        if let Some(v) = view.columns.get_mut(&column.directory) {
            if v.entries.is_empty() || len == 0 {
                v.motion = RowMotion::new(top, scroll);
            } else {
                v.motion.update(top, scroll, now);
            }
            v.entries.clone_from(&column.entries);
        } else {
            view.columns.insert(
                column.directory.clone(),
                ColumnView {
                    motion: RowMotion::new(top, scroll),
                    entries: column.entries.clone(),
                    frame: ColumnFrame::default(),
                },
            );
        }
    }
    for v in view.columns.values_mut() {
        v.sample(viewport.height(), now);
    }
    let mut clicked = None;
    if let (Some(path), Some(rect)) = (live.path.last(), active_rect) {
        let id = ui.id().with(path);
        for (row, bounds) in view.columns[path].rows(rect) {
            let hit = bounds.intersect(rect).translate(offset).intersect(viewport);
            if hit.is_positive()
                && ui
                    .interact(hit, id.with(row), egui::Sense::click())
                    .clicked_by(egui::PointerButton::Primary)
            {
                clicked = Some(row);
            }
        }
    }

    let visible = viewport.translate(-offset);
    if view.history.active() && view.compositor.available() {
        let layers = view
            .history
            .weighted(now)
            .into_iter()
            .map(|(nav, weight)| (view.render(ui.painter(), nav, visible), weight as f32))
            .collect();
        view.compositor.paint(ui, viewport, camera, layers);
    } else {
        let painter = ui.painter().with_clip_rect(viewport);
        for mut s in view.render(&painter, live, visible) {
            s.shape.translate(offset);
            painter
                .with_clip_rect(s.clip_rect.translate(offset))
                .add(s.shape);
        }
    }
    if view.active(now) {
        ui.ctx().request_repaint();
    }
    clicked
}

#[cfg(test)]
mod tests;
