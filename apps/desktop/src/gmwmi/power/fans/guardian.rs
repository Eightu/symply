//! Private anonymous pipes. The helper can only relinquish a session.
//! No service, open endpoint, or writes in response to a saved preference.
use super::*;
use std::{
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command as Process, Stdio},
    sync::mpsc,
};

pub(crate) const ARG: &str = "--fan-recovery";
const LIMIT: Duration = Duration::from_secs(10);
const LOG: &str = "fan-recovery.txt";
const LOG_ERROR: &str = "无法保存风扇恢复记录";
pub(super) const IDLE: &str = "未接管风扇";

fn read_log(path: &std::path::Path) -> String {
    if !fs::metadata(path).is_ok_and(|m| m.len() <= 8192) {
        return String::new();
    }
    fs::read_to_string(path).unwrap_or_default()
}
pub(crate) fn history() -> String {
    if cfg!(test) {
        return String::new();
    }
    crate::data_dir()
        .map(|d| read_log(&d.join(LOG)))
        .unwrap_or_default()
        .lines()
        .last()
        .unwrap_or_default()
        .to_owned()
}
fn save(dir: &std::path::Path, note: &str) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(LOG);
    let prev = read_log(&path);
    let mut next = prev.lines().rev().take(15).collect::<Vec<_>>();
    next.reverse();
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        for line in next {
            writeln!(file, "{line}")?;
        }
        writeln!(
            file,
            "{}  {note}",
            chrono::Local::now().format("%m-%d %H:%M:%S")
        )?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
pub(super) fn record(note: &str) -> Result<()> {
    save(&crate::data_dir().ok_or(LOG_ERROR)?, note).map_err(|_| LOG_ERROR)
}

// A direct invocation from a shell must not be able to arm the helper.
// Validate the OS-reported parent and its executable before touching WMI.
fn parent_matches() -> bool {
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, System::Diagnostics::ToolHelp::*};
    // SAFETY: the snapshot and query handle each have one owner. Entry and
    // image buffers are initialized and used only for synchronous calls.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(snap, &mut entry);
        while found != 0 && entry.th32ProcessID != std::process::id() {
            found = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
        if found == 0 {
            return false;
        }
        let parent = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            entry.th32ParentProcessID,
        );
        if parent.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(parent, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(parent);
        ok != 0
            && std::env::current_exe()
                .is_ok_and(|p| p.as_os_str() == std::ffi::OsString::from_wide(&buf[..n as usize]))
    }
}

#[derive(Debug, PartialEq)]
enum Cause {
    Normal,
    Lost,
}
fn listen(rx: &Receiver<u8>, timeout: Duration) -> (Cause, bool, Option<[u8; 32]>) {
    let mut requested = false;
    let mut pinned = None;
    loop {
        match rx.recv_timeout(timeout) {
            Ok(b'H') => continue,
            Ok(b'M') if !requested => requested = true,
            // Pin the exact response for comparison only. Never pass pipe data to WMI.
            Ok(b'V') if requested && pinned.is_none() => {
                let mut data = [0; 32];
                let start = Instant::now();
                for byte in &mut data {
                    let Ok(value) = rx.recv_timeout(timeout.saturating_sub(start.elapsed())) else {
                        return (Cause::Lost, requested, None);
                    };
                    *byte = value;
                }
                pinned = Some(data);
            }
            Ok(b'R') => return (Cause::Normal, requested, pinned),
            _ => return (Cause::Lost, requested, pinned),
        }
    }
}

fn reply(byte: u8) -> bool {
    let mut out = std::io::stdout().lock();
    out.write_all(&[byte]).and_then(|_| out.flush()).is_ok()
}

pub(crate) fn serve() {
    if !parent_matches() {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(2);
    if thread::Builder::new()
        .name("fan-pipe".into())
        .spawn(move || {
            for b in std::io::stdin()
                .lock()
                .bytes()
                .map_while(std::result::Result::ok)
            {
                if tx.send(b).is_err() {
                    break;
                }
            }
        })
        .is_err()
    {
        return;
    }
    let initial = match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(v @ 0..=1) => v,
        _ => return,
    };
    // The desktop has already observed 5.5 s of exclusive, quiet operation.
    // Connect again independently, without issuing any command on enrolment.
    let Ok(mut hw) = Device::connect() else {
        return;
    };
    if hw.last != flag_reply(initial) || !hw.context().is_ok_and(|c| c.online) {
        return;
    }
    if record(PENDING).is_err() {
        reply(b'L');
        return;
    }
    if !reply(b'A') {
        let _ = record(IDLE);
        return;
    }
    let (cause, requested, pinned) = listen(&rx, LIMIT);
    let (state, code) = match restore(&mut hw, initial, requested, pinned) {
        Ok(false) => (IDLE, b'I'),
        Ok(true) if cause == Cause::Lost => (WATCH_RETURN, b'W'),
        Ok(true) => (RETURNED, b'D'),
        Err(CONTESTED | CONFLICT) => (CONTESTED, b'C'),
        Err(_) => (UNCONFIRMED, b'E'),
    };
    let saved = record(state).is_ok();
    reply(if saved || !matches!(code, b'D' | b'W' | b'I') {
        code
    } else {
        b'L'
    });
}

pub(super) enum Failure {
    Exited,
    Unknown,
}
pub(super) struct Watch {
    child: Child,
    input: ChildStdin,
    reply: Receiver<u8>,
    last: Instant,
    pub(super) requested: bool,
    pub(super) pinned: Option<[u8; 32]>,
}
impl Watch {
    pub(super) fn start(initial: u8) -> Result<Self> {
        let mut child = Process::new(std::env::current_exe().map_err(|_| WATCH)?)
            .arg(ARG)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| WATCH)?;
        let (tx, reply) = mpsc::channel();
        let stdout = child.stdout.take().ok_or(WATCH)?;
        thread::Builder::new()
            .name("fan-ack".into())
            .spawn(move || {
                let mut stream = std::io::BufReader::new(stdout);
                let mut byte = [0];
                while stream.read_exact(&mut byte).is_ok() {
                    if tx.send(byte[0]).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| WATCH)?;
        let mut input = child.stdin.take().ok_or(WATCH)?;
        input.write_all(&[initial]).map_err(|_| WATCH)?;
        match reply.recv_timeout(Duration::from_secs(5)) {
            Ok(b'A') => Ok(Self {
                child,
                input,
                reply,
                last: Instant::now(),
                requested: false,
                pinned: None,
            }),
            Ok(b'L') => Err(LOG_ERROR),
            _ => Err(WATCH),
        }
    }
    pub(super) fn beat(&mut self) -> Result<()> {
        if self.last.elapsed() >= LIMIT / 2 || self.child.try_wait().map_err(|_| WATCH)?.is_some() {
            return Err(WATCH);
        }
        self.input.write_all(b"H").map_err(|_| WATCH)?;
        self.last = Instant::now();
        Ok(())
    }
    pub(super) fn authorize(&mut self) -> Result<()> {
        if self.requested {
            return Err(WATCH);
        }
        self.beat()?;
        self.input.write_all(b"M").map_err(|_| WATCH)?;
        self.requested = true;
        Ok(())
    }
    pub(super) fn pin(&mut self, status: [u8; 32]) -> Result<()> {
        self.pinned = Some(status);
        self.input
            .write_all(b"V")
            .and_then(|_| self.input.write_all(&status))
            .map_err(|_| WATCH)
    }
    pub(super) fn finish(mut self) -> std::result::Result<&'static str, Failure> {
        let _ = self.input.write_all(b"R");
        drop(self.input);
        match self.reply.recv_timeout(Duration::from_secs(6)) {
            Ok(b'D') => Ok(RETURNED),
            Ok(b'I') => Ok(IDLE),
            Ok(b'W') => Ok(WATCH_RETURN),
            Ok(b'C') => Ok(CONTESTED),
            Ok(b'L') => Ok("恢复记录保存失败，请核对原厂风扇"),
            Ok(_) => Ok(UNCONFIRMED),
            Err(_) => {
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(500) {
                    if matches!(self.child.try_wait(), Ok(Some(_))) {
                        return Err(Failure::Exited);
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(Failure::Unknown)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_stop_from_eof_stall_and_invalid_sequence() {
        let (tx, rx) = mpsc::channel();
        assert_eq!(listen(&rx, Duration::ZERO), (Cause::Lost, false, None));
        for b in b"HMHV".iter().copied().chain([82; 32]).chain(*b"R") {
            tx.send(b).unwrap();
        }
        assert_eq!(
            listen(&rx, Duration::ZERO),
            (Cause::Normal, true, Some([82; 32]))
        );
        for b in b"MM" {
            tx.send(*b).unwrap();
        }
        assert_eq!(listen(&rx, Duration::ZERO), (Cause::Lost, true, None));
        tx.send(b'M').unwrap();
        drop(tx);
        assert_eq!(listen(&rx, LIMIT), (Cause::Lost, true, None));
    }
    #[test]
    fn journal_limits_and_keeps_latest_result() {
        let dir = std::env::temp_dir().join(format!("symply-log-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for _ in 0..16 {
            save(&dir, PENDING).unwrap();
        }
        save(&dir, RETURNED).unwrap();
        let path = dir.join(LOG);
        let lines = read_log(&path);
        assert_eq!(lines.lines().count(), 16);
        assert!(lines.trim_end().ends_with(RETURNED));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
