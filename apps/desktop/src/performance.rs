//! Manual changes only. Each operation has a new, short-lived worker.
#[cfg(test)]
mod tests;
use crate::{AppWindow, Session, gmwmi::power::Device};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(crate) type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Mode {
    Eco,
    Balanced,
    High,
}

impl Mode {
    pub(crate) const ALL: [Self; 3] = [Self::Eco, Self::Balanced, Self::High];
    pub(crate) fn apmd(self) -> u8 {
        2 - self as u8
    }
    pub(crate) fn from_apmd(raw: u32) -> Result<Self> {
        match raw {
            2 => Ok(Self::Eco),
            1 => Ok(Self::Balanced),
            0 => Ok(Self::High),
            _ => Err("无法识别原厂档位"),
        }
    }
    fn label(self) -> &'static str {
        ["节能", "平衡", "高性能"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Context {
    pub plan: Mode,
    pub preference: Mode,
    pub online: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Supply {
    Ac,
    Battery,
    TypeC,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Snapshot {
    pub ctx: Context,
    pub ec: Mode,
    pub supply: Supply,
}

impl Snapshot {
    fn eligible(self) -> Result<()> {
        if !self.ctx.online || self.supply != Supply::Ac {
            return Err("电池或 Type-C 供电，仅允许查看");
        }
        if self.ctx.plan != self.ec {
            return Err("EC 与系统计划不一致，请在原厂控制中心恢复一致后再试");
        }
        Ok(())
    }
}

pub(crate) trait Hardware {
    fn context(&self) -> Result<Context>;
    fn snapshot(&mut self) -> Result<Snapshot>;
    fn plan(&mut self, mode: Mode) -> Result<()>;
    fn set(&mut self, mode: Mode, cancelled: &dyn Fn() -> bool) -> Result<()>;
}

const STALE: &str = "状态已改变，请重新读取";
const CANCEL: &str = "检查已取消";
const MANUAL: &str = "无法确认恢复，请用原厂控制中心核对档位";
const FAILED: &str = "切换未完成，已核对并恢复原档位";

fn expect(ctx: Context, mode: Mode) -> Snapshot {
    Snapshot {
        ctx: Context { plan: mode, ..ctx },
        ec: mode,
        supply: Supply::Ac,
    }
}

fn recover(hw: &mut impl Hardware, old: Snapshot, target: Mode) -> Result<()> {
    let now = hw.snapshot()?;
    if now == old {
        return Ok(());
    }
    // Never overwrite a third party's new choice, re-enter high performance
    // automatically, or touch firmware if power or controller ownership changed.
    if now.supply != Supply::Ac
        || !now.ctx.online
        || now.ctx.preference != old.ctx.preference
        || ![target, old.ec].contains(&now.ctx.plan)
        || ![target, old.ec].contains(&now.ec)
    {
        return Err(MANUAL);
    }
    if old.ec == Mode::High {
        return Err(MANUAL);
    }
    if now.ctx.plan == target {
        hw.plan(old.ec)?;
    }
    let checked = hw.snapshot()?;
    if checked.ctx != old.ctx || checked.supply != Supply::Ac {
        return Err(MANUAL);
    }
    if checked.ec != old.ec {
        if checked.ec != target {
            return Err(MANUAL);
        }
        hw.set(old.ec, &|| false)?;
    }
    if hw.snapshot()? != old {
        return Err(MANUAL);
    }
    Ok(())
}

fn change(
    hw: &mut impl Hardware,
    old: Snapshot,
    target: Mode,
    cancelled: &dyn Fn() -> bool,
) -> Result<Snapshot> {
    old.eligible()?;
    if target == old.ec || hw.snapshot()? != old {
        return Err(STALE);
    }
    if cancelled() {
        return Err(CANCEL);
    }
    let expected = expect(old.ctx, target);
    let mut apply = || -> Result<Snapshot> {
        hw.plan(target)?;
        let intermediate = hw.snapshot()?;
        if intermediate.ctx != expected.ctx || intermediate.supply != Supply::Ac || cancelled() {
            return Err(STALE);
        }
        if intermediate.ec != target {
            if intermediate.ec != old.ec {
                return Err(STALE);
            }
            hw.set(target, cancelled)?;
        }
        let after = hw.snapshot()?;
        if after != expected || cancelled() {
            return Err(STALE);
        }
        Ok(after)
    };
    match apply() {
        Ok(done) => Ok(done),
        Err(_) if recover(hw, old, target).is_ok() => Err(FAILED),
        Err(_) => Err(MANUAL),
    }
}

#[derive(Default)]
struct Worker {
    cancel: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
    last: Arc<std::sync::Mutex<Option<Snapshot>>>,
}

fn visible(s: &Session) -> bool {
    s.get_foreground() && s.get_power_view() && !s.get_fan_session()
}

fn clear(s: &Session) {
    s.set_power_ec(-1);
    s.set_power_plan("—".into());
    s.set_power_supply("—".into());
    s.set_power_preference("—".into());
    s.set_power_ready(false);
    s.set_power_draft(-1);
    s.set_power_confirm(false);
}

fn show(s: &Session, snap: Snapshot, applied: bool) {
    s.set_power_ec(snap.ec as i32);
    s.set_power_plan(snap.ctx.plan.label().into());
    s.set_power_preference(snap.ctx.preference.label().into());
    s.set_power_supply(
        match snap.supply {
            Supply::Ac => "外接电源",
            Supply::TypeC => "Type-C",
            Supply::Battery => "电池",
        }
        .into(),
    );
    s.set_power_ready(snap.eligible().is_ok());
    let msg = match snap.eligible() {
        Err(why) => why.to_string(),
        Ok(()) if snap.ec == Mode::High => {
            "计划为高性能。EC 两次返回 0，无法排除固件读取失败。".into()
        }
        Ok(()) => format!(
            "{} · {}  ·  EC 与 Windows 计划一致",
            chrono::Local::now().format("%H:%M:%S"),
            if applied { "切换完成" } else { "已读取" }
        ),
    };
    s.set_power_note(msg.into());
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let session = app.global::<Session>();
    let owner = Rc::new(RefCell::new(Worker::default()));
    let w = app.as_weak();
    let shared = owner.clone();
    session.on_power_reset(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let worker = shared.borrow();
        worker.cancel.store(true, Ordering::Release);
        *worker.last.lock().unwrap() = None;
        clear(&s);
        if s.get_power_note() != MANUAL {
            s.set_power_note("按需读取，约需 6 秒。请先关闭其他调校工具。".into());
        }
    });
    let w = app.as_weak();
    let shared = owner.clone();
    session.on_power_request(move |choice| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if !visible(&s) || s.get_power_busy() {
            return;
        }
        let mut worker = shared.borrow_mut();
        let action = if choice == -1 {
            None
        } else {
            let Some(&target) = Mode::ALL.get(choice as usize) else {
                return;
            };
            let Some(old) = *worker.last.lock().unwrap() else {
                return;
            };
            if !s.get_power_confirm()
                || s.get_power_draft() != choice
                || old.eligible().is_err()
                || target == old.ec
            {
                return;
            }
            Some((old, target))
        };
        *worker.last.lock().unwrap() = None;
        let cancel = Arc::new(AtomicBool::new(false));
        worker.cancel = cancel.clone();
        clear(&s);
        s.set_power_busy(true);
        s.set_power_note(
            if action.is_some() {
                "正在核对供电和原档位，请勿切换电源或使用模式热键…"
            } else {
                "正在检查原厂接口，约需 6 秒…"
            }
            .into(),
        );
        let weak = app.as_weak();
        // Only value snapshots and a cancellation flag cross threads. COM
        // objects are created and dropped on the worker.
        let last = worker.last.clone();
        let task = thread::Builder::new()
            .name("power-mode".into())
            .spawn(move || {
                let cancelled = || cancel.load(Ordering::Acquire);
                let result = Device::open(&cancelled).and_then(|mut hw| match action {
                    None => hw.snapshot(),
                    Some((old, target)) => change(&mut hw, old, target, &cancelled),
                });
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    s.set_power_busy(false);
                    if let Ok(snap) = result
                        && action.is_some()
                    {
                        s.set_power_since(chrono::Local::now().timestamp().to_string().into());
                        s.set_power_last(
                            if snap.ec == Mode::High {
                                "高性能（待核实）"
                            } else {
                                snap.ec.label()
                            }
                            .into(),
                        );
                        s.invoke_power_history();
                    }
                    if !visible(&s) || cancel.load(Ordering::Acquire) {
                        if result == Err(MANUAL) {
                            s.set_power_note(MANUAL.into());
                        }
                        return;
                    }
                    match result {
                        Ok(snap) => {
                            show(&s, snap, action.is_some());
                            if snap.eligible().is_ok() {
                                *last.lock().unwrap() = Some(snap);
                            }
                        }
                        Err(why) => s.set_power_note(why.into()),
                    }
                });
            });
        match task {
            Ok(job) => worker.task = Some(job),
            Err(_) => {
                s.set_power_busy(false);
                s.set_power_note("无法启动检查".into());
            }
        }
    });

    move || {
        let mut worker = owner.borrow_mut();
        worker.cancel.store(true, Ordering::Release);
        if let Some(job) = worker.task.take() {
            let _ = job.join();
        }
    }
}
