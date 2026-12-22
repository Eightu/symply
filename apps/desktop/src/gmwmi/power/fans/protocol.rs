//! SP161 fixed fan frames shared by the desktop and the isolated trials.
use super::*;
use crate::gmwmi::{STATUS, parse};
pub(in crate::gmwmi::power) const NOT_SAFE: &str = "风扇转速或温度不在已验证范围内";
pub(in crate::gmwmi::power) const UNKNOWN: &str = "未能确认交还，请检查原厂风扇控制";
const fn write(command: u8, a: u8, b: u8, c: u8) -> [u8; 32] {
    let mut f = [0; 32];
    f[1] = 0xfb;
    f[2] = command;
    f[3] = 2;
    f[4] = a;
    f[8] = b;
    f[12] = c;
    f
}
pub(in crate::gmwmi::power) const MAX: [u8; 32] = write(5, 100, 100, 255);
pub(in crate::gmwmi::power) const AUTO: [u8; 32] = write(6, 0, 0, 0);
pub(in crate::gmwmi::power) const FREE: [u8; 32] = write(5, 255, 255, 255);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gmwmi::power) struct Sample {
    pub(in crate::gmwmi::power) cpu: u32,
    pub(in crate::gmwmi::power) gpu: u32,
    pub(in crate::gmwmi::power) temp: u8,
    pub(in crate::gmwmi::power) graphics: u8,
}
impl Sample {
    pub(in crate::gmwmi::power) fn decode(frame: &[u8; 32]) -> Result<Self> {
        let rpm = parse(frame)?;
        if frame[5..8] != [0; 3] || frame[9..12] != [0; 3] || !(1..=100).contains(&frame[8]) {
            return Err(INVALID);
        }
        Ok(Self {
            cpu: rpm.cpu,
            gpu: rpm.gpu,
            temp: frame[4],
            graphics: frame[8],
        })
    }
    #[cfg(test)]
    pub(in crate::gmwmi::power) fn check(self) -> Result<()> {
        if self.temp > 78
            || self.graphics > 75
            || !(900..=7500).contains(&self.cpu)
            || !(900..=7500).contains(&self.gpu)
        {
            return Err(NOT_SAFE);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::gmwmi::power) fn raised(self, base: Self) -> bool {
        self.cpu >= 3500.max(base.cpu + 900) && self.gpu >= 3500.max(base.gpu + 900)
    }
    #[cfg(test)]
    pub(in crate::gmwmi::power) fn settled(self, base: Self) -> bool {
        self.cpu.abs_diff(base.cpu) <= 450 && self.gpu.abs_diff(base.gpu) <= 450
    }
    #[cfg(test)]
    pub(in crate::gmwmi::power) fn baseline(self) -> Result<()> {
        self.check()?;
        if self.cpu > 3100 || self.gpu > 3100 || self.temp > 70 || self.graphics > 68 {
            return Err(NOT_SAFE);
        }
        Ok(())
    }
}

pub(in crate::gmwmi::power) trait Wire {
    fn exchange(&mut self, frame: [u8; 32]) -> Result<[u8; 32]>;
}
pub(in crate::gmwmi::power) fn transfer(
    hw: &mut Device,
    ctx: Context,
    frame: [u8; 32],
    mut allow: impl FnMut() -> Result<()>,
) -> Result<[u8; 32]> {
    let freeing = frame == AUTO || frame == FREE;
    let flags = Request::Adapter.frame();
    if ![AUTO, FREE, MAX, STATUS, flags].contains(&frame) {
        return Err(INVALID);
    }
    thread::sleep(Duration::from_millis(200));
    let start = Instant::now();

    let actual = hw.meter.mailbox()?;
    // An interrupted Put can have taken effect before the readback.
    if freeing && !(recoverable(&actual) || actual == flag_reply(1)) {
        return Err(CONFLICT);
    }
    if actual != hw.last && !(frame == FREE && actual == AUTO) {
        return Err(CONFLICT);
    }
    let reply = hw
        .meter
        .exchange(frame, Some(actual), || {
            let owner = daemon(false)?;
            if owner.map(|v| (v.0, v.1)) != hw.owner.map(|v| (v.0, v.1))
                || setting(w!("FanControlStatus"))? != 0
            {
                return Err(CONFLICT);
            }
            // Power loss must block takeover, never prevent relinquishing it.
            if !freeing
                && frame != flags
                && (owner != hw.owner
                    || !online()?
                    || active_plan()? != ctx.plan
                    || setting(w!("ModeBeforeDC"))? != ctx.preference.apmd() as u32)
            {
                return Err(CONFLICT);
            }
            if frame == MAX && actual != flag_reply(1) {
                return Err(NOT_SAFE);
            }
            allow()?;
            Ok(true)
        })?
        .ok_or(INVALID)?;
    hw.last = reply;
    if start.elapsed() >= Duration::from_millis(900) || (frame[1] == 0xfb && reply != frame) {
        return Err(INVALID);
    }
    Ok(reply)
}
pub(in crate::gmwmi::power) fn flag_reply(bit: u8) -> [u8; 32] {
    let mut f = Request::Adapter.frame();
    f[4] = bit;
    f[8] = 255;
    f
}
pub(in crate::gmwmi::power) fn recoverable(f: &[u8; 32]) -> bool {
    *f == MAX || *f == AUTO || Sample::decode(f).is_ok()
}
pub(in crate::gmwmi::power) fn flags(hw: &mut impl Wire, bit: u8) -> Result<()> {
    let actual = hw.exchange(Request::Adapter.frame())?;
    if actual != flag_reply(bit) {
        return Err("控制标志或适配器状态发生变化");
    }
    Ok(())
}
#[cfg(test)]
pub(in crate::gmwmi::power) fn sample(hw: &mut impl Wire) -> Result<Sample> {
    let s = Sample::decode(&hw.exchange(STATUS)?)?;
    s.check()?;
    Ok(s)
}
pub(in crate::gmwmi::power) fn release(hw: &mut impl Wire) -> Result<()> {
    // A failed acknowledgement must not short circuit the second half.
    let clear = hw.exchange(AUTO);
    let free = hw.exchange(FREE);
    let check = if matches!(free, Ok(FREE)) {
        flags(hw, 0)
    } else {
        Err(UNKNOWN)
    };
    if !matches!(clear, Ok(AUTO)) || !matches!(free, Ok(FREE)) || check.is_err() {
        return Err(UNKNOWN);
    }
    Ok(())
}
