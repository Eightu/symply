//! The visible session owns BUS. Only an explicit request can reach MAX.
//! An independent process owns handback, including after a broken pipe.
use super::*;
use crate::gmwmi::STATUS;
use protocol::*;
use std::sync::mpsc::{Receiver, RecvTimeoutError};

mod guardian;
pub(super) mod protocol;
#[cfg(test)]
mod tests;
pub(crate) use guardian::{ARG, history, serve};

const STOP: &str = "已取消";
const WATCH: &str = "风扇恢复进程未就绪";
const RETURNED: &str = "已交还原厂自动调速";
const RECOVERED: &str = "恢复进程异常，主程序已交还自动调速";
const UNCONFIRMED: &str = "未确认交还，请检查原厂风扇控制";
const CONTESTED: &str = "检测到其他控制器或接口变化，请核对原厂风扇";
const PENDING: &str = "风扇会话尚无交还记录，请核对原厂风扇状态";
const STALE: &str = "供电或系统档位已改变";
const WATCH_RETURN: &str = "异常退出或超时，恢复进程已交还自动调速";

pub(crate) enum Command {
    Beat,
    Stop,
}
pub(crate) enum Update {
    Starting,
    Running(u32, u32),
}
pub(crate) struct End {
    pub note: String,
    pub warning: bool,
}
impl End {
    fn error(note: &str) -> Self {
        Self {
            note: note.to_owned(),
            warning: true,
        }
    }
}

// The UI timer only exists for an explicit session. Both a stopped UI
// and a dead worker expire independently. Never queue catch-up requests.
struct Input {
    rx: Receiver<Command>,
    last: Instant,
}
impl Input {
    fn wait(&mut self, delay: Duration) -> Result<()> {
        let start = Instant::now();
        loop {
            if self.last.elapsed() >= Duration::from_secs(6) {
                return Err(STOP);
            }
            match self.rx.recv_timeout(
                delay
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_secs(2)),
            ) {
                Ok(Command::Beat) => self.last = Instant::now(),
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return Err(STOP),
                Err(RecvTimeoutError::Timeout) if start.elapsed() >= delay => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
    fn check(&mut self) -> Result<()> {
        self.wait(Duration::ZERO)
    }
}

fn eligible(s: Snapshot, mode: Mode) -> Result<()> {
    if s.supply != Supply::Ac || !s.ctx.online {
        return Err("最高转速仅支持常规外接电源");
    }
    if s.ec != mode || s.ctx.plan != mode {
        return Err("所选档位与本机不符，请回到性能页读取状态");
    }
    Ok(())
}

struct Session<'a> {
    hw: &'a mut Device,
    ctx: Context,
    guard: &'a mut guardian::Watch,
    input: &'a mut Input,
}
impl Wire for Session<'_> {
    fn exchange(&mut self, frame: [u8; 32]) -> Result<[u8; 32]> {
        let reply = transfer(self.hw, self.ctx, frame, || {
            self.input.check()?;
            if frame == MAX {
                self.guard.authorize()
            } else {
                self.guard.beat()
            }
        })?;
        if frame == STATUS && self.guard.requested {
            self.guard.pin(reply)?;
        }
        Ok(reply)
    }
}

fn operating(frame: [u8; 32]) -> Result<Sample> {
    let s = Sample::decode(&frame)?;
    if !(500..=7500).contains(&s.cpu) || !(500..=7500).contains(&s.gpu) || s.temp > 105 {
        return Err("两路转速或温度异常");
    }
    Ok(s)
}

fn confirms(base: Sample, now: Sample) -> bool {
    let ok = |initial: u32, current: u32| {
        current >= 3500
            && current >= initial.saturating_sub(300)
            && (initial >= 3500 || current >= initial + 500)
    };
    ok(base.cpu, now.cpu) && ok(base.gpu, now.gpu)
}

trait Running: Wire {
    fn hold(&mut self, seconds: u64) -> Result<()>;
}
impl Running for Session<'_> {
    fn hold(&mut self, seconds: u64) -> Result<()> {
        let start = Instant::now();
        let period = Duration::from_secs(seconds);
        while start.elapsed() < period {
            self.input.wait(
                period
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_secs(2)),
            )?;
            self.guard.beat()?;
        }
        if self.hw.context()? != self.ctx {
            return Err(STALE);
        }
        Ok(())
    }
}

// Never resend MAX. During the hold, observe the shared mailbox passively;
// polling RPM would itself keep setting OMCC. Show only the verified sample.
fn drive(port: &mut impl Running, notify: &impl Fn(Update)) -> Result<()> {
    let base = operating(port.exchange(STATUS)?)?;
    flags(port, 1)?;
    if port.exchange(MAX)? != MAX {
        return Err(INVALID);
    }
    notify(Update::Starting);
    port.hold(7)?;
    let now = operating(port.exchange(STATUS)?)?;
    if !confirms(base, now) {
        return Err("未确认双风扇升速");
    }
    notify(Update::Running(now.cpu, now.gpu));
    loop {
        port.hold(5)?;
    }
}

// The guard cannot request either a status sample or MAX. Recovery must
// remain possible after losing AC and must stop on a foreign mailbox.
struct Handback<'a>(&'a mut Device);
impl Wire for Handback<'_> {
    fn exchange(&mut self, frame: [u8; 32]) -> Result<[u8; 32]> {
        if ![AUTO, FREE, Request::Adapter.frame()].contains(&frame) {
            return Err(INVALID);
        }
        let ctx = Context {
            plan: Mode::Eco,
            preference: Mode::Eco,
            online: false,
        };
        transfer(self.0, ctx, frame, || Ok(()))
    }
}

fn needs_release(
    last: [u8; 32],
    initial: u8,
    requested: bool,
    pinned: Option<[u8; 32]>,
) -> Result<bool> {
    if pinned.is_some_and(|expected| expected != last) {
        return Err(CONTESTED);
    }
    if last == flag_reply(0) || last == flag_reply(1) {
        if requested {
            return Err(CONTESTED);
        }
        if last == flag_reply(initial) {
            return Ok(false);
        }
    }
    if !(Sample::decode(&last).is_ok()
        || (requested && last == MAX)
        || (!requested && last == flag_reply(1)))
    {
        return Err(CONTESTED);
    }
    Ok(true)
}

fn restore(
    hw: &mut Device,
    initial: u8,
    requested: bool,
    pinned: Option<[u8; 32]>,
) -> Result<bool> {
    let last = hw.meter.mailbox()?;
    if !needs_release(last, initial, requested, pinned)? {
        return Ok(false);
    }
    hw.last = last;
    release(&mut Handback(hw)).map(|_| true)
}

fn begin(mode: Mode, input: &mut Input, notify: impl Fn(Update)) -> Result<End> {
    let mut hw = {
        let gate = std::cell::RefCell::new(&mut *input);
        Device::open(&|| gate.borrow_mut().check().is_err())?
    };
    input.check()?;
    let snapshot = hw.snapshot()?;
    eligible(snapshot, mode)?;
    hw.request(Request::Adapter, &|| false)?;
    let initial = hw.last[4];
    if hw.last != flag_reply(initial) || hw.context()? != snapshot.ctx {
        return Err(STALE);
    }
    input.check()?;
    let mut guard = guardian::Watch::start(initial)?;
    let outcome = drive(
        &mut Session {
            hw: &mut hw,
            ctx: snapshot.ctx,
            guard: &mut guard,
            input,
        },
        &notify,
    );
    let requested = guard.requested;
    let pinned = guard.pinned;
    let result = guard.finish();
    let note = match result {
        Ok(text) => text,
        Err(guardian::Failure::Exited) => {
            // Only after observing process termination, never race a late release.
            let text = match restore(&mut hw, initial, requested, pinned) {
                Ok(true) => RECOVERED,
                Ok(false) => guardian::IDLE,
                Err(_) => UNCONFIRMED,
            };
            let _ = guardian::record(text);
            text
        }
        Err(guardian::Failure::Unknown) => UNCONFIRMED,
    };
    if note == UNCONFIRMED || note == CONTESTED {
        return Ok(End::error(note));
    }
    let reason = outcome.err().filter(|&e| e != STOP);
    Ok(End {
        note: reason.map_or_else(|| note.to_owned(), |why| format!("{why} · {note}")),
        warning: reason.is_some() || note != RETURNED,
    })
}
pub(crate) fn run(mode: Mode, rx: Receiver<Command>, notify: impl Fn(Update)) -> End {
    let mut input = Input {
        rx,
        last: Instant::now(),
    };
    match begin(mode, &mut input, notify) {
        Ok(result) => result,
        Err(STOP) => End {
            note: "已取消，未接管风扇".into(),
            warning: false,
        },
        Err(reason) => End::error(reason),
    }
}
