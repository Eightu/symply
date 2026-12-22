//! UI presentation and explicit exports. Data providers never write reports.
use crate::{
    AppWindow, Record, Session,
    association::{self, Index},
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

fn present(s: &Session, data: &Snapshot, keep: bool, topology: Option<&Index>) {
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
    let analysis = association::analyze(&rows, topology);
    let rows = analysis.rows;
    if analysis.cores.is_empty() || !keep {
        s.set_by_core(false);
    }
    s.set_core_summary(model(analysis.cores));
    s.set_match_summary(analysis.summary.into());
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

#[derive(Default)]
struct Feed {
    snapshot: Snapshot,
    index: Option<Index>,
    pending: bool,
}

impl Feed {
    fn show(&self, s: &Session, keep: bool) {
        present(s, &self.snapshot, keep, self.index.as_ref());
    }

    #[cfg(windows)]
    fn needed(&self, s: &Session) -> bool {
        s.get_live()
            && s.get_foreground()
            && s.get_page() == 1
            && self.index.is_none()
            && !self.pending
            && self.snapshot.rows.iter().any(association::eligible)
    }
}

#[cfg(windows)]
fn bind_topology(app: &AppWindow, source: Arc<Mutex<Feed>>) {
    let s = app.global::<Session>();
    let w = app.as_weak();
    s.on_resolve_topology(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let mut state = source.lock().unwrap();
        if !state.needed(&s) {
            return;
        }
        let epoch = s.get_epoch();
        let data = source.clone();
        let target = app.as_weak();
        state.pending = true;
        // One bounded lookup per visible subscription, never per event.
        if std::thread::Builder::new()
            .name("whea-map".into())
            .spawn(move || {
                let index = Index::local();
                let _ = target.upgrade_in_event_loop(move |app| {
                    let s = app.global::<Session>();
                    if s.get_epoch() != epoch || !s.get_live() {
                        return;
                    }
                    let mut state = data.lock().unwrap();
                    state.pending = false;
                    state.index = Some(index);
                    if s.get_foreground() {
                        state.show(&s, true);
                    }
                });
            })
            .is_err()
        {
            state.pending = false;
            state.index = Some(Index::default());
            state.show(&s, true);
        }
    });
}

fn rule_counts(data: &Snapshot, since: i64, apics: [u32; 2]) -> String {
    if data.error.is_some() || data.now == 0 {
        return "WHEA 暂无可用记录窗口".into();
    }
    let mut hits = 0;
    let mut other = 0;
    for e in &data.rows {
        if e.time <= since || !association::eligible(e) {
            continue;
        }
        if e.apic.is_some_and(|id| apics.contains(&id)) {
            hits += 1;
        } else {
            other += 1;
        }
    }
    let suffix = if data.partial
        || data.first > since
        || since < data.now - crate::telemetry::WINDOWS[2]
        || since > data.now
    {
        "  ·  覆盖不全"
    } else if !data.listening {
        "  ·  仅历史"
    } else {
        ""
    };
    format!("监测以来  ·  目标核 {hits}  ·  其他 APIC {other}{suffix}")
}

fn power_history(data: &Snapshot, since: i64, mode: &str) -> String {
    let Some(time) = chrono::DateTime::from_timestamp(since, 0) else {
        return String::new();
    };
    let stamp = time.with_timezone(&chrono::Local).format("%m-%d %H:%M:%S");
    let coverage = if data.error.is_some() || data.now == 0 {
        "不可用"
    } else if data.partial || data.first > since || since < data.now - crate::telemetry::WINDOWS[2]
    {
        "覆盖不全"
    } else if !data.listening {
        "仅历史"
    } else {
        ""
    };
    let count = data.rows.iter().filter(|e| e.time >= since).count();
    let summary = if coverage == "不可用" {
        coverage.into()
    } else {
        format!("{count} 条  {coverage}")
    };
    format!("{stamp} 切换到{mode}  ·  此后 WHEA {summary}")
}

#[test]
fn performance_history_includes_same_second_and_marks_partial_logs() {
    let mut data = Snapshot::demo();
    data.listening = true;
    let last = data.rows[0].time;
    assert!(power_history(&data, last, "平衡").contains("平衡  ·  此后 WHEA 1 条"));
    data.partial = true;
    assert!(power_history(&data, last + 1, "节能").contains("0 条  覆盖不全"));
    data.error = Some("unavailable".into());
    assert!(power_history(&data, last, "高性能").contains("不可用"));
}

fn bind_source(app: &AppWindow) {
    let s = app.global::<Session>();
    let data = Arc::new(Mutex::new(Feed::default()));
    #[cfg(windows)]
    bind_topology(app, data.clone());
    let stats = data.clone();
    let power = data.clone();
    let w = app.as_weak();
    s.on_power_history(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_live()
            && let Ok(since) = s.get_power_since().parse()
        {
            s.set_power_events(
                power_history(&power.lock().unwrap().snapshot, since, &s.get_power_last()).into(),
            );
        }
    });
    s.on_rule_whea(move |since, a, b| {
        rule_counts(
            &stats.lock().unwrap().snapshot,
            since.parse().unwrap_or(i64::MAX),
            [a as u32, b as u32],
        )
        .into()
    });
    let source = data.clone();
    let w = app.as_weak();
    s.on_filter(move |p, c, l| {
        let app = w.unwrap();
        let s = app.global::<Session>();
        s.set_period(p);
        s.set_category(c);
        s.set_level(l);
        s.set_message("".into());
        source.lock().unwrap().show(&s, false);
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
        let mut state = data.lock().unwrap();
        state.index = None;
        state.pending = false;
        if !s.get_live() || reset {
            s.set_unseen(false);
        }
        if !s.get_live() {
            state.snapshot = Snapshot::demo();
            state.index = Some(Index::demo());
            state.show(&s, false);
            return;
        }
        // Do not invalidate a hidden Slint surface. The tray owns the paused
        // indicator until restore; changing the bound footer here costs idle CPU.
        if !s.get_foreground() && !reset && s.get_mode() != 2 {
            return;
        }
        if reset || (state.snapshot.now == 0 && s.get_foreground()) {
            state.snapshot = Snapshot {
                error: Some("正在读取系统日志…".into()),
                ..Default::default()
            };
            state.show(&s, false);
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
                    let mut feed = latest.lock().unwrap();
                    let current = &feed.snapshot;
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
                        present(&s, &new, true, feed.index.as_ref());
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
                    feed.snapshot = new;
                    drop(feed);
                    if s.get_foreground() && s.get_power_view() {
                        s.invoke_power_history();
                    }
                    if s.get_foreground() && s.get_page() == 3 {
                        s.invoke_rule_refresh();
                    }
                    if s.get_foreground() && s.get_page() == 1 {
                        s.invoke_resolve_topology();
                    }
                });
            }) {
                Ok(handle) => *monitor.borrow_mut() = Some(handle),
                Err(code) => {
                    state.snapshot = Snapshot::failure(code);
                    if s.get_foreground() {
                        state.show(&s, false);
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
        "#{}  {}  {}  {}  ·  {} {}  ·  APIC {}\n{}\n{}{} · {}",
        r.record_id,
        r.clock,
        r.source,
        r.severity,
        r.origin,
        r.event,
        r.apic,
        r.description,
        r.location,
        if r.peers.is_empty() {
            String::new()
        } else {
            format!(" · {}", r.peers)
        },
        r.basis
    )
}
fn distribution(s: &Session) -> String {
    let mut text = s.get_match_summary().to_string();
    if s.get_core_summary().row_count() > 0 {
        text.push_str("\n按当前拓扑对照，不能据此判定故障。参考项早于本次启动或启动边界不明。");
        for core in s.get_core_summary().iter() {
            text.push_str(&format!(
                "\n{} · 启动后 {} · 参考 {} · {}",
                core.name, core.current, core.reference, core.threads
            ));
        }
    }
    text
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
                "Symply · {} · {} · {} 条记录\n{}\n{}\n{}",
                label(&s),
                period,
                lines.len(),
                s.get_event_status(),
                distribution(&s),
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
        let demo = crate::simulation::events();
        association::analyze(&select(&demo, crate::simulation::DEMO_NOW, p, c, l), None).rows
    };
    let today = records(0, 0, 0);
    assert_eq!(today.len(), 2);
    assert_eq!(records(1, 1, 1).len(), 1);
    assert!(records(0, 0, 2).is_empty());
    assert_eq!(records(2, 2, 0)[0].apic.as_str(), "—");
    assert!(line(&today[0]).contains("等待拓扑识别"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn rule_whea_counts_only_explicit_post_activation_processor_records() {
        let mut data = Snapshot::demo();
        let mut e = data.rows[0].clone();
        let start = data.now - 100;
        data.rows.clear();
        e.source = "处理器";
        e.apic = Some(30);
        e.id = 19;
        e.time = start;
        data.rows.push(e.clone());
        e.time += 1;
        data.rows.push(e.clone());
        e.id = 18;
        e.apic = Some(31);
        data.rows.push(e.clone());
        e.apic = Some(32);
        data.rows.push(e.clone());
        e.apic = Some(31);
        e.source = "设备";
        data.rows.push(e.clone());
        e.source = "处理器";
        e.id = 17;
        data.rows.push(e);
        assert!(rule_counts(&data, start, [30, 31]).contains("目标核 2  ·  其他 APIC 1"));
        data.partial = true;
        assert!(rule_counts(&data, start, [30, 31]).contains("覆盖不全"));
        data.error = Some("unavailable".into());
        assert!(!rule_counts(&data, start, [30, 31]).contains("目标核"));
    }

    use super::*;
    use crate::{bind as bind_app, simulation};
    #[cfg(windows)]
    #[test]
    fn lookup_is_lazy_visible_only_and_cached_including_failure() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        let mut f = Feed {
            snapshot: Snapshot::demo(),
            ..Default::default()
        };
        s.set_page(1);
        assert!(!f.needed(&s));
        for mode in [1, 2] {
            s.set_mode(mode);
            s.set_foreground(false);
            assert!(!f.needed(&s));
            s.set_foreground(true);
            s.set_page(0);
            assert!(!f.needed(&s));
            s.set_page(1);
            assert!(f.needed(&s));
            f.pending = true;
            assert!(!f.needed(&s));
            f.pending = false;
            f.index = Some(Index::default());
            assert!(!f.needed(&s));
            f.index = None;
        }
        f.snapshot.rows.retain(|row| row.source == "设备");
        assert!(!f.needed(&s));
        f.snapshot = Snapshot::failure(5);
        assert!(!f.needed(&s));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "run alone with local System log access and processor identification"]
    fn local_mapping_ui() {
        use std::time::{Duration, Instant};
        i_slint_backend_testing::init_integration_test_with_system_time();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        s.set_mode(1);
        s.set_page(1);
        s.set_period(2);
        bind(&app);
        app.show().unwrap();
        let w = app.as_weak();
        let timer = slint::Timer::default();
        let start = Instant::now();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(50),
            move || {
                let app = w.unwrap();
                let s = app.global::<Session>();
                if start.elapsed() > Duration::from_secs(10)
                    || (s.get_listener() != "连接中" && !s.get_match_summary().contains("等待"))
                {
                    slint::quit_event_loop().unwrap();
                }
            },
        );
        slint::run_event_loop().unwrap();
        timer.stop();
        assert_eq!(s.get_listener().as_str(), "监听中");
        assert!(!s.get_match_summary().contains("等待"));
        let total = s.get_events().row_count();
        let mapped = s.get_events().iter().filter(|r| r.cpu != "—").count();
        let counted = s
            .get_core_summary()
            .iter()
            .map(|r| r.current + r.reference)
            .sum::<i32>();
        assert_eq!(counted as usize, mapped);
        println!(
            "UI records={total} mapped={mapped} {}",
            s.get_match_summary()
        );
        s.invoke_preview();
        let frozen = s.get_report();
        for group in s.get_core_summary().iter() {
            println!("{} {}", group.name, group.threads);
            assert!(frozen.contains(group.threads.as_str()));
        }
        let epoch = s.get_epoch();
        s.invoke_filter(0, 0, 0);
        assert_eq!(s.get_report(), frozen);
        s.invoke_filter(2, 0, 0);
        assert_eq!(s.get_events().row_count(), total);
        assert_eq!(s.get_epoch(), epoch);
        app.hide().unwrap();
    }

    #[test]
    fn distribution_follows_filters_and_frozen_preview() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        bind(&app);
        s.invoke_filter(2, 0, 0);
        assert_eq!(s.get_core_summary().row_count(), 1);
        s.invoke_preview();
        let report = s.get_report();
        for field in [
            "模拟数据",
            "启动后 1 条",
            "未匹配 1 条",
            "同核 CPU 3",
            "仅供参考",
            "APIC 5",
            "CPU 3 × 1",
        ] {
            assert!(report.contains(field), "{field}");
        }
        s.set_by_core(true);
        s.invoke_filter(0, 2, 0);
        assert_eq!(s.get_core_summary().row_count(), 0);
        assert!(!s.get_by_core());
        assert_eq!(s.get_report(), report);
    }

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
        assert_eq!(s.get_core_summary().row_count(), 0);
        assert!(!s.get_match_summary().contains("启动后 1"));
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
                None,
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
        present(&s, &data, false, None);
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
        present(&s, &data, true, None);
        assert_eq!(s.get_counts().row_data(3).unwrap().as_str(), "1");
        assert_eq!(s.get_event_index(), 2);
        assert!(s.get_open_record() && s.get_show_raw());
        assert_eq!(s.get_report(), frozen);
        data.rows.clear();
        present(&s, &data, true, None);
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
