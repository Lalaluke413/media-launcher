use super::*;

#[test]
fn hit_testing_tracks_both_cameras_during_navigation() {
    let temp = tempfile::tempdir().unwrap();
    let child = temp.path().canonicalize().unwrap().join("child");
    std::fs::create_dir(&child).unwrap();
    for i in 0..8 {
        std::fs::write(child.join(format!("{i}.mp4")), b"").unwrap();
    }
    let mut browser = Browser::new(Some(temp.path().into()));
    browser.navigate(child.clone());
    browser.select(3);
    let mut view = BrowserView::default();
    let ctx = egui::Context::default();
    let mut frame = |browser: &mut Browser, time, press: Option<bool>| {
        let pos = egui::pos2(100.0, 32.0);
        let mut input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(416.0, 276.0))),
            events: vec![egui::Event::PointerMoved(pos)],
            ..Default::default()
        };
        if let Some(pressed) = press {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let mut result = None;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                result = show(ui, browser, &mut view, true, 1);
            });
        });
        result
    };
    frame(&mut browser, 0.0, None);
    browser.select(4);
    frame(&mut browser, 0.02, None);
    frame(&mut browser, 0.08, None);
    frame(&mut browser, 0.09, Some(true));
    assert_eq!(frame(&mut browser, 0.1, Some(false)), Some(1));
    assert!(view.camera.active(0.1));
    assert!(view.columns[&child].motion.camera.active(0.1));
    assert!(!view.columns.values().any(|v| v.roles.active()));
    assert_eq!(browser.selected_entry().unwrap().name, "4.mp4");
}

#[test]
fn synchronized_motion_cancels_on_screen_even_when_retargeted() {
    let h = ROW_HEIGHT;
    let mut m = RowMotion::new(3.0 * h, 0.0);
    assert!(!m.active(0.0));
    m.update(4.0 * h, h, 1.0);
    assert_eq!(m.camera.at(1.0), 0.0);
    m.update(4.0 * h, h, 1.025);
    assert_eq!(m.camera.at(1.05), h * 0.875);
    let cursor = m.cursor.at(1.05);
    let scroll = m.camera.at(1.05);
    m.update(5.0 * h, 2.0 * h, 1.05);
    assert_eq!(m.cursor.at(1.05), cursor);
    assert_eq!(m.camera.at(1.05), scroll);
    for t in [1.05, 1.07, 1.1, 1.151] {
        assert!((m.cursor.at(t) - m.camera.at(t) - 3.0 * h).abs() < 0.001);
    }
    assert!(!m.active(1.151));
    assert_eq!(m.cursor.at(1.151), 5.0 * h);
    m.update(4.0 * h, 2.0 * h, 2.0);
    assert_eq!(m.cursor.at(2.05), 4.125 * h);
    assert_eq!(m.cursor.at(2.1), 4.0 * h);
    assert!(!m.active(2.1));
}

fn draw(browser: &mut Browser, view: &mut BrowserView, time: f64, ensure: bool) {
    let context = egui::Context::default();
    let input = egui::RawInput {
        time: Some(time),
        screen_rect: Some(Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(900.0, 5.0 * ROW_HEIGHT + 16.0),
        )),
        ..Default::default()
    };
    let _ = context.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            show(ui, browser, view, ensure, 1);
        });
    });
}

#[test]
fn navigation_uses_logical_scroll_targets_and_preserves_wheel_offset() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for i in 0..10 {
        std::fs::create_dir(root.join(i.to_string())).unwrap();
    }
    let mut browser = Browser::new(Some(root.clone()));
    let mut view = BrowserView::default();
    browser.select(3);
    draw(&mut browser, &mut view, 0.0, true);
    assert_eq!(view.columns[&root].frame.cursor, Some(3.0 * ROW_HEIGHT));
    assert!(!view.active(0.0));
    browser.select(4);
    draw(&mut browser, &mut view, 1.0, true);
    assert_eq!(browser.selected_entry().unwrap().name, "4/");
    assert_eq!(view.columns[&root].frame.scroll, 0.0);
    browser.select(5);
    draw(&mut browser, &mut view, 1.05, true);
    assert_eq!(browser.current().unwrap().view.scroll, 2.0 * ROW_HEIGHT);
    let v = &view.columns[&root];
    assert_eq!(v.frame.cursor, Some(3.0 * ROW_HEIGHT));
    assert!(view.active(1.05));
    assert!(!v.roles.active());
    browser.refresh();
    draw(&mut browser, &mut view, 1.2, true);
    assert!(!view.active(1.2));
    browser.columns[0].view.scroll = 0.0;
    draw(&mut browser, &mut view, 1.3, false);
    draw(&mut browser, &mut view, 1.41, false);
    assert_eq!(view.columns[&root].frame.scroll, 0.0);
    assert!(!view.active(1.41));
    browser.select(6);
    draw(&mut browser, &mut view, 1.5, true);
    assert_eq!(browser.current().unwrap().view.scroll, 3.0 * ROW_HEIGHT);
    browser.navigate(root.join("6"));
    draw(&mut browser, &mut view, 1.7, true);
    assert!(view.columns[&root.join("6")].frame.cursor.is_none());
    browser.back();
    draw(&mut browser, &mut view, 2.0, true);
    assert_eq!(view.columns[&root].frame.scroll, 3.0 * ROW_HEIGHT);
}

#[test]
fn departures_overlap_and_reentry_reuses_only_matching_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let a = root.join("a");
    let b = root.join("b");
    let child = a.join("child");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir(&b).unwrap();
    let mut browser = Browser::new(Some(root.clone()));
    let mut view = BrowserView::default();
    browser.navigate(a.clone());
    browser.navigate(child.clone());
    draw(&mut browser, &mut view, 0.0, true);
    assert!(!view.columns.values().any(|v| v.roles.active()));
    browser.back();
    draw(&mut browser, &mut view, 1.0, true);
    assert!(!view.columns[&root].roles.active());
    browser.back();
    browser.navigate(b.clone());
    draw(&mut browser, &mut view, 1.025, true);
    assert_eq!(view.columns.len(), 4);
    assert_eq!(view.columns[&child].roles.current(), ColumnRole::Absent);
    assert_eq!(view.columns[&a].roles.current(), ColumnRole::Absent);
    assert_eq!(view.columns[&b].roles.weights(1.025).absent, 1.0);
    browser.back();
    browser.navigate(a.clone());
    draw(&mut browser, &mut view, 1.1, true);
    assert_eq!(view.columns[&a].roles.weights(1.1).absent, 0.5);
    assert_eq!(view.columns[&b].roles.current(), ColumnRole::Absent);
    draw(&mut browser, &mut view, 1.26, false);
    assert_eq!(view.columns.len(), 2);
    assert!(!view.active(1.26));
}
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
    assert!(view.columns.values().any(|v| v.roles.active()));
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
    assert!(view.camera.at(0.3) < 0.0);
    assert!(!view.columns.values().any(|v| v.roles.active()));
    browser.back();
    render(&mut browser, &mut view, 0.4, 350.0);
    assert_eq!(view.camera.target, 0.0);
    assert!(view.columns.values().any(|v| v.roles.active()));
    assert_eq!(browser.columns.len(), 1);
    render(&mut browser, &mut view, 0.56, 350.0);
    assert!(!view.columns.values().any(|v| v.roles.active()));
    assert_ne!(view.camera.at(0.56), 0.0);
    render(&mut browser, &mut view, 0.57, 120.0);
    assert!(!view.columns.values().any(|v| v.roles.active()));
    render(&mut browser, &mut view, 0.7, 900.0);
    assert_eq!(view.camera.at(0.7), 0.0);
    assert!(!view.columns.values().any(|v| v.roles.active()));
}

#[test]
fn camera_eases_and_reverses_from_its_present_position() {
    let mut camera = AnimatedPosition::new(0.0, COLUMN_SLIDE_DURATION);
    camera.retarget(-300.0, 1.0);
    assert_eq!(camera.at(1.0), 0.0);
    let position = camera.at(1.1);
    assert!((position + 262.5).abs() < 0.01);
    camera.retarget(0.0, 1.1);
    assert_eq!(camera.at(1.1), position);
    assert!(!camera.active(1.4));
    assert_eq!(camera.at(1.4), 0.0);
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

#[test]
fn translucent_cursor_and_label_share_the_active_destination_width() {
    let frame = ColumnFrame {
        rect: Rect::from_min_size(egui::Pos2::ZERO, vec2(680.0, 180.0)),
        depth: 0,
        scroll: 0.0,
        cursor: Some(26.0),
        first: 0,
        labels: vec!["First".into(), "Second".into()],
    };
    let ctx = egui::Context::default();
    let output = ctx.run(egui::RawInput::default(), |ctx| {
        paint_column(
            &ctx.layer_painter(egui::LayerId::background()),
            &frame,
            RoleWeights {
                active: 0.5,
                ancestor: 0.0,
                absent: 0.5,
            },
            egui::Vec2::ZERO,
            frame.rect,
        );
    });
    let mut fills = vec![];
    let mut labels = 0;
    for shape in output.shapes {
        match shape.shape {
            egui::Shape::Rect(r) => fills.push((r.rect, r.fill)),
            egui::Shape::Text(t) => {
                assert_eq!(t.fallback_color, Color32::from_white_alpha(128));
                assert_eq!(shape.clip_rect.width(), 680.0 - 2.0 * COLUMN_PADDING_X);
                labels += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        fills,
        [(frame.row_rect(26.0), Color32::from_white_alpha(22))]
    );
    assert_eq!(labels, 2);
}

#[test]
fn departure_and_reentry_keep_motion_and_rows_outside_the_original_slice() {
    let temp = tempfile::tempdir().unwrap();
    let child = temp.path().canonicalize().unwrap().join("child");
    std::fs::create_dir(&child).unwrap();
    for i in 0..30 {
        std::fs::write(child.join(format!("{i:02}.mp4")), b"").unwrap();
    }
    let mut browser = Browser::new(Some(temp.path().into()));
    browser.navigate(child.clone());
    let mut view = BrowserView::default();
    draw(&mut browser, &mut view, 0.0, true);
    browser.select(20);
    draw(&mut browser, &mut view, 1.0, true);
    browser.back();
    draw(&mut browser, &mut view, 1.025, true);
    let departing = &view.columns[&child];
    assert!(departing.frame.first > 5);
    assert!(departing.motion.active(1.025));
    let expected = (
        departing.motion.cursor.at(1.05),
        departing.motion.camera.at(1.05),
    );
    browser.navigate(child.clone());
    browser.select(12);
    draw(&mut browser, &mut view, 1.05, true);
    let returning = &view.columns[&child];
    assert_eq!(
        (
            returning.motion.cursor.at(1.05),
            returning.motion.camera.at(1.05)
        ),
        expected
    );
    assert_eq!(returning.motion.cursor.target, 12.0 * ROW_HEIGHT);
    assert_eq!(
        returning.motion.camera.target,
        12.0 * ROW_HEIGHT - ROW_HEIGHT
    );
    assert_eq!(browser.selected_entry().unwrap().name, "12.mp4");
}
