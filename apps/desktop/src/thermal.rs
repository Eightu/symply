//! Read the Windows thermal zone only. No OEM WMI commands or direct EC access.
use crate::perflib::Query;
use std::ptr::null_mut;
use windows_sys::{
    Win32::System::Registry::*,
    core::{GUID, w},
};

const THERMAL_ZONE: GUID = GUID::from_u128(0x52bc5412_dac2_449c_8bc2_96443888fe6b);
const ZONE: &str = r"\_TZ.TZ01";
const HIGH_PRECISION_TEMPERATURE: u32 = 3;

fn bios_value(key: &str) -> Option<String> {
    let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 128];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: key and subkey are NUL-terminated and live through the call.
    // RegGetValueW is restricted to REG_SZ and receives the buffer size in bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\BIOS"),
            key.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != 0 {
        return None;
    }
    let chars = buf.get(..bytes as usize / 2)?;
    String::from_utf16(chars.strip_suffix(&[0])?).ok()
}

fn matches_cpu(vendor: &str, model: &str, bios: &str) -> bool {
    vendor.trim().eq_ignore_ascii_case("Hasee Computer")
        && model.trim().eq_ignore_ascii_case("QNLYS Series")
        && bios.trim().eq_ignore_ascii_case("SP161")
}

pub fn is_qnlys_sp161() -> bool {
    let vendor = bios_value("SystemManufacturer").unwrap_or_default();
    let model = bios_value("SystemProductName").unwrap_or_default();
    let bios = bios_value("BIOSVersion").unwrap_or_default();
    matches_cpu(&vendor, &model, &bios)
}

// ACPI reports tenths of a kelvin. Round to the nearest degree C. Reject
// implausible values instead of clamping missing data to a plausible reading.
fn degrees(raw: u64) -> Option<i32> {
    if !(2332..=3982).contains(&raw) {
        return None;
    }
    let tenths_c = raw as i32 - 2732;
    Some((tenths_c + 5).div_euclid(10))
}

pub struct Meter {
    query: Query<1>,
    pub is_cpu: bool,
    failures: u8,
}

impl Meter {
    pub fn open() -> Result<Self, &'static str> {
        Ok(Self {
            query: Query::open::<12>(THERMAL_ZONE, ZONE, [HIGH_PRECISION_TEMPERATURE], 4)?,
            is_cpu: is_qnlys_sp161(),
            failures: 0,
        })
    }

    pub fn sample(&mut self) -> Result<Option<i32>, String> {
        record(&mut self.failures, self.query.read().map(|[raw]| raw))
    }
}

fn record(failures: &mut u8, raw: Option<u64>) -> Result<Option<i32>, String> {
    let value = raw.and_then(degrees);
    if value.is_some() {
        *failures = 0;
    } else {
        *failures += 1;
        if *failures >= 3 {
            return Err("不可用".into());
        }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_verified_firmware_labels_tz01_as_cpu() {
        assert!(matches_cpu("Hasee Computer", "QNLYS Series", "SP161"));
        assert!(!matches_cpu("Hasee Computer", "QNLYS Series", "SP162"));
        assert!(!matches_cpu("Hasee Computer", "QNLY", "SP161"));
        assert!(!matches_cpu("", "QNLYS Series", "SP161"));
    }

    #[test]
    fn decikelvin_conversion_and_sentinels() {
        assert_eq!(degrees(3332), Some(60));
        assert_eq!(degrees(3392), Some(66));
        assert_eq!(degrees(3482), Some(75));
        assert_eq!(degrees(2732), Some(0));
        for raw in [0, 332, 4096, u64::MAX] {
            assert_eq!(degrees(raw), None)
        }
    }

    #[test]
    fn invalid_temperature_is_cleared_and_repeated_loss_stops_sampling() {
        let mut failures = 0;
        assert_eq!(record(&mut failures, Some(3332)), Ok(Some(60)));
        assert_eq!(record(&mut failures, None), Ok(None));
        assert_eq!(record(&mut failures, Some(0)), Ok(None));
        assert_eq!(record(&mut failures, Some(3302)), Ok(Some(57)));
        assert_eq!(record(&mut failures, Some(4096)), Ok(None));
        assert_eq!(record(&mut failures, None), Ok(None));
        assert!(record(&mut failures, None).is_err());
    }

    #[test]
    #[ignore = "requires the local Windows TZ01 thermal counter"]
    fn local_tz01() {
        let mut meter = Meter::open().unwrap();
        for i in 0..3 {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
            let c = meter.sample().unwrap().unwrap();
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
            println!("TZ01 {ms} {c} C, verified CPU mapping: {}", meter.is_cpu);
        }
    }
}
