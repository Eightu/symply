//! Live overview only. WHEA remains independent, including in tray watch mode.
use crate::{AppWindow, Session, nvml::Sample, probe::Probe};
use slint::ComponentHandle;
use std::{cell::RefCell, sync::mpsc, time::Duration};

type Reading = Result<Sample, String>;
#[derive(Clone, Copy)]
struct Request {
    epoch: i32,
    interval: Duration,
}

fn active(s: &Session) -> bool {
    s.get_live() && s.get_foreground() && s.get_page() == 0 && s.get_gpu_enabled()
}

// One worker serializes init/read/shutdown, including rapid tab changes. No timer
// while idle. Dropping the sender on exit disconnects either blocking wait.
fn run<F: FnMut() -> Reading>(
    commands: mpsc::Receiver<Option<Request>>,
    open: impl Fn() -> Result<F, &'static str>,
    publish: impl Fn(i32, Reading),
) {
    let mut pending = commands.recv();
    while let Ok(mut next) = pending {
        while let Ok(newer) = commands.try_recv() {
            next = newer;
        }
        let Some(request) = next else {
            pending = commands.recv();
            continue;
        };
        let mut read = match open() {
            Ok(read) => read,
            Err(error) => {
                publish(request.epoch, Err(error.into()));
                pending = commands.recv();
                continue;
            }
        };
        loop {
            // Never query after a cancellation that arrived during initialization.
            match commands.try_recv() {
                Ok(cmd) => {
                    pending = Ok(cmd);
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let result = read();
            let failed = result.is_err();
            publish(request.epoch, result);
            if failed {
                pending = Ok(None);
                break;
            }
            match commands.recv_timeout(request.interval) {
                Ok(cmd) => {
                    pending = Ok(cmd);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn present(s: &Session, result: Reading) {
    s.set_gpu_failed(result.is_err());
    match result {
        Ok(sample) => {
            s.set_gpu_name(sample.name.into());
            s.set_gpu_temperature(
                sample
                    .degrees
                    .map_or_else(|| "—".into(), |v| v.to_string().into()),
            );
            s.set_gpu_power(sample.milliwatts.map_or_else(
                || "—".into(),
                |v| format!("{:.1}", f64::from(v) / 1000.).into(),
            ));
            s.set_gpu_status(
                match (sample.degrees, sample.milliwatts) {
                    (None, _) => "温度不可用",
                    (_, None) => "功耗不可用",
                    _ if s.get_interval() == 2 => "只读  ·  每 2 秒更新",
                    _ => "只读  ·  每秒更新",
                }
                .into(),
            );
        }
        Err(text) => reset(s, &text),
    }
}

fn reset(s: &Session, status: &str) {
    s.set_gpu_name("NVIDIA GPU".into());
    s.set_gpu_temperature("—".into());
    s.set_gpu_power("—".into());
    s.set_gpu_status(status.into());
}

struct Worker {
    commands: mpsc::Sender<Option<Request>>,
    finished: mpsc::Receiver<()>,
}

fn worker(app: &AppWindow) -> std::io::Result<Worker> {
    let (done, finished) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let weak = app.as_weak();
    std::thread::Builder::new()
        .name("nvml".into())
        .spawn(move || {
            run(
                rx,
                || {
                    let mut gpu = Probe::open().map_err(|_| "无法启动采集进程")?;
                    Ok(move || gpu.sample())
                },
                |epoch, result| {
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        let s = app.global::<Session>();
                        if s.get_gpu_epoch() == epoch && active(&s) {
                            present(&s, result);
                        }
                    });
                },
            );
            let _ = done.send(());
        })?;
    Ok(Worker {
        commands: tx,
        finished,
    })
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let s = app.global::<Session>();
    let owner = std::rc::Rc::new(RefCell::new(None::<Worker>));
    let tx = owner.clone();
    let w = app.as_weak();
    s.on_gpu_sync(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let epoch = s.get_gpu_epoch().wrapping_add(1);
        s.set_gpu_epoch(epoch);
        let mut slot = tx.borrow_mut();
        if !active(&s) {
            if let Some(sender) = slot.as_ref() {
                let _ = sender.commands.send(None);
            }
            // Do not invalidate a hidden surface. Reconnection clears the old values.
            if s.get_foreground() {
                s.set_gpu_failed(false);
                reset(&s, "开启后可能唤醒独显");
            }
            return;
        }
        reset(&s, "正在连接…");
        s.set_gpu_failed(false);
        if slot.is_none() {
            *slot = worker(&app).ok();
        }
        let request = Request {
            epoch,
            interval: Duration::from_secs(s.get_interval().clamp(1, 2) as u64),
        };
        if slot
            .as_ref()
            .is_none_or(|sender| sender.commands.send(Some(request)).is_err())
        {
            slot.take();
            present(&s, Err("采样线程不可用".into()));
        }
    });
    let w = app.as_weak();
    s.on_gpu_toggle(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let enabled = !s.get_gpu_enabled();
        s.set_gpu_enabled(enabled);
        s.invoke_gpu_sync();
        if !cfg!(test) && save(enabled).is_err() {
            s.set_message("无法保存 GPU 采样偏好".into());
        }
    });
    move || {
        if let Some(worker) = owner.take() {
            drop(worker.commands);
            // Event loop is already closed. Allow normal NVML shutdown without
            // holding up process exit indefinitely on an unresponsive driver.
            let _ = worker.finished.recv_timeout(Duration::from_millis(500));
        }
    }
}

fn save(enabled: bool) -> std::io::Result<()> {
    let dir =
        crate::data_dir().ok_or_else(|| std::io::Error::other("missing app data directory"))?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("gpu.txt"), if enabled { "on" } else { "off" })
}

#[cfg(test)]
mod tests {
    use super::*;
    const TIMEOUT: Duration = Duration::from_secs(3);

    #[test]
    fn only_visible_opted_in_live_overview_samples() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        for mode in 0..3 {
            for page in 0..4 {
                for visible in [false, true] {
                    for enabled in [false, true] {
                        s.set_mode(mode);
                        s.set_page(page);
                        s.set_foreground(visible);
                        s.set_gpu_enabled(enabled);
                        assert_eq!(active(&s), mode != 0 && page == 0 && visible && enabled);
                    }
                }
            }
        }
    }

    #[test]
    fn missing_fields_and_disconnect_never_show_stale_or_fake_values() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        present(
            &s,
            Ok(Sample {
                name: "Test".into(),
                degrees: None,
                milliwatts: Some(12876),
            }),
        );
        assert_eq!(s.get_gpu_temperature().as_str(), "—");
        assert_eq!(s.get_gpu_power().as_str(), "12.9");
        present(
            &s,
            Ok(Sample {
                name: "Test".into(),
                degrees: Some(52),
                milliwatts: None,
            }),
        );
        assert_eq!(s.get_gpu_temperature().as_str(), "52");
        assert_eq!(s.get_gpu_power().as_str(), "—");
        present(&s, Err("断开".into()));
        assert!(s.get_gpu_failed());
        assert_eq!(s.get_gpu_temperature().as_str(), "—");
        assert_eq!(s.get_gpu_power().as_str(), "—");
    }

    #[test]
    fn cancel_during_init_and_pause_during_wait_release_the_driver() {
        struct Driver(mpsc::Sender<()>);
        impl Drop for Driver {
            fn drop(&mut self) {
                self.0.send(()).unwrap();
            }
        }
        let (tx, rx) = mpsc::channel();
        let (opened, seen) = mpsc::channel();
        let (release, proceed) = mpsc::channel();
        let (dropped, closed) = mpsc::channel();
        let (publish, readings) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            run(
                rx,
                || {
                    let driver = Driver(dropped.clone());
                    opened.send(()).unwrap();
                    proceed.recv_timeout(TIMEOUT).unwrap();
                    Ok(move || {
                        let _keep_alive = &driver;
                        Ok(Sample {
                            name: "Test".into(),
                            degrees: Some(52),
                            milliwatts: None,
                        })
                    })
                },
                |epoch, _| publish.send(epoch).unwrap(),
            )
        });
        for epoch in 1..=3 {
            tx.send(Some(Request {
                epoch,
                interval: Duration::from_secs(60),
            }))
            .unwrap();
            seen.recv_timeout(TIMEOUT).unwrap();
            if epoch == 1 {
                tx.send(None).unwrap();
            }
            release.send(()).unwrap();
            if epoch != 1 {
                assert_eq!(readings.recv_timeout(TIMEOUT).unwrap(), epoch);
                tx.send(None).unwrap();
            }
            closed.recv_timeout(TIMEOUT).unwrap();
        }
        drop(tx);
        worker.join().unwrap();
        assert!(readings.try_recv().is_err());
    }

    #[test]
    fn missing_driver_waits_for_an_explicit_retry() {
        let (tx, rx) = mpsc::channel();
        let (publish, readings) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            run::<fn() -> Reading>(
                rx,
                || Err("no driver"),
                |epoch, result| publish.send((epoch, result.err())).unwrap(),
            )
        });
        for epoch in [1, 2] {
            tx.send(Some(Request {
                epoch,
                interval: Duration::from_millis(1),
            }))
            .unwrap();
            assert_eq!(
                readings.recv_timeout(TIMEOUT).unwrap(),
                (epoch, Some("no driver".into()))
            );
            assert!(matches!(
                readings.recv_timeout(Duration::from_millis(25)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
        }
        drop(tx);
        worker.join().unwrap();
    }
}
