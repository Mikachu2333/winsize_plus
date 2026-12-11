use crate::desktop::{err, wide};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
        UI::{Controls::*, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::w,
};

pub struct HoverTip {
    hwnd: HWND,
    owner: HWND,
    text: Vec<u16>,
    pending: Option<(String, POINT, Instant)>,
    shown: bool,
}
impl HoverTip {
    pub fn new(owner: HWND) -> Result<Self, String> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("tooltips_class32"),
                null(),
                WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
                0,
                0,
                0,
                0,
                owner,
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return Err(err());
            }
            let mut result = Self {
                hwnd,
                owner,
                text: vec![0],
                pending: None,
                shown: false,
            };
            let info = result.info();
            SendMessageW(
                hwnd,
                TTM_ADDTOOLW,
                0,
                (&info as *const TTTOOLINFOW) as isize,
            );
            SendMessageW(hwnd, TTM_SETMAXTIPWIDTH, 0, Self::px(owner, 320) as isize);
            Ok(result)
        }
    }
    fn info(&mut self) -> TTTOOLINFOW {
        TTTOOLINFOW {
            cbSize: size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_TRACK | TTF_ABSOLUTE,
            hwnd: self.owner,
            uId: 1,
            lpszText: self.text.as_mut_ptr(),
            ..Default::default()
        }
    }
    pub fn hover(&mut self, text: Option<String>, point: POINT) {
        let Some(text) = text else {
            self.hide();
            return;
        };
        if let Some((old, old_point, _)) = &self.pending
            && old == &text
        {
            let moved = old_point.x != point.x || old_point.y != point.y;
            if let Some(pending) = &mut self.pending {
                pending.1 = point;
            }
            if self.shown && moved {
                self.place(point);
            }
            return;
        }
        self.hide();
        self.pending = Some((text, point, Instant::now() + Duration::from_millis(400)));
    }
    pub fn tick(&mut self) {
        if self.shown {
            return;
        }
        let Some((text, point, when)) = &self.pending else {
            return;
        };
        if Instant::now() < *when {
            return;
        }
        let point = *point;
        self.text = wide(text);
        let info = self.info();
        unsafe {
            SendMessageW(self.hwnd, TTM_SETMAXTIPWIDTH, 0, Self::px(self.owner, 320) as isize);
            SendMessageW(
                self.hwnd,
                TTM_UPDATETIPTEXTW,
                0,
                (&info as *const TTTOOLINFOW) as isize,
            );
            self.place(point);
            SendMessageW(
                self.hwnd,
                TTM_TRACKACTIVATE,
                1,
                (&info as *const TTTOOLINFOW) as isize,
            );
            // Re-clamp now that Windows has laid out the tooltip's real width and height.
            self.place(point);
        }
        self.shown = true;
    }
    fn px(hwnd: HWND, value: i32) -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
        (value * dpi + 48) / 96
    }
    fn place(&self, point: POINT) {
        unsafe {
            let dx = Self::px(self.owner, 16);
            let dy = Self::px(self.owner, 24);
            let mut x = point.x.saturating_add(dx);
            let mut y = point.y.saturating_add(dy);
            let mut tip_rect = RECT::default();
            let (tip_w, tip_h) = if GetWindowRect(self.hwnd, &mut tip_rect) != 0
                && tip_rect.right > tip_rect.left
                && tip_rect.bottom > tip_rect.top
            {
                (tip_rect.right - tip_rect.left, tip_rect.bottom - tip_rect.top)
            } else {
                (Self::px(self.owner, 24), Self::px(self.owner, 24))
            };
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(
                MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) != 0
            {
                if y.saturating_add(tip_h) > monitor.rcWork.bottom {
                    y = point.y.saturating_sub(tip_h).saturating_sub(Self::px(self.owner, 8));
                }
                x = x.clamp(
                    monitor.rcWork.left,
                    monitor
                        .rcWork
                        .right
                        .saturating_sub(tip_w)
                        .max(monitor.rcWork.left),
                );
                y = y.clamp(
                    monitor.rcWork.top,
                    monitor
                        .rcWork
                        .bottom
                        .saturating_sub(tip_h)
                        .max(monitor.rcWork.top),
                );
            }
            let position = (x as i16 as u16 as u32) | ((y as i16 as u16 as u32) << 16);
            SendMessageW(self.hwnd, TTM_TRACKPOSITION, 0, position as isize);
        }
    }
    pub fn hide(&mut self) {
        if self.shown {
            let info = self.info();
            unsafe {
                SendMessageW(
                    self.hwnd,
                    TTM_TRACKACTIVATE,
                    0,
                    (&info as *const TTTOOLINFOW) as isize,
                );
            }
        }
        self.shown = false;
        self.pending = None;
    }
}
impl Drop for HoverTip {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
        }
    }
}
