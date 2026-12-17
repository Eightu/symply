//! Offline demo. No sensors, event log or device APIs.
use crate::{Reading, Session};
use slint::{ModelRc, VecModel};
use std::{collections::VecDeque, fmt::Write, rc::Rc};

pub fn model<T: 'static + Clone>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub mode: usize,
    pub curve: [i32; 5],
}
impl Profile {
    pub fn new(mode: usize) -> Self {
        Self {
            mode,
            curve: [
                [15, 20, 32, 55, 90],
                [20, 32, 47, 74, 100],
                [32, 45, 65, 86, 100],
            ][mode],
        }
    }
    pub fn adjust(&mut self, i: usize, delta: i32) {
        let floor = if i > 0 { self.curve[i - 1] } else { 10 };
        let ceil = self.curve.get(i + 1).copied().unwrap_or(100);
        self.curve[i] = (self.curve[i] + delta).clamp(floor, ceil);
    }
    fn rpm(self, cpu: i32) -> i32 {
        let slot = (((cpu - 30) / 15) as usize).min(3);
        let duty = self.curve[slot]
            + (self.curve[slot + 1] - self.curve[slot]) * (cpu - 30 - slot as i32 * 15) / 15;
        500 + duty * 40
    }
}
pub struct Demo {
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
        rpm: p.rpm(cpu),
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
        s.set_custom(self.draft != Profile::new(self.draft.mode));
        s.set_curve(model(self.draft.curve.to_vec()));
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
        d.draft.adjust(1, 80);
        assert_eq!(d.draft.curve[1], 47);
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
