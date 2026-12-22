//! Local-only SP161 performance protocol. No raw commands from UI or files.
#[cfg(test)]
mod fan_trial;
pub(crate) mod fans;
use super::{BUS, Meter, controllers};
use crate::performance::{Context, Hardware, Mode, Result, Snapshot, Supply};
use std::{
    os::windows::ffi::OsStringExt,
    ptr::{null, null_mut},
    sync::MutexGuard,
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash},
        System::{Power::*, Registry::*, Threading::*},
    },
    core::{GUID, PCWSTR, w},
};

const INVALID: &str = "固件响应异常，请检查原厂控制中心";
const CONFLICT: &str = "其他控制程序正在使用原厂接口";
const UNSUPPORTED: &str = "固件或控制中心版本未验证，已禁用切换";
const GUIDS: [u128; 3] = [
    0x5da85d85_eb0c_4710_a805_6da8bbcf1f02,
    0x653fbb7f_248b_41d0_aa49_03fabbfd5e8e,
    0xa9932169_f1fb_4dff_9034_fe1c4ca1886e,
];

fn checked_hash(bytes: &[u8], expected: &str) -> Result<()> {
    let mut hash = [0u8; 32];
    // SAFETY: Windows' SHA-256 pseudo-handle is borrowed. Both slices remain
    // live for this synchronous unkeyed hash and are bounded to the given sizes.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            null(),
            0,
            bytes.as_ptr(),
            bytes.len().try_into().map_err(|_| UNSUPPORTED)?,
            hash.as_mut_ptr(),
            32,
        )
    };
    if status != 0 || hash.iter().map(|v| format!("{v:02x}")).collect::<String>() != expected {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

fn validate_firmware() -> Result<()> {
    if !crate::thermal::is_qnlys_sp161() {
        return Err(UNSUPPORTED);
    }
    let mut data = vec![0u8; 574212];
    let mut size = data.len() as u32;
    // SAFETY: constant terminated registry names and an initialized byte buffer.
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\ACPI\DSDT\ALASKA\A_M_I_\01072009"),
            w!("00000000"),
            RRF_RT_REG_BINARY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if err != 0 || size as usize != data.len() {
        return Err(UNSUPPORTED);
    }
    checked_hash(
        &data,
        "b2cad5853465ef173b9fb2b513d0b57be4432ba2772d58495446c2e43c0647ee",
    )
}

fn setting(name: PCWSTR) -> Result<u32> {
    let mut value = 0u32;
    let mut size = 4;
    // SAFETY: both callers use static terminated names. Only REG_DWORD is accepted.
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\NL5\ControlCenter"),
            name,
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6432KEY,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    if err != 0 || size != 4 {
        return Err("无法读取原厂偏好");
    }
    Ok(value)
}

fn active_plan() -> Result<Mode> {
    let mut guid = null_mut();
    // SAFETY: PowerGetActiveScheme allocates one GUID on success. Copy it and
    // release that allocation exactly once with LocalFree.
    let g = unsafe {
        if PowerGetActiveScheme(null_mut(), &mut guid) != 0 || guid.is_null() {
            return Err("无法读取 Windows 电源计划");
        }
        let g = *guid;
        LocalFree(guid.cast());
        g
    };
    GUIDS
        .iter()
        .position(|id| {
            let v = GUID::from_u128(*id);
            (g.data1, g.data2, g.data3, g.data4) == (v.data1, v.data2, v.data3, v.data4)
        })
        .map(|i| Mode::ALL[i])
        .ok_or("正在使用其他电源计划，请先从原厂切回已知档位")
}

fn online() -> Result<bool> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: the initialized status has the exact Win32 layout.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return Err("无法确认供电");
    }
    match status.ACLineStatus {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("供电状态未知"),
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
struct Daemon(u32, u64, u64, u64, u64);

// The reviewed daemon can remain idle. Check the running image, not a file
// selected just by name. Reject other controllers even if this one is present.
fn daemon(verify_image: bool) -> Result<Option<Daemon>> {
    let Some(pid) = controllers(true)? else {
        return Ok(None);
    };
    // SAFETY: query-only handle, closed once after the fallible checks. No
    // pointers outlive the stack values, including the image name buffer.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return Err(CONFLICT);
        }
        let result = (|| {
            let mut io = IO_COUNTERS::default();
            let (mut birth, mut exit, mut kernel, mut user) = Default::default();
            if GetProcessTimes(h, &mut birth, &mut exit, &mut kernel, &mut user) == 0
                || GetProcessIoCounters(h, &mut io) == 0
            {
                return Err(CONFLICT);
            }
            if verify_image {
                let mut path = [0u16; 512];
                let mut n = path.len() as u32;
                if QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut n) == 0 {
                    return Err(CONFLICT);
                }
                let path =
                    std::path::PathBuf::from(std::ffi::OsString::from_wide(&path[..n as usize]));
                if !path.is_absolute()
                    || std::fs::metadata(&path).map_err(|_| UNSUPPORTED)?.len() > 8_000_000
                {
                    return Err(UNSUPPORTED);
                }
                checked_hash(
                    &std::fs::read(path).map_err(|_| UNSUPPORTED)?,
                    "f6c1f0001cb857972dc78354b1fe646ad2ced132cbed03d5b3120f7a37cad40d",
                )?;
            }
            Ok(Some(Daemon(
                pid,
                (birth.dwHighDateTime as u64) << 32 | birth.dwLowDateTime as u64,
                io.ReadOperationCount,
                io.WriteOperationCount,
                io.OtherOperationCount,
            )))
        })();
        CloseHandle(h);
        result
    }
}

#[derive(Clone, Copy)]
enum Request {
    Adapter,
    Mode,
    ConfirmZero,
    Set(Mode),
}
impl Request {
    fn frame(self) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[1] = 0xfa;
        b[3] = 3;
        match self {
            Self::Adapter => {
                b[2] = 6;
                b[3] = 2;
            }
            Self::Mode => {}
            // SP161 WSAA overwrites DAT2 unconditionally on the FA00 read path.
            // Use 2 only for a second read after zero, to detect an echoed request.
            Self::ConfirmZero => b[4] = 2,
            Self::Set(m) => {
                b[1] = 0xfb;
                b[4] = m.apmd();
            }
        }
        b
    }
    fn decode(self, b: [u8; 32]) -> Result<u8> {
        if b[..4] != self.frame()[..4] {
            return Err(INVALID);
        }
        match self {
            Self::Set(m) if b == self.frame() => Ok(m.apmd()),
            Self::Mode if b[4] <= 2 && b[5..] == [0; 27] => Ok(b[4]),
            Self::ConfirmZero if b[4..] == [0; 28] => Ok(0),
            Self::Adapter
                if b[4] <= 1
                    && b[5..8] == [0; 3]
                    && b[8] == 255
                    && b[9..12] == [0; 3]
                    && b[12] <= 1
                    && b[13..] == [0; 19] =>
            {
                Ok(b[12])
            }
            _ => Err(INVALID),
        }
    }
}

pub(crate) struct Device {
    meter: Meter,
    last: [u8; 32],
    owner: Option<Daemon>,
    _exclusive: MutexGuard<'static, ()>,
}

impl Device {
    fn connect() -> Result<Self> {
        validate_firmware()?;
        let guard = BUS.try_lock().map_err(|_| "原厂通道忙，请稍后再试")?;
        let owner = daemon(true)?;
        let meter = Meter::connect()?;
        let last = meter.mailbox()?;
        Ok(Self {
            meter,
            last,
            owner,
            _exclusive: guard,
        })
    }

    pub(crate) fn open(cancelled: &dyn Fn() -> bool) -> Result<Self> {
        let device = Self::connect()?;
        let context = device.context()?;
        // Span a complete OEM fan sampling interval. No persistent timer.
        for _ in 0..55 {
            if cancelled() {
                return Err("已取消检查");
            }
            thread::sleep(Duration::from_millis(100));
        }
        if device.context()? != context || cancelled() {
            return Err("检查期间系统状态已改变");
        }
        Ok(device)
    }

    fn request(&mut self, cmd: Request, cancelled: &dyn Fn() -> bool) -> Result<u8> {
        thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        let reply = self
            .meter
            .exchange(cmd.frame(), Some(self.last), || {
                if daemon(false)? != self.owner {
                    return Err(CONFLICT);
                }
                if let Request::Set(target) = cmd
                    && (!online()?
                        || setting(w!("FanControlStatus"))? != 0
                        || active_plan()? != target)
                {
                    return Err("供电或计划已变化，停止写入");
                }
                if cancelled() {
                    return Err("已取消切换");
                }
                Ok(true)
            })?
            .ok_or(INVALID)?;
        self.last = reply;
        if start.elapsed() >= Duration::from_millis(900) {
            return Err("固件响应超时");
        }
        cmd.decode(reply)
    }
}

impl Hardware for Device {
    fn context(&self) -> Result<Context> {
        if daemon(false)? != self.owner || self.meter.mailbox()? != self.last {
            return Err(CONFLICT);
        }
        if setting(w!("FanControlStatus"))? != 0 {
            return Err("请先关闭原厂自定义风扇");
        }
        let raw = setting(w!("ModeBeforeDC"))?;
        Ok(Context {
            plan: active_plan()?,
            preference: Mode::from_apmd(raw)?,
            online: online()?,
        })
    }
    fn snapshot(&mut self) -> Result<Snapshot> {
        let ctx = self.context()?;
        let type_c = self.request(Request::Adapter, &|| false)? == 1;
        let raw = self.request(Request::Mode, &|| false)?;
        if raw == 0 {
            self.request(Request::ConfirmZero, &|| false)?;
        }
        if self.context()? != ctx {
            return Err("读取期间系统状态有变");
        }
        Ok(Snapshot {
            ctx,
            ec: Mode::from_apmd(raw as u32)?,
            supply: if !ctx.online {
                Supply::Battery
            } else if type_c {
                Supply::TypeC
            } else {
                Supply::Ac
            },
        })
    }
    fn plan(&mut self, mode: Mode) -> Result<()> {
        if !online()? || daemon(false)? != self.owner || self.meter.mailbox()? != self.last {
            return Err(CONFLICT);
        }
        let guid = GUID::from_u128(GUIDS[mode as usize]);
        // SAFETY: no custom root. Only one of the three original plan GUIDs.
        if unsafe { PowerSetActiveScheme(null_mut(), &guid) } != 0 || active_plan()? != mode {
            return Err("未能激活原厂电源计划");
        }
        Ok(())
    }
    fn set(&mut self, mode: Mode, cancelled: &dyn Fn() -> bool) -> Result<()> {
        self.request(Request::Set(mode), cancelled).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_frames_and_no_blind_zero() {
        assert_eq!(&Request::Adapter.frame()[..4], &[0, 250, 6, 2]);
        assert_eq!(&Request::Mode.frame()[..4], &[0, 250, 0, 3]);
        let mut a = Request::Adapter.frame();
        assert!(Request::Adapter.decode(a).is_err());
        a[8] = 255;
        assert_eq!(Request::Adapter.decode(a), Ok(0));
        a[12] = 1;
        assert_eq!(Request::Adapter.decode(a), Ok(1));
        a[12] = 2;
        assert!(Request::Adapter.decode(a).is_err());
        for (i, m) in Mode::ALL.into_iter().enumerate() {
            let set = Request::Set(m).frame();
            assert_eq!(&set[..5], &[0, 251, 0, 3, 2 - i as u8]);
            assert_eq!(&set[5..], &[0; 27]);
            assert!(Request::Mode.decode(set).is_err());
        }
        assert!(
            Request::ConfirmZero
                .decode(Request::ConfirmZero.frame())
                .is_err()
        );
        assert_eq!(Request::ConfirmZero.decode(Request::Mode.frame()), Ok(0));
        let mut invalid = Request::Mode.frame();
        invalid[7] = 1;
        assert!(Request::Mode.decode(invalid).is_err());
    }
}
