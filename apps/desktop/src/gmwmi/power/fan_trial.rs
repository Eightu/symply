//! Ignored SP161 lab trial. Never linked into the desktop executable.
//! No configurable duty, ownership-enable command, registry write or mode change.
use super::fans::protocol::*;
use super::*;
use crate::gmwmi::STATUS;
use std::{
    io::{BufRead, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

mod guard;
mod interruption;
const TRIAL: &str = "SYMPLY_FAN_TRIAL";
const TOKEN: &str = "sp161-once-max-auto";
trait Port: Wire {
    fn before_max(&mut self) -> Result<()>;
    fn attempted(&self) -> bool;
    fn pause(&self, secs: u64);
}

struct Lab {
    device: Device,
    ctx: Context,
    watchdog: guard::Watch,
    attempted: bool,
}
impl Port for Lab {
    fn before_max(&mut self) -> Result<()> {
        if self.device.context()? != self.ctx {
            return Err(CONFLICT);
        }
        self.watchdog.arm()
    }
    fn attempted(&self) -> bool {
        self.attempted
    }
    fn pause(&self, secs: u64) {
        thread::sleep(Duration::from_secs(secs));
    }
}

impl Wire for Lab {
    fn exchange(&mut self, frame: [u8; 32]) -> Result<[u8; 32]> {
        transfer(&mut self.device, self.ctx, frame, || {
            if frame == MAX {
                if !self.watchdog.ready() {
                    return Err(NOT_SAFE);
                }
                self.attempted = true;
            }
            Ok(())
        })
    }
}

fn pulse(hw: &mut impl Port, base: Sample) -> Result<[Sample; 2]> {
    base.baseline()?;
    // The reviewed RPM status request already latches OMCC. Never force
    // ownership on a machine whose current flag or adapter is unexpected.
    flags(hw, 1)?;
    hw.before_max()?;
    let result = (|| {
        if hw.exchange(MAX)? != MAX {
            return Err(INVALID);
        }
        hw.pause(3);
        let first = sample(hw)?;
        hw.pause(6);
        let second = sample(hw)?;
        Ok([first, second])
    })();
    if hw.attempted() {
        release(hw)?;
    }
    result
}

fn preflight() -> Result<(Device, Snapshot)> {
    let mut hw = Device::open(&|| false)?;
    let original = hw.snapshot()?;
    if original.ec != Mode::Eco
        || original.ctx.plan != Mode::Eco
        || original.ctx.preference != Mode::Eco
        || original.supply != Supply::Ac
    {
        return Err(NOT_SAFE);
    }
    Ok((hw, original))
}

fn run_trial() -> Result<()> {
    let (hw, original) = preflight()?;
    let mut lab = Lab {
        device: hw,
        ctx: original.ctx,
        watchdog: guard::Watch::start(true)?,
        attempted: false,
    };
    flags(&mut lab, 1)?;
    let first = sample(&mut lab)?;
    lab.pause(3);
    let base = sample(&mut lab)?;
    println!("baseline OMCC=1 {first:?} {base:?}");
    if !base.settled(first) {
        return Err(NOT_SAFE);
    }
    let start = Instant::now();
    let response = pulse(&mut lab, base);
    // The release flags are checked before another RPM request can set OMCC.
    let clean = !lab.attempted || (lab.device.last == flag_reply(0) && response != Err(UNKNOWN));
    let stopped = lab.watchdog.finish(clean)?;
    println!(
        "pulse + release {:?} {response:?} guard={stopped}",
        start.elapsed()
    );
    let [early, late] = response?;
    if !clean || !stopped {
        return Err(UNKNOWN);
    }
    let (post, end) = verify_return(&mut lab, original)?;
    if !late.raised(base)
        || !end.settled(base)
        || !post.settled(base)
        || early.cpu < base.cpu
        || early.gpu < base.gpu
    {
        return Err("RPM response inconclusive");
    }
    Ok(())
}

fn verify_return(lab: &mut Lab, original: Snapshot) -> Result<(Sample, Sample)> {
    // Passive dwell before any side-effecting observation. The first status
    // read latches OMCC again. Reproduce the OEM release after observing it.
    lab.pause(20);
    flags(lab, 0)?;
    let observation = (|| {
        let post = sample(lab)?;
        flags(lab, 1)?;
        lab.pause(12);
        let end = sample(lab)?;
        Ok::<_, &'static str>((post, end))
    })();
    release(lab)?;
    let (post, end) = observation?;
    println!("release OMCC=0 at +20s, status relatches 1; +20s {post:?}, +32s {end:?}");
    lab.pause(5);
    flags(lab, 0)?;
    if lab.device.snapshot()? != original {
        return Err(CONFLICT);
    }
    println!("final OMCC=0, original plan, EC, adapter and OEM settings unchanged");
    Ok((post, end))
}

#[test]
#[ignore = "real SP161 max fan pulse and OEM release; explicit opt-in only"]
fn local_fan_roundtrip() {
    assert_eq!(std::env::var(TRIAL).as_deref(), Ok(TOKEN));
    run_trial().unwrap();
}

#[derive(Default)]
struct Fake {
    frames: Vec<[u8; 32]>,
    fail: Option<usize>,
    armed: bool,
    blocked: bool,
    flag: u8,
}
impl Port for Fake {
    fn before_max(&mut self) -> Result<()> {
        self.armed = true;
        Ok(())
    }
    fn attempted(&self) -> bool {
        self.frames.contains(&MAX)
    }
    fn pause(&self, _: u64) {}
}
impl Wire for Fake {
    fn exchange(&mut self, f: [u8; 32]) -> Result<[u8; 32]> {
        if self.blocked && f == MAX {
            return Err(CONFLICT);
        }
        self.frames.push(f);
        if f == MAX {
            assert!(self.armed);
        }
        if f == AUTO {
            self.flag = 0;
        }
        if self.fail == Some(self.frames.len()) {
            return Err(INVALID);
        }
        if f == Request::Adapter.frame() {
            return Ok(flag_reply(self.flag));
        }
        let mut reply = f;
        if f == STATUS {
            reply[4] = 58;
            reply[8] = 46;
            let (cpu, gpu) = if self.frames.contains(&MAX) {
                (4900u32, 4700u32)
            } else {
                (BASE.cpu, BASE.gpu)
            };
            reply[12..16].copy_from_slice(&cpu.to_le_bytes());
            reply[16..20].copy_from_slice(&gpu.to_le_bytes());
            self.flag = 1;
        }
        Ok(reply)
    }
}

const BASE: Sample = Sample {
    cpu: 2400,
    gpu: 2300,
    temp: 57,
    graphics: 46,
};

#[test]
fn fixed_pulse_releases_on_ambiguous_write_or_missing_sample() {
    let flag = Request::Adapter.frame();
    assert_eq!(
        &MAX[..16],
        &[0, 251, 5, 2, 100, 0, 0, 0, 100, 0, 0, 0, 255, 0, 0, 0]
    );
    assert_eq!(&AUTO[..12], &[0, 251, 6, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        &FREE[..16],
        &[0, 251, 5, 2, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]
    );
    for fail in 0..=7 {
        let mut hw = Fake {
            flag: 1,
            fail: Some(fail),
            ..Default::default()
        };
        let result = pulse(&mut hw, BASE);
        assert_eq!(result.is_ok(), fail == 0);
        if fail == 1 {
            assert_eq!(hw.frames, [flag]);
            continue;
        }
        assert!(hw.frames.windows(2).any(|x| x == [AUTO, FREE]));
        assert_eq!(hw.frames.iter().filter(|&&f| f == MAX).count(), 1);
        if fail == 0 {
            assert_eq!(hw.frames, [flag, MAX, STATUS, STATUS, AUTO, FREE, flag]);
            assert!(result.unwrap()[1].raised(BASE));
        } else if fail >= 5 {
            assert_eq!(result, Err(UNKNOWN));
        }
    }
}

#[test]
fn hot_or_unexpected_baseline_cannot_arm() {
    let mut hw = Fake::default();
    for s in [
        Sample { temp: 72, ..BASE },
        Sample { gpu: 0, ..BASE },
        Sample { cpu: 4100, ..BASE },
        BASE,
    ] {
        assert!(pulse(&mut hw, s).is_err());
    }
    assert!(!hw.armed);
    let mut blocked = Fake {
        flag: 1,
        blocked: true,
        ..Default::default()
    };
    assert_eq!(pulse(&mut blocked, BASE), Err(CONFLICT));
    assert_eq!(blocked.frames, [Request::Adapter.frame()]);
    assert_eq!(hw.frames, [Request::Adapter.frame()]);
    assert!(!recoverable(&FREE));
    assert!(!recoverable(&Request::Set(Mode::Eco).frame()));
    assert!(!Sample { gpu: 4550, ..BASE }.settled(BASE));
    assert!(!Sample { cpu: 4770, ..BASE }.raised(BASE));
}
