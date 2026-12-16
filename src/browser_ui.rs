use crate::browser::{Browser, COLUMN_PADDING_X, Column, column_width, viewport_offset};
use crate::surface::{Compositor, Surface};
use eframe::egui;
use std::time::Duration;

const ROW_HEIGHT: f32 = 52.0;
const COLUMN_SLIDE_DURATION: Duration = Duration::from_millis(200);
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

#[derive(Default)]
pub struct BrowserView {
    camera: Camera,
    pub surface: Compositor,
    layout: Vec<ColumnLayout>,
}

impl BrowserView {
    pub fn new(gl: Option<&eframe::glow::Context>) -> Self {
        Self {
            surface: Compositor::for_context(gl),
            ..Default::default()
        }
    }
}

#[derive(PartialEq)]
struct ColumnLayout {
    rect: egui::Rect,
    scroll: f32,
    selected: usize,
}

pub fn show(
    ui: &mut egui::Ui,
    browser: &mut Browser,
    view: &mut BrowserView,
    ensure_visible: bool,
    scrolloff: usize,
) -> Option<usize> {
    let font = egui::FontId::proportional(30.0);
    let mut changed = false;
    for column in &mut browser.columns {
        if column.width_pending {
            changed = true;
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
    if view.camera.update(target, now) {
        ui.ctx().request_repaint();
    }
    let count = browser.columns.len();
    let mut x = 0.0;
    let scale = ui.ctx().pixels_per_point();
    let camera = (view.camera.offset * scale).round() / scale;
    let offset = viewport.min.to_vec2() + egui::vec2(camera, 0.0);
    let mut layout = Vec::with_capacity(count);
    let mut clicked = None;
    for (index, column) in browser.columns.iter_mut().enumerate() {
        let current = index + 1 == count;
        // Layout depends on the destination viewport. Only hit testing and
        // final composition use the moving camera.
        let width = if current {
            (viewport.width() - target - x).max(0.0)
        } else {
            column.width
        };
        let local =
            egui::Rect::from_min_size(egui::pos2(x, 0.0), egui::vec2(width, viewport.height()));
        let rect = local.translate(offset);
        let clip = rect.intersect(viewport);
        if current {
            let resized = view
                .layout
                .last()
                .is_none_or(|l| l.rect.height() != viewport.height());
            if ensure_visible || resized {
                column.view.scroll = scroll_target(
                    column.view.scroll,
                    column.view.selected,
                    column.entries.len(),
                    viewport.height(),
                    scrolloff,
                );
            }
            if ui.rect_contains_pointer(clip) {
                column.view.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
            }
        }
        column.view.scroll = column.view.scroll.clamp(
            0.0,
            (column.entries.len() as f32 * ROW_HEIGHT - viewport.height()).max(0.0),
        );
        if current && clip.is_positive() {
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
        }
        layout.push(ColumnLayout {
            rect: local,
            scroll: column.view.scroll,
            selected: column.view.selected,
        });
        x += column.width;
    }
    if changed || layout != view.layout || view.surface.needs_reset(viewport.size(), scale) {
        let surface = render(ui.painter(), browser, &layout, scale);
        view.surface.submit(surface, viewport.size(), scale, now);
        view.layout = layout;
    }
    view.surface.paint(ui, viewport, camera, now);
    clicked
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
    let max_scroll = (count as f32 * ROW_HEIGHT - height).max(0.0);
    previous
        .max(top - (spare - margin))
        .min(top - margin)
        .clamp(0.0, max_scroll)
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

// Ordinary transparent directory presentation in hierarchy coordinates.
fn render(
    painter: &egui::Painter,
    browser: &Browser,
    layout: &[ColumnLayout],
    scale: f32,
) -> Surface {
    let mut surface = Surface::new(scale);
    for (index, (column, geometry)) in browser.columns.iter().zip(layout).enumerate() {
        let current = index + 1 == layout.len();
        let rect = geometry.rect;
        if index > 0 {
            let line = egui::Rect::from_min_size(rect.min, egui::vec2(1.0, rect.height()));
            surface.fill(line, egui::Color32::from_gray(70));
        }
        let color = if current {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_gray(135)
        };
        for row in visible_rows(column, rect) {
            let bounds = row_rect(column, row, rect);
            if row == column.view.selected {
                surface.fill(
                    bounds.intersect(rect),
                    egui::Color32::from_white_alpha(if current { 43 } else { 10 }),
                );
            }
            let label = bounds.shrink2(egui::vec2(COLUMN_PADDING_X, 0.0));
            surface.label(
                painter,
                label,
                column.entries[row].name.to_string_lossy().as_ref(),
                color,
            );
        }
    }
    surface
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_margin_uses_full_rows_and_minimal_motion() {
        let h = ROW_HEIGHT;
        let target = |prev, row, margin| scroll_target(prev, row, 12, 5.0 * h, margin);
        assert_eq!(target(0.0, 3, 1), 0.0);
        assert_eq!(target(0.0, 4, 1), h);
        assert_eq!(target(0.0, 4, 0), 0.0);
        assert_eq!(target(h, 1, 1), 0.0);
        assert_eq!(target(h, 2, 1), h);
        assert_eq!(target(0.0, 4, 2), 2.0 * h);
        assert_eq!(target(0.0, 11, 2), 7.0 * h);
        assert_eq!(target(4.0 * h, 0, 2), 0.0);
        assert_eq!(scroll_target(0.0, 4, 12, 5.5 * h, 1), 0.5 * h);
        assert_eq!(scroll_target(0.5 * h, 1, 12, 5.5 * h, 1), 0.0);
        assert_eq!(scroll_target(0.0, 4, 12, 4.0 * h, usize::MAX), 2.5 * h);
        assert_eq!(scroll_target(2.5 * h, 4, 12, 4.0 * h, usize::MAX), 2.5 * h);
    }

    #[test]
    fn scroll_target_handles_resizes_and_short_content() {
        let h = ROW_HEIGHT;
        for count in [0, 1, 3] {
            assert_eq!(scroll_target(100.0, 0, count, 4.0 * h, 1), 0.0);
        }
        assert_eq!(scroll_target(0.0, 5, 10, h * 0.5, 1), 5.0 * h);
        assert_eq!(scroll_target(0.0, 5, 10, h, 1), 5.0 * h);
        assert_eq!(scroll_target(5.0 * h, 5, 10, 8.0 * h, 1), 2.0 * h);
        assert_eq!(scroll_target(0.0, 0, 0, 0.0, usize::MAX), 0.0);
    }
    #[test]
    fn only_live_rows_receive_clicks_while_previous_rows_are_visible() {
        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().canonicalize().unwrap().join("child");
        std::fs::create_dir(&child).unwrap();
        for name in ["one.mp4", "two.mp4"] {
            std::fs::write(child.join(name), b"").unwrap();
        }
        let mut browser = Browser::new(Some(temp.path().into()));
        browser.navigate(child);
        let mut view = BrowserView::default();
        let context = egui::Context::default();
        let mut frame = |browser: &mut Browser, time, click: Option<(f32, bool)>| {
            let mut input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 300.0),
                )),
                ..Default::default()
            };
            if let Some((y, pressed)) = click {
                let pos = egui::pos2(350.0, y);
                input.events.push(egui::Event::PointerMoved(pos));
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut result = None;
            let _ = context.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    result = show(ui, browser, &mut view, true, 1);
                });
            });
            result
        };
        frame(&mut browser, 0.0, None);
        browser.back();
        frame(&mut browser, 1.0, None);
        // The child had two rows at this x. Only the parent's first row remains.
        frame(&mut browser, 1.01, Some((84.0, true)));
        assert_eq!(frame(&mut browser, 1.02, Some((84.0, false))), None);
        frame(&mut browser, 1.03, Some((32.0, true)));
        assert_eq!(frame(&mut browser, 1.04, Some((32.0, false))), Some(0));
        assert!(view.surface.active());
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
                    assert_eq!(show(ui, browser, view, true, 1), None);
                });
            });
        };
        browser.navigate(child.clone());

        render(&mut browser, &mut view, 0.0, 350.0);
        render(&mut browser, &mut view, 0.3, 350.0);
        assert!(view.camera.offset < 0.0);
        assert!(!view.surface.active());
        browser.back();
        render(&mut browser, &mut view, 0.4, 350.0);
        assert_eq!(view.camera.target, 0.0);
        assert!(view.surface.active());
        assert_eq!(browser.columns.len(), 1);
        render(&mut browser, &mut view, 0.56, 350.0);
        assert!(!view.surface.active());
        assert_ne!(view.camera.offset, 0.0);
        render(&mut browser, &mut view, 0.57, 120.0);
        assert!(!view.surface.active()); // resize resets incompatible pixel history
        render(&mut browser, &mut view, 0.7, 900.0);
        assert_eq!(view.camera.offset, 0.0);
        assert!(!view.surface.active());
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
                    show(ui, browser, &mut view, true, 1);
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
