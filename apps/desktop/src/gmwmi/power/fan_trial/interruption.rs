//! Only the disposable worker can exit early. Its supervisor waits for
//! independent evidence from both the worker and its recovery agent.
use super::*;

const WORKER: &str = "gmwmi::power::fan_trial::interruption::worker";
const LIVE: &str = "sp161-zero-worker";
const MOCK: &str = "synthetic-zero-worker";
const INTERRUPTED: i32 = 86;

fn observe_rise(hw: &mut impl Port) -> Result<(Sample, Sample)> {
    // Enrolment happened at OMCC=0 before even the first status query.
    let first = sample(hw)?;
    first.baseline()?;
    flags(hw, 1)?;
    hw.pause(2);
    let base = sample(hw)?;
    base.baseline()?;
    if !base.settled(first) {
        return Err(NOT_SAFE);
    }
    flags(hw, 1)?;
    if hw.exchange(MAX)? != MAX {
        return Err(INVALID);
    }
    hw.pause(7);
    let raised = sample(hw)?;
    if !raised.raised(base) {
        return Err("both fan speeds must rise before interruption");
    }
    Ok((base, raised))
}

fn interrupt(hw: &mut impl Port) -> Result<()> {
    let (base, high) = observe_rise(hw)?;
    println!(
        "fan-worker pid={} baseline={} {} temp={} {} raised={} {} temp={} {}",
        std::process::id(),
        base.cpu,
        base.gpu,
        base.temp,
        base.graphics,
        high.cpu,
        high.gpu,
        high.temp,
        high.graphics
    );
    std::io::stdout().flush().map_err(|_| UNKNOWN)?;
    // Deliberately skip Rust destructors, disarming and normal release.
    // No other process is targeted. The OS closes the anonymous pipe.
    std::process::exit(INTERRUPTED)
}

fn zero_lab() -> Result<(Lab, Snapshot)> {
    let (hw, original) = preflight()?;
    let mut lab = Lab {
        device: hw,
        ctx: original.ctx,
        watchdog: guard::Watch::default(),
        attempted: false,
    };
    flags(&mut lab, 0)?;
    Ok((lab, original))
}

#[test]
#[ignore = "private worker, must run under the trial supervisor"]
fn worker() {
    // A secret is not required. Demand an explicit test role plus an
    // enrolment byte from the supervisor, never just a test name.
    use std::io::Read;
    let token = std::env::var(TRIAL).unwrap_or_default();
    if !matches!(token.as_str(), LIVE | MOCK) {
        return;
    }
    let mut handshake = [0; 1];
    std::io::stdin().read_exact(&mut handshake).unwrap();
    assert_eq!(handshake, [b'Z']);
    if token == LIVE {
        let (mut lab, _) = zero_lab().unwrap();
        lab.watchdog = guard::Watch::start(true).unwrap();
        flags(&mut lab, 0).unwrap();
        lab.watchdog.arm_zero().unwrap();
        assert!(lab.watchdog.ready());
        println!("fan-worker zero lease active");
        // On a precondition error, close the same pipe; the agent must
        // still undo an RPM read's side effect even if MAX wasn't sent.
        interrupt(&mut lab).unwrap();
    } else {
        let mut guard = guard::Watch::start(false).unwrap();
        guard.arm_zero().unwrap();
        let mut hw = Fake {
            armed: guard.ready(),
            ..Default::default()
        };
        println!("fan-worker zero lease active");
        interrupt(&mut hw).unwrap();
    }
}

fn supervise(real: bool) -> Result<std::process::Output> {
    let mut child = Command::new(std::env::current_exe().map_err(|_| NOT_SAFE)?)
        .args(["--exact", WORKER, "--ignored", "--nocapture"])
        .env(TRIAL, if real { LIVE } else { MOCK })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| NOT_SAFE)?;
    child
        .stdin
        .take()
        .ok_or(NOT_SAFE)?
        .write_all(b"Z")
        .map_err(|_| NOT_SAFE)?;
    // stderr is inherited by the agent and must also reach EOF.
    let output = child.wait_with_output().map_err(|_| UNKNOWN)?;
    println!(
        "worker exit={:?}\n{}{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

fn evidence(out: &std::process::Output) -> Result<Sample> {
    if out.status.code() != Some(INTERRUPTED) {
        return Err("worker did not reach the interruption point");
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let guard = stderr
        .lines()
        .find(|l| l.starts_with("fan-guard pid="))
        .ok_or(UNKNOWN)?;
    if !guard.contains(" eof=true status-to-zero=true ") {
        return Err(UNKNOWN);
    }
    let (_, values) = stdout.split_once(" baseline=").ok_or(INVALID)?;
    let mut it = values.split_whitespace();
    let mut next = || it.next().and_then(|v| v.parse::<u32>().ok()).ok_or(INVALID);
    let base = Sample {
        cpu: next()?,
        gpu: next()?,
        temp: 0,
        graphics: 0,
    };
    base.baseline()?;
    Ok(base)
}

#[test]
fn disposable_worker_exits_without_running_cleanup() {
    let output = supervise(false).unwrap();
    let base = evidence(&output).unwrap();
    assert_eq!((base.cpu, base.gpu), (BASE.cpu, BASE.gpu));
    let mut missing = output;
    missing.stderr.clear();
    assert!(evidence(&missing).is_err());
}

#[test]
fn zero_lease_covers_sampling_and_refuses_foreign_commands() {
    let mut hw = Fake {
        armed: true,
        ..Default::default()
    };
    let (base, high) = observe_rise(&mut hw).unwrap();
    assert!(high.raised(base));
    assert_eq!(
        hw.frames,
        [
            STATUS,
            Request::Adapter.frame(),
            STATUS,
            Request::Adapter.frame(),
            MAX,
            STATUS
        ]
    );
    for last in [flag_reply(1), MAX, AUTO] {
        hw.frames.clear();
        guard::recover_zero(last, &mut hw).unwrap();
        assert_eq!(hw.frames, [AUTO, FREE, Request::Adapter.frame()]);
    }
    hw.frames.clear();
    guard::recover_zero(flag_reply(0), &mut hw).unwrap();
    assert_eq!(
        guard::recover_zero(Request::Set(Mode::High).frame(), &mut hw),
        Err(CONFLICT)
    );
    assert!(hw.frames.is_empty());
    for fail in 1..=4 {
        let mut hw = Fake {
            armed: true,
            fail: Some(fail),
            ..Default::default()
        };
        assert!(observe_rise(&mut hw).is_err());
        assert!(!hw.attempted());
    }
}

#[test]
#[ignore = "real SP161 zero-start, single max pulse, test-worker exit and release"]
fn local_zero_interruption() {
    assert_eq!(
        std::env::var(TRIAL).as_deref(),
        Ok("sp161-zero-interrupt-once")
    );
    let (mut lab, original) = zero_lab().unwrap();
    println!("verified initial OMCC=0, eco, AC");
    let out = supervise(true).unwrap();
    let last = lab.device.meter.mailbox().unwrap();
    if last != flag_reply(0) {
        // Never count a supervisor rescue as successful independent recovery.
        if String::from_utf8_lossy(&out.stdout).contains("fan-worker zero lease active") {
            lab.device.last = last;
            guard::recover_zero(last, &mut lab).unwrap();
        }
        panic!("independent return to zero not confirmed");
    }
    let base = evidence(&out).unwrap();
    let (post, end) = verify_return(&mut lab, original).unwrap();
    assert!(
        post.settled(base) && end.settled(base),
        "RPM did not return to baseline"
    );
}
