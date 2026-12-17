use crate::{cli::Switch, layout::Layout};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};
use unicode_width::UnicodeWidthStr;
use windows_sys::Win32::{
    Foundation::*, Globalization::GetUserDefaultUILanguage, System::Threading::*,
};

fn system_zh() -> bool {
    (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 4
}
pub fn help() -> &'static str {
    include_str!("default.toml")
}
pub fn path() -> Result<PathBuf, String> {
    Ok(std::env::current_exe()
        .map_err(|err| err.to_string())?
        .with_file_name("winsizep_config.toml"))
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub class: String,
    pub title: String,
}
impl Identity {
    pub fn matches(&self, window: &Self) -> bool {
        self.matches_fields(&window.name, &window.class, &window.title)
    }
    /// Every nonempty rule field must equal the window's field.
    pub fn matches_fields(&self, name: &str, class: &str, title: &str) -> bool {
        (self.name.is_empty() || self.name.eq_ignore_ascii_case(name))
            && (self.class.is_empty() || self.class == class)
            && (self.title.is_empty() || self.title == title)
    }
    /// Like `matches_fields`, but a rule that names a process also matches a window
    /// whose process name could not be read, so unreadable targets never bypass it.
    pub fn matches_or_unknown(&self, name: &str, class: &str, title: &str) -> bool {
        self.matches_fields(name, class, title) || (!self.name.is_empty() && name.is_empty())
    }
}
#[derive(Clone, Copy, PartialEq)]
pub struct Line {
    pub width: i32,
    pub gap: i32,
    pub color: u32,
    pub opacity: u8,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CastStyle {
    pub enabled: bool,
    pub duration: u32,
    pub font: String,
    pub font_size: i32,
    pub foreground: u32,
    pub background: u32,
    pub opacity: u8,
    pub history: usize,
    pub position: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct MouseStyle {
    pub enabled: bool,
    pub swap_side_buttons: bool,
    pub radius: i32,
    pub opacity: u8,
    pub color: u32,
    pub dark: bool,
}
#[derive(Clone, PartialEq)]
pub struct Config {
    pub topmost_marker: TopmostStyle,
    pub mousecast: MouseStyle,
    pub keycast: CastStyle,
    pub zh: bool,
    pub alt: String,
    pub mouse_enabled: bool,
    pub linked_resize: bool,
    pub double_ms: u32,
    pub alt_hold_ms: u32,
    pub elevate: bool,
    pub autostart: bool,
    pub preview_mode: String,
    pub target_marker: bool,
    pub duration: u32,
    pub theme: String,
    pub colors: [u32; 4],
    pub font: String,
    pub font_size: i32,
    pub time_format: String,
    pub outline: Line,
    pub outline_dark: u32,
    pub highlight_opacity: u8,
    pub move_button: Option<u32>,
    pub resize_button: Option<u32>,
    pub center_button: Option<u32>,
    pub add_button: Option<u32>,
    pub apply_button: Option<u32>,
    pub warnings: Vec<String>,
    pub preset_names: HashMap<String, String>,
    pub lines: [Line; 2],
    pub crosshair_unified: bool,
    pub fps: f64,
    pub presets: HashMap<String, Layout>,
    pub keys: HashMap<u32, String>,
    pub commands: HashMap<String, String>,
    pub exclusions: Vec<Identity>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TopmostStyle {
    pub enabled: bool,
    pub size: i32,
    pub position: String,
}
pub fn vk(text: &str) -> Option<u32> {
    let text = text.trim().to_ascii_lowercase();
    if text.len() == 1 && text.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(text.as_bytes()[0].to_ascii_uppercase() as u32);
    }
    if let Some(number) = text
        .strip_prefix("numpad")
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| *n <= 9)
    {
        return Some(0x60 + number);
    }
    if let Some(number) = text
        .strip_prefix('f')
        .and_then(|number| number.parse::<u32>().ok())
        .filter(|number| (1..=24).contains(number))
    {
        return Some(0x6f + number);
    }
    if let Some(number) = text.strip_prefix("vk:") {
        return u32::from_str_radix(number, 16)
            .ok()
            .filter(|number| ((7..255).contains(number) || *number == 3) && *number != 27);
    }
    Some(match text.as_str() {
        "grave" | "`" | "~" | "～" => 0xc0,
        "minus" | "-" | "－" | "—" => 0xbd,
        "equal" | "=" | "＝" => 0xbb,
        "backslash" | "\\" | "、" | "＼" => 0xdc,
        "leftbracket" | "[" | "【" => 0xdb,
        "rightbracket" | "]" | "】" => 0xdd,
        "quote" | "'" => 0xde,
        "space" => 0x20,
        "tab" => 9,
        "semicolon" | ";" | "；" | "：" => 0xba,
        "comma" | "," | "，" | "《" => 0xbc,
        "period" | "." | "。" | "》" => 0xbe,
        "slash" | "/" | "？" => 0xbf,
        "insert" => 0x2d,
        _ => return None,
    })
}

pub(crate) fn reserved_key(key: u32) -> bool {
    matches!(key,
        // System Alt shortcuts, modifiers, and the tip's navigation/cancel keys.
        0x09 | 0x0d | 0x10..=0x12 | 0x1b | 0x20..=0x28 | 0x2c
        | 0x5b..=0x5c | 0x73 | 0xa0..=0xa5
        // Mouse/gamepad input, undefined/reserved codes, and synthetic IME/Unicode input.
        | 0x00..=0x07 | 0x0a..=0x0b | 0x0e..=0x0f | 0x3a..=0x40
        | 0x5e | 0x88..=0x8f | 0x97..=0x9f | 0xb8..=0xb9
        | 0xc1..=0xda | 0xe0 | 0xe5..=0xe8 | 0xfc | 0xff..=u32::MAX
    )
}

fn merge(table: &mut Table, defaults: &Table, named: bool) -> bool {
    if named {
        return false; // User-defined maps may intentionally be empty or omit defaults.
    }
    let mut changed = false;
    for (key, item) in defaults {
        // Exclusions are user-managed lists. Defaults belong in newly created
        // files; restoring a deleted list would prevent users from allowing windows.
        if item.is_array_of_tables() {
            continue;
        }
        if let Some(existing) = table.get_mut(key) {
            if let (Some(child), Some(default)) = (existing.as_table_mut(), item.as_table()) {
                changed |= merge(
                    child,
                    default,
                    matches!(key, "presets" | "keys" | "commands"),
                )
            }
        } else {
            table.insert(key, item.clone());
            changed = true
        }
    }
    changed
}

pub const ACTIONS: &[&str] = &[
    "top",
    "ignore",
    "help",
    "version",
    "command",
    "restart",
    "quit",
    "time",
    "monitor",
    "guide",
    "horizontal",
    "vertical",
    "cross",
    "reload",
    "settings",
    "borders",
    "mousecast",
    "keycast",
    "centerwindow",
    "fullscreen",
    "opacity",
];
pub const ALIASES: &[(&str, &str)] = &[
    ("ver", "version"),
    ("h", "help"),
    ("exit", "quit"),
    ("reboot", "restart"),
    ("pin", "top"),
    ("exclude", "ignore"),
    ("screen", "monitor"),
];

pub fn command_name(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|ch| match ch {
            'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '０'..='９' => {
                char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch)
            }
            '，' | '－' | '—' => '-',
            '＿' => '_',
            '　' => ' ',
            _ => ch,
        })
        .collect();
    text.trim().to_lowercase()
}

pub fn standard_name(name: &str) -> String {
    match name {
        "mousecast" => return "MouseCast".into(),
        "keycast" => return "KeyCast".into(),
        "centerwindow" => return "CenterWindow".into(),
        _ => {}
    }
    if let Some((_, action)) = ALIASES.iter().find(|(alias, _)| *alias == name) {
        return standard_name(action);
    }
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
fn key_name(key: u32) -> String {
    match key {
        9 => "Tab".into(),
        32 => "Space".into(),
        0x2d => "Insert".into(),
        0xc0 => "`".into(),
        0xbd => "-".into(),
        0xbb => "=".into(),
        0xdc => "\\".into(),
        0xdb => "[".into(),
        0xdd => "]".into(),
        0xde => "'".into(),
        0xba => ";".into(),
        0xbc => ",".into(),
        0xbe => ".".into(),
        0xbf => "/".into(),
        0x70..=0x87 => format!("F{}", key - 0x6f),
        0x60..=0x69 => format!("Numpad{}", key - 0x60),
        0x30..=0x39 | 0x41..=0x5a => char::from_u32(key).unwrap().to_string(),
        _ => format!("VK:{key:02X}"),
    }
}
fn is_builtin_action(name: &str) -> bool {
    ACTIONS.contains(&name)
}
pub fn shortcut_name(text: &str) -> String {
    vk(text).map(key_name).unwrap_or_else(|| text.to_owned())
}
/// Preserve physical keypad identity when Num Lock translates it to navigation.
pub fn physical_key(vk: u32, scan: u32, extended: bool) -> u32 {
    if !extended {
        let digit = match scan & 0xff {
            0x52 => Some(0),
            0x4f => Some(1),
            0x50 => Some(2),
            0x51 => Some(3),
            0x4b => Some(4),
            0x4c => Some(5),
            0x4d => Some(6),
            0x47 => Some(7),
            0x48 => Some(8),
            0x49 => Some(9),
            _ => None,
        };
        if let Some(digit) = digit {
            return 0x60 + digit;
        }
    }
    vk
}
fn reserved_preset_name(name: &str) -> bool {
    let name = command_name(name);
    is_builtin_action(&name) || ALIASES.iter().any(|(alias, _)| *alias == name)
}

fn validate_command_names(doc: &DocumentMut) -> Result<(), String> {
    let presets: HashSet<_> = doc
        .get("presets")
        .and_then(Item::as_table)
        .into_iter()
        .flat_map(|table| table.iter().map(|(key, _)| command_name(key)))
        .collect();
    let mut names = HashSet::new();
    if let Some(table) = doc.get("commands").and_then(Item::as_table) {
        for (key, item) in table {
            let name = command_name(key);
            if !names.insert(name.clone()) {
                return Err(format!("commands.{key}: duplicate name / 命令名称重复"));
            }
            if presets.contains(&name) {
                return Err(format!(
                    "commands.{key}: name conflicts with a preset / 命令名与分区名冲突"
                ));
            }
            let builtin = ALIASES
                .iter()
                .find(|(alias, _)| *alias == name)
                .map(|(_, action)| *action)
                .or_else(|| is_builtin_action(&name).then_some(name.as_str()));
            if let Some(builtin) = builtin
                && item.as_str().map(command_name).as_deref() != Some(builtin)
            {
                return Err(format!(
                    "commands.{key}: reserved action name / 不可覆盖内置动作或别名"
                ));
            }
        }
    }
    Ok(())
}

fn canonicalize(doc: &mut DocumentMut) {
    if let Some(presets) = doc.get_mut("presets").and_then(Item::as_table_mut) {
        for (_, item) in presets.iter_mut() {
            if let Some(text) = item.as_str()
                && let Ok(normalized) = crate::layout::normalize(text)
                && normalized != text
            {
                assign(item, value(normalized));
            }
        }
    }
    let names: HashMap<String, String> = doc
        .get("presets")
        .and_then(Item::as_table)
        .into_iter()
        .flat_map(|table| table.iter())
        .map(|(key, _)| (command_name(key), key.to_owned()))
        .collect();
    // Preserve custom names as authored; normalize action references and built-in spelling.
    for section in ["keys", "commands"] {
        if let Some(table) = doc.get_mut(section).and_then(Item::as_table_mut) {
            for (_, item) in table.iter_mut() {
                if let Some(text) = item.as_str() {
                    let lower = command_name(text);
                    let canonical = if is_builtin_action(&lower) {
                        Some(standard_name(&lower))
                    } else {
                        names.get(&lower).cloned()
                    };
                    if let Some(canonical) = canonical
                        && canonical != text
                    {
                        assign(item, value(canonical));
                    }
                }
            }
        }
    }
}

impl Config {
    pub fn same_interaction(&self, other: &Self) -> bool {
        self.alt == other.alt
            && self.mouse_enabled == other.mouse_enabled
            && self.linked_resize == other.linked_resize
            && self.alt_hold_ms == other.alt_hold_ms
            && self.double_ms == other.double_ms
            && self.move_button == other.move_button
            && self.resize_button == other.resize_button
            && self.center_button == other.center_button
            && self.add_button == other.add_button
            && self.apply_button == other.apply_button
            && self.presets == other.presets
            && self.keys == other.keys
            && self.commands == other.commands
            && self.exclusions == other.exclusions
            && self.preview_mode == other.preview_mode
            && self.elevate == other.elevate
    }
    pub fn button_name(&self, button: Option<u32>) -> &str {
        match button {
            Some(1) => self.tr("Left click", "左键"),
            Some(2) => self.tr("Right click", "右键"),
            Some(4) => self.tr("Middle click", "中键"),
            Some(5) => self.tr("Side button 1", "侧键 1"),
            Some(6) => self.tr("Side button 2", "侧键 2"),
            _ => self.tr("Disabled", "已禁用"),
        }
    }
    pub fn preset(&self, name_or_key: &str) -> Option<&Layout> {
        self.presets.get(&command_name(name_or_key)).or_else(|| {
            let action = self.keys.get(&vk(name_or_key)?)?;
            if is_builtin_action(action) {
                return None;
            }
            self.presets.get(action)
        })
    }

    pub fn tr<'a>(&self, en: &'a str, zh: &'a str) -> &'a str {
        if self.zh { zh } else { en }
    }
    pub fn display_name<'a>(&'a self, name: &'a str) -> &'a str {
        self.preset_names
            .get(&command_name(name))
            .map(String::as_str)
            .unwrap_or(name)
    }
    pub fn action(&self, text: &str) -> String {
        let name = command_name(text);
        self.commands.get(&name).cloned().unwrap_or_else(|| {
            ALIASES
                .iter()
                .find(|(alias, _)| *alias == name)
                .map(|(_, action)| (*action).to_owned())
                .unwrap_or(name)
        })
    }
    pub fn region_caption(&self, name: &str) -> String {
        let normalized = command_name(name);
        let mut keys: Vec<_> = self
            .keys
            .iter()
            .filter_map(|(key, action)| (action == &normalized).then_some(*key))
            .collect();
        keys.sort_unstable();
        let title = self.display_name(name);
        if keys.is_empty() {
            return title.to_owned();
        }
        let shortcuts = keys
            .into_iter()
            .map(|key| format!("[ {} ]", key_name(key)))
            .collect::<Vec<_>>()
            .join(" ");
        format!("{title}\n{shortcuts}")
    }
    pub fn help_text(&self) -> String {
        let button = |button| match button {
            Some(1) => self.tr("left button", "左键"),
            Some(2) => self.tr("right button", "右键"),
            Some(4) => self.tr("middle button", "中键"),
            Some(5) => self.tr("side button 1", "侧键 1"),
            Some(6) => self.tr("side button 2", "侧键 2"),
            _ => "",
        };
        // Content is organized as sections of lines; only the final join adds spacing.
        let mut sections = vec![vec![
            self.tr(
                "WinSizeP HELP: (Esc to close)",
                "WinSizeP 帮助：（按 Esc 关闭）",
            )
            .to_owned(),
        ]];
        let mut mouse = Vec::new();
        for (button_id, en, zh) in [
            (self.move_button, "move window", "移动窗口"),
            (
                self.resize_button,
                "resize from bottom right",
                "调整窗口大小（固定左上角）",
            ),
        ] {
            if button_id.is_some() && self.mouse_enabled {
                mouse.push(format!(
                    "Alt + {} {} = {}",
                    button(button_id),
                    self.tr("drag", "拖动"),
                    self.tr(en, zh)
                ));
            }
        }
        if self.mouse_enabled {
            if self.center_button.is_some() {
                mouse.push(format!(
                    "Alt + {} = {}",
                    button(self.center_button),
                    self.tr(
                        "center on pointer's monitor (DPI scaled, work-area clamped)",
                        "在鼠标屏幕居中（DPI 换算并限制在工作区内）"
                    )
                ));
            }
            mouse.push(
                self.tr(
                    "After Alt activation: select regions; wheel switches overlaps; Enter confirms, Esc cancels",
                    "Alt 触发后：选择分区；滚轮切换重叠分区，Enter 确认，Esc 取消",
                )
                .into(),
            );
        }
        sections.push(mouse);
        let mut regions = vec![
            self.tr(
                "Hold or double-tap Alt, release it, then use a key or mouse action:",
                "长按或双击 Alt 激活后，可松开 Alt 使用按键或鼠标：",
            )
            .into(),
        ];
        // Only region bindings form the keyboard diagram. Empty physical rows take no space.
        let keyboard_rows: [Vec<u32>; 5] = [
            (0x70..=0x87).collect(),
            "`1234567890-="
                .chars()
                .filter_map(|ch| vk(&ch.to_string()))
                .collect(),
            "QWERTYUIOP[]\\"
                .chars()
                .filter_map(|ch| vk(&ch.to_string()))
                .collect(),
            "ASDFGHJKL;'"
                .chars()
                .filter_map(|ch| vk(&ch.to_string()))
                .collect(),
            "ZXCVBNM,./"
                .chars()
                .filter_map(|ch| vk(&ch.to_string()))
                .collect(),
        ];
        let rows: Vec<Vec<_>> = keyboard_rows
            .iter()
            .map(|row| {
                row.iter()
                    .filter_map(|key| {
                        let action = self.keys.get(key)?;
                        self.presets.contains_key(action).then_some((*key, action))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|row| !row.is_empty())
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut shown = HashSet::new();
        for (index, row) in rows.iter().enumerate() {
            let mut cells: Vec<_> = row.iter().map(|(key, _)| key_name(*key)).collect();
            cells.resize(columns, String::new());
            cells.push(if index == rows.len() / 2 { "->" } else { "" }.into());
            for (key, action) in row {
                shown.insert(*key);
                cells.push(self.display_name(action).to_owned());
            }
            regions.push(cells.join("\t"));
        }
        sections.push(regions);
        let mut bindings: Vec<_> = self.keys.iter().collect();
        bindings.sort_by_key(|(key, _)| **key);
        let mut crosshair = Vec::new();
        for (name, en, zh) in [
            ("guide", "toggle crosshair", "显示或隐藏十字线"),
            ("cross", "both axes", "双线"),
            ("vertical", "vertical", "竖线"),
            ("horizontal", "horizontal", "横线"),
        ] {
            let keys: Vec<_> = bindings
                .iter()
                .filter(|(_, action)| action.as_str() == name)
                .map(|(key, _)| {
                    shown.insert(**key);
                    key_name(**key)
                })
                .collect();
            if !keys.is_empty() {
                crosshair.push(format!(
                    "{} {}",
                    keys.join(self.tr(" / ", "、")),
                    self.tr(en, zh)
                ));
            }
        }
        let mut visual = Vec::new();
        if !crosshair.is_empty() {
            visual.push(crosshair.join(self.tr(";  ", "；")));
        }
        let mut casts = Vec::new();
        for (name, en, zh) in [
            ("mousecast", "mouse annotations", "鼠标标注"),
            ("keycast", "keyboard annotations", "键盘标注"),
        ] {
            for (key, action) in &bindings {
                if action.as_str() == name {
                    shown.insert(**key);
                    casts.push(format!("Alt + {} = {}", key_name(**key), self.tr(en, zh)));
                }
            }
        }
        if !casts.is_empty() {
            visual.push(casts.join(self.tr(";  ", "；")));
        }
        sections.push(visual);
        let mut other = Vec::new();
        for (key, action) in bindings {
            if shown.contains(key) {
                continue;
            }
            let key = key_name(*key);
            let title = match action.as_str() {
                "top" => self.tr("toggle topmost", "置顶或取消置顶"),
                "ignore" => self.tr("exclude window", "忽略窗口"),
                "borders" => self.tr("toggle region outlines", "显示或隐藏框线"),
                "command" => self.tr("run command", "运行指令"),
                "fullscreen" => self.tr("maximize window", "最大化窗口"),
                "centerwindow" => self.tr("center window", "居中窗口"),
                "opacity" => self.tr("set window opacity", "设置窗口不透明度"),
                "version" => self.tr("version", "版本"),
                "restart" => self.tr("restart", "重启"),
                "quit" => self.tr("exit", "退出"),
                "time" => self.tr("show time", "显示时间"),
                "monitor" => self.tr("show screen info", "显示屏幕信息"),
                "reload" => self.tr("reload configuration", "重载配置"),
                "settings" => self.tr("open settings", "打开设置"),
                "help" => self.tr("help", "帮助"),
                _ => self.display_name(action),
            };
            other.push(format!("Alt + {key} = {title}"));
        }
        sections.push(other);
        let mut aliases = vec![self.tr("Aliases:", "内置别名：").to_owned()];
        for row in [
            &["Version = Ver", "Help = H"][..],
            &["Quit = Exit", "Restart = Reboot"][..],
            &["Top = Pin", "Ignore = Exclude", "Monitor = Screen"][..],
        ] {
            aliases.push(row.join(self.tr("; ", "；")));
        }
        sections.push(aliases);
        sections
            .into_iter()
            .filter(|section| !section.is_empty())
            .map(|section| section.join("\n"))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    pub fn console_help_text(&self) -> String {
        // Console tabs have fixed stops. Expand the same cells using Unicode display widths.
        let text = self.help_text();
        let lines: Vec<_> = text.lines().collect();
        let mut output = Vec::new();
        let mut start = 0;
        while start < lines.len() {
            if !lines[start].contains('\t') {
                output.push(lines[start].to_owned());
                start += 1;
                continue;
            }
            let end = start
                + lines[start..]
                    .iter()
                    .take_while(|line| line.contains('\t'))
                    .count();
            let rows: Vec<Vec<_>> = lines[start..end]
                .iter()
                .map(|line| line.split('\t').collect())
                .collect();
            let mut widths = vec![0; rows.iter().map(Vec::len).max().unwrap_or(0)];
            for row in &rows {
                for (column, cell) in row.iter().enumerate() {
                    widths[column] = widths[column].max(cell.width());
                }
            }
            for row in rows {
                let mut line = String::new();
                for (column, cell) in row.iter().enumerate() {
                    line.push_str(cell);
                    if column + 1 < row.len() {
                        line.extend(std::iter::repeat_n(' ', widths[column] - cell.width() + 2));
                    }
                }
                output.push(line);
            }
            start = end;
        }
        output.join("\n")
    }
    pub fn parse(doc: &DocumentMut) -> Result<Self, String> {
        let field = |section: &str, key: &str| {
            doc.get(section)
                .and_then(|item| item.get(key))
                .ok_or_else(|| format!("{section}.{key}"))
        };
        let text = |section: &str, key: &str| {
            field(section, key)?
                .as_str()
                .ok_or_else(|| format!("{section}.{key}"))
        };
        let choice = |section: &str, key: &str, options: &[&str]| {
            let val = text(section, key)?;
            options
                .iter()
                .find(|option| option.eq_ignore_ascii_case(val.trim()))
                .map(|option| (*option).to_owned())
                .ok_or_else(|| format!("{section}.{key}: {val}"))
        };
        let number = |section: &str, key: &str, min: i64, max: i64| {
            field(section, key)?
                .as_integer()
                .filter(|val| (min..=max).contains(val))
                .ok_or_else(|| format!("{section}.{key} ({min}..{max})"))
        };
        let boolean = |section: &str, key: &str| {
            field(section, key)?
                .as_bool()
                .ok_or_else(|| format!("{section}.{key}"))
        };
        let color = |section: &str, key: &str| {
            let hex = text(section, key)?.trim_start_matches('#');
            let rgb = u32::from_str_radix(hex, 16)
                .ok()
                .filter(|_| hex.len() == 6)
                .ok_or_else(|| format!("{section}.{key}"))?;
            Ok::<_, String>(crate::colors::colorref(rgb))
        };
        let line = |section: &str| {
            Ok::<_, String>(Line {
                width: number(section, "width", 1, 256)? as i32,
                gap: number(section, "gap", 0, 4096)? as i32,
                color: color(section, "color")?,
                opacity: number(section, "opacity", 0, 255)? as u8,
            })
        };
        let entries = |section: &str| {
            doc.get(section)
                .and_then(Item::as_table)
                .ok_or_else(|| section.to_string())
        };
        let mut presets = HashMap::new();
        let mut preset_names = HashMap::new();
        for (key, item) in entries("presets")? {
            let name = command_name(key);
            if reserved_preset_name(key) {
                return Err(format!(
                    "presets.{key}: reserved action name / 分区名与内置动作冲突"
                ));
            }
            if matches!(name.as_str(), "esc" | "escape" | "") || key.chars().any(char::is_control) {
                return Err(format!("presets.{key}: reserved name"));
            }
            let layout = item
                .as_str()
                .ok_or_else(|| format!("presets.{key}"))?
                .parse()
                .map_err(|err: String| format!("presets.{key}: {err}"))?;
            if presets.insert(name.clone(), layout).is_some() {
                return Err(format!("presets.{key}: duplicate name"));
            }
            preset_names.insert(name, key.to_owned());
        }
        validate_command_names(doc)?;
        let action = |item: &Item| {
            let name = command_name(item.as_str().ok_or_else(|| item.to_string())?);
            if name.is_empty() || presets.contains_key(&name) || is_builtin_action(&name) {
                Ok(name)
            } else {
                Err(format!("Unknown action / 未知动作: {name}"))
            }
        };
        let mut keys = HashMap::new();
        let mut used_keys = HashSet::new();
        for (key, item) in entries("keys")? {
            let name = action(item).map_err(|err| format!("keys.{key}: {err}"))?;
            let vk = vk(key).ok_or_else(|| format!("keys.{key}: invalid or reserved key"))?;
            if reserved_key(vk) {
                return Err(format!(
                    "keys.{key}: system or internal reserved key / 系统或程序保留键"
                ));
            }
            if !used_keys.insert(vk) {
                return Err(format!("keys.{key}: duplicate key"));
            }
            if !name.is_empty() {
                keys.insert(vk, name);
            }
        }
        let mut commands = HashMap::new();
        for (key, item) in entries("commands")? {
            let name = command_name(key);
            if name.is_empty()
                || !key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b' '))
            {
                return Err(format!("commands.{key}"));
            }
            if matches!(name.as_str(), "esc" | "escape") {
                return Err(format!("commands.{key}: reserved name"));
            }
            commands.insert(
                name,
                action(item).map_err(|err| format!("commands.{key}: {err}"))?,
            );
        }
        let mut exclusions = Vec::new();
        if let Some(item) = doc.get("exclusions") {
            for table in item.as_array_of_tables().ok_or("[[exclusions]]")? {
                let get = |key: &str| {
                    table
                        .get(key)
                        .map(|item| item.as_str().ok_or_else(|| format!("exclusions.{key}")))
                        .transpose()
                        .map(|value| value.unwrap_or("").to_string())
                };
                let id = Identity {
                    name: get("name")?,
                    class: get("class")?,
                    title: get("title")?,
                };
                if id == Identity::default() {
                    return Err("empty exclusion / 空排除项".into());
                }
                exclusions.push(id);
            }
        }
        let language = choice("general", "language", &["auto", "zh-CN", "en"])?;
        let font = |section| -> Result<String, String> {
            let name = text(section, "font")?;
            if name.is_empty() || name.starts_with('@') {
                return Err(format!("{section}.font"));
            }
            Ok(name.to_owned())
        };
        let button = |key: &str| -> Result<Option<u32>, String> {
            let enabled = boolean("shortcuts", &format!("{key}_enabled"))?;
            let name = choice(
                "shortcuts",
                &format!("{key}_button"),
                &["left", "right", "middle", "x1", "x2"],
            )?;
            Ok(enabled.then_some(match name.as_str() {
                "left" => 1,
                "right" => 2,
                "middle" => 4,
                "x1" => 5,
                _ => 6,
            }))
        };
        let keycast = CastStyle {
            enabled: boolean("keycast", "enabled")?,
            duration: number("keycast", "duration_ms", 100, 10000)? as u32,
            font: font("keycast")?,
            font_size: number("keycast", "font_size", 6, 72)? as i32,
            foreground: color("keycast", "foreground")?,
            background: color("keycast", "background")?,
            opacity: number("keycast", "opacity", 32, 255)? as u8,
            history: number("keycast", "history", 1, 8)? as usize,
            position: choice(
                "keycast",
                "position",
                &["bottom-left", "bottom-right", "top-left", "top-right"],
            )?,
        };
        let crosshair_unified = choice("crosshair", "mode", &["unified", "custom"])? == "unified";
        let horizontal = line("horizontal")?;
        let move_button = button("move")?;
        let resize_button = button("resize")?;
        let center_button = button("center")?;
        let selection_button = |key| -> Result<Option<u32>, String> {
            Ok(
                match choice(
                    "selection",
                    key,
                    &["left", "right", "middle", "x1", "x2", "off"],
                )?
                .as_str()
                {
                    "left" => Some(1),
                    "right" => Some(2),
                    "middle" => Some(4),
                    "x1" => Some(5),
                    "x2" => Some(6),
                    _ => None,
                },
            )
        };
        let add_button = selection_button("add_button")?;
        let apply_button = selection_button("apply_button")?;
        if add_button.is_some() && add_button == apply_button {
            return Err(
                "selection.apply_button: conflicts with cumulative selection / 与累计选择按键冲突"
                    .into(),
            );
        }
        let mut used_buttons = HashSet::new();
        for (name, button) in [
            ("move", move_button),
            ("resize", resize_button),
            ("center", center_button),
        ] {
            if let Some(button) = button
                && !used_buttons.insert(button)
            {
                return Err(format!(
                    "shortcuts.{name}_button: mouse button conflicts with another enabled action / 鼠标按键与另一已启用操作冲突"
                ));
            }
        }
        if center_button.is_some() && [add_button, apply_button].contains(&center_button) {
            return Err(
                "shortcuts.center_button: conflicts with region selection / 与分区选择按键冲突"
                    .into(),
            );
        }
        Ok(Self {
            topmost_marker: TopmostStyle {
                enabled: boolean("topmost_marker", "enabled")?,
                size: number("topmost_marker", "size", 16, 32)?
                    .try_into()
                    .ok()
                    .filter(|size| [16, 20, 24, 32].contains(size))
                    .ok_or("topmost_marker.size: choose 16, 20, 24 or 32")?,
                position: choice(
                    "topmost_marker",
                    "position",
                    &["top-left", "bottom-left", "bottom-right"],
                )?,
            },
            mousecast: MouseStyle {
                enabled: boolean("mousecast", "enabled")?,
                swap_side_buttons: boolean("mousecast", "swap_side_buttons")?,
                radius: number("mousecast", "radius", 4, 64)? as i32,
                opacity: number("mousecast", "opacity", 96, 224)? as u8,
                color: crate::colors::accent(),
                dark: crate::overlay::dark(),
            },
            keycast,
            zh: language == "zh-CN" || (language == "auto" && system_zh()),
            alt: choice("shortcuts", "alt", &["left", "right", "both"])?,
            mouse_enabled: boolean("shortcuts", "mouse_enabled")?,
            linked_resize: boolean("shortcuts", "linked_resize")?,
            double_ms: unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
            },
            elevate: boolean("general", "elevate")?,
            autostart: boolean("general", "autostart")?,
            preview_mode: choice("general", "preview_mode", &["always", "selected", "off"])?,
            target_marker: boolean("general", "target_marker")?,
            alt_hold_ms: number("general", "alt_hold_ms", 0, 60000)? as u32,
            duration: number("tip", "duration_ms", 100, 120000)? as u32,
            theme: choice("tip", "theme", &["system", "dark", "light"])?,
            colors: [
                color("tip", "background")?,
                color("tip", "foreground")?,
                color("tip", "dark_background")?,
                color("tip", "dark_foreground")?,
            ],
            font: font("ui")?,
            font_size: number("ui", "font_size", 6, 128)? as i32,
            time_format: text("tip", "time_format")?.into(),
            outline: Line {
                width: number("outline", "width", 1, 16)? as i32,
                gap: 0,
                color: color("outline", "color")?,
                opacity: number("outline", "opacity", 0, 255)? as u8,
            },
            outline_dark: color("outline", "dark_color")?,
            highlight_opacity: number("outline", "fill_opacity", 0, 255)? as u8,
            move_button,
            resize_button,
            center_button,
            add_button,
            apply_button,
            warnings: Vec::new(),
            preset_names,
            crosshair_unified,
            lines: [
                horizontal,
                if crosshair_unified {
                    horizontal
                } else {
                    line("vertical")?
                },
            ],
            fps: {
                let rate = field("crosshair", "fps")?;
                rate.as_integer()
                    .ok_or("crosshair.fps: expected integer")?
                    .clamp(24, 1000) as f64
            },
            presets,
            keys,
            commands,
            exclusions,
        })
    }
}

#[cfg(test)]
pub fn encode(text: &str) -> Vec<u8> {
    std::iter::once(0xfeffu16)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn decode(bytes: &[u8]) -> Result<String, String> {
    if let Some(rest) = bytes
        .strip_prefix(&[255, 254])
        .or_else(|| bytes.strip_prefix(&[254, 255]))
    {
        if rest.len() % 2 != 0 {
            return Err("Incomplete UTF-16 configuration / UTF-16 配置不完整".into());
        }
        let big = bytes[0] == 254;
        let units: Vec<_> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(|unit| {
                if big {
                    u16::from_be_bytes(unit)
                } else {
                    u16::from_le_bytes(unit)
                }
            })
            .collect();
        return String::from_utf16(&units).map_err(|err| err.to_string());
    }
    String::from_utf8(
        bytes
            .strip_prefix(&[239, 187, 191])
            .unwrap_or(bytes)
            .to_vec(),
    )
    .map_err(|err| err.to_string())
}

// Only syntax outside strings/comments is repaired. A successfully parsed file never enters here.
fn repair_punctuation(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut index = 0;
    let mut quote = None;
    let mut triple = false;
    let mut escaped = false;
    let mut comment = false;
    while index < chars.len() {
        let ch = chars[index];
        if comment {
            result.push(ch);
            comment = ch != '\n';
        } else if let Some((end, ascii)) = quote {
            if ch == end && !escaped {
                if !triple || chars.get(index..index + 3) == Some(&[end, end, end]) {
                    result.push(ascii);
                    if triple {
                        result.push(ascii);
                        result.push(ascii);
                        index += 2;
                    }
                    quote = None;
                } else {
                    result.push(ch);
                }
            } else {
                result.push(ch);
            }
            escaped = ascii == '"' && ch == '\\' && !escaped;
        } else {
            match ch {
                '#' => {
                    result.push(ch);
                    comment = true;
                }
                '"' | '\'' | '“' | '‘' => {
                    let (end, ascii) = match ch {
                        '“' => ('”', '"'),
                        '‘' => ('’', '\''),
                        _ => (ch, ch),
                    };
                    triple = ch == ascii && chars.get(index..index + 3) == Some(&[ch, ch, ch]);
                    quote = Some((end, ascii));
                    escaped = false;
                    result.push(ascii);
                    if triple {
                        result.push(ascii);
                        result.push(ascii);
                        index += 2;
                    }
                }
                _ => result.push(match ch {
                    '【' | '「' | '『' => '[',
                    '】' | '」' | '』' => ']',
                    '：' => '=',
                    '；' | '，' => ',',
                    '。' => '.',
                    '～' => '~',
                    '（' => '(',
                    '）' => ')',
                    '！' => '!',
                    '《' => '<',
                    '》' => '>',
                    '？' => '?',
                    '＝' => '=',
                    '　' => ' ',
                    _ => ch,
                }),
            }
        }
        index += 1;
    }
    result
}

fn document(text: &str) -> Result<(DocumentMut, bool), String> {
    match text.parse::<DocumentMut>() {
        Ok(doc) => Ok((doc, false)),
        Err(original) => {
            let repaired = repair_punctuation(text);
            let doc = repaired
                .parse::<DocumentMut>()
                .map_err(|_| original.to_string())?;
            Ok((doc, repaired != text))
        }
    }
}

fn migrate_default_regions(doc: &mut DocumentMut) {
    let old = [
        ("LeftTop", "0|0|50sw|50sh"),
        ("FullTop", "0|0|100sw|50sh"),
        ("RightTop", "50sw|0|50sw|50sh"),
        ("FullLeft", "0|0|50sw|100sh"),
        ("Center", "10sw|10sh|80sw|80sh"),
        ("FullRight", "50sw|0|50sw|100sh"),
        ("LeftBottom", "0|50sh|50sw|50sh"),
        ("FullBottom", "0|50sh|100sw|50sh"),
        ("RightBottom", "50sw|50sh|50sw|50sh"),
    ];
    let defaults: DocumentMut = help().parse().expect("valid default config");
    // This migration replaces only the historical grid. Later default additions
    // such as center belong in new files, not in existing user maps.
    let numbered_regions: Vec<_> = (1..=9)
        .map(|n| format!("{n}/9"))
        .chain((1..=4).map(|n| format!("{n}/4")))
        .collect();
    let Some(presets) = doc.get_mut("presets").and_then(Item::as_table_mut) else {
        return;
    };
    if !old
        .iter()
        .all(|(name, text)| presets.get(name).and_then(Item::as_str) == Some(*text))
        || numbered_regions
            .iter()
            .any(|name| presets.contains_key(name))
    {
        return;
    }
    for (name, _) in old {
        presets.remove(name);
    }
    for name in &numbered_regions {
        if let Some(item) = defaults.get("presets").and_then(|table| table.get(name)) {
            presets.insert(name, item.clone());
        }
    }
    for section in ["keys", "commands"] {
        if let Some(table) = doc.get_mut(section).and_then(Item::as_table_mut) {
            for (_, item) in table.iter_mut() {
                if let Some(index) = item.as_str().and_then(|text| {
                    old.iter()
                        .position(|(name, _)| name.eq_ignore_ascii_case(text))
                }) {
                    assign(item, value(format!("{}/9", index + 1)));
                }
            }
        }
    }
    if let Some(keys) = doc.get_mut("keys").and_then(Item::as_table_mut)
        && !keys.is_empty()
    {
        for n in 1..=4 {
            let key = n.to_string();
            if !keys.iter().any(|(existing, _)| vk(existing) == vk(&key)) {
                keys.insert(&key, value(format!("{n}/4")));
            }
        }
    }
}

fn normalize_inline_tables(doc: &mut DocumentMut) {
    let keys: Vec<String> = doc
        .as_table()
        .iter()
        .filter(|(_, v)| v.is_inline_table())
        .map(|(k, _)| k.to_owned())
        .collect();
    for key in keys {
        if let Some(item) = doc.as_table_mut().get_mut(&key)
            && let Some(inline) = item.as_inline_table()
        {
            *item = Item::Table(inline.clone().into_table());
        }
    }
}

fn migrate(doc: &mut DocumentMut) -> Result<(), String> {
    normalize_inline_tables(doc);
    migrate_equal_thirds(doc);
    migrate_default_regions(doc);
    // Obsolete sections are ignored by the UI and retained in the user's document.
    if doc
        .get("shortcuts")
        .and_then(|v| v.get("center_button"))
        .is_none()
        && let Some(keys) = doc.get_mut("keys").and_then(Item::as_table_mut)
        && !keys.is_empty()
        && !keys.iter().any(|(key, item)| {
            vk(key) == Some(0x46)
                || item
                    .as_str()
                    .is_some_and(|v| v.eq_ignore_ascii_case("fullscreen"))
        })
    {
        keys["F"] = value("Fullscreen");
    }
    if let Some(shortcuts) = doc.get_mut("shortcuts").and_then(Item::as_table_mut)
        && !shortcuts.contains_key("center_enabled")
        && ["move", "resize"].iter().any(|name| {
            shortcuts
                .get(&format!("{name}_enabled"))
                .and_then(Item::as_bool)
                != Some(false)
                && shortcuts
                    .get(&format!("{name}_button"))
                    .and_then(Item::as_str)
                    .is_some_and(|v| v.eq_ignore_ascii_case("middle"))
        })
    {
        shortcuts["center_enabled"] = value(false);
    }
    if let Some(keys) = doc.get_mut("keycast").and_then(Item::as_table_mut) {
        // Fade timing is shared with mouse annotations rather than saved per profile.
        keys.remove("fade_ms");
    }
    if let Some(mouse) = doc.get_mut("mousecast").and_then(Item::as_table_mut) {
        if (mouse.contains_key("ring_width") || mouse.contains_key("duration_ms"))
            && let Some(radius) = mouse.get("radius").and_then(Item::as_integer)
        {
            mouse["radius"] = value((radius / 2).clamp(4, 64));
        }
        for old in [
            "duration_ms",
            "fade_ms",
            "ring_width",
            "color",
            "background",
            "foreground",
            "font",
            "font_size",
        ] {
            mouse.remove(old);
        }
        if !mouse.contains_key("swap_side_buttons") {
            if let Some(radius) = mouse.get("radius").and_then(Item::as_integer) {
                mouse["radius"] = value(((radius.clamp(4, 64) * 2 + 1) / 3).max(4));
            }
            mouse["swap_side_buttons"] = value(true);
        }
        if let Some(alpha) = mouse.get("opacity").and_then(Item::as_integer)
            && !(96..=224).contains(&alpha)
        {
            mouse["opacity"] = value(alpha.clamp(96, 224));
        }
    }
    // Introduce each shortcut only once, preserving occupied/disabled virtual-key aliases
    // and intentionally empty maps. The new fixed sections mark the completed migration.
    for (section, key, action) in [("mousecast", "M", "MouseCast"), ("keycast", "K", "KeyCast")] {
        if doc.get(section).is_none()
            && let Some(keys) = doc.get_mut("keys").and_then(Item::as_table_mut)
            && !keys.is_empty()
            && !keys.iter().any(|(name, item)| {
                vk(name) == vk(key)
                    || item
                        .as_str()
                        .is_some_and(|v| v.eq_ignore_ascii_case(action))
            })
        {
            keys.insert(key, value(action));
        }
    }
    // Validate the destination before removing any legacy fields. A malformed
    // document must remain available for correction instead of panicking in a callback.
    if doc
        .get("general")
        .and_then(Item::as_table)
        .is_some_and(|general| general.contains_key("alt") || general.contains_key("gesture"))
        && doc.get("shortcuts").is_some_and(|item| !item.is_table())
    {
        return Err("shortcuts: expected a table / 快捷操作配置必须为表".into());
    }
    // Convert the old edge-highlight schema once, so later deliberate font/alpha edits survive.
    if let Some(legacy) = doc
        .get_mut("outline")
        .and_then(Item::as_table_mut)
        .and_then(|table| table.remove("highlight_opacity"))
    {
        if let Some(commands) = doc.get_mut("commands").and_then(Item::as_table_mut) {
            let example = commands
                .iter()
                .find(|(key, item)| {
                    key.eq_ignore_ascii_case("asdf")
                        && item
                            .as_str()
                            .is_some_and(|value| value.eq_ignore_ascii_case("center"))
                })
                .map(|(key, _)| key.to_owned());
            if let Some(example) = example {
                commands.remove(&example);
            }
        }
        if doc
            .get("outline")
            .and_then(|outline| outline.get("fill_opacity"))
            .is_none()
        {
            let alpha = legacy
                .as_integer()
                .filter(|n| *n >= 0 && *n < 255)
                .unwrap_or(48);
            if let Some(outline) = doc.get_mut("outline").and_then(Item::as_table_mut) {
                outline.insert("fill_opacity", value(alpha));
            }
        }
        if let Some(tip) = doc.get_mut("tip").and_then(Item::as_table_mut)
            && tip.get("font_size").and_then(Item::as_integer) == Some(16)
        {
            tip["font_size"] = value(12);
        }
    }
    // Key bindings are user data. Historical defaults cannot distinguish an old
    // template from a deliberate F1 binding; only new files get the current H default.
    for key in ["alt", "gesture"] {
        if let Some(item) = doc
            .get_mut("general")
            .and_then(Item::as_table_mut)
            .and_then(|table| table.remove(key))
        {
            if !doc.contains_key("shortcuts") {
                doc["shortcuts"] = Item::Table(Table::new());
            }
            if doc["shortcuts"].get(key).is_none() {
                doc["shortcuts"][key] = item;
            }
        }
    }
    if let Some(table) = doc.get_mut("general").and_then(Item::as_table_mut) {
        for key in [
            "double_ms",
            "wait_ms",
            "restart_on_change",
            "gesture_button",
            "auto_save",
        ] {
            table.remove(key);
        }
    }
    if let Some(table) = doc.get_mut("ui").and_then(Item::as_table_mut) {
        for key in ["font_fallbacks", "font_bold", "font_italic"] {
            table.remove(key);
        }
    }
    Ok(())
}
fn migrate_equal_thirds(doc: &mut DocumentMut) {
    let Some(presets) = doc.get_mut("presets").and_then(Item::as_table_mut) else {
        return;
    };
    let starts = ["0", "33.33333333333333", "66.66666666666667"];
    let old: Vec<_> = (0..9)
        .map(|cell| {
            let x = if cell % 3 == 0 {
                "0".into()
            } else {
                format!("{}sw", starts[cell % 3])
            };
            let y = if cell / 3 == 0 {
                "0".into()
            } else {
                format!("{}sh", starts[cell / 3])
            };
            (
                format!("{}/9", cell + 1),
                format!("{x}|{y}|33.33333333333333sw|33.33333333333333sh"),
            )
        })
        .collect();
    if !old
        .iter()
        .all(|(name, layout)| presets.get(name).and_then(Item::as_str) == Some(layout.as_str()))
    {
        return;
    }
    let defaults: DocumentMut = help().parse().expect("valid defaults");
    for (name, _) in old {
        if let Some(item) = defaults.get("presets").and_then(|table| table.get(&name)) {
            assign(&mut presets[&name], item.clone());
        }
    }
}

fn recover(doc: &mut DocumentMut) -> Result<Config, String> {
    normalize_inline_tables(doc);
    // Dropping a conflicting preset would reinterpret its bindings as actions.
    // Reject before canonicalization or any other document mutation.
    if let Some((key, _)) = doc
        .get("presets")
        .and_then(Item::as_table)
        .and_then(|table| table.iter().find(|(key, _)| reserved_preset_name(key)))
    {
        return Err(format!(
            "presets.{key}: reserved action name / 分区名与内置动作冲突"
        ));
    }
    // Removing a conflicting command could expose an unintended built-in action.
    validate_command_names(doc)?;
    let defaults = help()
        .parse::<DocumentMut>()
        .map_err(|err| err.to_string())?;
    let mut warnings = Vec::new();
    // Fixed sections have schemas; user maps are preserved, including intentional deletions.
    for (key, default) in defaults.as_table() {
        if default.is_table() && doc.get(key).is_some_and(|v| !v.is_table()) {
            doc[key] = default.clone();
            warnings.push(key.to_owned());
        }
    }
    merge(doc.as_table_mut(), defaults.as_table(), false);
    canonicalize(doc);
    if let Some(rate) = doc
        .get("crosshair")
        .and_then(|s| s.get("fps"))
        .and_then(Item::as_integer)
        && rate != rate.clamp(24, 1000)
    {
        doc["crosshair"]["fps"] = value(rate.clamp(24, 1000));
    }
    // One invalid field cannot prevent independent settings from being applied.
    for _ in 0..1024 {
        match Config::parse(doc) {
            Ok(mut cfg) => {
                cfg.warnings = warnings;
                return Ok(cfg);
            }
            Err(error) => {
                let matched = doc
                    .as_table()
                    .iter()
                    .flat_map(|(section, item)| {
                        item.as_table().into_iter().flat_map(move |table| {
                            table.iter().map(move |(key, _)| format!("{section}.{key}"))
                        })
                    })
                    .filter(|field| {
                        error.strip_prefix(field).is_some_and(|rest| {
                            rest.is_empty() || rest.starts_with([':', ' ', '('])
                        })
                    })
                    .max_by_key(String::len);
                let field = matched
                    .as_deref()
                    .unwrap_or_else(|| error.split([':', ' ', '(']).next().unwrap_or_default());
                if field.starts_with("exclusions") || field == "[[exclusions]]" || field == "empty"
                {
                    // Exclusions restrict which windows may be changed. Guessing at
                    // invalid rules can silently remove those restrictions. Reject this
                    // update so callers keep their last valid configuration and the file.
                    return Err(format!(
                        "{error}: exclusion rules were preserved; correct the invalid rule / 排除规则已保留，请修正无效项"
                    ));
                }
                let Some((section, key)) = field.split_once('.') else {
                    return Err(error);
                };
                if error.contains("duplicate")
                    && let Some(table) = doc.get_mut(section).and_then(Item::as_table_mut)
                {
                    table.remove(key);
                    warnings.push(field.to_owned());
                    continue;
                }
                let replacement = defaults.get(section).and_then(|s| s.get(key)).cloned();
                if let Some(default) = replacement {
                    // Compare values only: the user's comments are kept on replacement,
                    // so the text around an already-default value still differs.
                    if semantic(doc.get(section).and_then(|s| s.get(key)))
                        == semantic(Some(&default))
                    {
                        // A removed preset can invalidate an otherwise default binding.
                        if matches!(section, "keys" | "commands") {
                            assign(&mut doc[section][key], value(""));
                        } else if section == "selection" {
                            assign(&mut doc[section][key], value("off"));
                        } else if section == "shortcuts"
                            && let Some(action) = key.strip_suffix("_button")
                        {
                            // The default button collides with another action's edited
                            // button. Turn this action off rather than rejecting the file.
                            doc[section][&format!("{action}_enabled")] = value(false);
                        } else {
                            return Err(error);
                        }
                    } else {
                        assign(&mut doc[section][key], default);
                    }
                } else if section == "presets"
                    && !error.contains("reserved")
                    && doc
                        .get(section)
                        .and_then(|table| table.get(key))
                        .and_then(Item::as_str)
                        .is_none_or(|text| text.parse::<Layout>().is_err())
                    && let Some(fallback) = defaults.get("presets").and_then(|s| s.get("5/9"))
                {
                    // A custom region has no default of its own. Keep its name, and with it
                    // every binding that refers to it, and substitute the centered region.
                    if let Some(table) = doc.get_mut(section).and_then(Item::as_table_mut) {
                        assign(
                            table.entry(key).or_insert(Item::None),
                            value(fallback.as_str().unwrap_or_default()),
                        );
                    }
                } else if let Some(table) = doc.get_mut(section).and_then(Item::as_table_mut) {
                    table.remove(key);
                } else {
                    return Err(error);
                }
                warnings.push(field.to_owned());
            }
        }
    }
    Err("Too many invalid settings / 配置错误过多".into())
}

/// Replace a value while keeping the comments and spacing written around it.
pub fn assign(item: &mut Item, replacement: Item) {
    let decor = item.as_value().map(|old| old.decor().clone());
    *item = replacement;
    if let (Some(decor), Some(new)) = (decor, item.as_value_mut()) {
        *new.decor_mut() = decor;
    }
}

fn semantic(item: Option<&Item>) -> String {
    match item {
        Some(Item::Value(v)) => v.clone().decorated("", "").to_string(),
        Some(other) => other.to_string(),
        None => "<absent>".into(),
    }
}

fn merge_edits(base: &Table, draft: &Table, disk: &mut Table) {
    let keys: std::collections::BTreeSet<_> = base
        .iter()
        .chain(draft.iter())
        .map(|(key, _)| key.to_owned())
        .collect();
    for key in keys {
        let before = base.get(&key);
        let wanted = draft.get(&key);
        if semantic(before) == semantic(wanted) {
            continue;
        }
        if let (Some(a), Some(b), Some(c)) = (
            before.and_then(Item::as_table),
            wanted.and_then(Item::as_table),
            disk.get_mut(&key).and_then(Item::as_table_mut),
        ) {
            merge_edits(a, b, c);
        } else if semantic(disk.get(&key)) == semantic(before) {
            match wanted {
                Some(item) => match disk.get_mut(&key) {
                    // Inserting over an entry would discard the comments around it.
                    Some(existing) => assign(existing, item.clone()),
                    None => {
                        disk.insert(&key, item.clone());
                    }
                },
                None => {
                    disk.remove(&key);
                }
            }
        }
    }
    // GUI renames keep the row's original position. Respect manual reordering if it changed.
    let disk_existing: Vec<_> = disk
        .iter()
        .filter(|(key, _)| base.contains_key(key))
        .map(|(key, _)| key.to_owned())
        .collect();
    let base_existing: Vec<_> = base
        .iter()
        .filter(|(key, _)| disk.contains_key(key))
        .map(|(key, _)| key.to_owned())
        .collect();
    if disk_existing == base_existing {
        let ranks: HashMap<_, _> = draft
            .iter()
            .enumerate()
            .map(|(index, (key, _))| (key.to_owned(), index))
            .collect();
        disk.sort_values_by(|a, _, b, _| {
            ranks
                .get(a.get())
                .copied()
                .unwrap_or(usize::MAX)
                .cmp(&ranks.get(b.get()).copied().unwrap_or(usize::MAX))
        });
    }
}

struct Lock(HANDLE);
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}
fn lock() -> Result<Lock, String> {
    unsafe {
        let handle = crate::security::config_mutex()?;
        if matches!(
            WaitForSingleObject(handle, 5000),
            WAIT_OBJECT_0 | WAIT_ABANDONED
        ) {
            Ok(Lock(handle))
        } else {
            CloseHandle(handle);
            Err("Config busy / 配置正忙".into())
        }
    }
}

fn write(path: &Path, text: &str, expected: Option<&[u8]>) -> io::Result<()> {
    write_before_replace(path, text, expected, || {})
}

fn write_before_replace(
    path: &Path,
    text: &str,
    expected: Option<&[u8]>,
    before_replace: impl FnOnce(),
) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::*;
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temp = path.with_extension(format!("{}.{nonce}.{seq}.tmp", std::process::id()));
    let backup = path.with_extension(format!("{}.{nonce}.{seq}.conflict.toml", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        // The early check avoids needless replacements; ReplaceFile's backup below
        // also preserves edits that arrive after this check.
        let current = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if current.as_deref() != expected {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Configuration changed during save; retry / 保存期间配置已变化，请重试",
            ));
        }
        before_replace();
        let target_name = crate::desktop::wide(path);
        let temp_name = crate::desktop::wide(&temp);
        if let Some(expected) = expected {
            let backup_name = crate::desktop::wide(&backup);
            // SAFETY: all paths remain live for the synchronous atomic replacement.
            if unsafe {
                ReplaceFileW(
                    target_name.as_ptr(),
                    temp_name.as_ptr(),
                    backup_name.as_ptr(),
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            } == 0
            {
                let error = io::Error::last_os_error();
                // Some ReplaceFile failures already moved the old target to backup.
                // Keep both recovery files and include their paths in the error.
                if backup.exists() {
                    return Err(io::Error::other(format!(
                        "Concurrent configuration edit preserved at {}; pending save at {}: {error}",
                        backup.display(),
                        temp.display()
                    )));
                }
                return Err(error);
            }
            preserve_concurrent_edit(&backup, expected)?;
        } else if unsafe {
            // MoveFileEx without REPLACE_EXISTING refuses a concurrently created target.
            MoveFileExW(
                temp_name.as_ptr(),
                target_name.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if result.is_err() && !backup.exists() {
        let _ = fs::remove_file(temp);
    }
    result
}
fn preserve_concurrent_edit(backup: &Path, expected: &[u8]) -> io::Result<()> {
    use std::{
        io::Read,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::{Foundation::GENERIC_READ, Storage::FileSystem::*};
    let conflict = || {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!(
                "Concurrent configuration edit preserved at {}; review both files / 并发修改已保存在 {}，请核对两个文件",
                backup.display(),
                backup.display()
            ),
        )
    };
    // Deny writes while comparing, including writers holding a handle to the replaced file.
    // If a writer is still active, leave its file intact and report its recovery location.
    let mut old = fs::OpenOptions::new()
        .read(true)
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .open(backup)
        .map_err(|_| conflict())?;
    let mut bytes = Vec::new();
    old.read_to_end(&mut bytes).map_err(|_| conflict())?;
    if bytes != expected {
        return Err(conflict());
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: delete the compared file by its live handle while writes and renames
    // remain denied; no path lookup can switch which version is being removed.
    if unsafe {
        SetFileInformationByHandle(
            old.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(conflict());
    }
    Ok(())
}

#[cfg(test)]
pub fn read_settings(path: &Path) -> Result<String, String> {
    crate::config_access::run(|| {
        let _lock = lock()?;
        decode(&fs::read(path).map_err(|err| crate::config_access::error(path, &err.to_string()))?)
    })?
}
pub fn reload_settings(path: &Path, original: &str) -> Result<Option<Loaded>, String> {
    crate::config_access::run(|| {
        let _lock = lock()?;
        let bytes = fs::read(path).map_err(|e| crate::config_access::error(path, &e.to_string()))?;
        let text = decode(&bytes)?;
        if text == original {
            return Ok(None);
        }
        apply_snapshot(path, bytes, text, false, None).map(Some)
    })?
}
pub fn requested_elevation(path: &Path) -> Result<bool, String> {
    crate::config_access::run(|| requested_elevation_inner(path))?
}
fn requested_elevation_inner(path: &Path) -> Result<bool, String> {
    let _lock = lock()?;
    let text = match fs::read(path) {
        Ok(bytes) => decode(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let legacy = path.with_file_name("winsizep_config");
            match fs::read(&legacy) {
                Ok(bytes) => decode(&bytes)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => help().to_owned(),
                Err(error) => return Err(crate::config_access::error(&legacy, &error.to_string())),
            }
        }
        Err(error) => return Err(crate::config_access::error(path, &error.to_string())),
    };
    let (mut doc, _) = document(&text)?;
    migrate(&mut doc)?;
    Ok(recover(&mut doc)?.elevate)
}

pub fn save_settings(path: &Path, original: &str, doc: &DocumentMut) -> Result<String, String> {
    crate::config_access::run(|| save_settings_inner(path, original, doc))?
}
fn save_settings_inner(path: &Path, original: &str, doc: &DocumentMut) -> Result<String, String> {
    Config::parse(doc)?;
    let _lock = lock()?;
    let bytes =
        fs::read(path).map_err(|err| crate::config_access::error(path, &err.to_string()))?;
    let (mut base, _) = document(original)?;
    let (mut disk, _) = document(&decode(&bytes)?)?;
    normalize_inline_tables(&mut base);
    normalize_inline_tables(&mut disk);
    merge_edits(base.as_table(), doc.as_table(), disk.as_table_mut());
    migrate(&mut disk)?;
    recover(&mut disk)?;
    let saved = disk.to_string();
    write(path, &saved, Some(&bytes))
        .map_err(|err| crate::config_access::error(path, &err.to_string()))?;
    Ok(saved)
}

pub struct Loaded {
    pub config: Config,
    pub document: DocumentMut,
    pub text: String,
    pub bytes: Vec<u8>,
    /// Why migrated or repaired values could not be stored. `text` and `bytes` then
    /// still describe the file as it is, while `config` and `document` are repaired.
    pub write_error: Option<String>,
}

pub fn load(path: &Path, edit: Option<(&Identity, Switch)>) -> Result<Config, String> {
    let loaded = load_snapshot(path, edit)?;
    if let Some(error) = loaded.write_error {
        return Err(error);
    }
    Ok(loaded.config)
}

/// All returned values describe the same read (or the same committed write), except
/// when a repair could not be stored: see `Loaded::write_error`.
pub fn load_snapshot(path: &Path, edit: Option<(&Identity, Switch)>) -> Result<Loaded, String> {
    crate::config_access::run(|| {
        let _lock = lock()?;
        let (bytes, new) = read_snapshot(path)?;
        let text = decode(&bytes)?;
        apply_snapshot(path, bytes, text, new, edit)
    })?
}

/// Compare under the same lock as repair. Failed repairs can themselves wake the
/// folder watcher by creating a temporary file beside the unchanged source.
pub fn reload_if_changed(path: &Path, previous: &[u8]) -> Result<Option<Loaded>, String> {
    crate::config_access::run(|| {
        let _lock = lock()?;
        let (bytes, new) = read_snapshot(path)?;
        if !new && bytes == previous {
            return Ok(None);
        }
        let text = decode(&bytes)?;
        apply_snapshot(path, bytes, text, new, None).map(Some)
    })?
}

fn read_snapshot(path: &Path) -> Result<(Vec<u8>, bool), String> {
    Ok(match fs::read(path) {
        Ok(bytes) => (bytes, false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let legacy = path.with_file_name("winsizep_config");
            match fs::read(&legacy) {
                Ok(bytes) => (bytes, true),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    (help().as_bytes().to_vec(), true)
                }
                Err(err) => return Err(crate::config_access::error(&legacy, &err.to_string())),
            }
        }
        Err(err) => return Err(crate::config_access::error(path, &err.to_string())),
    })
}

fn apply_snapshot(
    path: &Path,
    bytes: Vec<u8>,
    text: String,
    new: bool,
    edit: Option<(&Identity, Switch)>,
) -> Result<Loaded, String> {
    let (mut doc, repaired) = document(&text)?;
    migrate(&mut doc)?;
    let mut config = recover(&mut doc)?;
    let mut changed = new || repaired || doc.to_string() != text;
    if let Some((id, switch)) = edit {
        let matches: Vec<_> = config
            .exclusions
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.matches(id))
            .map(|(index, _)| index)
            .collect();
        let before = !matches.is_empty();
        let after = switch.value(before);
        if before != after {
            if !doc.contains_key("exclusions") {
                doc["exclusions"] = Item::ArrayOfTables(ArrayOfTables::new());
            }
            let rules = doc["exclusions"]
                .as_array_of_tables_mut()
                .ok_or("exclusions")?;
            if after {
                // Titles change with the document or tab, which would silently end the
                // exclusion. A title can still be added by hand to narrow a rule.
                let mut table = Table::new();
                table.insert("name", value(&id.name));
                table.insert("class", value(&id.class));
                rules.push(table)
            } else {
                for index in matches.into_iter().rev() {
                    rules.remove(index);
                }
            }
            changed = true;
            // Re-parsing must not drop the fields recover() restored to defaults.
            let warnings = std::mem::take(&mut config.warnings);
            let mut reparsed = Config::parse(&doc)?;
            reparsed.warnings = warnings;
            config = reparsed;
        }
    }
    let (text, bytes, write_error) = if changed {
        let repaired = doc.to_string();
        match write(path, &repaired, (!new).then_some(bytes.as_slice())) {
            Ok(()) => {
                let bytes = repaired.as_bytes().to_vec();
                (repaired, bytes, None)
            }
            // A read-only or locked file still yields a usable configuration. Failing
            // here would also retry forever: the temporary file made for the attempt
            // wakes the folder watcher again. Only a requested edit must reach the disk.
            Err(error) if !new && edit.is_none() => (
                text,
                bytes,
                Some(crate::config_access::error(path, &error.to_string())),
            ),
            Err(error) => return Err(crate::config_access::error(path, &error.to_string())),
        }
    } else {
        (text, bytes, None)
    };
    Ok(Loaded {
        config,
        document: doc,
        text,
        bytes,
        write_error,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn retired_options_are_ignored_and_missing_options_are_filled() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["tip"]["show"] = value("obsolete");
        doc["tip"]["window_format"] = value("{title}");
        doc["shortcuts"]["gesture"] = value("off");
        doc["general"]["preview"] = value(false);
        doc["general"]
            .as_table_mut()
            .unwrap()
            .remove("preview_mode");
        doc["shortcuts"]
            .as_table_mut()
            .unwrap()
            .remove("mouse_enabled");
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.preview_mode, "always");
        assert!(cfg.mouse_enabled);
        assert_eq!(doc["tip"]["show"].as_str(), Some("obsolete"));
        let fields = crate::settings::schema::fields(1, 0, &cfg, &doc);
        assert!(
            !fields
                .iter()
                .any(|f| matches!(f.key.as_str(), "show" | "window_format"))
        );
    }
    #[test]
    fn legacy_font_fallback_and_style_options_are_migrated_away() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["ui"]["font"] = value("Arial");
        doc["ui"]["font_size"] = value(16);
        doc["ui"]["font_fallbacks"] =
            value(toml_edit::Array::from_iter(["Microsoft YaHei UI", "SimSun"]));
        doc["ui"]["font_bold"] = value(true);
        doc["ui"]["font_italic"] = value(true);
        migrate(&mut doc).unwrap();
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.font, "Arial");
        assert_eq!(cfg.font_size, 16);
        for key in ["font_fallbacks", "font_bold", "font_italic"] {
            assert!(doc["ui"].get(key).is_none(), "{key} was not removed");
        }
        let ui_fields: Vec<_> = crate::settings::schema::fields(0, 0, &cfg, &doc)
            .into_iter()
            .filter(|f| f.section == "ui")
            .map(|f| f.key)
            .collect();
        assert_eq!(ui_fields, ["font", "font_size"]);
    }
    #[test]
    fn thirds_use_33_34_33_and_migrate_only_unchanged_equal_thirds() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        let area = crate::layout::Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let cfg = Config::parse(&doc).unwrap();
        for (name, expected) in [
            ("1/9", (0, 0, 33, 33)),
            ("2/9", (33, 0, 34, 33)),
            ("5/9", (33, 33, 34, 34)),
            ("9/9", (67, 67, 33, 33)),
        ] {
            let r = cfg.presets[name].resolve(area, area, area).unwrap();
            assert_eq!((r.x, r.y, r.width, r.height), expected);
        }
        let starts = ["0", "33.33333333333333", "66.66666666666667"];
        for cell in 0..9 {
            let x = if cell % 3 == 0 {
                "0".into()
            } else {
                format!("{}sw", starts[cell % 3])
            };
            let y = if cell / 3 == 0 {
                "0".into()
            } else {
                format!("{}sh", starts[cell / 3])
            };
            doc["presets"][&format!("{}/9", cell + 1)] =
                value(format!("{x}|{y}|33.33333333333333sw|33.33333333333333sh"));
        }
        let mut custom = doc.clone();
        custom["presets"]["1/9"] = value("1|2|300|400");
        let before = custom.to_string();
        migrate_equal_thirds(&mut custom);
        assert_eq!(custom.to_string(), before);
        migrate_equal_thirds(&mut doc);
        assert_eq!(doc["presets"]["5/9"].as_str(), Some("33sw|33sh|34sw|34sh"));
        doc["presets"]["Custom"] = value("1.234|2.987|50.12345sw|40.999sh");
        recover(&mut doc).unwrap();
        assert_eq!(
            doc["presets"]["Custom"].as_str(),
            Some("1.23|2.99|50.12sw|41sh")
        );
    }

    #[test]
    fn default_regions_tile_odd_work_areas_and_use_only_top_row_digits() {
        let cfg = crate::test_support::cfg();
        let area = crate::layout::Rect {
            x: -1921,
            y: -81,
            width: 1921,
            height: 1081,
        };
        for divisor in [2, 3] {
            let mut total = 0;
            for row in 0..divisor {
                let mut right = area.x;
                for column in 0..divisor {
                    let n = row * divisor + column + 1;
                    let name = format!("{n}/{}", divisor * divisor);
                    let rect = cfg.presets[&name].resolve(area, area, area).unwrap();
                    assert_eq!(rect.x, right);
                    right = rect.x + rect.width;
                    total += rect.width * rect.height;
                    if row + 1 == divisor {
                        assert_eq!(rect.y + rect.height, area.y + area.height);
                    }
                }
                assert_eq!(right, area.x + area.width);
            }
            assert_eq!(total, area.width * area.height);
        }
        for n in 1..=4 {
            assert_eq!(cfg.keys.get(&(0x30 + n)), Some(&format!("{n}/4")));
            assert!(!cfg.keys.contains_key(&(0x60 + n)));
            assert_eq!(vk(&format!("Numpad{n}")), Some(0x60 + n));
        }
        assert_eq!(cfg.keys.get(&0x47).map(String::as_str), Some("center"));
        let center = cfg.preset("G").unwrap().resolve(area, area, area).unwrap();
        assert_eq!((center.width, center.height), (1421, 821));
        assert!((center.x * 2 + center.width - (area.x * 2 + area.width)).abs() <= 1);
        assert!((center.y * 2 + center.height - (area.y * 2 + area.height)).abs() <= 1);
    }

    #[test]
    fn legacy_default_region_migration_preserves_customizations_and_numeric_bindings() {
        let legacy = r#"
[presets]
LeftTop = "0|0|50sw|50sh"
FullTop = "0|0|100sw|50sh"
RightTop = "50sw|0|50sw|50sh"
FullLeft = "0|0|50sw|100sh"
Center = "10sw|10sh|80sw|80sh"
FullRight = "50sw|0|50sw|100sh"
LeftBottom = "0|50sh|50sw|50sh"
FullBottom = "0|50sh|100sw|50sh"
RightBottom = "50sw|50sh|50sw|50sh"
Custom = "10|20|300|400"
[keys]
Q = "LeftTop"
"VK:31" = "Help"
[commands]
My = "Center"
"#;
        let mut doc: DocumentMut = legacy.parse().unwrap();
        let mut custom = doc.clone();
        custom["presets"]["LeftTop"] = value("1|2|300|400");
        let before = custom.to_string();
        migrate_default_regions(&mut custom);
        assert_eq!(custom.to_string(), before);
        migrate_default_regions(&mut doc);
        assert_eq!(doc["presets"]["Custom"].as_str(), Some("10|20|300|400"));
        assert_eq!(doc["keys"]["Q"].as_str(), Some("1/9"));
        assert_eq!(doc["keys"]["VK:31"].as_str(), Some("Help"));
        assert!(doc["keys"].get("1").is_none());
        assert_eq!(doc["keys"]["2"].as_str(), Some("2/4"));
        assert_eq!(doc["commands"]["My"].as_str(), Some("5/9"));
        assert!(doc["presets"].get("center").is_none());
        assert!(doc["keys"].get("G").is_none());
        let after = doc.to_string();
        migrate_default_regions(&mut doc);
        assert_eq!(doc.to_string(), after);
    }
    #[test]
    fn topmost_marker_defaults_preserve_old_configs_and_validate_choices() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc.as_table_mut().remove("topmost_marker");
        let cfg = recover(&mut doc).unwrap();
        assert!(cfg.topmost_marker.enabled);
        assert_eq!(cfg.topmost_marker.size, 20);
        assert_eq!(cfg.topmost_marker.position, "top-left");
        assert!(cfg.warnings.is_empty());
        for size in [16, 20, 24, 32] {
            for position in ["top-left", "bottom-left", "bottom-right"] {
                doc["topmost_marker"]["enabled"] = value(false);
                doc["topmost_marker"]["size"] = value(size);
                doc["topmost_marker"]["position"] = value(position);
                let cfg = recover(&mut doc).unwrap();
                assert!(!cfg.topmost_marker.enabled);
                assert_eq!(cfg.topmost_marker.size, size as i32);
                assert_eq!(cfg.topmost_marker.position, position);
                assert!(cfg.warnings.is_empty());
            }
        }
        doc["topmost_marker"]["size"] = value(21);
        assert!(
            Config::parse(&doc)
                .err()
                .unwrap()
                .starts_with("topmost_marker.size")
        );
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.topmost_marker.size, 20);
        assert!(!cfg.topmost_marker.enabled);
        assert_eq!(cfg.warnings, ["topmost_marker.size"]);
        doc["topmost_marker"]["position"] = value("top-right");
        assert_eq!(
            recover(&mut doc).unwrap().topmost_marker.position,
            "top-left"
        );
    }

    #[test]
    fn replacement_keeps_intervening_and_still_open_edits_recoverable() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::current_dir()
            .unwrap()
            .join("target/config-conflict-test");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        fs::write(&path, "original").unwrap();
        write(&path, "saved", Some(b"original")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"saved");
        assert!(write(&path, "stale", Some(b"original")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"saved");
        assert!(write(&path, "new", None).is_err());
        let error = write_before_replace(&path, "merged", Some(b"saved"), || {
            fs::write(&path, "external between check and replacement").unwrap();
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(fs::read(&path).unwrap(), b"merged");
        let recovered = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(".conflict.toml")
            })
            .unwrap();
        assert!(error.to_string().contains(&recovered.display().to_string()));
        assert_eq!(
            fs::read(&recovered).unwrap(),
            b"external between check and replacement"
        );
        fs::remove_file(recovered).unwrap();

        let backup = folder.join("replaced.conflict.toml");
        fs::write(&backup, "external edit").unwrap();
        let conflict = preserve_concurrent_edit(&backup, b"original").unwrap_err();
        assert!(conflict.to_string().contains(&backup.display().to_string()));
        assert_eq!(fs::read(&backup).unwrap(), b"external edit");
        fs::write(&backup, "original").unwrap();
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .share_mode(
                windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ
                    | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE
                    | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE,
            )
            .open(&backup)
            .unwrap();
        assert!(preserve_concurrent_edit(&backup, b"original").is_err());
        writer.write_all(b"late edit").unwrap();
        drop(writer);
        assert_eq!(fs::read(&backup).unwrap(), b"late edit");
        preserve_concurrent_edit(&backup, b"late edit").unwrap();
        assert!(!backup.exists());
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
    use super::*;
    #[test]
    fn crosshair_mode_preserves_custom_style_and_defaults_to_unified_yellow() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["vertical"]["width"] = value(7);
        doc["vertical"]["color"] = value("#123456");
        let cfg = Config::parse(&doc).unwrap();
        assert!(cfg.crosshair_unified);
        assert!(cfg.lines[0] == cfg.lines[1]);
        assert_eq!(
            (cfg.lines[0].color, cfg.lines[0].opacity),
            (crate::colors::colorref(0xffff3c), 204)
        );
        doc["crosshair"]["mode"] = value("custom");
        let cfg = Config::parse(&doc.to_string().parse().unwrap()).unwrap();
        assert!(!cfg.crosshair_unified);
        assert_eq!(cfg.lines[1].width, 7);
        assert_eq!(cfg.lines[1].color, crate::colors::colorref(0x123456));
        doc["crosshair"]["mode"] = value("unified");
        doc["vertical"]["width"] = value("unused");
        assert!(Config::parse(&doc).is_ok());
    }
    #[test]
    fn enabled_mouse_actions_reject_duplicate_buttons_and_preserve_old_bindings() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["shortcuts"]["move_button"] = value("middle");
        assert!(Config::parse(&doc).err().unwrap().contains("conflicts"));
        doc["shortcuts"]["center_enabled"] = value(false);
        assert!(Config::parse(&doc).is_ok());
        doc["shortcuts"]["resize_button"] = value("middle");
        assert!(Config::parse(&doc).err().unwrap().contains("conflicts"));
        doc["shortcuts"]["resize_button"] = value("right");
        doc["shortcuts"]
            .as_table_mut()
            .unwrap()
            .remove("center_enabled");
        doc["shortcuts"]
            .as_table_mut()
            .unwrap()
            .remove("center_button");
        migrate(&mut doc).unwrap();
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.move_button, Some(4));
        assert_eq!(cfg.center_button, None);
    }
    #[test]
    fn fullscreen_migration_preserves_f_bindings_and_runs_once() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["shortcuts"]
            .as_table_mut()
            .unwrap()
            .remove("center_button");
        doc["keys"].as_table_mut().unwrap().remove("F");
        migrate(&mut doc).unwrap();
        assert_eq!(doc["keys"]["F"].as_str(), Some("Fullscreen"));
        recover(&mut doc).unwrap();
        doc["keys"].as_table_mut().unwrap().remove("F");
        migrate(&mut doc).unwrap();
        assert!(doc["keys"].get("F").is_none());
        doc["shortcuts"]
            .as_table_mut()
            .unwrap()
            .remove("center_button");
        doc["keys"]["VK:46"] = value("");
        migrate(&mut doc).unwrap();
        assert!(doc["keys"].get("F").is_none());
    }
    #[test]
    fn alt_hold_delay_defaults_migrates_and_validates() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        assert_eq!(Config::parse(&doc).unwrap().alt_hold_ms, 1500);
        doc["general"].as_table_mut().unwrap().remove("alt_hold_ms");
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.alt_hold_ms, 1500);
        assert!(cfg.warnings.is_empty());
        for delay in [0, 750, 60000] {
            doc["general"]["alt_hold_ms"] = value(delay);
            assert_eq!(Config::parse(&doc).unwrap().alt_hold_ms, delay as u32);
        }
        for delay in [-1, 60001] {
            doc["general"]["alt_hold_ms"] = value(delay);
            assert!(Config::parse(&doc).is_err());
            assert_eq!(recover(&mut doc).unwrap().alt_hold_ms, 1500);
        }
    }
    #[test]
    fn both_system_tray_classes_are_excluded_without_excluding_explorer_windows() {
        let cfg = Config::parse(&help().parse().unwrap()).unwrap();
        for class in [
            "TopLevelWindowForOverflowXamlIsland",
            "NotifyIconOverflowWindow",
        ] {
            let window = Identity {
                name: "EXPLORER.EXE".into(),
                class: class.into(),
                title: "Any tray menu title".into(),
            };
            assert!(
                cfg.exclusions.iter().any(|rule| rule.matches(&window)),
                "{class}"
            );
            let other_process = Identity {
                name: "other.exe".into(),
                ..window
            };
            assert!(
                !cfg.exclusions
                    .iter()
                    .any(|rule| rule.matches(&other_process))
            );
        }
        let file_explorer = Identity {
            name: "explorer.exe".into(),
            class: "CabinetWClass".into(),
            title: String::new(),
        };
        assert!(
            !cfg.exclusions
                .iter()
                .any(|rule| rule.matches(&file_explorer))
        );
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc.as_table_mut().remove("exclusions");
        assert!(recover(&mut doc).unwrap().exclusions.is_empty());
        doc["exclusions"] = Item::ArrayOfTables(ArrayOfTables::new());
        assert!(recover(&mut doc).unwrap().exclusions.is_empty());
    }
    #[test]
    fn obsolete_fade_settings_do_not_override_shared_timing() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["keycast"]["fade_ms"] = value(1500);
        doc["mousecast"]["fade_ms"] = value(50);
        migrate(&mut doc).unwrap();
        let cfg = recover(&mut doc).unwrap();
        assert!(cfg.warnings.is_empty());
        for section in ["keycast", "mousecast"] {
            assert!(doc[section].get("fade_ms").is_none());
        }
        assert!(
            !crate::settings::schema::fields(8, 0, &cfg, &doc)
                .iter()
                .any(|field| field.key == "fade_ms")
        );
        assert_eq!(crate::cast::FADE_OUT, std::time::Duration::from_millis(400));
    }
    #[test]
    fn region_captions_follow_case_insensitive_user_bindings() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["keys"] = Item::Table(Table::new());
        doc["presets"]["FullTop"] = value("0|0|100sw|50sh");
        doc["keys"]["w"] = value("fUlLtOp");
        doc["shortcuts"]["alt"] = value("LEFT");
        doc["shortcuts"]["mouse_enabled"] = value(true);
        doc["shortcuts"]["move_button"] = value("Left");
        let cfg = Config::parse(&doc).unwrap();
        assert_eq!(cfg.alt, "left");
        assert!(cfg.mouse_enabled);
        assert_eq!(cfg.move_button, Some(1));
        let fields = crate::settings::schema::fields(4, 0, &cfg, &doc);
        assert_eq!(
            fields
                .iter()
                .find(|field| field.section == "keys" && field.key == "w")
                .unwrap()
                .label,
            "W"
        );
        assert_eq!(cfg.region_caption("FULLTOP"), "FullTop\n[ W ]");
        assert_eq!(cfg.region_caption("5/9"), "5/9");
        assert_eq!(shortcut_name("iNsErT"), "Insert");
        assert_eq!(shortcut_name("f12"), "F12");
        assert_eq!(shortcut_name("vk:57"), "W");
        doc["keys"].as_table_mut().unwrap().remove("w");
        doc["keys"]["f12"] = value("FULLTOP");
        doc["keys"]["insert"] = value("FullTop");
        let cfg = Config::parse(&doc).unwrap();
        assert_eq!(cfg.region_caption("FullTop"), "FullTop\n[ Insert ] [ F12 ]");
        doc["keys"]["F12"] = value("5/9");
        assert!(Config::parse(&doc).is_err());
    }
    #[test]
    fn side_button_setting_defaults_to_swapped_and_migrates_size_only_once() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        assert!(Config::parse(&doc).unwrap().mousecast.swap_side_buttons);
        doc["mousecast"]
            .as_table_mut()
            .unwrap()
            .remove("swap_side_buttons");
        doc["mousecast"]["radius"] = value(14);
        migrate(&mut doc).unwrap();
        assert_eq!(doc["mousecast"]["radius"].as_integer(), Some(9));
        assert_eq!(doc["mousecast"]["swap_side_buttons"].as_bool(), Some(true));
        doc["mousecast"]["swap_side_buttons"] = value(false);
        migrate(&mut doc).unwrap();
        let cfg = Config::parse(&doc).unwrap();
        assert_eq!(cfg.mousecast.radius, 9);
        assert!(!cfg.mousecast.swap_side_buttons);
    }
    #[test]
    fn old_mouse_animation_settings_migrate_once_to_compact_shapes() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["mousecast"]
            .as_table_mut()
            .unwrap()
            .remove("swap_side_buttons");
        doc["mousecast"]["radius"] = value(28);
        doc["mousecast"]["duration_ms"] = value(450);
        doc["mousecast"]["fade_ms"] = value(250);
        doc["mousecast"]["ring_width"] = value(3);
        doc["mousecast"]["font"] = value("Arial");
        migrate(&mut doc).unwrap();
        assert_eq!(doc["mousecast"]["radius"].as_integer(), Some(9));
        for key in ["duration_ms", "fade_ms", "ring_width", "font"] {
            assert!(doc["mousecast"].get(key).is_none());
        }
        migrate(&mut doc).unwrap();
        assert_eq!(doc["mousecast"]["radius"].as_integer(), Some(9));
        Config::parse(&doc).unwrap();
    }
    #[test]
    fn annotation_migration_preserves_existing_shortcuts_and_runs_once() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc.as_table_mut().remove("mousecast");
        doc.as_table_mut().remove("keycast");
        doc["keys"].as_table_mut().unwrap().remove("M");
        doc["keys"].as_table_mut().unwrap().remove("K");
        doc["keys"]["VK:4D"] = value("Help");
        migrate(&mut doc).unwrap();
        assert!(doc["keys"].get("M").is_none());
        assert_eq!(doc["keys"]["VK:4D"].as_str(), Some("Help"));
        assert_eq!(doc["keys"]["K"].as_str(), Some("KeyCast"));
        recover(&mut doc).unwrap();
        doc["keys"].as_table_mut().unwrap().remove("K");
        migrate(&mut doc).unwrap();
        assert!(doc["keys"].get("K").is_none());
        doc.as_table_mut().remove("mousecast");
        doc.as_table_mut().remove("keycast");
        doc["keys"] = Item::Table(Table::new());
        migrate(&mut doc).unwrap();
        assert!(doc["keys"].as_table().unwrap().is_empty());
    }
    #[test]
    fn invalid_annotation_fields_recover_without_losing_independent_styles() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["mousecast"]["radius"] = value(-1);
        doc["keycast"]["font_size"] = value(32);
        doc["keycast"]["history"] = value(999);
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.mousecast.radius, 15);
        assert_eq!(cfg.keycast.font_size, 32);
        assert_eq!(cfg.keycast.history, 4);
        assert!(cfg.warnings.iter().any(|w| w.contains("mousecast.radius")));
        assert!(cfg.warnings.iter().any(|w| w.contains("keycast.history")));
    }
    #[test]
    fn help_omits_disabled_mouse_actions_and_uses_readable_key_names() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["general"]["language"] = value("en");
        doc["shortcuts"]["mouse_enabled"] = value(false);
        doc["keys"]["F12"] = value("Help");
        doc["keys"]["Insert"] = value("Version");
        doc["keys"]["Comma"] = value("Help");
        let text = Config::parse(&doc).unwrap().help_text();
        assert!(!text.contains("drag =") && !text.contains("right click"));
        for key in ["F12", "Insert", ","] {
            assert!(text.contains(&format!("Alt + {key} =")));
        }
        doc["keys"]["O"] = value("Opacity");
        assert!(Config::parse(&doc).unwrap().help_text().contains("Alt + O = set window opacity"));
        doc["general"]["language"] = value("zh-CN");
        assert!(Config::parse(&doc).unwrap().help_text().contains("Alt + O = 设置窗口不透明度"));
    }
    #[test]
    fn help_groups_regions_in_keyboard_order_then_crosshair_then_other_actions() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["general"]["language"] = value("en");
        let text = Config::parse(&doc).unwrap().help_text();
        assert!(
            text.contains(concat!(
                "Q\tW\tE\t\t\t1/9\t2/9\t3/9\n",
                "A\tS\tD\tG\t->\t4/9\t5/9\t6/9\tcenter\n",
                "Z\tX\tC\t\t\t7/9\t8/9\t9/9\n\n",
                "L toggle crosshair;  = both axes;  \\ vertical;  - horizontal\n",
                "Alt + M = mouse annotations;  Alt + K = keyboard annotations\n\n",
            )),
            "{text}"
        );
        assert!(text.find("horizontal\n").unwrap() < text.find("Alt + H = help").unwrap());
        assert!(!text.contains("Alt + Q =") && !text.contains("Alt + L ="));
    }
    #[test]
    fn help_sections_have_consistent_spacing_and_localized_punctuation() {
        for language in ["en", "zh-CN"] {
            let mut doc = help().parse::<DocumentMut>().unwrap();
            doc["general"]["language"] = value(language);
            let text = Config::parse(&doc).unwrap().help_text();
            let sections: Vec<_> = text.split("\n\n").collect();
            assert_eq!(sections.len(), 6, "{text}");
            assert!(sections.iter().all(|section| !section.is_empty()
                && !section.starts_with('\n')
                && !section.ends_with('\n')));
            assert_eq!(sections[3].lines().count(), 2);
            let casts = sections[3].lines().nth(1).unwrap();
            assert!(casts.contains("Alt + M =") && casts.contains("Alt + K ="));
            assert_eq!(text.matches("Alt + M =").count(), 1);
            assert_eq!(text.matches("Alt + K =").count(), 1);
            assert!(!sections[3].contains([':', '：']));
            if language == "zh-CN" {
                assert!(sections[3].contains("L 显示或隐藏十字线；= 双线；\\ 竖线；- 横线"));
                assert!(sections[5].starts_with("内置别名：\n"));
                assert!(!text.contains([':', ';', ',', '(', ')']));
            } else {
                assert!(
                    sections[3]
                        .contains("L toggle crosshair;  = both axes;  \\ vertical;  - horizontal")
                );
                assert!(sections[5].starts_with("Aliases:\n"));
                assert!(!text.contains(['：', '；', '，', '（', '）', '、']));
            }
            doc["shortcuts"]["mouse_enabled"] = value(false);
            doc["keys"] = Item::Table(Table::new());
            let text = Config::parse(&doc).unwrap().help_text();
            assert_eq!(text.split("\n\n").count(), 3);
            assert!(!text.contains("\n\n\n"));
        }
    }
    #[test]
    fn help_includes_all_five_keyboard_rows_and_unusual_region_keys_once() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["keys"] = Item::Table(Table::new());
        for key in [
            "F12", "F2", "0", "1", "Grave", "Equal", "P", "Q", "Quote", "A", "Slash", "Z", "Insert",
        ] {
            doc["keys"][key] = value("5/9");
        }
        let text = Config::parse(&doc).unwrap().help_text();
        let rows: Vec<_> = text.lines().filter(|line| line.contains('\t')).collect();
        assert_eq!(rows.len(), 5);
        for (row, expected) in
            rows.iter()
                .zip(["F2\tF12\t", "`\t1\t0\t=\t", "Q\tP\t", "A\t'\t", "Z\t/\t"])
        {
            assert!(row.starts_with(expected), "{row}");
        }
        assert_eq!(text.matches("Alt + Insert = 5/9").count(), 1);
        doc["keys"] = Item::Table(Table::new());
        assert!(!Config::parse(&doc).unwrap().help_text().contains('\t'));
    }
    #[test]
    fn console_help_aligns_wide_region_names_without_widening_key_columns() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["presets"]["左上角区域名称"] = value("0|0|100|100");
        doc["keys"]["Q"] = value("左上角区域名称");
        let text = Config::parse(&doc).unwrap().console_help_text();
        assert!(!text.contains('\t'));
        let rows: Vec<_> = text
            .lines()
            .filter(|line| {
                line.starts_with("Q  W  E")
                    || line.starts_with("A  S  D")
                    || line.starts_with("Z  X  C")
            })
            .collect();
        assert_eq!(rows.len(), 3);
        for names in [
            ["左上角区域名称", "4/9", "7/9"],
            ["2/9", "5/9", "8/9"],
            ["3/9", "6/9", "9/9"],
        ] {
            let starts: Vec<_> = rows
                .iter()
                .zip(names)
                .map(|(row, name)| row[..row.find(name).unwrap()].width())
                .collect();
            assert_eq!(starts[0], starts[1]);
            assert_eq!(starts[0], starts[2]);
        }
    }
    #[test]
    fn system_and_internal_keys_cannot_be_bound_even_by_virtual_key_code() {
        for key in [
            "Tab", "F4", "Space", "Esc", "VK:09", "VK:0D", "VK:10", "VK:11", "VK:12", "VK:1B",
            "VK:20", "VK:21", "VK:22", "VK:23", "VK:24", "VK:25", "VK:26", "VK:27", "VK:28",
            "VK:2C", "VK:5B", "VK:5C", "VK:73", "VK:A0", "VK:A1", "VK:A2", "VK:A3", "VK:A4",
            "VK:A5", "VK:E5", "VK:E7",
        ] {
            let mut doc = help().parse::<DocumentMut>().unwrap();
            doc["keys"][key] = value("Help");
            let error = Config::parse(&doc)
                .err()
                .unwrap_or_else(|| panic!("accepted {key}"));
            assert!(error.starts_with(&format!("keys.{key}:")), "{error}");
        }
        let mut doc = help().parse::<DocumentMut>().unwrap();
        for key in [
            "F1",
            "F12",
            "F24",
            "Insert",
            "VK:60",
            "LeftBracket",
            "RightBracket",
            "Quote",
        ] {
            doc["keys"][key] = value("Help");
        }
        assert!(Config::parse(&doc).is_ok());
    }
    #[test]
    fn command_conflicts_are_rejected_without_rewriting_the_document() {
        for (key, target) in [
            ("Help", "Quit"),
            ("Pin", "Quit"),
            ("1/9", "Help"),
            ("reboot", "Restart"),
            (" Cross ", "Help"),
        ] {
            let mut doc = help().parse::<DocumentMut>().unwrap();
            doc["commands"][key] = value(target);
            let before = doc.to_string();
            assert!(Config::parse(&doc).is_err(), "{key}");
            assert!(recover(&mut doc).is_err(), "{key}");
            assert_eq!(doc.to_string(), before);
        }
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["commands"]["Help"] = value("Help");
        doc["commands"][" My Command "] = value("5/9");
        let cfg = Config::parse(&doc).unwrap();
        assert_eq!(cfg.action("MY COMMAND"), "5/9");
        assert_eq!(cfg.action("Pin"), "top");
    }
    #[test]
    fn normalized_names_and_disabled_key_aliases_cannot_hide_duplicates() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["presets"][" ５/９ "] = value("0|0|100|100");
        assert!(
            Config::parse(&doc)
                .err()
                .unwrap()
                .contains("duplicate name")
        );
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["keys"]["Q"] = value("");
        doc["keys"]["VK:51"] = value("5/9");
        assert!(Config::parse(&doc).err().unwrap().contains("duplicate key"));
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["presets"]["大区域"] = value("0|0|100|100");
        doc["keys"]["Q"] = value("大区域");
        assert!(Config::parse(&doc).unwrap().help_text().contains("大区域"));
        for name in ["", "   ", " Escape ", "Ｅｓｃ", "two\nlines", "a\tb"] {
            let mut doc = help().parse::<DocumentMut>().unwrap();
            doc["presets"][name] = value("0|0|100|100");
            assert!(Config::parse(&doc).is_err(), "{name:?}");
        }
    }
    #[test]
    fn built_in_actions_and_aliases_cannot_be_reinterpreted_as_presets() {
        for name in ACTIONS
            .iter()
            .copied()
            .chain(ALIASES.iter().map(|(alias, _)| *alias))
            .chain([" Quit ", "Ｑｕｉｔ"])
        {
            let mut doc = help().parse::<DocumentMut>().unwrap();
            doc["presets"][name] = value("0|0|100|100");
            doc["keys"]["Q"] = value(name);
            assert!(
                Config::parse(&doc)
                    .err()
                    .unwrap()
                    .contains("reserved action name")
            );
            assert!(recover(&mut doc).is_err());
            assert!(doc["presets"].get(name).is_some());
            assert_eq!(doc["keys"]["Q"].as_str(), Some(name));
        }
    }
    #[test]
    fn unchanged_failed_repair_does_not_retry_until_explicit_reload() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::temp_dir().join(format!("winsizep-repair-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        fs::write(&path, help().replacen("fps = 30", "fps = 'bad'", 1)).unwrap();
        let reader = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let first = load_snapshot(&path, None).unwrap();
        assert!(first.write_error.is_some());
        drop(reader);
        assert!(reload_if_changed(&path, &first.bytes).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), first.bytes);
        let repaired = load_snapshot(&path, None).unwrap();
        assert!(repaired.write_error.is_none());
        assert_ne!(repaired.bytes, first.bytes);
        assert!(reload_if_changed(&path, &first.bytes).unwrap().is_some());
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn snapshot_keeps_the_version_that_was_actually_parsed() {
        let folder = std::env::temp_dir().join(format!("winsizep-snapshot-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        fs::write(&path, encode(help())).unwrap();
        let first = load_snapshot(&path, None).unwrap();
        let mut newer = first.document.clone();
        newer["crosshair"]["fps"] = value(120);
        fs::write(&path, newer.to_string()).unwrap();
        assert_eq!(
            write(&path, "unmerged", Some(&first.bytes))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(first.config.fps, 30.0);
        assert_eq!(decode(&first.bytes).unwrap(), first.text);
        assert_ne!(first.bytes, fs::read(&path).unwrap());
        let second = load_snapshot(&path, None).unwrap();
        assert_eq!(second.config.fps, 120.0);
        assert_eq!(second.document["crosshair"]["fps"].as_integer(), Some(120));
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn invalid_exclusion_never_removes_valid_protection() {
        for invalid in ["name = 123", "class = false", "title = []", ""] {
            let source = format!(
                "{}\n[[exclusions]]\nname = 'protected.exe'\n[[exclusions]]\n{invalid}\n",
                help()
            );
            let mut doc = source.parse::<DocumentMut>().unwrap();
            let before = doc["exclusions"].to_string();
            assert!(recover(&mut doc).is_err());
            assert_eq!(doc["exclusions"].to_string(), before);
        }
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["exclusions"] = value("invalid");
        assert!(recover(&mut doc).is_err());
        assert_eq!(doc["exclusions"].as_str(), Some("invalid"));
    }
    #[test]
    fn malformed_migration_destination_returns_an_error_without_changing_input() {
        for key in ["alt", "gesture"] {
            for malformed in [
                value(123),
                value("left"),
                value(false),
                value(toml_edit::Array::new()),
            ] {
                let mut doc = help().parse::<DocumentMut>().unwrap();
                doc["general"][key] = value("left");
                doc["shortcuts"] = malformed;
                let original = doc.to_string();
                assert!(migrate(&mut doc).unwrap_err().starts_with("shortcuts:"));
                assert_eq!(doc.to_string(), original);
            }
        }
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc.as_table_mut().remove("shortcuts");
        doc["general"]["alt"] = value("right");
        migrate(&mut doc).unwrap();
        assert_eq!(recover(&mut doc).unwrap().alt, "right");
    }
    #[test]
    fn new_defaults_and_migration_do_not_override_later_user_edits() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        assert_eq!(Config::parse(&doc).unwrap().font_size, 12);
        assert_eq!(doc["keys"]["L"].as_str(), Some("Guide"));
        assert_eq!(doc["keys"]["G"].as_str(), Some("center"));
        assert!(doc["commands"].get("ASDF").is_none());
        doc["outline"]
            .as_table_mut()
            .unwrap()
            .remove("fill_opacity");
        doc["outline"]["highlight_opacity"] = value(255);
        doc["tip"]["font_size"] = value(16);
        migrate(&mut doc).unwrap();
        assert_eq!(doc["outline"]["fill_opacity"].as_integer(), Some(48));
        doc["tip"]["font_size"] = value(16);
        doc["outline"]["fill_opacity"] = value(255);
        migrate(&mut doc).unwrap();
        assert_eq!(doc["tip"]["font_size"].as_integer(), Some(16));
        assert_eq!(doc["outline"]["fill_opacity"].as_integer(), Some(255));
    }
    #[test]
    fn new_help_default_is_h_but_migration_preserves_explicit_f1() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        assert_eq!(
            Config::parse(&doc)
                .unwrap()
                .keys
                .get(&u32::from(b'H'))
                .map(String::as_str),
            Some("help")
        );
        doc["keys"].as_table_mut().unwrap().remove("H");
        doc["keys"]["F1"] = value("Help");
        migrate(&mut doc).unwrap();
        assert_eq!(doc["keys"]["F1"].as_str(), Some("Help"));
        assert!(doc["keys"].get("H").is_none());
        migrate(&mut doc).unwrap();
        assert_eq!(doc["keys"]["F1"].as_str(), Some("Help"));
        assert!(doc["keys"].get("H").is_none());
        doc["keys"]["H"] = value("Horizontal");
        doc["keys"]["F1"] = value("Help");
        migrate(&mut doc).unwrap();
        assert_eq!(doc["keys"]["H"].as_str(), Some("Horizontal"));
        assert_eq!(doc["keys"]["F1"].as_str(), Some("Help"));
    }

    #[test]
    fn accepts_utf8_and_old_unicode_configs() {
        let text = "[tip]\nfont = \"微软雅黑\"\n";
        assert_eq!(decode(text.as_bytes()).unwrap(), text);
        assert_eq!(decode(&encode(text)).unwrap(), text);
        assert!(decode(&[255, 254, 1]).is_err());
    }

    #[test]
    fn repairs_syntax_without_touching_string_or_comment_punctuation() {
        let text = "【tip】\nfont ： “微软雅黑”\nwindow_format = \"中文，。‘’【】\" # 注释：，\n";
        let (doc, repaired) = document(text).unwrap();
        assert!(repaired);
        assert_eq!(doc["tip"]["font"].as_str(), Some("微软雅黑"));
        assert_eq!(doc["tip"]["window_format"].as_str(), Some("中文，。‘’【】"));
        assert!(doc.to_string().contains("# 注释：，"));
        assert!(repair_punctuation(text).contains("# 注释：，"));
        let valid = "[tip]\nfont = '“微软雅黑”'\n";
        assert!(!document(valid).unwrap().1);
    }

    #[test]
    fn invalid_field_falls_back_without_discarding_other_edits() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["ui"]["font_size"] = value(-2);
        doc["general"]["autostart"] = value(true);
        doc["crosshair"]["fps"] = value(2000);
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.font_size, 12);
        assert!(cfg.autostart);
        assert_eq!(cfg.fps, 1000.0);
        assert_eq!(cfg.warnings, ["ui.font_size"]);
        doc["crosshair"]["fps"] = value(59.94);
        assert_eq!(recover(&mut doc).unwrap().fps, 30.0);
    }

    #[test]
    fn disk_wins_only_conflicting_fields_and_preserves_deletions() {
        let base = "[tip]\nfont_size = 16\nshow = 'window'\n[commands]\nCustom = 'Help'\n"
            .parse::<DocumentMut>()
            .unwrap();
        let mut draft = base.clone();
        draft["tip"]["font_size"] = value(20);
        draft["tip"]["show"] = value("time");
        draft["commands"]["Custom"] = value("Version");
        let mut disk = base.clone();
        disk["tip"]["font_size"] = value(24);
        disk["commands"].as_table_mut().unwrap().remove("Custom");
        merge_edits(base.as_table(), draft.as_table(), disk.as_table_mut());
        assert_eq!(disk["tip"]["font_size"].as_integer(), Some(24));
        assert_eq!(disk["tip"]["show"].as_str(), Some("time"));
        assert!(disk["commands"].get("Custom").is_none());
    }
    #[test]
    fn merging_renames_preserves_positions_and_manual_order() {
        let base = "[keys]\nQ='1/9'\nG='Guide'\nH='Help'\n"
            .parse::<DocumentMut>()
            .unwrap();
        let draft = "[keys]\nQ='1/9'\nF12='Guide'\nH='Help'\n"
            .parse::<DocumentMut>()
            .unwrap();
        let mut disk = base.clone();
        merge_edits(base.as_table(), draft.as_table(), disk.as_table_mut());
        assert_eq!(
            disk["keys"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            ["Q", "F12", "H"]
        );
        let mut reordered = "[keys]\nH='Help'\nG='Guide'\nQ='1/9'\n"
            .parse::<DocumentMut>()
            .unwrap();
        let mut draft = base.clone();
        draft["keys"]["Q"] = value("5/9");
        merge_edits(base.as_table(), draft.as_table(), reordered.as_table_mut());
        assert_eq!(
            reordered["keys"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            ["H", "G", "Q"]
        );
    }

    #[test]
    fn removed_presets_are_not_readded_and_escape_is_reserved() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["presets"].as_table_mut().unwrap().remove("5/9");
        doc["presets"].as_table_mut().unwrap().remove("center");
        doc["keys"].as_table_mut().unwrap().remove("G");
        doc["keys"]["Esc"] = value("Help");
        doc["presets"]["Escape"] = value("0|0|100sw|100sh");
        migrate(&mut doc).unwrap();
        let cfg = recover(&mut doc).unwrap();
        assert!(!cfg.presets.contains_key("5/9"));
        assert!(!cfg.presets.contains_key("center"));
        assert!(!cfg.keys.contains_key(&0x47));
        assert!(!cfg.presets.contains_key("escape"));
        assert!(!cfg.keys.contains_key(&27));
        assert_eq!(vk("vk:1B"), None);
    }
    #[test]
    fn recovery_handles_names_with_spaces_and_normalizes_action_spelling() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["presets"]["My Region"] = value("broken");
        doc["keys"]["P"] = value("tOP");
        doc["keys"]["F9"] = value("My Region");
        let cfg = recover(&mut doc).unwrap();
        // The broken region keeps its name and bindings and takes the centered default.
        assert!(cfg.presets["my region"] == cfg.presets["5/9"]);
        assert_eq!(doc["keys"]["F9"].as_str(), Some("My Region"));
        assert_eq!(doc["keys"]["P"].as_str(), Some("Top"));
        assert_eq!(cfg.warnings, ["presets.My Region"]);
    }
    #[test]
    fn default_button_conflict_disables_that_action_instead_of_rejecting_the_file() {
        let mut doc = help().parse::<DocumentMut>().unwrap();
        doc["shortcuts"]["move_button"] = value("middle");
        let cfg = recover(&mut doc).unwrap();
        assert_eq!(cfg.move_button, Some(4));
        assert_eq!(cfg.center_button, None);
        assert_eq!(cfg.warnings, ["shortcuts.center_button"]);
    }
    #[test]
    fn edited_and_recovered_values_keep_their_comments() {
        let folder = std::env::temp_dir().join(format!("winsizep-decor-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        let original = help().replace("duration_ms = 3000", "# 上方注释\nduration_ms = 3000");
        assert!(original.contains("# 上方注释"));
        fs::write(&path, &original).unwrap();
        let loaded = load_snapshot(&path, None).unwrap();
        let mut draft = loaded.document;
        assign(&mut draft["tip"]["duration_ms"], value(4000));
        assign(&mut draft["general"]["alt_hold_ms"], value(900));
        let saved = save_settings(&path, &loaded.text, &draft)
            .unwrap()
            .replace("\r\n", "\n");
        assert!(
            saved.contains("# 上方注释\nduration_ms = 4000 # Starts when"),
            "{saved}"
        );
        assert!(saved.contains("alt_hold_ms = 900 # Hold Alt"), "{saved}");
        // Recovery replaces only the value as well.
        let broken = saved.replace(
            "alt_hold_ms = 900 # Hold Alt",
            "alt_hold_ms = -1 # 用户注释",
        );
        fs::write(&path, &broken).unwrap();
        let loaded = load_snapshot(&path, None).unwrap();
        assert_eq!(loaded.config.warnings, ["general.alt_hold_ms"]);
        assert!(
            loaded.text.contains("alt_hold_ms = 1500 # 用户注释"),
            "{}",
            loaded.text
        );
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn parsing_preserves_comments_hashes_and_multiline_strings() {
        let source = "# 旧注释\n[tip]\nwindow_format = '''中文 # 注释不是注释\n下一行''' # 删除\nfont = \"SystemFont\" # English\n";
        let (doc, _) = document(source).unwrap();
        assert_eq!(
            doc["tip"]["window_format"].as_str(),
            Some("中文 # 注释不是注释\n下一行")
        );
        assert!(doc.to_string().contains("# English"));
        assert_eq!(doc.to_string(), source);
    }
    #[test]
    fn saving_an_unrelated_setting_preserves_tabs_and_unicode_comments() {
        let folder = std::env::temp_dir().join(format!("winsizep-preserve-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        let original = format!(
            "{}\n# 保留用户说明\n[[exclusions]]\ntitle = 'before\tafter'\n",
            help()
        );
        fs::write(&path, &original).unwrap();
        let loaded = load_snapshot(&path, None).unwrap();
        assert_eq!(
            loaded.text.replace("\r\n", "\n"),
            original.replace("\r\n", "\n")
        );
        let mut draft = loaded.document;
        draft["general"]["preview_mode"] = value("off");
        let saved = save_settings(&path, &original, &draft).unwrap();
        assert!(saved.contains("# 保留用户说明"));
        assert!(saved.contains("'before\tafter'"));
        assert_eq!(
            load(&path, None).unwrap().exclusions.last().unwrap().title,
            "before\tafter"
        );
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn inline_table_sections_migrate_and_recover_without_panicking_or_losing_values() {
        let source = concat!(
            "general = { elevate = true, language = 'zh-CN' }\n",
            "outline = { highlight_opacity = 99 }\n",
            "tip = { font_size = 16, duration_ms = 5000 }\n",
        );
        let (mut doc, _) = document(source).unwrap();
        migrate(&mut doc).unwrap();
        let cfg = recover(&mut doc).unwrap();
        assert!(cfg.elevate);
        assert!(cfg.zh);
        assert_eq!(cfg.duration, 5000);
        assert_eq!(cfg.highlight_opacity, 99);
        assert!(cfg.help_text().contains("Alt + F = 最大化窗口"));
    }
}
