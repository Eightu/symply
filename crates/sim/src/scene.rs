//! Framework-neutral geometry keeps the three visual workloads comparable.
//! Each frontend draws the primitives with its own text and graphics engine.
use super::*;

const BG: u32 = 0x101419;
const PANEL: u32 = 0x191f27;
const LINE: u32 = 0x2b333e;
const INK: u32 = 0xf0f4fa;
const DIM: u32 = 0xa0adbf;
const MUTED: u32 = 0x8795aa;
const MINT: u32 = 0x62e3c0;
const BLUE: u32 = 0x88aaff;
const GOLD: u32 = 0xf1bb77;

pub type Pos = [f32; 2];
pub struct Tile {
    pub box_xywh: [f32; 4],
    pub r: f32,
    pub color: u32,
}
pub struct Line {
    pub points: Vec<Pos>,
    pub width: f32,
    pub color: u32,
}
pub struct Label {
    pub p: Pos,
    pub value: String,
    pub size: f32,
    pub color: u32,
}
#[derive(Default)]
pub struct Scene {
    pub tiles: Vec<Tile>,
    pub lines: Vec<Line>,
    pub dots: Vec<Tile>,
    pub labels: Vec<Label>,
}

impl Scene {
    fn rect(&mut self, box_xywh: [f32; 4], r: f32, color: u32) {
        self.tiles.push(Tile { box_xywh, r, color });
    }
    fn dot(&mut self, [x, y]: Pos, r: f32, color: u32) {
        self.dots.push(Tile {
            box_xywh: [x - r, y - r, 2. * r, 2. * r],
            r,
            color,
        });
    }
    fn text(&mut self, x: f32, y: f32, size: f32, color: u32, value: impl ToString) {
        self.labels.push(Label {
            p: [x, y],
            value: value.to_string(),
            size,
            color,
        });
    }
    fn line(&mut self, points: impl IntoIterator<Item = Pos>, width: f32, color: u32) {
        self.lines.push(Line {
            points: points.into_iter().collect(),
            width,
            color,
        });
    }
    fn panel(&mut self, [x, y, w, h]: [f32; 4]) {
        self.rect([x, y, w, h], 16., LINE);
        self.rect([x + 1., y + 1., w - 2., h - 2.], 15., PANEL);
    }
}

impl Dashboard {
    pub fn scene(&self) -> Scene {
        let mut s = Scene::default();
        s.rect([0., 0., WIDTH as f32, HEIGHT as f32], 0., BG);
        s.rect([30., 24., 34., 34.], 10., MINT);
        s.line(
            [
                [55., 33.],
                [43., 33.],
                [39., 37.],
                [43., 41.],
                [51., 41.],
                [55., 45.],
                [51., 49.],
                [39., 49.],
            ],
            3.,
            BG,
        );
        s.text(76., 40., 25., INK, "Symply");
        s.rect([370., 20., 258., 42.], 12., PANEL);
        for (i, label) in ["静音", "均衡", "性能"].iter().enumerate() {
            let x = 370. + 86. * i as f32;
            let active = i == self.mode;
            if active {
                s.rect([x + 3., 23., 80., 36.], 10., 0x29473f);
            }
            s.text(x + 28., 40., 15., if active { MINT } else { DIM }, label);
        }
        s.dot([789., 41.], 4., if self.paused { GOLD } else { MINT });
        s.text(802., 40., 14., DIM, "模拟数据");
        s.rect([886., 23., 84., 36.], 10., LINE);
        s.text(
            913.,
            40.,
            14.,
            INK,
            if self.paused { "继续" } else { "暂停" },
        );

        let data: Vec<_> = (0..=60).rev().map(|age| self.sample(age)).collect();
        let colors = [MINT, BLUE, GOLD];
        let current = data[60];
        for (i, label) in ["CPU 温度", "GPU 温度", "风扇转速"].iter().enumerate() {
            let x = 30. + 318. * i as f32;
            s.panel([x, 82., 304., 130.]);
            s.text(x + 21., 111., 15., DIM, label);
            s.text(x + 20., 162., 40., INK, current[i]);
            s.text(
                x + if i == 2 { 123. } else { 77. },
                170.,
                15.,
                colors[i],
                if i == 2 { "RPM" } else { "°C" },
            );
            let series = &data[36..];
            let lo = series.iter().map(|v| v[i]).min().unwrap();
            let range = (series.iter().map(|v| v[i]).max().unwrap() - lo).max(1);
            let trace: Vec<_> = series
                .iter()
                .enumerate()
                .map(|(k, v)| {
                    [
                        x + 171. + k as f32 * 4.6,
                        178. - (v[i] - lo) as f32 * 39. / range as f32,
                    ]
                })
                .collect();
            s.dot(trace[24], 3., colors[i]);
            s.line(trace, 2., colors[i]);
        }

        s.panel([30., 228., 542., 242.]);
        s.text(52., 258., 18., INK, "温度趋势");
        s.dot([414., 259.], 4., MINT);
        s.text(426., 258., 14., DIM, "CPU");
        s.dot([485., 259.], 4., BLUE);
        s.text(497., 258., 14., DIM, "GPU");
        s.panel([588., 228., 382., 242.]);
        s.text(610., 258., 18., INK, "风扇曲线");
        s.text(702., 259., 13., MUTED, "拖动节点");
        s.text(917., 258., 14., MINT, "重置");
        for i in 0..=4 {
            let y = BASE - i as f32 * 32.;
            s.text(52., y, 12., MUTED, format!("{}°", 30 + i * 15));
            s.rect([84., y, 462., 1.], 0., LINE);
            s.text(610., y, 12., MUTED, format!("{}%", i * 25));
            s.rect([FAN_X, y, STEP * 4., 1.], 0., LINE);
        }
        for (i, label) in ["60 秒前", "45", "30", "15", "现在"].iter().enumerate() {
            s.text(84. + i as f32 * 108., 444., 12., MUTED, label);
        }
        for (i, color) in colors.iter().take(2).enumerate() {
            let trace: Vec<_> = data
                .iter()
                .enumerate()
                .map(|(k, v)| {
                    [
                        84. + k as f32 * 462. / 60.,
                        BASE - (v[i] - 30) as f32 * 128. / 60.,
                    ]
                })
                .collect();
            s.dot(trace[60], 4., *color);
            s.line(trace, 2.4, *color);
        }
        s.line((0..5).map(|i| self.point(i)), 2.5, GOLD);
        for (i, temp) in TEMPS.iter().enumerate() {
            let pt = self.point(i);
            s.dot(pt, 6., GOLD);
            s.dot(pt, 3., PANEL);
            s.text(pt[0] - 9., 444., 12., MUTED, format!("{temp}°"));
        }

        s.panel([30., 486., 940., 148.]);
        s.text(52., 514., 18., INK, "核心负载");
        s.text(146., 515., 13., MUTED, "32 个逻辑处理器");
        s.text(
            743.,
            515.,
            13.,
            DIM,
            format!("点选模拟规避    已选择 {} / 32", self.selected.count_ones()),
        );
        for i in 0..32 {
            let x = 53. + 28. * i as f32;
            let p_core = i < 16;
            let h = 8.
                + (0.5 + 0.5 * (i as f32 * 7.53 + self.tick as f32 * 0.51).sin())
                    * if p_core { 36. } else { 19. };
            let marked = self.selected & (1 << i) != 0;
            let color = if marked {
                GOLD
            } else if p_core {
                MINT
            } else {
                BLUE
            };
            s.rect(
                [x, 540., 21., 46.],
                5.,
                if marked { 0x645038 } else { LINE },
            );
            s.rect([x, 586. - h, 21., h], 4., color);
            s.text(
                x + if i < 10 { 7. } else { 4. },
                604.,
                12.,
                if marked { GOLD } else { DIM },
                i,
            );
        }
        s.text(32., 654., 12., MUTED, "SYMPLY    /    UI STUDY    01");
        s.text(784., 654., 12., MUTED, "仅模拟演示 · 不更改硬件设置");
        s
    }
}
