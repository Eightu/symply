//! Explicit, visible-only full-speed session. No worker or timer at idle.
use crate::{
    AppWindow, Session,
    gmwmi::power::fans::{self, Command, Update},
    performance::Mode,
};
use slint::{ComponentHandle, Timer, TimerMode};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Job {
    tx: Option<mpsc::Sender<Command>>,
    worker: Option<thread::JoinHandle<()>>,
    heartbeat: Timer,
}
impl Job {
    fn stop(&mut self) {
        self.heartbeat.stop();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Command::Stop);
        }
    }
    fn finish(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let start = Instant::now();
            while !worker.is_finished() && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(25));
            }
            // Never kill the child to unblock a synchronous driver call.
            // Process exit closes the lease pipe even if the worker is stuck.
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

fn selected(s: &Session) -> Option<Mode> {
    if !s.get_foreground()
        || !s.get_live()
        || s.get_page() != 2
        || !s.get_editing()
        || s.get_power_busy()
        || s.get_fan_session()
        || s.get_cooling_kind() != 1
    {
        return None;
    }
    Mode::ALL.get(s.get_cooling_mode() as usize).copied()
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let s = app.global::<Session>();
    let history = fans::history();
    if !history.is_empty() {
        s.set_fan_warning(
            !history.ends_with("已交还原厂自动调速") && !history.ends_with("未接管风扇"),
        );
        s.set_fan_info(format!("上次记录 · {history}").into());
    }
    let owner = Rc::new(RefCell::new(Job::default()));
    let job = owner.clone();
    let w = app.as_weak();
    s.on_fan_auto(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        s.set_fan_confirm(false);
        if s.get_fan_session() {
            job.borrow_mut().stop();
            s.set_fan_releasing(true);
            s.set_fan_info("停止请求，正在核对自动调速…".into());
        }
    });

    let job = owner.clone();
    let w = app.as_weak();
    let done = job.clone();
    s.on_fan_done(move || {
        let mut current = done.borrow_mut();
        current.stop();
        current.worker.take();
    });
    s.on_fan_start(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let confirmed = s.get_fan_confirm();
        s.set_fan_confirm(false);
        let Some(mode) = selected(&s) else {
            return;
        };
        if !confirmed || job.borrow().worker.is_some() {
            return;
        }
        if s.get_fan_enabled() {
            s.set_fan_enabled(false);
            s.invoke_fan_sync();
        }
        s.invoke_power_reset();
        let (tx, rx) = mpsc::channel();
        let events = w.clone();
        let state = w.clone();
        let profile = s.get_cooling_mode();
        let worker = thread::Builder::new()
            .name("fan-session".into())
            .spawn(move || {
                let result = fans::run(mode, rx, |progress| {
                    let _ = events.upgrade_in_event_loop(move |app| {
                        let s = app.global::<Session>();
                        if !s.get_fan_session() || s.get_fan_releasing() {
                            return;
                        }
                        let name = ["节能", "平衡", "高性能"][profile as usize];
                        s.set_fan_info(
                            match progress {
                                Update::Starting => format!("{name} · 已请求最高，正在核对升速…"),
                                Update::Running(cpu, gpu) => {
                                    format!("{name} · 最高转速 · 升速时 CPU {cpu} / GPU {gpu} RPM")
                                }
                            }
                            .into(),
                        );
                    });
                });
                let _ = state.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    s.invoke_fan_done();
                    s.set_fan_session(false);
                    s.set_fan_releasing(false);
                    s.set_fan_warning(result.warning);
                    s.set_fan_info(result.note.into());
                });
            });
        let Ok(worker) = worker else {
            s.set_fan_warning(true);
            s.set_fan_info("无法启动风扇检查".into());
            return;
        };
        let mut current = job.borrow_mut();
        current.worker = Some(worker);
        current.tx = Some(tx.clone());
        current
            .heartbeat
            .start(TimerMode::Repeated, Duration::from_secs(2), move || {
                let _ = tx.send(Command::Beat);
            });
        s.set_fan_warning(false);
        s.set_fan_session(true);
        s.set_fan_info("正在检查供电、档位及原厂控制器…".into());
    });
    move || owner.borrow_mut().finish()
}
