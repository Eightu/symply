use super::*;

fn sample_frame(cpu: u32, gpu: u32) -> [u8; 32] {
    let mut data = STATUS;
    data[4] = 61;
    data[8] = 51;
    data[12..16].copy_from_slice(&cpu.to_le_bytes());
    data[16..20].copy_from_slice(&gpu.to_le_bytes());
    data
}

struct Fake {
    frames: Vec<[u8; 32]>,
    reply: [u8; 32],
    flag: u8,
    stop: bool,
}
impl Fake {
    fn new() -> Self {
        Self {
            frames: vec![],
            reply: sample_frame(4050, 3940),
            flag: 1,
            stop: false,
        }
    }
}
impl Wire for Fake {
    fn exchange(&mut self, frame: [u8; 32]) -> Result<[u8; 32]> {
        self.frames.push(frame);
        if frame == STATUS {
            return Ok(if self.frames.len() == 1 {
                sample_frame(2400, 2300)
            } else {
                self.reply
            });
        }
        if frame == Request::Adapter.frame() {
            return Ok(flag_reply(self.flag));
        }
        if frame == AUTO {
            self.flag = 0;
        }
        Ok(frame)
    }
}
impl Running for Fake {
    fn hold(&mut self, seconds: u64) -> Result<()> {
        match seconds {
            7 if !self.stop => Ok(()),
            7 | 5 => Err(STOP),
            _ => panic!(),
        }
    }
}

#[test]
fn one_request_then_passive_hold_and_verified_return() {
    let mut port = Fake::new();
    let verified = std::cell::Cell::new(false);
    assert_eq!(
        drive(&mut port, &|u| if let Update::Running(a, b) = u {
            assert_eq!((a, b), (4050, 3940));
            verified.set(true)
        }),
        Err(STOP)
    );
    assert!(verified.get());
    release(&mut port).unwrap();
    assert_eq!(
        port.frames,
        [
            STATUS,
            Request::Adapter.frame(),
            MAX,
            STATUS,
            AUTO,
            FREE,
            Request::Adapter.frame()
        ]
    );
}

#[test]
fn refuse_bad_flags_cancel_early_and_require_both_fans() {
    let mut port = Fake::new();
    port.flag = 0;
    assert!(drive(&mut port, &|_| panic!()).is_err());
    assert_eq!(port.frames, [STATUS, Request::Adapter.frame()]);
    let mut port = Fake::new();
    port.stop = true;
    assert_eq!(drive(&mut port, &|_| {}), Err(STOP));
    assert_eq!(port.frames.last(), Some(&MAX));
    for reply in [sample_frame(4100, 2400), sample_frame(0, 4100), [0; 32]] {
        let mut port = Fake::new();
        port.reply = reply;
        assert!(drive(&mut port, &|u| assert!(matches!(u, Update::Starting))).is_err());
        assert_eq!(port.frames.len(), 4);
    }
}

#[test]
fn handback_respects_ownership_and_interrupted_baseline() {
    let frame = sample_frame(3990, 4010);
    for initial in [0, 1] {
        assert_eq!(
            needs_release(flag_reply(initial), initial, false, None),
            Ok(false)
        );
        assert_eq!(needs_release(MAX, initial, true, None), Ok(true));
        assert_eq!(needs_release(frame, initial, true, Some(frame)), Ok(true));
        for foreign in [
            sample_frame(3990, 4011),
            flag_reply(1),
            FREE,
            MAX,
            AUTO,
            Request::Set(Mode::Eco).frame(),
        ] {
            assert_eq!(
                needs_release(foreign, initial, true, Some(frame)),
                Err(CONTESTED)
            );
        }
    }
    assert_eq!(needs_release(flag_reply(1), 0, false, None), Ok(true));
    assert_eq!(needs_release(MAX, 0, false, None), Err(CONTESTED));
}

#[test]
fn only_the_matching_ac_profile_is_eligible() {
    let mut s = Snapshot {
        ec: Mode::Eco,
        supply: Supply::Ac,
        ctx: Context {
            plan: Mode::Eco,
            preference: Mode::Eco,
            online: true,
        },
    };
    assert!(eligible(s, Mode::Eco).is_ok());
    assert!(eligible(s, Mode::ALL[1]).is_err());
    s.ctx.plan = Mode::ALL[1];
    assert!(eligible(s, Mode::Eco).is_err());
    s.ctx.plan = Mode::Eco;
    for supply in [Supply::Battery, Supply::TypeC] {
        s.supply = supply;
        assert!(eligible(s, Mode::Eco).is_err());
    }
}

#[test]
fn dead_ui_or_stop_cancels_before_another_command() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut input = Input {
        rx,
        last: Instant::now(),
    };
    tx.send(Command::Beat).unwrap();
    assert!(input.check().is_ok());
    tx.send(Command::Stop).unwrap();
    assert_eq!(input.check(), Err(STOP));
    input.last -= Duration::from_secs(7);
    assert_eq!(input.check(), Err(STOP));
    input.last = Instant::now();
    drop(tx);
    assert_eq!(input.check(), Err(STOP));
}
