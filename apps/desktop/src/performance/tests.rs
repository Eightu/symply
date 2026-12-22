use super::*;

struct Fake {
    live: Snapshot,
    log: Vec<(&'static str, Mode)>,
    fail_plan: bool,
    fail_set: bool,
    external: Option<Mode>,
    drop_ac: bool,
    linked: bool,
}
fn start(mode: Mode) -> Fake {
    Fake {
        live: expect(
            Context {
                plan: mode,
                preference: Mode::Eco,
                online: true,
            },
            mode,
        ),
        log: vec![],
        fail_plan: false,
        fail_set: false,
        external: None,
        drop_ac: false,
        linked: false,
    }
}
impl Hardware for Fake {
    fn context(&self) -> Result<Context> {
        Ok(self.live.ctx)
    }
    fn snapshot(&mut self) -> Result<Snapshot> {
        Ok(self.live)
    }
    fn plan(&mut self, mode: Mode) -> Result<()> {
        self.log.push(("plan", mode));
        self.live.ctx.plan = mode;
        if self.linked {
            self.live.ec = mode;
        }
        if self.drop_ac {
            self.live.supply = Supply::TypeC;
        }
        if std::mem::take(&mut self.fail_plan) {
            return Err("plan");
        }
        Ok(())
    }
    fn set(&mut self, mode: Mode, cancelled: &dyn Fn() -> bool) -> Result<()> {
        if cancelled() {
            return Err(CANCEL);
        }
        self.log.push(("ec", mode));
        self.live.ec = mode;
        if let Some(other) = self.external {
            self.live.ec = other;
            self.live.ctx.plan = other;
        }
        if std::mem::take(&mut self.fail_set) {
            return Err("set");
        }
        Ok(())
    }
}
#[test]
fn original_modes_round_trip_no_preference_changes() {
    for from in Mode::ALL {
        assert_eq!(Mode::from_apmd(from.apmd() as u32), Ok(from));
        for to in Mode::ALL {
            let mut hw = start(from);
            let old = hw.live;
            let result = change(&mut hw, old, to, &|| false);
            if from == to {
                assert!(result.is_err() && hw.log.is_empty());
                continue;
            }
            assert_eq!(result, Ok(expect(old.ctx, to)));
            assert_eq!(hw.log, [("plan", to), ("ec", to)]);
        }
    }
    assert!(Mode::from_apmd(3).is_err());
    let mut hw = start(Mode::Eco);
    hw.linked = true;
    let old = hw.live;
    change(&mut hw, old, Mode::Balanced, &|| false).unwrap();
    assert_eq!(hw.log, [("plan", Mode::Balanced)]);
}
#[test]
fn restricted_stale_and_cancelled_never_apply() {
    for supply in [Supply::Battery, Supply::TypeC] {
        let mut hw = start(Mode::Eco);
        let old = hw.live;
        hw.live.supply = supply;
        assert!(hw.live.eligible().is_err());
        assert!(change(&mut hw, old, Mode::High, &|| false).is_err());
        assert!(hw.log.is_empty());
    }
    let mut hw = start(Mode::Balanced);
    let old = hw.live;
    assert_eq!(change(&mut hw, old, Mode::High, &|| true), Err(CANCEL));
    hw.live.ctx.plan = Mode::High;
    assert!(hw.live.eligible().is_err());
    assert!(change(&mut hw, old, Mode::High, &|| false).is_err());
    assert!(hw.log.is_empty());
    let mut hw = start(Mode::Eco);
    let old = hw.live;
    hw.drop_ac = true;
    assert_eq!(change(&mut hw, old, Mode::High, &|| false), Err(MANUAL));
    assert_eq!(hw.log, [("plan", Mode::High)]);
}
#[test]
fn partial_write_restores_only_owned_state() {
    let mut hw = start(Mode::Eco);
    let old = hw.live;
    hw.fail_plan = true;
    assert_eq!(change(&mut hw, old, Mode::Balanced, &|| false), Err(FAILED));
    assert_eq!(hw.live, old);
    assert_eq!(hw.log, [("plan", Mode::Balanced), ("plan", Mode::Eco)]);
    hw.fail_set = true;
    assert_eq!(change(&mut hw, old, Mode::High, &|| false), Err(FAILED));
    assert_eq!(hw.live, old);
    hw.external = Some(Mode::High);
    assert_eq!(change(&mut hw, old, Mode::Balanced, &|| false), Err(MANUAL));
    assert_eq!(hw.live.ec, Mode::High);
    let mut hw = start(Mode::High);
    let old = hw.live;
    hw.fail_set = true;
    assert_eq!(change(&mut hw, old, Mode::Eco, &|| false), Err(MANUAL));
    assert!(!hw.log.iter().any(|(_, m)| *m == Mode::High));
}
#[test]
fn no_hardware_when_hidden_simulating_or_unconfirmed() {
    i_slint_backend_testing::init_no_event_loop();
    let app = AppWindow::new().unwrap();
    let stop = bind(&app);
    let s = app.global::<Session>();
    s.set_page(2);
    s.set_mode(0);
    s.invoke_power_request(-1);
    assert!(!s.get_power_busy());
    s.set_foreground(false);
    s.set_mode(1);
    s.invoke_power_request(-1);
    assert!(!s.get_power_busy());
    s.set_foreground(true);
    for request in [-2, 0, 1, 2, 3] {
        s.invoke_power_request(request);
        assert!(!s.get_power_busy());
    }
    stop();
}

#[test]
#[ignore = "explicitly requested SP161 read-only snapshot only"]
fn local_mode_read() {
    let start = std::time::Instant::now();
    let mut hw = Device::open(&|| false).unwrap();
    let snap = hw.snapshot().unwrap();
    println!("{snap:?} {:?}", start.elapsed());
    snap.eligible().unwrap();
}

#[test]
#[ignore = "real SP161 plan and EC change, requires separate explicit opt-in"]
fn local_eco_balanced_roundtrip() {
    assert_eq!(
        std::env::var("SYMPLY_MODE_TRIAL").as_deref(),
        Ok("eco-balanced-eco")
    );
    let mut hw = Device::open(&|| false).unwrap();
    let original = hw.snapshot().unwrap();
    original.eligible().unwrap();
    assert_eq!(original.ec, Mode::Eco);
    assert_eq!(original.ctx.preference, Mode::Eco);
    let started = std::time::Instant::now();
    let outcome = change(&mut hw, original, Mode::Balanced, &|| false);
    let switched = started.elapsed();
    // Do not panic or run a load between the switch and rollback. Restore
    // directly, never reapply Balanced on a return-path failure.
    let restored = if outcome.is_ok() {
        recover(&mut hw, original, Mode::Balanced)
    } else {
        Ok(())
    };
    let final_state = hw.snapshot();
    println!(
        "before={original:?} change={outcome:?} switch={switched:?} recovery={restored:?} final={final_state:?} total={:?}",
        started.elapsed()
    );
    assert_eq!(final_state, Ok(original));
    assert_eq!(restored, Ok(()));
    assert_eq!(outcome, Ok(expect(original.ctx, Mode::Balanced)));
}
