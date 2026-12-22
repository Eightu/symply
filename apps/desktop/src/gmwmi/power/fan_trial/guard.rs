//! Independent recovery during the short test lease. Only the ignored
//! instrumented test binary can enter this protocol.
use super::*;
use std::io::{BufReader, Read};
use std::process::ChildStdin;
use std::sync::mpsc::Receiver;
const ERROR: &str = "recovery agent unavailable";
const CHILD: &str = "gmwmi::power::fan_trial::guard::agent";
const LIVE: &str = "sp161-guard";
const MOCK: &str = "synthetic-guard";

#[derive(Default)]
pub(super) struct Watch {
    child: Option<Child>,
    input: Option<ChildStdin>,
    replies: Option<Receiver<String>>,
    armed: Option<Instant>,
    zero_start: bool,
}
impl Watch {
    pub(super) fn start(real: bool) -> Result<Self> {
        let mut child = Command::new(std::env::current_exe().map_err(|_| ERROR)?)
            .args(["--exact", CHILD, "--ignored", "--nocapture"])
            .env(TRIAL, if real { LIVE } else { MOCK })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|_| ERROR)?;
        let output = child.stdout.take().ok_or(ERROR)?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Some((_, tag)) = line.split_once("guardian=") {
                    let _ = tx.send(tag.trim().to_owned());
                }
            }
        });
        let watch = Self {
            input: child.stdin.take(),
            child: Some(child),
            replies: Some(rx),
            armed: None,
            zero_start: false,
        };
        watch.expect("ready")?;
        Ok(watch)
    }
    fn expect(&self, tag: &str) -> Result<()> {
        let msg = self
            .replies
            .as_ref()
            .ok_or(ERROR)?
            .recv_timeout(Duration::from_secs(12))
            .map_err(|_| ERROR)?;
        if msg != tag {
            return Err(ERROR);
        }
        Ok(())
    }
    fn send(&mut self, byte: u8) -> Result<()> {
        self.input
            .as_mut()
            .ok_or(ERROR)?
            .write_all(&[byte])
            .map_err(|_| ERROR)
    }
    pub(super) fn arm(&mut self) -> Result<()> {
        self.enroll(false)
    }
    pub(super) fn arm_zero(&mut self) -> Result<()> {
        self.enroll(true)
    }
    fn enroll(&mut self, zero: bool) -> Result<()> {
        let start = Instant::now();
        self.send(if zero { b'Z' } else { b'A' })?;
        self.expect("armed")?;
        self.zero_start = zero;
        self.armed = Some(start);
        Ok(())
    }
    pub(super) fn ready(&mut self) -> bool {
        self.armed
            .is_some_and(|t| t.elapsed() < Duration::from_secs(if self.zero_start { 5 } else { 1 }))
            && self
                .child
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
    pub(super) fn finish(&mut self, clean: bool) -> Result<bool> {
        if clean && self.armed.is_some() {
            self.send(b'D')?;
        }
        drop(self.input.take());
        let status = self
            .child
            .as_mut()
            .ok_or(ERROR)?
            .wait()
            .map_err(|_| ERROR)?;
        if !status.success() {
            return Err(UNKNOWN);
        }
        if self.armed.is_some() {
            self.expect(if clean { "disarmed" } else { "fallback" })?;
        }
        Ok(clean)
    }
}

fn fallback(decision: &std::result::Result<u8, mpsc::RecvTimeoutError>) -> bool {
    !matches!(decision, Ok(b'D'))
}

fn recover(last: [u8; 32], hw: &mut impl Port) -> Result<()> {
    if recoverable(&last) {
        release(hw)
    } else if last == FREE || last == flag_reply(0) || last == flag_reply(1) {
        // Already released or still at the pre-write flag check. No takeover.
        Ok(())
    } else {
        Err(CONFLICT)
    }
}

// A zero-start lease covers the first RPM query too. If its readback
// latched OMCC but the worker died before MAX, return to the initial zero.
pub(super) fn recover_zero(last: [u8; 32], hw: &mut impl Port) -> Result<()> {
    if last == flag_reply(1) {
        release(hw)
    } else {
        recover(last, hw)
    }
}

fn signal(tag: &str) {
    println!("guardian={tag}");
    let _ = std::io::stdout().flush();
}
#[test]
#[ignore = "internal child only; synthetic unless explicitly enrolled"]
fn agent() {
    let token = std::env::var(TRIAL).unwrap_or_default();
    let mut device = match token.as_str() {
        LIVE => Some(Device::open(&|| false).unwrap()),
        MOCK => None,
        _ => return,
    };
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for byte in std::io::stdin()
            .lock()
            .bytes()
            .take(2)
            .map_while(std::result::Result::ok)
        {
            if tx.send(byte).is_err() {
                break;
            }
        }
    });
    signal("ready");
    let zero = match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(b'Z') => true,
        Ok(b'A') => false,
        _ => return,
    };
    if zero && let Some(hw) = &device {
        assert_eq!(hw.last, flag_reply(0));
        assert!(hw.context().is_ok());
    }
    signal("armed");
    let decision = rx.recv_timeout(Duration::from_secs(17));
    if !fallback(&decision) {
        signal("disarmed");
        return;
    }
    let disconnected = matches!(decision, Err(mpsc::RecvTimeoutError::Disconnected));
    let start = Instant::now();
    let mut evidence = false;
    if let Some(mut hw) = device.take() {
        let last = hw.meter.mailbox().unwrap();
        hw.last = last;
        let mut port = Lab {
            device: hw,
            ctx: Context {
                plan: Mode::Eco,
                preference: Mode::Eco,
                online: true,
            },
            watchdog: Watch::default(),
            attempted: true,
        };
        if zero {
            recover_zero(last, &mut port).unwrap();
            evidence = Sample::decode(&last).is_ok() && port.device.last == flag_reply(0);
        } else {
            recover(last, &mut port).unwrap();
        }
    } else {
        let mut hw = Fake {
            flag: 1,
            ..Default::default()
        };
        if zero {
            let last = hw.exchange(STATUS).unwrap();
            hw.frames.clear();
            recover_zero(last, &mut hw).unwrap();
            evidence = hw.flag == 0;
        } else {
            recover(MAX, &mut hw).unwrap();
        }
        assert_eq!(hw.frames, [AUTO, FREE, Request::Adapter.frame()]);
        assert_eq!(hw.flag, 0);
    }
    if zero {
        // The worker has gone away, so its stdout pipe has no reader.
        // The test supervisor keeps a separate stderr pipe open.
        eprintln!(
            "fan-guard pid={} eof={disconnected} status-to-zero={evidence} elapsed_ms={}",
            std::process::id(),
            start.elapsed().as_millis()
        );
        std::process::exit(if disconnected && evidence { 0 } else { 1 });
    }
    signal("fallback");
}

#[test]
fn watchdog_disarms_or_handles_pipe_loss_without_hardware() {
    for clean in [true, false] {
        let mut guard = Watch::start(false).unwrap();
        guard.arm().unwrap();
        assert!(guard.ready());
        assert_eq!(guard.finish(clean), Ok(clean));
    }
    assert!(fallback(&Err(mpsc::RecvTimeoutError::Timeout)));
}

#[test]
fn guard_distinguishes_incomplete_release_from_foreign_activity() {
    let mut hw = Fake::default();
    for last in [FREE, flag_reply(0), flag_reply(1)] {
        recover(last, &mut hw).unwrap();
    }
    assert_eq!(
        recover(Request::Set(Mode::Eco).frame(), &mut hw),
        Err(CONFLICT)
    );
    assert!(hw.frames.is_empty());
    let sample = hw.exchange(STATUS).unwrap();
    for last in [MAX, sample, AUTO] {
        hw.frames.clear();
        recover(last, &mut hw).unwrap();
        assert_eq!(hw.frames, [AUTO, FREE, Request::Adapter.frame()]);
    }
    hw.frames.clear();
    hw.fail = Some(2);
    assert_eq!(recover(MAX, &mut hw), Err(UNKNOWN));
}
