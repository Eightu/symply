//! An on-demand child of the same executable isolates driver allocations. No named
//! endpoint, service or shell. The child only samples on a byte from its parent.
use crate::nvml::{Gpu, Sample};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
};

pub const ARG: &str = "--nvml-probe";
type Reading = Result<Sample, String>;

fn encode(sample: Sample) -> String {
    let t = sample.degrees.map(|v| v.to_string()).unwrap_or_default();
    let p = sample.milliwatts.map(|v| v.to_string()).unwrap_or_default();
    let name = sample.name.replace(['\r', '\n', '\t'], " ");
    format!("gpu\t{t}\t{p}\t{name}")
}

fn decode(line: &str) -> Reading {
    let invalid = "采集进程返回异常";
    let fields: Vec<_> = line.split('\t').collect();
    match fields.as_slice() {
        ["error", reason] if !reason.is_empty() => Err((*reason).into()),
        ["gpu", t, p, name] if !name.is_empty() && !(t.is_empty() && p.is_empty()) => Ok(Sample {
            degrees: if t.is_empty() {
                None
            } else {
                Some(t.parse().map_err(|_| invalid)?)
            },
            milliwatts: if p.is_empty() {
                None
            } else {
                Some(p.parse().map_err(|_| invalid)?)
            },
            name: (*name).into(),
        }),
        _ => Err(invalid.into()),
    }
}

pub fn serve() {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut gpu = None;
    let mut command = [0];
    while input.read_exact(&mut command).is_ok() && command == [1] {
        let device = gpu.get_or_insert_with(Gpu::open);
        let result = device.as_ref().map_err(|e| *e).and_then(Gpu::sample);
        let failed = result.is_err();
        let line = result
            .map(encode)
            .unwrap_or_else(|reason| format!("error\t{reason}"));
        if writeln!(output, "{line}").is_err() || output.flush().is_err() || failed {
            break;
        }
    }
}

pub struct Probe {
    child: Child,
    replies: Receiver<Reading>,
}

impl Probe {
    pub fn open() -> std::io::Result<Self> {
        let (send, replies) = mpsc::sync_channel(1);
        let child = Command::new(std::env::current_exe()?)
            .arg(ARG)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut probe = Self { child, replies };
        let output = probe.child.stdout.take().expect("piped stdout");
        std::thread::Builder::new()
            .name("gpu-response".into())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                loop {
                    let mut text = String::new();
                    if reader.by_ref().take(512).read_line(&mut text).is_err()
                        || !text.ends_with('\n')
                        || send
                            .send(decode(text.trim_end_matches(['\r', '\n'])))
                            .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(probe)
    }

    pub fn sample(&mut self) -> Reading {
        self.child
            .stdin
            .as_mut()
            .expect("piped stdin")
            .write_all(&[1])
            .map_err(|_| "采集进程已退出")?;
        self.replies
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => "GPU 读取超时",
                mpsc::RecvTimeoutError::Disconnected => "采集进程已退出",
            })?
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        // EOF normally closes the NVML session and the child. Only this specific
        // child may be terminated if its driver hangs on shutdown.
        self.child.stdin.take();
        // SAFETY: Child owns this process handle throughout the bounded wait.
        if unsafe { WaitForSingleObject(self.child.as_raw_handle(), 350) } != WAIT_OBJECT_0 {
            let _ = self.child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_protocol_rejects_malformed_or_missing_data() {
        let row = decode(&encode(Sample {
            name: "Test\nGPU".into(),
            degrees: Some(44),
            milliwatts: None,
        }))
        .unwrap();
        assert_eq!(row.name, "Test GPU");
        assert_eq!(row.degrees, Some(44));
        assert_eq!(row.milliwatts, None);
        for line in [
            "",
            "gpu\t\t\tTest",
            "gpu\tbad\t1\tTest",
            "gpu\t2\t-4\tTest",
            "error\toffline",
        ] {
            assert!(decode(line).is_err());
        }
    }
}
