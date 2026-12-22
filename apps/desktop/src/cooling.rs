//! Per-mode fan plans. No device, sampling, or process-control APIs.
//! These values are for preview only, never evidence of EC state.
use crate::{AppWindow, Session, telemetry::model};
use slint::{ComponentHandle, Model};
use std::{
    cell::RefCell,
    fs,
    io::{self, Write},
    path::Path,
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    Auto,
    Maximum,
    Manual,
}
const KINDS: [Strategy; 3] = [Strategy::Auto, Strategy::Maximum, Strategy::Manual];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub strategy: Strategy,
    curves: [[i32; 5]; 2],
}
pub type Plans = [Plan; 3];

pub fn defaults() -> Plans {
    [
        [25, 35, 50, 75, 100],
        [30, 42, 60, 82, 100],
        [40, 55, 72, 90, 100],
    ]
    .map(|curve| Plan {
        strategy: Strategy::Auto,
        curves: [curve; 2],
    })
}

impl Plan {
    fn adjust(&mut self, channel: usize, point: usize, delta: i32) {
        if self.strategy != Strategy::Manual || point >= 4 {
            return;
        }
        let Some(row) = self.curves.get_mut(channel) else {
            return;
        };
        let floor = if point == 0 { 20 } else { row[point - 1] };
        row[point] = row[point]
            .saturating_add(delta)
            .clamp(floor, row[point + 1]);
    }

    pub fn target(self, channel: usize, temp: i32) -> Option<i32> {
        let row = self.curves.get(channel)?;
        match self.strategy {
            Strategy::Auto => None,
            Strategy::Maximum => Some(100),
            Strategy::Manual => {
                let t = temp.clamp(30, 90) - 30;
                let i = (t as usize / 15).min(3);
                Some(row[i] + (row[i + 1] - row[i]) * (t - 15 * i as i32) / 15)
            }
        }
    }
}

fn encode(plans: Plans) -> String {
    let mut text = String::from("symply-fans-v1\n");
    for p in plans {
        text.push_str(["auto", "max", "manual"][p.strategy as usize]);
        for value in p.curves.into_iter().flatten() {
            text.push_str(&format!(" {value}"));
        }
        text.push('\n');
    }
    text
}
fn decode(text: &str) -> Option<Plans> {
    let mut lines = text.lines();
    if lines.next()? != "symply-fans-v1" {
        return None;
    }
    let mut plans = defaults();
    for p in &mut plans {
        let mut fields = lines.next()?.split_whitespace();
        p.strategy = match fields.next()? {
            "auto" => Strategy::Auto,
            "max" => Strategy::Maximum,
            "manual" => Strategy::Manual,
            _ => return None,
        };
        for row in &mut p.curves {
            for value in row.iter_mut() {
                *value = fields.next()?.parse().ok()?;
            }
            if row[0] < 20 || row[4] != 100 || !row.is_sorted() {
                return None;
            }
        }
        if fields.next().is_some() {
            return None;
        }
    }
    lines.next().is_none().then_some(plans)
}
fn load(path: &Path) -> Option<Plans> {
    match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(defaults()),
        Ok(m) if m.len() <= 1024 => decode(&fs::read_to_string(path).ok()?),
        _ => None,
    }
}
fn save(path: &Path, plans: Plans) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(encode(plans).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

struct Editor {
    saved: Plans,
    draft: Plans,
    mode: usize,
    channel: usize,
}

impl Editor {
    fn show(&self, s: &Session) {
        let plan = self.draft[self.mode];
        s.set_cooling_mode(self.mode as i32);
        s.set_cooling_channel(self.channel as i32);
        s.set_cooling_kind(plan.strategy as i32);
        s.set_cooling_dirty(self.saved != self.draft);
        // Keep slider delegates alive while a pointer is captured.
        let values = s.get_curve();
        for (i, v) in plan.curves[self.channel].into_iter().enumerate() {
            if values.row_data(i) != Some(v) {
                values.set_row_data(i, v);
            }
        }
        s.set_cooling_targets(model(
            (0..2)
                .map(|c| plan.target(c, s.get_preview_temp()).unwrap_or(-1))
                .collect(),
        ));
        s.set_cooling_summary(model(self.saved.map(|p| p.strategy as i32).to_vec()));
        s.set_cooling_note("".into());
    }
}

pub fn bind(app: &AppWindow, on_demo: impl Fn(&Session, Plans, usize) + 'static) {
    let s = app.global::<Session>();
    let live = s.get_live();
    let path = crate::data_dir().map(|d| d.join("fan-plans.txt"));
    let disk = live && !cfg!(test);
    let stored = if disk {
        path.as_deref().and_then(load)
    } else {
        Some(defaults())
    };
    s.set_cooling_valid(stored.is_some());
    let saved = stored.unwrap_or_else(defaults);
    let editor = Rc::new(RefCell::new(Editor {
        saved,
        draft: saved,
        mode: 1,
        channel: 0,
    }));
    s.set_curve(model(vec![0; 5]));
    editor.borrow().show(&s);
    let weak = app.as_weak();
    let active = editor.clone();
    let update = move |op: fn(&mut Editor, &Session, i32, i32), first: i32, second: i32| {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        if !s.get_editing() || s.get_page() != 2 || live != s.get_live() {
            return;
        }
        let mut e = active.borrow_mut();
        op(&mut e, &s, first, second);
        e.show(&s);
    };
    let edit = update.clone();
    s.on_cooling_open(move |index| {
        edit(
            |e, s, i, _| {
                e.mode = i.clamp(0, 2) as usize;
                e.channel = 0;
                e.draft = e.saved;
                s.set_preview_temp(65);
            },
            index,
            0,
        )
    });
    let edit = update.clone();
    s.on_cooling_select(move |i| edit(|e, _, i, _| e.mode = i.clamp(0, 2) as usize, i, 0));
    let edit = update.clone();
    s.on_cooling_strategy(move |i| {
        edit(
            |e, _, i, _| {
                if let Some(&kind) = KINDS.get(i as usize) {
                    e.draft[e.mode].strategy = kind;
                }
            },
            i,
            0,
        )
    });
    let edit = update.clone();
    s.on_cooling_fan(move |i| edit(|e, _, i, _| e.channel = i.clamp(0, 1) as usize, i, 0));
    let edit = update.clone();
    s.on_adjust(move |i, step| {
        edit(
            |e, _, i, n| e.draft[e.mode].adjust(e.channel, i as usize, n),
            i,
            step,
        )
    });
    let edit = update.clone();
    s.on_cooling_reset(move || {
        edit(
            |e, _, _, _| {
                e.draft[e.mode].curves[e.channel] = defaults()[e.mode].curves[e.channel];
            },
            0,
            0,
        )
    });
    let edit = update;
    s.on_cooling_preview(move |temp| {
        edit(|_, s, t, _| s.set_preview_temp(t.clamp(30, 90)), temp, 0)
    });
    let weak = app.as_weak();
    s.on_cooling_save(move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        if !s.get_editing() || s.get_page() != 2 || live != s.get_live() || !s.get_cooling_valid() {
            return;
        }
        let mut e = editor.borrow_mut();
        if disk && !path.as_deref().is_some_and(|p| save(p, e.draft).is_ok()) {
            s.set_cooling_note("保存失败，原方案未改动".into());
            return;
        }
        e.saved = e.draft;
        e.show(&s);
        if live {
            s.set_cooling_note("方案已保存，未写入风扇".into());
        } else {
            on_demo(&s, e.saved, e.mode);
            s.set_cooling_note("已更新模拟草稿，返回后可模拟应用".into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plans_are_isolated_and_bounded() {
        let mut p = defaults();
        assert_eq!(p[1].target(0, 64), None);
        p[1].strategy = Strategy::Maximum;
        assert_eq!(p[1].target(1, 30), Some(100));
        p[1].strategy = Strategy::Manual;
        assert_eq!(p[1].target(0, 50), Some(48));
        p[1].adjust(0, 0, i32::MIN);
        p[1].adjust(0, 1, i32::MAX);
        p[1].adjust(0, 4, -100);
        assert_eq!(p[1].curves[0], [20, 60, 60, 82, 100]);
        assert_eq!(p[1].target(0, 110), Some(100));
        assert_eq!(p[1].curves[1], defaults()[1].curves[1]);
        assert_eq!(p[0], defaults()[0]);
        assert_eq!(p[2], defaults()[2]);
    }
    #[test]
    fn plans_round_trip_and_reject_bad_files() {
        let mut p = defaults();
        p[1].strategy = Strategy::Manual;
        p[1].adjust(1, 1, 3);
        p[2].strategy = Strategy::Maximum;
        let text = encode(p);
        assert_eq!(decode(&text), Some(p));
        for bad in [
            text.replace("auto", "?"),
            text.replace("100", "98"),
            text.replace("35", "10"),
            text.replace("50", "101"),
            text[..40].into(),
            format!("{text}x"),
        ] {
            assert!(decode(&bad).is_none());
        }
        let path = std::env::temp_dir().join(format!("symply-fan-test-{}.txt", std::process::id()));
        assert!(!path.exists());
        save(&path, p).unwrap();
        assert_eq!(load(&path), Some(p));
        save(&path, defaults()).unwrap();
        assert_eq!(load(&path), Some(defaults()));
        fs::remove_file(path).unwrap();
    }
}
