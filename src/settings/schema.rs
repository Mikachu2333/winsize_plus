use crate::config::{self, Config};
use toml_edit::DocumentMut;

pub const TABS: [(&str, &str); 9] = [
    ("General", "通用"),
    ("Tips", "提示框"),
    ("Screen regions", "屏幕分区"),
    ("Region outlines", "标识框线"),
    ("Shortcuts and commands", "快捷键与命令"),
    ("Crosshair", "十字线"),
    ("Window actions", "窗口操作"),
    ("Mouse annotations", "鼠标标注"),
    ("Keyboard annotations", "键盘标注"),
];
#[derive(Clone)]
pub enum Kind {
    Bool,
    Number,
    Text,
    Choice(Vec<(String, String)>),
    Font,
    Fallbacks,
    Color(ColorChannels),
    Mapping,
    Add,
    OpenConfig,
    Preview,
    Note,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorChannels {
    Rgb,
    Rgba,
}
impl ColorChannels {
    pub fn count(self) -> usize {
        match self {
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Rgba => "RGBA",
        }
    }
}
#[derive(Clone)]
pub struct Field {
    pub section: String,
    pub key: String,
    pub label: String,
    pub hint: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceContext {
    Language,
    AltSide,
    MouseButton,
    Theme,
    PreviewMode,
    Font,
    Action,
    Position,
}

pub fn option(cfg: &Config, context: ChoiceContext, value: &str) -> String {
    use ChoiceContext::*;
    let normalized = value.to_ascii_lowercase();
    let (en, zh) = match (context, normalized.as_str()) {
        (Language, "auto") => ("System language", "跟随系统"),
        (Language, "zh-cn") => ("简体中文", "简体中文"),
        (Language, "en") => ("English", "English"),
        (AltSide, "left") => ("Left Alt", "左 Alt"),
        (AltSide, "right") => ("Right Alt", "右 Alt"),
        (AltSide, "both") => ("Either Alt", "两侧 Alt 均可"),
        (AltSide, "off") => ("Disabled", "关闭"),
        (MouseButton, "left") => ("Left button", "左键"),
        (MouseButton, "right") => ("Right button", "右键"),
        (MouseButton, "middle") => ("Middle button", "中键"),
        (MouseButton, "x1") => ("Side button 1", "侧键 1"),
        (MouseButton, "x2") => ("Side button 2", "侧键 2"),
        (MouseButton, "off") => ("Disabled", "关闭"),
        (PreviewMode, "always") => ("Show all after activation", "激活后显示全部"),
        (PreviewMode, "selected") => ("Show after cumulative selection", "累计选择后显示"),
        (PreviewMode, "off") => ("Hide throughout the session", "不显示框线"),
        (Theme, "system") => ("System theme", "跟随系统"),
        (Theme, "light") => ("Light", "明亮"),
        (Theme, "dark") => ("Dark", "黑暗"),
        (Font, "systemfont") => ("System UI font", "系统默认 UI 字体"),
        (Action, "top") => ("Toggle always on top", "置顶 / 取消置顶"),
        (Action, "centerwindow") => ("Center on pointer's monitor", "在鼠标所在屏幕居中"),
        (Action, "fullscreen") => ("Maximize window", "最大化窗口（不可用时填满工作区）"),
        (Action, "ignore") => ("Exclude window", "忽略窗口"),
        (Action, "help") => ("Show help", "显示帮助"),
        (Action, "version") => ("Show version", "显示版本"),
        (Action, "command") => ("Enter command", "输入指令"),
        (Action, "restart") => ("Restart", "重启"),
        (Action, "quit") => ("Exit", "退出"),
        (Action, "time") => ("Show time", "显示时间"),
        (Action, "monitor") => ("Show monitor number", "显示屏幕编号"),
        (Action, "guide" | "cross") => ("Toggle crosshair", "显示 / 隐藏十字线"),
        (Action, "horizontal") => ("Horizontal crosshair", "水平十字线"),
        (Action, "vertical") => ("Vertical crosshair", "垂直十字线"),
        (Action, "borders") => ("Start region selection", "开始分区选择"),
        (Action, "reload") => ("Reload configuration", "重载配置"),
        (Action, "settings") => ("Open settings", "打开设置"),
        (Action, "mousecast") => ("Toggle mouse annotations", "开启 / 关闭鼠标标注"),
        (Action, "keycast") => ("Toggle keyboard annotations", "开启 / 关闭键盘标注"),
        (Position, "bottom-left") => ("Bottom left", "左下"),
        (Position, "bottom-right") => ("Bottom right", "右下"),
        (Position, "top-left") => ("Top left", "左上"),
        (Position, "top-right") => ("Top right", "右上"),
        _ => (value, value),
    };
    cfg.tr(en, zh).to_owned()
}
fn choices(cfg: &Config, context: ChoiceContext, values: &[&str]) -> Kind {
    Kind::Choice(
        values
            .iter()
            .map(|value| (value.to_string(), option(cfg, context, value)))
            .collect(),
    )
}
fn describe(section: &str, key: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    if section == "mousecast" && key == "opacity" {
        return (
            "Opacity",
            "不透明度",
            "96–224. Accent-derived colors adapt to light and dark themes; shapes stay translucent.",
            "96–224。主题派生色适配明暗模式，图形保持半透明并可辨认。",
        );
    }
    if matches!(section, "mousecast" | "keycast") {
        return match key {
            "enabled" => (
                "Enable on startup",
                "启动时启用",
                "Hotkeys toggle the current session; this setting controls the initial state.",
                "快捷键切换本次运行的状态；此设置决定启动时的初始状态。",
            ),
            "swap_side_buttons" => (
                "Swap upper/lower side buttons",
                "对调上下侧键显示",
                "Enabled by default: X1 appears below X2. Turn off to restore X1 above X2; button actions do not change.",
                "默认开启：X1 显示在 X2 下方。关闭后恢复 X1 在上、X2 在下；实际按键功能不变。",
            ),
            "duration_ms" => (
                "Display duration (ms)",
                "显示时长（毫秒）",
                "Keep each annotation visible for 100–10000 ms before the shared 400 ms fade.",
                "每次标注保持 100–10000 毫秒，再统一用 400 毫秒淡出。",
            ),
            "radius" => (
                "Shape radius",
                "图形半径",
                "4–64 logical pixels, scaled per monitor. All shapes and offsets use this size.",
                "4–64 逻辑像素，按屏幕 DPI 缩放。所有图形及相对位置按比例调整。",
            ),
            "background" => (
                "Background",
                "背景颜色",
                "Annotation label background.",
                "标注标签的背景颜色。",
            ),
            "foreground" => (
                "Text color",
                "文字颜色",
                "Annotation label text.",
                "标注标签的文字颜色。",
            ),
            "opacity" => (
                "Opacity",
                "不透明度",
                "32–255; affects the label and click indicator.",
                "32–255，作用于标签及点击指示。",
            ),
            "font" => (
                "Font",
                "字体",
                "SystemFont uses the Windows UI font.",
                "SystemFont 使用 Windows 界面字体。",
            ),
            "font_size" => (
                "Font size (pt)",
                "字号（磅）",
                "6–72 points, scaled per monitor.",
                "6–72 磅，按屏幕 DPI 缩放。",
            ),
            "history" => (
                "Visible keystrokes",
                "显示条数",
                "1–8 labels; identical consecutive keys show a repeat count.",
                "1–8 条；连续相同按键显示重复次数。",
            ),
            "position" => (
                "Position",
                "显示位置",
                "Corner of the monitor containing the pointer when a key is pressed.",
                "按键时鼠标所在显示器的指定角落。",
            ),
            _ => (
                "Setting",
                "设置项",
                "Changes apply automatically.",
                "更改自动应用。",
            ),
        };
    }
    match (section, key) {
        ("topmost_marker", "enabled") => (
            "Show always-on-top marker",
            "显示置顶标识",
            "Yellow square with the configured always-on-top shortcut letter.",
            "黄底黑字方框，显示当前设置的置顶快捷键字母。",
        ),
        ("topmost_marker", "size") => (
            "Marker size",
            "标识大小",
            "16, 20, 24 or 32 pixels; default 20.",
            "16、20、24 或 32 像素，默认 20。",
        ),
        ("topmost_marker", "position") => (
            "Marker position",
            "标识位置",
            "Top left, bottom left or bottom right inside the window.",
            "窗口内侧的左上、左下或右下角，默认左上。",
        ),
        ("shortcuts", "center_enabled") => (
            "Enable window centering",
            "启用窗口居中",
            "Alt + middle click centers on the pointer's monitor, scales for its DPI and clamps to its work area.",
            "Alt + 中键点击：按目标屏幕 DPI 换算大小，超出工作区的边缩窄后居中。",
        ),
        ("shortcuts", "center_button") => (
            "Center button",
            "居中按键",
            "Centering must use a different button from selection and dragging.",
            "居中按键不可与分区选择或拖动操作重复。",
        ),
        ("general", "language") => (
            "Interface language",
            "界面语言",
            "Applies to controls, choices and help.",
            "应用到控件、选项和帮助文本。",
        ),
        ("general", "autostart") => (
            "Start when signing in",
            "登录时自动启动",
            "Start in your account when any user signs in. Changing this setting may require administrator approval.",
            "任意用户登录时以当前账户自动启动；修改此设置可能需要管理员确认。",
        ),
        ("general", "elevate") => (
            "Run as administrator",
            "以管理员身份运行",
            "Updates the logon task and restarts with the requested permission; Windows may request consent.",
            "更新自启任务，并按新权限重启；Windows 可能请求授权。",
        ),
        ("selection", "add_button") => (
            "Cumulative selection button",
            "累计选择按键",
            "Click to toggle a region; Enter or 3 seconds after the last change confirms.",
            "单击添加或取消分区；Enter 或最后一次选择变更后 3 秒确认。",
        ),
        ("selection", "apply_button") => (
            "Apply region immediately",
            "立即应用分区按键",
            "Click to apply the hovered region. Selection buttons must differ and cannot share the centering button.",
            "单击立即应用悬停分区；两个选择按键须不同，且不能与居中按键重复。",
        ),
        ("general", "preview_mode") => (
            "Region outline display mode",
            "分区框线显示模式",
            "Always: show on activation; Selected: show after cumulative selection; Off: hide outlines throughout the session. Click selection still works.",
            "激活后显示全部；累计选择后才显示；或整个会话不显示框线。三种模式均可选区。",
        ),
        ("general", "target_marker") => (
            "Mark the window awaiting an Alt action",
            "标示等待 Alt 操作的窗口",
            "Fixed translucent pale-yellow 4 px frame inside the target. Clicks pass through; it disappears when an action begins.",
            "在待操作窗口内侧显示固定的浅黄半透明 4 px 边框。鼠标穿透，开始操作后隐藏。",
        ),
        ("general", "alt_hold_ms") => (
            "Alt hold delay (milliseconds)",
            "Alt 长按延迟（毫秒）",
            "0–60000; default 1500. Keyboard and mouse actions activate after this delay. Earlier combinations go to the application and cancel activation until Alt is released. Double-tap Alt activates directly.",
            "0–60000，默认 1500。延迟结束后启用键盘和鼠标操作；提前输入组合键会交给应用，并取消本次长按触发。双击 Alt 可直接触发。",
        ),
        ("shortcuts", "alt") => (
            "Activation Alt key",
            "激活使用的 Alt",
            "Hold or double-tap this Alt to activate keyboard and mouse actions. Alt can then be released. Double-tap timing follows Windows.",
            "长按或双击此 Alt 激活键盘和鼠标操作，激活后可松开 Alt；双击时间跟随 Windows。",
        ),
        ("shortcuts", "mouse_enabled") => (
            "Enable mouse actions",
            "启用鼠标操作",
            "After Alt activation, enable region clicks, moving, resizing and centering. Keyboard actions stay available.",
            "Alt 激活后允许鼠标选区、移动、缩放和居中；关闭后仍可使用键盘操作。",
        ),
        ("shortcuts", "move_enabled") => (
            "Enable window dragging",
            "启用拖动窗口",
            "Drag after activation to move the target; a shared edge takes priority when linked resizing is enabled. Esc restores the starting position.",
            "激活后拖动目标窗口；启用联动时共边优先。Esc 恢复拖动前的位置。",
        ),
        ("shortcuts", "linked_resize") => (
            "Resize adjacent windows together",
            "联动缩放相邻窗口",
            "Drag a highlighted shared edge with the move or resize button to resize the outlined windows together. Gaps up to 5 px are accepted. Esc restores all starting positions.",
            "使用移动或缩放按键拖动高亮共边，联动调整轮廓标出的窗口。容忍 5 px 间隙；Esc 恢复拖动前的位置。",
        ),
        ("shortcuts", "resize_enabled") => (
            "Enable window resizing",
            "启用调整窗口大小",
            "Normally keeps the top-left corner fixed; a shared edge takes priority when linked resizing is enabled. Esc restores the starting size.",
            "普通缩放固定左上角；启用联动时共边优先。Esc 恢复拖动前的大小。",
        ),
        ("shortcuts", "move_button") => (
            "Button for moving",
            "移动窗口的鼠标按键",
            "Activate with Alt, then drag with this button. Alt can be released after activation.",
            "Alt 激活后用此按键拖动，激活后可以松开 Alt。",
        ),
        ("shortcuts", "resize_button") => (
            "Button for resizing",
            "调整大小的鼠标按键",
            "A click without dragging uses the configured region selection action.",
            "只点击、不拖动时，执行该按键配置的分区选择操作。",
        ),
        ("tip", "duration_ms") => (
            "Display time (milliseconds)",
            "停留时间（毫秒）",
            "Starts when an action tip appears. Region selection uses its own 10-second / 3-second timers. Help stays until Esc.",
            "控制操作提示的停留时间；分区选择使用独立的 10 秒／3 秒计时。帮助保持到按 Esc。",
        ),
        ("tip", "time_format") => (
            "Time format",
            "时间格式",
            "Example: YYYY-MM-DD hh:mm:ss. The default is hh:mm.",
            "例如 YYYY-MM-DD hh:mm:ss，默认 hh:mm。",
        ),
        ("tip", "theme") => (
            "Tip theme",
            "提示框主题",
            "Follows the Windows app theme unless a mode is selected.",
            "默认跟随 Windows 应用主题。",
        ),
        ("ui", "font") => (
            "UI font",
            "UI 字体（界面字体）",
            "Shared by settings, region labels, tips and command input.",
            "统一用于设置界面、屏幕分区标签、提示框和命令输入。",
        ),
        (_, "font") => (
            "Font family",
            "字体",
            "Each item previews its font. SystemFont uses the system UI font.",
            "每项用对应字体显示；SystemFont 为系统默认 UI 字体。",
        ),
        (_, "font_fallbacks") => (
            "Fallback fonts",
            "回退字体",
            "Add up to three fonts. Drag to reorder; select an item to remove it.",
            "最多三项；拖动可调整顺序，选中后可删除。",
        ),
        (_, "font_size") => (
            "Font size (pt)",
            "字号（磅）",
            "The preview updates automatically.",
            "自动更新实际提示框或区域标签预览。",
        ),
        (_, "font_bold") => (
            "Bold",
            "粗体",
            "Uses the selected font's bold style.",
            "使用所选字体的粗体样式。",
        ),
        (_, "font_italic") => (
            "Italic",
            "斜体",
            "Uses the selected font's italic style.",
            "使用所选字体的斜体样式。",
        ),
        (_, "background") => (
            "Light background",
            "明亮模式背景",
            "Click the swatch or edit the color channels.",
            "点击色块选色，或直接修改颜色通道。",
        ),
        (_, "foreground") => (
            "Light text",
            "明亮模式文字",
            "Click the swatch or edit the color channels.",
            "点击色块选色，或直接修改颜色通道。",
        ),
        (_, "dark_background") => (
            "Dark background",
            "黑暗模式背景",
            "Click the swatch or edit the color channels.",
            "点击色块选色，或直接修改颜色通道。",
        ),
        (_, "dark_foreground") => (
            "Dark text",
            "黑暗模式文字",
            "Click the swatch or edit the color channels.",
            "点击色块选色，或直接修改颜色通道。",
        ),
        ("outline", "opacity") => (
            "Line opacity (both themes)",
            "线条不透明度（明暗主题共用）",
            "0–255. Shared by the light and dark outline colors.",
            "0–255，明亮与黑暗框线颜色共用此值。",
        ),
        ("outline", "color") => (
            "Light-mode line color (RGB)",
            "明亮模式线条颜色（RGB）",
            "Opacity is configured separately for both themes.",
            "不透明度在下方统一设置，两种主题共用。",
        ),
        ("outline", "dark_color") => (
            "Dark-mode line color (RGB)",
            "黑暗模式线条颜色（RGB）",
            "Opacity is configured separately for both themes.",
            "不透明度在下方统一设置，两种主题共用。",
        ),
        (_, "color") => (
            "Line color (RGBA)",
            "线条颜色（RGBA）",
            "RGB and opacity (A) range from 0 to 255; the preview is live.",
            "RGB 与不透明度 A 均为 0–255，实时预览。",
        ),
        (_, "dark_color") => (
            "Dark-mode line color (RGBA)",
            "黑暗模式线条颜色（RGBA）",
            "Used when Windows uses dark mode.",
            "Windows 使用黑暗模式时生效。",
        ),
        (_, "width") => (
            "Line width",
            "线宽",
            "Logical pixels, scaled with the display DPI.",
            "单位为逻辑像素，按屏幕 DPI 缩放。",
        ),
        (_, "gap") => (
            "Gap around the pointer",
            "鼠标周围的空隙",
            "Radius in logical pixels.",
            "空隙半径，单位为逻辑像素。",
        ),
        (_, "fill_opacity") => (
            "Selection fill opacity",
            "选区填充不透明度",
            "Translucent system accent fill; 0 is transparent and 255 is opaque.",
            "使用半透明系统强调色填充；0 为完全透明，255 为完全不透明。",
        ),
        ("crosshair", "fps") => (
            "Maximum frames per second",
            "每秒最大帧数",
            "Integer, 24–1000. Default: 30. Frames are only drawn when the pointer moves.",
            "正整数，范围 24–1000，默认 30；仅在鼠标移动时绘制。",
        ),
        _ => (
            "Setting",
            "设置项",
            "Text saves on Enter or focus loss; other controls save after confirmation.",
            "文本按 Enter 或离开后保存；其他控件确认后自动保存。",
        ),
    }
}

pub fn fields(tab: usize, axis: usize, cfg: &Config, doc: &DocumentMut) -> Vec<Field> {
    static DEFAULTS: std::sync::LazyLock<DocumentMut> = std::sync::LazyLock::new(|| {
        config::help()
            .parse()
            .expect("valid built-in configuration")
    });
    let mut fields = Vec::new();
    let sections: &[&str] = match tab {
        0 => &["general", "topmost_marker", "ui"],
        1 => &["tip"],
        2 => &["presets"],
        3 => &["outline"],
        4 => &["keys", "commands"],
        5 if cfg.crosshair_unified || axis != 1 => &["crosshair", "horizontal"],
        5 => &["crosshair", "vertical"],
        7 => &["mousecast"],
        8 => &["keycast"],
        _ => &["general", "shortcuts", "selection"],
    };
    if matches!(tab, 2 | 3 | 5 | 6 | 7 | 8) {
        fields.push(Field {
            section: String::new(),
            key: String::new(),
            label: cfg.tr("Live desktop preview", "实时桌面预览").into(),
            hint: match tab {
                2 => cfg
                    .tr(
                        "Esc closes the preview. Region preview requires selecting a region below.",
                        "Esc 关闭预览；分区预览还需选中下方的分区。",
                    )
                    .into(),
                _ => cfg
                    .tr("Esc closes the preview.", "Esc 关闭预览。")
                    .into(),
            },
            kind: Kind::Preview,
        });
        if tab >= 7 {
            fields.last_mut().unwrap().hint=cfg.tr("Repeats a sample animation without capturing input. Esc stops it; previews pause while settings is inactive.","循环播放示例动画，不捕获输入。Esc 停止预览；设置窗口失焦时暂停。").into();
        }
    }
    if tab == 0 {
        fields.push(Field { section: String::new(), key: String::new(), label: cfg.tr("Text: Enter or leave to save; other choices save after confirmation", "文本按 Enter 或离开后保存；其他选项确认后自动保存").into(), hint: cfg.tr("Manual file edits take precedence over conflicting GUI edits. To allow an excluded window again, remove its exclusion from the configuration file.", "文件中的手动修改优先于 GUI 的冲突修改。若要重新允许已排除的窗口，请从配置文件中移除对应排除项。").into(), kind: Kind::Note });
        fields.push(Field { section: String::new(), key: String::new(), label: cfg.tr("Open configuration file", "打开配置文件").into(), hint: cfg.tr("Open winsizep_config.toml in Notepad. Windows 10 and 11 system tray overflow menus are excluded by default.", "使用记事本打开 winsizep_config.toml。默认排除 Windows 10 和 11 的系统托盘弹出菜单。").into(), kind: Kind::OpenConfig });
    }
    if tab == 2 {
        fields.push(Field { section: String::new(), key: String::new(), label: cfg.tr("Region expressions", "分区表达式").into(), hint: cfg.tr("x | y | width | height [| monitor]. sw/sh: work-area width/height; ww/wh: current window; vw/vh: virtual desktop. Units are percentages: 50sw-8 = half the work-area width minus 8 px. Separators also accept 、, ｜ and \\. Monitor 0 follows the pointer; vw/vh use the virtual-desktop origin.", "x | y | 宽 | 高 [| 屏号]。sw/sh：工作区宽高；ww/wh：当前窗口宽高；vw/vh：虚拟桌面宽高。单位均为百分比，例如 50sw-8 为半屏宽减 8 像素。分隔符也接受 、｜\\。屏号 0 跟随鼠标；含 vw/vh 时从虚拟桌面原点计算。").into(), kind: Kind::Note });
    }
    if tab == 7 {
        fields.push(Field{section:String::new(),key:String::new(),label:cfg.tr("Filled mouse indicators","填色鼠标指示").into(),
            hint:cfg.tr("Left/right: two halves of a circle; middle: a small wheel rectangle; scrolling: directional triangles. Held buttons and continuous scrolling stay visible. Fade timing is fixed at about 0.5 seconds.","左右键拼成完整圆形，中键为靠上的小长方形，滚动为方向三角形。长按和连续滚动保持显示；淡入淡出固定约 0.5 秒，不可调。").into(),kind:Kind::Note});
    }
    for section in sections {
        let Some(table) = doc.get(section).and_then(|item| item.as_table()) else {
            continue;
        };
        let mapping = matches!(*section, "presets" | "keys" | "commands");
        let mut entries: Vec<_> = table.iter().collect();
        if !mapping {
            let order = field_order(section);
            entries
                .sort_by_key(|(key, _)| order.iter().position(|v| v == key).unwrap_or(order.len()));
        }
        for (key, item) in entries {
            if !mapping
                && DEFAULTS
                    .get(section)
                    .and_then(|table| table.get(key))
                    .is_none()
            {
                continue;
            }
            if *section == "general" {
                let activation = matches!(key, "alt_hold_ms" | "preview_mode" | "target_marker");
                if activation != (tab == 6) {
                    continue;
                }
            }
            if *section == "crosshair" && key == "mode" {
                continue;
            }
            if !mapping && key == "opacity" && !matches!(*section, "outline" | "mousecast" | "keycast")
            {
                continue;
            }
            let (en, zh, hint_en, hint_zh) = describe(section, key);
            let mut kind = if item.is_bool() {
                Kind::Bool
            } else if item.is_integer() {
                Kind::Number
            } else {
                Kind::Text
            };
            if mapping {
                kind = Kind::Mapping;
            } else if key == "font" {
                kind = Kind::Font;
            } else if key == "font_fallbacks" {
                kind = Kind::Fallbacks;
            } else if key.contains("color")
                || matches!(
                    key,
                    "background" | "foreground" | "dark_background" | "dark_foreground"
                )
            {
                kind = Kind::Color(if matches!(*section, "horizontal" | "vertical") {
                    ColorChannels::Rgba
                } else {
                    ColorChannels::Rgb
                });
            } else {
                let values: &[&str] = match (*section, key) {
                    ("topmost_marker", "size") => &["16", "20", "24", "32"],
                    ("topmost_marker", "position") => &["top-left", "bottom-left", "bottom-right"],
                    ("general", "language") => &["auto", "zh-CN", "en"],
                    ("general", "preview_mode") => &["always", "selected", "off"],
                    ("shortcuts", "alt") => &["left", "right", "both"],
                    ("selection", "add_button" | "apply_button") => {
                        &["left", "right", "middle", "x1", "x2", "off"]
                    }
                    ("shortcuts", "move_button" | "resize_button" | "center_button") => {
                        &["left", "right", "middle", "x1", "x2"]
                    }
                    ("tip", "theme") => &["system", "light", "dark"],
                    ("keycast", "position") => {
                        &["bottom-left", "bottom-right", "top-left", "top-right"]
                    }
                    _ => &[],
                };
                if !values.is_empty() {
                    let context = match (*section, key) {
                        ("general", "language") => ChoiceContext::Language,
                        ("general", "preview_mode") => ChoiceContext::PreviewMode,
                        ("shortcuts", "alt" | "gesture") => ChoiceContext::AltSide,
                        ("shortcuts" | "selection", _) => ChoiceContext::MouseButton,
                        ("keycast" | "topmost_marker", "position") => ChoiceContext::Position,
                        _ => ChoiceContext::Theme,
                    };
                    kind = choices(cfg, context, values);
                }
            }
            let (label, hint) = if mapping {
                (if *section == "keys" { config::shortcut_name(key) } else { key.to_owned() }, match *section {
                "presets" => "",
                "keys" => cfg.tr("Press a key to record it: top-row 1 and Numpad1 have different virtual keys. Ctrl+V pastes a key name or VK:xx. System shortcuts are reserved; clear the action to disable.", "按下按键自动录入：主键盘 1 与 Numpad1 使用不同 VK。Ctrl+V 可粘贴按键名称或 VK:xx；系统快捷键保留，清空动作可禁用。"),
                "commands" => cfg.tr("Command name and action. Names are case-insensitive and cannot shadow regions or redefine built-in actions/aliases.", "命令名称与动作；名称不区分大小写，不可与分区重名或改写内置动作及别名。"),
                _ => cfg.tr("Cell number and region. General cells are 1–9.", "格子编号与区域名称，通用格子编号为 1–9。"),
            }.to_owned())
            } else {
                (cfg.tr(en, zh).into(), cfg.tr(hint_en, hint_zh).into())
            };
            fields.push(Field {
                section: section.to_string(),
                key: key.into(),
                label,
                hint,
                kind,
            });
        }
        if mapping {
            fields.push(Field {
                section: section.to_string(),
                key: String::new(),
                label: cfg
                    .tr(
                        match *section {
                            "presets" => "Add region",
                            "keys" => "Add shortcut",
                            "commands" => "Add command",
                            _ => "Add mapping",
                        },
                        match *section {
                            "presets" => "添加分区",
                            "keys" => "添加快捷键",
                            "commands" => "添加命令",
                            _ => "添加映射",
                        },
                    )
                    .into(),
                hint: String::new(),
                kind: Kind::Add,
            });
        }
    }
    if tab == 4 {
        fields.push(Field { section: String::new(), key: String::new(), label: cfg.tr("Built-in command aliases", "内置命令别名").into(), hint: "Version = Ver; Help = H; Quit = Exit; Restart = Reboot; Top = Pin; Ignore = Exclude; Monitor = Screen".into(), kind: Kind::Note });
    }
    if tab == 6 {
        fields.push(Field{section:String::new(),key:String::new(),label:cfg.tr("Click, scroll or drag after activation","激活后单击、滚动或拖动").into(),hint:cfg.tr("Click: choose regions. Wheel: cycle overlapping regions under the pointer, down for larger areas and up for smaller ones. Drag: move or resize; highlighted shared edges take priority when linked resizing is on. Esc cancels and restores a drag. The mouse switch controls all these actions.","单击选择分区；滚轮切换鼠标下的重叠分区，向下选更大区域，向上反向切换。拖动移动或缩放，启用联动时高亮共边优先。Esc 取消并恢复拖动。鼠标总开关控制上述操作。").into(),kind:Kind::Note});
        fields.sort_by_key(|field| {
            if matches!(field.kind, Kind::Preview) {
                return 0;
            }
            match group(field).0 {
                "keyboard-activation" => 1,
                "mouse-actions" => 2,
                "activation-feedback" => 3,
                "keys" => 4,
                "commands" => 5,
                _ => 6,
            }
        });
    }
    fields
}

fn field_order(section: &str) -> &'static [&'static str] {
    match section {
        "general" => &[
            "language",
            "autostart",
            "elevate",
            "alt_hold_ms",
            "preview_mode",
            "target_marker",
        ],
        "topmost_marker" => &["enabled", "size", "position"],
        "shortcuts" => &[
            "alt",
            "mouse_enabled",
            "linked_resize",
            "move_enabled",
            "move_button",
            "resize_enabled",
            "resize_button",
            "center_enabled",
            "center_button",
        ],
        "tip" => &[
            "duration_ms",
            "time_format",
            "theme",
            "background",
            "foreground",
            "dark_background",
            "dark_foreground",
        ],
        "ui" => &[
            "font",
            "font_size",
            "font_bold",
            "font_italic",
            "font_fallbacks",
        ],
        "outline" => &["width", "color", "dark_color", "opacity", "fill_opacity"],
        "crosshair" => &["fps", "mode"],
        "horizontal" | "vertical" => &["width", "gap", "color", "opacity"],
        "mousecast" => &["enabled", "swap_side_buttons", "radius", "opacity"],
        "keycast" => &[
            "enabled",
            "duration_ms",
            "history",
            "position",
            "background",
            "foreground",
            "opacity",
            "font",
            "font_size",
        ],
        _ => &[],
    }
}

pub fn group(field: &Field) -> (&str, u8) {
    if matches!(field.kind, Kind::Mapping | Kind::Add) {
        return (&field.section, 0);
    }
    match (field.section.as_str(), field.key.as_str()) {
        ("general", "alt_hold_ms") | ("shortcuts", "alt") => return ("keyboard-activation", 0),
        ("general", "preview_mode" | "target_marker") => return ("activation-feedback", 0),
        ("shortcuts", _) => return ("mouse-actions", 0),
        ("general", "autostart" | "elevate") => return ("general", 1),
        ("mousecast", "radius" | "opacity") => return ("mousecast", 1),
        _ => {}
    }
    let part = match field.key.as_str() {
        "font" | "font_fallbacks" | "font_size" | "font_bold" | "font_italic" => 2,
        "color" | "dark_color" | "background" | "foreground" | "dark_background"
        | "dark_foreground" | "opacity" | "fill_opacity" | "theme" => 1,
        _ => 0,
    };
    (&field.section, part)
}
pub fn actions(cfg: &Config) -> Vec<(String, String)> {
    let mut values: Vec<_> = cfg
        .preset_names
        .values()
        .map(|name| (name.clone(), name.clone()))
        .collect();
    values.sort();
    values.extend(config::ACTIONS.iter().map(|name| {
        let name = config::standard_name(name);
        let label = option(cfg, ChoiceContext::Action, &name);
        (name, label)
    }));
    values.insert(0, (String::new(), cfg.tr("Disabled", "停用").into()));
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_settings_stay_grouped_when_the_document_is_reordered() {
        let mut doc = config::help().parse::<DocumentMut>().unwrap();
        let cfg = Config::parse(&doc).unwrap();
        let expected: Vec<_> = (0..TABS.len())
            .map(|tab| fields(tab, 0, &cfg, &doc))
            .collect();
        for section in [
            "general",
            "topmost_marker",
            "shortcuts",
            "tip",
            "ui",
            "outline",
            "crosshair",
            "horizontal",
            "vertical",
            "mousecast",
            "keycast",
        ] {
            let table = doc[section].as_table_mut().unwrap();
            let keys: Vec<_> = table.iter().map(|(key, _)| key.to_owned()).collect();
            for key in keys.into_iter().rev() {
                let item = table.remove(&key).unwrap();
                table.insert(&key, item);
            }
        }
        for (tab, expected) in expected.iter().enumerate() {
            let actual = fields(tab, 0, &cfg, &doc);
            let identities = |fields: &[Field]| {
                fields
                    .iter()
                    .map(|field| (field.section.clone(), field.key.clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(identities(&actual), identities(expected), "tab {tab}");
            let mut seen = std::collections::HashSet::new();
            let mut previous = None;
            for field in &actual {
                if matches!(field.kind, Kind::Note | Kind::Preview | Kind::OpenConfig) {
                    continue;
                }
                let next = group(field);
                if previous != Some(next) {
                    assert!(seen.insert(next), "split group {next:?} in tab {tab}");
                    previous = Some(next);
                }
            }
        }
        for key in ["alt_hold_ms", "preview_mode", "target_marker"] {
            assert!(
                !expected[0]
                    .iter()
                    .any(|field| field.section == "general" && field.key == key)
            );
            assert!(
                expected[6]
                    .iter()
                    .any(|field| field.section == "general" && field.key == key)
            );
        }
    }

    #[test]
    fn custom_mappings_keep_their_authored_order_and_one_group() {
        let mut doc = config::help().parse::<DocumentMut>().unwrap();
        doc["presets"]["font"] = toml_edit::value("0|0|50sw|50sh");
        doc["presets"]["color"] = toml_edit::value("0|0|50sw|50sh");
        let cfg = Config::parse(&doc).unwrap();
        for (tab, section) in [(2, "presets"), (4, "keys"), (4, "commands")] {
            let actual = fields(tab, 0, &cfg, &doc);
            let names: Vec<_> = actual
                .iter()
                .filter(|field| field.section == section && matches!(field.kind, Kind::Mapping))
                .map(|field| field.key.as_str())
                .collect();
            assert_eq!(
                names,
                doc[section]
                    .as_table()
                    .unwrap()
                    .iter()
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>()
            );
            assert!(
                actual
                    .iter()
                    .filter(|field| field.section == section)
                    .all(|field| group(field) == (section, 0))
            );
        }
    }

    #[test]
    fn color_fields_expose_only_supported_channels_and_known_options() {
        let mut doc = config::help().parse::<DocumentMut>().unwrap();
        doc["tip"]["opacity"] = toml_edit::value(120);
        doc["tip"]["font_opacity"] = toml_edit::value(120);
        doc["regions"]["font_opacity"] = toml_edit::value(120);
        doc["presets"]["opacity"] = toml_edit::value("0|0|50sw|50sh");
        let cfg = Config::parse(&doc).unwrap();
        let tips = fields(1, 0, &cfg, &doc);
        assert_eq!(
            tips.iter()
                .filter(|field| matches!(field.kind, Kind::Color(ColorChannels::Rgb)))
                .count(),
            4
        );
        assert!(!tips.iter().any(|field| field.key.contains("opacity")));
        let regions = fields(2, 0, &cfg, &doc);
        assert!(
            !regions
                .iter()
                .any(|field| field.section == "regions" && field.key == "font_opacity")
        );
        assert!(
            regions
                .iter()
                .any(|field| field.section == "presets" && field.key == "opacity")
        );
        let outline = fields(3, 0, &cfg, &doc);
        assert_eq!(
            outline
                .iter()
                .filter(|field| field.key == "opacity" && matches!(field.kind, Kind::Number))
                .count(),
            1
        );
        assert_eq!(
            outline
                .iter()
                .filter(|field| matches!(field.kind, Kind::Color(ColorChannels::Rgb)))
                .count(),
            2
        );
        for axis in 0..3 {
            let colors: Vec<_> = fields(5, axis, &cfg, &doc)
                .into_iter()
                .filter(|field| matches!(field.kind, Kind::Color(_)))
                .collect();
            assert!(!colors.is_empty());
            assert!(
                colors
                    .iter()
                    .all(|field| matches!(field.kind, Kind::Color(ColorChannels::Rgba)))
            );
        }
    }
    #[test]
    fn time_labels_depend_on_type_not_capitalization() {
        let mut doc = config::help().parse::<DocumentMut>().unwrap();
        doc["general"]["language"] = toml_edit::value("zh-CN");
        let cfg = Config::parse(&doc).unwrap();
        for spelling in ["time", "Time", "TIME"] {
            assert_eq!(option(&cfg, ChoiceContext::Action, spelling), "显示时间");
        }
        assert_eq!(option(&cfg, ChoiceContext::Font, "Time"), "Time");
    }
}
