use super::*;
use eframe::{egui::pos2, glow::HasContext};

#[test]
fn sparse_extents_use_transparent_history_and_reset_on_scale_change() {
    let size = vec2(900.0, 500.0);
    let mut compositor = Compositor::default();
    let mut initial = Surface::new(1.0);
    let distant = Rect::from_min_size(pos2(65536.0, 0.0), vec2(32.0, 32.0));
    initial.fill(distant, Color32::WHITE);
    compositor.submit(initial, size, 1.0, 0.0);
    assert_eq!(compositor.tiles.len(), 1);
    assert!(!compositor.active());
    let mut next = Surface::new(1.0);
    next.fill(
        Rect::from_min_size(pos2(0.0, 0.0), vec2(4.0, 4.0)),
        Color32::WHITE,
    );
    compositor.submit(next, size, 1.0, 1.0);
    assert_eq!(compositor.tiles.len(), 2);
    for tile in compositor.tiles.values() {
        let visible: f32 = tile
            .weights(1.075)
            .filter(|(v, _)| !v.is_empty())
            .map(|(_, w)| w)
            .sum();
        assert_eq!(visible, 0.5);
    }
    compositor.advance(1.15);
    assert_eq!(compositor.tiles.len(), 1);
    assert!(!compositor.active());
    compositor.submit(Surface::new(2.0), size, 2.0, 1.16);
    assert!(compositor.tiles.is_empty());
}

// Render over blue. A 50% linear-light white/black mix encodes to sRGB
// 188, while a fading opaque red contributes 50% red and reveals 50% blue.
#[test]
#[ignore = "opens a native Glow window, reads three pixels"]
fn glow_linear_average_transparency_and_camera() {
    struct Probe {
        compositor: Compositor,
        pixels: Arc<Mutex<Option<[u8; 12]>>>,
    }
    impl eframe::App for Probe {
        fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
            if self.pixels.lock().unwrap().is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(Color32::BLUE))
                .show(ctx, |ui| {
                    let viewport = ui.max_rect();
                    let scale = ctx.pixels_per_point();
                    let mut before = Surface::new(scale);
                    let mut after = Surface::new(scale);
                    let white = Rect::from_min_size(pos2(32.0, 0.0), vec2(32.0, 32.0));
                    before.fill(white, Color32::WHITE);
                    before.fill(white.translate(vec2(32.0, 0.0)), Color32::RED);
                    after.fill(white, Color32::BLACK);
                    self.compositor.submit(before, viewport.size(), scale, 0.0);
                    self.compositor.submit(after, viewport.size(), scale, 1.0);
                    self.compositor.paint(ui, viewport, -32.0, 1.075);
                    let pixels = self.pixels.clone();
                    let callback = egui_glow::CallbackFn::new(move |info, painter| {
                        let mut rgba = [0; 12];
                        for (i, out) in rgba.chunks_mut(4).enumerate() {
                            unsafe {
                                painter.gl().read_pixels(
                                    ((16 + 32 * i) as f32 * scale) as i32,
                                    info.screen_size_px[1] as i32 - (16.0 * scale) as i32,
                                    1,
                                    1,
                                    glow::RGBA,
                                    glow::UNSIGNED_BYTE,
                                    glow::PixelPackData::Slice(Some(out)),
                                );
                            }
                        }
                        *pixels.lock().unwrap() = Some(rgba);
                    });
                    ui.painter().add(egui::PaintCallback {
                        rect: viewport,
                        callback: Arc::new(callback),
                    });
                });
        }
        fn on_exit(&mut self, gl: Option<&glow::Context>) {
            self.compositor.release_gpu(gl.unwrap());
            assert!(self.compositor.gpu.lock().unwrap().is_none());
        }
    }
    let pixels = Arc::new(Mutex::new(None));
    let probe = Probe {
        compositor: Compositor::default(),
        pixels: pixels.clone(),
    };
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default().with_inner_size([320.0, 240.0]),
        event_loop_builder: Some(Box::new(|builder| {
            #[cfg(target_os = "linux")]
            {
                use winit::platform::x11::EventLoopBuilderExtX11;
                builder.with_any_thread(true);
            }
            #[cfg(windows)]
            {
                use winit::platform::windows::EventLoopBuilderExtWindows;
                builder.with_any_thread(true);
            }
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Browser blend probe",
        options,
        Box::new(move |_| Ok(Box::new(probe))),
    )
    .unwrap();
    let actual = pixels.lock().unwrap().unwrap();
    let expected = [188, 188, 188, 255, 128, 0, 127, 255, 0, 0, 255, 255];
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(&a, b)| a.abs_diff(b) <= 2),
        "{actual:?}"
    );
}
