use eframe::egui;
use std::time::Duration;

const WIPE_DURATION: Duration = Duration::from_millis(200);

#[derive(Default, PartialEq)]
pub struct Content {
    pub directory: String,
    pub name: String,
    pub size: String,
}

#[derive(Default)]
pub struct Header {
    current: Option<Content>,
    previous: Option<(Content, f64)>,
}

impl Header {
    fn update(&mut self, content: Content, now: f64) -> f32 {
        if self
            .previous
            .as_ref()
            .is_some_and(|(_, start)| now >= start + WIPE_DURATION.as_secs_f64())
        {
            self.previous = None;
        }
        if self.current.as_ref() != Some(&content) {
            let old = self.current.replace(content);
            // Retarget the revealed side in place. Restarting the sweep would
            // expose stale text again during key repeat or a metadata update.
            if self.previous.is_none() {
                self.previous = old.map(|old| (old, now));
            }
        }
        self.previous.as_ref().map_or(1.0, |(_, start)| {
            ((now - start) / WIPE_DURATION.as_secs_f64()).clamp(0.0, 1.0) as f32
        })
    }

    pub fn show(&mut self, ui: &mut egui::Ui, content: Content) {
        let progress = self.update(content, ui.input(|i| i.time));
        let rect = ui.available_rect_before_wrap();
        let (left, right) = clips(rect, progress);
        if let Some((old, _)) = &self.previous {
            ui.ctx().request_repaint();
            let mut outgoing = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("previous")
                    .max_rect(rect)
                    .disabled(),
            );
            outgoing.set_opacity(ui.opacity());
            paint(&mut outgoing, old, left);
        }
        paint(ui, self.current.as_ref().unwrap(), right);
    }
}

fn clips(rect: egui::Rect, progress: f32) -> (egui::Rect, egui::Rect) {
    let mut left = rect;
    let mut right = rect;
    left.max.x = egui::lerp(rect.x_range(), 1.0 - progress);
    right.min.x = left.max.x;
    (left, right)
}

fn paint(ui: &mut egui::Ui, content: &Content, clip: egui::Rect) {
    ui.shrink_clip_rect(clip);
    ui.add(egui::Label::new(egui::RichText::new(&content.directory).size(26.0)).truncate());
    ui.add(egui::Label::new(egui::RichText::new(&content.name).size(36.0)).wrap());
    ui.add(egui::Label::new(egui::RichText::new(&content.size).size(26.0)).truncate());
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
    fn first_frame_is_static_then_entries_and_metadata_wipe() {
        let mut header = Header::default();
        assert_eq!(header.update(content("a", ""), 0.0), 1.0);
        assert_eq!(header.update(content("b", ""), 1.0), 0.0);
        assert_eq!(header.update(content("b", ""), 1.1), 0.5);
        assert_eq!(header.update(content("b", ""), 1.2), 1.0);
        assert!(header.previous.is_none());
        assert_eq!(header.update(content("b", "1 MB"), 2.0), 0.0);
        assert_eq!(header.update(content("b", "2 MB"), 3.0), 0.0);
        assert_eq!(header.update(Content::default(), 4.0), 0.0);
        assert_eq!(header.update(content("a", ""), 5.0), 0.0);
    }

    #[test]
    fn interruption_retargets_without_rewinding() {
        let mut header = Header::default();
        header.update(Content::default(), 0.0);
        header.update(content("a", ""), 1.0);
        assert_eq!(header.update(content("b", ""), 1.1), 0.5);
        assert_eq!(header.update(content("b", "3 MB"), 1.15), 0.75);
        assert_eq!(header.update(content("b", "3 MB"), 1.2), 1.0);
        assert!(header.previous.is_none());
        assert!(header.current == Some(content("b", "3 MB")));
    }

    #[test]
    fn clips_share_one_boundary_even_when_resized() {
        for width in [0.0, 1.5, 3840.0] {
            let rect = egui::Rect::from_min_size(egui::pos2(12.0, 5.0), egui::vec2(width, 200.0));
            for t in [0.0, 0.5, 1.0] {
                let (left, right) = clips(rect, t);
                assert_eq!(left.left(), rect.left());
                assert_eq!(right.right(), rect.right());
                assert_eq!(left.right(), right.left());
                assert_eq!(right.width(), width * t);
            }
        }
    }
}
