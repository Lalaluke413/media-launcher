//! Only this opt-in test reads GL pixels. Exercise the production path with
//! real directory shapes, then add calibrated patches below the moving rows.
use super::*;
use eframe::{
    egui_glow,
    glow::{self, HasContext},
};
use std::sync::Mutex;

const CAMERA: f32 = -700.0;
const POINTS: [(f32, f32); 9] = [
    (16.0, 26.0), // Previous cursor position
    (16.0, 98.0), // Current, aligned cursor
    (16.0, 192.0),
    (48.0, 192.0),
    (80.0, 192.0),
    (112.0, 192.0),
    (144.0, 192.0),
    (176.0, 192.0),
    (208.0, 192.0),
];
type Samples = [[u8; 4]; POINTS.len()];

struct Probe {
    view: BrowserView,
    results: Arc<Mutex<Vec<Samples>>>,
}

impl eframe::App for Probe {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let index = self.results.lock().unwrap().len();
        if index >= 4 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLUE))
            .show(ctx, |ui| {
                let viewport = ui.max_rect();
                let scale = ctx.pixels_per_point();
                let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(1400.0, 260.0));
                let mut layers = vec![];
                for (i, nav) in self.view.history.states().enumerate() {
                    let mut shapes = self.view.render(ui.painter(), nav, bounds);
                    let mut fill = |col: usize, color| {
                        shapes.push(ClippedShape {
                            clip_rect: bounds,
                            shape: egui::Shape::rect_filled(
                                Rect::from_min_size(
                                    egui::pos2(32.0 * col as f32 - CAMERA, 176.0),
                                    vec2(32.0, 32.0),
                                ),
                                0.0,
                                color,
                            ),
                        });
                    };
                    fill(0, Color32::from_rgb(50, 170, 80));
                    fill(1, Color32::from_white_alpha(128));
                    fill(
                        2,
                        if i == 0 {
                            Color32::WHITE
                        } else {
                            Color32::BLACK
                        },
                    );
                    if i == 0 {
                        fill(3, Color32::RED);
                    }
                    // Opaque black followed by half white makes sRGB 128
                    // before interpolation with the other presentations' black.
                    fill(4, Color32::BLACK);
                    if i == 0 {
                        fill(4, Color32::from_white_alpha(128));
                    }
                    fill(5, [Color32::RED, Color32::GREEN, Color32::BLUE][i]);
                    let weights = match index {
                        0 | 1 => [0.5, 0.25, 0.25],
                        2 => [0.125, 0.75, 0.125],
                        _ => [0.875, 0.0625, 0.0625],
                    };
                    layers.push((shapes, weights[i]));
                }
                if index == 1 {
                    layers.reverse();
                }
                self.view.compositor.paint(ui, viewport, CAMERA, layers);
                let results = self.results.clone();
                let callback = egui_glow::CallbackFn::new(move |info, painter| {
                    let mut pixels = [[0; 4]; POINTS.len()];
                    for ((x, y), out) in POINTS.into_iter().zip(&mut pixels) {
                        // SAFETY: eframe's context is current; each slice holds one RGBA8 pixel.
                        unsafe {
                            painter.gl().read_pixels(
                                (x * scale) as i32,
                                info.screen_size_px[1] as i32 - (y * scale) as i32,
                                1,
                                1,
                                glow::RGBA,
                                glow::UNSIGNED_BYTE,
                                glow::PixelPackData::Slice(Some(out)),
                            );
                        }
                    }
                    results.lock().unwrap().push(pixels);
                });
                ui.painter().add(egui::PaintCallback {
                    rect: viewport,
                    callback: Arc::new(callback),
                });
            });
        ctx.request_repaint();
    }
    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        self.view.compositor.release(gl.unwrap());
    }
}

#[test]
#[ignore = "requires a desktop OpenGL context and opens a small window"]
fn complete_presentations_preserve_aligned_cursors_and_linear_pixel_weights() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for name in ["a", "b", "c"] {
        let child = root.join(name);
        std::fs::create_dir(&child).unwrap();
        for i in 0..3 {
            std::fs::write(child.join(format!("{i}.mp4")), b"").unwrap();
        }
    }
    let mut browser = Browser::new(Some(root.clone()));
    let mut view = BrowserView::default();
    draw(&mut browser, &mut view, 0.0, true);
    browser.navigate(root.join("a"));
    draw(&mut browser, &mut view, 1.0, true);
    browser.back();
    browser.navigate(root.join("b"));
    draw(&mut browser, &mut view, 1.0375, true);
    assert_eq!(view.history.states().count(), 3);
    for column in view.columns.values_mut() {
        column.motion = RowMotion::new(0.0, 0.0);
        column.motion.update(2.0 * ROW_HEIGHT, 0.0, 1.04);
        column.sample(260.0, 1.09);
        assert_eq!(column.frame.cursor, Some(91.0));
    }
    let results = Arc::new(Mutex::new(vec![]));
    let probe = Probe {
        view,
        results: results.clone(),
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
    let frames = results.lock().unwrap();
    assert_eq!(frames.len(), 4);
    let expected = [
        [0, 0, 255, 255],
        [43, 43, 255, 255],
        [50, 170, 80, 255],
        [128, 128, 255, 255],
        [188, 188, 188, 255],
        [128, 0, 127, 255],
        [92, 92, 92, 255],
        [188, 137, 137, 255],
        [0, 0, 255, 255],
    ];
    for (i, frame) in frames.iter().enumerate() {
        for (j, (actual, reference)) in frame.iter().zip(expected).enumerate() {
            if i >= 2 && (4..8).contains(&j) {
                continue;
            }
            assert!(
                actual
                    .iter()
                    .zip(reference)
                    .all(|(&a, b)| a.abs_diff(b) <= 2),
                "frame {i}, point {j}: {actual:?} expected {reference:?}"
            );
        }
    }
    for (a, b) in frames[0].iter().flatten().zip(frames[1].iter().flatten()) {
        assert!(a.abs_diff(*b) <= 1);
    }
    assert!(frames[2][4][0] < frames[0][4][0] && frames[0][4][0] < frames[3][4][0]);
}
