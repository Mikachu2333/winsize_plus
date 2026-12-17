//! Owner drawing must not borrow the editor: Windows can request painting during layout.
use crate::{desktop::wide, fonts::Font};
use std::{cell::RefCell, collections::HashMap};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::*,
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
thread_local! {
    static FONTS: RefCell<FontCache> = RefCell::new(FontCache::default());
}
#[derive(Default)]
struct FontCache {
    entries: HashMap<(i32, String), (u64, Option<Font>)>,
    clock: u64,
}
impl FontCache {
    fn clear(&mut self) {
        self.entries.clear();
        self.clock = 0;
    }
    fn get_or_insert(&mut self, dpi: i32, family: String, label: &[u16]) -> Option<HFONT> {
        const LIMIT: usize = 256;
        let key = (dpi, family);
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if let Some((last_used, cached)) = self.entries.get_mut(&key) {
            *last_used = tick;
            return cached.as_ref().map(|font| font.0);
        }
        if self.entries.len() >= LIMIT {
            // Evict the oldest quarter instead of wiping active visible items.
            let mut ages: Vec<u64> = self.entries.values().map(|(used, _)| *used).collect();
            ages.sort_unstable();
            let cutoff = ages[ages.len() / 4];
            self.entries.retain(|_, (used, _)| *used > cutoff);
        }
        let created = Font::new_unmeasured(&key.1, 0, dpi)
            .ok()
            .filter(|font| font.supports_label(label));
        let handle = created.as_ref().map(|font| font.0);
        self.entries.insert(key, (tick, created));
        handle
    }
}
fn text(hwnd: HWND) -> Vec<u16> {
    unsafe {
        let mut text = vec![0; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let len = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
        text.truncate(len);
        text.push(0);
        text
    }
}
// Native themes can use system black for both the check label and edit cue.
// Leave the actual checkbox glyph, caret, keyboard behavior and accessibility native.
pub fn dark_caption(hwnd: HWND, print_dc: HDC, check: bool, zh: bool) {
    use super::theme;
    unsafe {
        let dc = if print_dc.is_null() { GetDC(hwnd) } else { print_dc };
        if dc.is_null() {
            return;
        }
        let saved = SaveDC(dc);
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        SelectObject(dc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as HFONT);
        SetBkMode(dc, TRANSPARENT as i32);
        let color = if check && IsWindowEnabled(hwnd) != 0 {
            theme::text()
        } else {
            theme::hint()
        };
        SetTextColor(dc, color);
        if check {
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            rect.left += (15 * dpi + 48) / 96;
            FillRect(dc, &rect, theme::surface());
            rect.left += (5 * dpi + 48) / 96;
            let label = text(hwnd);
            let flags = DT_WORDBREAK | DT_NOPREFIX;
            let mut size = rect;
            DrawTextW(dc, label.as_ptr(), -1, &mut size, flags | DT_CALCRECT);
            rect.top = ((rect.bottom - size.bottom) / 2).max(0);
            DrawTextW(dc, label.as_ptr(), -1, &mut rect, flags);
            if GetFocus() == hwnd {
                rect.right = (size.right + 2).min(rect.right);
                DrawFocusRect(dc, &rect);
            }
        } else {
            FillRect(dc, &rect, theme::control());
            let cue = if zh { w!("搜索设置…") } else { w!("Search settings…") };
            rect.left += 2;
            DrawTextW(dc, cue, -1, &mut rect, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        }
        RestoreDC(dc, saved);
        if print_dc.is_null() {
            ReleaseDC(hwnd, dc);
        }
    }
}

pub fn draw(root: HWND, draw: &DRAWITEMSTRUCT) {
    unsafe {
        let dc = draw.hDC;
        let dpi = GetDpiForWindow(root).max(96) as i32;
        let scale = |v| (v * dpi + 48) / 96;
        let mut rect = draw.rcItem;
        let font = SendMessageW(draw.hwndItem, WM_GETFONT, 0, 0) as HFONT;
        let old = SelectObject(dc, font);
        let saved = SaveDC(dc);
        SetBkMode(dc, TRANSPARENT as i32);
        if draw.CtlID == 703 {
            FillRect(dc, &rect, crate::settings::theme::control());
            FrameRect(
                dc,
                &rect,
                if GetFocus() == GetDlgItem(root, 700) {
                    GetSysColorBrush(COLOR_HIGHLIGHT)
                } else {
                    crate::settings::theme::edge()
                },
            );
        } else if draw.CtlID == 600 {
            // Owner drawing can run while the window's resize region is changing.
            // Clip this paint to its current bounds as well as the window region.
            let diameter = scale(10)
                .min(rect.right - rect.left)
                .min(rect.bottom - rect.top)
                .max(1);
            // ExtSelectClipRgn takes device coordinates. WM_PRINT offsets the DC, so a
            // region built from rcItem would clip the status bar away entirely.
            let mut device = [
                POINT { x: 0, y: 0 },
                POINT {
                    x: rect.left,
                    y: rect.top,
                },
                POINT {
                    x: rect.right + 1,
                    y: rect.bottom + 1,
                },
                POINT { x: diameter, y: 0 },
            ];
            if LPtoDP(dc, device.as_mut_ptr(), 4) != 0 {
                let radius = device[3].x.abs_diff(device[0].x) as i32;
                let region = CreateRoundRectRgn(
                    device[1].x,
                    device[1].y,
                    device[2].x,
                    device[2].y,
                    radius.max(1),
                    radius.max(1),
                );
                if !region.is_null() {
                    ExtSelectClipRgn(dc, region, RGN_AND);
                    DeleteObject(region);
                }
            }
            FillRect(dc, &rect, crate::settings::theme::notice());
            SetTextColor(dc, crate::settings::theme::notice_text());
            rect.left += scale(6);
            rect.right -= scale(6);
            rect.top += scale(4);
            if !GetPropW(draw.hwndItem, w!("StatusError")).is_null() {
                let icon = LoadIconW(std::ptr::null_mut(), IDI_WARNING);
                if !icon.is_null() {
                    let side = scale(16).min(rect.bottom - rect.top);
                    DrawIconEx(
                        dc,
                        rect.left,
                        rect.top,
                        icon,
                        side,
                        side,
                        0,
                        std::ptr::null_mut(),
                        DI_NORMAL,
                    );
                    rect.left += scale(20);
                }
            }
            let label = text(draw.hwndItem);
            DrawTextW(
                dc,
                label.as_ptr(),
                (label.len() - 1) as i32,
                &mut rect,
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
            );
        } else if !GetPropW(draw.hwndItem, w!("Separator")).is_null() {
            FillRect(dc, &rect, crate::settings::theme::edge());
        } else if matches!(draw.CtlType, ODT_COMBOBOX | ODT_LISTBOX) {
            let selected = draw.itemState & ODS_SELECTED != 0;
            let contrast = crate::settings::theme::contrast();
            if selected || contrast {
                FillRect(
                    dc,
                    &rect,
                    GetSysColorBrush(if selected {
                        COLOR_HIGHLIGHT
                    } else {
                        COLOR_WINDOW
                    }),
                );
                SetTextColor(
                    dc,
                    GetSysColor(if selected {
                        COLOR_HIGHLIGHTTEXT
                    } else {
                        COLOR_WINDOWTEXT
                    }),
                );
            } else {
                FillRect(dc, &rect, crate::settings::theme::control());
                SetTextColor(dc, crate::settings::theme::text());
            }
            if draw.itemState & ODS_DISABLED != 0 || IsWindowEnabled(draw.hwndItem) == 0 {
                SetTextColor(dc, crate::settings::theme::hint());
            }
            if draw.itemID != u32::MAX {
                let (get_length, get_text) = if draw.CtlType == ODT_LISTBOX {
                    (LB_GETTEXTLEN, LB_GETTEXT)
                } else {
                    (CB_GETLBTEXTLEN, CB_GETLBTEXT)
                };
                let length = SendMessageW(draw.hwndItem, get_length, draw.itemID as usize, 0);
                if length >= 0 {
                    let mut label = vec![0u16; length as usize + 1];
                    let actual = SendMessageW(
                        draw.hwndItem,
                        get_text,
                        draw.itemID as usize,
                        label.as_mut_ptr() as isize,
                    );
                    if actual >= 0 {
                        let actual = (actual as usize).min(length as usize);
                        if !GetPropW(draw.hwndItem, w!("FontPicker")).is_null() {
                            let family = if draw.CtlType == ODT_COMBOBOX
                                && SendMessageW(
                                    draw.hwndItem,
                                    CB_GETITEMDATA,
                                    draw.itemID as usize,
                                    0,
                                ) == 0
                            {
                                "SystemFont".into()
                            } else {
                                String::from_utf16_lossy(&label[..actual])
                            };
                            let placeholder =
                                family == "No matches" || family == "无匹配结果";
                            if !placeholder {
                                FONTS.with_borrow_mut(|fonts| {
                                    if let Some(preview_font) =
                                        fonts.get_or_insert(dpi, family, &label[..actual])
                                    {
                                        SelectObject(dc, preview_font);
                                    }
                                });
                            }
                        }
                        rect.left += scale(6);
                        rect.right -= scale(4);
                        DrawTextW(
                            dc,
                            label.as_ptr(),
                            actual as i32,
                            &mut rect,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                        );
                    }
                }
            }
        } else if (100..100 + crate::settings::schema::TABS.len() as u32).contains(&draw.CtlID) {
            let selected = GetPropW(draw.hwndItem, w!("SelectedTab")) as usize != 0;
            FillRect(dc, &rect, crate::settings::theme::surface());
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
            let tab_color = if selected {
                GetSysColor(COLOR_HIGHLIGHT)
            } else if crate::settings::theme::contrast() {
                GetSysColor(COLOR_BTNFACE)
            } else if crate::settings::theme::dark() {
                0x303030
            } else {
                0xf5f5f5
            };
            SetDCBrushColor(dc, tab_color);
            RoundRect(
                dc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                scale(12),
                scale(12),
            );
            SetTextColor(
                dc,
                if selected {
                    GetSysColor(COLOR_HIGHLIGHTTEXT)
                } else if crate::settings::theme::contrast() {
                    GetSysColor(COLOR_BTNTEXT)
                } else {
                    crate::settings::theme::text()
                },
            );
            let label = text(draw.hwndItem);
            rect.left += scale(16);
            rect.right -= scale(16);
            let mut measured = rect;
            DrawTextW(
                dc,
                label.as_ptr(),
                (label.len() - 1) as i32,
                &mut measured,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            rect.top += ((rect.bottom - rect.top - (measured.bottom - measured.top)) / 2).max(0);
            DrawTextW(
                dc,
                label.as_ptr(),
                (label.len() - 1) as i32,
                &mut rect,
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
            );
        } else {
            let id = draw.CtlID as i32;
            let parent = GetParent(draw.hwndItem);
            let channel = |slot| {
                String::from_utf16_lossy(&text(GetDlgItem(parent, id + slot)))
                    .trim_end_matches('\0')
                    .parse::<u32>()
                    .unwrap_or(255)
                    .min(255)
            };
            let has_alpha = !GetDlgItem(parent, id + 6).is_null();
            let channels = [
                channel(3),
                channel(4),
                channel(5),
                if has_alpha { channel(6) } else { 255 },
            ];
            let foreground = channels[0] | (channels[1] << 8) | (channels[2] << 16);
            let tile = scale(10).max(1);
            for y in (rect.top..rect.bottom).step_by(tile as usize) {
                for x in (rect.left..rect.right).step_by(tile as usize) {
                    let base = if (x / tile + y / tile) % 2 == 0 {
                        crate::colors::CHECKER_LIGHT
                    } else {
                        crate::colors::CHECKER_SHADE
                    };
                    SetDCBrushColor(
                        dc,
                        crate::colors::composite(foreground, base, channels[3] as u8),
                    );
                    FillRect(
                        dc,
                        &RECT {
                            left: x,
                            top: y,
                            right: (x + tile).min(rect.right),
                            bottom: (y + tile).min(rect.bottom),
                        },
                        GetStockObject(DC_BRUSH),
                    );
                }
            }
            let mut label = format!("#{:02X}{:02X}{:02X}", channels[0], channels[1], channels[2]);
            if has_alpha {
                label.push_str(&format!("   A: {}", channels[3]));
            }
            let label = wide(label);
            SetTextColor(
                dc,
                crate::colors::swatch_text(foreground, channels[3] as u8),
            );
            DrawTextW(
                dc,
                label.as_ptr(),
                (label.len() - 1) as i32,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            FrameRect(dc, &draw.rcItem, crate::settings::theme::edge());
        }
        RestoreDC(dc, saved);
        SelectObject(dc, old);
    }
}
pub fn reset_fonts() {
    FONTS.with_borrow_mut(FontCache::clear);
}
#[cfg(test)]
fn label_font(family: &str, label: &[u16], dpi: i32) -> Result<Font, String> {
    let font = Font::new_unmeasured(family, 0, dpi)?;
    if font.supports_label(label) {
        Ok(font)
    } else {
        Font::new_unmeasured("SystemFont", 0, dpi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_and_emoji_font_names_remain_readable() {
        let names = crate::fonts::families();
        for family in ["Wingdings", "Noto Color Emoji", "Noto Emoji"] {
            if !names.iter().any(|name| name == family) {
                continue;
            }
            let label: Vec<u16> = family.encode_utf16().collect();
            assert!(
                label_font(family, &label, 96)
                    .unwrap()
                    .supports_label(&label),
                "Unreadable font name: {family}"
            );
        }
    }
}
