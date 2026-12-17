use crate::{
    cli::{Request, Selector, Switch},
    config::{self, Config, Identity},
    layout::Rect,
};
pub(crate) mod operations;
use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{from_mut, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::Threading::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}
pub fn err() -> String {
    std::io::Error::last_os_error().to_string()
}
pub fn check(status: i32) -> Result<(), String> {
    if status == 0 { Err(err()) } else { Ok(()) }
}
fn rect(raw: RECT) -> Rect {
    Rect {
        x: raw.left,
        y: raw.top,
        width: raw.right.saturating_sub(raw.left),
        height: raw.bottom.saturating_sub(raw.top),
    }
}
pub fn cursor() -> Result<POINT, String> {
    let mut point = POINT::default();
    unsafe { check(GetCursorPos(&mut point))? };
    Ok(point)
}

static DISPLAY_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
type DisplayCache = (u64, Vec<(usize, isize, Display)>);
thread_local! {
    static DISPLAY_CACHE: std::cell::RefCell<DisplayCache> = const { std::cell::RefCell::new((u64::MAX, Vec::new())) };
}
pub fn display_epoch() -> u64 {
    DISPLAY_EPOCH.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn invalidate_displays() {
    DISPLAY_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Clone, Debug)]
pub struct Display {
    pub work: Rect,
    pub full: Rect,
    pub number: u32,
    pub dpi: i32,
}
pub fn display(monitor: HMONITOR) -> Result<Display, String> {
    let epoch = display_epoch();
    let context = unsafe { GetThreadDpiAwarenessContext() };
    if let Some(cached) = DISPLAY_CACHE.with_borrow_mut(|cache| {
        if cache.0 != epoch {
            cache.0 = epoch;
            cache.1.clear();
        }
        cache
            .1
            .iter()
            .find(|(handle, dpi, _)| {
                *handle == monitor as usize
                    && unsafe {
                        AreDpiAwarenessContextsEqual(*dpi as DPI_AWARENESS_CONTEXT, context) != 0
                    }
            })
            .map(|(_, _, display)| display.clone())
    }) {
        return Ok(cached);
    }
    let result = query_display(monitor)?;
    DISPLAY_CACHE.with_borrow_mut(|cache| {
        cache
            .1
            .push((monitor as usize, context as isize, result.clone()))
    });
    Ok(result)
}
fn query_display(monitor: HMONITOR) -> Result<Display, String> {
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        SetLastError(ERROR_SUCCESS);
        // SAFETY: pass a pointer derived from the full MONITORINFOEXW so GetMonitorInfoW
        // can write szDevice past MONITORINFO without violating subobject provenance.
        check(GetMonitorInfoW(monitor, from_mut(&mut info).cast()))?;
        let device = String::from_utf16_lossy(
            &info.szDevice[..info
                .szDevice
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(info.szDevice.len())],
        );
        let number = device
            .strip_prefix(r"\\.\DISPLAY")
            .and_then(|rest| rest.parse::<u32>().ok())
            .unwrap_or(0);
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        let dpi = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) >= 0
            && dpi_x != 0
        {
            dpi_x
        } else {
            return Err("Cannot determine monitor DPI / 无法读取屏幕 DPI".into());
        };
        Ok(Display {
            work: rect(info.monitorInfo.rcWork),
            full: rect(info.monitorInfo.rcMonitor),
            number,
            dpi: dpi as i32,
        })
    }
}
unsafe extern "system" fn enum_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> i32 {
    // SAFETY: EnumDisplayMonitors calls this synchronously with the live vector below.
    unsafe { &mut *(data as *mut Vec<HMONITOR>) }.push(monitor);
    1
}
pub fn displays() -> Result<Vec<Display>, String> {
    let mut monitors = Vec::<HMONITOR>::new();
    unsafe {
        SetLastError(ERROR_SUCCESS);
        check(EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(enum_monitor),
            from_mut(&mut monitors) as isize,
        ))?;
    }
    let mut result = Vec::with_capacity(monitors.len());
    let mut last_error = None;
    for monitor in monitors {
        match display(monitor) {
            Ok(screen) => result.push(screen),
            Err(error) => last_error = Some(error),
        }
    }
    if result.is_empty()
        && let Some(error) = last_error
    {
        return Err(error);
    }
    Ok(result)
}
pub fn screen(point: POINT, wanted: u32) -> Result<Display, String> {
    if wanted == 0 {
        display(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
    } else {
        displays()?
            .into_iter()
            .find(|screen| screen.number == wanted)
            .ok_or_else(|| format!("Monitor {wanted} is unavailable / 屏幕 {wanted} 不可用"))
    }
}
pub fn desktop() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut id) };
    id
}
/// For UWP ApplicationFrameWindow hosts, resolve the child CoreWindow's process ID so
/// selectors, display names, and exclusions identify the actual app instead of ApplicationFrameHost.
fn effective_pid(hwnd: HWND) -> u32 {
    let host = pid(hwnd);
    if host == 0 || class(hwnd) != "ApplicationFrameWindow" {
        return host;
    }
    struct ChildSearch {
        host: u32,
        found: u32,
    }
    unsafe extern "system" fn find_uwp(child: HWND, data: LPARAM) -> i32 {
        let search = unsafe { &mut *(data as *mut ChildSearch) };
        let child_pid = pid(child);
        if child_pid != 0 && child_pid != search.host {
            search.found = child_pid;
            0
        } else {
            1
        }
    }
    let mut search = ChildSearch { host, found: 0 };
    unsafe {
        EnumChildWindows(hwnd, Some(find_uwp), from_mut(&mut search) as isize);
    }
    if search.found != 0 {
        search.found
    } else {
        host
    }
}
fn class(hwnd: HWND) -> String {
    let mut buf = [0; 257];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len as usize])
}
fn title(hwnd: HWND) -> String {
    unsafe {
        let mut buf = vec![0; GetWindowTextLengthW(hwnd).clamp(0, 32767) as usize + 1];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..len as usize])
    }
}
fn name(hwnd: HWND) -> String {
    process_path(hwnd)
        .rsplit('\\')
        .next()
        .unwrap_or_default()
        .into()
}
fn process_path(hwnd: HWND) -> String {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, effective_pid(hwnd));
        if process.is_null() {
            return String::new();
        }
        let mut buf = vec![0u16; 512];
        let result = loop {
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0 {
                break String::from_utf16_lossy(&buf[..len as usize]);
            }
            if GetLastError() != ERROR_INSUFFICIENT_BUFFER || buf.len() >= 32768 {
                break String::new();
            }
            buf.resize((buf.len() * 2).min(32768), 0);
        };
        CloseHandle(process);
        result
    }
}
pub fn window_text(hwnd: HWND, format: &str) -> String {
    let id = identity(hwnd);
    let display_name = if format.contains("{display_name}") {
        process_description(hwnd).unwrap_or_else(|| id.name.clone())
    } else {
        String::new()
    };
    // Parse placeholders once so a window title containing braces remains literal.
    let values = [
        ("hwnd", format!("0x{:X}", hwnd as usize)),
        ("title", id.title),
        ("pid", effective_pid(hwnd).to_string()),
        ("process", id.name),
        ("display_name", display_name),
        ("class", id.class),
    ];
    let mut result = String::new();
    let mut rest = format;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            result.push_str(&rest[start..]);
            return result;
        };
        let token = &rest[start + 1..start + end];
        if let Some((_, value)) = values.iter().find(|(key, _)| *key == token) {
            result.push_str(value);
        } else {
            result.push_str(&rest[start..=start + end]);
        }
        rest = &rest[start + end + 1..];
    }
    result.push_str(rest);
    result
}
fn process_description(hwnd: HWND) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let path = wide(process_path(hwnd));
    unsafe {
        let mut ignored = 0;
        let flags = FILE_VER_GET_LOCALISED | FILE_VER_GET_NEUTRAL;
        let size = GetFileVersionInfoSizeExW(flags, path.as_ptr(), &mut ignored);
        if size == 0 || size > 16 * 1024 * 1024 {
            return None;
        }
        // Typed storage guarantees UTF-16 alignment independently of the allocator.
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        if GetFileVersionInfoExW(flags, path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut pointer = null_mut();
        let mut length = 0;
        if VerQueryValueW(
            data.as_ptr().cast(),
            wide("\\VarFileInfo\\Translation").as_ptr(),
            &mut pointer,
            &mut length,
        ) == 0
            || length < 4
        {
            return None;
        }
        let pair = version_units(&data, size as usize, pointer.cast(), 2)?;
        let query = wide(format!(
            "\\StringFileInfo\\{:04x}{:04x}\\FileDescription",
            pair[0], pair[1]
        ));
        if VerQueryValueW(
            data.as_ptr().cast(),
            query.as_ptr(),
            &mut pointer,
            &mut length,
        ) == 0
            || pointer.is_null()
            || length == 0
        {
            return None;
        }
        let description = String::from_utf16_lossy(version_units(
            &data,
            size as usize,
            pointer.cast(),
            length as usize,
        )?)
        .trim_end_matches('\0')
        .trim()
        .to_owned();
        (!description.is_empty()).then_some(description)
    }
}
fn version_units(
    storage: &[u16],
    bytes: usize,
    pointer: *const u16,
    length: usize,
) -> Option<&[u16]> {
    let start = pointer.addr().checked_sub(storage.as_ptr().addr())?;
    let count = length.checked_mul(2)?;
    if start % 2 != 0 || start.checked_add(count)? > bytes {
        return None;
    }
    // Return a slice through the original allocation rather than dereferencing
    // a foreign pointer. Null/out-of-buffer/misaligned results are rejected.
    storage.get(start / 2..start / 2 + length)
}
pub fn time_text(format: &str) -> String {
    let mut time = SYSTEMTIME::default();
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time);
    }
    format
        .replace("YYYY", &format!("{:04}", time.wYear))
        .replace("MM", &format!("{:02}", time.wMonth))
        .replace("DD", &format!("{:02}", time.wDay))
        .replace("hh", &format!("{:02}", time.wHour))
        .replace("mm", &format!("{:02}", time.wMinute))
        .replace("ss", &format!("{:02}", time.wSecond))
}
pub fn identity(hwnd: HWND) -> Identity {
    Identity {
        name: name(hwnd),
        class: class(hwnd),
        title: title(hwnd),
    }
}
fn eligible_class(hwnd: HWND) -> Option<String> {
    unsafe {
        if hwnd.is_null()
            || IsWindowVisible(hwnd) == 0
            || GetAncestor(hwnd, GA_ROOT) != hwnd
            || hwnd == GetDesktopWindow()
            || hwnd == GetShellWindow()
            || pid(hwnd) == std::process::id()
            // Settings run in a separate process; owned native dialogs share its root owner.
            || crate::identity::settings_class(&class(GetAncestor(hwnd, GA_ROOTOWNER)))
        {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            from_mut(&mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0
        {
            return None;
        }
        let window_class = class(hwnd);
        if matches!(
            window_class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "WinSizeP.Overlay"
                | "WinSizeP.TopmostMarker"
        ) {
            return None;
        }
        Some(window_class)
    }
}
fn eligible(hwnd: HWND) -> bool {
    eligible_class(hwnd).is_some()
}
pub fn allowed(hwnd: HWND, exclusions: &[Identity]) -> bool {
    let Some(window_class) = eligible_class(hwnd) else {
        return false;
    };
    if !crate::security::can_control_window(hwnd) {
        return false;
    }
    if exclusions.is_empty() {
        return true;
    }
    // Check cheap class filters first so WH_KEYBOARD_LL avoids OpenProcess/QueryFullProcessImageNameW
    // and GetWindowTextW whenever no exclusion rule can match the foreground window's class.
    let mut cached_name: Option<String> = None;
    let mut cached_title: Option<String> = None;
    for rule in exclusions {
        if !rule.class.is_empty() && rule.class != window_class {
            continue;
        }
        if !rule.title.is_empty() {
            let window_title = cached_title.get_or_insert_with(|| title(hwnd));
            if *window_title != rule.title {
                continue;
            }
        }
        let window_name = if rule.name.is_empty() {
            ""
        } else {
            cached_name.get_or_insert_with(|| name(hwnd)).as_str()
        };
        let window_title = cached_title.as_deref().unwrap_or("");
        if rule.matches_or_unknown(window_name, &window_class, window_title) {
            return false;
        }
    }
    true
}
fn excluded_or_unknown(id: &Identity, exclusions: &[Identity]) -> bool {
    exclusions
        .iter()
        .any(|rule| rule.matches_or_unknown(&id.name, &id.class, &id.title))
}
fn matches(hwnd: HWND, selector: &Selector) -> bool {
    let Some(window_class) = eligible_class(hwnd) else {
        return false;
    };
    selector
        .class
        .as_ref()
        .is_none_or(|text| *text == window_class)
        && selector
            .pid
            .is_none_or(|id| id == pid(hwnd) || id == effective_pid(hwnd))
        && selector
            .title
            .as_ref()
            .is_none_or(|text| *text == title(hwnd))
        && selector
            .name
            .as_ref()
            .is_none_or(|text| text.eq_ignore_ascii_case(&name(hwnd)))
}
struct SearchWindow<'a> {
    selector: &'a Selector,
    found: HWND,
}
unsafe extern "system" fn enum_window(hwnd: HWND, data: LPARAM) -> i32 {
    let search = unsafe { &mut *(data as *mut SearchWindow<'_>) };
    if matches(hwnd, search.selector) {
        search.found = hwnd;
        0
    } else {
        1
    }
}
pub fn target(selector: &Selector) -> Result<HWND, String> {
    unsafe {
        let direct = selector.hwnd.or_else(|| {
            (selector.pid.is_none()
                && selector.name.is_none()
                && selector.class.is_none()
                && selector.title.is_none())
            .then_some(0)
        });
        let found = if let Some(handle) = direct {
            let hwnd = if handle == 0 {
                GetForegroundWindow()
            } else {
                handle as HWND
            };
            if matches(hwnd, selector) {
                hwnd
            } else {
                null_mut()
            }
        } else {
            let mut search = SearchWindow {
                selector,
                found: null_mut(),
            };
            EnumWindows(Some(enum_window), from_mut(&mut search) as isize);
            search.found
        };
        if found.is_null() {
            Err("No matching window / 没有匹配的窗口".into())
        } else {
            Ok(found)
        }
    }
}

pub fn bounds(hwnd: HWND) -> Result<(Rect, Rect), String> {
    unsafe {
        let mut outer = RECT::default();
        check(GetWindowRect(hwnd, &mut outer))?;
        let mut frame = outer;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            from_mut(&mut frame).cast(),
            size_of::<RECT>() as u32,
        ) < 0
            || frame.right <= frame.left
            || frame.bottom <= frame.top
        {
            frame = outer
        }
        Ok((rect(outer), rect(frame)))
    }
}

pub struct Drag {
    original: Option<WINDOWPLACEMENT>,
    original_outer: Option<Rect>,
    linked: Option<crate::neighbors::Drag>,
    hwnd: HWND,
    origin: POINT,
    frame: Rect,
    resize: bool,
    minimum: (i32, i32),
}
/// Pre-populate MINMAXINFO with Win32's default DPI-scaled track limits before sending
/// WM_GETMINMAXINFO, matching DefWindowProcW behavior so standard windows report true minimums.
pub(crate) fn default_minmax_info(hwnd: HWND) -> MINMAXINFO {
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut info = MINMAXINFO::default();
        info.ptMinTrackSize = POINT {
            x: GetSystemMetricsForDpi(SM_CXMINTRACK, dpi).max(1),
            y: GetSystemMetricsForDpi(SM_CYMINTRACK, dpi).max(1),
        };
        info.ptMaxTrackSize = POINT {
            x: GetSystemMetricsForDpi(SM_CXMAXTRACK, dpi).max(info.ptMinTrackSize.x),
            y: GetSystemMetricsForDpi(SM_CYMAXTRACK, dpi).max(info.ptMinTrackSize.y),
        };
        info
    }
}
fn settle_bounds(hwnd: HWND) -> Result<(Rect, Rect), String> {
    let mut observed = bounds(hwnd)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
    let mut stable = std::time::Instant::now();
    while std::time::Instant::now() < deadline {
        operations::check_cancelled()?;
        std::thread::sleep(std::time::Duration::from_millis(5));
        let current = bounds(hwnd)?;
        if current != observed {
            observed = current;
            stable = std::time::Instant::now();
        } else if stable.elapsed() >= std::time::Duration::from_millis(25) {
            break;
        }
    }
    Ok(observed)
}
fn restore(hwnd: HWND) -> Result<bool, String> {
    operations::check_cancelled()?;
    // SAFETY: HWND is validated by the caller. Posting a restore never waits for
    // the target's window procedure; polling only queries window-manager state.
    unsafe {
        if IsZoomed(hwnd) == 0 && IsIconic(hwnd) == 0 {
            return Ok(false);
        }
        let mut minimized = IsIconic(hwnd) != 0;
        check(ShowWindowAsync(hwnd, SW_RESTORE))?;
        let mut deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
            operations::check_cancelled()?;
            if minimized && IsIconic(hwnd) == 0 {
                // A window minimized while maximized is restored to maximized first.
                minimized = false;
                check(ShowWindowAsync(hwnd, SW_RESTORE))?;
                deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            }
            if std::time::Instant::now() >= deadline {
                return Err("Window restore timed out / 窗口还原超时".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    Ok(true)
}
impl Drag {
    pub fn start(hwnd: HWND, origin: POINT, resize: bool, cfg: &Config) -> Result<Self, String> {
        if cfg.mouse_enabled
            && cfg.linked_resize
            && let Some(linked) = crate::neighbors::Drag::start(origin, cursor()?, cfg)?
        {
            return Ok(Self {
                original: None,
                original_outer: None,
                linked: Some(linked),
                hwnd,
                origin,
                frame: Rect::default(),
                resize,
                minimum: (1, 1),
            });
        }
        if !allowed(hwnd, &cfg.exclusions) {
            return Err(cfg.tr("Window unavailable", "窗口不可操作").into());
        }
        unsafe {
            if IsHungAppWindow(hwnd) != 0 {
                return Err(cfg.tr("Window unresponsive", "窗口无响应").into());
            }
            let was_normal = IsZoomed(hwnd) == 0 && IsIconic(hwnd) == 0;
            let original_outer = was_normal.then(|| bounds(hwnd).map(|(outer, _)| outer)).transpose()?;
            let mut original = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            check(GetWindowPlacement(hwnd, &mut original))?;
            let restored = match restore(hwnd) {
                Ok(restored) => restored,
                Err(error) => {
                    original.flags |= WPF_ASYNCWINDOWPLACEMENT;
                    SetWindowPlacement(hwnd, &original);
                    return Err(error);
                }
            };
            let (outer, frame) = if restored {
                settle_bounds(hwnd)?
            } else {
                bounds(hwnd)?
            };
            let mut limits = default_minmax_info(hwnd);
            let mut result = 0;
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_GETMINMAXINFO,
                0,
                from_mut(&mut limits) as isize,
                SMTO_ABORTIFHUNG,
                100,
                &mut result,
            );
            let border_x = outer.width.saturating_sub(frame.width);
            let border_y = outer.height.saturating_sub(frame.height);
            let minimum = (
                limits.ptMinTrackSize.x.saturating_sub(border_x).max(1),
                limits.ptMinTrackSize.y.saturating_sub(border_y).max(1),
            );
            Ok(Self {
                original: Some(original),
                original_outer,
                linked: None,
                hwnd,
                origin,
                frame,
                resize,
                minimum,
            })
        }
    }
    pub fn follow(&self, point: POINT) -> Result<(), String> {
        if let Some(linked) = &self.linked {
            return linked.follow(point);
        }
        let wanted = drag_rect(self.frame, self.origin, point, self.resize, self.minimum);
        let (outer, frame) = bounds(self.hwnd)?;
        if self.resize {
            if wanted != frame {
                set_frame(self.hwnd, wanted, outer, frame)?;
            }
        } else if (wanted.x, wanted.y) != (frame.x, frame.y) {
            // Preserve SWP_NOSIZE on move-only drags so moving across mixed-DPI
            // monitors does not fight the target's WM_DPICHANGED scaling.
            let target = frame_position(
                Rect {
                    x: wanted.x,
                    y: wanted.y,
                    width: frame.width,
                    height: frame.height,
                },
                outer,
                frame,
            )?;
            operations::check_cancelled()?;
            unsafe {
                check(SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    target.x,
                    target.y,
                    0,
                    0,
                    SWP_ASYNCWINDOWPOS
                        | SWP_NOSIZE
                        | SWP_NOACTIVATE
                        | SWP_NOZORDER
                        | SWP_NOOWNERZORDER,
                ))?;
            }
        }
        Ok(())
    }
    pub fn cancel(&self) -> Result<(), String> {
        if let Some(linked) = &self.linked {
            linked.cancel()
        } else if let Some(outer) = self.original_outer {
            // Normal windows (including Aero-Snapped windows) restore their exact
            // starting bounds instead of reverting to pre-snap rcNormalPosition.
            unsafe {
                check(SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    outer.x,
                    outer.y,
                    outer.width,
                    outer.height,
                    SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                ))
            }
        } else if let Some(original) = &self.original {
            let mut placement = *original;
            placement.flags |= WPF_ASYNCWINDOWPLACEMENT;
            unsafe { check(SetWindowPlacement(self.hwnd, &placement)) }
        } else {
            Ok(())
        }
    }
    pub fn pending(&self) -> bool {
        self.linked.as_ref().is_some_and(|linked| linked.pending())
    }
    pub fn status(&self) -> Result<(), String> {
        self.linked
            .as_ref()
            .map_or(Ok(()), |linked| linked.status())
    }
}
#[cfg(test)]
pub(crate) fn set_frames(wanted: &[(HWND, Rect)]) -> Result<(), String> {
    // Validate every participant before posting any move. Coordinates are converted
    // from visible frames using each window's own invisible resize margins.
    let positions = wanted
        .iter()
        .map(|&(hwnd, rect)| {
            if unsafe { IsWindow(hwnd) } == 0 {
                return Err("Linked window closed / 联动窗口已关闭".into());
            }
            let (outer, frame) = bounds(hwnd)?;
            Ok((hwnd, frame_position(rect, outer, frame)?))
        })
        .collect::<Result<Vec<_>, String>>()?;
    for (hwnd, rect) in positions {
        unsafe {
            check(SetWindowPos(
                hwnd,
                null_mut(),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            ))?;
        }
    }
    Ok(())
}
fn drag_rect(frame: Rect, origin: POINT, point: POINT, resize: bool, minimum: (i32, i32)) -> Rect {
    let dx = point.x.saturating_sub(origin.x);
    let dy = point.y.saturating_sub(origin.y);
    if resize {
        Rect {
            width: frame.width.saturating_add(dx).max(minimum.0),
            height: frame.height.saturating_add(dy).max(minimum.1),
            ..frame
        }
    } else {
        Rect {
            x: frame.x.saturating_add(dx),
            y: frame.y.saturating_add(dy),
            ..frame
        }
    }
}
fn position(hwnd: HWND, req: &Request, cfg: &Config, point: POINT) -> Result<(), String> {
    unsafe {
        let preset = req
            .preset
            .as_ref()
            .map(|key| {
                cfg.preset(key).ok_or_else(|| {
                    format!(
                        "Unknown preset or key without a layout / 未知预设或按键未绑定布局: {key}"
                    )
                })
            })
            .transpose()?;
        if IsHungAppWindow(hwnd) != 0 {
            return Err("Window unresponsive / 窗口无响应".into());
        }
        let area = preset
            .map(|layout| screen(point, layout.monitor))
            .transpose()?;
        let resolve = |frame: Rect| -> Result<Rect, String> {
            let base = match (preset, &area) {
                (Some(layout), Some(area)) => layout.resolve(area.work, frame, desktop())?,
                _ => frame,
            };
            let (width, height) = req.size.unwrap_or((base.width, base.height));
            Ok(Rect {
                x: req.x.unwrap_or(base.x),
                y: req.y.unwrap_or(base.y),
                width,
                height,
            })
        };
        // Reject missing monitors and invalid rectangles before restoring a maximized target.
        // Skip iconic outer-vs-frame margin subtraction because GetWindowRect is (-32000,-32000,160,28)
        // while DWM may still report the pre-minimized frame.
        let (outer, frame) = bounds(hwnd)?;
        if IsIconic(hwnd) == 0 {
            frame_position(resolve(frame)?, outer, frame)?;
        } else {
            resolve(frame)?;
        }
        restore(hwnd)?;
        let (outer, frame) = bounds(hwnd)?;
        let wanted = resolve(frame)?;
        set_frame(hwnd, wanted, outer, frame)?;
        // A posted move is not a completed move. Both the target's DPI handler and
        // DWM's visible frame can settle later; require a stable observed result.
        use std::time::{Duration, Instant};
        let until = Instant::now() + Duration::from_millis(1200);
        let mut observed = (outer, frame, GetDpiForWindow(hwnd));
        let mut stable = Instant::now();
        let mut last_request = Instant::now();
        let mut corrections = 0;
        let mut refused = None;
        let mut answered: Option<Instant> = None;
        while Instant::now() < until {
            operations::check_cancelled()?;
            std::thread::sleep(Duration::from_millis(10));
            let (outer, frame) = bounds(hwnd)?;
            let current = (outer, frame, GetDpiForWindow(hwnd));
            if current != observed {
                observed = current;
                stable = Instant::now();
                answered = None;
            }
            if stable.elapsed() < Duration::from_millis(60) {
                continue;
            }
            if frame == wanted {
                return Ok(());
            }
            // A window that enforces its own size (fixed dialogs, minimum track size,
            // character-cell consoles) never matches. Once a repeated request leaves it
            // where it was and its thread keeps answering, that rectangle is final. A
            // busy thread does not answer, so a pending move is never mistaken for this.
            let mut reply = 0;
            if refused == Some(frame)
                && SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 50, &mut reply) != 0
            {
                match answered {
                    Some(first) if first.elapsed() >= Duration::from_millis(40) => return Ok(()),
                    Some(_) => {}
                    None => answered = Some(Instant::now()),
                }
            }
            if corrections < 4 && last_request.elapsed() >= Duration::from_millis(180) {
                refused = Some(frame);
                set_frame(hwnd, wanted, outer, frame)?;
                last_request = Instant::now();
                stable = Instant::now();
                corrections += 1;
            }
        }
        Err("Window did not reach the requested rectangle (timed out or constrained) / 窗口未达到请求的位置尺寸（超时或受窗口限制）".into())
    }
}

pub(crate) fn frame_position(wanted: Rect, outer: Rect, frame: Rect) -> Result<Rect, String> {
    let overflow = "Invalid rectangle / 矩形越界";
    let offset = |value: i32, raw: i32, visible: i32| {
        i32::try_from(i64::from(value) + i64::from(raw) - i64::from(visible)).map_err(|_| overflow)
    };
    if wanted.width <= 0 || wanted.height <= 0 {
        return Err(overflow.into());
    }
    let x = offset(wanted.x, outer.x, frame.x)?;
    let y = offset(wanted.y, outer.y, frame.y)?;
    let width = offset(wanted.width, outer.width, frame.width)?;
    let height = offset(wanted.height, outer.height, frame.height)?;
    if width <= 0
        || height <= 0
        || x.checked_add(width).is_none()
        || y.checked_add(height).is_none()
    {
        return Err(overflow.into());
    }
    Ok(Rect {
        x,
        y,
        width,
        height,
    })
}
fn centered_rect(frame: Rect, source_dpi: i32, destination: &Display) -> Rect {
    let scale = |value: i32, limit: i32| {
        ((i64::from(value) * i64::from(destination.dpi.max(1)) + i64::from(source_dpi.max(1)) / 2)
            / i64::from(source_dpi.max(1)))
        .clamp(1, i64::from(limit.max(1))) as i32
    };
    let width = scale(frame.width, destination.work.width);
    let height = scale(frame.height, destination.work.height);
    Rect {
        x: destination.work.x + (destination.work.width - width) / 2,
        y: destination.work.y + (destination.work.height - height) / 2,
        width,
        height,
    }
}
fn center_window(hwnd: HWND, cfg: &Config, point: POINT) -> Result<(), String> {
    if unsafe { IsHungAppWindow(hwnd) } != 0 {
        return Err("Window unresponsive / 窗口无响应".into());
    }
    let destination = screen(point, 0)?;
    let restored = restore(hwnd)?;
    let source = display(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    let (_, frame) = if restored {
        settle_bounds(hwnd)?
    } else {
        bounds(hwnd)?
    };
    let wanted = centered_rect(frame, source.dpi, &destination);
    position(
        hwnd,
        &Request {
            x: Some(wanted.x),
            y: Some(wanted.y),
            size: Some((wanted.width, wanted.height)),
            ..Default::default()
        },
        cfg,
        point,
    )
}
fn fullscreen_window(hwnd: HWND, cfg: &Config, point: POINT) -> Result<(), String> {
    use std::time::{Duration, Instant};
    if unsafe { IsHungAppWindow(hwnd) } != 0 {
        return Err("Window unresponsive / 窗口无响应".into());
    }
    let target_screen = screen(point, 0)?;
    // SAFETY: only a payload-free system command is sent to the validated target.
    unsafe {
        if GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_MAXIMIZEBOX != 0 {
            let current_monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let target_monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let same_monitor = current_monitor == target_monitor;
            if IsZoomed(hwnd) != 0 && same_monitor {
                return Ok(());
            }
            if !same_monitor {
                restore(hwnd)?;
                let (outer, frame) = bounds(hwnd)?;
                let wanted = centered_rect(
                    frame,
                    display(current_monitor).map_or(target_screen.dpi, |d| d.dpi),
                    &target_screen,
                );
                set_frame(hwnd, wanted, outer, frame)?;
            }
            let mut result = 0;
            if SendMessageTimeoutW(
                hwnd,
                WM_SYSCOMMAND,
                SC_MAXIMIZE as usize,
                0,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                250,
                &mut result,
            ) != 0
            {
                let deadline = Instant::now() + Duration::from_millis(250);
                while Instant::now() < deadline {
                    operations::check_cancelled()?;
                    if IsZoomed(hwnd) != 0 {
                        return Ok(());
                    }
                    if let Ok((_, frame)) = bounds(hwnd)
                        && frame == target_screen.full
                    {
                        // Respect custom borderless fullscreen without shrinking to work area.
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
    let work = target_screen.work;
    position(
        hwnd,
        &Request {
            x: Some(work.x),
            y: Some(work.y),
            size: Some((work.width, work.height)),
            ..Default::default()
        },
        cfg,
        point,
    )
}
fn set_frame(hwnd: HWND, wanted: Rect, outer: Rect, frame: Rect) -> Result<(), String> {
    operations::check_cancelled()?;
    let Rect {
        x,
        y,
        width,
        height,
    } = frame_position(wanted, outer, frame)?;
    unsafe {
        check(SetWindowPos(
            hwnd,
            null_mut(),
            x,
            y,
            width,
            height,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        ))
    }
}
pub fn topmost(hwnd: HWND) -> Result<bool, String> {
    // SAFETY: querying a foreign HWND does not dereference it. A zero style is
    // valid, so distinguish it from a failed query using the thread's last error.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if style == 0 && GetLastError() != ERROR_SUCCESS {
            return Err(err());
        }
        Ok(style as u32 & WS_EX_TOPMOST != 0)
    }
}
fn set_topmost(hwnd: HWND, mode: Switch) -> Result<bool, String> {
    let current = topmost(hwnd)?;
    let wanted = mode.value(current);
    if wanted == current {
        return Ok(current);
    }
    if unsafe { IsHungAppWindow(hwnd) } != 0 {
        return Err("Window unresponsive / 窗口无响应".into());
    }
    // SAFETY: SetWindowPos validates the handle. Keep the request asynchronous
    // so an unresponsive window procedure cannot block this thread indefinitely.
    unsafe {
        check(SetWindowPos(
            hwnd,
            if wanted { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
        ))?;
    }
    // Posting the request only confirms it was queued. Wait for the actual
    // style before a caller reports success or decides the next toggle.
    let until = std::time::Instant::now() + std::time::Duration::from_millis(1200);
    let mut answered: Option<std::time::Instant> = None;
    loop {
        operations::check_cancelled()?;
        if topmost(hwnd)? == wanted {
            return Ok(wanted);
        }
        if unsafe { IsHungAppWindow(hwnd) } != 0 {
            return Err("Window unresponsive / 窗口无响应".into());
        }
        // If the target thread already processed messages and kept ignoring the
        // change, fail promptly instead of blocking for the full 1.2s timeout.
        let mut reply = 0;
        if unsafe { SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 50, &mut reply) }
            != 0
        {
            match answered {
                Some(first) if first.elapsed() >= std::time::Duration::from_millis(200) => {
                    return Err("Always-on-top change was refused / 目标窗口拒绝更改置顶状态".into());
                }
                Some(_) => {}
                None => answered = Some(std::time::Instant::now()),
            }
        }
        if std::time::Instant::now() >= until {
            return Err("Always-on-top change timed out / 置顶状态切换超时".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
fn opacity_alpha(percent: u8) -> u8 {
    ((u32::from(percent) * 255 + 50) / 100) as u8
}
fn set_opacity(hwnd: HWND, percent: u8) -> Result<(), String> {
    if !(1..=100).contains(&percent) {
        return Err("Opacity must be between 1 and 100 / 不透明度必须在 1 到 100 之间".into());
    }
    if unsafe { IsHungAppWindow(hwnd) } != 0 {
        return Err("Window unresponsive / 窗口无响应".into());
    }
    // SAFETY: hwnd is a validated top-level window. Extended style and layered attributes
    // are read and updated only through Win32 APIs, and WS_EX_LAYERED is restored on failure.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if ex_style == 0 && GetLastError() != ERROR_SUCCESS {
            return Err(err());
        }
        let layered = ex_style as u32 & WS_EX_LAYERED != 0;
        if percent == 100 {
            if !layered {
                return Ok(());
            }
            let mut key = 0;
            let mut alpha = 0;
            let mut flags = 0;
            if GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) == 0 {
                // Windows using UpdateLayeredWindow (per-pixel alpha) do not expose LWA_*
                // attributes; leave their layering style intact.
                return Ok(());
            }
            if flags & LWA_COLORKEY != 0 {
                return check(SetLayeredWindowAttributes(
                    hwnd,
                    key,
                    255,
                    flags | LWA_ALPHA,
                ));
            }
            check(SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA))?;
            SetLastError(ERROR_SUCCESS);
            let previous = SetWindowLongW(
                hwnd,
                GWL_EXSTYLE,
                (ex_style as u32 & !WS_EX_LAYERED) as i32,
            );
            if previous == 0 && GetLastError() != ERROR_SUCCESS {
                return Err(err());
            }
            RedrawWindow(
                hwnd,
                std::ptr::null(),
                null_mut(),
                RDW_ERASE | RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
            );
            return Ok(());
        }
        let alpha = opacity_alpha(percent);
        if !layered {
            SetLastError(ERROR_SUCCESS);
            let previous = SetWindowLongW(
                hwnd,
                GWL_EXSTYLE,
                (ex_style as u32 | WS_EX_LAYERED) as i32,
            );
            if previous == 0 && GetLastError() != ERROR_SUCCESS {
                return Err(err());
            }
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED == 0 {
                return Err(
                    "Target window refused opacity change / 目标窗口拒绝更改不透明度".into(),
                );
            }
            if let Err(error) = check(SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA)) {
                SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style);
                return Err(error);
            }
            return Ok(());
        }
        let mut key = 0;
        let mut current = 0;
        let mut flags = 0;
        if GetLayeredWindowAttributes(hwnd, &mut key, &mut current, &mut flags) != 0
            && flags & LWA_COLORKEY != 0
        {
            check(SetLayeredWindowAttributes(
                hwnd,
                key,
                alpha,
                flags | LWA_ALPHA,
            ))
        } else {
            check(SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA))
        }
    }
}
pub fn apply(
    hwnd: HWND,
    req: &Request,
    cfg: &Config,
    path: &Path,
    point: POINT,
) -> Result<(), String> {
    if !eligible(hwnd) {
        return Err(cfg.tr("No window", "无可操作的窗口").into());
    }
    if (req.geometry() || req.top.is_some() || req.opacity.is_some())
        && !crate::security::can_control_window(hwnd)
    {
        return Err(cfg
            .tr(
                "Window permissions are higher or unavailable",
                "目标窗口权限较高或无法查询权限",
            )
            .into());
    }
    let id = (req.ignore.is_some() || !cfg.exclusions.is_empty()).then(|| identity(hwnd));
    let excluded = id
        .as_ref()
        .is_some_and(|id| excluded_or_unknown(id, &cfg.exclusions));
    if excluded
        && req.ignore.is_none_or(|mode| mode.value(true))
        && (req.geometry() || req.top.is_some() || req.opacity.is_some())
    {
        return Err(cfg.tr("Excluded window", "窗口已排除").into());
    }
    if req.fullscreen {
        fullscreen_window(hwnd, cfg, point)?;
    } else if req.center {
        center_window(hwnd, cfg, point)?;
    } else if req.geometry() {
        position(hwnd, req, cfg, point)?
    }
    if let Some(mode) = req.top {
        let state = set_topmost(hwnd, mode)?;
        crate::topmost_marker::record(hwnd, state)?;
    }
    if let Some(opacity) = req.opacity {
        set_opacity(hwnd, opacity)?;
    }
    if let (Some(mode), Some(id)) = (req.ignore, id) {
        if id.name.is_empty() {
            return Err(cfg.tr("Cannot read process name", "无法读取进程名").into());
        }
        config::load(path, Some((&id, mode)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn monitor_cache_reuses_probes_and_invalidates_across_threads() {
        use super::*;
        let _dpi = crate::test_support::Dpi::new();
        invalidate_displays();
        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST) };
        let first = display(monitor).unwrap();
        for _ in 0..100 {
            assert_eq!(display(monitor).unwrap().dpi, first.dpi);
        }
        assert_eq!(DISPLAY_CACHE.with_borrow(|cache| cache.1.len()), 1);
        std::thread::spawn(invalidate_displays).join().unwrap();
        assert_ne!(DISPLAY_CACHE.with_borrow(|cache| cache.0), display_epoch());
        assert_eq!(display(monitor).unwrap().work, first.work);
        assert_eq!(DISPLAY_CACHE.with_borrow(|cache| cache.0), display_epoch());
        assert_eq!(DISPLAY_CACHE.with_borrow(|cache| cache.1.len()), 1);
    }
    #[test]
    fn centering_scales_dpi_and_clamps_only_oversized_edges() {
        use super::*;
        let destination = Display {
            number: 2,
            dpi: 144,
            full: Rect {
                x: -1920,
                y: -1080,
                width: 1920,
                height: 1080,
            },
            work: Rect {
                x: -1920,
                y: -1080,
                width: 1920,
                height: 1040,
            },
        };
        let frame = Rect {
            x: 100,
            y: 100,
            width: 800,
            height: 400,
        };
        assert_eq!(
            centered_rect(frame, 96, &destination),
            Rect {
                x: -1560,
                y: -860,
                width: 1200,
                height: 600
            }
        );
        assert_eq!(
            centered_rect(
                Rect {
                    width: 1600,
                    ..frame
                },
                96,
                &destination
            ),
            Rect {
                x: -1920,
                y: -860,
                width: 1920,
                height: 600
            }
        );
        assert_eq!(
            centered_rect(
                Rect {
                    width: 3000,
                    height: 2000,
                    ..frame
                },
                96,
                &destination
            ),
            destination.work
        );
        assert_eq!(
            centered_rect(
                Rect {
                    width: 1200,
                    height: 600,
                    ..frame
                },
                144,
                &Display {
                    dpi: 96,
                    ..destination
                }
            ),
            Rect {
                x: -1360,
                y: -760,
                width: 800,
                height: 400
            }
        );
    }
    struct TopmostWindow {
        hwnd: super::HWND,
        stop: std::sync::mpsc::Sender<()>,
        owner: Option<std::thread::JoinHandle<()>>,
    }
    impl TopmostWindow {
        fn new(top: bool, delay: std::time::Duration) -> Self {
            use super::*;
            let (ready, window) = std::sync::mpsc::sync_channel(1);
            let (stop, stopped) = std::sync::mpsc::channel();
            let owner = std::thread::spawn(move || {
                // SAFETY: the test thread owns this hidden window, pumps its
                // messages, and destroys it before exiting. No user window is used.
                unsafe {
                    let hwnd = CreateWindowExW(
                        if top { WS_EX_TOPMOST } else { 0 },
                        windows_sys::core::w!("STATIC"),
                        std::ptr::null(),
                        WS_POPUP,
                        0,
                        0,
                        100,
                        100,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        std::ptr::null(),
                    );
                    assert!(!hwnd.is_null());
                    ready.send(hwnd as usize).unwrap();
                    // Model a busy target that cannot process the posted change yet.
                    if matches!(
                        stopped.recv_timeout(delay),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        loop {
                            let mut message = MSG::default();
                            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                                DispatchMessageW(&message);
                            }
                            if !matches!(
                                stopped.recv_timeout(std::time::Duration::from_millis(1)),
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                            ) {
                                break;
                            }
                        }
                    }
                    DestroyWindow(hwnd);
                }
            });
            Self {
                hwnd: window
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap() as _,
                stop,
                owner: Some(owner),
            }
        }
    }
    impl Drop for TopmostWindow {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            self.owner.take().unwrap().join().unwrap();
        }
    }
    #[test]
    fn topmost_toggle_waits_for_the_target_and_reads_external_changes() {
        use std::time::Duration;
        for initial in [false, true] {
            let window = TopmostWindow::new(initial, Duration::from_millis(150));
            assert_eq!(topmost(window.hwnd).unwrap(), initial);
            set_topmost(window.hwnd, Switch::Toggle).unwrap();
            assert_eq!(topmost(window.hwnd).unwrap(), !initial);
            set_topmost(window.hwnd, Switch::Toggle).unwrap();
            assert_eq!(topmost(window.hwnd).unwrap(), initial);
            for (mode, wanted) in [(Switch::On, true), (Switch::Off, false)] {
                set_topmost(window.hwnd, mode).unwrap();
                set_topmost(window.hwnd, mode).unwrap();
                assert_eq!(topmost(window.hwnd).unwrap(), wanted);
            }
            // SAFETY: the fixture keeps this window and its message pump alive.
            // Change it outside our helper, as another tool or the application would.
            unsafe {
                check(SetWindowPos(
                    window.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                ))
                .unwrap();
            }
            assert!(topmost(window.hwnd).unwrap());
            set_topmost(window.hwnd, Switch::Toggle).unwrap();
            assert!(!topmost(window.hwnd).unwrap());
        }
    }
    #[test]
    #[ignore = "requires access to the interactive desktop and its work area"]
    fn fullscreen_uses_maximize_or_work_area_fallback() {
        use super::*;
        let _dpi = crate::test_support::Dpi::new();
        let cfg = crate::test_support::cfg();
        let point = cursor().unwrap();
        let target = TopmostWindow::new(false, std::time::Duration::ZERO);
        fullscreen_window(target.hwnd, &cfg, point).unwrap();
        assert_eq!(
            bounds(target.hwnd).unwrap().1,
            screen(point, 0).unwrap().work
        );
        unsafe {
            SetWindowLongW(
                target.hwnd,
                GWL_STYLE,
                (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as i32,
            );
        }
        fullscreen_window(target.hwnd, &cfg, point).unwrap();
        assert_ne!(unsafe { IsZoomed(target.hwnd) }, 0);
    }
    #[test]
    fn topmost_does_not_report_success_when_the_target_stops_processing() {
        let window = TopmostWindow::new(true, std::time::Duration::from_secs(5));
        let error = set_topmost(window.hwnd, Switch::Toggle).unwrap_err();
        // Depending on the system's hung-window threshold, the target is either
        // reported as unresponsive or as timing out; both must never be success.
        assert!(
            error.contains("timed out") || error.contains("Window unresponsive"),
            "{error}"
        );
        assert!(topmost(window.hwnd).unwrap());
    }
    #[test]
    fn topmost_rejects_invalid_handles_but_accepts_a_zero_extended_style() {
        assert!(topmost(null_mut()).is_err());
        let window = TopmostWindow::new(false, std::time::Duration::ZERO);
        // SAFETY: the fixture owns the window until this assertion finishes.
        assert_eq!(unsafe { GetWindowLongW(window.hwnd, GWL_EXSTYLE) }, 0);
        assert!(!topmost(window.hwnd).unwrap());
    }
    #[test]
    fn version_resources_reject_unaligned_and_out_of_bounds_results() {
        let data = [10u16, 20, 30, 40];
        assert_eq!(
            super::version_units(&data, 8, data.as_ptr().wrapping_add(1), 2),
            Some(&data[1..3])
        );
        assert!(super::version_units(&data, 8, data.as_ptr().wrapping_add(3), 2).is_none());
        assert!(super::version_units(&data, 7, data.as_ptr().wrapping_add(3), 1).is_none());
        assert!(
            super::version_units(
                &data,
                8,
                data.as_ptr().cast::<u8>().wrapping_add(1).cast(),
                1
            )
            .is_none()
        );
        assert!(super::version_units(&data, 8, std::ptr::null(), 1).is_none());
    }
    #[test]
    fn positioning_does_not_wait_for_another_window_thread() {
        use std::{
            ptr::{null, null_mut},
            time::{Duration, Instant},
        };
        use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};
        let (send, receive) = std::sync::mpsc::channel();
        let owner = std::thread::spawn(move || unsafe {
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!hwnd.is_null());
            send.send(hwnd as usize).unwrap();
            // Deliberately stop this test window's pump, never another application's.
            std::thread::sleep(Duration::from_millis(1000));
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            DestroyWindow(hwnd);
        });
        let hwnd = receive.recv_timeout(Duration::from_secs(5)).unwrap() as _;
        let original = super::Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let started = Instant::now();
        let result = super::set_frame(hwnd, super::Rect { x: 10, ..original }, original, original);
        let elapsed = started.elapsed();
        owner.join().unwrap();
        result.unwrap();
        assert!(
            elapsed < Duration::from_millis(750),
            "window thread blocked caller for {elapsed:?}"
        );
    }
    use super::*;
    #[test]
    #[ignore = "read-only exclusion check against an already-open settings window"]
    fn open_settings_are_excluded() {
        // SAFETY: only query handles and window metadata; the existing UI is left untouched.
        let window = unsafe { FindWindowW(crate::identity::SETTINGS_CLASS, std::ptr::null()) };
        assert!(
            !window.is_null(),
            "Open settings before this read-only check"
        );
        assert_ne!(
            pid(window),
            std::process::id(),
            "Needs a separate settings process"
        );
        for hwnd in [window, unsafe { GetLastActivePopup(window) }] {
            assert!(
                !allowed(hwnd, &[]),
                "Settings or its owned dialog was allowed"
            );
            assert!(
                target(&Selector {
                    hwnd: Some(hwnd as usize),
                    ..Default::default()
                })
                .is_err()
            );
        }
        assert!(
            target(&Selector {
                pid: Some(pid(window)),
                ..Default::default()
            })
            .is_err()
        );
    }
    #[test]
    fn resizing_preserves_top_left_and_respects_minimum() {
        let frame = Rect {
            x: -800,
            y: 20,
            width: 640,
            height: 480,
        };
        let origin = POINT { x: 20, y: 20 };
        let resized = drag_rect(frame, origin, POINT { x: -900, y: 80 }, true, (120, 90));
        assert_eq!(
            resized,
            Rect {
                width: 120,
                height: 540,
                ..frame
            }
        );
        let moved = drag_rect(frame, origin, POINT { x: 100, y: -20 }, false, (1, 1));
        assert_eq!(
            moved,
            Rect {
                x: -720,
                y: -20,
                ..frame
            }
        );
    }
    #[test]
    fn opacity_sets_layered_alpha_and_restores_non_layered_state_at_100() {
        assert_eq!(opacity_alpha(1), 3);
        assert_eq!(opacity_alpha(50), 128);
        assert_eq!(opacity_alpha(99), 252);
        assert_eq!(opacity_alpha(100), 255);
        assert!(set_opacity(null_mut(), 0).is_err());
        assert!(set_opacity(null_mut(), 101).is_err());

        let window = TopmostWindow::new(false, std::time::Duration::ZERO);
        // Setting 100% on a non-layered window leaves it non-layered.
        set_opacity(window.hwnd, 100).unwrap();
        assert_eq!(
            unsafe { GetWindowLongW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_LAYERED,
            0
        );
        // Setting 1..99 adds WS_EX_LAYERED and sets the corresponding LWA_ALPHA.
        set_opacity(window.hwnd, 50).unwrap();
        assert_ne!(
            unsafe { GetWindowLongW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_LAYERED,
            0
        );
        let (mut key, mut alpha, mut flags) = (0, 0, 0);
        assert_ne!(
            unsafe { GetLayeredWindowAttributes(window.hwnd, &mut key, &mut alpha, &mut flags) },
            0
        );
        assert_eq!((alpha, flags), (128, LWA_ALPHA));
        // Updating while already layered updates the alpha cleanly.
        set_opacity(window.hwnd, 1).unwrap();
        assert_ne!(
            unsafe { GetLayeredWindowAttributes(window.hwnd, &mut key, &mut alpha, &mut flags) },
            0
        );
        assert_eq!((alpha, flags), (3, LWA_ALPHA));
        // Restoring to 100% clears WS_EX_LAYERED on alpha-only layered windows.
        set_opacity(window.hwnd, 100).unwrap();
        assert_eq!(
            unsafe { GetWindowLongW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_LAYERED,
            0
        );
        // Color-key layered windows keep WS_EX_LAYERED and their color key at both <100 and 100.
        unsafe {
            SetWindowLongW(window.hwnd, GWL_EXSTYLE, WS_EX_LAYERED as i32);
            check(SetLayeredWindowAttributes(
                window.hwnd,
                0x0012_3456,
                255,
                LWA_COLORKEY | LWA_ALPHA,
            ))
            .unwrap();
        }
        set_opacity(window.hwnd, 80).unwrap();
        assert_ne!(
            unsafe { GetLayeredWindowAttributes(window.hwnd, &mut key, &mut alpha, &mut flags) },
            0
        );
        assert_eq!(
            (key, alpha, flags),
            (0x0012_3456, opacity_alpha(80), LWA_COLORKEY | LWA_ALPHA)
        );
        set_opacity(window.hwnd, 100).unwrap();
        assert_ne!(
            unsafe { GetWindowLongW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_LAYERED,
            0
        );
        assert_ne!(
            unsafe { GetLayeredWindowAttributes(window.hwnd, &mut key, &mut alpha, &mut flags) },
            0
        );
        assert_eq!((key, alpha, flags), (0x0012_3456, 255, LWA_COLORKEY | LWA_ALPHA));
    }
}

#[cfg(test)]
mod multi_monitor_regressions {
    use super::*;
    use crate::test_support::{Dpi, displays, point};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if message == WM_DPICHANGED {
            let delay = unsafe { GetPropW(hwnd, windows_sys::core::w!("AuditDelay")) } as usize;
            if delay != 0 {
                std::thread::sleep(Duration::from_millis(delay as u64));
            }
            let r = unsafe { &*(lp as *const RECT) };
            unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            return 0;
        }
        if message == WM_APP + 77 {
            let events = unsafe {
                &*(GetPropW(hwnd, windows_sys::core::w!("AuditEvents")) as *const AtomicUsize)
            };
            events.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            return 0;
        }
        if message == WM_CLOSE {
            unsafe {
                DestroyWindow(hwnd);
                PostQuitMessage(0);
            }
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, message, wp, lp) }
    }

    fn target(d: &Display, delay: usize) -> (usize, std::thread::JoinHandle<()>, Arc<AtomicUsize>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let x = d.work.x + 40;
        let y = d.work.y + 40;
        let events = Arc::new(AtomicUsize::new(0));
        let copy = events.clone();
        let worker = std::thread::spawn(move || {
            let _dpi = Dpi::new();
            unsafe {
                let name = windows_sys::core::w!("WinSizeP.EdgeAudit.Target");
                let module =
                    windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
                RegisterClassW(&WNDCLASSW {
                    lpszClassName: name,
                    lpfnWndProc: Some(proc),
                    hInstance: module,
                    ..Default::default()
                });
                let window = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    name,
                    windows_sys::core::w!("WinSizeP audit temporary target"),
                    WS_OVERLAPPEDWINDOW,
                    x,
                    y,
                    800,
                    600,
                    null_mut(),
                    null_mut(),
                    module,
                    std::ptr::null(),
                );
                assert!(!window.is_null());
                SetPropW(window, windows_sys::core::w!("AuditDelay"), delay as HANDLE);
                SetPropW(
                    window,
                    windows_sys::core::w!("AuditEvents"),
                    Arc::as_ptr(&copy) as HANDLE,
                );
                ShowWindow(window, SW_SHOWNOACTIVATE);
                tx.send(window as usize).unwrap();
                let mut message = MSG::default();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });
        (
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            worker,
            events,
        )
    }

    fn probe(delay: usize, busy: bool) -> Option<(Result<(), String>, Rect, Rect, u128)> {
        let _dpi = Dpi::new();
        let displays = crate::test_support::require_displays(true)?;
        let low = &displays.first().unwrap().1;
        let high = &displays.last().unwrap().1;
        let (handle, worker, events) = target(low, delay);
        let hwnd = handle as HWND;
        if busy {
            unsafe {
                PostMessageW(hwnd, WM_APP + 77, 0, 0);
            }
            let deadline = Instant::now() + Duration::from_secs(1);
            while events.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(events.load(Ordering::SeqCst), 1);
        }
        let wanted = Rect {
            x: high.work.x + 100,
            y: high.work.y + 100,
            width: 1000,
            height: 700,
        };
        let request = Request {
            x: Some(wanted.x),
            y: Some(wanted.y),
            size: Some((wanted.width, wanted.height)),
            ..Default::default()
        };
        let start = Instant::now();
        let result = position(hwnd, &request, &crate::test_support::cfg(), point(high));
        let elapsed = start.elapsed().as_millis();
        let at_return = bounds(hwnd).unwrap().1;
        std::thread::sleep(Duration::from_millis(600));
        let eventual = bounds(hwnd).unwrap().1;
        println!(
            "delay={delay} busy={busy} result={result:?} elapsed_ms={elapsed} requested={wanted:?} at_return={at_return:?} eventual={eventual:?} dpi={}",
            unsafe { GetDpiForWindow(hwnd) }
        );
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        worker.join().unwrap();
        Some((result, wanted, eventual, elapsed))
    }

    #[test]
    #[ignore = "requires two monitors with different DPI and temporary target windows"]
    fn center_scales_on_real_mixed_dpi_monitors() {
        let _dpi = Dpi::new();
        let Some(displays) = crate::test_support::require_displays(true) else {
            return;
        };
        let low = &displays.first().unwrap().1;
        let high = &displays.last().unwrap().1;
        for (source, destination) in [(low, high), (high, low)] {
            let (handle, worker, _) = target(source, 0);
            let hwnd = handle as HWND;
            let wanted = centered_rect(bounds(hwnd).unwrap().1, source.dpi, destination);
            let result = center_window(hwnd, &crate::test_support::cfg(), point(destination));
            let actual = bounds(hwnd).unwrap().1;
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            worker.join().unwrap();
            println!(
                "center dpi {} -> {}, expected={wanted:?}, actual={actual:?}, result={result:?}",
                source.dpi, destination.dpi
            );
            result.unwrap();
            assert_eq!(actual, wanted);
        }
    }

    #[test]
    #[ignore = "measures same-monitor positioning latency on a responsive and deliberately busy temporary window"]
    fn measure_positioning_wait_on_responsive_and_busy_windows() {
        let _dpi = Dpi::new();
        let display = displays().remove(0).1;
        for busy in [false, true] {
            let (handle, worker, events) = target(&display, 0);
            let hwnd = handle as HWND;
            if busy {
                unsafe {
                    PostMessageW(hwnd, WM_APP + 77, 0, 0);
                }
                let deadline = Instant::now() + Duration::from_secs(1);
                while events.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            let started = Instant::now();
            let req = Request {
                x: Some(display.work.x + 70),
                y: Some(display.work.y + 70),
                size: Some((600, 400)),
                ..Default::default()
            };
            let result = position(hwnd, &req, &crate::test_support::cfg(), point(&display));
            let elapsed = started.elapsed();
            let actual = bounds(hwnd).unwrap().1;
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            worker.join().unwrap();
            result.unwrap();
            assert_eq!(
                actual,
                Rect {
                    x: display.work.x + 70,
                    y: display.work.y + 70,
                    width: 600,
                    height: 400
                }
            );
            println!("position busy={busy} elapsed_ms={}", elapsed.as_millis());
        }
    }

    #[test]
    #[ignore = "requires an interactive desktop; some cases need mixed DPI monitors"]
    fn position_corrects_immediate_cross_dpi_target() {
        let Some((result, wanted, actual, _)) = probe(0, false) else {
            return;
        };
        result.unwrap();
        assert_eq!(actual, wanted);
    }

    #[test]
    #[ignore = "requires an interactive desktop; some cases need mixed DPI monitors"]
    fn position_verifies_busy_cross_dpi_target_before_success() {
        let Some((result, wanted, actual, _)) = probe(0, true) else {
            return;
        };
        assert!(
            result.is_err() || actual == wanted,
            "The operation reports success but the target eventually settles at a different frame"
        );
    }

    #[test]
    #[ignore = "requires an interactive desktop; some cases need mixed DPI monitors"]
    fn process_identity_handles_long_executable_paths() {
        let _dpi = Dpi::new();
        let d = displays();
        let (handle, worker, _) = target(&d[0].1, 0);
        let path = std::env::current_exe().unwrap();
        let expected = path.file_name().unwrap().to_string_lossy();
        let id = identity(handle as HWND);
        let rule = crate::config::Identity {
            name: expected.into_owned(),
            ..Default::default()
        };
        unsafe {
            PostMessageW(handle as HWND, WM_CLOSE, 0, 0);
        }
        worker.join().unwrap();
        println!(
            "executable_path_length={} expected_name={} actual_name={:?} exclusion_matches={}",
            path.as_os_str().encode_wide().count(),
            rule.name,
            id.name,
            rule.matches(&id)
        );
        assert!(
            rule.matches(&id),
            "A long executable path must not bypass a process-name exclusion"
        );
    }

    #[test]
    #[ignore = "requires an interactive desktop; some cases need mixed DPI monitors"]
    fn invalid_preset_must_not_restore_a_maximized_window() {
        let _dpi = Dpi::new();
        let d = displays();
        let (handle, worker, _) = target(&d[0].1, 0);
        let hwnd = handle as HWND;
        unsafe {
            ShowWindowAsync(hwnd, SW_MAXIMIZE);
        }
        let end = Instant::now() + Duration::from_secs(2);
        while unsafe { IsZoomed(hwnd) } == 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_ne!(unsafe { IsZoomed(hwnd) }, 0);
        let mut cfg = crate::test_support::cfg();
        cfg.presets
            .insert("bad".into(), "0|0|999999999999sw|100sh".parse().unwrap());
        let request = Request {
            preset: Some("bad".into()),
            ..Default::default()
        };
        let result = position(hwnd, &request, &cfg, point(&d[0].1));
        let still_maximized = unsafe { IsZoomed(hwnd) } != 0;
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        worker.join().unwrap();
        println!("invalid preset result={result:?} still_maximized={still_maximized}");
        assert!(
            result.is_err() && still_maximized,
            "Reject invalid geometry before altering the target state"
        );
    }
}
