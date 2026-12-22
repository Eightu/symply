//! Session-only experimental telemetry. No preference file, CLI switch or
//! monitoring in the tray, including in WHEA watch mode.
use crate::{
    AppWindow, Session,
    gmwmi::{Meter, Rpm},
    sampling::{self, Sampler},
};
use slint::{ComponentHandle, Timer, TimerMode};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(5);
const DEADLINE: Duration = Duration::from_secs(12);

fn active(s: &Session) -> bool {
    sampling::overview(s) && s.get_fan_enabled() && !s.get_fan_session()
}

fn clear(s: &Session) {
    s.set_cpu_rpm("—".into());
    s.set_gpu_rpm("—".into());
}

fn fail(s: &Session, reason: &str) {
    s.set_fan_enabled(false);
    s.invoke_fan_sync();
    clear(s);
    s.set_fan_status(reason.into());
}

fn present(s: &Session, result: Result<Option<Rpm>, String>) {
    match result {
        Ok(Some(rpm)) => {
            s.set_cpu_rpm(rpm.cpu.to_string().into());
            s.set_gpu_rpm(rpm.gpu.to_string().into());
            s.set_fan_status("每 5 秒采样".into());
            s.invoke_fan_watch();
        }
        Ok(None) => {}
        Err(reason) => fail(s, &reason),
    }
}

#[derive(Default)]
struct Gate {
    // These survive worker session changes, including quick hide/restore.
    last: Mutex<Option<Instant>>,
    failed: AtomicBool,
}

impl Gate {
    fn remaining(&self) -> Duration {
        self.last.lock().unwrap().map_or(Duration::ZERO, |last| {
            INTERVAL.saturating_sub(last.elapsed())
        })
    }

    fn read(
        &self,
        delay: &mut Duration,
        query: impl FnOnce() -> Result<Option<Rpm>, &'static str>,
    ) -> Result<Option<Rpm>, String> {
        if self.failed.load(Ordering::Acquire) {
            return Err("上次查询失败，请手动重试".into());
        }
        let wait = self.remaining();
        if !wait.is_zero() {
            *delay = wait;
            return Ok(None);
        }
        *delay = INTERVAL;
        let result = query();
        if matches!(result, Ok(None)) {
            return Ok(None);
        }
        *self.last.lock().unwrap() = Some(Instant::now());
        if result.is_err() {
            self.failed.store(true, Ordering::Release);
        }
        result.map_err(String::from)
    }
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let s = app.global::<Session>();
    let owner = Sampler::new();
    let sampler = owner.clone();
    let gate = Arc::new(Gate::default());
    let toggle = gate.clone();
    let w = app.as_weak();
    s.on_fan_toggle(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if sampling::overview(&s) && !s.get_fan_session() {
            toggle.failed.store(false, Ordering::Release);
            s.set_fan_enabled(!s.get_fan_enabled());
            s.set_fan_status("".into());
            s.invoke_fan_sync();
        }
    });

    // A stalled COM call cannot safely be interrupted. Remove stale values and
    // cancel future requests without waiting on the UI or opening a second worker.
    let timer = Timer::default();
    let w = app.as_weak();
    s.on_fan_watch(move || {
        let app = w.unwrap();
        timer.stop();
        if active(&app.global::<Session>()) {
            let weak = app.as_weak();
            timer.start(TimerMode::SingleShot, DEADLINE, move || {
                if let Some(app) = weak.upgrade() {
                    fail(&app.global::<Session>(), "原厂接口超时，已停止");
                }
            });
        }
    });

    let w = app.as_weak();
    s.on_fan_sync(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if !s.get_live() {
            s.set_fan_enabled(false);
            s.set_fan_status("".into());
        }
        // Mutating a rendered label on a hidden HWND can keep the Windows
        // event loop awake. Discard old values synchronously on restore.
        if s.get_foreground() {
            clear(&s);
            if s.get_fan_enabled() {
                s.set_fan_status(
                    if active(&s) {
                        "采集中…"
                    } else {
                        "已暂停"
                    }
                    .into(),
                );
            }
        }
        s.invoke_fan_watch();
        let gate = gate.clone();
        let generation = sampler.generation();
        sampler.update(
            &app,
            "gmwmi",
            active(&s),
            move || {
                let gate = gate.clone();
                let generation = generation.clone();
                let epoch = generation.load(Ordering::Acquire);
                let meter = Meter::open()?;
                Ok(move |delay: &mut Duration| {
                    gate.read(delay, || {
                        meter.sample(|| generation.load(Ordering::Acquire) == epoch)
                    })
                })
            },
            present,
        );
    });
    move || owner.shutdown()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_is_session_only_and_never_overrides_visibility() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        assert!(!s.get_fan_enabled());
        for mode in 0..3 {
            s.set_mode(mode);
            for page in 0..5 {
                s.set_page(page);
                for visible in [true, false] {
                    s.set_foreground(visible);
                    for enabled in [true, false] {
                        s.set_fan_enabled(enabled);
                        assert_eq!(active(&s), enabled && visible && page == 0 && mode != 0);
                    }
                }
            }
        }
        // Bind only with the window hidden. No native worker is started.
        let stop = bind(&app);
        s.set_fan_enabled(true);
        s.set_cpu_rpm("2300".into());
        s.set_fan_status("每 5 秒采样".into());
        s.invoke_fan_sync();
        assert_eq!(s.get_cpu_rpm(), "2300");
        assert_eq!(s.get_fan_status(), "每 5 秒采样");
        s.set_foreground(true);
        s.invoke_fan_sync(); // On a different page, still no hardware access.
        assert_eq!(s.get_cpu_rpm(), "—");
        assert_eq!(s.get_fan_status(), "已暂停");
        s.set_mode(0);
        s.invoke_fan_sync();
        s.invoke_fan_toggle();
        assert!(!s.get_fan_enabled());
        assert!(s.get_fan_status().is_empty());
        stop();
    }

    #[test]
    fn stalled_or_failed_sample_clears_both_readings_and_disarms() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        s.set_mode(1);
        let stop = bind(&app);
        // Only exercise the presentation and watchdog. Never request a worker.
        s.set_fan_enabled(true);
        present(&s, Ok(Some(Rpm { cpu: 0, gpu: 2350 })));
        assert_eq!(s.get_cpu_rpm(), "0");
        assert_eq!(s.get_gpu_rpm(), "2350");
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(11000));
        assert!(s.get_fan_enabled());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1001));
        assert!(!s.get_fan_enabled());
        assert_eq!(s.get_cpu_rpm(), "—");
        assert_eq!(s.get_gpu_rpm(), "—");
        assert!(s.get_fan_status().contains("超时"));
        s.set_fan_enabled(true);
        present(
            &s,
            Ok(Some(Rpm {
                cpu: 2000,
                gpu: 2400,
            })),
        );
        present(&s, Err("冲突".into()));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(13000));
        assert_eq!(s.get_fan_status(), "冲突");
        assert!(!s.get_fan_enabled());
        assert_eq!(s.get_cpu_rpm(), "—");
        assert_eq!(s.get_gpu_rpm(), "—");
        stop();
    }

    #[test]
    fn rapid_restore_cannot_bypass_cooldown_or_retry_a_failure() {
        let gate = Gate::default();
        let mut delay = Duration::ZERO;
        assert_eq!(gate.read(&mut delay, || Ok(None)), Ok(None));
        assert_eq!(gate.remaining(), Duration::ZERO);
        let reading = Rpm { cpu: 2200, gpu: 0 };
        assert_eq!(
            gate.read(&mut delay, || Ok(Some(reading)))
                .unwrap()
                .unwrap()
                .cpu,
            2200
        );
        assert_eq!(delay, Duration::from_secs(5));
        assert_eq!(gate.read(&mut delay, || panic!("burst")), Ok(None));
        assert!(!delay.is_zero() && delay <= INTERVAL);
        *gate.last.lock().unwrap() = None;
        assert!(gate.read(&mut delay, || Err("invalid")).is_err());
        *gate.last.lock().unwrap() = None;
        assert!(gate.read(&mut delay, || panic!("retry")).is_err());
    }
}
