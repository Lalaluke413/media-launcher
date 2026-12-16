//! Sparse transparent display lists, in directory coordinates. Only visible
//! tiles are rasterized. A cached texture is disposable: the vector source
//! remains available throughout its contribution, even outside the viewport.
mod gpu;
use crate::temporal::TemporalBlend;
use eframe::{
    egui::{self, Color32, Rect, Vec2, vec2},
    egui_glow, glow,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const WIDTH: i32 = 512;
const HEIGHT: i32 = 256;
const LABEL_FADE_WIDTH: f32 = 48.0;
type Origin = (i32, i32);
type Commands = Vec<Mark>;

#[derive(Clone, PartialEq)]
struct Mark {
    rect: Rect,
    color: Color32,
    label: Option<Arc<str>>,
}

pub struct Surface {
    scale: f32,
    tiles: BTreeMap<Origin, Commands>,
}

impl Surface {
    pub fn new(scale: f32) -> Self {
        Self {
            scale,
            tiles: BTreeMap::new(),
        }
    }
    pub fn fill(&mut self, rect: Rect, color: Color32) {
        self.add(
            rect,
            Mark {
                rect,
                color,
                label: None,
            },
        );
    }
    pub fn label(&mut self, painter: &egui::Painter, rect: Rect, text: &str, color: Color32) {
        // A short label in a viewport-wide row occupies just its glyph tiles.
        let mut ink = rect;
        if rect.width() * self.scale > WIDTH as f32 {
            let galley = label(painter, text, color);
            ink.max.x = rect
                .right()
                .min(rect.left() + galley.mesh_bounds.right() + 1.0 / self.scale);
        }
        self.add(
            ink,
            Mark {
                rect,
                color,
                label: Some(text.into()),
            },
        );
    }
    fn add(&mut self, rect: Rect, mark: Mark) {
        if !rect.is_positive() {
            return;
        }
        let span = |start: f32, end: f32, size: i32| {
            let a = (start * self.scale / size as f32).floor().max(0.0) as i32;
            let b = (end * self.scale / size as f32).ceil() as i32;
            (a..b).map(move |i| i * size)
        };
        for x in span(rect.left(), rect.right(), WIDTH) {
            for y in span(rect.top(), rect.bottom(), HEIGHT) {
                self.tiles.entry((x, y)).or_default().push(mark.clone());
            }
        }
    }
}

fn label(painter: &egui::Painter, text: &str, color: Color32) -> Arc<egui::Galley> {
    painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(30.0), color)
}

#[derive(Default)]
pub struct Compositor {
    immediate: bool,
    geometry: Option<(Vec2, f32)>,
    tiles: BTreeMap<Origin, TemporalBlend<Commands>>,
    gpu: Arc<Mutex<Option<gpu::Renderer>>>,
}

impl Compositor {
    pub fn for_context(gl: Option<&glow::Context>) -> Self {
        use glow::HasContext;
        let supported = gl.is_some_and(|gl| {
            let v = gl.version();
            if v.is_embedded {
                v.major >= 3
                    && gl.supported_extensions().iter().any(|name| {
                        name.ends_with("color_buffer_half_float")
                            || name.ends_with("color_buffer_float")
                    })
            } else {
                (v.major, v.minor) >= (3, 1)
            }
        });
        if !supported {
            eprintln!(
                "Directory temporal blending unavailable on this GL context. Using immediate egui rendering."
            );
        }
        Self {
            immediate: !supported,
            ..Default::default()
        }
    }

    pub fn needs_reset(&self, size: Vec2, scale: f32) -> bool {
        self.geometry != Some((size, scale))
    }

    pub fn submit(&mut self, mut surface: Surface, size: Vec2, scale: f32, now: f64) {
        let reset = self.immediate || self.needs_reset(size, scale);
        if reset {
            self.tiles.clear();
            self.geometry = Some((size, scale));
        }
        for (key, history) in &mut self.tiles {
            history.push(now, surface.tiles.remove(key).unwrap_or_default());
        }
        for (key, commands) in surface.tiles {
            let history = if reset {
                TemporalBlend::stable(commands)
            } else {
                let mut h = TemporalBlend::stable(vec![]);
                h.push(now, commands);
                h
            };
            self.tiles.insert(key, history);
        }
    }

    pub fn active(&self) -> bool {
        self.tiles.values().any(TemporalBlend::active)
    }

    pub fn advance(&mut self, now: f64) {
        self.tiles.retain(|_, h| {
            h.advance(now);
            h.active() || !h.current().is_empty()
        });
    }

    pub fn paint(&mut self, ui: &egui::Ui, viewport: Rect, camera: f32, now: f64) {
        self.advance(now);
        if self.active() {
            ui.ctx().request_repaint();
        }
        if !viewport.is_positive() {
            return;
        }
        let scale = ui.ctx().pixels_per_point();
        let offset = (camera * scale).round() as i32;
        if self.immediate {
            for (&(x, y), history) in &self.tiles {
                let origin = viewport.min + vec2(offset as f32, 0.0) / scale;
                let tile = Rect::from_min_size(
                    origin + vec2(x as f32, y as f32) / scale,
                    vec2(WIDTH as f32, HEIGHT as f32) / scale,
                );
                let clip = viewport.intersect(tile);
                if clip.is_positive() {
                    paint_immediate(
                        &ui.painter().with_clip_rect(clip),
                        history.current(),
                        origin.to_vec2(),
                    );
                }
            }
            return;
        }
        let mut tiles = vec![];
        let cache = self.gpu.lock().unwrap();
        for (&origin @ (x, y), history) in &self.tiles {
            if x + offset + WIDTH <= 0
                || (x + offset) as f32 >= viewport.width() * scale
                || y as f32 >= viewport.height() * scale
            {
                continue;
            }
            let mut layers: Vec<Layer> = vec![];
            for (commands, weight) in history.weights(now) {
                if commands.is_empty() || weight == 0.0 {
                    continue;
                }
                if let Some(layer) = layers
                    .iter_mut()
                    .find(|l| Arc::ptr_eq(&l.commands, commands))
                {
                    layer.weight += weight;
                    continue;
                }
                let cached = cache.as_ref().is_some_and(|gpu| gpu.contains(commands));
                let vertices = if cached {
                    vec![]
                } else {
                    vertices(ui, commands, origin, scale)
                };
                layers.push(Layer {
                    commands: commands.clone(),
                    weight,
                    vertices,
                });
            }
            if !layers.is_empty() {
                tiles.push(Tile {
                    screen: (x + offset, y),
                    layers,
                });
            }
        }
        drop(cache);
        let gpu = self.gpu.clone();
        let callback = egui_glow::CallbackFn::new(move |info, painter| {
            let mut guard = gpu.lock().unwrap();
            let renderer = guard.get_or_insert_with(|| gpu::Renderer::new(painter.gl()));
            renderer.paint(info, painter, &tiles);
        });
        ui.painter()
            .with_clip_rect(viewport)
            .add(egui::PaintCallback {
                rect: viewport,
                callback: Arc::new(callback),
            });
    }

    pub fn release_gpu(&mut self, gl: &glow::Context) {
        if let Some(renderer) = self.gpu.lock().unwrap().take() {
            renderer.destroy(gl);
        }
    }
}

// Fallback for contexts without float blending. Use the same current
// directory commands, with opacity interpolated across glyph vertices.
fn paint_immediate(painter: &egui::Painter, commands: &Commands, offset: Vec2) {
    for mark in commands {
        let rect = mark.rect.translate(offset);
        if let Some(text) = &mark.label {
            let mut galley = label(painter, text, mark.color);
            if galley.size().x > rect.width() {
                for row in &mut Arc::make_mut(&mut galley).rows {
                    for v in &mut Arc::make_mut(&mut row.row).visuals.mesh.vertices {
                        let distance = rect.width() - row.pos.x - v.pos.x;
                        v.color = v.color.gamma_multiply(
                            (distance / LABEL_FADE_WIDTH.min(rect.width())).clamp(0.0, 1.0),
                        );
                    }
                }
            }
            let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
            painter.with_clip_rect(rect).galley(pos, galley, mark.color);
        } else {
            painter.rect_filled(rect, 0.0, mark.color);
        }
    }
}

struct Tile {
    screen: Origin,
    layers: Vec<Layer>,
}

struct Layer {
    commands: Arc<Commands>,
    weight: f32,
    vertices: Vec<[f32; 14]>,
}

// egui's galley meshes use physical atlas coordinates. Normalize in the
// shader after eframe uploads the final (possibly grown) atlas for this pass.
fn vertices(ui: &egui::Ui, commands: &Commands, (x, y): Origin, scale: f32) -> Vec<[f32; 14]> {
    let base = vec2(x as f32, y as f32);
    let mut data = vec![];
    for mark in commands {
        let min = mark.rect.min.to_vec2() * scale - base;
        let max = mark.rect.max.to_vec2() * scale - base;
        let color = mark.color.to_array().map(|v| v as f32 / 255.0);
        let mut vertex = |p: Vec2, uv: Vec2, fade: f32| {
            data.push([
                p.x,
                p.y,
                uv.x,
                uv.y,
                color[0],
                color[1],
                color[2],
                color[3],
                min.x.round(),
                min.y.round(),
                max.x.round(),
                max.y.round(),
                fade,
                max.x,
            ]);
        };
        if let Some(text) = &mark.label {
            let galley = label(ui.painter(), text, mark.color);
            let fade = if galley.size().x > mark.rect.width() {
                LABEL_FADE_WIDTH.min(mark.rect.width()) * scale
            } else {
                0.0
            };
            let origin =
                (min + vec2(0.0, (mark.rect.height() - galley.size().y) * scale * 0.5)).round();
            for row in &galley.rows {
                let mesh = &row.visuals.mesh;
                for &idx in &mesh.indices {
                    let v = mesh.vertices[idx as usize];
                    vertex(
                        origin + (row.pos.to_vec2() + v.pos.to_vec2()) * scale,
                        v.uv.to_vec2(),
                        fade,
                    );
                }
            }
        } else {
            let a = vec2(max.x, min.y);
            let b = vec2(min.x, max.y);
            for p in [min, a, b, b, a, max] {
                vertex(p.round(), Vec2::ZERO, 0.0);
            }
        }
    }
    data
}

#[cfg(test)]
mod tests;
