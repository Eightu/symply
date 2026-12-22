#![cfg(windows)]

use std::{
    io::Write,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[test]
#[ignore = "reads the first NVIDIA device through the actual child process"]
fn local_probe() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_symply"))
        .arg("--nvml-probe")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Two requests share a process. The end of the request pipe must cause exit.
    child.stdin.take().unwrap().write_all(&[1, 1]).unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(12) {
            let _ = child.kill();
            panic!("GPU helper did not exit on EOF");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let rows: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("gpu\t"))
        .collect();
    assert_eq!(rows.len(), 2);
    for line in rows {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 4);
        assert!(fields[1].parse::<i32>().is_ok() || fields[2].parse::<u32>().is_ok());
        assert!(!fields[3].is_empty());
    }
}
