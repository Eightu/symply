//! Windows Energy Meter, package 0 only. No MSR access or external driver.
use crate::{
    AppWindow, Session,
    sampling::{self, Sampler},
};
use slint::ComponentHandle;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{Win32::System::Performance::*, core::GUID};

const UNAVAILABLE: &str = "不可用";
type Reading = Result<Option<f64>, String>;

// Windows Energy Meter v2. Require both the package name and instance ID 0.
// Another domain (including _Total) must never be reported as CPU package 0.
const METER: GUID = GUID::from_u128(0x06ebf20d_17fb_4338_a08d_7a99f17ca678);
const PACKAGE: &str = "RAPL_Package0_PKG";
const TIME_MS: u32 = 1;
const ENERGY_PWH: u32 = 2;

#[repr(C, align(8))]
#[derive(Default)]
struct Counter {
    id: PERF_COUNTER_IDENTIFIER,
    name: [u16; 20],
}

impl Counter {
    fn new(counter: u32) -> Self {
        let mut result = Self::default();
        result.id.CounterSetGuid = METER;
        result.id.Size = size_of::<Self>() as u32;
        result.id.CounterId = counter;
        for (dst, src) in result.name.iter_mut().zip(PACKAGE.encode_utf16()) {
            *dst = src;
        }
        result
    }
}

// The only layout we accept is two successful single-counter blocks, each
// containing one 64-bit integer. A changed provider layout fails closed.
#[repr(C)]
#[derive(Default)]
struct Block {
    header: PERF_COUNTER_HEADER,
    data: PERF_COUNTER_DATA,
    value: u64,
}

impl Block {
    fn valid(&self) -> bool {
        self.header.dwStatus == 0
            && self.header.dwType == PERF_SINGLE_COUNTER
            && self.header.dwSize as usize == size_of::<Self>()
            && self.data.dwDataSize == 8
            && self.data.dwSize == 16
    }
}

#[repr(C)]
#[derive(Default)]
struct Response {
    header: PERF_DATA_HEADER,
    time: Block,
    energy: Block,
}

impl Response {
    fn decode(&self, bytes: u32) -> Option<Sample> {
        (bytes as usize == size_of::<Self>()
            && self.header.dwTotalSize == bytes
            && self.header.dwNumCounters == 2
            && self.time.valid()
            && self.energy.valid()
            && self.time.value > 0
            && self.energy.value > 0)
            .then_some(Sample {
                ms: self.time.value,
                pwh: self.energy.value,
            })
    }
}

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

struct Meter {
    query: *mut c_void,
    samples: Samples,
}

impl Meter {
    fn open() -> Result<Self, &'static str> {
        let mut query = null_mut();
        // SAFETY: null selects the local machine. A successful call transfers
        // one live query to Meter, including on subsequent setup failures.
        if unsafe { PerfOpenQueryHandle(null(), &mut query) } != 0 {
            return Err(UNAVAILABLE);
        }
        let meter = Self {
            query,
            samples: Samples::default(),
        };
        let mut ids = [Counter::new(TIME_MS), Counter::new(ENERGY_PWH)];
        let size = size_of_val(&ids) as u32;
        let mut used = 0;
        // SAFETY: contiguous, writable, 8-byte aligned identifier blocks with
        // terminated UTF-16 names. Windows copies them during PerfAddCounters.
        let added = unsafe { PerfAddCounters(query, ids.as_mut_ptr().cast(), size) };
        if added != 0 || ids.iter().any(|c| c.id.Status != 0) {
            return Err(UNAVAILABLE);
        }
        // SAFETY: same buffer capacity and live query. Confirm the order of
        // returned data before interpreting the fixed-size response below.
        let status =
            unsafe { PerfQueryCounterInfo(query, ids.as_mut_ptr().cast(), size, &mut used) };
        if status != 0
            || used != size
            || ids.iter().enumerate().any(|(i, c)| {
                c.id.Status != 0
                    || c.id.Size as usize != size_of::<Counter>()
                    || c.id.InstanceId != 0
                    || c.name != Counter::new(c.id.CounterId).name
                    || c.id.Index != i as u32
                    || c.id.CounterId != [TIME_MS, ENERGY_PWH][i]
            })
        {
            return Err(UNAVAILABLE);
        }
        Ok(meter)
    }

    fn sample(&mut self) -> Reading {
        let mut response = Response::default();
        let mut used = 0;
        // SAFETY: this thread owns the query. Response is an initialized C
        // layout containing only integers, with its exact capacity passed in.
        let status = unsafe {
            PerfQueryCounterData(
                self.query,
                std::ptr::from_mut(&mut response).cast(),
                size_of::<Response>() as u32,
                &mut used,
            )
        };
        self.samples.record(if status == 0 {
            response.decode(used)
        } else {
            None
        })
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        // SAFETY: the query was opened successfully and is closed exactly once.
        unsafe {
            PerfCloseQueryHandle(self.query);
        }
    }
}

fn present(s: &Session, result: Reading) {
    s.set_cpu_failed(result.is_err());
    s.set_cpu_power(match result {
        Ok(Some(watts)) => format!("{watts:.1}").into(),
        _ => "—".into(),
    });
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let owner = Sampler::new();
    let sampler = owner.clone();
    let w = app.as_weak();
    app.global::<Session>().on_cpu_sync(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if sampling::overview(&s) {
            present(&s, Ok(None));
        }
        sampler.update(
            &app,
            "rapl",
            true,
            || {
                let mut meter = Meter::open()?;
                Ok(move || meter.sample())
            },
            present,
        );
    });
    move || owner.shutdown()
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
    fn rejects_truncated_wrong_or_failed_counters() {
        let mut response = Response::default();
        let size = size_of::<Response>() as u32;
        response.header.dwTotalSize = size;
        response.header.dwNumCounters = 2;
        for block in [&mut response.time, &mut response.energy] {
            block.header.dwType = PERF_SINGLE_COUNTER;
            block.header.dwSize = 32;
            block.data.dwSize = 16;
            block.data.dwDataSize = 8;
            block.value = 1234;
        }
        assert!(response.decode(size).is_some());
        assert!(response.decode(size - 1).is_none());
        response.energy.header.dwStatus = 3;
        assert!(response.decode(size).is_none());
        response.energy.header.dwStatus = 0;
        response.time.data.dwDataSize = 4;
        assert!(response.decode(size).is_none());
    }

    #[test]
    fn missing_data_clears_the_last_power_reading() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        for missing in [Ok(None), Err(UNAVAILABLE.to_owned())] {
            present(&s, Ok(Some(28.456)));
            assert_eq!(s.get_cpu_power().as_str(), "28.5");
            assert!(!s.get_cpu_failed());
            let failed = missing.is_err();
            present(&s, missing);
            assert_eq!(s.get_cpu_power().as_str(), "—");
            assert_eq!(s.get_cpu_failed(), failed);
        }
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
