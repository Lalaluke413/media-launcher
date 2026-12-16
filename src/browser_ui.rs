use crate::browser::{Browser, COLUMN_PADDING_X, Column, column_width, viewport_offset};
use eframe::egui;
use std::time::Duration;
use std::{collections::HashMap, path::PathBuf};

const FOCUS_FILL: egui::Color32 = egui::Color32::from_gray(65);
const ROW_HEIGHT: f32 = 52.0;
const LABEL_FADE_WIDTH: f32 = 48.0;
const COLUMN_SLIDE_DURATION: Duration = Duration::from_millis(200);
#[derive(Clone, Copy)]
enum ColumnRole {
    Ancestor,
    Current,
}
#[derive(Clone, Copy)]
enum RowState {
    Normal,
    PathSelected,
    Focused,
}

#[derive(Default)]
struct Camera {
    offset: f32,
    target: f32,
    from: f32,
    started: f64,
}
impl Camera {
    fn update(&mut self, target: f32, now: f64) -> bool {
        let t = ((now - self.started) / COLUMN_SLIDE_DURATION.as_secs_f64()).clamp(0.0, 1.0) as f32;
        self.offset = self.from + (self.target - self.from) * (1.0 - (1.0 - t).powi(3));
        if target != self.target {
            self.from = self.offset;
            self.target = target;
            self.started = now;
        }
        self.offset != self.target
    }
}

const COLUMN_FADE_DURATION: Duration = Duration::from_millis(150);

struct Fade {
    started: f64,
    from: f32,
}
impl Fade {
    fn opacity(&self, now: f64, target: f32) -> f32 {
        let t = ((now - self.started) / COLUMN_FADE_DURATION.as_secs_f64()).clamp(0.0, 1.0) as f32;
        self.from + (target - self.from) * t
    }
}

#[derive(Default)]
pub struct BrowserView {
    camera: Camera,
    incoming: HashMap<PathBuf, Fade>,
    // Only the latest departure occupies the space beside the current directory.
    outgoing: Option<(Column, Fade)>,
}

impl BrowserView {
    pub fn enter(&mut self, directory: PathBuf, now: f64) {
        let from = self
            .outgoing
            .take()
            .filter(|(column, _)| column.directory == directory)
            .map_or(0.0, |(_, fade)| fade.opacity(now, 0.0));
        self.incoming.insert(directory, Fade { started: now, from });
    }

    pub fn leave(&mut self, column: Column, now: f64) {
        let from = self
            .incoming
            .remove(&column.directory)
            .map_or(1.0, |fade| fade.opacity(now, 1.0));
        self.outgoing = Some((column, Fade { started: now, from }));
    }

    fn update(&mut self, target: f32, now: f64) -> bool {
        self.incoming.retain(|_, fade| fade.opacity(now, 1.0) < 1.0);
        if self
            .outgoing
            .as_ref()
            .is_some_and(|(_, fade)| fade.opacity(now, 0.0) <= 0.0)
        {
            self.outgoing = None;
        }
        self.camera.update(target, now) || !self.incoming.is_empty() || self.outgoing.is_some()
    }

    fn opacity(&self, column: &Column, now: f64) -> f32 {
        self.incoming
            .get(&column.directory)
            .map_or(1.0, |fade| fade.opacity(now, 1.0))
    }
}

pub fn show(
    ui: &mut egui::Ui,
    browser: &mut Browser,
    view: &mut BrowserView,
    ensure_visible: bool,
) -> Option<usize> {
    let font = egui::FontId::proportional(30.0);
    for column in &mut browser.columns {
        if column.width_pending {
            column.width = column_width(&column.entries, |name| {
                ui.painter()
                    .layout_no_wrap(name.to_owned(), font.clone(), egui::Color32::WHITE)
                    .size()
                    .x
            });
            column.width_pending = false;
        }
    }
    let viewport = ui.available_rect_before_wrap();
    let widths: Vec<_> = browser.columns.iter().map(|c| c.width).collect();
    let target = viewport_offset(&widths, viewport.width());
    let now = ui.input(|i| i.time);
    if view.update(target, now) {
        ui.ctx().request_repaint();
    }
    let count = browser.columns.len();
    let mut x = viewport.left() + view.camera.offset;
    let mut clicked = None;
    for (index, column) in browser.columns.iter_mut().enumerate() {
        let role = if index + 1 == count {
            ColumnRole::Current
        } else {
            ColumnRole::Ancestor
        };
        // The current directory has no following hierarchy boundary. Its rows
        // fill the viewport; the retained width still positions future columns.
        let render_width = match role {
            ColumnRole::Current => (viewport.right() - x).max(0.0),
            ColumnRole::Ancestor => column.width,
        };
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, viewport.top()),
            egui::vec2(render_width, viewport.height()),
        );
        let clip = rect.intersect(viewport);
        if matches!(role, ColumnRole::Current) {
            if ensure_visible && !column.entries.is_empty() {
                let top = column.view.selected as f32 * ROW_HEIGHT;
                if top < column.view.scroll {
                    column.view.scroll = top;
                }
                if top + ROW_HEIGHT > column.view.scroll + viewport.height() {
                    column.view.scroll = top + ROW_HEIGHT - viewport.height();
                }
            }
            if ui.rect_contains_pointer(clip) {
                column.view.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
            }
        }
        column.view.scroll = column.view.scroll.clamp(
            0.0,
            (column.entries.len() as f32 * ROW_HEIGHT - viewport.height()).max(0.0),
        );
        let mut painted = rect;
        if matches!(role, ColumnRole::Current) {
            // Hit testing always uses the full live viewport, even under a departing column.
            for row in visible_rows(column, rect) {
                let row_rect = row_rect(column, row, rect);
                if row_rect.intersects(clip)
                    && ui
                        .interact(
                            row_rect.intersect(clip),
                            ui.id().with((index, row)),
                            egui::Sense::click(),
                        )
                        .clicked_by(egui::PointerButton::Primary)
                {
                    clicked = Some(row);
                }
            }
            if let Some((outgoing, fade)) = &view.outgoing {
                let opacity = fade.opacity(now, 0.0);
                let mut child = rect;
                child.min.x = (x + column.width).min(rect.right());
                // Keep labels in disjoint columns until the child disappears.
                // Only the parent's focus bar extends behind the fading child.
                painted.max.x = child.left();
                let child_clip = child.intersect(viewport);
                if child_clip.is_positive() && !column.entries.is_empty() {
                    let mut extension = ui.painter().with_clip_rect(child_clip);
                    extension.multiply_opacity(view.opacity(column, now) * (1.0 - opacity));
                    extension.rect_filled(
                        row_rect(column, column.view.selected, child),
                        0.0,
                        FOCUS_FILL,
                    );
                }
                paint_column(
                    ui,
                    outgoing,
                    ColumnRole::Current,
                    true,
                    child,
                    child_clip,
                    opacity,
                );
            }
        }
        paint_column(
            ui,
            column,
            role,
            index > 0,
            painted,
            painted.intersect(viewport),
            view.opacity(column, now),
        );
        x += column.width;
    }
    clicked
}

fn visible_rows(column: &Column, rect: egui::Rect) -> std::ops::Range<usize> {
    let first = (column.view.scroll / ROW_HEIGHT) as usize;
    let end = ((column.view.scroll + rect.height()) / ROW_HEIGHT).ceil() as usize;
    first..end.min(column.entries.len())
}

fn row_rect(column: &Column, row: usize, rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        rect.left_top() + egui::vec2(0.0, row as f32 * ROW_HEIGHT - column.view.scroll),
        egui::vec2(rect.width(), ROW_HEIGHT),
    )
}

fn paint_column(
    ui: &egui::Ui,
    column: &Column,
    role: ColumnRole,
    separator: bool,
    rect: egui::Rect,
    clip: egui::Rect,
    opacity: f32,
) {
    if !clip.is_positive() || opacity == 0.0 {
        return;
    }
    let mut painter = ui.painter().with_clip_rect(clip);
    painter.multiply_opacity(opacity);
    let x = rect.left();
    let font = egui::FontId::proportional(30.0);
    if separator {
        painter.line_segment(
            [rect.left_top(), rect.left_bottom()],
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(70)),
        );
    }
    for row in visible_rows(column, rect) {
        let entry = &column.entries[row];
        let row_rect = row_rect(column, row, rect);
        if !row_rect.intersects(clip) {
            continue;
        }
        let state = if row == column.view.selected {
            match role {
                ColumnRole::Current => RowState::Focused,
                ColumnRole::Ancestor => RowState::PathSelected,
            }
        } else {
            RowState::Normal
        };
        let foreground = match role {
            ColumnRole::Current => egui::Color32::WHITE,
            ColumnRole::Ancestor => egui::Color32::from_gray(135),
        };
        let background = match state {
            RowState::Focused => FOCUS_FILL,
            RowState::PathSelected => egui::Color32::from_gray(35),
            RowState::Normal => ui.visuals().panel_fill,
        };
        if !matches!(state, RowState::Normal) {
            painter.rect_filled(row_rect, 0.0, background);
        }
        let galley = painter.layout_no_wrap(
            entry.name.to_string_lossy().into_owned(),
            font.clone(),
            foreground,
        );
        let text_clip = row_rect
            .shrink2(egui::vec2(COLUMN_PADDING_X, 0.0))
            .intersect(clip);
        if text_clip.is_positive() {
            let text_origin = egui::pos2(
                x + COLUMN_PADDING_X,
                row_rect.center().y - galley.size().y / 2.0,
            );
            let overflow = text_origin.x + galley.size().x > text_clip.right();
            let text_painter = painter.with_clip_rect(text_clip);
            text_painter.galley(text_origin, galley, foreground);
            if overflow {
                let mut fade_rect = text_clip;
                fade_rect.min.x = (fade_rect.right() - LABEL_FADE_WIDTH).max(fade_rect.left());
                let mut fade = egui::Mesh::default();
                fade.colored_vertex(fade_rect.left_top(), egui::Color32::TRANSPARENT);
                fade.colored_vertex(fade_rect.right_top(), background);
                fade.colored_vertex(fade_rect.right_bottom(), background);
                fade.colored_vertex(fade_rect.left_bottom(), egui::Color32::TRANSPARENT);
                fade.add_triangle(0, 1, 2);
                fade.add_triangle(0, 2, 3);
                text_painter.add(egui::Shape::mesh(fade));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_child_fades_without_changing_live_layout_or_parent_opacity() {
        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().canonicalize().unwrap().join("child");
        std::fs::create_dir(&child).unwrap();
        let mut browser = Browser::new(Some(temp.path().into()));
        let mut view = BrowserView::default();
        browser.navigate(child.clone());
        view.enter(child, 1.0);
        assert!(browser.current().unwrap().entries.is_empty());
        for (now, expected) in [(1.0, 0.0), (1.075, 0.5), (1.15, 1.0)] {
            assert_eq!(view.update(0.0, now), expected < 1.0);
            assert_eq!(view.opacity(&browser.columns[0], now), 1.0);
            assert_eq!(view.opacity(&browser.columns[1], now), expected);
        }
        view.leave(browser.back().unwrap(), 2.0);
        assert_eq!(browser.columns.len(), 1);
        assert!(browser.back().is_none());
        assert_eq!(browser.selected_entry().unwrap().name, "child/");
        assert!(view.update(0.0, 2.075));
        assert_eq!(view.outgoing.as_ref().unwrap().1.opacity(2.075, 0.0), 0.5);
        assert_eq!(view.opacity(browser.current().unwrap(), 2.075), 1.0);
        assert!(!view.update(0.0, 2.15));
        assert!(view.outgoing.is_none());
    }

    #[test]
    fn rapid_navigation_reverses_only_the_matching_directory() {
        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().canonicalize().unwrap().join("child");
        let nested = child.join("nested");
        let sibling = temp.path().canonicalize().unwrap().join("sibling");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        let mut browser = Browser::new(Some(temp.path().into()));
        let mut view = BrowserView::default();
        let enter = |browser: &mut Browser, view: &mut BrowserView, path: &PathBuf, now| {
            browser.navigate(path.clone());
            view.enter(path.clone(), now);
        };
        enter(&mut browser, &mut view, &child, 0.0);
        enter(&mut browser, &mut view, &nested, 0.025);
        view.leave(browser.back().unwrap(), 0.1);
        assert_eq!(view.outgoing.as_ref().unwrap().1.opacity(0.1, 0.0), 0.5);
        enter(&mut browser, &mut view, &nested, 0.175);
        assert_eq!(view.opacity(browser.current().unwrap(), 0.175), 0.25);
        view.leave(browser.back().unwrap(), 0.18);
        view.leave(browser.back().unwrap(), 0.19);
        enter(&mut browser, &mut view, &sibling, 0.20);
        assert_eq!(view.opacity(browser.current().unwrap(), 0.20), 0.0);
        assert!(view.outgoing.is_none());
        assert!(!view.update(0.0, 0.4));
    }
    #[test]
    fn departing_child_does_not_hold_camera_target_during_resize() {
        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().canonicalize().unwrap().join("child");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("a long video title.mkv"), b"").unwrap();
        let mut browser = Browser::new(Some(temp.path().into()));
        let mut view = BrowserView::default();
        let context = egui::Context::default();
        let render = |browser: &mut Browser, view: &mut BrowserView, time, width| {
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.0),
                )),
                ..Default::default()
            };
            let _ = context.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    assert_eq!(show(ui, browser, view, true), None);
                });
            });
        };
        browser.navigate(child.clone());
        view.enter(child, 0.0);
        render(&mut browser, &mut view, 0.0, 350.0);
        render(&mut browser, &mut view, 0.3, 350.0);
        assert!(view.camera.offset < 0.0);
        view.leave(browser.back().unwrap(), 0.4);
        render(&mut browser, &mut view, 0.4, 350.0);
        assert_eq!(view.camera.target, 0.0);
        render(&mut browser, &mut view, 0.475, 120.0);
        assert!(view.outgoing.is_some());
        render(&mut browser, &mut view, 0.7, 900.0);
        assert_eq!(view.camera.offset, 0.0);
        assert!(view.outgoing.is_none());
    }

    #[test]
    fn camera_eases_and_reverses_from_its_present_position() {
        let mut camera = Camera::default();
        assert!(camera.update(-300.0, 1.0));
        assert_eq!(camera.offset, 0.0);
        assert!(camera.update(-300.0, 1.1));
        assert!((camera.offset + 262.5).abs() < 0.01);
        let position = camera.offset;
        assert!(camera.update(0.0, 1.1));
        assert_eq!(camera.offset, position);
        assert!(!camera.update(0.0, 1.4));
        assert_eq!(camera.offset, 0.0);
    }
    #[test]
    fn rendering_measures_once_and_keeps_selection_geometry_stable() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(
            temp.path()
                .join("An unusually long directory name for measurement"),
        )
        .unwrap();
        std::fs::write(temp.path().join("video.mkv"), b"").unwrap();
        let mut browser = Browser::new(Some(temp.path().to_owned()));
        let context = egui::Context::default();
        let mut view = BrowserView::default();
        let mut render = |browser: &mut Browser| {
            let _ = context.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(ui, browser, &mut view, true);
                });
            });
        };
        render(&mut browser);
        let width = browser.columns[0].width;
        assert!(width > crate::browser::MIN_COLUMN_WIDTH);
        assert!(!browser.columns[0].width_pending);
        browser.select(1);
        render(&mut browser);
        assert_eq!(browser.columns[0].width, width);
    }
}
