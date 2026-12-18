//! UI presentation and explicit exports. Data providers never write reports.
use crate::{
    AppWindow, Record, Session,
    telemetry::{Snapshot, model, select},
};
use slint::{ComponentHandle, Model};
use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};

fn label(s: &Session) -> &'static str {
    if s.get_live() {
        "本机 WHEA"
    } else {
        "模拟数据"
    }
}

fn present(s: &Session, data: &Snapshot, keep: bool) {
    let period = s.get_period();
    let previous = s
        .get_events()
        .row_data(s.get_event_index() as usize)
        .filter(|_| keep);
    let rows = select(
        &data.rows,
        data.now,
        period,
        s.get_category(),
        s.get_level(),
    );
    let index = previous.and_then(|prev| {
        rows.iter()
            .position(|r| r.record_id == prev.record_id && r.clock == prev.clock)
    });
    if index.is_none() {
        s.set_open_record(false);
        s.set_show_raw(false);
    }
    s.set_event_index(index.unwrap_or_default() as i32);
    s.set_events(model(rows));
    let status = if let Some(error) = data.error.as_ref() {
        error.as_str()
    } else if data.partial {
        "记录不完整 · 部分无法解析或超过 512 条"
    } else if !data.complete(period) {
        "系统日志未覆盖完整时段"
    } else {
        ""
    };
    s.set_event_status(status.into());
    s.set_listener(
        if data.error.is_some() {
            "未连接"
        } else if data.listening {
            "监听中"
        } else {
            "仅历史 · 监听不可用"
        }
        .into(),
    );
    let mut counts = vec![];
    for p in [0, 2] {
        for level in [0, 1, 2, 3] {
            let count = data
                .rows
                .iter()
                .filter(|e| e.matches(data.now, p, 0, level))
                .count();
            counts.push(
                if data.complete(p) {
                    count.to_string()
                } else if count > 0 {
                    format!("≥{count}")
                } else {
                    "—".to_owned()
                }
                .into(),
            );
        }
    }
    s.set_counts(model(counts));
    s.set_recent(model(data.rows.iter().take(5).map(|e| e.row()).collect()));
    s.set_home_status(
        if !data.complete(2) && status.is_empty() {
            "系统日志未覆盖完整的 7 天"
        } else {
            status
        }
        .into(),
    );
}

fn bind_source(app: &AppWindow) {
    let s = app.global::<Session>();
    let data = Arc::new(Mutex::new(Snapshot::default()));
    let source = data.clone();
    let w = app.as_weak();
    s.on_filter(move |p, c, l| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        s.set_period(p);
        s.set_category(c);
        s.set_level(l);
        s.set_message("".into());
        present(&s, &source.lock().unwrap(), false);
    });
    #[cfg(windows)]
    let monitor = std::cell::RefCell::new(None::<crate::whea::Monitor>);
    let w = app.as_weak();
    s.on_reload(move |reset| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let epoch = s.get_epoch().wrapping_add(1);
        s.set_epoch(epoch);
        #[cfg(windows)]
        monitor.borrow_mut().take();
        let mut snapshot = data.lock().unwrap();
        if !s.get_live() || reset {
            s.set_unseen(false);
        }
        if !s.get_live() {
            *snapshot = Snapshot::demo();
            present(&s, &snapshot, false);
            return;
        }
        // Do not invalidate a hidden Slint surface. The tray owns the paused
        // indicator until restore; changing the bound footer here costs idle CPU.
        if !s.get_foreground() && !reset && s.get_mode() != 2 {
            return;
        }
        if reset || (snapshot.now == 0 && s.get_foreground()) {
            *snapshot = Snapshot {
                error: Some("正在读取系统日志…".into()),
                ..Default::default()
            };
            present(&s, &snapshot, false);
        }
        if !s.get_foreground() && s.get_mode() != 2 {
            return;
        }
        if s.get_foreground() {
            s.set_listener("连接中".into());
            if s.get_unseen() {
                s.set_unseen(false);
                s.set_message("有新的 WHEA 记录".into());
            }
        }
        #[cfg(windows)]
        {
            let target = app.as_weak();
            let latest = data.clone();
            match crate::whea::Monitor::start(move |new| {
                let latest = latest.clone();
                let _ = target.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    if s.get_epoch() != epoch || !s.get_live() {
                        return;
                    }
                    let mut current = latest.lock().unwrap();
                    if current.now != 0
                        && new.rows.first().is_some_and(|row| {
                            row.time >= current.now
                                && !current.rows.iter().any(|old| old.record == row.record)
                        })
                    {
                        s.set_unseen(true);
                    }
                    if s.get_foreground() {
                        if s.get_unseen() {
                            s.set_unseen(false);
                            s.set_message("有新的 WHEA 记录".into());
                        }
                        present(&s, &new, true);
                    } else {
                        let tip = if !new.listening {
                            "Symply · WHEA 监听不可用"
                        } else if s.get_unseen() {
                            "Symply · 有新的 WHEA 记录"
                        } else {
                            "Symply · WHEA 后台监听中"
                        };
                        crate::desktop::tray_status(tip);
                    }
                    *current = new;
                });
            }) {
                Ok(handle) => *monitor.borrow_mut() = Some(handle),
                Err(code) => {
                    *snapshot = Snapshot::failure(code);
                    if s.get_foreground() {
                        present(&s, &snapshot, false);
                    } else {
                        crate::desktop::tray_status("Symply · WHEA 监听不可用");
                    }
                }
            }
        }
    });
}
fn line(r: &Record) -> String {
    format!(
        "#{}  {}  {}  {}  ·  {} {}  ·  APIC {}\n{}",
        r.record_id, r.clock, r.source, r.severity, r.origin, r.event, r.apic, r.description
    )
}
fn export(body: &str, live: bool) -> std::io::Result<PathBuf> {
    let dir = crate::data_dir()
        .ok_or_else(|| std::io::Error::other("missing app data directory"))?
        .join("reports");
    std::fs::create_dir_all(&dir)?;
    let name = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let source = if live { "whea" } else { "demo" };
    let path = dir.join(format!("symply-{source}-{name}.txt"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(body.as_bytes())?;
    Ok(path)
}
pub fn bind(app: &AppWindow) {
    let s = app.global::<Session>();
    bind_source(app);
    s.invoke_reload(true);
    let w = app.as_weak();
    s.on_copy_record(move |index| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if let Some(row) = s.get_events().row_data(index as usize) {
            #[cfg(windows)]
            let ok = clipboard_win::set_clipboard_string(&format!(
                "Symply · {}\n{}",
                label(&s),
                line(&row)
            ))
            .is_ok();
            #[cfg(not(windows))]
            let ok = false;
            s.set_message(
                if ok {
                    if s.get_live() {
                        "已复制本机记录摘要"
                    } else {
                        "已复制模拟记录摘要"
                    }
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
                "Symply · {} · {} · {} 条记录\n{}\n{}",
                label(&s),
                period,
                lines.len(),
                s.get_event_status(),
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
            match export(s.get_report().as_str(), s.get_live()) {
                Ok(path) => s.set_report_path(path.to_string_lossy().as_ref().into()),
                Err(_) => s.set_message("保存失败，请检查本地目录权限".into()),
            }
        }
    });
}

#[test]
fn filters_and_missing_topology() {
    let records = |p, c, l| {
        select(
            &crate::simulation::events(),
            crate::simulation::DEMO_NOW,
            p,
            c,
            l,
        )
    };
    let today = records(0, 0, 0);
    assert_eq!(today.len(), 2);
    assert_eq!(records(1, 1, 1).len(), 1);
    assert!(records(0, 0, 2).is_empty());
    assert_eq!(records(2, 2, 0)[0].apic.as_str(), "—");
    assert!(line(&today[0]).contains("缺少当时的拓扑信息"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bind as bind_app, simulation};
    #[cfg(windows)]
    #[test]
    fn hidden_live_mode_clears_demo_and_does_not_listen() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        let timer = bind_app(&app);
        bind(&app);
        s.invoke_preview();
        assert!(s.get_report().contains("模拟数据"));
        s.set_foreground(false);
        s.invoke_source(1);
        assert!(!timer.running());
        assert!(s.get_report().is_empty());
        assert_eq!(s.get_events().row_count(), 0);
        assert_eq!(s.get_recent().row_count(), 0);
        assert!(s.get_counts().iter().all(|n| n.as_str() == "—"));
        s.set_listener("监听中".into());
        let epoch = s.get_epoch();
        s.invoke_reload(false);
        assert_ne!(s.get_epoch(), epoch);
        assert_eq!(s.get_listener().as_str(), "监听中", "no hidden redraw");
    }
    #[test]
    fn live_updates_preserve_selection_and_export_snapshot() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        let timer = bind_app(&app);
        bind(&app);
        assert!(timer.running());
        // Inject a synthetic source. No system logs or preferences are touched by CI.
        let weak = app.as_weak();
        s.on_reload(move |_| {
            present(
                &weak.unwrap().global::<Session>(),
                &Snapshot::failure(5),
                false,
            );
        });
        s.invoke_source(1);
        assert!(s.get_live());
        assert!(!timer.running());
        assert_eq!(s.get_history().row_count(), 0);
        assert_eq!(s.get_loads().row_count(), 0);
        assert!(s.get_event_status().contains("权限"));
        assert_eq!(s.get_events().row_count(), 0);
        assert_eq!(s.get_counts().row_data(0).unwrap().as_str(), "—");
        s.invoke_toggle_pause();
        s.invoke_preset(0);
        assert!(!timer.running());
        assert!(!s.get_changed_profile());
        let mut data = Snapshot::demo();
        data.listening = true;
        present(&s, &data, false);
        assert_eq!(s.get_counts().row_data(0).unwrap().as_str(), "2");
        assert_eq!(s.get_counts().row_data(4).unwrap().as_str(), "3");
        s.set_event_index(1);
        s.set_open_record(true);
        s.set_show_raw(true);
        s.invoke_preview();
        let frozen = s.get_report();
        assert!(frozen.contains("本机 WHEA"));
        let mut new = simulation::events().remove(0);
        new.record = 103;
        new.time = data.now;
        new.severity = "未分类";
        data.rows.insert(0, new);
        present(&s, &data, true);
        assert_eq!(s.get_counts().row_data(3).unwrap().as_str(), "1");
        assert_eq!(s.get_event_index(), 2);
        assert!(s.get_open_record() && s.get_show_raw());
        assert_eq!(s.get_report(), frozen);
        data.rows.clear();
        present(&s, &data, true);
        assert!(!s.get_open_record() && !s.get_show_raw());
        assert_eq!(s.get_counts().row_data(0).unwrap().as_str(), "0");
        assert_eq!(s.get_listener().as_str(), "监听中");
        s.invoke_source(0);
        assert!(s.get_report().is_empty());
        assert!(!s.get_live());
        assert_eq!(s.get_history().row_count(), 61);
        assert!(timer.running());
    }
}
