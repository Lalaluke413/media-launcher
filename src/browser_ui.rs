use crate::browser::{Browser, COLUMN_PADDING_X, Column, column_width, viewport_offset};
use crate::temporal::{AnimatedPosition, ColumnRole, RoleHistory, RoleWeights};
use eframe::egui::{self, Color32, Rect, vec2};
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

struct ColumnView {
    roles: RoleHistory,
    motion: RowMotion,
    frame: ColumnFrame,
}

// One visible slice per directory. On departure this freezes in local
// coordinates until the final non-absent interval expires.
struct ColumnFrame {
    rect: Rect,
    depth: usize,
    scroll: f32,
    cursor: Option<f32>,
    first: usize,
    labels: Vec<String>,
}

impl ColumnFrame {
    fn rows(&self) -> impl Iterator<Item = (usize, Rect, &str)> {
        self.labels.iter().enumerate().map(|(i, label)| {
            let index = self.first + i;
            let y = index as f32 * ROW_HEIGHT - self.scroll;
            (index, self.row_rect(y), label.as_str())
        })
    }

    fn row_rect(&self, y: f32) -> Rect {
        Rect::from_min_size(
            self.rect.min + vec2(0.0, y),
            vec2(self.rect.width(), ROW_HEIGHT),
        )
    }

    fn update(&mut self, column: &Column, rect: Rect, motion: &RowMotion, now: f64) {
        self.rect = rect;
        self.scroll = motion
            .camera
            .at(now)
            .min(max_scroll(column.entries.len(), rect.height()));
        self.cursor = (!column.entries.is_empty()).then(|| motion.cursor.at(now) - self.scroll);
        let first = (self.scroll / ROW_HEIGHT) as usize;
        let end = (((self.scroll + rect.height()) / ROW_HEIGHT).ceil() as usize)
            .min(column.entries.len());
        if self.first != first || self.labels.len() != end - first {
            self.first = first;
            self.labels = column.entries[first..end]
                .iter()
                .map(|e| e.name.to_string_lossy().into_owned())
                .collect();
        }
    }
}

pub struct BrowserView {
    camera: AnimatedPosition,
    columns: BTreeMap<PathBuf, ColumnView>,
    initialized: bool,
}

impl Default for BrowserView {
    fn default() -> Self {
        Self {
            camera: AnimatedPosition::new(0.0, COLUMN_SLIDE_DURATION),
            columns: BTreeMap::new(),
            initialized: false,
        }
    }
}

impl BrowserView {
    pub fn advance(&mut self, now: f64) {
        self.columns.retain(|_, v| {
            v.roles.advance(now);
            v.roles.current() != ColumnRole::Absent || v.roles.active()
        });
    }

    fn sync(&mut self, browser: &mut Browser, painter: &egui::Painter, now: f64) {
        for (path, v) in &mut self.columns {
            if browser
                .columns
                .get(v.frame.depth)
                .is_none_or(|c| &c.directory != path)
            {
                v.roles.set(ColumnRole::Absent, now);
            }
        }
        let font = egui::FontId::proportional(30.0);
        let count = browser.columns.len();
        for (depth, column) in browser.columns.iter_mut().enumerate() {
            let role = if depth + 1 == count {
                ColumnRole::Active
            } else {
                ColumnRole::Ancestor
            };
            if !self.columns.contains_key(&column.directory) {
                let initial = if self.initialized {
                    ColumnRole::Absent
                } else {
                    role
                };
                self.columns.insert(
                    column.directory.clone(),
                    ColumnView {
                        roles: RoleHistory::stable(initial),
                        motion: RowMotion::new(0.0, 0.0),
                        frame: ColumnFrame {
                            rect: Rect::NOTHING,
                            depth,
                            scroll: 0.0,
                            cursor: None,
                            first: 0,
                            labels: Vec::new(),
                        },
                    },
                );
            }
            let v = self.columns.get_mut(&column.directory).unwrap();
            if v.roles.current() == ColumnRole::Absent {
                v.frame.cursor = None;
            }
            v.roles.set(role, now);
            if column.width_pending {
                column.width = column_width(&column.entries, |name| {
                    painter
                        .layout_no_wrap(name.to_owned(), font.clone(), Color32::WHITE)
                        .size()
                        .x
                });
                column.width_pending = false;
                // Scanning or refreshing invalidates labels even at the same indices.
                v.frame.labels.clear();
            }
        }
        self.initialized = true;
    }

    fn active(&self, now: f64) -> bool {
        self.camera.active(now)
            || self.columns.values().any(|v| {
                v.roles.active()
                    || (v.roles.current() != ColumnRole::Absent && v.motion.active(now))
            })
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
    let widths: Vec<_> = browser.columns.iter().map(|c| c.width).collect();
    let target = viewport_offset(&widths, viewport.width());
    view.camera.retarget(target, now);
    let scale = ui.ctx().pixels_per_point();
    let camera = (view.camera.at(now) * scale).round() / scale;
    let offset = viewport.min.to_vec2() + vec2(camera, 0.0);
    let count = browser.columns.len();
    let mut x = 0.0;
    let mut clicked = None;
    for (depth, column) in browser.columns.iter_mut().enumerate() {
        let current = depth + 1 == count;
        let v = view.columns.get_mut(&column.directory).unwrap();
        let width = if current {
            (viewport.width() - target - x).max(0.0)
        } else {
            column.width
        };
        let rect = Rect::from_min_size(egui::pos2(x, 0.0), vec2(width, viewport.height()));
        x += column.width;
        let clip = rect.translate(offset).intersect(viewport);
        let top = column.view.selected as f32 * ROW_HEIGHT;
        let len = column.entries.len();
        let resized = v.frame.rect.height() != rect.height();
        let moved = v.motion.cursor.target != top;
        let mut scroll = column.view.scroll;
        if current && (ensure_visible || resized || moved) {
            scroll = scroll_target(scroll, column.view.selected, len, rect.height(), scrolloff);
        }
        if current && clip.is_positive() && ui.rect_contains_pointer(clip) {
            scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        column.view.scroll = scroll.clamp(0.0, max_scroll(len, rect.height()));

        if v.frame.cursor.is_none() || len == 0 {
            v.motion = RowMotion::new(top, column.view.scroll);
        } else {
            v.motion.update(top, column.view.scroll, now);
        }
        v.frame.update(column, rect, &v.motion, now);
        if current && clip.is_positive() {
            let id = ui.id().with(&column.directory);
            for (row, bounds, _) in v.frame.rows() {
                let hit = bounds.translate(offset).intersect(clip);
                if hit.is_positive()
                    && ui
                        .interact(hit, id.with(row), egui::Sense::click())
                        .clicked_by(egui::PointerButton::Primary)
                {
                    clicked = Some(row);
                }
            }
        }
    }
    // Departures in path order, then the live hierarchy. Only current
    // geometry participates in input and determines the camera target.
    let outgoing = view
        .columns
        .values()
        .filter(|v| v.roles.current() == ColumnRole::Absent);
    let live = browser
        .columns
        .iter()
        .map(|column| &view.columns[&column.directory]);
    for v in outgoing.chain(live) {
        paint_column(
            ui.painter(),
            &v.frame,
            v.roles.weights(now),
            offset,
            viewport,
        );
    }
    if view.active(now) {
        ui.ctx().request_repaint();
    }
    clicked
}

fn paint_column(
    painter: &egui::Painter,
    frame: &ColumnFrame,
    weights: RoleWeights,
    offset: egui::Vec2,
    viewport: Rect,
) {
    let rect = frame.rect.translate(offset);
    let clip = viewport.intersect(rect);
    let visibility = (weights.active + weights.ancestor).min(1.0);
    if !clip.is_positive() || visibility <= 0.0 {
        return;
    }
    let painter = painter.with_clip_rect(clip);
    if frame.depth > 0 {
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(1.0, rect.height())),
            0.0,
            Color32::from_gray(70).gamma_multiply(visibility),
        );
    }
    if let Some(y) = frame.cursor {
        let alpha = (43.0 * weights.active + 10.0 * weights.ancestor).round() as u8;
        painter.rect_filled(
            frame.row_rect(y).translate(offset),
            0.0,
            Color32::from_white_alpha(alpha),
        );
    }
    // egui's premultiplied sRGBA. The weighted RGB already includes visibility.
    let gray = (255.0 * weights.active + 135.0 * weights.ancestor).round() as u8;
    let color =
        Color32::from_rgba_premultiplied(gray, gray, gray, (255.0 * visibility).round() as u8);
    for (_, row, label) in frame.rows() {
        let bounds = row.translate(offset).shrink2(vec2(COLUMN_PADDING_X, 0.0));
        let text_clip = clip.intersect(bounds);
        if !text_clip.is_positive() {
            continue;
        }
        let mut galley =
            painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(30.0), color);
        if galley.size().x > bounds.width() {
            for row in &mut Arc::make_mut(&mut galley).rows {
                for v in &mut Arc::make_mut(&mut row.row).visuals.mesh.vertices {
                    let distance = bounds.width() - row.pos.x - v.pos.x;
                    v.color = v.color.gamma_multiply(
                        (distance / LABEL_FADE_WIDTH.min(bounds.width())).clamp(0.0, 1.0),
                    );
                }
            }
        }
        let pos = egui::pos2(bounds.left(), bounds.center().y - galley.size().y * 0.5);
        painter.with_clip_rect(text_clip).galley(pos, galley, color);
    }
}

#[cfg(test)]
mod tests;
