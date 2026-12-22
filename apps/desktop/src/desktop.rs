//! Windows shell integration. All window and tray callbacks run on the UI thread.
use super::{AppWindow, Session};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, PlatformError, Timer};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    rc::Rc,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
            Gdi::ScreenToClient,
        },
        System::Threading::CreateMutexW,
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const MARKER: *const u16 = w!("Eightu.Symply.Desktop.v1");
const RESTORE: u32 = WM_APP + 134;
const TRAY: u32 = WM_APP + 135;
const TRAY_ID: u32 = 1;

pub struct Instance(HANDLE);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            // SAFETY: Instance exclusively owns the successful CreateMutexW handle.
            CloseHandle(self.0);
        }
    }
}

impl Instance {
    // Acquire before Slint initialises. The second process never creates a window.
    pub fn claim() -> Result<Option<Self>, PlatformError> {
        unsafe extern "system" fn find(hwnd: HWND, output: LPARAM) -> i32 {
            // SAFETY: EnumWindows calls find synchronously with a live HWND output slot.
            unsafe {
                if GetPropW(hwnd, MARKER).is_null() {
                    return 1;
                }
                *(output as *mut HWND) = hwnd;
                0
            }
        }
        // SAFETY: The name is static UTF-16. Enumeration borrows only stack slots
        // for the duration of the call. RESTORE carries no borrowed pointers.
        unsafe {
            let mutex = CreateMutexW(null(), 0, w!("Local\\Eightu.Symply.Desktop.v1"));
            if mutex.is_null() {
                return Err(std::io::Error::last_os_error().to_string().into());
            }
            let guard = Self(mutex);
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return Ok(Some(guard));
            }
            // Only a concurrent launch during cold start needs to wait for the HWND.
            for _ in 0..200 {
                let mut hwnd: HWND = null_mut();
                EnumWindows(Some(find), (&mut hwnd as *mut HWND) as isize);
                if !hwnd.is_null() {
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, &mut pid);
                    AllowSetForegroundWindow(pid);
                    if PostMessageW(hwnd, RESTORE, 0, 0) != 0 {
                        return Ok(None);
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err("Symply 窗口未响应".into())
        }
    }
}

thread_local! {
    // Clone before dispatch. ShowWindow and TrackPopupMenu can reenter this procedure.
    static SHELL: RefCell<Option<Rc<Desktop>>> = const { RefCell::new(None) };
}

struct Desktop {
    hwnd: HWND,
    app: slint::Weak<AppWindow>,
    refresh: Rc<Timer>,
    icon: HICON,
    taskbar_created: u32,
    max_pressed: Cell<bool>,
    exit_on_close: bool,
}

pub fn run(app: &AppWindow, refresh: Rc<Timer>) -> Result<(), PlatformError> {
    let weak = app.as_weak();
    // winit creates the real HWND on resume, after show() has returned.
    Timer::single_shot(Duration::ZERO, move || {
        if let Some(app) = weak.upgrade() {
            attach(&app, refresh, 0);
        }
    });
    let result = app.run();
    let old = SHELL.with(|slot| slot.take());
    drop(old);
    result
}

fn attach(app: &AppWindow, refresh: Rc<Timer>, attempt: u8) {
    let handle = app.window().window_handle();
    let Ok(RawWindowHandle::Win32(native)) = handle.window_handle().map(|h| h.as_raw()) else {
        if attempt < 10 {
            let weak = app.as_weak();
            Timer::single_shot(Duration::from_millis(30), move || {
                if let Some(app) = weak.upgrade() {
                    attach(&app, refresh, attempt + 1);
                }
            });
        } else {
            app.set_integrated(false);
        }
        return;
    };
    let hwnd = native.hwnd.get() as HWND;
    // SAFETY: This HWND belongs to the current Slint UI thread. The subclass
    // receives no Rust pointers and is removed at teardown or WM_NCDESTROY.
    unsafe {
        if SetWindowSubclass(hwnd, Some(window_proc), 1, 0) == 0 {
            app.set_integrated(false);
            return;
        }
        // DWM clips the outer window and handles maximize, snap and restore.
        // Older systems can ignore the preference without affecting resizing.
        let corners = DWMWCP_ROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::from_ref(&corners).cast(),
            size_of_val(&corners) as u32,
        );
        let shell = Rc::new(Desktop {
            hwnd,
            app: app.as_weak(),
            refresh,
            icon: brand_icon(),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            max_pressed: Cell::new(false),
            exit_on_close: std::env::args().any(|a| a == "--exit-on-close"),
        });
        SHELL.with(|slot| slot.replace(Some(shell.clone())));
        SetPropW(hwnd, MARKER, hwnd);
        if !shell.icon.is_null() {
            for size in [ICON_SMALL, ICON_BIG] {
                SendMessageW(hwnd, WM_SETICON, size as usize, shell.icon as isize);
            }
        }
        shell.register_icon(app);
        let session = app.global::<Session>();
        session.set_foreground(IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0);
        session.invoke_sync_sensors();
        app.on_caption_action(move |action| {
            let command = match action {
                0 => SC_MINIMIZE,
                1 if IsZoomed(hwnd) != 0 => SC_RESTORE,
                1 => SC_MAXIMIZE,
                _ => SC_CLOSE,
            };
            PostMessageW(hwnd, WM_SYSCOMMAND, command as usize, 0);
        });
        app.set_zoomed(IsZoomed(hwnd) != 0);
    }
}

pub fn tray_status(text: &str) {
    let shell = SHELL.with(|slot| slot.borrow().clone());
    if let Some(shell) = shell {
        let mut data = shell.icon_data();
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        data.szTip.fill(0);
        for (to, from) in data.szTip.iter_mut().take(127).zip(text.encode_utf16()) {
            *to = from
        }
        // SAFETY: runs on the UI thread, the shell copies the bounded tooltip synchronously.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}
impl Desktop {
    fn icon_data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uCallbackMessage: TRAY,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            hIcon: self.icon,
            ..Default::default()
        };
        for (to, from) in data.szTip.iter_mut().zip("Symply".encode_utf16()) {
            *to = from;
        }
        data
    }
    fn register_icon(&self, app: &AppWindow) {
        // SAFETY: The shell copies the initialized descriptor during each call.
        unsafe {
            let mut data = self.icon_data();
            let ok = !self.icon.is_null() && Shell_NotifyIconW(NIM_ADD, &data) != 0;
            if ok {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
            } else if IsWindowVisible(self.hwnd) == 0 {
                self.restore(app);
            }
            app.global::<Session>().set_tray_ready(ok);
        }
    }
    fn update_refresh(&self, app: &AppWindow, visible: bool) {
        let s = app.global::<Session>();
        if s.get_foreground() != visible {
            s.set_foreground(visible);
            s.invoke_sync_sensors();
            tray_status(if visible {
                "Symply"
            } else if !s.get_live() {
                "Symply · 模拟已暂停"
            } else if s.get_mode() == 1 {
                "Symply · WHEA 已暂停"
            } else if s.get_listener() == "监听中" {
                "Symply · WHEA 后台监听中"
            } else {
                "Symply · WHEA 尚未连接"
            });
            if s.get_live() && (visible || s.get_mode() != 2) {
                s.invoke_reload(false);
            }
        }
        if !visible || s.get_live() || s.get_paused() {
            self.refresh.stop();
        } else if !self.refresh.running() {
            self.refresh.restart();
        }
    }
    fn restore(&self, app: &AppWindow) {
        // SAFETY: The UI thread owns this window and no pointers escape.
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_RESTORE);
            } else if IsWindowVisible(self.hwnd) == 0 {
                ShowWindow(self.hwnd, SW_SHOW);
            }
            SetForegroundWindow(self.hwnd);
        }
        self.update_refresh(app, true);
        app.window().request_redraw();
    }
    fn menu(&self, app: &AppWindow) {
        // SAFETY: Menu labels are static. The modal call returns before DestroyMenu.
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                self.restore(app);
                return;
            }
            AppendMenuW(menu, MF_STRING, 1, w!("打开 Symply"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 2, w!("退出 Symply"));
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            SetForegroundWindow(self.hwnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                point.x,
                point.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            match choice {
                1 => self.restore(app),
                2 => {
                    let _ = slint::quit_event_loop();
                }
                _ => {}
            }
        }
    }

    fn hit(&self, app: &AppWindow, lp: LPARAM) -> u32 {
        let mut p = POINT {
            x: lp as i16 as i32,
            y: (lp >> 16) as i16 as i32,
        };
        // SAFETY: Both calls use the current window and a stack-local POINT.
        let zoomed = unsafe {
            ScreenToClient(self.hwnd, &mut p);
            IsZoomed(self.hwnd) != 0
        };
        let scale = app.window().scale_factor();
        let (x, y) = (p.x as f32 / scale, p.y as f32 / scale);
        if !zoomed {
            let size = app.window().size();
            if let Some(edge) =
                resize_hit(x, y, size.width as f32 / scale, size.height as f32 / scale)
            {
                return edge;
            }
        }
        match app.invoke_caption_hit(x, y) {
            1 => HTCAPTION,
            2 => HTMAXBUTTON,
            _ => HTCLIENT,
        }
    }
}

fn resize_hit(x: f32, y: f32, width: f32, height: f32) -> Option<u32> {
    let (left, right, top, bottom) = (x < 5., x >= width - 5., y < 5., y >= height - 5.);
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => return None,
    })
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: Shell registration ends before releasing our owned icon.
        // WM_NCDESTROY may already have removed the subclass and marker.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.icon_data());
            if !GetPropW(self.hwnd, MARKER).is_null() {
                RemovePropW(self.hwnd, MARKER);
                RemoveWindowSubclass(self.hwnd, Some(window_proc), 1);
            }
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
    }
}

// Only installed on Symply's own top-level window. Delegate normal input to winit.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: Windows invokes this subclass on the owning UI thread.
    // Message parameters are scalar values. Forward unhandled messages unchanged.
    unsafe {
        let shell = SHELL.with(|slot| slot.borrow().clone());
        let Some(shell) = shell else {
            return DefSubclassProc(hwnd, msg, wp, lp);
        };
        let Some(app) = shell.app.upgrade() else {
            return DefSubclassProc(hwnd, msg, wp, lp);
        };
        let session = app.global::<Session>();
        match msg {
            RESTORE => {
                shell.restore(&app);
                return 0;
            }
            TRAY => {
                match lp as u16 as u32 {
                    NIN_SELECT => shell.restore(&app),
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK if lp >> 16 == 0 => shell.restore(&app),
                    n if n == NIN_SELECT + 1 => shell.restore(&app),
                    WM_CONTEXTMENU => shell.menu(&app),
                    WM_RBUTTONUP if lp >> 16 == 0 => shell.menu(&app),
                    _ => {}
                }
                return 0;
            }
            WM_CLOSE
                if !shell.exit_on_close && session.get_to_tray() && session.get_tray_ready() =>
            {
                shell.update_refresh(&app, false);
                ShowWindow(hwnd, SW_HIDE);
                return 0;
            }
            WM_SIZE => {
                app.set_zoomed(IsZoomed(hwnd) != 0);
                shell.update_refresh(
                    &app,
                    wp as u32 != SIZE_MINIMIZED && IsWindowVisible(hwnd) != 0,
                );
            }
            WM_SHOWWINDOW => shell.update_refresh(&app, wp != 0 && IsIconic(hwnd) == 0),
            WM_POWERBROADCAST if wp == 10 || wp == 4 => {
                session.invoke_fan_auto();
                if session.get_power_view() {
                    session.invoke_power_reset();
                }
            }
            WM_TIMECHANGE | WM_POWERBROADCAST
                if (msg == WM_TIMECHANGE || wp == 18) && session.get_live() =>
            {
                session.invoke_reload(false);
                if msg == WM_POWERBROADCAST {
                    session.invoke_rule_sync(true);
                    session.invoke_sync_sensors();
                }
            }
            WM_NCHITTEST => return shell.hit(&app, lp) as isize,
            WM_NCMOUSEMOVE => {
                let over = wp as u32 == HTMAXBUTTON;
                if over && !app.get_max_hover() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut track);
                }
                if over != app.get_max_hover() {
                    app.set_max_hover(over);
                }
            }
            WM_NCMOUSELEAVE => app.set_max_hover(false),
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp as u32 == HTMAXBUTTON => {
                shell.max_pressed.set(true);
                SetCapture(hwnd);
                return 0;
            }
            WM_CAPTURECHANGED => shell.max_pressed.set(false),
            WM_LBUTTONUP if shell.max_pressed.replace(false) => {
                ReleaseCapture();
                let scale = app.window().scale_factor();
                if app
                    .invoke_caption_hit(lp as i16 as f32 / scale, (lp >> 16) as i16 as f32 / scale)
                    == 2
                {
                    app.invoke_caption_action(1);
                }
                return 0;
            }
            WM_NCDESTROY => {
                RemovePropW(hwnd, MARKER);
                RemoveWindowSubclass(hwnd, Some(window_proc), 1);
            }
            other if other != 0 && other == shell.taskbar_created => shell.register_icon(&app),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

// A small high-contrast S on a graphite tile, shared by the tray and task switcher.
fn brand_icon() -> HICON {
    let mut pixels = [0u32; 32 * 32];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let dx = ((x - 15).abs() - 9).max(0);
            let dy = ((y - 15).abs() - 9).max(0);
            if dx * dx + dy * dy > 36 {
                continue;
            }
            let (u, v) = (x - 6, 4 * y);
            let ink = (0..20).contains(&u)
                && ((46..67).contains(&(v + u * 2)) && y < 14
                    || (38..58).contains(&(v - u * 2)) && (10..24).contains(&y)
                    || (99..120).contains(&(v + u * 2)) && y >= 19);
            pixels[((31 - y) * 32 + x) as usize] = if ink { 0xfffafafa } else { 0xff202326 };
        }
    }
    // SAFETY: CreateIcon copies the 32x32 1-bit mask and 32-bit pixel array.
    unsafe {
        CreateIcon(
            null_mut(),
            32,
            32,
            1,
            32,
            [0u8; 128].as_ptr(),
            pixels.as_ptr().cast(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_handles_leave_room_for_window_buttons() {
        let hit = |x, y| resize_hit(x, y, 640., 480.);
        assert_eq!(hit(1., 1.), Some(HTTOPLEFT));
        assert_eq!(hit(638., 478.), Some(HTBOTTOMRIGHT));
        assert_eq!(hit(638., 280.), Some(HTRIGHT));
        assert_eq!(hit(617., 28.), None);
        assert_eq!(hit(400., 240.), None);
    }
}
