//! Settings colors are cached on the UI thread and refreshed by Windows theme events.
use std::cell::RefCell;
#[cfg(test)]
thread_local! { static TEST_DARK: std::cell::Cell<Option<bool>> = const {std::cell::Cell::new(None)}; }
fn system_dark() -> bool {
    #[cfg(test)]
    if let Some(dark) = TEST_DARK.with(std::cell::Cell::get) {
        return dark;
    }
    crate::overlay::dark()
}
#[cfg(test)]
pub fn test_dark(dark: Option<bool>) {
    TEST_DARK.with(|state| state.set(dark));
    refresh();
}
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        Controls::SetWindowTheme,
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetPropW, SPI_GETHIGHCONTRAST, SetPropW, SystemParametersInfoW,
        },
    },
};
use windows_sys::core::w;

struct Palette {
    dark: bool,
    contrast: bool,
    surface: HBRUSH,
    control: HBRUSH,
    edge: HBRUSH,
    notice: HBRUSH,
    text: u32,
    hint: u32,
    background: u32,
    notice_text: u32,
}
fn high_contrast() -> bool {
    // Forced light/dark tests must not follow the machine's high-contrast setting.
    #[cfg(test)]
    if TEST_DARK.with(std::cell::Cell::get).is_some() {
        return false;
    }
    unsafe {
        let mut info = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size_of::<HIGHCONTRASTW>() as u32,
            (&mut info as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && info.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}
impl Palette {
    fn new(dark: bool, contrast: bool) -> Self {
        // SAFETY: brushes have no external owners; Drop releases them on this thread.
        unsafe {
            if contrast {
                return Self {
                    dark,
                    contrast,
                    surface: CreateSolidBrush(GetSysColor(COLOR_WINDOW)),
                    control: CreateSolidBrush(GetSysColor(COLOR_WINDOW)),
                    edge: CreateSolidBrush(GetSysColor(COLOR_WINDOWFRAME)),
                    notice: CreateSolidBrush(GetSysColor(COLOR_HIGHLIGHT)),
                    text: GetSysColor(COLOR_WINDOWTEXT),
                    hint: GetSysColor(COLOR_GRAYTEXT),
                    background: GetSysColor(COLOR_WINDOW),
                    notice_text: GetSysColor(COLOR_HIGHLIGHTTEXT),
                };
            }
            Self {
                dark,
                contrast,
                surface: CreateSolidBrush(if dark { 0x202020 } else { 0xffffff }),
                control: CreateSolidBrush(if dark { 0x303030 } else { 0xf5f5f5 }),
                edge: CreateSolidBrush(if dark { 0x606060 } else { 0xaaaaaa }),
                notice: CreateSolidBrush(if dark { 0xf5f5f5 } else { 0x242424 }),
                text: if dark { 0xffffff } else { 0x242424 },
                hint: if dark {
                    crate::colors::TEXT_SECONDARY_DARK
                } else {
                    crate::colors::TEXT_SECONDARY_LIGHT
                },
                background: if dark { 0x202020 } else { 0xffffff },
                notice_text: if dark { 0x242424 } else { 0xffffff },
            }
        }
    }
}
impl Drop for Palette {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.surface);
            DeleteObject(self.control);
            DeleteObject(self.edge);
            DeleteObject(self.notice);
        }
    }
}
thread_local! { static PALETTE: RefCell<Palette> = RefCell::new(Palette::new(system_dark(), high_contrast())); }
pub fn refresh() {
    PALETTE.with_borrow_mut(|p| {
        let dark = system_dark();
        let contrast = high_contrast();
        if dark != p.dark || contrast != p.contrast {
            *p = Palette::new(dark, contrast);
        }
    });
}
pub fn dark() -> bool {
    PALETTE.with_borrow(|p| p.dark)
}
pub fn contrast() -> bool {
    PALETTE.with_borrow(|p| p.contrast)
}
pub fn text() -> u32 {
    PALETTE.with_borrow(|p| p.text)
}
pub fn hint() -> u32 {
    PALETTE.with_borrow(|p| p.hint)
}
pub fn background() -> u32 {
    PALETTE.with_borrow(|p| p.background)
}
pub fn surface() -> HBRUSH {
    PALETTE.with_borrow(|p| p.surface)
}
pub fn control() -> HBRUSH {
    PALETTE.with_borrow(|p| p.control)
}
pub fn edge() -> HBRUSH {
    PALETTE.with_borrow(|p| p.edge)
}
pub fn notice() -> HBRUSH {
    PALETTE.with_borrow(|p| p.notice)
}
pub fn notice_text() -> u32 {
    PALETTE.with_borrow(|p| p.notice_text)
}
pub fn apply(hwnd: HWND) {
    // SAFETY: Windows validates HWND, strings and the stack-owned attribute value.
    unsafe {
        let state = usize::from(dark()) + usize::from(contrast()) * 4 + 1;
        if GetPropW(hwnd, w!("SettingsTheme")) as usize == state {
            return;
        }
        // SetWindowTheme sends WM_THEMECHANGED synchronously. Publish before calling it.
        SetPropW(hwnd, w!("SettingsTheme"), state as _);
        if contrast() {
            SetWindowTheme(hwnd, windows_sys::core::w!(""), std::ptr::null());
        } else {
            SetWindowTheme(
                hwnd,
                if dark() {
                    windows_sys::core::w!("DarkMode_Explorer")
                } else {
                    windows_sys::core::w!("Explorer")
                },
                std::ptr::null(),
            );
        }
        // DWM dark mode applies only to top-level windows. Child calls fail.
        if GetAncestor(hwnd, GA_ROOT) == hwnd && !contrast() {
            let dark = i32::from(dark());
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast(),
                size_of::<i32>() as u32,
            );
        }
    }
}
pub fn color(dc: HDC, hint_text: bool, field: bool) -> isize {
    unsafe {
        SetTextColor(dc, if hint_text { hint() } else { text() });
        // Native edits redraw shifted glyph runs during Delete/Backspace without
        // erasing the entire control. Opaque text must erase the previous glyphs.
        SetBkMode(dc, if field { OPAQUE } else { TRANSPARENT } as i32);
        SetBkColor(
            dc,
            if contrast() || !field {
                background()
            } else if dark() {
                0x303030
            } else {
                0xf5f5f5
            },
        );
    }
    (if field { control() } else { surface() }) as isize
}
