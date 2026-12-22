#![windows_subsystem = "windows"]
use slint::{ComponentHandle, Timer};
use std::{path::PathBuf, rc::Rc, time::Duration};

slint::slint! {
    #[edition = "1.19"]
    export { AppWindow, Session, Reading, Record, CoreSummary, Design, ProcessorInfo, AppRule } from "../ui/app.slint";
}

mod association;
mod cooling;
#[cfg(windows)]
mod cpu;
#[cfg(windows)]
mod desktop;
mod events;
#[cfg(windows)]
mod fan;
#[cfg(windows)]
mod fan_control;
#[cfg(windows)]
mod gmwmi;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod load;
#[cfg(windows)]
mod nvml;
#[cfg(windows)]
mod perflib;
#[cfg(windows)]
mod performance;
#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod rapl;
#[cfg(windows)]
mod sampling;
#[cfg(windows)]
mod scheduling;
mod simulation;
mod telemetry;
#[cfg(windows)]
mod thermal;
#[cfg(windows)]
mod topology;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod visual_tests;
#[cfg(windows)]
mod whea;
#[cfg(test)]
use std::cell::RefCell;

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

fn save_mode(mode: i32) -> std::io::Result<()> {
    let dir = data_dir().ok_or_else(|| std::io::Error::other("missing app data directory"))?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("source.txt"),
        ["demo", "live", "watch"][mode as usize],
    )
}

fn bind(app: &AppWindow) -> Rc<Timer> {
    let s = app.global::<Session>();
    let timer = Rc::new(Timer::default());
    if !s.get_live() {
        simulation::bind(app, &timer);
    } else {
        cooling::bind(app, |_, _, _| {});
    }
    let t = timer.clone();
    let w = app.as_weak();
    s.on_source(move |mode| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if mode == s.get_mode() || !(0..=2).contains(&mode) || (!cfg!(windows) && mode != 0) {
            return;
        }
        let demo_before = !s.get_live();
        s.set_mode(mode);
        s.set_period(0);
        s.set_by_core(false);
        s.set_level(0);
        s.set_category(0);
        s.set_report("".into());
        s.set_report_path("".into());
        s.set_confirm_apply(false);
        s.set_inspecting(-1);
        s.set_selected_core(-1);
        s.set_metric(0);
        s.set_editing(false);
        s.set_changed_profile(false);
        s.set_message("".into());
        t.stop();
        if mode == 0 {
            simulation::bind(&app, &t);
        } else {
            cooling::bind(&app, |_, _, _| {});
            s.set_history(Default::default());
            s.set_loads(Default::default());
            s.set_trace("".into());
            s.set_dashed("".into());
        }
        s.invoke_reload(demo_before);
        s.invoke_sync_sensors();
        if !cfg!(test) && save_mode(mode).is_err() {
            s.set_message("无法保存监控偏好".into());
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
            if s.get_paused() || s.get_live() {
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
    timer
}

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == probe::ARG)
    {
        probe::serve();
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == gmwmi::power::fans::ARG)
    {
        gmwmi::power::fans::serve();
        return Ok(());
    }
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
    let mode = data_dir().and_then(|d| std::fs::read_to_string(d.join("source.txt")).ok());
    session.set_mode(match mode.as_deref() {
        Some("demo") => 0,
        Some("watch") => 2,
        _ => 1,
    });
    let gpu = data_dir().and_then(|dir| std::fs::read_to_string(dir.join("gpu.txt")).ok());
    session.set_gpu_enabled(gpu.as_deref() == Some("on"));
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--gpu" => session.set_gpu_enabled(true),
            "--no-gpu" => session.set_gpu_enabled(false),
            "--demo" => session.set_mode(0),
            "--live" => session.set_mode(1),
            "--watch" => session.set_mode(2),
            "--light" => theme = 1,
            "--dark" => theme = 2,
            "--system" => theme = 0,
            "--paused" => session.set_paused(true),
            "--stability" => session.set_page(1),
            "--performance" => session.set_page(2),
            "--scheduling" => session.set_page(3),
            "--tuning" => session.set_page(-1),
            "--settings" => session.set_page(4),
            _ => (),
        }
    }
    if !cfg!(windows) {
        session.set_mode(0);
    }
    if session.get_page() == -1 {
        session.set_page(if session.get_live() { 3 } else { 2 });
    }
    app.global::<Design>().set_appearance(theme);
    let _refresh = bind(&app);
    events::bind(&app);
    #[cfg(windows)]
    {
        let stop_cpu = cpu::bind(&app);
        let stop_gpu = gpu::bind(&app);
        let stop_fan = fan::bind(&app);
        let finish_power = performance::bind(&app);
        let finish_control = fan_control::bind(&app);
        let finish_launch = scheduling::bind(&app);
        let result = desktop::run(&app, _refresh);
        finish_control();
        finish_power();
        finish_launch();
        stop_fan();
        stop_cpu();
        stop_gpu();
        result
    }
    #[cfg(not(windows))]
    app.run()
}
