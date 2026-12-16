//! eframe makes GL current here and restores egui's program, viewport,
//! scissor, VAO, blend and framebuffer-sRGB policy after the callback.
//! Restore the draw framebuffer, array buffer and texture binding ourselves.
use super::{Layer, Vertex};
use eframe::{
    egui, egui_glow,
    glow::{self as gl, HasContext},
};

const WIDTH: i32 = 1024;
const HEIGHT: i32 = 512;
const DRAW: i32 = 0;
const ACCUMULATE: i32 = 1;
const RESOLVE: i32 = 2;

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
    origin: gl::UniformLocation,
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
        for (i, name) in ["position_uv", "color", "bounds"].iter().enumerate() {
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
            for (i, count) in [4, 4, 4].into_iter().enumerate() {
                gl.enable_vertex_attrib_array(i as u32);
                gl.vertex_attrib_pointer_f32(
                    i as u32,
                    count,
                    gl::FLOAT,
                    false,
                    std::mem::size_of::<Vertex>() as i32,
                    i as i32 * 16,
                );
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
                origin: gl.get_uniform_location(program, "origin").unwrap(),
            };
            gl.bind_texture(gl::TEXTURE_2D, previous_texture);
            gl.bind_buffer(gl::ARRAY_BUFFER, previous_buffer);
            renderer
        }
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

    fn quad(&self, gl: &gl::Context, tex: gl::Texture, pass: i32) {
        unsafe {
            gl.bind_vertex_array(Some(self.quad));
            gl.bind_texture(gl::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(Some(&self.pass), pass);
            gl.draw_arrays(gl::TRIANGLES, 0, 3);
        }
    }

    pub(super) fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        painter: &egui_glow::Painter,
        camera: i32,
        vertices: &[Vertex],
        layers: &[Layer],
    ) {
        let gl = painter.gl();
        let Some(atlas) = painter.texture(egui::TextureId::default()) else {
            return;
        };
        let viewport = info.viewport_in_pixels();
        let clip = info.clip_rect_in_pixels();
        unsafe {
            let framebuffer = gl.get_parameter_framebuffer(gl::DRAW_FRAMEBUFFER_BINDING);
            let previous_texture = gl.get_parameter_texture(gl::TEXTURE_BINDING_2D);
            let previous_buffer = gl.get_parameter_buffer(gl::ARRAY_BUFFER_BINDING);
            gl.use_program(Some(self.program));
            gl.bind_buffer(gl::ARRAY_BUFFER, Some(self.buffer));
            // Vertex is an initialized array of f32 without padding.
            let bytes = std::slice::from_raw_parts(
                vertices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(vertices),
            );
            gl.buffer_data_u8_slice(gl::ARRAY_BUFFER, bytes, gl::STREAM_DRAW);

            // Only visit tiles intersecting the camera. Their origins stay
            // fixed in hierarchy coordinates across all contributing paths.
            let first = (-camera).div_euclid(WIDTH) * WIDTH;
            for x in (first..viewport.width_px - camera).step_by(WIDTH as usize) {
                for y in (0..viewport.height_px).step_by(HEIGHT as usize) {
                    gl.uniform_2_f32(Some(&self.origin), x as f32, y as f32);
                    for (i, layer) in layers.iter().enumerate() {
                        self.target(gl, self.scratch, true);
                        gl.blend_func(gl::ONE, gl::ONE_MINUS_SRC_ALPHA);
                        gl.bind_vertex_array(Some(self.mesh));
                        gl.uniform_1_i32(Some(&self.pass), DRAW);
                        gl.bind_texture(gl::TEXTURE_2D, Some(atlas));
                        gl.draw_arrays(
                            gl::TRIANGLES,
                            layer.vertices.start,
                            layer.vertices.end - layer.vertices.start,
                        );

                        self.target(gl, self.sum, i == 0);
                        gl.blend_func(gl::ONE, gl::ONE);
                        gl.uniform_1_f32(Some(&self.weight), layer.weight);
                        self.quad(gl, self.scratch, ACCUMULATE);
                    }
                    gl.bind_framebuffer(gl::DRAW_FRAMEBUFFER, framebuffer);
                    gl.viewport(
                        viewport.left_px + x + camera,
                        viewport.from_bottom_px + viewport.height_px - y - HEIGHT,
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
                    self.quad(gl, self.sum, RESOLVE);
                }
            }
            gl.bind_texture(gl::TEXTURE_2D, previous_texture);
            gl.bind_buffer(gl::ARRAY_BUFFER, previous_buffer);
        }
    }

    pub(super) fn destroy(self, gl: &gl::Context) {
        unsafe {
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
