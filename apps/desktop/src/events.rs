//! Fixed, fictional time window ending at 15:00. Record IDs are local fixture IDs.
use crate::{AppWindow, Record, Session, simulation::model};
use slint::{ComponentHandle, Model};
use std::{fs::OpenOptions, io::Write, path::PathBuf};

pub fn records(range: i32, category: i32, level: i32) -> Vec<Record> {
    let data = [
        (
            "14:32:08",
            "处理器",
            "已更正",
            "19",
            "4",
            "102",
            "缺少当时的拓扑信息",
            0,
        ),
        (
            "09:16:42",
            "处理器",
            "已更正",
            "19",
            "8",
            "101",
            "缺少当时的拓扑信息",
            1,
        ),
        (
            "3 天前 11:03",
            "设备",
            "已更正",
            "17",
            "—",
            "100",
            "PCI Express 设备记录",
            2,
        ),
    ];
    data.into_iter()
        .filter(|r| {
            let visible = match range {
                1 => r.7 == 0,
                2 => true,
                _ => r.7 < 2,
            };
            visible
                && (category == 0 || r.1 == if category == 1 { "处理器" } else { "设备" })
                && level != 2
        })
        .map(
            |(clock, source, severity, event, apic, record_id, description, _)| Record {
                clock: clock.into(),
                source: source.into(),
                severity: severity.into(),
                event: event.into(),
                origin: "WHEA-Logger".into(),
                apic: apic.into(),
                record_id: record_id.into(),
                description: description.into(),
            },
        )
        .collect()
}
pub fn filter(s: &Session, period: i32, category: i32, level: i32) {
    s.set_period(period);
    s.set_category(category);
    s.set_level(level);
    s.set_events(model(records(period, category, level)));
    s.set_event_index(0);
    s.set_show_raw(false);
    s.set_open_record(false);
    s.set_message("".into());
}
fn line(r: &Record) -> String {
    format!(
        "#{}  {}  {}  {}  ·  {} {}  ·  APIC {}\n{}",
        r.record_id, r.clock, r.source, r.severity, r.origin, r.event, r.apic, r.description
    )
}
fn export(body: &str) -> std::io::Result<PathBuf> {
    let dir = crate::data_dir()
        .ok_or_else(|| std::io::Error::other("missing app data directory"))?
        .join("reports");
    std::fs::create_dir_all(&dir)?;
    let name = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!("symply-demo-{name}.txt"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(body.as_bytes())?;
    Ok(path)
}
pub fn bind(app: &AppWindow) {
    let s = app.global::<Session>();
    filter(&s, 0, 0, 0);
    let w = app.as_weak();
    s.on_filter(move |p, c, l| filter(&w.unwrap().global::<Session>(), p, c, l));
    let w = app.as_weak();
    s.on_copy_record(move |index| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if let Some(row) = s.get_events().row_data(index as usize) {
            #[cfg(windows)]
            let ok =
                clipboard_win::set_clipboard_string(&format!("Symply · 模拟数据\n{}", line(&row)))
                    .is_ok();
            #[cfg(not(windows))]
            let ok = false;
            s.set_message(
                if ok {
                    "已复制模拟记录摘要"
                } else {
                    "剪贴板不可用"
                }
                .into(),
            );
        }
    });
    let w = app.as_weak();
    s.on_preview(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let lines = s.get_events().iter().map(|r| line(&r)).collect::<Vec<_>>();
        let period = ["过去 24 小时", "过去 1 小时", "过去 7 天"][s.get_period() as usize];
        s.set_report_path("".into());
        s.set_report(
            format!(
                "Symply · 模拟数据 · {} · {} 条记录\n\n{}",
                period,
                lines.len(),
                lines.join("\n\n")
            )
            .into(),
        );
    });
    let w = app.as_weak();
    s.on_save_report(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if !s.get_report().is_empty() {
            match export(s.get_report().as_str()) {
                Ok(path) => s.set_report_path(path.to_string_lossy().as_ref().into()),
                Err(_) => s.set_message("保存失败，请检查本地目录权限".into()),
            }
        }
    });
}

#[test]
fn filters_and_missing_topology() {
    let today = records(0, 0, 0);
    assert_eq!(today.len(), 2);
    assert_eq!(records(1, 1, 1).len(), 1);
    assert!(records(0, 0, 2).is_empty());
    assert_eq!(records(2, 2, 0)[0].apic.as_str(), "—");
    assert!(line(&today[0]).contains("缺少当时的拓扑信息"));
}
