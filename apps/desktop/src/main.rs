#![windows_subsystem = "windows"]
use slint::{ComponentHandle, Timer, TimerMode};
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Session, Reading, Record, Design } from "../ui/app.slint";
}

#[cfg(windows)]
mod desktop;
mod events;
mod simulation;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod visual_tests;
use simulation::{Demo, Profile};

fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Symply"))
}
fn preferences() -> (i32, i32, bool) {
    let Some(text) =
        data_dir().and_then(|base| std::fs::read_to_string(base.join("display.txt")).ok())
    else {
        return (0, 1, true);
    };
    parse_preferences(&text)
}
fn parse_preferences(text: &str) -> (i32, i32, bool) {
    let mut parts = text.split_whitespace();
    let theme = match parts.next() {
        Some("light") => 1,
        Some("dark") => 2,
        _ => 0,
    };
    (
        theme,
        if parts.next() == Some("2") { 2 } else { 1 },
        parts.next() != Some("exit"),
    )
}
fn save_preferences(theme: i32, seconds: i32, tray: bool) -> std::io::Result<()> {
    let dir = data_dir().ok_or_else(|| std::io::Error::other("missing app data directory"))?;
    std::fs::create_dir_all(&dir)?;
    let name = ["system", "light", "dark"][theme as usize];
    let close = if tray { "tray" } else { "exit" };
    std::fs::write(
        dir.join("display.txt"),
        format!("{name} {seconds} {close}\n"),
    )
}

fn bind(app: &AppWindow) -> Rc<Timer> {
    let s = app.global::<Session>();
    let demo = Rc::new(RefCell::new(Demo::default()));
    demo.borrow().sync_profile(&s);
    demo.borrow().render(&s);

    let timer = Rc::new(Timer::default());
    let w = app.as_weak();
    let state = demo.clone();
    timer.start(
        TimerMode::Repeated,
        Duration::from_secs(s.get_interval() as u64),
        move || {
            let Some(app) = w.upgrade() else { return };
            let s = app.global::<Session>();
            let mut d = state.borrow_mut();
            d.advance(s.get_interval() as u64);
            if s.get_page() == 0 {
                d.render(&s);
            }
        },
    );
    if s.get_paused() {
        timer.stop();
    }
    let w = app.as_weak();
    let t = timer.clone();
    s.on_toggle_pause(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        s.set_paused(!s.get_paused());
        if s.get_paused() {
            t.stop()
        } else {
            t.restart()
        }
    });
    let w = app.as_weak();
    s.on_close_mode(move |tray| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        s.set_to_tray(tray);
        let theme = app.global::<Design>().get_appearance();
        s.set_message(
            if cfg!(test) || save_preferences(theme, s.get_interval(), tray).is_ok() {
                "窗口偏好已保存"
            } else {
                "当前窗口已更新，未能保存偏好"
            }
            .into(),
        );
    });
    let w = app.as_weak();
    let refresh = timer.clone();
    s.on_preference(move |theme, interval| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        app.global::<Design>().set_appearance(theme);
        if interval != s.get_interval() {
            s.set_interval(interval);
            refresh.set_interval(Duration::from_secs(interval as u64));
            if s.get_paused() {
                refresh.stop();
            }
        }
        s.set_message(
            if cfg!(test) || save_preferences(theme, interval, s.get_to_tray()).is_ok() {
                "显示偏好已保存"
            } else {
                "当前窗口已更新，未能保存偏好"
            }
            .into(),
        );
    });
    let w = app.as_weak();
    let state = demo.clone();
    s.on_chart(move |metric| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        s.set_metric(metric);
        s.set_inspecting(-1);
        state.borrow().render(&s);
    });
    let w = app.as_weak();
    let edit = move |op: fn(&mut Demo, usize, i32), i: usize, value: i32| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let mut d = demo.borrow_mut();
        op(&mut d, i, value);
        d.sync_profile(&s);
        s.set_message("".into());
        if !s.get_changed_profile() {
            d.render(&s);
        }
    };
    let preset = edit.clone();
    s.on_preset(move |mode| preset(|d, m, _| d.draft = Profile::new(m), mode as usize, 0));
    let adjust = edit.clone();
    s.on_adjust(move |i, step| adjust(|d, i, n| d.draft.adjust(i, n), i as usize, step));
    let discard = edit.clone();
    s.on_discard(move || discard(|d, _, _| d.draft = d.current, 0, 0));
    let restore = edit.clone();
    s.on_restore(move || restore(|d, _, _| d.draft = d.previous.unwrap_or(d.current), 0, 0));
    let w = app.as_weak();
    s.on_apply_profile(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_changed_profile() && s.get_confirm_apply() {
            edit(|d, _, _| d.apply(), 0, 0);
            s.set_message("已应用到模拟设备".into());
        }
    });
    timer
}

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    let Some(_instance) = desktop::Instance::claim()? else {
        return Ok(());
    };
    let app = AppWindow::new()?;
    #[cfg(windows)]
    app.set_integrated(true);
    let session = app.global::<Session>();
    let (mut theme, interval, tray) = preferences();
    session.set_to_tray(tray);
    session.set_interval(interval);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--light" => theme = 1,
            "--dark" => theme = 2,
            "--system" => theme = 0,
            "--paused" => session.set_paused(true),
            "--stability" => session.set_page(1),
            "--tuning" => session.set_page(2),
            "--settings" => session.set_page(3),
            _ => (),
        }
    }
    app.global::<Design>().set_appearance(theme);
    let _refresh = bind(&app);
    events::bind(&app);
    #[cfg(windows)]
    return desktop::run(&app, _refresh);
    #[cfg(not(windows))]
    app.run()
}
