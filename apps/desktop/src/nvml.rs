//! Driver-owned NVIDIA Management Library. All calls and handles stay on the sampling thread.
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::ffi::{c_char, c_void};

type Device = *mut c_void;
type Lifecycle = unsafe extern "C" fn() -> u32;
type Handle = unsafe extern "C" fn(u32, *mut Device) -> u32;
type Name = unsafe extern "C" fn(Device, *mut c_char, u32) -> u32;
type Temp = unsafe extern "C" fn(Device, *mut Temperature) -> u32;
type LegacyTemp = unsafe extern "C" fn(Device, u32, *mut u32) -> u32;
type Power = unsafe extern "C" fn(Device, *mut u32) -> u32;

// nvmlTemperature_v1_t. NVML encodes the ABI version in the high byte.
#[repr(C)]
struct Temperature {
    version: u32,
    sensor: u32,
    degrees: i32,
}

pub struct Sample {
    pub name: String,
    pub degrees: Option<i32>,
    pub milliwatts: Option<u32>,
}

fn reason(code: u32) -> &'static str {
    match code {
        3 => "设备不支持此读数",
        4 => "没有读取权限",
        6 => "未发现 NVIDIA GPU",
        9 => "显卡驱动未运行",
        15 => "GPU 已断开",
        _ => "无法读取 GPU",
    }
}

pub struct Gpu {
    _library: Library,
    shutdown: Lifecycle,
    device: Device,
    name: String,
    temp: Option<Temp>,
    legacy_temp: Option<LegacyTemp>,
    power: Option<Power>,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: only constructed after successful init. Library drops after shutdown.
        unsafe {
            (self.shutdown)();
        }
    }
}

impl Gpu {
    pub fn open() -> Result<Self, &'static str> {
        // SAFETY: only the system directory is searched, never the executable or working
        // directory. Signatures follow the NVIDIA nvml.h C ABI. Function pointers never
        // outlive the library. The driver owns the opaque device until shutdown.
        unsafe {
            let lib = Library::load_with_flags("nvml.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| "无法加载 NVIDIA 驱动库")?;
            let missing = "驱动缺少 NVML 接口";
            let init = *lib.get::<Lifecycle>(b"nvmlInit_v2").map_err(|_| missing)?;
            let shutdown = *lib.get::<Lifecycle>(b"nvmlShutdown").map_err(|_| missing)?;
            let handle = *lib
                .get::<Handle>(b"nvmlDeviceGetHandleByIndex_v2")
                .map_err(|_| missing)?;
            let code = init();
            if code != 0 {
                return Err(reason(code));
            }
            let mut gpu = Self {
                device: std::ptr::null_mut(),
                name: "NVIDIA GPU 0".into(),
                shutdown,
                temp: lib
                    .get::<Temp>(b"nvmlDeviceGetTemperatureV")
                    .ok()
                    .map(|f| *f),
                legacy_temp: lib
                    .get::<LegacyTemp>(b"nvmlDeviceGetTemperature")
                    .ok()
                    .map(|f| *f),
                power: lib
                    .get::<Power>(b"nvmlDeviceGetPowerUsage")
                    .ok()
                    .map(|f| *f),
                _library: lib,
            };
            let code = handle(0, &mut gpu.device);
            if code != 0 {
                return Err(reason(code));
            }
            if gpu.device.is_null() {
                return Err("未发现 NVIDIA GPU");
            }
            if let Ok(name) = gpu._library.get::<Name>(b"nvmlDeviceGetName") {
                let mut buf = [0u8; 128];
                if name(gpu.device, buf.as_mut_ptr().cast(), buf.len() as u32) == 0
                    && let Some(end) = buf.iter().position(|&c| c == 0)
                    && end > 0
                {
                    gpu.name = String::from_utf8_lossy(&buf[..end]).into_owned();
                }
            }
            Ok(gpu)
        }
    }

    fn temperature(&self) -> Result<i32, u32> {
        // SAFETY: valid device, writable v1 struct or scalar output. Sensor 0 is the GPU die.
        unsafe {
            if let Some(read) = self.temp {
                let mut data = Temperature {
                    version: (1 << 24) | size_of::<Temperature>() as u32,
                    sensor: 0,
                    degrees: 0,
                };
                let code = read(self.device, &mut data);
                if code == 0 {
                    return Ok(data.degrees);
                }
                if !matches!(code, 3 | 25) {
                    return Err(code);
                }
            }
            let read = self.legacy_temp.ok_or(3u32)?;
            let mut value = 0;
            let code = read(self.device, 0, &mut value);
            if code == 0 {
                i32::try_from(value).map_err(|_| 3)
            } else {
                Err(code)
            }
        }
    }

    pub fn sample(&self) -> Result<Sample, &'static str> {
        let temp = self.temperature();
        let power = self.power.ok_or(3u32).and_then(|read| {
            let mut value = 0;
            // SAFETY: device belongs to this live session and value is a writable unsigned int.
            let code = unsafe { read(self.device, &mut value) };
            if code == 0 { Ok(value) } else { Err(code) }
        });
        if let (Err(t), Err(p)) = (temp, power) {
            return Err(reason(if t == 3 { p } else { t }));
        }
        Ok(Sample {
            name: self.name.clone(),
            degrees: temp.ok(),
            milliwatts: power.ok(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads the first local NVIDIA device, which may wake a discrete GPU"]
    fn local_gpu() {
        for _ in 0..2 {
            let gpu = Gpu::open().unwrap();
            let s = gpu.sample().unwrap();
            println!(
                "GPU temperature {:?} °C, power {:?} mW",
                s.degrees, s.milliwatts
            );
            assert!(s.degrees.is_some() || s.milliwatts.is_some());
        }
    }
}
