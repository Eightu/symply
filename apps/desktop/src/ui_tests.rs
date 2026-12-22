use super::*;
use slint::{
    LogicalPosition, LogicalSize, Model,
    platform::{PointerEventButton, WindowEvent},
};

#[test]
fn performance_requires_two_distinct_clicks_at_both_widths() {
    i_slint_backend_testing::init_no_event_loop();
    let app = AppWindow::new().unwrap();
    let s = app.global::<Session>();
    s.set_mode(1);
    s.set_page(2);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let captured = actions.clone();
    s.on_power_request(move |i| captured.borrow_mut().push(i));
    app.show().unwrap();
    let window = app.window();
    let click = |x: f32, y: f32| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    for width in [640., 1080.] {
        window.set_size(LogicalSize::new(width, 720.));
        cooling::bind(&app, |_, _, _| panic!("unexpected demo change"));
        s.set_page(3);
        s.set_power_ready(false);
        s.set_power_confirm(false);
        s.set_power_draft(-1);
        actions.borrow_mut().clear();
        click(width / 2., 24.);
        assert!(s.get_power_view());
        click(width - 205., 84.);
        assert_eq!(*actions.borrow(), [-1]);
        click(width / 2., 210.);
        assert_eq!(s.get_power_draft(), -1);
        s.set_power_ready(true);
        s.set_power_ec(0);
        click(width / 2., 210.);
        assert_eq!(s.get_power_draft(), 1);
        click(width - 110., 558.);
        assert!(s.get_power_confirm());
        click(width - 110., 558.);
        assert_eq!(*actions.borrow(), [-1]);
        click(width - 110., 210.);
        assert_eq!(s.get_power_draft(), 2);
        click(width - 110., 558.);
        click(width - 260., 558.);
        assert_eq!(*actions.borrow(), [-1, 2]);
        // Editing another plan has no path to a power request or process launch.
        click(width - 92., 84.);
        assert!(s.get_editing());
        assert_eq!(s.get_cooling_mode(), 2);
        click(width / 2., 162.);
        assert_eq!(s.get_cooling_mode(), 1);
        click(if width > 900. { 295. } else { 180. }, 238.);
        assert_eq!(s.get_cooling_kind(), 1);
        assert_eq!(s.get_cooling_targets().row_data(1), Some(100));
        let starts = Rc::new(std::cell::Cell::new(0));
        let callbacks = starts.clone();
        s.on_fan_start(move || callbacks.set(callbacks.get() + 1));
        click(width - 93., 505.);
        assert!(s.get_fan_confirm());
        click(width - 93., 505.);
        assert!(!s.get_fan_confirm());
        assert_eq!(starts.get(), 0);
        click(width - 93., 505.);
        click(if width > 900. { 660. } else { 423. }, 505.);
        assert_eq!(starts.get(), 1);
        s.set_fan_confirm(false);
        s.set_fan_session(true);
        let stops = Rc::new(std::cell::Cell::new(0));
        let callbacks = stops.clone();
        s.on_fan_auto(move || callbacks.set(callbacks.get() + 1));
        click(width - 84., 700.);
        assert_eq!(stops.get(), 1);
        s.set_fan_session(false);
        click(width - 93., 505.);
        click(width / 2. + 90., 24.);
        assert!(!s.get_fan_confirm());
        assert_eq!(s.get_page(), 3);
        click(width / 2., 24.);
        assert!(s.get_editing());
        s.invoke_cooling_save();
        assert!(!s.get_cooling_dirty());
        assert_eq!(s.get_cooling_summary().row_data(1), Some(1));
        assert_eq!(s.get_cooling_summary().row_data(2), Some(0));
        assert_eq!(*actions.borrow(), [-1, 2]);
        click(width - 92., 84.);
        assert!(!s.get_editing());
        click(110., 300.);
        assert_eq!(s.get_cooling_mode(), 0);
        assert!(s.get_editing());
        click(width - 92., 84.);
    }
    app.hide().unwrap();
}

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
    assert_eq!(app.invoke_caption_hit(444., 28.), 0);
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
    click(444., 28.);
    assert_eq!(s.get_page(), 1);
    click(208., 306.);
    assert_eq!(s.get_event_index(), 1);
    click(530., 646.);
    assert!(s.get_by_core());
    click(208., 268.);
    assert_eq!(s.get_event_index(), 0);
    assert!(!s.get_by_core());
    assert_eq!(s.get_events().row_data(0).unwrap().cpu.as_str(), "2");
    click(989., 96.);
    assert!(s.get_report().contains("2 条记录"));
    click(72., 630.);
    assert!(s.get_report().is_empty());
    click(540., 28.);
    assert_eq!(s.get_page(), 2);
    click(235., 243.);
    assert_eq!(s.get_draft(), 0);
    assert_eq!(s.get_applied(), 1);
    click(732., 28.);
    assert_eq!(s.get_page(), 4);
    click(868., 200.);
    assert_eq!(app.global::<Design>().get_appearance(), 2);
    click(866., 252.);
    assert!(!s.get_to_tray());
    click(756., 252.);
    assert!(s.get_to_tray());
    assert!(s.get_paused());
    click(540., 28.);
    click(982., 636.);
    assert!(s.get_confirm_apply());
    click(982., 636.);
    assert_eq!(s.get_applied(), 0);
    click(984., 96.);
    assert_eq!(s.get_draft(), 1);
    assert_eq!(s.get_applied(), 0);
    click(233., 475.);
    assert!(s.get_editing());
    click(453., 238.);
    assert_eq!(s.get_cooling_kind(), 2);
    let before = s.get_curve().row_data(0).unwrap();
    click(540., 335.);
    assert_eq!(s.get_curve().row_data(0), Some(before + 1));
    click(245., 335.);
    let adjusted = s.get_curve().row_data(0).unwrap();
    assert!(adjusted > before + 1 && adjusted <= s.get_curve().row_data(1).unwrap());
    click(348., 28.);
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
    click(78., 212.);
    assert!(!s.get_open_record());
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

    // Exercise both hit targets without ever binding the firmware provider.
    assert!(!s.get_fan_enabled());
    let weak = app.as_weak();
    s.on_fan_toggle(move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        s.set_fan_enabled(!s.get_fan_enabled());
    });
    for (width, y) in [(1080., 201.), (640., 281.)] {
        app.window().set_size(LogicalSize::new(width, 480.));
        click(width - 81., y);
        assert!(s.get_fan_enabled(), "width={width}");
        click(width - 81., y);
        assert!(!s.get_fan_enabled());
    }
    app.hide().unwrap();
}

#[test]
fn live_load_hit_targets_follow_the_model() {
    i_slint_backend_testing::init_no_event_loop();
    let app = AppWindow::new().unwrap();
    let s = app.global::<Session>();
    s.set_mode(1);
    app.show().unwrap();
    let w = app.window();
    for (width, n, index, x, y) in [
        (1080., 32, 4, 178., 336.),
        (1080., 12, 11, 1001., 336.),
        (640., 32, 25, 374., 529.),
        (640., 18, 17, 87., 529.),
        (1080., 64, 63, 1027., 440.),
    ] {
        w.set_size(LogicalSize::new(width, 720.));
        s.set_processor_info(telemetry::model(vec![ProcessorInfo::default(); n]));
        s.set_thread_loads(telemetry::model(vec![-1; n]));
        let click = || {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            w.dispatch_event(WindowEvent::PointerMoved { position });
            w.dispatch_event(WindowEvent::PointerPressed { position, button });
            w.dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        click();
        assert_eq!(s.get_focused_cpu(), index, "width={width}, count={n}");
        s.set_thread_loads(telemetry::model(vec![0; n]));
        assert_eq!(s.get_focused_cpu(), index);
        click();
        assert_eq!(s.get_focused_cpu(), -1);
    }
    app.hide().unwrap();
}

#[test]
fn old_preferences_default_to_tray() {
    assert_eq!(parse_preferences("dark 1\n"), (2, 1, true));
    assert_eq!(parse_preferences("light 2 exit"), (1, 2, false));
    assert_eq!(parse_preferences("system 1 tray"), (0, 1, true));
}
