//! Shared mock workload. All coordinates are logical pixels.
mod scene;
pub use scene::*;

pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 676;
pub const TEMPS: [u32; 5] = [30, 45, 60, 75, 90];
const PRESETS: [[u32; 5]; 3] = [
    [15, 20, 32, 55, 90],
    [20, 31, 48, 74, 100],
    [32, 45, 65, 86, 100],
];

#[derive(Clone, Debug, PartialEq)]
pub struct Dashboard {
    pub tick: u32,
    pub mode: usize,
    pub paused: bool,
    pub curve: [u32; 5],
    pub selected: u32,
    drag: Option<usize>,
}

impl Default for Dashboard {
    fn default() -> Self {
        Self {
            tick: 0,
            mode: 1,
            paused: false,
            curve: PRESETS[1],
            selected: 0,
            drag: None,
        }
    }
}

pub const FAN_X: f32 = 663.0;
pub const STEP: f32 = 68.0;
pub const BASE: f32 = 420.0;
pub const SCALE: f32 = 1.28;

impl Dashboard {
    pub fn from_args() -> Self {
        Self {
            paused: std::env::args().any(|s| s == "--paused"),
            ..Default::default()
        }
    }
    pub fn next(&mut self) {
        if !self.paused {
            self.tick = self.tick.wrapping_add(1);
        }
    }
    pub fn point(&self, i: usize) -> [f32; 2] {
        [FAN_X + i as f32 * STEP, BASE - self.curve[i] as f32 * SCALE]
    }
    pub fn press(&mut self, x: f32, y: f32) {
        self.drag = None;
        if (20.0..62.0).contains(&y) {
            if (370.0..628.0).contains(&x) {
                self.mode = ((x - 370.) / 86.) as usize;
                self.curve = PRESETS[self.mode];
            } else if (886.0..970.0).contains(&x) {
                self.paused = !self.paused;
            }
        } else if (874.0..951.0).contains(&x) && (240.0..277.0).contains(&y) {
            self.curve = PRESETS[self.mode];
        } else if (53.0..949.0).contains(&x) && (535.0..608.0).contains(&y) {
            self.selected ^= 1 << ((x - 53.) / 28.) as u32;
        } else {
            self.drag = (0..5).find(|&i| {
                let [px, py] = self.point(i);
                (px - x).hypot(py - y) <= 14.
            });
        }
    }
    pub fn motion(&mut self, y: f32) -> bool {
        let Some(i) = self.drag else { return false };
        let min = if i == 0 { 10 } else { self.curve[i - 1] };
        let max = self.curve.get(i + 1).copied().unwrap_or(100);
        let new = (((BASE - y) / SCALE).round() as u32).clamp(min, max);
        let changed = self.curve[i] != new;
        self.curve[i] = new;
        changed
    }
    pub fn release(&mut self) {
        self.drag = None;
    }

    pub fn sample(&self, age: u32) -> [u32; 3] {
        let t = (self.tick.wrapping_add(120).wrapping_sub(age) % 3600) as f32;
        let wave = |rate: f32| (t * rate).sin();
        let cpu =
            (56. + self.mode as f32 * 5. + 6. * wave(0.19) + 3. * wave(0.61) + 1.8 * wave(1.63))
                .round() as u32;
        let gpu = (42. + self.mode as f32 * 4. + 4.5 * wave(0.23) + 2. * wave(0.72) + wave(1.24))
            .round() as u32;
        let slot = ((cpu - 30) / 15).min(3) as usize;
        let duty =
            self.curve[slot] + (self.curve[slot + 1] - self.curve[slot]) * (cpu - TEMPS[slot]) / 15;
        [cpu, gpu, 500 + duty * 40]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pause_and_core_selection_are_simulated() {
        let mut m = Dashboard::default();
        m.press(900., 39.);
        m.next();
        assert_eq!(m.tick, 0);
        for i in [4, 5] {
            m.press(62. + 28. * i as f32, 550.);
        }
        assert_eq!(m.selected, 0x30);
        m.press(910., 39.);
        m.next();
        assert_eq!(m.tick, 1);
    }

    #[test]
    fn drag_is_bounded_and_can_be_reset() {
        let mut m = Dashboard::default();
        let [x, y] = m.point(2);
        m.press(x, y);
        m.motion(-20.);
        assert_eq!(m.curve[2], 74);
        m.motion(800.);
        assert_eq!(m.curve[2], 31);
        m.release();
        m.press(900., 250.);
        assert_eq!(m.curve, PRESETS[1]);
    }

    #[test]
    fn samples_stay_in_range() {
        let mut m = Dashboard::default();
        for x in [400., 490., 600.] {
            m.press(x, 40.);
            for _ in 0..3600 {
                let [cpu, gpu, rpm] = m.sample(0);
                assert!((30..90).contains(&cpu) && (30..90).contains(&gpu));
                assert!((500..=4500).contains(&rpm));
                m.next();
            }
        }
    }
}
