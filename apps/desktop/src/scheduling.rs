//! One explicitly launched process at a time. No rules, PID scan or timer.
mod process;
mod rules;

use crate::{
    AppWindow, Session, telemetry,
    topology::{self, Processor},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use windows_sys::{
    Win32::{System::SystemInformation::GetSystemDirectoryW, UI::Controls::Dialogs::*},
    core::w,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    system: usize,
    excluded: usize,
}

impl Plan {
    fn apply(self, original: usize, system: usize) -> Result<usize, String> {
        let remaining = original & !self.excluded;
        if self.system != system
            || original & !system != 0
            || self.excluded & !original != 0
            || remaining == 0
            || remaining == original
        {
            return Err("进程可用范围与选择不兼容，已取消启动".into());
        }
        Ok(remaining)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Choice {
    label: String,
    detail: String,
    plan: Plan,
}

fn choices(rows: &[Processor]) -> Option<Vec<Choice>> {
    let n = rows.len();
    if !(2..=usize::BITS as usize).contains(&n) {
        return None;
    }
    let system = usize::MAX >> (usize::BITS as usize - n);
    let mut result = vec![];
    let mut covered = 0;
    for (i, p) in rows.iter().enumerate() {
        if covered & (1usize << i) != 0 {
            continue;
        }
        let group: Vec<_> = (0..n).filter(|&j| rows[j].core == p.core).collect();
        let mut excluded = 0;
        for &j in &group {
            if !rows[j]
                .siblings
                .iter()
                .copied()
                .eq(group.iter().copied().filter(|&k| k != j))
            {
                return None;
            }
            excluded |= 1usize << j;
        }
        if excluded == system {
            return None;
        }
        covered |= excluded;
        let cpus: Vec<_> = group.iter().map(usize::to_string).collect();
        let apics: Option<Vec<_>> = group
            .iter()
            .map(|&j| rows[j].apic.map(|a| a.to_string()))
            .collect();
        let ids = apics
            .map(|v| format!("  ·  APIC {}", v.join(" / ")))
            .unwrap_or_default();
        let kind = p.kind;
        result.push(Choice {
            label: format!("{kind}  {}", cpus.join(" / ")).trim().to_owned(),
            detail: format!(
                "避开 CPU {}  ·  CoreIndex {}{ids}  ·  最多可用 {} / {n}",
                cpus.join("、"),
                p.core,
                n - group.len()
            ),
            plan: Plan { system, excluded },
        });
    }
    Some(result)
}

fn discover() -> Option<Vec<Choice>> {
    choices(&topology::discover(topology::count()?)?)
}

fn cmd() -> Option<PathBuf> {
    let mut buf = [0u16; 512];
    // SAFETY: the writable buffer size is provided in UTF-16 code units.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])).join("cmd.exe"))
}

fn picker(app: &AppWindow) -> Result<Option<PathBuf>, String> {
    let handle = app.window().window_handle();
    let Ok(RawWindowHandle::Win32(native)) = handle.window_handle().map(|h| h.as_raw()) else {
        return Err("无法获取窗口".into());
    };
    let mut buf = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: native.hwnd.get() as _,
        lpstrFilter: w!("应用程序 (*.exe)\0*.exe\0"),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: synchronous UI-thread modal dialog. The owner, filter and buffer
    // outlive this call. No state lock is held during nested window messages.
    unsafe {
        if GetOpenFileNameW(&mut dialog) == 0 {
            return if CommDlgExtendedError() == 0 {
                Ok(None)
            } else {
                Err("无法打开文件选择器".into())
            };
        }
    }
    let n = buf.iter().position(|&v| v == 0).unwrap_or(0);
    Ok(Some(PathBuf::from(OsString::from_wide(&buf[..n]))))
}

#[derive(Default)]
struct State {
    options: Vec<Choice>,
    child: Option<process::Child>,
    worker: Option<std::thread::JoinHandle<()>>,
    cancel: bool,
    terminal: bool,
    path: Option<PathBuf>,
}

impl State {
    fn select(&mut self, s: &Session, i: i32) {
        let option = self.options.get(i as usize);
        s.set_avoid_index(if option.is_some() { i } else { -1 });
        s.set_avoid_detail(option.map(|c| c.detail.as_str()).unwrap_or_default().into());
    }
    fn update(&mut self, s: &Session, options: Option<Vec<Choice>>) {
        let next = options.unwrap_or_default();
        if next != self.options {
            self.options = next;
            self.select(s, -1);
            s.set_core_options(telemetry::model(
                self.options
                    .iter()
                    .map(|c| c.label.as_str().into())
                    .collect(),
            ));
        }
        s.set_schedule_status(
            if self.options.is_empty() {
                "无法验证单组多核拓扑，启动已禁用"
            } else {
                "仅按本次选择启动，不保存规则"
            }
            .into(),
        );
    }
    fn target(&mut self, s: &Session, path: Option<PathBuf>, terminal: bool) {
        s.set_launch_path(
            path.as_deref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
        );
        self.path = path;
        self.terminal = terminal;
    }
    fn inspect(&mut self, s: &Session, restore: bool) {
        let Some(child) = self.child.as_ref() else {
            return;
        };
        let status = match child.exited() {
            Ok(true) => Ok("主进程已结束，已启动的子进程可能仍在运行".to_owned()),
            Err(e) => Err(e),
            Ok(false) => match child.check() {
                Err(e) => Err(e),
                Ok(None) => Ok("进程亲和性已变化，停止管理，不覆盖外部设置".to_owned()),
                Ok(_) if restore => child.restore().map(|_| "主进程已恢复原始亲和性".to_owned()),
                Ok(Some(message)) => {
                    s.set_schedule_status(message.into());
                    return;
                }
            },
        };
        if status.is_ok() {
            self.child = None;
            s.set_managing(false);
        }
        s.set_schedule_status(status.unwrap_or_else(|e| e).into());
    }
}

fn visible(s: &Session) -> bool {
    s.get_live() && s.get_foreground() && s.get_page() == 3
}

type Shared = Arc<Mutex<State>>;

// Only discovery/creation runs off-thread. Apply results on the UI thread.
// The busy flag serializes actions, including a refresh during page navigation.
fn run(app: &AppWindow, state: Shared, launch: bool) {
    let s = app.global::<Session>();
    if !visible(&s) {
        if s.get_schedule_busy() {
            state.lock().unwrap().cancel = true;
        }
        return;
    }
    if s.get_schedule_busy() {
        return;
    }
    let request = {
        let mut st = state.lock().unwrap();
        st.cancel = false;
        if st.child.is_some() {
            st.inspect(&s, false);
            return;
        }
        if launch {
            let Some(choice) = st.options.get(s.get_avoid_index() as usize) else {
                return;
            };
            let Some(path) = st.path.clone() else { return };
            Some((choice.plan, path, st.terminal))
        } else {
            None
        }
    };
    s.set_schedule_busy(true);
    s.set_schedule_status(
        if launch {
            "正在复核并启动…"
        } else {
            "正在核对 CPU 拓扑…"
        }
        .into(),
    );
    let weak = app.as_weak();
    let owner = state.clone();
    let worker = std::thread::Builder::new()
        .name("schedule-once".into())
        .spawn(move || {
            let options = discover();
            let outcome = request.and_then(|(plan, path, terminal)| {
                {
                    let st = state.lock().unwrap();
                    if st.cancel {
                        return Some(Err("已离开调度页，启动已取消".into()));
                    }
                    if options.as_ref() != Some(&st.options) {
                        return None;
                    }
                }
                Some(process::launch(&path, terminal, plan))
            });
            let _ = weak.upgrade_in_event_loop(move |app| {
                let s = app.global::<Session>();
                let mut st = state.lock().unwrap();
                s.set_schedule_busy(false);
                match outcome {
                    Some(Ok(child)) => {
                        st.child = Some(child);
                        s.set_managing(true);
                        st.inspect(&s, false);
                    }
                    Some(Err(e)) => s.set_schedule_status(e.into()),
                    None => {
                        st.update(&s, options);
                        if launch {
                            s.set_schedule_status("拓扑已变化或不可用，请刷新后重新选择".into());
                        }
                    }
                }
            });
        });
    if let Ok(handle) = worker {
        owner.lock().unwrap().worker = Some(handle);
    } else {
        s.set_schedule_busy(false);
        s.set_schedule_status("无法创建调度任务".into());
    }
}

pub fn bind(app: &AppWindow) -> impl FnOnce() + use<> {
    let finish_rules = rules::bind(app);
    let state = Shared::default();
    let s = app.global::<Session>();
    state.lock().unwrap().target(&s, cmd(), true);
    let weak = app.as_weak();
    let sync = state.clone();
    s.on_schedule_sync(move || run(&weak.unwrap(), sync.clone(), false));
    let weak = app.as_weak();
    let start = state.clone();
    s.on_launch_program(move || run(&weak.unwrap(), start.clone(), true));
    let weak = app.as_weak();
    let select = state.clone();
    s.on_select_core(move |i| {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        if visible(&s) && !s.get_schedule_busy() && !s.get_managing() {
            select.lock().unwrap().select(&s, i);
        }
    });
    let weak = app.as_weak();
    let choose = state.clone();
    s.on_choose_program(move |terminal| {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        if !visible(&s) || s.get_schedule_busy() || s.get_managing() {
            return;
        }
        s.set_schedule_busy(true);
        match if terminal { Ok(cmd()) } else { picker(&app) } {
            Ok(Some(path)) => choose.lock().unwrap().target(&s, Some(path), terminal),
            Err(e) => s.set_schedule_status(e.into()),
            _ => (),
        }
        s.set_schedule_busy(false);
    });
    let weak = app.as_weak();
    let owner = state.clone();
    s.on_restore_program(move || {
        let app = weak.unwrap();
        let s = app.global::<Session>();
        if visible(&s) && !s.get_schedule_busy() {
            state.lock().unwrap().inspect(&s, true);
        }
    });
    // Do not let normal app shutdown strand a child between creation and resume.
    // Join outside the lock. The worker queues UI delivery without waiting for it.
    move || {
        finish_rules();
        let worker = {
            let mut st = owner.lock().unwrap();
            st.cancel = true;
            st.worker.take()
        };
        if let Some(handle) = worker {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<Processor> {
        vec![
            Processor {
                core: 9,
                siblings: vec![2],
                kind: "P",
                apic: Some(21),
            },
            Processor {
                core: 1,
                siblings: vec![],
                kind: "E",
                apic: Some(22),
            },
            Processor {
                core: 9,
                siblings: vec![0],
                kind: "P",
                apic: Some(20),
            },
            Processor {
                core: 3,
                siblings: vec![],
                kind: "E",
                apic: Some(24),
            },
        ]
    }

    #[test]
    fn nonadjacent_siblings_exclude_one_whole_core_without_expanding_original() {
        let options = choices(&fixture()).unwrap();
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].label, "P  0 / 2");
        let p = options[0].plan;
        assert_eq!(p.apply(7, 15), Ok(2));
        assert!(p.apply(15, 7).is_err());
        assert!(p.apply(5, 15).is_err());
        assert!(p.apply(14, 15).is_err());
        assert_eq!(options[1].plan.apply(15, 15), Ok(13));
    }

    #[test]
    fn reject_inconsistent_or_single_core_and_handle_last_bit() {
        let mut rows = fixture();
        rows[2].siblings.clear();
        assert!(choices(&rows).is_none());
        assert!(choices(&rows[1..2]).is_none());
        let rows: Vec<_> = (0..usize::BITS)
            .map(|i| Processor {
                core: i as u8,
                siblings: vec![],
                kind: "",
                apic: None,
            })
            .collect();
        assert_eq!(
            choices(&rows)
                .unwrap()
                .last()
                .unwrap()
                .plan
                .apply(usize::MAX, usize::MAX),
            Ok(usize::MAX >> 1)
        );
    }

    #[test]
    #[ignore = "standalone Windows topology check with Slint event loop"]
    fn local_scheduling_ui() {
        use slint::Model;
        use std::time::{Duration, Instant};
        i_slint_backend_testing::init_integration_test_with_system_time();
        let app = AppWindow::new().unwrap();
        let finish = bind(&app);
        let s = app.global::<Session>();
        s.set_mode(1);
        s.set_page(3);
        app.show().unwrap();
        s.invoke_schedule_sync();
        let now = Instant::now();
        let weak = app.as_weak();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(20),
            move || {
                let app = weak.unwrap();
                if !app.global::<Session>().get_schedule_busy()
                    || now.elapsed() > Duration::from_secs(10)
                {
                    slint::quit_event_loop().unwrap();
                }
            },
        );
        slint::run_event_loop().unwrap();
        assert!(!s.get_schedule_busy());
        assert!(s.get_launch_path().to_lowercase().ends_with("cmd.exe"));
        let model = s.get_core_options();
        assert!(model.row_count() > 1);
        s.invoke_launch_program();
        assert!(!s.get_schedule_busy());
        let i = model.iter().position(|x| x.ends_with("4 / 5")).unwrap_or(0);
        s.invoke_select_core(i as i32);
        println!(
            "{} physical cores · {}",
            model.row_count(),
            s.get_avoid_detail()
        );
        assert_eq!(s.get_avoid_index(), i as i32);
        s.set_foreground(false);
        s.invoke_launch_program();
        assert!(!s.get_schedule_busy());
        assert!(!s.get_managing());
        finish();
    }

    #[test]
    fn explicit_selection_only_and_reset_on_topology_change() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let s = app.global::<Session>();
        let mut state = State::default();
        state.update(&s, choices(&fixture()));
        assert_eq!(s.get_avoid_index(), -1);
        s.set_page(3);
        assert!(!visible(&s));
        s.set_mode(1);
        assert!(visible(&s));
        state.select(&s, 0);
        state.update(&s, choices(&fixture()));
        assert_eq!(s.get_avoid_index(), 0);
        let mut changed = fixture();
        changed[2].apic = Some(42);
        state.update(&s, choices(&changed));
        assert_eq!(s.get_avoid_index(), -1);
        s.set_foreground(false);
        assert!(!visible(&s));
    }
}
