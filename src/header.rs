use eframe::egui::{self, Rect, pos2, vec2};
use std::{collections::VecDeque, time::Duration};

const WIPE_DURATION: Duration = Duration::from_millis(200);
const EDGE_WIDTH: f32 = 2.0;

#[derive(Default, PartialEq)]
pub struct Content {
    pub directory: String,
    pub name: String,
    pub size: String,
}

// Transparent vector surface. Layout always uses the full content width, even
// when only a narrow strip will be composited. No historical widgets or IDs.
impl Content {
    fn render(&self, ui: &egui::Ui, width: f32) -> Vec<egui::Shape> {
        let mut y = 0.0;
        let color = ui.visuals().text_color();
        [
            (&self.directory, 26.0, false),
            (&self.name, 36.0, true),
            (&self.size, 26.0, false),
        ]
        .into_iter()
        .map(|(text, size, wrap)| {
            let mut job = egui::text::LayoutJob::simple(
                text.clone(),
                egui::FontId::proportional(size),
                color,
                width,
            );
            if !wrap {
                job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            }
            let galley = ui.painter().layout_job(job);
            let origin = pos2(0.0, y);
            y += galley.size().y + ui.spacing().item_spacing.y;
            egui::Shape::galley(origin, galley, color)
        })
        .collect()
    }
}

#[derive(Default)]
pub struct WipeStream {
    entries: VecDeque<(f64, Content)>,
}

impl WipeStream {
    fn update(&mut self, content: Content, now: f64) {
        if self.entries.back().is_none_or(|(_, last)| last != &content) {
            let start = if self.entries.is_empty() {
                f64::NEG_INFINITY
            } else {
                now
            };
            self.entries.push_back((start, content));
        }
        self.advance(now);
    }

    pub fn advance(&mut self, now: f64) {
        while self
            .entries
            .get(1)
            .is_some_and(|(start, _)| now >= start + WIPE_DURATION.as_secs_f64())
        {
            self.entries.pop_front();
            self.entries[0].0 = f64::NEG_INFINITY;
        }
    }

    // Adjacent, exclusive strips implement replacement including transparent pixels.
    fn strips(
        &self,
        now: f64,
        width: f32,
    ) -> impl Iterator<Item = (&Content, std::ops::Range<f32>)> {
        let mut right = width;
        self.entries.iter().rev().map(move |(start, content)| {
            let progress = ((now - start) / WIPE_DURATION.as_secs_f64()).clamp(0.0, 1.0);
            let left = width * (1.0 - progress) as f32;
            let strip = left..right;
            right = left;
            (content, strip)
        })
    }

    pub fn show(&mut self, ui: &mut egui::Ui, content: Content) {
        let now = ui.input(|i| i.time);
        self.update(content, now);
        let rect = ui.available_rect_before_wrap();
        if !rect.is_positive() {
            return;
        }
        let painter = ui.painter().with_clip_rect(rect);
        for (entry, strip) in self.strips(now, rect.width()) {
            if strip.is_empty() {
                continue;
            }
            let clip = Rect::from_x_y_ranges(strip.start..=strip.end, 0.0..=rect.height())
                .translate(rect.min.to_vec2());
            let layer = painter.with_clip_rect(clip);
            for mut shape in entry.render(ui, rect.width()) {
                shape.translate(rect.min.to_vec2());
                layer.add(shape);
            }
        }
        if self.entries.len() > 1 {
            ui.ctx().request_repaint();
            for (_, strip) in self.strips(now, rect.width()).take(self.entries.len() - 1) {
                let center = pos2(rect.left() + strip.start, rect.center().y);
                painter.rect_filled(
                    Rect::from_center_size(center, vec2(EDGE_WIDTH, rect.height())),
                    0.0,
                    ui.visuals().text_color(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn content(name: &str, size: &str) -> Content {
        Content {
            name: name.into(),
            size: size.into(),
            ..Default::default()
        }
    }

    #[test]
    fn independent_edges_replace_even_with_empty_content() {
        let mut stream = WipeStream::default();
        stream.update(content("a", ""), 0.0);
        assert_eq!(stream.strips(0.0, 100.0).next().unwrap().1, 0.0..100.0);
        stream.update(content("b", ""), 1.0);
        stream.update(Content::default(), 1.05);
        stream.update(Content::default(), 1.08);
        let strips: Vec<_> = stream
            .strips(1.1, 100.0)
            .map(|(c, r)| (c.name.as_str(), r))
            .collect();
        assert_eq!(
            strips,
            [("", 75.0..100.0), ("b", 50.0..75.0), ("a", 0.0..50.0)]
        );
        stream.update(Content::default(), 1.2);
        assert_eq!(stream.entries.len(), 2);
        stream.update(Content::default(), 1.25);
        assert_eq!(stream.entries.len(), 1);
        assert!(stream.entries[0].1 == Content::default());
    }

    #[test]
    fn same_entry_metadata_has_its_own_wipes_and_resizes_proportionally() {
        let mut stream = WipeStream::default();
        for (now, size) in [(0.0, ""), (1.0, "1 MB"), (1.05, "2 MB"), (1.06, "2 MB")] {
            stream.update(content("a", size), now);
        }
        for width in [0.0, 320.0, 3840.0] {
            let strips: Vec<_> = stream
                .strips(1.1, width)
                .map(|(c, r)| (c.size.as_str(), r.start))
                .collect();
            assert_eq!(
                strips,
                [("2 MB", width * 0.75), ("1 MB", width * 0.5), ("", 0.0)]
            );
        }
    }
}
