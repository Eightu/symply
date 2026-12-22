//! CPU telemetry shares one worker and a single cancellable wait.
use crate::{
    AppWindow, ProcessorInfo, Session, load, rapl,
    sampling::{self, Sampler},
    telemetry, thermal,
};
use slint::ComponentHandle;
use std::time::Duration;

const ZONE_PERIOD: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value<T> {
    Waiting,
    Available(T),
    Failed,
}

struct Source<M, T> {
    meter: Option<M>,
    remaining: Duration,
    value: Value<T>,
}

impl<M, T> Source<M, T> {
    fn new(meter: Option<M>) -> Self {
        Self {
            value: if meter.is_some() {
                Value::Waiting
            } else {
                Value::Failed
            },
            meter,
            remaining: Duration::ZERO,
        }
    }

    fn poll(&mut self, period: Duration, read: impl FnOnce(&mut M) -> Result<Option<T>, String>) {
        if !self.remaining.is_zero() {
            return;
        }
        let Some(meter) = self.meter.as_mut() else {
            return;
        };
        self.remaining = period;
        self.value = match read(meter) {
            Ok(Some(v)) => Value::Available(v),
            Ok(None) => Value::Waiting,
            Err(_) => {
                self.meter = None;
                Value::Failed
            }
        };
    }

    fn next(&self) -> Duration {
        if self.meter.is_some() {
            self.remaining
        } else {
            Duration::MAX
        }
    }
}

struct Snapshot {
    power: Value<f64>,
    temperature: Value<i32>,
    is_cpu: bool,
    load: Value<load::Frame>,
}

fn clear_load(s: &Session) {
    s.set_focused_cpu(-1);
    s.set_processor_info(Default::default());
    s.set_thread_loads(Default::default());
    s.set_processor_summary("".into());
    s.set_load_status("".into());
    s.set_load_failed(false);
}

fn show_load(s: &Session, value: Value<load::Frame>) {
    let frame = match value {
        Value::Waiting => return, // Not due on this wakeup.
        Value::Failed => {
            clear_load(s);
            s.set_load_failed(true);
            return;
        }
        Value::Available(frame) => frame,
    };
    if let Some(rows) = frame.topology {
        let n = rows.len();
        let cores = |kind: &str| {
            rows.iter()
                .filter(|r| r.kind == kind)
                .map(|r| r.core)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        };
        let summary = if cores("") == 0 {
            format!(
                "{} P 核  ·  {} E 核  ·  {n} 个逻辑处理器",
                cores("P"),
                cores("E")
            )
        } else {
            format!(
                "{} 个物理核心  ·  {n} 个逻辑处理器",
                cores("") + cores("P") + cores("E")
            )
        };
        s.set_processor_summary(summary.into());
        s.set_processor_info(telemetry::model(
            rows.into_iter()
                .map(|row| {
                    let kind = if row.kind.is_empty() {
                        "类型未知".to_string()
                    } else {
                        format!("{} 核", row.kind)
                    };
                    let other = if row.siblings.is_empty() {
                        "无同核线程".to_string()
                    } else {
                        format!(
                            "同核 CPU {}",
                            row.siblings
                                .iter()
                                .map(usize::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    let apic = row.apic.map_or_else(|| "未知".into(), |id| id.to_string());
                    ProcessorInfo {
                        efficient: row.kind == "E",
                        detail: format!(
                            "{kind}  ·  组 0  ·  核心索引 {}  ·  {other}  ·  x2APIC {apic}",
                            row.core
                        )
                        .into(),
                    }
                })
                .collect(),
        ));
    }
    let status = if frame.waiting {
        "采集中…"
    } else if frame.loads.iter().any(|x| *x < 0) {
        "部分读数缺失"
    } else if frame.fallback {
        "PDH"
    } else {
        ""
    };
    s.set_load_status(status.into());
    s.set_thread_loads(telemetry::model(frame.loads));
}

fn present(s: &Session, result: Result<Snapshot, String>) {
    let data = result.unwrap_or(Snapshot {
        power: Value::Failed,
        temperature: Value::Failed,
        is_cpu: false,
        load: Value::Failed,
    });
    show_load(s, data.load);
    s.set_cpu_failed(data.power == Value::Failed);
    s.set_cpu_power(match data.power {
        Value::Available(watts) => format!("{watts:.1}").into(),
        _ => "—".into(),
    });
    s.set_zone_is_cpu(data.is_cpu);
    s.set_zone_failed(data.temperature == Value::Failed);
    s.set_zone_temperature(match data.temperature {
        Value::Available(c) => c.to_string().into(),
        _ => "—".into(),
    });
}

// Advance the schedules by the same wait. Only the due meters are read, even
// at 0.5 Hz when the 2 s and 5 s intervals coincide only once per 10 s.
fn advance<A, B, C>(
    power: &mut Source<A, f64>,
    zone: &mut Source<B, i32>,
    load: &mut Source<C, load::Frame>,
) -> Result<Duration, String> {
    let delay = power.next().min(zone.next()).min(load.next());
    if delay == Duration::MAX {
        return Err("不可用".into());
    }
    power.remaining = power.remaining.saturating_sub(delay);
    zone.remaining = zone.remaining.saturating_sub(delay);
    load.remaining = load.remaining.saturating_sub(delay);
    Ok(delay)
}

fn open() -> Result<impl FnMut(&mut Duration) -> Result<Snapshot, String>, &'static str> {
    let mut power = Source::new(rapl::Meter::open().ok());
    let mut zone = Source::new(thermal::Meter::open().ok());
    let mut loads = Source::new(load::Meter::open());
    if power.meter.is_none() && zone.meter.is_none() && loads.meter.is_none() {
        return Err("不可用");
    }
    let is_cpu = zone.meter.as_ref().is_some_and(|m| m.is_cpu);
    Ok(move |delay: &mut Duration| {
        power.poll(*delay, rapl::Meter::sample);
        zone.poll(ZONE_PERIOD, thermal::Meter::sample);
        loads.poll(*delay, load::Meter::sample);
        *delay = advance(&mut power, &mut zone, &mut loads)?;
        Ok(Snapshot {
            power: power.value,
            temperature: zone.value,
            is_cpu,
            load: if loads.meter.is_none() {
                Value::Failed
            } else {
                std::mem::replace(&mut loads.value, Value::Waiting)
            },
        })
    })
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let owner = Sampler::new();
    let sampler = owner.clone();
    let w = app.as_weak();
    app.global::<Session>().on_cpu_sync(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_foreground() {
            clear_load(&s);
        }
        if sampling::overview(&s) {
            present(
                &s,
                Ok(Snapshot {
                    power: Value::Waiting,
                    temperature: Value::Waiting,
                    is_cpu: false,
                    load: Value::Waiting,
                }),
            );
        }
        sampler.update(&app, "rapl", true, open, present);
    });
    move || owner.shutdown()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_cadence_and_failure() {
        let mut loads = Source::new(None::<()>);
        for seconds in [1, 2] {
            let mut power = Source::new(Some(0));
            let mut zone = Source::new(Some(0));
            let mut t = Duration::ZERO;
            while t.as_secs() <= 10 {
                power.poll(Duration::from_secs(seconds), |n| {
                    assert_eq!(t.as_secs(), *n * seconds);
                    *n += 1;
                    Ok(Some(28.5))
                });
                zone.poll(ZONE_PERIOD, |n| {
                    assert_eq!(t.as_secs(), *n * 5);
                    *n += 1;
                    Ok(Some(62))
                });
                t += advance(&mut power, &mut zone, &mut loads).unwrap();
            }
            assert_eq!(zone.meter, Some(3));
            assert_eq!(power.meter, Some(10 / seconds + 1));
        }
        let mut power = Source::new(Some(()));
        let mut zone = Source::new(Some(()));
        power.poll(Duration::from_secs(1), |_| Ok(Some(22.)));
        zone.poll(ZONE_PERIOD, |_| Err("disconnected".into()));
        assert_eq!(
            advance(&mut power, &mut zone, &mut loads),
            Ok(Duration::from_secs(1))
        );
        assert_eq!(zone.value, Value::Failed);
        zone.poll(ZONE_PERIOD, |_| panic!("failed sensor polled"));
        power.poll(Duration::from_secs(1), |_| Err("disconnected".into()));
        assert!(advance(&mut power, &mut zone, &mut loads).is_err());
        let mut zone = Source::new(Some(()));
        zone.poll(ZONE_PERIOD, |_| Ok(Some(58)));
        assert_eq!(advance(&mut power, &mut zone, &mut loads), Ok(ZONE_PERIOD));
    }

    #[test]
    fn load_is_independent_and_skips_extra_temperature_wakeups() {
        let mut power = Source::new(None::<()>);
        let mut zone = Source::new(Some(()));
        let mut loads = Source::new(Some(()));
        let mut calls = vec![];
        let mut t = Duration::ZERO;
        while t.as_secs() <= 12 {
            zone.poll(ZONE_PERIOD, |_| Ok(Some(55)));
            loads.poll(Duration::from_secs(2), |_| {
                calls.push(t.as_secs());
                Ok(None)
            });
            t += advance(&mut power, &mut zone, &mut loads).unwrap();
        }
        assert_eq!(calls, [0, 2, 4, 6, 8, 10, 12]);
        zone.meter = None;
        assert!(advance(&mut power, &mut zone, &mut loads).is_ok());
    }

    #[test]
    fn load_missing_and_recovery_dont_overwrite_other_readings() {
        use slint::Model;
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        let row = crate::topology::Processor {
            core: 6,
            siblings: vec![],
            kind: "",
            apic: None,
        };
        show_load(
            &s,
            Value::Available(load::Frame {
                topology: Some(vec![row]),
                loads: vec![0],
                fallback: false,
                waiting: false,
            }),
        );
        assert!(
            s.get_processor_info()
                .row_data(0)
                .unwrap()
                .detail
                .contains("x2APIC 未知")
        );
        s.set_focused_cpu(0);
        show_load(&s, Value::Waiting);
        assert_eq!(s.get_thread_loads().row_data(0), Some(0));
        show_load(
            &s,
            Value::Available(load::Frame {
                topology: None,
                loads: vec![-1],
                fallback: true,
                waiting: true,
            }),
        );
        assert_eq!(s.get_thread_loads().row_data(0), Some(-1));
        assert_eq!(s.get_focused_cpu(), 0);
        present(
            &s,
            Ok(Snapshot {
                power: Value::Available(14.),
                temperature: Value::Available(58),
                is_cpu: true,
                load: Value::Failed,
            }),
        );
        assert!(s.get_load_failed());
        assert_eq!(s.get_focused_cpu(), -1);
        assert_eq!(s.get_processor_info().row_count(), 0);
        assert_eq!(s.get_thread_loads().row_count(), 0);
        assert_eq!(s.get_cpu_power(), "14.0");
        assert_eq!(s.get_zone_temperature(), "58");
    }

    #[test]
    fn hidden_session_does_not_touch_labels_and_leaving_overview_clears_selection() {
        use slint::Model;
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        let stop = bind(&app);
        s.set_mode(2);
        s.set_thread_loads(telemetry::model(vec![42]));
        s.set_focused_cpu(0);
        s.set_foreground(false);
        s.invoke_cpu_sync();
        assert_eq!(s.get_thread_loads().row_data(0), Some(42));
        assert_eq!(s.get_focused_cpu(), 0);
        // Return on another tab. No live worker should start in this test.
        s.set_page(1);
        s.set_foreground(true);
        s.invoke_cpu_sync();
        assert_eq!(s.get_thread_loads().row_count(), 0);
        assert_eq!(s.get_focused_cpu(), -1);
        stop();
    }

    #[test]
    fn missing_data_clears_stale_values_independently() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        for missing in [Value::Waiting, Value::Failed] {
            present(
                &s,
                Ok(Snapshot {
                    power: Value::Available(28.456),
                    temperature: Value::Available(65),
                    is_cpu: true,
                    load: Value::Waiting,
                }),
            );
            assert_eq!(s.get_cpu_power().as_str(), "28.5");
            assert_eq!(s.get_zone_temperature().as_str(), "65");
            assert!(s.get_zone_is_cpu());
            present(
                &s,
                Ok(Snapshot {
                    power: Value::Available(28.456),
                    temperature: missing,
                    is_cpu: false,
                    load: Value::Waiting,
                }),
            );
            assert_eq!(s.get_zone_temperature().as_str(), "—");
            assert_eq!(s.get_zone_failed(), missing == Value::Failed);
            assert!(!s.get_zone_is_cpu());
            assert_eq!(s.get_cpu_power().as_str(), "28.5");
        }
        for missing in [Value::Waiting, Value::Failed] {
            present(
                &s,
                Ok(Snapshot {
                    power: missing,
                    temperature: Value::Available(60),
                    is_cpu: false,
                    load: Value::Waiting,
                }),
            );
            assert_eq!(s.get_cpu_power().as_str(), "—");
            assert_eq!(s.get_cpu_failed(), missing == Value::Failed);
            assert_eq!(s.get_zone_temperature().as_str(), "60");
        }
    }
}
