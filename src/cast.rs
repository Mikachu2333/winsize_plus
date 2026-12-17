//! Transient, click-through input annotations. No input is written to disk.
use crate::{
    config::{CastStyle, Config},
    desktop::{self, Display},
    label_text,
    layout::Rect,
    overlay::{Label, Panel},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, UI::Input::KeyboardAndMouse::*};

pub const CTRL: u32 = 1;
pub const ALT: u32 = 2;
pub const SHIFT: u32 = 4;
pub const WIN: u32 = 8;
// All input annotations, including settings samples, use the same fade duration.
pub const FADE_OUT: Duration = Duration::from_millis(400);

fn modifiers(text: &str, flags: u32) -> String {
    let mut parts = Vec::new();
    for (flag, name) in [(CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift"), (WIN, "Win")] {
        if flags & flag != 0 {
            parts.push(name);
        }
    }
    parts.push(text);
    parts.join(" + ")
}

pub fn key_caption(key: u32, detail: u32) -> Option<String> {
    if matches!(key, 0x10..=0x12 | 0x5b..=0x5c | 0xa0..=0xa5) {
        return None;
    }
    let special = match key {
        8 => Some("Backspace"),
        9 => Some("Tab"),
        13 => Some("Enter"),
        27 => Some("Esc"),
        32 => Some("Space"),
        33 => Some("PageUp"),
        34 => Some("PageDown"),
        35 => Some("End"),
        36 => Some("Home"),
        37 => Some("←"),
        38 => Some("↑"),
        39 => Some("→"),
        40 => Some("↓"),
        44 => Some("PrintScreen"),
        45 => Some("Insert"),
        46 => Some("Delete"),
        _ => None,
    };
    let name = if let Some(name) = special {
        name.into()
    } else if (0x70..=0x87).contains(&key) {
        format!("F{}", key - 0x6f)
    } else {
        let scan = (detail >> 8) & 255;
        let scan = if scan == 0 {
            unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_VSC) }
        } else {
            scan
        };
        let mut name = [0u16; 128];
        // SAFETY: GetKeyNameTextW writes only into this stack buffer. Scan-code names
        // do not compose IME text or change the target application's keyboard state.
        let len = unsafe {
            GetKeyNameTextW(
                ((scan << 16) | ((detail & (1 << 16)) << 8)) as i32,
                name.as_mut_ptr(),
                name.len() as i32,
            )
        };
        if len > 0 {
            String::from_utf16_lossy(&name[..len as usize])
        } else if (0x30..=0x5a).contains(&key) {
            char::from_u32(key)?.to_string()
        } else {
            format!("VK:{key:02X}")
        }
    };
    Some(modifiers(&name, detail & 15))
}

fn opacity(age: Duration, style: &CastStyle) -> u8 {
    let age = age.as_millis();
    let linger = u128::from(style.duration);
    let fade = FADE_OUT.as_millis();
    if age <= linger {
        style.opacity
    } else if age >= linger + fade {
        0
    } else {
        (u128::from(style.opacity) * (linger + fade - age) / fade) as u8
    }
}

struct BadgeSlot {
    background: Panel,
    label: Label,
    rounded: std::cell::Cell<Option<(i32, i32, i32)>>,
}
impl BadgeSlot {
    fn new() -> Result<Self, String> {
        Ok(Self {
            background: Panel::new()?,
            label: Label::new()?,
            rounded: std::cell::Cell::new(None),
        })
    }
}
struct Badge {
    background: Panel,
    label: Label,
    rounded: std::cell::Cell<Option<(i32, i32, i32)>>,
    image: std::rc::Rc<label_text::Image>,
    padding: i32,
    /// Position, opacity and color last sent to the windows. A badge is static for its
    /// whole linger period, so identical frames are not redrawn.
    drawn: std::cell::Cell<Option<(i32, i32, u8, u32)>>,
}
impl Badge {
    fn from_slot(
        slot: BadgeSlot,
        text: &str,
        display: &Display,
        style: &CastStyle,
    ) -> Result<Self, String> {
        let padding = (8 * display.dpi / 96).max(1);
        let width = (display.work.width - 4 * padding).clamp(1, 600 * display.dpi / 96);
        Ok(Self {
            background: slot.background,
            label: slot.label,
            rounded: slot.rounded,
            image: label_text::annotation(text, width, display.dpi, style)?,
            padding,
            drawn: std::cell::Cell::new(None),
        })
    }
    fn update(&mut self, text: &str, display: &Display, style: &CastStyle) -> Result<(), String> {
        let padding = (8 * display.dpi / 96).max(1);
        let width = (display.work.width - 4 * padding).clamp(1, 600 * display.dpi / 96);
        self.image = label_text::annotation(text, width, display.dpi, style)?;
        self.padding = padding;
        self.drawn.set(None);
        Ok(())
    }
    fn into_slot(self) -> BadgeSlot {
        self.background.hide();
        self.label.hide();
        BadgeSlot {
            background: self.background,
            label: self.label,
            rounded: self.rounded,
        }
    }
    fn height(&self) -> i32 {
        self.image.height + 2 * self.padding
    }
    fn hide(&self) {
        self.background.hide();
        self.label.hide();
        self.drawn.set(None);
    }
    fn draw(
        &self,
        x: i32,
        y: i32,
        display: &Display,
        style: &CastStyle,
        alpha: u8,
    ) -> Result<(), String> {
        let width = self.image.width + 2 * self.padding;
        let height = self.height();
        let area = display.work;
        let x = x.clamp(area.x, (area.x + area.width - width).max(area.x));
        let y = y.clamp(area.y, (area.y + area.height - height).max(area.y));
        let state = (x, y, alpha, style.background);
        let uploaded = self.drawn.get().is_some();
        if self.drawn.get() == Some(state) {
            return Ok(());
        }
        let shape = (width, height, self.padding * 2);
        if self.rounded.get() != Some(shape) {
            self.background.round(width, height, self.padding * 2)?;
            self.rounded.set(Some(shape));
        }
        self.background.style(style.background, alpha);
        self.background.show(Rect {
            x,
            y,
            width,
            height,
        });
        if uploaded {
            self.label
                .reposition(x + self.padding, y + self.padding, alpha)?;
        } else {
            self.label
                .image(&self.image, x + self.padding, y + self.padding, alpha)?;
        }
        self.drawn.set(Some(state));
        Ok(())
    }
}

struct Entry {
    text: String,
    count: u32,
    started: Instant,
    badge: Badge,
}
pub struct Visuals {
    keys: VecDeque<Entry>,
    pool: Vec<BadgeSlot>,
    mouse: crate::mouse_cast::MouseVisuals,
    preview_step: usize,
    display: Option<Display>,
    next: Option<Instant>,
    epoch: u64,
}
impl Visuals {
    pub fn new() -> Self {
        Self {
            keys: VecDeque::new(),
            pool: Vec::new(),
            mouse: crate::mouse_cast::MouseVisuals::new(),
            preview_step: 0,
            display: None,
            next: None,
            epoch: desktop::display_epoch(),
        }
    }
    fn recycle(&mut self, entry: Entry, limit: usize) {
        let slot = entry.badge.into_slot();
        if self.pool.len() < limit {
            self.pool.push(slot);
        }
    }
    fn recycle_all(&mut self, limit: usize) {
        while let Some(entry) = self.keys.pop_front() {
            self.recycle(entry, limit);
        }
    }
    pub fn clear(&mut self) {
        self.keys.clear();
        self.pool.clear();
        self.mouse.clear();
        self.display = None;
        self.next = None;
    }
    pub fn clear_keys(&mut self) {
        self.keys.clear();
        self.pool.clear();
        self.next = None;
    }
    pub fn clear_mouse(&mut self) {
        self.mouse.clear();
    }
    #[cfg(test)]
    pub(crate) fn mouse_active(&self) -> bool {
        self.mouse.active()
    }
    pub fn deadline(&self) -> Option<Instant> {
        [self.next, self.mouse.deadline()]
            .into_iter()
            .flatten()
            .min()
    }
    pub fn prepare_mouse(&mut self, point: POINT, cfg: &Config) -> Result<(), String> {
        self.mouse.prepare(point, &cfg.mousecast)
    }
    pub fn follow_mouse(&mut self, point: POINT, cfg: &Config) -> Result<(), String> {
        self.mouse.follow(point, &cfg.mousecast)
    }
    pub fn key(&mut self, text: String, point: POINT, cfg: &Config) -> Result<(), String> {
        let now = Instant::now();
        let display = desktop::screen(point, 0)?;
        let pool_limit = cfg.keycast.history.max(1);
        if self
            .display
            .as_ref()
            .is_some_and(|d| d.number != display.number || d.dpi != display.dpi)
        {
            self.recycle_all(pool_limit);
        }
        self.display = Some(display.clone());
        if let Some(last) = self.keys.back_mut()
            && last.text == text
            && opacity(now.saturating_duration_since(last.started), &cfg.keycast) > 0
        {
            let count = last.count.saturating_add(1);
            let caption = format!("{text} ×{count}");
            last.badge.update(&caption, &display, &cfg.keycast)?;
            last.count = count;
            last.started = now;
            return self.tick(cfg);
        }
        let slot = if self.keys.len() >= cfg.keycast.history
            && let Some(oldest) = self.keys.pop_front()
        {
            oldest.badge.into_slot()
        } else if let Some(slot) = self.pool.pop() {
            slot
        } else {
            BadgeSlot::new()?
        };
        let badge = Badge::from_slot(slot, &text, &display, &cfg.keycast)?;
        self.keys.push_back(Entry {
            text,
            count: 1,
            started: now,
            badge,
        });
        while self.keys.len() > cfg.keycast.history {
            if let Some(oldest) = self.keys.pop_front() {
                self.recycle(oldest, pool_limit);
            }
        }
        self.tick(cfg)
    }
    pub fn mouse(
        &mut self,
        button: u32,
        flags: u32,
        point: POINT,
        cfg: &Config,
    ) -> Result<(), String> {
        let result = self.mouse.event(button, flags, point, &cfg.mousecast);
        if result.is_err() {
            self.mouse.clear();
        }
        result
    }
    pub fn tick(&mut self, cfg: &Config) -> Result<(), String> {
        let result = self.draw(cfg);
        if result.is_err() {
            self.clear();
        }
        result
    }
    fn draw(&mut self, cfg: &Config) -> Result<(), String> {
        if self.epoch != desktop::display_epoch() {
            // New input selects the new display topology; stale animation coordinates
            // must never keep invisible windows or timers alive on a removed monitor.
            self.epoch = desktop::display_epoch();
            if let Some(d) = &self.display {
                let current = desktop::screen(
                    POINT {
                        x: d.work.x,
                        y: d.work.y,
                    },
                    d.number,
                );
                if !current
                    .as_ref()
                    .is_ok_and(|new| new.work == d.work && new.dpi == d.dpi)
                {
                    self.recycle_all(cfg.keycast.history.max(1));
                }
            }
        }
        let now = Instant::now();
        let pool_limit = cfg.keycast.history.max(1);
        let mut kept = VecDeque::with_capacity(self.keys.len());
        while let Some(entry) = self.keys.pop_front() {
            if opacity(now.saturating_duration_since(entry.started), &cfg.keycast) > 0 {
                kept.push_back(entry);
            } else {
                self.recycle(entry, pool_limit);
            }
        }
        self.keys = kept;
        if let Some(display) = &self.display {
            let margin = 16 * display.dpi / 96;
            let bottom = cfg.keycast.position.starts_with("bottom");
            let right = cfg.keycast.position.ends_with("right");
            let area = display.work;
            let mut edge = if bottom {
                area.y + area.height - margin
            } else {
                area.y + margin
            };
            for entry in self.keys.iter().rev() {
                let h = entry.badge.height();
                if bottom {
                    edge -= h;
                }
                if edge < area.y || edge + h > area.y + area.height {
                    entry.badge.hide();
                    continue;
                }
                let x = if right {
                    area.x + area.width - margin - entry.badge.image.width - 2 * entry.badge.padding
                } else {
                    area.x + margin
                };
                entry.badge.draw(
                    x,
                    edge,
                    display,
                    &cfg.keycast,
                    opacity(now.saturating_duration_since(entry.started), &cfg.keycast),
                )?;
                edge += if bottom { -margin / 2 } else { h + margin / 2 };
            }
        }
        self.mouse.tick(&cfg.mousecast)?;
        // Nothing moves or fades until the oldest badge finishes lingering; animate
        // frame by frame only from then on.
        let linger = Duration::from_millis(cfg.keycast.duration.into());
        self.next = self
            .keys
            .iter()
            .map(|entry| entry.started + linger)
            .min()
            .map(|fade| fade.max(now + Duration::from_millis(16)));
        Ok(())
    }
    pub fn preview(&mut self, mouse: bool, point: POINT, cfg: &Config) -> Result<(), String> {
        self.clear();
        if mouse {
            let step = self.preview_step;
            self.preview_step = self.preview_step.wrapping_add(1);
            self.mouse.preview(step, point, &cfg.mousecast)
        } else {
            self.key("Ctrl + Shift + K".into(), point, cfg)
        }
    }
    pub fn preview_interval(mouse: bool, cfg: &Config) -> Duration {
        if mouse {
            crate::mouse_cast::PREVIEW_INTERVAL
        } else {
            Duration::from_millis(cfg.keycast.duration.into())
                + FADE_OUT
                + Duration::from_millis(300)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    #[test]
    fn combinations_keep_modifiers_and_special_keys() {
        assert_eq!(
            key_caption(13, CTRL | SHIFT).as_deref(),
            Some("Ctrl + Shift + Enter")
        );
        assert_eq!(key_caption(0x7b, ALT).as_deref(), Some("Alt + F12"));
        assert_eq!(key_caption(0xa2, CTRL), None);
    }
    #[test]
    fn fade_has_exact_linger_and_expiry_boundaries() {
        let cfg = crate::test_support::cfg();
        let style = &cfg.keycast;
        assert_eq!(
            opacity(Duration::from_millis(style.duration.into()), style),
            style.opacity
        );
        assert_eq!(
            opacity(
                Duration::from_millis(style.duration.into()) + FADE_OUT,
                style
            ),
            0
        );
        assert!(
            opacity(
                Duration::from_millis(style.duration.into()) + FADE_OUT / 2,
                style
            ) < style.opacity
        );
    }
    #[test]
    #[ignore = "opens temporary annotation windows on each available monitor"]
    fn annotations_bound_history_expire_and_preserve_focus() {
        let _dpi = crate::test_support::Dpi::new();
        let _overlay = crate::overlay::Overlay::new().unwrap();
        let cfg = crate::test_support::cfg();
        let foreground = unsafe { GetForegroundWindow() };
        let mut visuals = Visuals::new();
        for (_, display) in crate::test_support::displays() {
            let p = crate::test_support::point(&display);
            visuals.preview(false, p, &cfg).unwrap();
            visuals.key("Ctrl + Shift + K".into(), p, &cfg).unwrap();
            assert_eq!(visuals.keys.len(), 1);
            assert_eq!(visuals.keys[0].count, 2);
            for n in 0..12 {
                visuals.key(format!("F{n}"), p, &cfg).unwrap();
            }
            assert_eq!(visuals.keys.len(), cfg.keycast.history);
            for entry in &visuals.keys {
                let rect = desktop::bounds(entry.badge.background.0).unwrap().0;
                assert!(
                    rect.x >= display.work.x
                        && rect.x + rect.width <= display.work.x + display.work.width
                );
                assert!(
                    rect.y >= display.work.y
                        && rect.y + rect.height <= display.work.y + display.work.height
                );
            }
            for n in 0..10 {
                visuals
                    .mouse(if n % 2 == 0 { 1 } else { 8 }, CTRL, p, &cfg)
                    .unwrap();
            }
            assert!(visuals.mouse.active());
            assert_eq!(unsafe { GetForegroundWindow() }, foreground);
            for entry in &mut visuals.keys {
                entry.started = Instant::now() - Duration::from_secs(20);
            }
            visuals.clear_mouse();
            visuals.tick(&cfg).unwrap();
            assert!(visuals.keys.is_empty() && !visuals.mouse.active());
            assert!(visuals.deadline().is_none());
        }
    }
}
