//! Shared lifecycle, one independent worker per active data source.
use crate::{AppWindow, Session};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

pub fn overview(s: &Session) -> bool {
    s.get_live() && s.get_foreground() && s.get_page() == 0
}

#[derive(Clone, Copy)]
struct Request {
    epoch: u64,
    interval: Duration,
}

// One worker serializes init/read/shutdown, including rapid tab changes. No timer
// while idle. Dropping the sender on exit disconnects either blocking wait.
fn run<T, F: FnMut(&mut Duration) -> Result<T, String>>(
    commands: mpsc::Receiver<Option<Request>>,
    open: impl Fn() -> Result<F, &'static str>,
    publish: impl Fn(u64, Result<T, String>),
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
            // Multiple counters can share a worker and request their next due time.
            let mut delay = request.interval;
            let result = read(&mut delay);
            let failed = result.is_err();
            publish(request.epoch, result);
            if failed {
                pending = Ok(None);
                break;
            }
            match commands.recv_timeout(delay) {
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

struct Worker {
    commands: mpsc::Sender<Option<Request>>,
    finished: mpsc::Receiver<()>,
}

#[derive(Default)]
pub struct Sampler {
    worker: RefCell<Option<Worker>>,
    epoch: Arc<AtomicU64>,
}

impl Sampler {
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    // Workers can check for cancellation again immediately before dispatching I/O.
    pub fn generation(&self) -> Arc<AtomicU64> {
        self.epoch.clone()
    }

    // The driver/query is created, used and dropped on the same thread. Only
    // owned results cross to Slint, and obsolete callbacks are discarded there.
    pub fn update<T, F>(
        &self,
        app: &AppWindow,
        name: &'static str,
        enable: bool,
        open: impl Fn() -> Result<F, &'static str> + Send + 'static,
        present: fn(&Session, Result<T, String>),
    ) where
        T: Send + 'static,
        F: FnMut(&mut Duration) -> Result<T, String> + 'static,
    {
        let s = app.global::<Session>();
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let mut slot = self.worker.borrow_mut();
        if !enable || !overview(&s) {
            if let Some(worker) = slot.as_ref() {
                let _ = worker.commands.send(None);
            }
            return;
        }
        if slot.is_none() {
            let (done, finished) = mpsc::channel();
            let (commands, rx) = mpsc::channel();
            let weak = app.as_weak();
            let generation = self.epoch.clone();
            let spawned = std::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    run(rx, open, |id, result| {
                        let generation = generation.clone();
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            let s = app.global::<Session>();
                            if generation.load(Ordering::Relaxed) == id && overview(&s) {
                                present(&s, result);
                            }
                        });
                    });
                    let _ = done.send(());
                });
            if spawned.is_ok() {
                *slot = Some(Worker { commands, finished });
            }
        }
        let request = Request {
            epoch,
            interval: Duration::from_secs(s.get_interval().clamp(1, 2) as u64),
        };
        if slot
            .as_ref()
            .is_none_or(|worker| worker.commands.send(Some(request)).is_err())
        {
            slot.take();
            drop(slot);
            present(&s, Err("采样线程不可用".into()));
        }
    }

    pub fn shutdown(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        if let Some(worker) = self.worker.take() {
            drop(worker.commands);
            // Only used after the event loop closes. Bound the wait for a stalled driver.
            let _ = worker.finished.recv_timeout(Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TIMEOUT: Duration = Duration::from_secs(3);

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
                    Ok(move |_: &mut Duration| {
                        let _keep_alive = &driver;
                        Ok(())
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
    fn overview_gate_is_independent_of_gpu_and_watch_mode() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        for mode in 0..3 {
            for page in 0..4 {
                for visible in [false, true] {
                    s.set_mode(mode);
                    s.set_page(page);
                    s.set_foreground(visible);
                    for gpu in [false, true] {
                        s.set_gpu_enabled(gpu);
                        assert_eq!(overview(&s), mode != 0 && page == 0 && visible);
                    }
                }
            }
        }
    }

    #[test]
    fn read_error_stops_polling_until_a_fresh_session() {
        let (tx, rx) = mpsc::channel();
        let (publish, readings) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            run(
                rx,
                || {
                    let mut first = true;
                    Ok(move |_: &mut Duration| {
                        if std::mem::take(&mut first) {
                            Ok(())
                        } else {
                            Err("read failed".into())
                        }
                    })
                },
                |epoch, result| publish.send((epoch, result.is_ok())).unwrap(),
            )
        });
        for epoch in [1, 2] {
            tx.send(Some(Request {
                epoch,
                interval: Duration::from_millis(1),
            }))
            .unwrap();
            assert_eq!(readings.recv_timeout(TIMEOUT).unwrap(), (epoch, true));
            assert_eq!(readings.recv_timeout(TIMEOUT).unwrap(), (epoch, false));
            assert!(matches!(
                readings.recv_timeout(Duration::from_millis(25)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
        }
        drop(tx);
        worker.join().unwrap();
    }

    #[test]
    fn missing_driver_waits_for_an_explicit_retry() {
        let (tx, rx) = mpsc::channel();
        let (publish, readings) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            run::<(), fn(&mut Duration) -> Result<(), String>>(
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
