use super::*;
use slint::{LogicalPosition, LogicalSize, platform::WindowEvent};

// Pin the public contract independently from the Slint definitions. A deliberate
// scale change should update this table and docs/design/desktop.md together.
#[test]
fn design_scale_and_contrast() {
    i_slint_backend_testing::init_no_event_loop();
    let app = AppWindow::new().unwrap();
    let d = app.global::<Design>();
    assert_eq!(
        [
            d.get_unit(),
            d.get_gap(),
            d.get_inset(),
            d.get_space(),
            d.get_pad(),
            d.get_section()
        ],
        [4., 8., 12., 16., 24., 32.]
    );
    assert_eq!(
        [
            d.get_header(),
            d.get_window_button(),
            d.get_button(),
            d.get_footer(),
            d.get_window_glyph()
        ],
        [48., 48., 36., 40., 12.]
    );
    assert_eq!(
        [
            d.get_radius(),
            d.get_control_radius(),
            d.get_group_radius(),
            d.get_focus_width()
        ],
        [14., 7., 8., 2.]
    );
    assert_eq!(
        [
            d.get_ui().as_str(),
            d.get_latin().as_str(),
            d.get_mono().as_str()
        ],
        ["Microsoft YaHei UI", "Segoe UI", "Consolas"]
    );
    assert_eq!(
        [
            d.get_caption(),
            d.get_body(),
            d.get_nav(),
            d.get_heading(),
            d.get_suffix(),
            d.get_count_small(),
            d.get_brand(),
            d.get_title(),
            d.get_number_small(),
            d.get_number()
        ],
        [12., 14., 16., 18., 20., 22., 24., 26., 36., 48.]
    );
    assert_eq!(d.get_monitor_width(), 900.);
    assert_eq!([d.get_text_line(), d.get_heading_line()], [22., 28.]);
    assert_eq!(
        [d.get_regular(), d.get_semibold(), d.get_bold()],
        [400, 600, 700]
    );
    for theme in [1, 2] {
        d.set_appearance(theme);
        for fg in [
            d.get_ink(),
            d.get_secondary(),
            d.get_muted(),
            d.get_link(),
            d.get_notice(),
        ] {
            check_contrast(fg, d.get_paper(), 4.5);
        }
        for fg in [d.get_cpu(), d.get_gpu(), d.get_load(), d.get_outline()] {
            check_contrast(fg, d.get_paper(), 3.);
        }
        for bg in [d.get_cool(), d.get_pearl(), d.get_warm()] {
            check_contrast(d.get_ink(), bg, 4.5);
            check_contrast(d.get_secondary(), bg, 4.5);
            check_contrast(d.get_cpu(), bg, 3.);
        }
        check_contrast(d.get_on_close(), d.get_close_hover(), 3.);
        assert!(
            d.get_hover().alpha() < d.get_chosen().alpha()
                && d.get_chosen().alpha() < d.get_pressed().alpha()
        );
    }
}

fn check_contrast(fg: slint::Color, bg: slint::Color, min: f64) {
    fn luminance(c: slint::Color) -> f64 {
        assert_eq!(c.alpha(), 255, "contrast requires opaque colors");
        let linear = |v: u8| {
            let s = f64::from(v) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.red()) + 0.7152 * linear(c.green()) + 0.0722 * linear(c.blue())
    }
    let (a, b) = (luminance(fg), luminance(bg));
    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
    assert!(
        ratio >= min,
        "{fg:?} on {bg:?} = {ratio:.2}, expected >= {min}"
    );
}

#[test]
fn pages_use_shared_styles() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("slint")
            || path.ends_with("system.slint")
        {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for (n, line) in source.lines().enumerate() {
            let line = line.split("//").next().unwrap();
            let location = format!("{}:{}", path.display(), n + 1);
            assert!(!line.contains('#'), "Use a Design color at {location}");
            for decl in line.split([';', '{']) {
                let Some((key, value)) = decl.split_once(':') else {
                    continue;
                };
                if matches!(
                    key.trim(),
                    "font-size"
                        | "font-weight"
                        | "font-family"
                        | "default-font-size"
                        | "default-font-family"
                        | "size"
                ) {
                    assert!(
                        value.contains("Design.") && !value.contains("px") && !value.contains('"'),
                        "Use Design typography at {location}"
                    );
                }
            }
        }
    }
}

fn render_preview() -> AppWindow {
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let app = AppWindow::new().unwrap();
    app.set_integrated(true);
    let s = app.global::<Session>();
    s.set_paused(true);
    s.set_tray_ready(true);
    bind(&app);
    events::bind(&app);
    app.show().unwrap();
    app
}

fn resize(window: &slint::Window, width: f32, height: f32, scale: f32) {
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    // TestingWindow::set_size assumes 1x. Size the backing buffer first.
    let size = LogicalSize::new(width, height);
    window.set_size(size.to_physical(scale));
    window.dispatch_event(WindowEvent::Resized { size });
}

// Explicit opt-in only. Regular checks never rewrite reference images.
#[test]
#[ignore = "writes the desktop design previews to .artifacts/ui"]
fn export_design_previews() {
    let app = render_preview();
    let window = app.window();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.artifacts/ui");
    std::fs::create_dir_all(&dir).unwrap();
    let save = |name: &str| {
        let img = window.take_snapshot().unwrap();
        let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
        let mut encoder =
            png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(img.as_bytes()).unwrap();
        writer.finish().unwrap();
    };
    resize(window, 1080., 720., 1.5);
    for (theme, label) in [(1, "light"), (2, "dark")] {
        app.global::<Design>().set_appearance(theme);
        for (i, page) in ["home", "stability", "tuning", "demo-scheduling", "settings"]
            .iter()
            .enumerate()
        {
            app.global::<Session>().set_page(i as i32);
            save(&format!("{label}-{page}"));
            if i == 1 {
                app.global::<Session>().set_by_core(true);
                save(&format!("{label}-distribution"));
                app.global::<Session>().set_by_core(false);
            }
        }
        app.global::<Session>().set_page(0);
        window.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(1056., 24.),
        });
        save(&format!("{label}-close-hover"));
        window.dispatch_event(WindowEvent::PointerExited);
    }
    resize(window, 800., 600., 1.5);
    save("medium-home");
    resize(window, 640., 480., 1.5);
    save("compact-home");
    // Synthetic readings only. Never bind the native log or hardware providers here.
    let s = app.global::<Session>();
    s.set_page(1);
    s.set_open_record(true);
    s.set_show_raw(true);
    resize(window, 640., 712., 1.);
    save("compact-association");
    s.set_open_record(false);
    s.set_show_raw(false);
    s.set_page(0);
    resize(window, 640., 480., 1.5);
    s.set_mode(1);
    s.set_listener("监听中".into());
    s.set_counts(telemetry::model(vec!["0".into(); 8]));
    s.set_recent(Default::default());
    s.set_zone_is_cpu(true);
    s.set_zone_temperature("62".into());
    s.set_cpu_power("38.4".into());
    s.set_gpu_name("NVIDIA GeForce RTX Laptop GPU".into());
    s.set_gpu_enabled(true);
    s.set_gpu_temperature("58".into());
    s.set_gpu_power("127.6".into());
    s.set_gpu_status("只读  ·  每秒更新".into());
    s.set_processor_summary("8 P 核  ·  16 E 核  ·  32 个逻辑处理器".into());
    s.set_processor_info(telemetry::model(
        (0..32)
            .map(|i| {
                let efficient = i >= 16;
                let detail = if efficient {
                    format!(
                        "E 核  ·  组 0  ·  核心索引 {i}  ·  无同核线程  ·  x2APIC {}",
                        i + 32
                    )
                } else {
                    format!(
                        "P 核  ·  组 0  ·  核心索引 {}  ·  同核 CPU {}  ·  x2APIC {}",
                        i / 2,
                        i ^ 1,
                        i + 8
                    )
                };
                ProcessorInfo {
                    efficient,
                    detail: detail.into(),
                }
            })
            .collect(),
    ));
    s.set_thread_loads(telemetry::model(vec![
        22, 6, 48, 31, 73, 15, 10, 32, 54, 10, 15, 12, 40, 25, 6, 41, 14, 19, 32, 3, 11, 0, 23, 31,
        8, 12, 37, 15, 21, 6, 10, 18,
    ]));
    save("compact-gpu");
    resize(window, 1080., 720., 1.);
    for (theme, label) in [(1, "light"), (2, "dark")] {
        app.global::<Design>().set_appearance(theme);
        s.set_fan_status("".into());
        save(&format!("{label}-gpu"));
        s.set_fan_enabled(true);
        s.set_cpu_rpm("2380".into());
        s.set_gpu_rpm("2250".into());
        s.set_fan_status("每 5 秒采样".into());
        s.set_focused_cpu(4);
        save(&format!("{label}-fan"));
        s.set_focused_cpu(-1);
        s.set_fan_enabled(false);
    }
    s.set_fan_enabled(true);
    resize(window, 640., 480., 1.5);
    save("compact-fan");
    s.set_focused_cpu(25);
    resize(window, 640., 960., 1.);
    save("compact-load");
    s.set_page(3);
    s.set_fan_enabled(false);
    s.set_core_options(telemetry::model(
        (0..24)
            .map(|i| {
                if i < 8 {
                    format!("P  {} / {}", 2 * i, 2 * i + 1).into()
                } else {
                    format!("E  {}", i + 8).into()
                }
            })
            .collect(),
    ));
    s.set_avoid_index(1);
    s.set_avoid_detail("避开 CPU 2、3  ·  CoreIndex 1  ·  APIC 8 / 9  ·  最多可用 30 / 32".into());
    s.set_launch_path("C:\\Windows\\System32\\cmd.exe".into());
    s.set_schedule_status("仅按本次选择启动，不保存规则".into());
    resize(window, 640., 760., 1.);
    save("compact-scheduling");
    resize(window, 1080., 720., 1.);
    for (theme, label) in [(1, "light"), (2, "dark")] {
        app.global::<Design>().set_appearance(theme);
        save(&format!("{label}-scheduling"));
        s.set_page(2);
        s.set_power_ec(0);
        s.set_power_ready(true);
        s.set_power_plan("节能".into());
        s.set_power_supply("外接电源".into());
        s.set_power_preference("节能".into());
        s.set_power_note("14:30:00 · 已读取  ·  EC 与 Windows 计划一致".into());
        s.set_power_draft(1);
        save(&format!("{label}-performance"));
        s.set_power_draft(2);
        s.set_power_confirm(true);
        resize(window, 640., 680., 1.25);
        save(&format!("compact-{label}-performance"));
        resize(window, 1080., 720., 1.);
        s.set_power_confirm(false);
        s.set_editing(true);
        crate::cooling::bind(&app, |_, _, _| {});
        s.invoke_cooling_open(0);
        s.invoke_cooling_strategy(1);
        save(&format!("{label}-maximum"));
        s.set_fan_confirm(true);
        resize(window, 640., 720., 1.);
        save(&format!("compact-{label}-maximum"));
        resize(window, 1080., 720., 1.);
        s.set_fan_confirm(false);
        s.invoke_cooling_open(1);
        s.invoke_cooling_strategy(2);
        save(&format!("{label}-cooling"));
        resize(window, 640., 960., 1.);
        save(&format!("compact-{label}-cooling"));
        resize(window, 1080., 720., 1.);
        s.set_editing(false);
        s.set_page(3);
        s.set_rules_view(true);
        s.set_rules_enabled(true);
        s.set_app_rules(telemetry::model(
            ["python.exe", "MSBuild.exe", "cl.exe"]
                .iter()
                .enumerate()
                .map(|(i, name)| AppRule {
                    name: (*name).into(),
                    path: format!("C:\\Development\\Tools\\{name}").into(),
                    enabled: i != 2,
                    count: i32::from(i == 0),
                })
                .collect(),
        ));
        s.set_rule_status("监测中  ·  受限 1  ·  本次应用 3  ·  跳过 0  ·  外部改动 0".into());
        s.set_rule_counts("监测以来  ·  目标核 1  ·  其他 APIC 0".into());
        save(&format!("{label}-rules"));
        resize(window, 640., 660., 1.25);
        save(&format!("compact-{label}-rules"));
        resize(window, 1080., 720., 1.);
        s.set_rules_view(false);
    }
    app.hide().unwrap();
}

#[test]
fn live_readings_stay_in_separate_columns_above_whea() {
    let app = render_preview();
    let s = app.global::<Session>();
    s.set_mode(1);
    s.set_gpu_enabled(true);
    let window = app.window();
    for (width, scale) in [
        (640., 1.5),
        (800., 1.25),
        (925., 1.),
        (926., 1.),
        (1080., 1.),
    ] {
        resize(window, width, 600., scale);
        let start = if width < 800. { 33. } else { 37. };
        let column = (width - 2. * start) * if width < 926. { 1. } else { 0.64 } / 4.;
        for theme in [1, 2] {
            app.global::<Design>().set_appearance(theme);
            s.set_zone_temperature("—".into());
            s.set_cpu_power("—".into());
            s.set_gpu_temperature("—".into());
            s.set_gpu_power("—".into());
            s.set_fan_enabled(true);
            s.set_cpu_rpm("—".into());
            s.set_gpu_rpm("—".into());
            for index in 0..6 {
                let before = window.take_snapshot().unwrap();
                match index {
                    0 => s.set_zone_temperature("105".into()),
                    1 => s.set_cpu_power("156.7".into()),
                    2 => s.set_gpu_temperature("65".into()),
                    3 => s.set_gpu_power("127.6".into()),
                    4 => s.set_cpu_rpm("15000".into()),
                    _ => s.set_gpu_rpm("15000".into()),
                }
                let after = window.take_snapshot().unwrap();
                let mut changed = false;
                let w = before.width() as usize;
                let left = start + (index % 4) as f32 * column;
                for (i, (old, new)) in before.as_slice().iter().zip(after.as_slice()).enumerate() {
                    if old != new {
                        let y = (i / w) as f32 / scale;
                        let x = (i % w) as f32 / scale;
                        let row = if index < 4 {
                            92.0..150.0
                        } else if width < 926. {
                            277.0..320.0
                        } else {
                            197.0..240.0
                        };
                        assert!(row.contains(&y), "metric {index} moved to {y}");
                        assert!(
                            (left - 1.0..left + column).contains(&x),
                            "metric {index} at {x} in {width}"
                        );
                        changed = true;
                    }
                }
                assert!(changed);
            }
        }
    }
    app.hide().unwrap();
}

#[test]
fn a_load_update_only_changes_the_corresponding_bar() {
    let app = render_preview();
    let s = app.global::<Session>();
    s.set_mode(1);
    let window = app.window();
    for (width, scale, n, index) in [
        (640., 1.5, 18, 17),
        (925., 1., 32, 31),
        (926., 1.25, 32, 4),
        (1080., 1., 64, 63),
    ] {
        resize(window, width, 720., scale);
        let start = if width < 800. { 33. } else { 37. };
        let columns = if width < 926. { 16 } else { 32 };
        let cell = (width - 2. * start) / columns as f32;
        let left = start + cell * (index % columns) as f32;
        let top = if width < 926. { 369. } else { 289. } + 112. * (index / columns) as f32;
        s.set_processor_info(telemetry::model(vec![ProcessorInfo::default(); n]));
        for theme in [1, 2] {
            app.global::<Design>().set_appearance(theme);
            let mut loads = vec![0; n];
            s.set_thread_loads(telemetry::model(loads.clone()));
            let mut before = window.take_snapshot().unwrap();
            for value in [100, -1, 0] {
                loads[index] = value;
                s.set_thread_loads(telemetry::model(loads.clone()));
                let after = window.take_snapshot().unwrap();
                let w = before.width() as usize;
                let mut changed = false;
                for (i, (a, b)) in before.as_slice().iter().zip(after.as_slice()).enumerate() {
                    if a != b {
                        let x = (i % w) as f32 / scale;
                        let y = (i / w) as f32 / scale;
                        assert!(
                            (left - 1.0..left + cell + 1.).contains(&x)
                                && (top - 1.0..top + 86.).contains(&y),
                            "CPU {index} changed ({x}, {y}) outside its bar at width {width}"
                        );
                        changed = true;
                    }
                }
                assert!(changed, "missing CPU {index} at {width}");
                before = after;
            }
        }
    }
    app.hide().unwrap();
}

#[test]
fn manual_curve_reaches_both_outer_points() {
    let app = render_preview();
    let s = app.global::<Session>();
    s.set_page(2);
    s.set_editing(true);
    s.invoke_cooling_open(1);
    s.invoke_cooling_strategy(2);
    let window = app.window();
    for (width, height, left, right, top) in [
        (640., 960., 81., 599., 705.),
        (1080., 720., 652., 1035., 361.),
    ] {
        resize(window, width, height, 1.);
        let frame = window.take_snapshot().unwrap();
        // Check the line just inside each endpoint, beyond the marker radius.
        for (x, y) in [(left + 10., top + 69.), (right - 10., top + 2.)] {
            let blue = (y as usize - 2..=y as usize + 2).any(|row| {
                let p = frame.as_slice()[row * frame.width() as usize + x as usize];
                p.b.saturating_sub(p.r) > 60
            });
            assert!(blue, "curve missed ({x}, {y}) at {width}");
        }
    }
}

#[test]
fn caption_pixels_touch_edges() {
    let app = render_preview();
    let window = app.window();
    for (width, scale) in [
        (640., 1.),
        (800., 1.25),
        (920., 1.),
        (1080., 1.5),
        (1080., 2.),
    ] {
        resize(window, width, 480., scale);
        let px = |n: f32| (n * scale).round() as usize;
        let (w, h) = (px(width), px(48.));
        let point = |x, y| {
            window.dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(x, y),
            })
        };
        for theme in [1, 2] {
            app.global::<Design>().set_appearance(theme);
            point(80., 24.);
            let base = window.take_snapshot().unwrap();
            assert_eq!(base.width() as usize, w);
            // Measure visible ink, independent of platform text hinting.
            let centered = |from: f32, to: f32, what: &str| {
                let (mut top, mut bottom) = (h, 0);
                for y in 0..h {
                    for x in px(from)..px(to) {
                        let p = base.as_slice()[y * w + x];
                        if (theme == 1 && p.g < 140) || (theme == 2 && p.g > 140) {
                            top = top.min(y);
                            bottom = bottom.max(y + 1);
                        }
                    }
                }
                assert!(bottom > top, "missing {what} at {width} x {scale}");
                assert!(
                    (top + bottom).abs_diff(h) <= px(3.),
                    "{what} offset at {width} x {scale}, rows {top}..{bottom}"
                );
            };
            centered(24., 48., "logo");
            if width >= 920. {
                centered(width - 254., width - 242., "status");
            }
            let center = width / 2. - if width < 800. { 40. } else { 0. };
            let tab = 96_f32.min((width - if width >= 920. { 536. } else { 280. }) / 5.);
            centered(
                center - 2. * tab - 24.,
                center - 2. * tab + 24.,
                "active tab",
            );
            let margin = px(if width < 800. { 8. } else { 12. });
            let paper = if theme == 1 {
                [255, 255, 255]
            } else {
                [24, 24, 23]
            };
            let inside = base.as_slice()[(h + px(20.)) * w + margin + px(3.)];
            assert_eq!([inside.r, inside.g, inside.b], paper);
            let outside = base.as_slice()[(h + px(20.)) * w + margin - px(2.)];
            assert_ne!([outside.r, outside.g, outside.b], paper);
            for button in 0..3 {
                let left = w - (3 - button) * h;
                let start = width - 144. + button as f32 * 48.;
                centered(start + 8., start + 40., "caption glyph");
                point(width - 120. + button as f32 * 48., 24.);
                let hot = window.take_snapshot().unwrap();
                // Measure the bounding box of changed pixels. The glyph itself can
                // stay unchanged, so don't require a uniform fill inside the square.
                let mut bounds = (w, h, 0, 0);
                for y in 0..h + px(4.) {
                    for x in w - 3 * h - px(4.)..w {
                        let i = y * w + x;
                        if hot.as_slice()[i] != base.as_slice()[i] {
                            bounds = (
                                bounds.0.min(x),
                                bounds.1.min(y),
                                bounds.2.max(x + 1),
                                bounds.3.max(y + 1),
                            );
                        }
                    }
                }
                assert_eq!(
                    bounds,
                    (left, 0, left + h, h),
                    "theme={theme}, scale={scale}, button={button}"
                );
                if button == 2 {
                    for idx in [left + h / 2, w - 1, (h - 1) * w + left] {
                        let p = hot.as_slice()[idx];
                        assert_eq!([p.r, p.g, p.b], [232, 17, 35]);
                    }
                }
            }
        }
    }
    app.hide().unwrap();
}
