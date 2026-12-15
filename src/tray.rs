use crate::{
    config::Config,
    desktop::{self, err, wide},
};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub const APP_ICON: *const u16 = std::ptr::without_provenance(1);
const CALLBACK: u32 = WM_APP + 41;
// NIN_KEYSELECT is an SDK macro not exposed by windows-sys.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
pub const MENU: u32 = WM_APP + 42;
const REGISTER_TIMER: usize = 0x5754;
const REGISTER_INTERVAL_MS: u32 = 2000;
struct MenuTick<'a> {
    tick: &'a mut dyn FnMut(),
    busy: bool,
}
unsafe extern "system" fn menu_tick(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: the stack context is owned by menu until its synchronous
    // TrackPopupMenu loop exits. Reentrant timer messages never alias its closure.
    if message == WM_TIMER && wp == id {
        let state = data as *mut MenuTick<'_>;
        unsafe {
            if !(*state).busy {
                (*state).busy = true;
                ((*state).tick)();
                (*state).busy = false;
            }
        }
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}
struct MenuPump(HWND, usize);
impl Drop for MenuPump {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.0, self.1);
            RemoveWindowSubclass(self.0, Some(menu_tick), self.1);
        }
    }
}

fn icon_for_dpi(dpi: u32) -> Result<HICON, String> {
    let dpi = dpi.max(96);
    let handle = unsafe {
        LoadImageW(
            GetModuleHandleW(null()),
            APP_ICON,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXSMICON, dpi),
            GetSystemMetricsForDpi(SM_CYSMICON, dpi),
            LR_DEFAULTCOLOR,
        )
    };
    if handle.is_null() {
        Err(err())
    } else {
        Ok(handle)
    }
}

fn current_icon(hwnd: HWND, fallback: HICON) -> HICON {
    let stored = unsafe { GetPropW(hwnd, w!("TrayIcon")) } as HICON;
    if stored.is_null() { fallback } else { stored }
}

fn reload_icon(hwnd: HWND, dpi: u32) -> Option<HICON> {
    let fresh = icon_for_dpi(dpi).ok()?;
    unsafe {
        let previous = SetPropW(hwnd, w!("TrayIcon"), fresh as HANDLE);
        if previous == 0 {
            DestroyIcon(fresh);
            return None;
        }
    }
    Some(fresh)
}

fn notify_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn add(hwnd: HWND, icon: HICON) -> Result<(), String> {
    let mut data = notify_data(hwnd);
    data.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP | NIF_MESSAGE;
    data.uCallbackMessage = CALLBACK;
    data.hIcon = icon;
    let mut tip = [0u16; 128];
    for (unit, value) in tip[..127]
        .iter_mut()
        .zip(crate::identity::VERSION_TEXT.encode_utf16())
    {
        *unit = value;
    }
    data.szTip = tip;
    unsafe {
        // A queued retry or TaskbarCreated can arrive after registration succeeded.
        // Updating an existing icon makes those notifications idempotent.
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 && Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
            return Err(format!("Shell_NotifyIconW / 注册托盘图标: {}", err()));
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
    Ok(())
}

fn register_or_retry(
    hwnd: HWND,
    register: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    // Explorer may have a desktop window long before its notification area is
    // ready. Keep our receiver alive and retry through the resident message loop.
    // SAFETY: hwnd belongs to the caller; the timer has no callback or borrowed data.
    unsafe {
        if register().is_ok() {
            KillTimer(hwnd, REGISTER_TIMER);
        } else if SetTimer(hwnd, REGISTER_TIMER, REGISTER_INTERVAL_MS, None) == 0 {
            return Err(format!(
                "SetTimer (tray retry) / 创建托盘重试计时器: {}",
                err()
            ));
        }
    }
    Ok(())
}

unsafe extern "system" fn taskbar_event(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    taskbar_created: usize,
    icon: usize,
) -> LRESULT {
    if message == WM_DPICHANGED
        || message as usize == taskbar_created
        || (message == WM_TIMER && wp == REGISTER_TIMER)
    {
        let dpi = if message == WM_DPICHANGED {
            (wp & 0xffff) as u32
        } else {
            unsafe { GetDpiForWindow(hwnd) }
        };
        let previous = current_icon(hwnd, icon as HICON);
        let active = if (message == WM_DPICHANGED || message as usize == taskbar_created)
            && let Some(fresh) = reload_icon(hwnd, dpi)
        {
            if previous != icon as HICON && !previous.is_null() {
                unsafe {
                    DestroyIcon(previous);
                }
            }
            fresh
        } else {
            previous
        };
        let _ = register_or_retry(hwnd, || add(hwnd, active));
        return 0;
    }
    if message == CALLBACK {
        let event = lp as u32 & 0xffff;
        let icon_id = (lp as u32 >> 16) & 0xffff;
        // Under NOTIFYICON_VERSION_4, Explorer sends both WM_RBUTTONUP and WM_CONTEXTMENU
        // on right-click. Handle only WM_CONTEXTMENU and NIN_KEYSELECT, and verify icon_id
        // on live tray HWNDs to reject spoofed lower-IL messages with wrong payload.
        if matches!(event, WM_CONTEXTMENU | NIN_KEYSELECT) && (hwnd.is_null() || icon_id == 1) {
            let flags = usize::from(event == NIN_KEYSELECT);
            unsafe {
                if hwnd.is_null() {
                    PostThreadMessageW(GetCurrentThreadId(), MENU, flags, wp as isize);
                } else {
                    PostMessageW(hwnd, MENU, flags, wp as isize);
                }
            }
        }
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}

fn contains_inflated(rect: &RECT, point: POINT, pad: i32) -> bool {
    point.x >= rect.left.saturating_sub(pad)
        && point.x < rect.right.saturating_add(pad)
        && point.y >= rect.top.saturating_sub(pad)
        && point.y < rect.bottom.saturating_add(pad)
}
pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    taskbar_created: usize,
}

impl Tray {
    pub fn new() -> Result<Self, String> {
        Self::create(add)
    }

    fn create(register: impl FnOnce(HWND, HICON) -> Result<(), String>) -> Result<Self, String> {
        unsafe {
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            if message == 0 {
                return Err(err());
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("WinSizeP.Tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return Err(err());
            }
            let icon = match icon_for_dpi(GetDpiForWindow(hwnd)) {
                Ok(icon) => icon,
                Err(problem) => {
                    DestroyWindow(hwnd);
                    return Err(problem);
                }
            };
            if SetWindowSubclass(hwnd, Some(taskbar_event), message as usize, icon as usize) == 0 {
                let problem = err();
                DestroyWindow(hwnd);
                DestroyIcon(icon);
                return Err(problem);
            }
            ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, std::ptr::null_mut());
            ChangeWindowMessageFilterEx(hwnd, CALLBACK, MSGFLT_ALLOW, null_mut());
            let tray = Self {
                hwnd,
                icon,
                taskbar_created: message as usize,
            };
            register_or_retry(hwnd, || register(hwnd, icon))?;
            Ok(tray)
        }
    }

    pub fn menu(
        &self,
        cfg: &Config,
        paused: Option<bool>,
        flags: usize,
        anchor: isize,
        mut tick: impl FnMut(),
    ) -> Result<Option<&'static str>, String> {
        let mut context = MenuTick {
            tick: &mut tick,
            busy: false,
        };
        let timer = 0x5743usize;
        unsafe {
            desktop::check(SetWindowSubclass(
                self.hwnd,
                Some(menu_tick),
                timer,
                (&mut context as *mut MenuTick<'_>) as usize,
            ))?;
            if SetTimer(self.hwnd, timer, 16, None) == 0 {
                RemoveWindowSubclass(self.hwnd, Some(menu_tick), timer);
                return Err(err());
            }
        }
        let _pump = MenuPump(self.hwnd, timer);
        let entries = [
            (
                "pause",
                match paused {
                    Some(true) => cfg.tr("Resume", "恢复捕获"),
                    Some(false) => cfg.tr("Pause", "暂停"),
                    None => cfg.tr("Changing capture…", "正在切换捕获状态…"),
                },
            ),
            ("", ""),
            (
                "mousecast",
                cfg.tr("Toggle mouse annotations", "切换鼠标标注"),
            ),
            (
                "keycast",
                cfg.tr("Toggle keyboard annotations", "切换键盘标注"),
            ),
            ("", ""),
            ("help", cfg.tr("Help", "帮助")),
            ("version", cfg.tr("Version", "版本")),
            ("", ""),
            ("settings", cfg.tr("Settings…", "设置…")),
            ("reload", cfg.tr("Reload configuration", "重载配置")),
            ("", ""),
            ("quit", cfg.tr("Exit", "退出")),
        ];
        let keyboard_activated = flags & 1 != 0;
        let use_icon_rect = flags & 2 != 0;
        let mut point = POINT {
            x: anchor as i16 as i32,
            y: (anchor >> 16) as i16 as i32,
        };
        unsafe {
            let mut icon_rect = RECT::default();
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            let has_rect = Shell_NotifyIconGetRect(&id, &mut icon_rect) >= 0;
            if keyboard_activated || use_icon_rect {
                point = if has_rect {
                    POINT {
                        x: icon_rect.left,
                        y: icon_rect.top,
                    }
                } else {
                    desktop::cursor()?
                };
            } else if has_rect {
                // A lower-integrity process can forge CALLBACK coordinates. Only a cursor
                // that is actually on the icon may open the elevated menu, and the menu
                // is anchored there rather than at the supplied point.
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor) == 0 || !contains_inflated(&icon_rect, cursor, 8) {
                    return Ok(None);
                }
                point = cursor;
            }
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return Err(err());
            }
            for (index, (_, label)) in entries.iter().enumerate() {
                let mut text = wide(label);
                let item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE
                        | if label.is_empty() { 0 } else { MIIM_STRING },
                    fState: if index == 0 && paused.is_none() {
                        MFS_DISABLED
                    } else {
                        MFS_ENABLED
                    },
                    fType: if label.is_empty() {
                        MFT_SEPARATOR
                    } else {
                        MFT_STRING
                    },
                    wID: (index + 1) as u32,
                    dwTypeData: text.as_mut_ptr(),
                    ..Default::default()
                };
                if InsertMenuItemW(menu, index as u32, 1, &item) == 0 {
                    let problem = err();
                    DestroyMenu(menu);
                    return Err(problem);
                }
            }
            SetForegroundWindow(self.hwnd);
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            if keyboard_activated && id == 0 && GetForegroundWindow() == self.hwnd {
                Shell_NotifyIconW(NIM_SETFOCUS, &notify_data(self.hwnd));
            }
            Ok(id
                .checked_sub(1)
                .and_then(|index| entries.get(index as usize))
                .map(|entry| entry.0))
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.hwnd, REGISTER_TIMER);
            RemoveWindowSubclass(self.hwnd, Some(taskbar_event), self.taskbar_created);
            let active = RemovePropW(self.hwnd, w!("TrayIcon")) as HICON;
            if !active.is_null() && active != self.icon {
                DestroyIcon(active);
            }
            Shell_NotifyIconW(NIM_DELETE, &notify_data(self.hwnd));
            DestroyIcon(self.icon);
            DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "creates a temporary tray icon and simulates unavailable Explorer during startup"]
    fn unavailable_taskbar_retries_and_recovers_without_restarting() {
        let tray = Tray::create(|_, _| {
            Err(std::io::Error::from_raw_os_error(0x80004005u32 as i32).to_string())
        })
        .expect("A taskbar that is still loading must not abort startup");
        let registered = || unsafe {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: tray.hwnd,
                uID: 1,
                ..Default::default()
            };
            Shell_NotifyIconGetRect(&id, &mut RECT::default()) >= 0
        };
        assert!(!registered());
        for _ in 0..3 {
            register_or_retry(tray.hwnd, || Err("Explorer is still loading".into())).unwrap();
            assert!(!registered());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !registered() && std::time::Instant::now() < deadline {
            crate::test_support::pump();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            registered(),
            "The timer did not recover the pending tray icon"
        );
        unsafe {
            assert_eq!(KillTimer(tray.hwnd, REGISTER_TIMER), 0);
            // Repeated broadcasts and an already queued timer must leave one icon,
            // with no retry timer kept alive by NIM_ADD rejecting a duplicate.
            for message in [tray.taskbar_created as u32, WM_TIMER] {
                taskbar_event(
                    tray.hwnd,
                    message,
                    REGISTER_TIMER,
                    0,
                    tray.taskbar_created,
                    tray.icon as usize,
                );
                assert!(registered());
                assert_eq!(KillTimer(tray.hwnd, REGISTER_TIMER), 0);
            }
            // Model Explorer losing its icons and broadcasting TaskbarCreated.
            assert_ne!(Shell_NotifyIconW(NIM_DELETE, &notify_data(tray.hwnd)), 0);
            assert!(!registered());
            taskbar_event(
                tray.hwnd,
                tray.taskbar_created as u32,
                0,
                0,
                tray.taskbar_created,
                tray.icon as usize,
            );
            assert!(registered());
            assert_eq!(KillTimer(tray.hwnd, REGISTER_TIMER), 0);
        }
        let hwnd = tray.hwnd;
        drop(tray);
        assert_eq!(unsafe { IsWindow(hwnd) }, 0);
    }

    #[test]
    fn keyboard_and_context_activation_open_menu_but_left_click_does_not() {
        unsafe {
            let mut message = MSG::default();
            PeekMessageW(&mut message, null_mut(), MENU, MENU, PM_REMOVE);
            for event in [
                NIN_SELECT,
                WM_LBUTTONUP,
                WM_RBUTTONUP,
                NIN_KEYSELECT,
                WM_CONTEXTMENU,
            ] {
                let position = (40 << 16) | 30;
                taskbar_event(
                    null_mut(),
                    CALLBACK,
                    position,
                    (1 << 16) | event as isize,
                    0,
                    0,
                );
                let received = PeekMessageW(&mut message, null_mut(), MENU, MENU, PM_REMOVE) != 0;
                assert_eq!(received, matches!(event, NIN_KEYSELECT | WM_CONTEXTMENU));
                if received {
                    assert_eq!(message.wParam, usize::from(event == NIN_KEYSELECT));
                    assert_eq!(message.lParam, position as isize);
                }
            }
        }
    }
    #[test]
    #[ignore = "opens a temporary tray menu and verifies animation while the menu remains open"]
    fn mouse_release_fades_while_tray_menu_is_open() {
        let _dpi = crate::test_support::Dpi::new();
        let _overlay = crate::overlay::Overlay::new().unwrap();
        let cfg = crate::test_support::cfg();
        let tray = Tray::new().unwrap();
        let mut cast = crate::cast::Visuals::new();
        let point = desktop::cursor().unwrap();
        cast.mouse(2, 0, point, &cfg).unwrap();
        let start = std::time::Instant::now();
        let mut released = false;
        let mut faded = false;
        let result = tray
            .menu(&cfg, Some(false), 2, 0, || {
                if !released {
                    cast.mouse(2, crate::mouse_cast::RELEASE, point, &cfg)
                        .unwrap();
                    released = true;
                }
                cast.tick(&cfg).unwrap();
                faded |= !cast.mouse_active();
                if faded || start.elapsed() > std::time::Duration::from_secs(3) {
                    unsafe {
                        EndMenu();
                    }
                }
            })
            .unwrap();
        assert!(result.is_none());
        assert!(
            released && faded,
            "The modal menu froze the released mouse indicator"
        );
        assert!(start.elapsed() < std::time::Duration::from_millis(1000));
    }
}
