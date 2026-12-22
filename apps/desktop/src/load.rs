//! Logical CPU busy time. All handles and baselines belong to one visible
//! CPU session. Native times are preferred, with local PDH as a fallback.
use crate::topology::{self, Processor};
use libloading::os::windows::Library;
use std::ptr::null_mut;
use windows_sys::Win32::System::Performance::*;

const UNAVAILABLE: &str = "处理器负载不可用";
const MISSING: i32 = -1;

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Times {
    idle: i64,
    kernel: i64,
    user: i64,
    reserved: [i64; 2],
    reserved2: u32,
    padding: u32,
}

fn percent(previous: Times, now: Times) -> Option<i32> {
    fn delta(a: i64, b: i64) -> Option<i64> {
        (a >= 0 && b >= a).then(|| b - a)
    }
    let idle = delta(previous.idle, now.idle)?;
    let total = delta(previous.kernel, now.kernel)?.checked_add(delta(previous.user, now.user)?)?;
    if total == 0 || idle > total {
        return None;
    }
    Some((100. * (total - idle) as f64 / total as f64).round() as i32)
}

type Query = unsafe extern "system" fn(u32, *mut Times, u32, *mut u32) -> i32;

const _: () = assert!(size_of::<Times>() == 48);

struct Native {
    _library: Library,
    query: Query,
    previous: Vec<Times>,
    current: Vec<Times>,
    primed: bool,
}

impl Native {
    fn new(count: usize) -> Option<Self> {
        let library = Library::open_already_loaded("ntdll.dll").ok()?;
        // SAFETY: the system NT entry point uses the declared ABI. Keep the
        // owning module reference until the final call has returned.
        let query = unsafe { *library.get::<Query>(b"NtQuerySystemInformation\0").ok()? };
        Some(Self {
            _library: library,
            query,
            previous: vec![Times::default(); count],
            current: vec![Times::default(); count],
            primed: false,
        })
    }

    fn read(&mut self) -> Option<Vec<i32>> {
        let size = std::mem::size_of_val(self.current.as_slice()) as u32;
        let mut bytes = 0;
        // SAFETY: class 8 fills one SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION
        // (48 bytes) per active logical CPU. Reject unexpected sizes/status.
        if unsafe { (self.query)(8, self.current.as_mut_ptr(), size, &mut bytes) } != 0
            || bytes != size
        {
            return None;
        }
        let values = if self.primed {
            self.previous
                .iter()
                .zip(&self.current)
                .map(|(&a, &b)| percent(a, b).unwrap_or(MISSING))
                .collect()
        } else {
            vec![MISSING; self.current.len()]
        };
        self.primed = true;
        std::mem::swap(&mut self.previous, &mut self.current);
        Some(values)
    }
}

struct Pdh {
    query: PDH_HQUERY,
    counters: Vec<PDH_HCOUNTER>,
    primed: bool,
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: closing our one local query also releases its counters.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

impl Pdh {
    fn new(count: usize) -> Option<Self> {
        let mut query = null_mut();
        // SAFETY: local real-time source and valid output pointer.
        if unsafe { PdhOpenQueryW(null_mut(), 0, &mut query) } != 0 {
            return None;
        }
        let mut meter = Self {
            query,
            counters: Vec::with_capacity(count),
            primed: false,
        };
        for i in 0..count {
            // Only single-group contiguous indices reach this path. Do not
            // interpret a Processor Information NUMA node as a processor group.
            let path: Vec<_> = format!(r"\Processor({i})\% Processor Time")
                .encode_utf16()
                .chain([0])
                .collect();
            let mut counter = null_mut();
            // SAFETY: query is owned and the terminated path lives through the call.
            if unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) } != 0 {
                return None;
            }
            meter.counters.push(counter);
        }
        Some(meter)
    }

    fn read(&mut self) -> Option<Vec<i32>> {
        // SAFETY: query and counters stay live on this worker.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        if !std::mem::replace(&mut self.primed, true) {
            return Some(vec![MISSING; self.counters.len()]);
        }
        Some(
            self.counters
                .iter()
                .map(|&counter| {
                    let mut v = PDH_FMT_COUNTERVALUE::default();
                    // SAFETY: only read the double field on a successful double request.
                    unsafe {
                        if PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, null_mut(), &mut v)
                            == 0
                            && matches!(v.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
                        {
                            let x = v.Anonymous.doubleValue;
                            if (0.0..=100.0).contains(&x) {
                                return x.round() as i32;
                            }
                        }
                    }
                    MISSING
                })
                .collect(),
        )
    }
}

enum Provider {
    Native(Native),
    Pdh(Pdh),
}
pub struct Meter {
    count: usize,
    topology: Option<Vec<Processor>>,
    provider: Provider,
    invalid: u8,
}
pub struct Frame {
    pub topology: Option<Vec<Processor>>,
    pub loads: Vec<i32>,
    pub fallback: bool,
    pub waiting: bool,
}

impl Meter {
    pub fn open() -> Option<Self> {
        let count = topology::count()?;
        let topology = Some(topology::discover(count)?);
        let provider = if let Some(native) = Native::new(count) {
            Provider::Native(native)
        } else {
            Provider::Pdh(Pdh::new(count)?)
        };
        Some(Self {
            count,
            topology,
            provider,
            invalid: 0,
        })
    }

    pub fn sample(&mut self) -> Result<Option<Frame>, String> {
        if topology::count() != Some(self.count) {
            return Err(UNAVAILABLE.into());
        }
        let mut waiting = match &self.provider {
            Provider::Native(m) => !m.primed,
            Provider::Pdh(m) => !m.primed,
        };
        let mut values = match &mut self.provider {
            Provider::Native(m) => m.read(),
            Provider::Pdh(m) => m.read(),
        };
        if !waiting
            && values
                .as_ref()
                .is_some_and(|v| v.iter().all(|x| *x == MISSING))
        {
            self.invalid += 1;
        } else {
            self.invalid = 0;
        }
        if values.is_none() || self.invalid >= 3 {
            if matches!(self.provider, Provider::Pdh(_)) {
                return Err(UNAVAILABLE.into());
            }
            let mut pdh = Pdh::new(self.count).ok_or(UNAVAILABLE)?;
            values = pdh.read();
            self.provider = Provider::Pdh(pdh);
            self.invalid = 0;
            waiting = true;
        }
        Ok(Some(Frame {
            topology: self.topology.take(),
            loads: values.ok_or(UNAVAILABLE)?,
            fallback: matches!(self.provider, Provider::Pdh(_)),
            waiting,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn times(idle: i64, kernel: i64, user: i64) -> Times {
        Times {
            idle,
            kernel,
            user,
            ..Default::default()
        }
    }
    #[test]
    fn busy_time_and_bad_samples() {
        let old = times(20, 40, 10);
        for (new, want) in [
            (times(60, 100, 30), Some(50)),
            (times(20, 50, 10), Some(100)),
            (times(30, 50, 10), Some(0)),
            (old, None),
            (times(19, 50, 20), None),
            (times(30, 39, 40), None),
            (times(30, 90, 9), None),
            (times(99, 41, 20), None),
            (times(21, i64::MAX, i64::MAX), None),
        ] {
            assert_eq!(percent(old, new), want);
        }
    }
    #[test]
    #[ignore = "reads live processor topology, native times and local PDH counters"]
    fn local_processors() {
        let mut meter = Meter::open().unwrap();
        let first = meter.sample().unwrap().unwrap();
        assert!(first.waiting && !first.fallback && first.loads.iter().all(|&x| x == MISSING));
        let rows = first.topology.unwrap();
        for (i, row) in rows.iter().enumerate() {
            println!("CPU {i} {row:?}");
        }
        // Force a native ABI/size mismatch in a second meter. PDH must
        // establish its own interval even if a native baseline already exists.
        unsafe extern "system" fn short_response(
            _: u32,
            _: *mut Times,
            _: u32,
            _: *mut u32,
        ) -> i32 {
            0
        }
        let mut backup = Meter::open().unwrap();
        assert!(backup.sample().unwrap().unwrap().waiting);
        let Provider::Native(original) = &mut backup.provider else {
            panic!("native provider missing")
        };
        original.query = short_response;
        let reset = backup.sample().unwrap().unwrap();
        assert!(reset.fallback && reset.waiting && reset.topology.is_none());
        assert!(reset.loads.iter().all(|&v| v == MISSING));
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let f = meter.sample().unwrap().unwrap();
            let alt = backup.sample().unwrap().unwrap();
            assert!(alt.fallback && !alt.waiting);
            let v = alt.loads;
            assert!(!f.waiting && !f.fallback && f.topology.is_none());
            assert_eq!(f.loads.len(), rows.len());
            assert!(f.loads.iter().all(|x| (-1..=100).contains(x)));
            let valid = |v: &[i32]| v.iter().filter(|x| **x >= 0).count();
            assert!(valid(&f.loads) > 0 && valid(&v) > 0);
            println!("valid native={} PDH={}", valid(&f.loads), valid(&v));
        }
    }
}
