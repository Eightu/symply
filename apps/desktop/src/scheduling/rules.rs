//! Exact-path, opt-in rules for new processes in this logon session.
use super::{
    Plan,
    process::{self, Candidate, Child},
};
use crate::{AppWindow, Session, telemetry, topology};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE},
    System::{Diagnostics::ToolHelp::*, SystemInformation::GetWindowsDirectoryW},
};

const INTERVAL: Duration = Duration::from_secs(1);
const LIMIT: usize = 24;
const MAX_TRACKED: usize = 128;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Target {
    count: usize,
    core: u8,
    apics: [u32; 2],
}

impl Target {
    fn current() -> Option<Self> {
        let count = topology::count()?;
        let rows = topology::discover(count)?;
        let (a, b) = (rows.get(4)?, rows.get(5)?);
        if a.core != b.core || a.siblings != [5] || b.siblings != [4] {
            return None;
        }
        let apics = [a.apic?, b.apic?];
        if apics[0] == apics[1] || apics.contains(&u32::MAX) {
            return None;
        }
        Some(Self {
            count,
            core: a.core,
            apics,
        })
    }
    fn plan(self) -> Plan {
        Plan {
            system: usize::MAX >> (usize::BITS as usize - self.count),
            excluded: (1 << 4) | (1 << 5),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    path: String,
    enabled: bool,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Config {
    enabled: bool,
    target: Option<Target>,
    rules: Vec<Rule>,
}

fn valid_path(value: &str) -> bool {
    let path = Path::new(value);
    let mut buf = [0u16; 512];
    // SAFETY: bounded writable buffer, size in wide characters.
    let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return false;
    }
    let windows = String::from_utf16_lossy(&buf[..n]).to_ascii_lowercase();
    let lower = value.to_ascii_lowercase();
    let bytes = value.as_bytes();
    bytes.len() > 7
        && bytes[0].is_ascii_alphabetic()
        && &bytes[1..3] == b":\\"
        && !value[2..].contains(['/', ':', '"', '*', '?'])
        && !value.chars().any(char::is_control)
        && !value
            .split('\\')
            .any(|s| s.is_empty() || s.ends_with(['.', ' ']))
        && lower.ends_with(".exe")
        && !Path::new(&lower).starts_with(windows)
        && path
            .file_name()
            .is_some_and(|name| !name.eq_ignore_ascii_case("symply.exe"))
}

fn flag(s: &str) -> Option<bool> {
    match s {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}
impl Config {
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let fields: Vec<_> = lines.next()?.split('\t').collect();
        let ["v1", enabled, count, core, a, b] = fields[..] else {
            return None;
        };
        let target = Target {
            count: count.parse().ok()?,
            core: core.parse().ok()?,
            apics: [a.parse().ok()?, b.parse().ok()?],
        };
        let mut cfg = Self {
            enabled: flag(enabled)?,
            target: Some(target),
            rules: vec![],
        };
        for line in lines {
            let (on, path) = line.split_once('\t')?;
            if !valid_path(path)
                || cfg.rules.len() >= LIMIT
                || cfg.rules.iter().any(|r| r.path.eq_ignore_ascii_case(path))
            {
                return None;
            }
            cfg.rules.push(Rule {
                path: path.into(),
                enabled: flag(on)?,
            });
        }
        Some(cfg)
    }
    fn encode(&self) -> String {
        let Some(t) = self.target else {
            return String::new();
        };
        let mut text = format!(
            "v1\t{}\t{}\t{}\t{}\t{}\n",
            u8::from(self.enabled),
            t.count,
            t.core,
            t.apics[0],
            t.apics[1]
        );
        for r in &self.rules {
            text.push_str(&format!("{}\t{}\n", u8::from(r.enabled), r.path));
        }
        text
    }
    fn active(&self) -> bool {
        self.enabled && self.target.is_some() && self.rules.iter().any(|r| r.enabled)
    }
    fn file() -> Option<PathBuf> {
        crate::data_dir().map(|d| d.join("scheduling.tsv"))
    }
    fn load() -> Option<Self> {
        let p = Self::file()?;
        if !p.try_exists().ok()? {
            return Some(Self::default());
        }
        if fs::metadata(&p).ok()?.len() > 1024 * 1024 {
            return None;
        }
        Self::parse(&fs::read_to_string(p).ok()?)
    }
    fn save(&self) -> std::io::Result<()> {
        use std::io::Write;
        let p = Self::file().ok_or_else(|| std::io::Error::other("缺少用户目录"))?;
        fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(self.encode().as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, p)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

fn name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

#[path = "snapshot.rs"]
mod snapshot;

// Name is a cheap pre-filter only. Do not open unrelated processes or read
// command lines. Authenticate the path, creation time and token separately.
fn fallback(names: &[Vec<u16>]) -> Option<HashSet<(u32, u64)>> {
    let mut ids = HashSet::new();
    let mut row = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: this snapshot is owned until CloseHandle, row is a sized output
    // and the filename is inspected only inside its fixed array.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut ok = Process32FirstW(snapshot, &mut row);
        while ok != 0 {
            if names.iter().any(|n| {
                n.len() < row.szExeFile.len()
                    && row.szExeFile[n.len()] == 0
                    && n.iter().zip(row.szExeFile.iter()).all(|(&a, &b)| {
                        a == b || (a < 128 && b < 128 && (a as u8).eq_ignore_ascii_case(&(b as u8)))
                    })
            }) {
                ids.insert((row.th32ProcessID, 0));
            }
            ok = Process32NextW(snapshot, &mut row);
        }
        let complete = GetLastError() == ERROR_NO_MORE_FILES;
        CloseHandle(snapshot);
        complete.then_some(ids)
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Report {
    since: i64,
    active: Vec<String>,
    hits: u32,
    conflicts: u32,
    skipped: u32,
    error: String,
}

#[derive(Default)]
struct Engine {
    paths: Vec<(String, u64)>,
    names: Vec<Vec<u16>>,
    seen: HashSet<(u32, u64)>,
    snapshot: snapshot::Reader,
    managed: Vec<(String, Child)>,
    target: Option<Target>,
    report: Report,
}

impl Engine {
    fn update(&mut self, cfg: &Config, now: u64) {
        let old = std::mem::take(&mut self.paths);
        if cfg.active() {
            for r in cfg.rules.iter().filter(|r| r.enabled) {
                let since = old
                    .iter()
                    .find(|(p, _)| p == &r.path)
                    .map_or(now, |(_, t)| *t);
                self.paths.push((r.path.clone(), since));
            }
        }
        self.names = self
            .paths
            .iter()
            .map(|(p, _)| name(p).to_ascii_lowercase().encode_utf16().collect())
            .collect();
        self.names.sort();
        self.names.dedup();
        self.target = cfg.target;
        self.report.error.clear();
        // Preserve observed PIDs across edits. Never reapply after an external change.
        self.maintain();
        if self.paths.is_empty() {
            self.report.since = 0;
        } else if Target::current() != self.target {
            self.report.error = "CPU 拓扑无法核实或已变化，自动规则已暂停".into();
            self.paths.clear();
            self.report.since = 0;
            self.maintain();
        } else if self.report.since == 0 {
            self.report.since = chrono::Utc::now().timestamp();
        }
    }

    fn maintain(&mut self) {
        let mut active = vec![];
        self.managed.retain(|(path, child)| {
            if child.exited() == Ok(true) {
                return false;
            }
            let matching = self.paths.iter().any(|(p, _)| p == path);
            match child.applied() {
                Ok(false) => {
                    self.report.conflicts += 1;
                    return false;
                }
                Ok(true) if !matching && child.restore().is_ok() => return false,
                Ok(true) if matching => {}
                _ => self.report.error = "存在无法核对或恢复的进程，请检查后重启目标程序".into(),
            }
            active.push(path.clone());
            true
        });
        self.report.active = active;
    }

    fn scan(&mut self) {
        if self.paths.is_empty() {
            return;
        }
        let Some(next) = self.snapshot.read(&self.names) else {
            self.report.error = "无法读取进程快照".into();
            return;
        };
        if self.report.error == "无法读取进程快照" {
            self.report.error.clear();
        }
        let mut checked = false;
        for &(pid, _) in next.difference(&self.seen) {
            let Some(candidate) = Candidate::open(pid) else {
                continue;
            };
            let Some((path, _)) = self.paths.iter().find(|(p, since)| {
                candidate.created > *since && p.eq_ignore_ascii_case(&candidate.path)
            }) else {
                continue;
            };
            if self.managed.len() >= MAX_TRACKED {
                self.report.skipped += 1;
                continue;
            }
            if !checked {
                if Target::current() != self.target {
                    self.paths.clear();
                    self.report.error = "拓扑变化，已暂停并尝试恢复".into();
                    self.report.since = 0;
                    break;
                }
                checked = true;
            }
            match candidate.restrict(self.target.unwrap().plan()) {
                Ok(Some(child)) => {
                    if child.applied() == Ok(true) {
                        self.report.hits += 1;
                    }
                    self.managed.push((path.clone(), child));
                }
                Ok(None) | Err(_) => self.report.skipped += 1,
            }
        }
        self.seen = next;
        self.maintain();
    }
}

struct Worker {
    tx: mpsc::Sender<(Config, u64)>,
    task: std::thread::JoinHandle<()>,
}

struct Controller {
    cfg: Config,
    worker: Option<Worker>,
    report: Arc<Mutex<Report>>,
    message: String,
    invalid: bool,
}

impl Controller {
    fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            drop(worker.tx);
            if worker.task.join().is_err() {
                self.message = "进程监测异常退出，请检查受限程序".into();
            }
        }
    }

    fn sync(&mut self, app: &AppWindow, changed: bool) {
        let s = app.global::<Session>();
        if !s.get_live() || !self.cfg.active() {
            self.stop();
            return;
        }
        let now = process::now();
        if let Some(w) = &self.worker {
            if !changed || w.tx.send((self.cfg.clone(), now)).is_ok() {
                return;
            }
            self.stop();
        }
        if !process::standard_token() {
            self.message = "请用普通账户运行 Symply，自动规则未启动".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let shared = self.report.clone();
        let weak = app.as_weak();
        let initial = self.cfg.clone();
        *shared.lock().unwrap() = Report::default();
        let task = std::thread::Builder::new()
            .name("app-rules".into())
            .spawn(move || {
                let mut engine = Engine::default();
                engine.update(&initial, now);
                loop {
                    engine.scan();
                    let mut last = shared.lock().unwrap();
                    if *last != engine.report {
                        *last = engine.report.clone();
                        drop(last);
                        let _ = weak.upgrade_in_event_loop(|app| {
                            let s = app.global::<Session>();
                            if super::visible(&s) {
                                s.invoke_rule_refresh();
                            }
                        });
                    } else {
                        drop(last);
                    }
                    match rx.recv_timeout(INTERVAL) {
                        Ok((cfg, time)) => engine.update(&cfg, time),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            engine.update(&Config::default(), 0);
                            *shared.lock().unwrap() = engine.report;
                            break;
                        }
                    }
                }
            });
        match task {
            Ok(task) => self.worker = Some(Worker { tx, task }),
            Err(_) => self.message = "无法启动进程监测".into(),
        }
    }

    fn show(&self, s: &Session) {
        if !super::visible(s) {
            return;
        }
        let report = self.report.lock().unwrap().clone();
        let rows = self
            .cfg
            .rules
            .iter()
            .map(|r| {
                let n = report.active.iter().filter(|p| *p == &r.path).count();
                crate::AppRule {
                    path: r.path.as_str().into(),
                    name: name(&r.path).into(),
                    enabled: r.enabled,
                    count: n as i32,
                }
            })
            .collect();
        s.set_app_rules(telemetry::model(rows));
        s.set_rules_enabled(self.cfg.enabled);
        let summary = if !report.error.is_empty() {
            report.error.clone()
        } else if self.worker.is_none() {
            "监测已停止".into()
        } else if report.since == 0 {
            "正在核对 CPU 拓扑…".into()
        } else {
            format!(
                "监测中  ·  受限 {}  ·  本次应用 {}  ·  跳过 {}  ·  外部改动 {}",
                report.active.len(),
                report.hits,
                report.skipped,
                report.conflicts
            )
        };
        s.set_rule_status(summary.into());
        s.set_rule_message(self.message.as_str().into());
        let counts = if let Some(t) = self.cfg.target.filter(|_| report.since > 0) {
            s.invoke_rule_whea(
                report.since.to_string().into(),
                t.apics[0] as i32,
                t.apics[1] as i32,
            )
        } else {
            "启用后统计目标核的 WHEA 18 / 19 记录".into()
        };
        s.set_rule_counts(counts);
    }

    fn edit(
        &mut self,
        app: &AppWindow,
        action: i32,
        index: i32,
        path: Option<PathBuf>,
    ) -> Result<(), &'static str> {
        if self.invalid {
            return Err("规则文件无效，已停止监测。请检查 scheduling.tsv");
        }
        let mut cfg = self.cfg.clone();
        match action {
            0 => cfg.enabled = !cfg.enabled,
            1 => {
                let path = path
                    .as_ref()
                    .and_then(|p| p.to_str())
                    .filter(|p| valid_path(p))
                    .ok_or("请选择 Windows 目录外的本地 EXE")?;
                if cfg.rules.len() >= LIMIT {
                    return Err("最多添加 24 个应用");
                }
                if cfg.rules.iter().any(|r| r.path.eq_ignore_ascii_case(path)) {
                    return Err("该路径已有规则");
                }
                if cfg.rules.is_empty() {
                    cfg.target = Some(Target::current().ok_or("未能确认 CPU 4 和 5 为同核线程")?);
                    cfg.enabled = true;
                }
                cfg.rules.push(Rule {
                    path: path.into(),
                    enabled: true,
                });
            }
            2 => {
                let row = cfg.rules.get_mut(index as usize).ok_or("规则不存在")?;
                row.enabled = !row.enabled;
            }
            3 if (index as usize) < cfg.rules.len() => {
                cfg.rules.remove(index as usize);
                if cfg.rules.is_empty() {
                    cfg.enabled = false;
                }
            }
            _ => return Err("规则操作无效"),
        }
        if cfg.save().is_err() {
            self.stop();
            self.cfg.enabled = false;
            return Err("保存失败，本次已暂停。重启前请检查规则文件");
        }
        self.cfg = cfg;
        self.message.clear();
        self.sync(app, true);
        Ok(())
    }
}

pub(super) fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let s = app.global::<Session>();
    let cfg = if cfg!(test) {
        Some(Config::default())
    } else {
        Config::load()
    };
    let invalid = cfg.is_none();
    let controller = Rc::new(RefCell::new(Controller {
        cfg: cfg.unwrap_or_default(),
        worker: None,
        report: Arc::default(),
        invalid,
        message: if invalid {
            "规则文件无效，已停止监测。请检查 scheduling.tsv".into()
        } else {
            String::new()
        },
    }));
    let c = controller.clone();
    let weak = app.as_weak();
    s.on_rule_refresh(move || {
        let app = weak.unwrap();
        c.borrow().show(&app.global::<Session>());
    });
    let c = controller.clone();
    let weak = app.as_weak();
    s.on_rule_sync(move |resume| {
        let app = weak.unwrap();
        c.borrow_mut().sync(&app, resume);
        c.borrow().show(&app.global::<Session>());
    });
    let c = controller.clone();
    let weak = app.as_weak();
    s.on_rule_edit(move |action, index| {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        if !super::visible(&s) {
            return;
        }
        let path = if action == 1 {
            match super::picker(&app) {
                Ok(Some(p)) if super::visible(&s) => Some(p),
                Err(e) => {
                    s.set_rule_message(e.into());
                    return;
                }
                _ => return,
            }
        } else {
            None
        };
        let mut c = c.borrow_mut();
        if let Err(e) = c.edit(&app, action, index, path) {
            c.message = e.into();
        }
        c.show(&s);
    });
    s.set_rules_view(invalid || !controller.borrow().cfg.rules.is_empty());
    controller.borrow_mut().sync(app, false);
    move || controller.borrow_mut().stop()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistence_rejects_nonlocal_ambiguous_and_malformed_paths() {
        let head = "v1\t1\t12\t2\t24\t25\n";
        let text = format!("{head}1\tD:\\My tools\\test.exe\n0\tD:\\例子\\test.exe\n");
        let cfg = Config::parse(&text).unwrap();
        assert_eq!(cfg.encode(), text);
        assert!(cfg.active());
        assert!(!Config::default().active());
        for path in [
            r"test.exe",
            r"\\share\test.exe",
            r"C:\bin\..\test.exe",
            r"C:\foo.bat",
            r"C:\Symply.exe",
            r"D:\bin\foo.exe:bar.exe",
            "C:\\a\tb.exe",
        ] {
            assert!(
                Config::parse(&format!("{head}1\t{path}")).is_none(),
                "{path}"
            );
        }
        assert!(Config::parse(&format!("{text}1\td:\\MY TOOLS\\test.exe")).is_none());
        assert!(Config::parse(&format!("{head}2\tD:\\a.exe")).is_none());
        assert!(Config::parse("").is_none());
    }

    #[test]
    fn no_worker_or_process_access_for_disabled_or_empty_config() {
        let mut engine = Engine::default();
        engine.update(&Config::default(), 123);
        engine.scan();
        assert!(engine.seen.is_empty() && engine.managed.is_empty());
        assert_eq!(engine.report.since, 0);
        assert!(
            !Config {
                enabled: true,
                ..Default::default()
            }
            .active()
        );
    }

    #[test]
    #[ignore = "inert child for local_rule_lifecycle"]
    fn sleeper() {
        std::thread::sleep(Duration::from_secs(12));
    }

    #[test]
    #[ignore = "Windows process rule lifecycle with private test processes"]
    fn local_rule_lifecycle() {
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        use windows_sys::Win32::System::Threading::{
            CREATE_NO_WINDOW, GetProcessAffinityMask, SetProcessAffinityMask,
        };
        let exe = std::env::current_exe().unwrap();
        let spawn = || {
            std::process::Command::new(&exe)
                .args(["--ignored", "--exact", "scheduling::rules::tests::sleeper"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap()
        };
        let mask = |child: &std::process::Child| {
            let (mut p, mut sys) = (0, 0);
            // SAFETY: read back only a child owned by this test.
            assert_ne!(
                unsafe { GetProcessAffinityMask(child.as_raw_handle(), &mut p, &mut sys) },
                0
            );
            p
        };
        let target = Target::current().unwrap();
        let original = target.plan().system;
        let expected = target.plan().apply(original, original).unwrap();
        let mut cfg = Config {
            enabled: true,
            target: Some(target),
            rules: vec![Rule {
                enabled: true,
                path: exe.to_str().unwrap().into(),
            }],
        };
        let mut engine = Engine::default();
        let mut existing = spawn();
        std::thread::sleep(Duration::from_millis(50));
        let since = process::now();
        engine.update(&cfg, since);
        engine.scan();
        assert_eq!(mask(&existing), original);
        let mut fresh = spawn();
        std::thread::sleep(Duration::from_millis(100));
        engine.scan();
        assert_eq!(mask(&fresh), expected);
        assert_eq!(engine.report.hits, 1);
        assert_eq!(mask(&existing), original);
        cfg.rules[0].enabled = false;
        engine.update(&cfg, process::now());
        assert_eq!(mask(&fresh), original);
        cfg.rules[0].enabled = true;
        engine.update(&cfg, process::now());
        let mut conflict = spawn();
        std::thread::sleep(Duration::from_millis(100));
        engine.scan();
        assert_eq!(mask(&conflict), expected);
        assert_eq!(mask(&fresh), original);
        // SAFETY: simulate another scheduler on our private disposable child.
        assert_ne!(
            unsafe { SetProcessAffinityMask(conflict.as_raw_handle(), original) },
            0
        );
        engine.scan();
        engine.update(&cfg, process::now());
        engine.scan();
        assert_eq!(engine.report.conflicts, 1);
        assert_eq!(mask(&conflict), original);
        cfg.target.as_mut().unwrap().apics.swap(0, 1);
        engine.update(&cfg, process::now());
        assert!(!engine.report.error.is_empty() && engine.paths.is_empty());
        println!(
            "original={original:X} applied={expected:X} existing={:X} restored={:X} external={:X}",
            mask(&existing),
            mask(&fresh),
            mask(&conflict)
        );
        for c in [&mut existing, &mut fresh, &mut conflict] {
            c.kill().unwrap();
            c.wait().unwrap();
        }
    }
}
