//! Pixel composition only while traversing. All presentations are tessellated
//! from this frame's egui shapes. No meshes or samples survive the callback.
mod gpu;
use eframe::{
    egui::{
        self,
        epaint::{ClippedShape, Primitive},
    },
    egui_glow, glow,
};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
};

type Vertex = [f32; 12];

struct Layer {
    vertices: Range<i32>,
    weight: f32,
}

#[derive(Default)]
pub struct Compositor {
    disabled: bool,
    renderer: Arc<Mutex<Option<gpu::Renderer>>>,
}

impl Compositor {
    pub fn new(gl: Option<&glow::Context>) -> Self {
        use glow::HasContext;
        let supported = gl.is_some_and(|gl| {
            let v = gl.version();
            if v.is_embedded {
                v.major >= 3
                    && gl.supported_extensions().iter().any(|ext| {
                        ext.ends_with("color_buffer_float")
                            || ext.ends_with("color_buffer_half_float")
                    })
            } else {
                (v.major, v.minor) >= (3, 1)
            }
        });
        if !supported {
            eprintln!(
                "Traversal fades require OpenGL 3.1 or GLES 3 with float color buffers. Showing the live directory directly."
            );
        }
        Self {
            disabled: !supported,
            ..Default::default()
        }
    }

    pub fn available(&self) -> bool {
        !self.disabled
    }

    pub fn paint(
        &self,
        ui: &egui::Ui,
        viewport: egui::Rect,
        camera: f32,
        presentations: Vec<(Vec<ClippedShape>, f32)>,
    ) {
        let scale = ui.ctx().pixels_per_point();
        let camera = (camera * scale).round() as i32;
        let atlas = ui.ctx().fonts(|fonts| fonts.font_image_size());
        let mut vertices = vec![];
        let mut layers = vec![];
        for (shapes, weight) in presentations {
            let start = vertices.len() as i32;
            for primitive in ui.ctx().tessellate(shapes, scale) {
                let Primitive::Mesh(mesh) = primitive.primitive else {
                    unreachable!("only directory meshes")
                };
                debug_assert_eq!(mesh.texture_id, egui::TextureId::default());
                let clip = primitive.clip_rect;
                let min = (clip.min.to_vec2() * scale).round();
                let max = (clip.max.to_vec2() * scale).round();
                vertices.reserve(mesh.indices.len());
                for index in mesh.indices {
                    let v = mesh.vertices[index as usize];
                    let [r, g, b, a] = v.color.to_array().map(|c| c as f32 / 255.0);
                    // The atlas can grow between this point and eframe's upload.
                    // Carry texel coordinates and normalize against the bound texture.
                    vertices.push([
                        v.pos.x * scale,
                        v.pos.y * scale,
                        v.uv.x * atlas[0] as f32,
                        v.uv.y * atlas[1] as f32,
                        r,
                        g,
                        b,
                        a,
                        min.x,
                        min.y,
                        max.x,
                        max.y,
                    ]);
                }
            }
            layers.push(Layer {
                vertices: start..vertices.len() as i32,
                weight,
            });
        }
        let renderer = self.renderer.clone();
        let callback = egui_glow::CallbackFn::new(move |info, painter| {
            let mut guard = renderer.lock().unwrap();
            let gpu = guard.get_or_insert_with(|| gpu::Renderer::new(painter.gl()));
            gpu.paint(info, painter, camera, &vertices, &layers);
        });
        ui.painter()
            .with_clip_rect(viewport)
            .add(egui::PaintCallback {
                rect: viewport,
                callback: Arc::new(callback),
            });
    }

    pub fn release(&self, gl: &glow::Context) {
        if let Some(renderer) = self.renderer.lock().unwrap().take() {
            renderer.destroy(gl);
        }
    }
}
