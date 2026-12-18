//! One cancellable wait for two independent PerfLib queries.
use crate::{
    AppWindow, Session, rapl,
    sampling::{self, Sampler},
    thermal,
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
}

fn present(s: &Session, result: Result<Snapshot, String>) {
    let data = result.unwrap_or(Snapshot {
        power: Value::Failed,
        temperature: Value::Failed,
        is_cpu: false,
    });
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

// Advance both schedules by the same wait. Only the due meters are read, even
// at 0.5 Hz when the 2 s and 5 s intervals coincide only once per 10 s.
fn advance<A, B>(
    power: &mut Source<A, f64>,
    zone: &mut Source<B, i32>,
) -> Result<Duration, String> {
    let delay = power.next().min(zone.next());
    if delay == Duration::MAX {
        return Err("不可用".into());
    }
    power.remaining = power.remaining.saturating_sub(delay);
    zone.remaining = zone.remaining.saturating_sub(delay);
    Ok(delay)
}

fn open() -> Result<impl FnMut(&mut Duration) -> Result<Snapshot, String>, &'static str> {
    let mut power = Source::new(rapl::Meter::open().ok());
    let mut zone = Source::new(thermal::Meter::open().ok());
    if power.meter.is_none() && zone.meter.is_none() {
        return Err("不可用");
    }
    let is_cpu = zone.meter.as_ref().is_some_and(|m| m.is_cpu);
    Ok(move |delay: &mut Duration| {
        power.poll(*delay, rapl::Meter::sample);
        zone.poll(ZONE_PERIOD, thermal::Meter::sample);
        *delay = advance(&mut power, &mut zone)?;
        Ok(Snapshot {
            power: power.value,
            temperature: zone.value,
            is_cpu,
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
        if sampling::overview(&s) {
            present(
                &s,
                Ok(Snapshot {
                    power: Value::Waiting,
                    temperature: Value::Waiting,
                    is_cpu: false,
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
                t += advance(&mut power, &mut zone).unwrap();
            }
            assert_eq!(zone.meter, Some(3));
            assert_eq!(power.meter, Some(10 / seconds + 1));
        }
        let mut power = Source::new(Some(()));
        let mut zone = Source::new(Some(()));
        power.poll(Duration::from_secs(1), |_| Ok(Some(22.)));
        zone.poll(ZONE_PERIOD, |_| Err("disconnected".into()));
        assert_eq!(advance(&mut power, &mut zone), Ok(Duration::from_secs(1)));
        assert_eq!(zone.value, Value::Failed);
        zone.poll(ZONE_PERIOD, |_| panic!("failed sensor polled"));
        power.poll(Duration::from_secs(1), |_| Err("disconnected".into()));
        assert!(advance(&mut power, &mut zone).is_err());
        let mut zone = Source::new(Some(()));
        zone.poll(ZONE_PERIOD, |_| Ok(Some(58)));
        assert_eq!(advance(&mut power, &mut zone), Ok(ZONE_PERIOD));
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
                }),
            );
            assert_eq!(s.get_cpu_power().as_str(), "—");
            assert_eq!(s.get_cpu_failed(), missing == Value::Failed);
            assert_eq!(s.get_zone_temperature().as_str(), "60");
        }
    }
}
