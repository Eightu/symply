//! Offline demo. No sensors, event log or device APIs.
use crate::{
    AppWindow,
    telemetry::{Event, model},
};
use crate::{
    Reading, Session,
    cooling::{self, Plan, Plans},
};
use slint::{ComponentHandle, TimerMode};
use std::{cell::RefCell, time::Duration};
use std::{collections::VecDeque, fmt::Write, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub mode: usize,
    pub fan: Plan,
}
impl Profile {
    pub fn new(mode: usize) -> Self {
        Self {
            mode,
            fan: cooling::defaults()[mode],
        }
    }
    fn rpm(self, cpu: i32, gpu: i32) -> i32 {
        if let Some(duty) = self.fan.target(0, cpu).max(self.fan.target(1, gpu)) {
            return 500 + duty * 40;
        }
        // Synthetic automatic response. No OEM curve or calibrated RPM implied.
        let curve = [
            [15, 20, 32, 55, 90],
            [20, 32, 47, 74, 100],
            [32, 45, 65, 86, 100],
        ][self.mode];
        let slot = (((cpu - 30) / 15) as usize).min(3);
        let duty =
            curve[slot] + (curve[slot + 1] - curve[slot]) * (cpu - 30 - slot as i32 * 15) / 15;
        500 + duty * 40
    }
}
pub struct Demo {
    plans: Plans,
    pub current: Profile,
    pub draft: Profile,
    pub previous: Option<Profile>,
    tick: u64,
    history: VecDeque<Reading>,
}
impl Default for Demo {
    fn default() -> Self {
        let current = Profile::new(1);
        Self {
            plans: cooling::defaults(),
            current,
            draft: current,
            previous: None,
            tick: 60,
            history: (0..=60).map(|n| sample(n, current)).collect(),
        }
    }
}
fn sample(tick: u64, p: Profile) -> Reading {
    // Two smooth workload peaks every minute plus short, deterministic fluctuations.
    let t = (tick % 3600) as f32;
    let phase = (t - 60.) * std::f32::consts::TAU / 30.;
    let shift = p.mode as i32 - 1;
    let cpu = 56
        + shift * 5
        + (10. * phase.sin().powi(2) + 3. * (phase * 1.6).sin() + 1.7 * ((t - 60.) * 2.23).sin())
            .round() as i32;
    let gpu = 46
        + shift * 4
        + (6. * (phase - 0.35).sin().powi(2) + (t * 1.57).sin() - 0.7).round() as i32;
    let power = (284 + (cpu - 56) * 13 + shift * 45) as f32 / 10.;
    Reading {
        cpu,
        gpu,
        power,
        watts: format!("{power:.1}").into(),
        rpm: p.rpm(cpu, gpu),
    }
}

impl Demo {
    pub fn advance(&mut self, seconds: u64) {
        let end = self.tick + seconds;
        for t in (self.tick + 1).max(end.saturating_sub(60))..=end {
            self.history.pop_front();
            self.history.push_back(sample(t, self.current));
        }
        self.tick = end;
    }
    pub fn apply(&mut self) {
        self.previous = Some(self.current);
        self.current = self.draft;
        *self.history.back_mut().unwrap() = sample(self.tick, self.current);
    }
    pub fn sync_profile(&self, s: &Session) {
        s.set_applied(self.current.mode as i32);
        s.set_can_restore(self.previous.is_some());
        s.set_draft(self.draft.mode as i32);
        s.set_changed_profile(self.current != self.draft);
        s.set_demo_kind(self.draft.fan.strategy as i32);
        s.set_confirm_apply(false);
    }
    pub fn render(&self, s: &Session) {
        let mut cpu = String::new();
        let mut gpu = String::new();
        for (i, sample) in self.history.iter().enumerate() {
            let x = i * 10;
            let y = match s.get_metric() {
                2 => 180. - sample.power * 2.25,
                3 => 180. - sample.rpm as f32 * 0.036,
                _ => ((90 - sample.cpu) * 3) as f32,
            };
            let op = if i == 0 { 'M' } else { 'L' };
            write!(cpu, "{op}{x} {y:.1} ").unwrap();
            if i > 0 {
                let from = (90 - self.history[i - 1].gpu) * 3;
                let to = (90 - sample.gpu) * 3;
                write!(
                    gpu,
                    "M{} {from} L{} {:.1} ",
                    x - 10,
                    x - 4,
                    from as f32 + 0.6 * (to - from) as f32
                )
                .unwrap();
            }
        }
        s.set_history(model(self.history.iter().cloned().collect()));
        s.set_trace(cpu.into());
        s.set_dashed(gpu.into());
        let tick = self.tick % 3600;
        s.set_loads(model(
            (0..32)
                .map(|i| {
                    let wave = (tick as f32 * 0.42 + i as f32 * 1.41).sin();
                    (11 + (i * i * 11 + i * 3) % 26
                        + ((wave + 1.) * 12.) as i32
                        + 6 * self.current.mode as i32)
                        .min(100)
                })
                .collect(),
        ));
    }
}

pub fn bind(app: &AppWindow, timer: &Rc<slint::Timer>) {
    let s = app.global::<Session>();
    let demo = Rc::new(RefCell::new(Demo::default()));
    let saved = demo.clone();
    cooling::bind(app, move |s, plans, mode| {
        let mut d = saved.borrow_mut();
        d.plans = plans;
        d.draft = Profile {
            mode,
            fan: plans[mode],
        };
        d.sync_profile(s);
    });
    demo.borrow().sync_profile(&s);
    demo.borrow().render(&s);

    let w = app.as_weak();
    let state = demo.clone();
    timer.start(
        TimerMode::Repeated,
        Duration::from_secs(s.get_interval() as u64),
        move || {
            let Some(app) = w.upgrade() else { return };
            let s = app.global::<Session>();
            if s.get_live() {
                return;
            }
            let mut d = state.borrow_mut();
            d.advance(s.get_interval() as u64);
            if s.get_page() == 0 {
                d.render(&s);
            }
        },
    );
    if s.get_paused() {
        timer.stop();
    }
    let w = app.as_weak();
    let t = timer.clone();
    s.on_toggle_pause(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_live() {
            return;
        }
        s.set_paused(!s.get_paused());
        if s.get_paused() {
            t.stop()
        } else {
            t.restart()
        }
    });
    let w = app.as_weak();
    let state = demo.clone();
    s.on_chart(move |metric| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_live() {
            return;
        }
        s.set_metric(metric);
        s.set_inspecting(-1);
        state.borrow().render(&s);
    });
    let w = app.as_weak();
    let edit = move |op: fn(&mut Demo, usize, i32), i: usize, value: i32| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_live() {
            return;
        }
        let mut d = demo.borrow_mut();
        op(&mut d, i, value);
        d.sync_profile(&s);
        s.set_message("".into());
        if !s.get_changed_profile() {
            d.render(&s);
        }
    };
    let preset = edit.clone();
    s.on_preset(move |mode| {
        preset(
            |d, m, _| {
                d.draft = Profile {
                    mode: m,
                    fan: d.plans[m],
                }
            },
            mode as usize,
            0,
        )
    });
    let discard = edit.clone();
    s.on_discard(move || discard(|d, _, _| d.draft = d.current, 0, 0));
    let restore = edit.clone();
    s.on_restore(move || restore(|d, _, _| d.draft = d.previous.unwrap_or(d.current), 0, 0));
    let w = app.as_weak();
    s.on_apply_profile(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_live() {
            return;
        }
        if s.get_changed_profile() && s.get_confirm_apply() {
            edit(|d, _, _| d.apply(), 0, 0);
            s.set_message("已应用到模拟设备".into());
        }
    });
}

pub fn events() -> Vec<Event> {
    [
        (
            "14:32:08",
            "处理器",
            19,
            Some(4),
            102,
            "模拟处理器事件",
            1672,
        ),
        (
            "09:16:42",
            "处理器",
            19,
            Some(5),
            99,
            "模拟处理器事件",
            20598,
        ),
        (
            "3 天前 11:03",
            "设备",
            17,
            None,
            98,
            "PCI Express 设备记录",
            273420,
        ),
    ]
    .into_iter()
    .map(|(clock, source, id, apic, record, detail, age)| Event {
        clock: clock.to_owned(),
        source,
        severity: "已更正",
        id,
        apic,
        record,
        detail: detail.to_owned(),
        time: DEMO_NOW - age,
    })
    .collect()
}

pub const DEMO_NOW: i64 = 7 * 86400;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_design_snapshot() {
        let d = Demo::default();
        let r = d.history.back().unwrap();
        assert_eq!((r.cpu, r.gpu, r.rpm), (56, 46, 2220));
        assert_eq!(r.watts.as_str(), "28.4");
    }
    #[test]
    fn drafts_are_reversible() {
        let mut d = Demo::default();
        let orig = d.current;
        d.draft.fan.strategy = cooling::Strategy::Maximum;
        assert_eq!(d.draft.rpm(50, 40), 4500);
        assert_eq!(d.current, orig);
        d.apply();
        d.draft = d.previous.unwrap();
        d.apply();
        assert_eq!(d.current, orig);
    }
    #[test]
    fn history_recovers_after_a_gap() {
        let mut d = Demo::default();
        d.advance(200);
        assert_eq!(d.history.len(), 61);
        assert_eq!(d.history[0].cpu, sample(200, d.current).cpu);
    }
}
