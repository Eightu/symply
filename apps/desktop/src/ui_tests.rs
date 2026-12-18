use super::*;
use slint::{
    LogicalPosition, LogicalSize, Model,
    platform::{PointerEventButton, WindowEvent},
};

#[test]
fn desktop_flow() {
    i_slint_backend_testing::init_no_event_loop();
    let app = AppWindow::new().unwrap();
    let s = app.global::<Session>();
    s.set_paused(true);
    bind(&app);
    events::bind(&app);
    app.set_integrated(true);
    s.set_tray_ready(true);
    app.show().unwrap();
    app.window().set_size(LogicalSize::new(1080., 720.));
    let click = |x: f32, y: f32| {
        let window = app.window();
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    assert_eq!(app.invoke_caption_hit(220., 28.), 1);
    assert_eq!(app.invoke_caption_hit(490., 28.), 0);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let seen = actions.clone();
    app.on_caption_action(move |button| seen.borrow_mut().push(button));
    for (i, x) in [960., 1008., 1056.].into_iter().enumerate() {
        for y in [0., 5., 24., 47.] {
            assert_eq!(app.invoke_caption_hit(x, y), if i == 1 { 2 } else { 0 });
        }
        for y in [1., 46.] {
            click(x, y);
        }
        assert_eq!(app.invoke_caption_hit(x, 48.), 0);
    }
    assert_eq!(actions.borrow().as_slice(), &[0, 0, 1, 1, 2, 2]);
    for (x, hit) in [
        (935., 1),
        (936., 0),
        (983., 0),
        (984., 2),
        (1031., 2),
        (1032., 0),
    ] {
        assert_eq!(app.invoke_caption_hit(x, 24.), hit);
    }
    assert_eq!(app.invoke_caption_hit(220., 60.), 0);
    click(682., 120.);
    assert_eq!(s.get_metric(), 2);
    click(170., 620.);
    assert_eq!(s.get_selected_core(), 4);
    click(490., 28.);
    assert_eq!(s.get_page(), 1);
    click(208., 306.);
    assert_eq!(s.get_event_index(), 1);
    click(989., 96.);
    assert!(s.get_report().contains("2 条记录"));
    click(72., 630.);
    assert!(s.get_report().is_empty());
    click(591., 28.);
    assert_eq!(s.get_page(), 2);
    click(235., 243.);
    assert_eq!(s.get_draft(), 0);
    assert_eq!(s.get_applied(), 1);
    click(691., 28.);
    assert_eq!(s.get_page(), 3);
    click(868., 200.);
    assert_eq!(app.global::<Design>().get_appearance(), 2);
    click(866., 252.);
    assert!(!s.get_to_tray());
    click(756., 252.);
    assert!(s.get_to_tray());
    assert!(s.get_paused());
    click(591., 28.);
    click(982., 636.);
    assert!(s.get_confirm_apply());
    click(982., 636.);
    assert_eq!(s.get_applied(), 0);
    click(984., 96.);
    assert_eq!(s.get_draft(), 1);
    assert_eq!(s.get_applied(), 0);
    click(233., 475.);
    assert!(s.get_editing());
    let before = s.get_curve().row_data(0).unwrap();
    click(548., 249.);
    assert_eq!(s.get_curve().row_data(0), Some(before + 1));
    click(251., 249.);
    let adjusted = s.get_curve().row_data(0).unwrap();
    assert!(adjusted > before + 1 && adjusted <= s.get_curve().row_data(1).unwrap());
    click(400., 28.);
    click(1036., 700.);
    assert!(!s.get_paused());
    click(1036., 700.);
    assert!(s.get_paused());
    app.window().set_size(LogicalSize::new(640., 480.));
    assert_eq!(app.invoke_caption_hit(571., 28.), 2);
    click(235., 28.);
    assert_eq!(s.get_page(), 1);
    click(220., 300.);
    assert!(s.get_open_record());
    s.invoke_filter(0, 2, 0);
    assert_eq!(s.get_events().row_count(), 0);
    assert!(!s.get_open_record());

    // Synthetic unavailable state. A CPU retry must not start the GPU or WHEA.
    s.set_mode(1);
    s.set_page(0);
    s.set_cpu_failed(true);
    s.set_zone_failed(true);
    let retries = Rc::new(std::cell::Cell::new(0));
    let count = retries.clone();
    s.on_cpu_sync(move || count.set(count.get() + 1));
    s.on_gpu_sync(|| panic!("unexpected GPU restart"));
    s.on_reload(|_| panic!("unexpected log reload"));
    for (width, power_x, expected) in [(640., 285., 2), (1080., 305., 4)] {
        app.window().set_size(LogicalSize::new(width, 600.));
        click(149., 127.);
        click(power_x, 127.);
        assert_eq!(retries.get(), expected);
    }
    s.set_zone_failed(false);
    s.set_zone_temperature("63".into());
    s.set_cpu_failed(false);
    s.set_cpu_power("24.5".into());
    click(149., 127.);
    click(305., 127.);
    assert_eq!(retries.get(), 4);
    app.hide().unwrap();
}

#[test]
fn old_preferences_default_to_tray() {
    assert_eq!(parse_preferences("dark 1\n"), (2, 1, true));
    assert_eq!(parse_preferences("light 2 exit"), (1, 2, false));
    assert_eq!(parse_preferences("system 1 tray"), (0, 1, true));
}
