//! Optional NVIDIA sampling is independent of CPU power and WHEA.
use crate::{
    AppWindow, Session,
    nvml::Sample,
    probe::Probe,
    sampling::{self, Sampler},
};
use slint::ComponentHandle;

type Reading = Result<Sample, String>;

fn active(s: &Session) -> bool {
    sampling::overview(s) && s.get_gpu_enabled()
}

fn present(s: &Session, result: Reading) {
    s.set_gpu_failed(result.is_err());
    match result {
        Ok(sample) => {
            s.set_gpu_name(sample.name.into());
            s.set_gpu_temperature(
                sample
                    .degrees
                    .map_or_else(|| "—".into(), |v| v.to_string().into()),
            );
            s.set_gpu_power(sample.milliwatts.map_or_else(
                || "—".into(),
                |v| format!("{:.1}", f64::from(v) / 1000.).into(),
            ));
            s.set_gpu_status(
                match (sample.degrees, sample.milliwatts) {
                    (None, _) => "温度不可用",
                    (_, None) => "功耗不可用",
                    _ if s.get_interval() == 2 => "只读  ·  每 2 秒更新",
                    _ => "只读  ·  每秒更新",
                }
                .into(),
            );
        }
        Err(text) => reset(s, &text),
    }
}

fn reset(s: &Session, status: &str) {
    s.set_gpu_name("NVIDIA GPU".into());
    s.set_gpu_temperature("—".into());
    s.set_gpu_power("—".into());
    s.set_gpu_status(status.into());
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let s = app.global::<Session>();
    let owner = Sampler::new();
    let sampler = owner.clone();
    let w = app.as_weak();
    s.on_gpu_sync(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        if s.get_foreground() {
            s.set_gpu_failed(false);
            reset(
                &s,
                if active(&s) {
                    "正在连接…"
                } else {
                    "开启后可能唤醒独显"
                },
            );
        }
        sampler.update(
            &app,
            "nvml",
            s.get_gpu_enabled(),
            || {
                let mut gpu = Probe::open().map_err(|_| "无法启动采集进程")?;
                Ok(move |_: &mut std::time::Duration| gpu.sample())
            },
            present,
        );
    });
    let w = app.as_weak();
    s.on_gpu_toggle(move || {
        let app = w.unwrap();
        let s = app.global::<Session>();
        let enabled = !s.get_gpu_enabled();
        s.set_gpu_enabled(enabled);
        s.invoke_gpu_sync();
        if !cfg!(test) && save(enabled).is_err() {
            s.set_message("无法保存 GPU 采样偏好".into());
        }
    });
    move || owner.shutdown()
}

fn save(enabled: bool) -> std::io::Result<()> {
    let dir =
        crate::data_dir().ok_or_else(|| std::io::Error::other("missing app data directory"))?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("gpu.txt"), if enabled { "on" } else { "off" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_opted_in_live_overview_samples() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        for mode in 0..3 {
            for page in 0..5 {
                for visible in [false, true] {
                    for enabled in [false, true] {
                        s.set_mode(mode);
                        s.set_page(page);
                        s.set_foreground(visible);
                        s.set_gpu_enabled(enabled);
                        assert_eq!(active(&s), mode != 0 && page == 0 && visible && enabled);
                    }
                }
            }
        }
    }

    #[test]
    fn missing_fields_and_disconnect_never_show_stale_or_fake_values() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        present(
            &s,
            Ok(Sample {
                name: "Test".into(),
                degrees: None,
                milliwatts: Some(12876),
            }),
        );
        assert_eq!(s.get_gpu_temperature().as_str(), "—");
        assert_eq!(s.get_gpu_power().as_str(), "12.9");
        present(
            &s,
            Ok(Sample {
                name: "Test".into(),
                degrees: Some(52),
                milliwatts: None,
            }),
        );
        assert_eq!(s.get_gpu_temperature().as_str(), "52");
        assert_eq!(s.get_gpu_power().as_str(), "—");
        present(&s, Err("断开".into()));
        assert!(s.get_gpu_failed());
        assert_eq!(s.get_gpu_temperature().as_str(), "—");
        assert_eq!(s.get_gpu_power().as_str(), "—");
    }
}
