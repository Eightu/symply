//! No PID lookup. Only a new, initially suspended child can enter this module.
use super::Plan;
use std::{
    ffi::OsStr,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::*,
};

pub(super) struct Child {
    handle: OwnedHandle,
    pid: u32,
    original: usize,
    applied: usize,
    system: usize,
}

fn masks(handle: HANDLE) -> Result<(usize, usize), String> {
    let (mut process, mut system) = (0, 0);
    // SAFETY: live process handle borrowed from its owner, two writable outputs.
    if unsafe { GetProcessAffinityMask(handle, &mut process, &mut system) } == 0 {
        return Err(error("无法读取进程亲和性"));
    }
    Ok((process, system))
}

fn error(action: &str) -> String {
    format!("{action} · {}", std::io::Error::last_os_error())
}

fn set(handle: HANDLE, mask: usize, system: usize) -> Result<(), String> {
    // SAFETY: borrowed handle of our own child, mask validated against the system.
    if unsafe { SetProcessAffinityMask(handle, mask) } == 0 {
        return Err(error("无法设置进程亲和性"));
    }
    if masks(handle)? != (mask, system) {
        return Err("亲和性回读不一致，请检查进程状态".into());
    }
    Ok(())
}

pub(super) fn standard_token() -> bool {
    // SAFETY: the pseudo-handle is valid for this process.
    unsafe { logon(GetCurrentProcess()).is_some() }
}

// Token authentication IDs distinguish logon sessions, including other users.
fn logon(process: HANDLE) -> Option<(i32, u32)> {
    use windows_sys::Win32::Security::{TOKEN_STATISTICS, TokenStatistics};
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0;
    let mut handle = std::ptr::null_mut();
    // SAFETY: caller holds a live process handle. Adopt its returned token once.
    // The writable output matches TokenElevation.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut handle) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(handle);
        let mut stats = TOKEN_STATISTICS::default();
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            std::ptr::from_mut(&mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        ) == 0
            || elevation.TokenIsElevated != 0
            || GetTokenInformation(
                token.as_raw_handle(),
                TokenStatistics,
                std::ptr::from_mut(&mut stats).cast(),
                size_of::<TOKEN_STATISTICS>() as u32,
                &mut len,
            ) == 0
        {
            return None;
        }
        Some((
            stats.AuthenticationId.HighPart,
            stats.AuthenticationId.LowPart,
        ))
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

pub(super) fn launch(path: &Path, terminal: bool, plan: Plan) -> Result<Child, String> {
    if !standard_token() {
        return Err("请以普通用户身份启动 Symply".into());
    }
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || !path.is_file()
        || path.canonicalize().ok() == std::env::current_exe().and_then(|p| p.canonicalize()).ok()
    {
        return Err("请选择其他有效的 EXE 文件".into());
    }
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from);
    let dir = if terminal {
        home.as_deref()
    } else {
        path.parent()
    };
    start(
        path,
        if terminal { " /D" } else { "" },
        dir,
        plan,
        CREATE_NEW_CONSOLE,
    )
}

// args is always a fixed internal suffix, never shell text from the UI.
fn start(
    path: &Path,
    args: &str,
    dir: Option<&Path>,
    plan: Plan,
    flags: u32,
) -> Result<Child, String> {
    let exe = wide(path.as_os_str());
    let cwd = dir.map(|d| wide(d.as_os_str()));
    let mut line: Vec<u16> = [34]
        .into_iter()
        .chain(path.as_os_str().encode_wide())
        .chain([34])
        .chain(args.encode_utf16())
        .chain([0])
        .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: explicit executable, writable terminated command line, optional terminated
    // working directory and valid structures for the call. No handle inheritance.
    if unsafe {
        CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            flags | CREATE_SUSPENDED,
            null(),
            cwd.as_ref().map_or(null(), |d| d.as_ptr()),
            &startup,
            &mut info,
        )
    } == 0
    {
        return Err(error("启动失败"));
    }
    // SAFETY: successful creation transfers two separate handles, each adopted once.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess),
            OwnedHandle::from_raw_handle(info.hThread),
        )
    };
    let handle = process.as_raw_handle();
    let prepare = || {
        let (original, system) = masks(handle)?;
        let applied = plan.apply(original, system)?;
        set(handle, applied, system)?;
        // SAFETY: this is the owned primary thread, suspended once at creation.
        if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
            return Err("无法确认主线程正常恢复".to_owned());
        }
        Ok((original, system, applied))
    };
    match prepare() {
        Ok((original, system, applied)) => Ok(Child {
            handle: process,
            pid: info.dwProcessId,
            original,
            applied,
            system,
        }),
        Err(reason) => {
            // SAFETY: setup failed before handoff. Never terminate a managed/running session.
            if unsafe { TerminateProcess(handle, 1) } == 0 {
                return Err(format!(
                    "{reason}，请核查未完成启动的 PID {}",
                    info.dwProcessId
                ));
            }
            Err(reason)
        }
    }
}

impl Child {
    pub(super) fn exited(&self) -> Result<bool, String> {
        // SAFETY: nonblocking test of the retained child handle, immune to PID reuse.
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(error("无法查询进程")),
        }
    }

    pub(super) fn applied(&self) -> Result<bool, String> {
        Ok(masks(self.handle.as_raw_handle())? == (self.applied, self.system))
    }

    pub(super) fn check(&self) -> Result<Option<String>, String> {
        if !self.applied()? {
            return Ok(None);
        }
        Ok(Some(format!(
            "PID {}  ·  已核对 {} 个可用 CPU  ·  0x{:X}",
            self.pid,
            self.applied.count_ones(),
            self.applied
        )))
    }
    pub(super) fn restore(&self) -> Result<(), String> {
        if !self.applied()? {
            return Err("进程亲和性已变化，取消恢复".into());
        }
        set(self.handle.as_raw_handle(), self.original, self.system)
    }
}

pub(super) fn now() -> u64 {
    use windows_sys::Win32::{
        Foundation::FILETIME, System::SystemInformation::GetSystemTimeAsFileTime,
    };
    let mut t = FILETIME::default();
    // SAFETY: initialized, writable FILETIME.
    unsafe {
        GetSystemTimeAsFileTime(&mut t);
    }
    ((t.dwHighDateTime as u64) << 32) | u64::from(t.dwLowDateTime)
}

// Open only a basename candidate. All checks and the eventual write use
// the same handle. Never identify a process by a previously recorded PID.
pub(super) struct Candidate {
    pub path: String,
    pub created: u64,
    handle: OwnedHandle,
    pid: u32,
}

impl Candidate {
    pub fn open(pid: u32) -> Option<Self> {
        use windows_sys::Win32::Foundation::FILETIME;
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        // SAFETY: no inherited handles, take ownership only on success.
        let handle = unsafe {
            let h = OpenProcess(
                PROCESS_QUERY_INFORMATION | PROCESS_SET_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if h.is_null() {
                return None;
            }
            OwnedHandle::from_raw_handle(h)
        };
        let h = handle.as_raw_handle();
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let mut critical = 1;
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the handle stays live, the output buffers are distinct and
        // the size is in UTF-16 units. Reject unknown protection or logon.
        unsafe {
            if IsProcessCritical(h, &mut critical) == 0
                || critical != 0
                || GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) == 0
                || QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) == 0
                || logon(h)? != logon(GetCurrentProcess())?
            {
                return None;
            }
        }
        let path = String::from_utf16(buf.get(..len as usize)?).ok()?;
        let created = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
        Some(Self {
            path,
            created,
            handle,
            pid,
        })
    }

    pub fn restrict(self, plan: Plan) -> Result<Option<Child>, String> {
        let handle = self.handle.as_raw_handle();
        let (original, system) = masks(handle)?;
        // Leave inherited, manually tuned or otherwise restricted processes alone.
        if original != system {
            return Ok(None);
        }
        let applied = plan.apply(original, system)?;
        // SAFETY: same validated process handle, limited to a subset of its mask.
        if unsafe { SetProcessAffinityMask(handle, applied) } == 0 {
            return Err(error("规则应用失败"));
        }
        // Retain the handle even if the read-back fails, so recovery remains possible.
        Ok(Some(Child {
            handle: self.handle,
            pid: self.pid,
            original,
            applied,
            system,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        thread::sleep,
        time::{Duration, Instant},
    };

    fn current() -> (usize, usize) {
        // SAFETY: pseudo handle for this test process, borrowed for one query.
        masks(unsafe { GetCurrentProcess() }).unwrap()
    }

    fn sample() -> usize {
        let mask = current().0;
        let mut seen = 0;
        for _ in 0..96 {
            // SAFETY: scalar processor query in a verified single group.
            let bit = 1usize << unsafe { GetCurrentProcessorNumber() };
            assert_ne!(mask & bit, 0);
            seen |= bit;
            sleep(Duration::from_millis(2));
        }
        seen
    }

    #[test]
    #[ignore = "helper for local_scheduling"]
    fn grandchild() {
        println!("sample={} seen={:X}", current().0, sample());
    }

    #[test]
    #[ignore = "helper for local_scheduling"]
    fn sampler() {
        let (mask, system) = current();
        if mask == system {
            return;
        }
        let seen = sample();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "scheduling::process::tests::grandchild",
                "--nocapture",
            ])
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && report.contains(&format!("sample={mask} seen=")));
        let path = result_path(std::process::id());
        let line = report.lines().find(|s| s.contains("sample=")).unwrap();
        fs::write(
            path,
            format!("child mask={mask:X} seen={seen:X} grandchild {line}"),
        )
        .unwrap();
        for _ in 0..500 {
            if current().0 == system {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("original mask was not restored");
    }

    fn result_path(pid: u32) -> PathBuf {
        std::env::temp_dir().join(format!("symply-schedule-{pid}.txt"))
    }

    #[test]
    #[ignore = "opt-in single-group Windows check with disposable test processes"]
    fn local_scheduling() {
        assert!(standard_token());
        let before = current();
        assert_eq!(before.0, before.1);
        let options = super::super::discover().unwrap();
        let choice = options
            .iter()
            .find(|o| o.plan.excluded == (1 << 4 | 1 << 5))
            .or_else(|| options.iter().find(|o| o.plan.excluded.count_ones() > 1))
            .unwrap_or(&options[0]);
        println!("{}  original={:X}", choice.detail, before.0);
        let exe = std::env::current_exe().unwrap();
        assert!(launch(&exe, false, choice.plan).is_err());
        let terminal = super::super::cmd().unwrap();
        let prompt = start(
            &terminal,
            " /D /C exit 0",
            None,
            choice.plan,
            CREATE_NO_WINDOW,
        )
        .unwrap();
        // SAFETY: wait on our own short-lived command prompt.
        assert_eq!(
            unsafe { WaitForSingleObject(prompt.handle.as_raw_handle(), 5000) },
            WAIT_OBJECT_0
        );
        assert!(prompt.exited().unwrap());
        let args = " --ignored --exact scheduling::process::tests::sampler --nocapture";
        let child = start(&exe, args, None, choice.plan, CREATE_NO_WINDOW).unwrap();
        let path = result_path(child.pid);
        let now = Instant::now();
        while !path.exists() {
            assert!(!child.exited().unwrap() && now.elapsed() < Duration::from_secs(12));
            sleep(Duration::from_millis(20));
        }
        let report = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        println!("{report}");
        assert!(report.starts_with(&format!("child mask={:X} ", child.applied)));
        assert_eq!(child.applied & choice.plan.excluded, 0);
        let handle = child.handle.as_raw_handle();
        if child.applied.count_ones() > 1 {
            let other = child.applied & (child.applied - 1);
            set(handle, other, child.system).unwrap();
            assert!(child.restore().is_err());
            assert_eq!(masks(handle).unwrap().0, other);
            set(handle, child.applied, child.system).unwrap();
        }
        child.restore().unwrap();
        // SAFETY: wait on our owned child and read its final test result.
        unsafe {
            assert_eq!(WaitForSingleObject(handle, 7000), WAIT_OBJECT_0);
            let mut code = 1;
            assert_ne!(GetExitCodeProcess(handle, &mut code), 0);
            assert_eq!(code, 0);
        }
        assert!(child.exited().unwrap());
        assert_eq!(current(), before);
        println!("restored={:X} parent={:X}", child.original, current().0);
    }
}
