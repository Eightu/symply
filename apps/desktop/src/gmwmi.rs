//! Shared SP161 mailbox. Only the mode transaction may submit a mode write.
//! The fan status query can set OMCC and is never used for power management.
//! Only a foreground fan session can request full speed. Its helper only releases.
pub(crate) mod power;
static BUS: std::sync::Mutex<()> = std::sync::Mutex::new(());
use std::{ptr, time::Duration};
use windows::{
    Win32::System::{Com::*, Ole::*, Variant::*, Wmi::*},
    core::{BSTR, PCWSTR, w},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::*,
};

const INSTANCE: &str = r"ACPI\PNP0C14\0x1_0";
const PATH: &str = r#"RW_GMWMI.InstanceName="ACPI\\PNP0C14\\0x1_0""#;
const INVALID: &str = "原厂响应无效，已停止";
const UNAVAILABLE: &str = "原厂接口不可用";
const SLOW: &str = "原厂接口响应超时";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, PartialEq)]
pub struct Rpm {
    pub cpu: u32,
    pub gpu: u32,
}

const STATUS: [u8; 32] = {
    let mut frame = [0; 32];
    frame[1] = 0xfa;
    frame[3] = 0x02;
    frame
};

fn parse(bytes: &[u8]) -> Result<Rpm> {
    // The mailbox is shared across processes. Never retry or interpret another
    // command's reply. A stopped fan is valid, an unchanged request is not.
    if bytes.len() != STATUS.len() || bytes[..4] != STATUS[..4] {
        return Err(INVALID);
    }
    let field = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    let (cpu, gpu) = (field(12), field(16));
    if !(1..=125).contains(&field(4)) || cpu > 15000 || gpu > 15000 {
        return Err(INVALID);
    }
    Ok(Rpm { cpu, gpu })
}

fn controller(name: &str) -> bool {
    [
        "ControlCenter.exe",
        "ControlCenterDaemon.exe",
        "QControl.exe",
        "Q-Control.exe",
        "QControl.App.exe",
        "BetterNL5.exe",
        "BetterNL5.Cli.exe",
        "FanControl.exe",
        "SetPwrPlan.exe",
    ]
    .iter()
    .any(|item| name.eq_ignore_ascii_case(item))
}

// A process-name check is best effort. Never close or change another program.
fn check_controllers() -> Result<()> {
    controllers(false).map(|_| ())
}

fn controllers(allow_daemon: bool) -> Result<Option<u32>> {
    let mut daemon = None;
    let error = "无法检查控制程序";
    // SAFETY: the process snapshot is local, entries have the required size,
    // and the handle is closed on all paths after successful creation.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(error);
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(snapshot, &mut entry);
        let result = loop {
            if found == 0 {
                break if GetLastError() == ERROR_NO_MORE_FILES {
                    Ok(daemon)
                } else {
                    Err(error)
                };
            }
            let name = entry
                .szExeFile
                .split(|c| *c == 0)
                .next()
                .unwrap_or_default();
            let name = String::from_utf16_lossy(name);
            if allow_daemon && name.eq_ignore_ascii_case("ControlCenterDaemon.exe") {
                if daemon.replace(entry.th32ProcessID).is_some() {
                    break Err("检测到多个原厂后台进程");
                }
            } else if controller(&name) {
                break Err("请先退出其他控制程序");
            }
            found = Process32NextW(snapshot, &mut entry);
        };
        CloseHandle(snapshot);
        result
    }
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balanced with CoInitializeEx on this worker, after COM objects drop.
        unsafe { CoUninitialize() }
    }
}

pub struct Meter {
    services: IWbemServices,
    path: BSTR,
    _apartment: Apartment,
}

fn property(obj: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: only static NUL-terminated property names are used. The initialized
    // output VARIANT owns and clears its data, including any SAFEARRAY.
    unsafe { obj.Get(name, 0, &mut value, None, None) }.map_err(|_| INVALID)?;
    Ok(value)
}

fn buffer(value: &mut VARIANT, request: Option<[u8; 32]>) -> Result<[u8; 32]> {
    if value.vt() != (VT_ARRAY | VT_UI1) {
        return Err(INVALID);
    }
    // SAFETY: exact non-BYREF byte array variant, one zero-based dimension,
    // 32 elements. No pointer escapes the access/unaccess pair. The only
    // outbound bytes are complete fixed frames, never old mailbox contents.
    unsafe {
        let a = value.Anonymous.Anonymous.Anonymous.parray;
        if a.is_null()
            || SafeArrayGetDim(a) != 1
            || SafeArrayGetElemsize(a) != 1
            || SafeArrayGetLBound(a, 1) != Ok(0)
            || SafeArrayGetUBound(a, 1) != Ok(31)
        {
            return Err(INVALID);
        }
        let mut data = ptr::null_mut();
        SafeArrayAccessData(a, &mut data).map_err(|_| INVALID)?;
        let frame = data.cast::<[u8; 32]>();
        let result = if frame.is_null() {
            Err(INVALID)
        } else {
            if let Some(request) = request {
                frame.write(request);
            }
            Ok(frame.read())
        };
        SafeArrayUnaccessData(a).map_err(|_| INVALID)?;
        result
    }
}

impl Meter {
    pub fn open() -> Result<Self> {
        if !crate::thermal::is_qnlys_sp161() {
            return Err("仅支持神舟 QNLYS · SP161");
        }
        check_controllers()?;
        Self::connect()
    }

    fn connect() -> Result<Self> {
        // SAFETY: exclusively owned by the dedicated worker. Use the caller's
        // credentials and only the local namespace. Never change process security.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|_| UNAVAILABLE)?;
            let apartment = Apartment;
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| UNAVAILABLE)?;
            let empty = BSTR::new();
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\WMI"),
                    &empty,
                    &empty,
                    &empty,
                    WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                    &empty,
                    None,
                )
                .map_err(|_| UNAVAILABLE)?;
            // RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE.
            CoSetProxyBlanket(
                &services,
                10,
                0,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(|_| UNAVAILABLE)?;
            Ok(Self {
                services,
                path: BSTR::from(PATH),
                _apartment: apartment,
            })
        }
    }

    fn instance(&self) -> Result<(IWbemClassObject, VARIANT)> {
        let mut object = None;
        // SAFETY: synchronous GetObject with a live BSTR and owned output.
        unsafe {
            self.services.GetObject(
                &self.path,
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut object),
                None,
            )
        }
        .map_err(|_| UNAVAILABLE)?;
        let obj = object.ok_or(UNAVAILABLE)?;
        if !bool::try_from(&property(&obj, w!("Active"))?).unwrap_or(false)
            || BSTR::try_from(&property(&obj, w!("InstanceName"))?).map_err(|_| INVALID)?
                != INSTANCE
        {
            return Err(UNAVAILABLE);
        }
        let bytes = property(&obj, w!("BufferBytes"))?;
        Ok((obj, bytes))
    }

    pub fn sample(&self, current: impl Fn() -> bool) -> Result<Option<Rpm>> {
        let Ok(_guard) = BUS.try_lock() else {
            return Ok(None);
        };
        self.exchange(STATUS, None, || {
            check_controllers()?;
            Ok(current())
        })?
        .map(|reply| parse(&reply))
        .transpose()
    }

    fn mailbox(&self) -> Result<[u8; 32]> {
        buffer(&mut self.instance()?.1, None)
    }

    fn exchange(
        &self,
        request: [u8; 32],
        expected: Option<[u8; 32]>,
        ready: impl FnOnce() -> Result<bool>,
    ) -> Result<Option<[u8; 32]>> {
        let start = std::time::Instant::now();
        let (object, mut bytes) = self.instance()?;
        if let Some(expected) = expected
            && buffer(&mut bytes, None)? != expected
        {
            return Err("原厂接口正被其他程序使用");
        }
        buffer(&mut bytes, Some(request))?;
        // SAFETY: change only the local object's existing BufferBytes property.
        unsafe { object.Put(w!("BufferBytes"), 0, &bytes, 0) }.map_err(|_| INVALID)?;
        if !ready()? {
            return Ok(None);
        }
        if start.elapsed() > Duration::from_secs(2) {
            return Err(SLOW);
        }
        // SAFETY: only update the checked existing instance, synchronously.
        // Never issue a second Put on errors or a mismatched response.
        unsafe {
            self.services.PutInstance(
                &object,
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_UPDATE_ONLY.0),
                None,
                None,
            )
        }
        .map_err(|_| "状态查询失败，已停止")?;
        let (_, mut reply) = self.instance()?;
        if start.elapsed() > Duration::from_secs(2) {
            return Err(SLOW);
        }
        buffer(&mut reply, None).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_status_frame_and_response_validation() {
        assert_eq!(&STATUS[..4], &[0, 250, 0, 2]);
        assert!(STATUS[4..].iter().all(|b| *b == 0));
        assert!(parse(&STATUS).is_err());
        let mut frame = STATUS;
        frame[4] = 60;
        frame[12..16].copy_from_slice(&2400u32.to_le_bytes());
        frame[16..20].copy_from_slice(&2150u32.to_le_bytes());
        assert_eq!(
            parse(&frame),
            Ok(Rpm {
                cpu: 2400,
                gpu: 2150
            })
        );
        assert!(parse(&frame[..31]).is_err());
        frame[12..16].fill(0);
        assert_eq!(parse(&frame).unwrap().cpu, 0);
        for index in [0, 1, 2, 3, 4, 13, 15, 17, 19] {
            let mut bad = frame;
            bad[index] = 255;
            assert!(parse(&bad).is_err());
        }
        assert!(buffer(&mut VARIANT::default(), Some(STATUS)).is_err());
        assert!(controller("CONTROLCENTERdaemon.exe"));
        assert!(controller("QControl.exe"));
        assert!(!controller("symply.exe"));
    }

    #[test]
    #[ignore = "one SP161 status request may set OMCC; requires explicit opt-in"]
    fn local_gmwmi() {
        let meter = Meter::open().unwrap();
        let start = std::time::Instant::now();
        let reading = meter.sample(|| true).unwrap().unwrap();
        println!("{reading:?} {:?}", start.elapsed());
    }
}
