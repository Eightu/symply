//! Windows Energy Meter, package 0 only. No MSR access or external driver.
use crate::perflib::Query;
use windows_sys::core::GUID;

const UNAVAILABLE: &str = "不可用";
pub type Reading = Result<Option<f64>, String>;

// Windows Energy Meter v2. Require both the package name and instance ID 0.
// Another domain (including _Total) must never be reported as CPU package 0.
const METER: GUID = GUID::from_u128(0x06ebf20d_17fb_4338_a08d_7a99f17ca678);
const PACKAGE: &str = "RAPL_Package0_PKG";
const TIME_MS: u32 = 1;
const ENERGY_PWH: u32 = 2;

#[derive(Clone, Copy)]
struct Sample {
    ms: u64,
    pwh: u64,
}

impl Sample {
    fn watts_since(self, previous: Self) -> Option<f64> {
        let elapsed = self.ms.checked_sub(previous.ms)?;
        let energy = self.pwh.checked_sub(previous.pwh)?;
        if elapsed == 0 || energy == 0 {
            return None;
        }
        // Subtract before conversion. 1 pWh = 3.6e-9 J. Use the meter clock,
        // not the nominal UI interval or time spent suspended.
        Some(energy as f64 * 3.6e-6 / elapsed as f64)
    }
}

#[derive(Default)]
struct Samples {
    last: Option<Sample>,
    failures: u8,
}

impl Samples {
    fn record(&mut self, current: Option<Sample>) -> Reading {
        let previous = std::mem::replace(&mut self.last, current);
        if let Some(now) = current {
            let Some(before) = previous else {
                return Ok(None);
            };
            if let Some(watts) = now.watts_since(before) {
                self.failures = 0;
                return Ok(Some(watts));
            }
        }
        self.failures += 1;
        if self.failures >= 3 {
            Err(UNAVAILABLE.into())
        } else {
            Ok(None)
        }
    }
}

pub struct Meter {
    query: Query<2>,
    samples: Samples,
}

impl Meter {
    pub fn open() -> Result<Self, &'static str> {
        Ok(Self {
            query: Query::open::<20>(METER, PACKAGE, [TIME_MS, ENERGY_PWH], 8)?,
            samples: Samples::default(),
        })
    }

    pub fn sample(&mut self) -> Reading {
        let reading = self
            .query
            .read()
            .and_then(|[ms, pwh]| (ms > 0 && pwh > 0).then_some(Sample { ms, pwh }));
        self.samples.record(reading)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_units_transient_loss_and_backoff() {
        let mut samples = Samples::default();
        let start = u64::MAX - 20_000_000_000;
        let point = |ms, energy| {
            Some(Sample {
                ms,
                pwh: start + energy,
            })
        };
        assert_eq!(samples.record(point(5, 0)), Ok(None));
        assert_eq!(samples.record(point(1505, 10_000_000_000)), Ok(Some(24.)));
        assert_eq!(samples.record(None), Ok(None));
        assert_eq!(samples.record(point(1, 0)), Ok(None));
        assert_eq!(samples.record(point(1001, 5_000_000_000)), Ok(Some(18.)));
        assert_eq!(samples.record(point(1001, 6_000_000_000)), Ok(None));
        assert_eq!(samples.record(point(2001, 6_000_000_000)), Ok(None));
        assert!(samples.record(point(3001, 0)).is_err());
        let reset = point(1, 1000).unwrap();
        assert!(reset.watts_since(point(2, 0).unwrap()).is_none());
        let mut missing = Samples::default();
        for _ in 0..2 {
            assert_eq!(missing.record(None), Ok(None));
        }
        assert!(missing.record(None).is_err());
    }

    #[test]
    #[ignore = "requires a local Windows RAPL package meter"]
    fn local_rapl() {
        let mut meter = Meter::open().unwrap();
        assert_eq!(meter.sample(), Ok(None));
        let mut valid = 0;
        for _ in 0..6 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if let Some(watts) = meter.sample().unwrap() {
                println!("CPU package 0: {watts:.3} W");
                valid += 1;
            }
        }
        assert!(valid >= 4);
    }
}
