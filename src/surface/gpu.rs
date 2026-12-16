//! All GL calls run with eframe's current context, in a Glow paint callback
//! or when the UI releases the cache for playback or shutdown. egui_glow reestablishes its program, VAO, blend, scissor,
//! viewport and framebuffer-sRGB policy after the callback. Restore the
//! framebuffer, array buffer and texture binding ourselves.
use super::{Commands, HEIGHT, Layer, Tile, WIDTH};
use eframe::{
    egui, egui_glow,
    glow::{self as gl, HasContext},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

// 64 MiB of RGBA8 cache. Extra layers stream through one reusable scratch
// texture, without evicting temporal samples or limiting the viewport.
const CACHE_LIMIT: usize = 128;
const DRAW: i32 = 0;
const ACCUMULATE: i32 = 1;
const RESOLVE: i32 = 2;
const DIRECT: i32 = 3;

pub(super) struct Renderer {
    program: gl::Program,
    pass: gl::UniformLocation,
    weight: gl::UniformLocation,
    mesh: gl::VertexArray,
    quad: gl::VertexArray,
    buffer: gl::Buffer,
    fbo: gl::Framebuffer,
    sum: gl::Texture,
    scratch: gl::Texture,
    // Keep the Arc alive alongside its pointer key, preventing address reuse.
    cache: HashMap<usize, (Arc<Commands>, gl::Texture)>,
    free: Vec<gl::Texture>,
}

fn key(commands: &Arc<Commands>) -> usize {
    Arc::as_ptr(commands) as usize
}

fn program(gl: &gl::Context) -> gl::Program {
    let prefix = if gl.version().is_embedded {
        "#version 300 es\nprecision highp float;\nprecision highp int;\n"
    } else {
        "#version 140\n"
    };
    unsafe {
        let program = gl.create_program().unwrap();
        for (kind, source) in [
            (gl::VERTEX_SHADER, include_str!("tile.vert")),
            (gl::FRAGMENT_SHADER, include_str!("tile.frag")),
        ] {
            let shader = gl.create_shader(kind).unwrap();
            gl.shader_source(shader, &format!("{prefix}{source}"));
            gl.compile_shader(shader);
            assert!(
                gl.get_shader_compile_status(shader),
                "{}",
                gl.get_shader_info_log(shader)
            );
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        for (i, name) in ["position_uv", "color", "bounds", "fade"]
            .iter()
            .enumerate()
        {
            gl.bind_attrib_location(program, i as u32, name);
        }
        gl.link_program(program);
        assert!(
            gl.get_program_link_status(program),
            "{}",
            gl.get_program_info_log(program)
        );
        program
    }
}

fn texture(gl: &gl::Context, format: u32) -> gl::Texture {
    unsafe {
        let tex = gl.create_texture().unwrap();
        gl.bind_texture(gl::TEXTURE_2D, Some(tex));
        for filter in [gl::TEXTURE_MIN_FILTER, gl::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(gl::TEXTURE_2D, filter, gl::NEAREST as i32);
        }
        let ty = if format == gl::RGBA8 {
            gl::UNSIGNED_BYTE
        } else {
            gl::HALF_FLOAT
        };
        gl.tex_image_2d(
            gl::TEXTURE_2D,
            0,
            format as i32,
            WIDTH,
            HEIGHT,
            0,
            gl::RGBA,
            ty,
            gl::PixelUnpackData::Slice(None),
        );
        tex
    }
}

impl Renderer {
    pub(super) fn new(gl: &gl::Context) -> Self {
        unsafe {
            let previous_texture = gl.get_parameter_texture(gl::TEXTURE_BINDING_2D);
            let previous_buffer = gl.get_parameter_buffer(gl::ARRAY_BUFFER_BINDING);
            let program = program(gl);
            gl.use_program(Some(program));
            gl.uniform_2_f32(
                gl.get_uniform_location(program, "tile_size").as_ref(),
                WIDTH as f32,
                HEIGHT as f32,
            );
            let mesh = gl.create_vertex_array().unwrap();
            gl.bind_vertex_array(Some(mesh));
            let buffer = gl.create_buffer().unwrap();
            gl.bind_buffer(gl::ARRAY_BUFFER, Some(buffer));
            for (i, count) in [4, 4, 4, 2].into_iter().enumerate() {
                gl.enable_vertex_attrib_array(i as u32);
                gl.vertex_attrib_pointer_f32(i as u32, count, gl::FLOAT, false, 56, i as i32 * 16);
            }
            let renderer = Self {
                program,
                pass: gl.get_uniform_location(program, "pass").unwrap(),
                weight: gl.get_uniform_location(program, "weight").unwrap(),
                mesh,
                buffer,
                quad: gl.create_vertex_array().unwrap(),
                fbo: gl.create_framebuffer().unwrap(),
                sum: texture(gl, gl::RGBA16F),
                scratch: texture(gl, gl::RGBA8),
                cache: HashMap::new(),
                free: Vec::new(),
            };
            gl.bind_texture(gl::TEXTURE_2D, previous_texture);
            gl.bind_buffer(gl::ARRAY_BUFFER, previous_buffer);
            renderer
        }
    }

    pub(super) fn contains(&self, commands: &Arc<Commands>) -> bool {
        self.cache.contains_key(&key(commands))
    }

    fn target(&self, gl: &gl::Context, tex: gl::Texture, clear: bool) {
        unsafe {
            gl.bind_framebuffer(gl::DRAW_FRAMEBUFFER, Some(self.fbo));
            gl.framebuffer_texture_2d(
                gl::DRAW_FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                Some(tex),
                0,
            );
            debug_assert_eq!(
                gl.check_framebuffer_status(gl::DRAW_FRAMEBUFFER),
                gl::FRAMEBUFFER_COMPLETE
            );
            gl.viewport(0, 0, WIDTH, HEIGHT);
            gl.disable(gl::SCISSOR_TEST);
            if clear {
                gl.clear_buffer_f32_slice(gl::COLOR, 0, &[0.0; 4]);
            }
        }
    }

    fn rasterize(&self, gl: &gl::Context, tex: gl::Texture, atlas: gl::Texture, layer: &Layer) {
        self.target(gl, tex, true);
        unsafe {
            gl.blend_func(gl::ONE, gl::ONE_MINUS_SRC_ALPHA);
            gl.bind_vertex_array(Some(self.mesh));
            gl.bind_buffer(gl::ARRAY_BUFFER, Some(self.buffer));
            // Contiguous initialized arrays of f32 have no padding.
            let bytes = std::slice::from_raw_parts(
                layer.vertices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(layer.vertices.as_slice()),
            );
            gl.buffer_data_u8_slice(gl::ARRAY_BUFFER, bytes, gl::STREAM_DRAW);
            gl.uniform_1_i32(Some(&self.pass), DRAW);
            gl.bind_texture(gl::TEXTURE_2D, Some(atlas));
            gl.draw_arrays(gl::TRIANGLES, 0, layer.vertices.len() as i32);
        }
    }

    fn quad(&self, gl: &gl::Context, tex: gl::Texture, pass: i32) {
        unsafe {
            gl.bind_vertex_array(Some(self.quad));
            gl.bind_texture(gl::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(Some(&self.pass), pass);
            gl.draw_arrays(gl::TRIANGLES, 0, 3);
        }
    }

    pub(super) fn paint(
        &mut self,
        info: egui::PaintCallbackInfo,
        painter: &egui_glow::Painter,
        tiles: &[Tile],
    ) {
        let gl = painter.gl();
        let Some(atlas) = painter.texture(egui::TextureId::default()) else {
            return;
        };
        let viewport = info.viewport_in_pixels();
        let clip = info.clip_rect_in_pixels();
        let visible: HashSet<_> = tiles
            .iter()
            .flat_map(|t| t.layers.iter().map(|l| key(&l.commands)))
            .collect();
        let mut free = std::mem::take(&mut self.free);
        self.cache.retain(|id, (_, tex)| {
            if visible.contains(id) {
                true
            } else {
                free.push(*tex);
                false
            }
        });
        unsafe {
            let framebuffer = gl.get_parameter_framebuffer(gl::DRAW_FRAMEBUFFER_BINDING);
            let previous_texture = gl.get_parameter_texture(gl::TEXTURE_BINDING_2D);
            let previous_buffer = gl.get_parameter_buffer(gl::ARRAY_BUFFER_BINDING);
            gl.use_program(Some(self.program));
            for tile in tiles {
                let direct = tile.layers.len() == 1 && tile.layers[0].weight == 1.0;
                let mut output = self.sum;
                for (index, layer) in tile.layers.iter().enumerate() {
                    let id = key(&layer.commands);
                    let tex = if let Some((_, tex)) = self.cache.get(&id) {
                        *tex
                    } else {
                        let tex = if self.cache.len() < CACHE_LIMIT {
                            let tex = free.pop().unwrap_or_else(|| texture(gl, gl::RGBA8));
                            self.cache.insert(id, (layer.commands.clone(), tex));
                            tex
                        } else {
                            self.scratch
                        };
                        self.rasterize(gl, tex, atlas, layer);
                        tex
                    };
                    if direct {
                        output = tex;
                    } else {
                        self.target(gl, self.sum, index == 0);
                        gl.blend_func(gl::ONE, gl::ONE);
                        gl.uniform_1_f32(Some(&self.weight), layer.weight);
                        self.quad(gl, tex, ACCUMULATE);
                    }
                }
                gl.bind_framebuffer(gl::DRAW_FRAMEBUFFER, framebuffer);
                gl.viewport(
                    viewport.left_px + tile.screen.0,
                    viewport.from_bottom_px + viewport.height_px - tile.screen.1 - HEIGHT,
                    WIDTH,
                    HEIGHT,
                );
                gl.enable(gl::SCISSOR_TEST);
                gl.scissor(
                    clip.left_px,
                    clip.from_bottom_px,
                    clip.width_px,
                    clip.height_px,
                );
                gl.blend_func(gl::ONE, gl::ONE_MINUS_SRC_ALPHA);
                self.quad(gl, output, if direct { DIRECT } else { RESOLVE });
            }
            gl.bind_texture(gl::TEXTURE_2D, previous_texture);
            gl.bind_buffer(gl::ARRAY_BUFFER, previous_buffer);
            // Keep a small reserve for the next highlight change.
            for tex in free.drain(8.min(free.len())..) {
                gl.delete_texture(tex);
            }
            self.free = free;
        }
    }

    pub(super) fn destroy(self, gl: &gl::Context) {
        unsafe {
            for (_, tex) in self.cache.into_values() {
                gl.delete_texture(tex);
            }
            for tex in self.free {
                gl.delete_texture(tex);
            }
            gl.delete_texture(self.sum);
            gl.delete_texture(self.scratch);
            gl.delete_framebuffer(self.fbo);
            gl.delete_buffer(self.buffer);
            gl.delete_vertex_array(self.mesh);
            gl.delete_vertex_array(self.quad);
            gl.delete_program(self.program);
        }
    }
}
