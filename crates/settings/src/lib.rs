//! User settings, stored independently of documents and layout.
//!
//! Settings are one of the seven product categories (framework, theme,
//! language, update, settings, plugins, UI). They live in their own crate
//! with no GPUI dependency so they can be tested headlessly and packed
//! directly into a future user-data export. The settings UI comes later;
//! for now values are only read and written here.

pub mod crash;
pub mod device;
pub mod install;
pub mod optimize;
pub mod userdata;
pub mod workspace_plus;

use eirvan_i18n::t;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Which of the two editor modes a document opens in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultMode {
    Source,
    #[default]
    Preview,
}

/// How the document library (folder tab) lays out its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileViewMode {
    List,
    SmallIcons,
    LargeIcons,
}

impl FileViewMode {
    pub fn label(self) -> &'static str {
        match self {
            FileViewMode::List => t("列表"),
            FileViewMode::SmallIcons => t("小图标"),
            FileViewMode::LargeIcons => t("大图标"),
        }
    }
}

fn default_folder_view_mode() -> FileViewMode {
    FileViewMode::LargeIcons
}

/// Interface animation strength （动画全套，设置「界面」）: panel
/// elastic transitions, tab slide-in, button press feedback, smooth
/// scroll inertia, theme crossfade, guide page shadow, loading
/// skeletons, smooth caret, selection spread, fan shadow, toast
/// slide-in and the update popup all read this one switch.
/// `Reduced` keeps short fades/slides without overshoot or inertia;
/// `Off` renders every surface in its end state immediately. The
/// accessibility `reduce_motion` switch additionally forces at most
/// `Reduced` (see `Settings::effective_animation_mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationMode {
    #[default]
    Full,
    Reduced,
    Off,
}

impl AnimationMode {
    pub fn label(self) -> &'static str {
        match self {
            AnimationMode::Full => t("完整动画"),
            AnimationMode::Reduced => t("减弱动画"),
            AnimationMode::Off => t("关闭动画"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            AnimationMode::Full => AnimationMode::Reduced,
            AnimationMode::Reduced => AnimationMode::Off,
            AnimationMode::Off => AnimationMode::Full,
        }
    }

    /// Whether any interface animation runs at all.
    pub fn enabled(self) -> bool {
        self != AnimationMode::Off
    }

    /// Whether decorative motion (elastic overshoot, scroll
    /// inertia, skeleton shimmer, selection spread) runs. Reduced
    /// keeps only short positional fades.
    pub fn decorative(self) -> bool {
        self == AnimationMode::Full
    }

    /// Duration multiplier for a designed duration: reduced plays
    /// the same transition in about half the time, off is instant.
    pub fn duration_scale(self) -> f32 {
        match self {
            AnimationMode::Full => 1.0,
            AnimationMode::Reduced => 0.45,
            AnimationMode::Off => 0.0,
        }
    }

    /// Travel-distance multiplier (slide offsets, overshoot):
    /// reduced moves less, off does not move.
    pub fn travel_scale(self) -> f32 {
        match self {
            AnimationMode::Full => 1.0,
            AnimationMode::Reduced => 0.35,
            AnimationMode::Off => 0.0,
        }
    }
}

/// Bounds of the per-surface entry-size scale （显示大小滑块）: the
/// slider is continuous between these, 1.0 is the designed size.
pub const VIEW_SCALE_MIN: f32 = 0.6;
pub const VIEW_SCALE_MAX: f32 = 1.6;

fn default_view_scale() -> f32 {
    1.0
}

/// A view scale actually applied: bounded so entries can neither
/// vanish nor overflow their surface, NaN-proof against edited or
/// older settings files.
pub fn clamped_view_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(VIEW_SCALE_MIN, VIEW_SCALE_MAX)
    } else {
        default_view_scale()
    }
}

/// Ctrl+mouse-wheel zoom ladder (Explorer-style): one notch moves
/// one rung, shrinking past small icons lands in the list and
/// growing past the list lands in small then large icons. The
/// slider stays continuous within a mode; the wheel snaps to
/// these rungs so mode changes happen at readable sizes instead
/// of a 160% list or a 60% fan card.
const VIEW_ZOOM_LADDER: &[(FileViewMode, f32)] = &[
    (FileViewMode::List, 0.8),
    (FileViewMode::List, 1.0),
    (FileViewMode::SmallIcons, 0.7),
    (FileViewMode::SmallIcons, 0.85),
    (FileViewMode::SmallIcons, 1.0),
    (FileViewMode::SmallIcons, 1.2),
    (FileViewMode::LargeIcons, 0.7),
    (FileViewMode::LargeIcons, 0.85),
    (FileViewMode::LargeIcons, 1.0),
    (FileViewMode::LargeIcons, 1.2),
    (FileViewMode::LargeIcons, 1.4),
    (FileViewMode::LargeIcons, 1.6),
];

/// The (mode, scale) after `notches` Ctrl+wheel steps from the
/// current view (positive = wheel up = bigger). The current view
/// first snaps to its nearest rung in its own mode, so a slider
/// size between rungs zooms from where the user actually is.
pub fn zoomed_view(mode: FileViewMode, scale: f32, notches: i32) -> (FileViewMode, f32) {
    let scale = clamped_view_scale(scale);
    let nearest = VIEW_ZOOM_LADDER
        .iter()
        .enumerate()
        .filter(|(_, (rung_mode, _))| *rung_mode == mode)
        .min_by(|a, b| (a.1.1 - scale).abs().total_cmp(&(b.1.1 - scale).abs()))
        .map(|(index, _)| index)
        .unwrap_or(0);
    let target = (nearest as i32 + notches).clamp(0, VIEW_ZOOM_LADDER.len() as i32 - 1);
    VIEW_ZOOM_LADDER[target as usize]
}

fn default_true() -> bool {
    true
}

fn default_guide_float_rect() -> [f32; 4] {
    [120., 90., 860., 620.]
}

fn default_source_preview_ratio() -> f32 {
    0.5
}

fn default_background_blur() -> f32 {
    0.5
}

fn default_bg_opacity() -> f32 {
    0.85
}

fn default_background_crop() -> [f32; 4] {
    [0., 0., 1., 1.]
}

/// Where a custom background image shows. The image always keeps
/// its aspect ratio (cover-cropped, never stretched); the scope
/// only picks which region of the window it fills. `Sidebars`
/// fills the whole window frame but the toolbar band is cut out
/// (the image starts below it), `Toolbar` fills only the title /
/// menu / ribbon band, `Editor` only the typing/preview area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundScope {
    Editor,
    Sidebars,
    Toolbar,
    #[default]
    All,
}

impl BackgroundScope {
    pub const ALL: [BackgroundScope; 4] = [
        BackgroundScope::Editor,
        BackgroundScope::Sidebars,
        BackgroundScope::Toolbar,
        BackgroundScope::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BackgroundScope::Editor => t("仅打字/预览区"),
            BackgroundScope::Sidebars => t("两侧栏（不含工具栏）"),
            BackgroundScope::Toolbar => t("仅工具栏"),
            BackgroundScope::All => t("全软件"),
        }
    }
}

/// True window glass: the Windows system backdrop material
/// showing through the window (GPUI 0.3 exposes it as
/// `WindowBackgroundAppearance`; no fork needed). `Mica` is the
/// cheapest (compositor-tinted wallpaper, static), `MicaAlt` is
/// its stronger tabbed-window variant, `Acrylic` really blurs
/// whatever is behind the window live and costs the most GPU.
/// `Off` is the old fully opaque window. On Windows 10 (no Mica)
/// the system falls back to acrylic/plain transparency; the
/// theme veil keeps text readable either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowGlass {
    Off,
    #[default]
    Mica,
    MicaAlt,
    Acrylic,
}

impl WindowGlass {
    pub fn label(self) -> &'static str {
        match self {
            WindowGlass::Off => t("关闭（不透明）"),
            WindowGlass::Mica => t("Mica（省电推荐）"),
            WindowGlass::MicaAlt => t("Mica Alt（更通透）"),
            WindowGlass::Acrylic => t("亚克力（实时模糊桌面）"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            WindowGlass::Off => WindowGlass::Mica,
            WindowGlass::Mica => WindowGlass::MicaAlt,
            WindowGlass::MicaAlt => WindowGlass::Acrylic,
            WindowGlass::Acrylic => WindowGlass::Off,
        }
    }

    pub fn is_on(self) -> bool {
        self != WindowGlass::Off
    }

    /// Alpha of the theme-background veil painted over the
    /// system material, from the frosted-blur setting: blur 0
    /// lets the material show through strongly, blur 1 is
    /// nearly the old opaque base. Never below 0.35, so body
    /// text keeps contrast over any wallpaper.
    pub fn veil_alpha(self, blur: f32) -> Option<f32> {
        self.is_on().then(|| 0.35 + 0.55 * clamped_unit(blur, 0.5))
    }
}

/// Window-control button group style （窗口按钮组风格，设置
/// 「界面」): where the minimize / maximize / close buttons sit
/// and what they look like. `MacLeft` is the long-standing
/// default (red/yellow/green dots at the title bar's far left);
/// `MacRight` keeps the dots but moves the group to the far
/// right (close stays leftmost inside the group, macOS order);
/// `Windows` is the Windows caption style — flat rectangular
/// buttons at the far right in minimize / maximize / close
/// order, close hovering red. The buttons themselves are window
/// management and never gated by a feature switch; only this
/// style choice is (registry `window_controls`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowControlStyle {
    #[default]
    MacLeft,
    MacRight,
    Windows,
}

impl WindowControlStyle {
    pub const ALL: [WindowControlStyle; 3] = [
        WindowControlStyle::MacLeft,
        WindowControlStyle::MacRight,
        WindowControlStyle::Windows,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WindowControlStyle::MacLeft => t("Mac 风格左侧"),
            WindowControlStyle::MacRight => t("Mac 风格右侧"),
            WindowControlStyle::Windows => t("Windows 默认风格"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            WindowControlStyle::MacLeft => WindowControlStyle::MacRight,
            WindowControlStyle::MacRight => WindowControlStyle::Windows,
            WindowControlStyle::Windows => WindowControlStyle::MacLeft,
        }
    }

    /// The group sits at the title bar's right end (both
    /// right-hand styles); only `MacLeft` is on the left.
    pub fn on_right(self) -> bool {
        self != WindowControlStyle::MacLeft
    }
}

/// Presentation-mode background （演示模式背景，设置「界面」):
/// follow the theme, pure black, pure white, or a custom colour
/// picked with the colour picker. Whatever the choice, the
/// presentation overlay paints it fully opaque — the glass
/// veil / custom background must never let the document text
/// show through behind the slides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentationBg {
    #[default]
    Theme,
    Black,
    White,
    Custom,
}

impl PresentationBg {
    pub fn label(self) -> &'static str {
        match self {
            PresentationBg::Theme => t("跟随主题"),
            PresentationBg::Black => t("黑色"),
            PresentationBg::White => t("白色"),
            PresentationBg::Custom => t("自定义颜色"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            PresentationBg::Theme => PresentationBg::Black,
            PresentationBg::Black => PresentationBg::White,
            PresentationBg::White => PresentationBg::Custom,
            PresentationBg::Custom => PresentationBg::Theme,
        }
    }

    /// The fixed background colour as `(r, g, b)` 0..=1, or
    /// `None` for `Theme` (the caller paints the theme
    /// background, forced opaque). A malformed custom hex falls
    /// back to a deep slate instead of panicking or going
    /// transparent.
    pub fn rgb(self, custom_hex: &str) -> Option<(f32, f32, f32)> {
        match self {
            PresentationBg::Theme => None,
            PresentationBg::Black => Some((0., 0., 0.)),
            PresentationBg::White => Some((1., 1., 1.)),
            PresentationBg::Custom => Some(parse_hex_rgb(custom_hex).unwrap_or((0.13, 0.14, 0.18))),
        }
    }
}

/// `#RRGGBB` (the `#` optional) to `(r, g, b)` 0..=1.
pub fn parse_hex_rgb(value: &str) -> Option<(f32, f32, f32)> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| {
        u8::from_str_radix(&hex[at..at + 2], 16)
            .ok()
            .map(|v| f32::from(v) / 255.)
    };
    Some((channel(0)?, channel(2)?, channel(4)?))
}

/// True when dark text reads better on this background
/// (relative-luminance threshold), so black/white/custom
/// presentation backgrounds always get contrasting type.
pub fn prefers_dark_text(rgb: (f32, f32, f32)) -> bool {
    let (r, g, b) = rgb;
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.6
}

/// Sniffs an uploaded background image by magic bytes, never by
/// file name: PNG and JPEG by signature, SVG by an `<svg` tag in
/// the first chunk of text. Returns the canonical extension.
pub fn background_image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    if text.contains("<svg") {
        return Some("svg");
    }
    None
}

/// A 0..=1 setting actually applied (blur / opacity), NaN-proof.
pub fn clamped_unit(value: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 1.)
    } else {
        default
    }
}

/// Crop rect (x, y, w, h as fractions) actually applied: inside
/// the image, never degenerate.
pub fn clamped_background_crop(crop: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = crop;
    if ![x, y, w, h].iter().all(|v| v.is_finite()) {
        return default_background_crop();
    }
    let w = w.clamp(0.05, 1.);
    let h = h.clamp(0.05, 1.);
    [x.clamp(0., 1. - w), y.clamp(0., 1. - h), w, h]
}

/// Column widths (px) of the Explorer-style list view
/// （名称/修改日期/类型/大小） in the document library.
/// Dragging a header divider updates these;
/// the reset icon in the 修改日期 header restores the defaults.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListColumnWidths {
    pub name: f32,
    pub modified: f32,
    pub kind: f32,
    pub size: f32,
}

impl Default for ListColumnWidths {
    fn default() -> Self {
        Self {
            name: 320.,
            modified: 160.,
            kind: 110.,
            size: 90.,
        }
    }
}

impl ListColumnWidths {
    /// Every column stays usable and bounded, whatever an older or
    /// hand-edited settings file contains.
    pub fn clamped(self) -> Self {
        fn clamp(value: f32, min: f32, default: f32) -> f32 {
            if value.is_finite() {
                value.clamp(min, 900.)
            } else {
                default
            }
        }
        let defaults = Self::default();
        Self {
            name: clamp(self.name, 80., defaults.name),
            modified: clamp(self.modified, 70., defaults.modified),
            kind: clamp(self.kind, 50., defaults.kind),
            size: clamp(self.size, 44., defaults.size),
        }
    }
}

/// Where a merged document (文件区 B) is written. Default: the first
/// source file's directory with an automatic name; source files are
/// kept unless `merge_keep_sources` is turned off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeOutput {
    /// First source file's directory, auto-named (default).
    #[default]
    SourceDirAutoName,
    /// Vault root directory, auto-named.
    VaultRootAutoName,
    /// Ask where to save every time.
    AskEachTime,
}

impl MergeOutput {
    pub fn label(self) -> &'static str {
        match self {
            MergeOutput::SourceDirAutoName => t("源文件所在目录（自动命名）"),
            MergeOutput::VaultRootAutoName => t("仓库根目录（自动命名）"),
            MergeOutput::AskEachTime => t("每次合并时询问"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            MergeOutput::SourceDirAutoName => MergeOutput::VaultRootAutoName,
            MergeOutput::VaultRootAutoName => MergeOutput::AskEachTime,
            MergeOutput::AskEachTime => MergeOutput::SourceDirAutoName,
        }
    }
}

/// Ambient spectrum strip style （状态栏上方透明频谱，设置
/// 「主题」→「频谱」单独设置项）: bars, wave line, ring, dots
/// or mirrored bars. Colour is a separate setting; `theme`
/// follows the current theme primary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpectrumStyle {
    #[default]
    Bars,
    Wave,
    Ring,
    Dots,
    Mirror,
}

impl SpectrumStyle {
    pub const ALL: [SpectrumStyle; 5] = [
        SpectrumStyle::Bars,
        SpectrumStyle::Wave,
        SpectrumStyle::Ring,
        SpectrumStyle::Dots,
        SpectrumStyle::Mirror,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SpectrumStyle::Bars => "bars",
            SpectrumStyle::Wave => "wave",
            SpectrumStyle::Ring => "ring",
            SpectrumStyle::Dots => "dots",
            SpectrumStyle::Mirror => "mirror",
        }
    }

    pub fn from_id(id: &str) -> SpectrumStyle {
        SpectrumStyle::ALL
            .into_iter()
            .find(|style| style.id() == id)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            SpectrumStyle::Bars => t("柱状"),
            SpectrumStyle::Wave => t("波形"),
            SpectrumStyle::Ring => t("圆环"),
            SpectrumStyle::Dots => t("圆点"),
            SpectrumStyle::Mirror => t("镜像柱"),
        }
    }

    pub fn next(self) -> SpectrumStyle {
        let index = SpectrumStyle::ALL
            .iter()
            .position(|s| *s == self)
            .unwrap_or(0);
        SpectrumStyle::ALL[(index + 1) % SpectrumStyle::ALL.len()]
    }
}

/// Spectrum colour choices: theme primary or a fixed colour id
/// resolved by the UI (`mint`/`sky`/`violet`/`amber`/`rose`).
pub const SPECTRUM_COLORS: &[(&str, &str)] = &[
    ("theme", "跟随主题"),
    ("mint", "薄荷"),
    ("sky", "天蓝"),
    ("violet", "紫罗兰"),
    ("amber", "琥珀"),
    ("rose", "玫瑰"),
];

fn default_spectrum_color() -> String {
    "theme".to_owned()
}

/// All persisted user settings. Unknown or missing fields fall back to
/// defaults so older/newer files keep loading.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema version of the settings file.
    pub version: u32,
    /// Mode documents open in (default preview; a stored choice
    /// in an existing settings file is kept as-is).
    pub default_mode: DefaultMode,
    /// One-time migration marker: older settings files stored the
    /// old source-mode default even though the user never chose it
    /// (there is no UI for it), so on first load after the default
    /// became preview the stored value is moved to preview once.
    #[serde(default)]
    pub preview_default_migrated: bool,
    /// In source mode, whether the preview pane is shown by default
    /// (source+preview) or not (source only).
    #[serde(default = "default_true")]
    pub default_source_split: bool,
    /// Keep the last source sub-state (source only / source+preview) when
    /// switching back from preview mode.
    #[serde(default = "default_true")]
    pub keep_last_state: bool,
    /// Page-turn sound in the guide manual.
    #[serde(default = "default_true")]
    pub guide_page_sound: bool,
    /// Guide manual floats over the editor (draggable/resizable)
    /// instead of occupying the document area.
    #[serde(default)]
    pub guide_floating: bool,
    /// Floating guide window rect: x, y, width, height (window px).
    #[serde(default = "default_guide_float_rect")]
    pub guide_float_rect: [f32; 4],
    /// Show text labels next to ribbon icons (icon + text); off = icon only.
    #[serde(default = "default_true")]
    pub ribbon_labels: bool,
    /// Ribbon pinned open （图钉常驻）; off = collapsed, expands on hover/click.
    #[serde(default = "default_true")]
    pub ribbon_pinned: bool,
    /// Particle-dissolve effect when entries are deleted.
    #[serde(default = "default_true")]
    pub delete_particles: bool,
    /// Colourful UI accents (per-function icon colours, coloured
    /// settings-category dots, tinted feedback). Default on;
    /// turning it off returns every accent to the theme's single
    /// foreground/primary colours. Settings「界面」toggle.
    #[serde(default = "default_true")]
    pub colorful_ui: bool,
    /// True window glass material (system Mica/acrylic showing
    /// through; settings「界面」→「真毛玻璃」). Default Mica.
    #[serde(default)]
    pub window_glass: WindowGlass,
    /// Window-control button group style （设置「界面」→
    /// 「窗口按钮组风格」). Default Mac dots on the left, the
    /// layout every existing install already has.
    #[serde(default)]
    pub window_control_style: WindowControlStyle,
    /// Recently opened vault (repository) folders, most recent first.
    /// The first existing entry is restored on startup.
    #[serde(default)]
    pub recent_vaults: Vec<PathBuf>,
    /// Where merged documents go (see `MergeOutput`).
    #[serde(default)]
    pub merge_output: MergeOutput,
    /// Keep source files after merging (default on).
    #[serde(default = "default_true")]
    pub merge_keep_sources: bool,
    /// Selected theme id: a built-in id, `follow-system`, or the id
    /// of `custom_theme` when an imported package is active.
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    /// Last imported theme package (pure data), kept so an imported
    /// theme survives restart without the original file.
    #[serde(default)]
    pub custom_theme: Option<eirvan_theme::ThemePackage>,
    /// UI language: `follow-system` or a locale id from eirvan-i18n.
    #[serde(default = "default_language_id")]
    pub language_id: String,
    /// Folder-tab entry layout (default large icons: fan cards).
    #[serde(default = "default_folder_view_mode")]
    pub folder_view_mode: FileViewMode,
    /// Entry-size scale of the document library （文件夹标签页）,
    /// set by the slider next to its display-mode switch (also in
    /// the blank right-click menu and settings).
    #[serde(default = "default_view_scale")]
    pub folder_view_scale: f32,
    /// Source pane share of the source+preview split (0.2..=0.8),
    /// set by dragging the divider between the two panes.
    #[serde(default = "default_source_preview_ratio")]
    pub source_preview_ratio: f32,
    /// List-view column widths （名称/修改日期/类型/大小）.
    #[serde(default)]
    pub list_column_widths: ListColumnWidths,
    /// Frosted-glass background blur 0..=1 (default 50%): smaller
    /// is more see-through, 100% is a glass-white base.
    #[serde(default = "default_background_blur")]
    pub background_blur: f32,
    /// Custom background image file name inside the user-data
    /// `backgrounds/` folder (svg/jpg/png, validated on upload).
    /// Stored beside settings.json so a user-data export packs it.
    #[serde(default)]
    pub background_image: Option<String>,
    /// Where the custom background shows (see `BackgroundScope`).
    #[serde(default)]
    pub background_scope: BackgroundScope,
    /// Crop rect chosen in the crop tool (x, y, w, h fractions).
    #[serde(default = "default_background_crop")]
    pub background_crop: [f32; 4],
    /// Per-region panel opacity over the background (0..=1):
    /// ribbon/options tabs, main area, side workspaces. Separate
    /// from the per-region blur below.
    #[serde(default = "default_bg_opacity")]
    pub bg_opacity_tabs: f32,
    #[serde(default = "default_bg_opacity")]
    pub bg_opacity_main: f32,
    #[serde(default = "default_bg_opacity")]
    pub bg_opacity_sidebars: f32,
    /// Per-region frosted blur over the background (0..=1).
    #[serde(default = "default_background_blur")]
    pub bg_blur_tabs: f32,
    #[serde(default = "default_background_blur")]
    pub bg_blur_main: f32,
    #[serde(default = "default_background_blur")]
    pub bg_blur_sidebars: f32,
    /// Report device code + version to the publisher's server
    /// (only when a server is configured in the signed manifest).
    /// Default off; nothing is sent while off.
    #[serde(default)]
    pub device_report_enabled: bool,
    /// Anonymous feature-usage statistics (feature id + count
    /// only, never content), batched into the license heartbeat.
    /// Default on; turning it off stops counting immediately.
    #[serde(default = "default_true")]
    pub usage_stats_enabled: bool,
    /// Reporting/feedback server base URL. Defaults to the
    /// publisher's Cloudflare Worker; empty disables all server
    /// traffic (report/feedback/crash) even if the switch is on.
    #[serde(default = "default_server_endpoint")]
    pub server_endpoint: String,
    /// Offline activation code bound to this device, if entered.
    #[serde(default)]
    pub activation_code: String,
    /// Ambient sound （氛围音） on/off. Default off: sound is opt-in.
    #[serde(default)]
    pub ambient_enabled: bool,
    /// Ambient kind id (`rain` / `fireplace` / `wind` / `typing`),
    /// resolved by eirvan-audio; unknown ids fall back to rain.
    #[serde(default = "default_ambient_kind")]
    pub ambient_kind: String,
    /// Ambient volume 0..=1 (default 50%).
    #[serde(default = "default_ambient_volume")]
    pub ambient_volume: f32,
    /// Word-count goal for the status-bar progress (0 = no goal).
    #[serde(default)]
    pub word_goal: usize,
    /// Presentation-mode background choice + custom colour hex
    /// (`#RRGGBB`, picked in 设置「界面」→「演示背景」). The
    /// overlay always paints it opaque; see `PresentationBg`.
    #[serde(default)]
    pub presentation_bg: PresentationBg,
    #[serde(default = "default_presentation_bg_color")]
    pub presentation_bg_color: String,
    /// Last watermark text used for PDF/Word watermark export
    /// (empty = none typed yet). Not secret; persists so the
    /// watermark dialog opens with it filled in.
    #[serde(default)]
    pub export_watermark: String,
    /// WebDAV sync collection URL (settings「WebDAV 同步」).
    /// The password is deliberately NOT a settings field: it is
    /// held in memory for the session only, never written to
    /// disk, so it cannot leak through settings or user-data
    /// exports. Server + username are not secret and persist.
    #[serde(default)]
    pub webdav_server: String,
    #[serde(default)]
    pub webdav_username: String,
    /// Last sync summary line shown in settings (status, not data).
    #[serde(default)]
    pub webdav_last_sync: String,
    /// Local OCR command template with `{image}` placeholder
    /// (settings「图片 OCR」); empty = no engine. Stripped from
    /// user-data exports so an imported settings file cannot
    /// smuggle in a program to run.
    #[serde(default)]
    pub ocr_command: String,
    /// Pomodoro durations in minutes (focus / short break / long
    /// break, long break every N focus sessions).
    #[serde(default = "default_pomodoro_focus")]
    pub pomodoro_focus_min: u32,
    #[serde(default = "default_pomodoro_short")]
    pub pomodoro_short_min: u32,
    #[serde(default = "default_pomodoro_long")]
    pub pomodoro_long_min: u32,
    #[serde(default = "default_pomodoro_every")]
    pub pomodoro_long_every: u32,
    /// AI writing （续写/润色）: OpenAI-compatible endpoint + model +
    /// the user's own API key, entered by the user and stored only
    /// in this local settings file. The key is stripped from
    /// user-data exports (see userdata.rs) so it never travels in
    /// a shareable backup; it is sent only to the endpoint the
    /// user typed, as the Authorization header of that request.
    /// Preset provider id (`openai`/`deepseek`/`qwen`/`ollama`/
    /// `moonshot`/`zhipu`/`custom`); picking one fills endpoint +
    /// a default model, both stay editable afterwards.
    #[serde(default = "default_ai_provider")]
    pub ai_provider: String,
    #[serde(default)]
    pub ai_endpoint: String,
    #[serde(default)]
    pub ai_model: String,
    #[serde(default)]
    pub ai_api_key: String,
    /// Characters of context sent per request (clamped in
    /// `eirvan_document::writing`); polish sends up to twice this.
    #[serde(default = "default_ai_context_chars")]
    pub ai_context_chars: u32,
    /// What text is sent: 0 smart （续写光标前/润色选中或全文）,
    /// 1 selection only, 2 whole document.
    #[serde(default)]
    pub ai_send_scope: u8,
    /// Sampling temperature 0..=2 (lower = steadier).
    #[serde(default = "default_ai_temperature")]
    pub ai_temperature: f32,
    /// Whole-request timeout in seconds.
    #[serde(default = "default_ai_timeout_secs")]
    pub ai_timeout_secs: u32,
    /// Stream the reply token by token into the result box.
    #[serde(default)]
    pub ai_stream: bool,
    /// WPS-style card: selecting text pops the offline
    /// translation under the cursor (only when a dictionary /
    /// translation pack is installed; settings「资源包」).
    #[serde(default = "default_true")]
    pub translate_popup_enabled: bool,
    /// Recently edited documents (path, Unix seconds), newest
    /// first, capped by the editor. Paths only, never content.
    #[serde(default)]
    pub recent_edits: Vec<(String, i64)>,
    /// Touchpad gestures: pinch zoom (Ctrl+wheel) over the document
    /// and two-finger horizontal swipe to switch tabs.
    #[serde(default = "default_true")]
    pub touchpad_gestures: bool,
    /// Editor/preview font scale set by pinch zoom (0.7..=2.0).
    #[serde(default = "default_view_scale")]
    pub editor_font_scale: f32,
    /// Night eye-care warm overlay （夜间护眼）: master switch,
    /// optional schedule (local hours, wraps past midnight) and
    /// strength 0..=1. Default off.
    #[serde(default)]
    pub night_eye_enabled: bool,
    #[serde(default = "default_true")]
    pub night_eye_auto: bool,
    #[serde(default = "default_night_eye_start")]
    pub night_eye_start: u8,
    #[serde(default = "default_night_eye_end")]
    pub night_eye_end: u8,
    #[serde(default = "default_background_blur")]
    pub night_eye_strength: f32,
    /// Startup session restore （启动恢复）: reopen the tabs that
    /// were open last time. Only file paths + active index are
    /// stored, never document content; untitled/dirty buffers are
    /// not restored. Stripped from user-data exports (paths are
    /// this machine's business).
    #[serde(default = "default_true")]
    pub session_restore_enabled: bool,
    #[serde(default)]
    pub restore_tabs: Vec<String>,
    #[serde(default)]
    pub restore_active: usize,
    /// Editor/preview line height multiplier （行距快捷调，
    /// 1.1..=2.4, default 1.6); font size itself is
    /// `editor_font_scale` above, shared with pinch zoom.
    #[serde(default = "default_line_height")]
    pub editor_line_height: f32,
    /// Paragraph spacing in preview （段距， px 0..=32,
    /// default 4 = the old fixed gap).
    #[serde(default = "default_paragraph_spacing")]
    pub paragraph_spacing: f32,
    /// User quick phrases （快捷短语）: (name, text) pairs, merged
    /// over the built-ins; `{date}`/`{time}`/`{title}` expand on
    /// insert. Plain user data, exported with the settings.
    #[serde(default)]
    pub quick_phrases: Vec<(String, String)>,
    /// Auto-save （自动保存）: dirty documents that already have a
    /// path are written every `auto_save_interval_secs`. Untitled
    /// documents are never auto-saved (no surprise files).
    #[serde(default = "default_true")]
    pub auto_save_enabled: bool,
    #[serde(default = "default_auto_save_interval")]
    pub auto_save_interval_secs: u32,
    /// Accessibility （无障碍）: reduce motion (particle effects and
    /// other decorative animation off), large text (editor font
    /// scale boosted), high contrast (stronger borders/text in
    /// chrome surfaces). All default off.
    #[serde(default)]
    pub reduce_motion: bool,
    /// Interface animation strength （完整/减弱/关闭，设置「界面」
    /// 「动画效果」). Default full; `reduce_motion` above caps it
    /// at reduced. See `AnimationMode`.
    #[serde(default)]
    pub animation_mode: AnimationMode,
    #[serde(default)]
    pub large_text: bool,
    #[serde(default)]
    pub high_contrast: bool,
    /// First-run onboarding （首次引导） finished or skipped. The
    /// serde default is true so existing settings files (which
    /// predate the field) never see the guide; only a brand-new
    /// install (`Settings::default`) starts unfinished.
    #[serde(default = "default_true")]
    pub onboarding_done: bool,
    /// Performance panel （性能面板） overlay on/off.
    #[serde(default)]
    pub perf_panel: bool,
    /// Dark-mode schedule （深色定时）: between `dark_start` and
    /// `dark_end` (local hours, wraps past midnight) the dark
    /// theme applies, outside it the light theme. While enabled
    /// the schedule owns theme choice; picking a theme manually
    /// updates the current period's slot.
    #[serde(default)]
    pub dark_schedule_enabled: bool,
    #[serde(default = "default_dark_start")]
    pub dark_start: u8,
    #[serde(default = "default_dark_end")]
    pub dark_end: u8,
    #[serde(default = "default_light_theme_id")]
    pub light_theme_id: String,
    #[serde(default = "default_dark_theme_id")]
    pub dark_theme_id: String,
    /// Font manager （字体）: UI font family and editor
    /// (mono) font family; empty = theme default. Imported font
    /// files live in `fonts/` beside settings.json, recorded as
    /// (file name, family name) pairs.
    #[serde(default)]
    pub ui_font_family: String,
    #[serde(default)]
    pub editor_font_family: String,
    /// Document fonts by script + role （中文标题/中文正文/
    /// 英文标题/英文正文）; empty = theme default. Applied in
    /// preview with the other script as fallback, live.
    #[serde(default)]
    pub cn_heading_font_family: String,
    #[serde(default)]
    pub cn_body_font_family: String,
    #[serde(default)]
    pub en_heading_font_family: String,
    #[serde(default)]
    pub en_body_font_family: String,
    /// Document body font colour as #rrggbb; empty = theme.
    #[serde(default)]
    pub body_font_color: String,
    /// Callout cards （提醒框， Typora/GitHub `> [!note]`):
    /// (id, title, colour #rrggbb), user-editable in settings.
    #[serde(default = "default_callouts")]
    pub callouts: Vec<(String, String, String)>,
    #[serde(default)]
    pub imported_fonts: Vec<(String, String)>,
    /// Print preview （打印排版预览） choices: paper id
    /// (`a4`/`a5`/`letter`), orientation, margin preset index,
    /// body font size pt, header/footer on/off.
    #[serde(default = "default_print_paper")]
    pub print_paper: String,
    #[serde(default)]
    pub print_landscape: bool,
    #[serde(default = "default_print_margin")]
    pub print_margin_index: usize,
    #[serde(default = "default_print_font_pt")]
    pub print_font_pt: f32,
    #[serde(default = "default_true")]
    pub print_header_footer: bool,
    /// Keybinding overrides （快捷键自定义）: (action id,
    /// keystroke) pairs; empty keystroke disables the action.
    /// Actions without an entry keep their built-in default.
    #[serde(default)]
    pub keybinding_overrides: Vec<(String, String)>,
    /// Notification centre （通知中心）: record status reports
    /// for later reading; errors-only keeps failures and drops
    /// routine confirmations.
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default)]
    pub notifications_errors_only: bool,
    /// System integration （系统集成， settings「关于」): the user's
    /// choices for `.md`/`.van` file association, Explorer
    /// context menu, auto-start and shortcuts. The registry /
    /// shortcut files are the ground truth (the installer script
    /// writes them too); these fields remember the choice and are
    /// refreshed from the machine when settings open. Stripped
    /// from user-data exports — they describe this machine.
    #[serde(default)]
    pub integration_file_association: bool,
    #[serde(default)]
    pub integration_context_menu: bool,
    #[serde(default)]
    pub integration_auto_start: bool,
    #[serde(default)]
    pub integration_shortcuts: bool,
    /// Ambient spectrum strip above the status bar: on/off
    /// (default on, shows only while something plays), style
    /// and colour. Settings「主题」→「频谱」.
    #[serde(default = "default_true")]
    pub spectrum_enabled: bool,
    #[serde(default)]
    pub spectrum_style: SpectrumStyle,
    #[serde(default = "default_spectrum_color")]
    pub spectrum_color: String,
    /// Score playback highlight colour (current note + code
    /// line), same palette ids as the spectrum. Settings
    /// 「主题」→「频谱」→ 乐谱高亮颜色.
    #[serde(default = "default_spectrum_color")]
    pub score_highlight_color: String,
    /// Preview table cell row height in px (24..=64, default
    /// 36): cells get real breathing room; settings「编辑」
    /// slider tries it live on a sample table.
    #[serde(default = "default_table_row_height")]
    pub table_row_height: f32,
}

fn default_presentation_bg_color() -> String {
    "#20242E".to_owned()
}

fn default_table_row_height() -> f32 {
    36.
}

fn default_auto_save_interval() -> u32 {
    30
}

fn default_dark_start() -> u8 {
    19
}

fn default_dark_end() -> u8 {
    7
}

fn default_light_theme_id() -> String {
    eirvan_theme::DEFAULT_ID.to_owned()
}

fn default_dark_theme_id() -> String {
    "liquid-dark".to_owned()
}

fn default_print_paper() -> String {
    "a4".to_owned()
}

fn default_print_margin() -> usize {
    1
}

fn default_print_font_pt() -> f32 {
    12.
}

fn default_callouts() -> Vec<(String, String, String)> {
    [
        ("note", "提示", "#0969da"),
        ("tip", "技巧", "#1a7f37"),
        ("important", "重要", "#8250df"),
        ("warning", "警告", "#9a6700"),
        ("caution", "注意", "#cf222e"),
        ("summary", "总结", "#0f766e"),
        ("preface", "前言", "#57606a"),
    ]
    .into_iter()
    .map(|(id, title, color)| (id.to_owned(), title.to_owned(), color.to_owned()))
    .collect()
}

fn default_paragraph_spacing() -> f32 {
    4.
}

fn default_line_height() -> f32 {
    1.6
}

fn default_night_eye_start() -> u8 {
    19
}

fn default_night_eye_end() -> u8 {
    7
}

fn default_ai_provider() -> String {
    "custom".to_owned()
}

fn default_ai_context_chars() -> u32 {
    4000
}

fn default_ai_temperature() -> f32 {
    0.7
}

fn default_ai_timeout_secs() -> u32 {
    120
}

fn default_pomodoro_focus() -> u32 {
    25
}

fn default_pomodoro_short() -> u32 {
    5
}

fn default_pomodoro_long() -> u32 {
    15
}

fn default_pomodoro_every() -> u32 {
    4
}

pub const DEFAULT_SERVER_ENDPOINT: &str = "https://eirvan-api.kaikai122148.workers.dev";

fn default_server_endpoint() -> String {
    DEFAULT_SERVER_ENDPOINT.to_owned()
}

fn default_ambient_kind() -> String {
    "rain".to_owned()
}

fn default_ambient_volume() -> f32 {
    0.5
}

fn default_language_id() -> String {
    eirvan_i18n::FOLLOW_SYSTEM_ID.to_owned()
}

fn default_theme_id() -> String {
    eirvan_theme::DEFAULT_ID.to_owned()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            default_mode: DefaultMode::Preview,
            preview_default_migrated: true,
            default_source_split: true,
            keep_last_state: true,
            guide_page_sound: true,
            guide_floating: false,
            guide_float_rect: default_guide_float_rect(),
            ribbon_labels: true,
            ribbon_pinned: true,
            delete_particles: true,
            colorful_ui: true,
            window_glass: WindowGlass::default(),
            window_control_style: WindowControlStyle::default(),
            recent_vaults: Vec::new(),
            merge_output: MergeOutput::SourceDirAutoName,
            merge_keep_sources: true,
            theme_id: default_theme_id(),
            custom_theme: None,
            language_id: default_language_id(),
            folder_view_mode: default_folder_view_mode(),
            folder_view_scale: default_view_scale(),
            source_preview_ratio: default_source_preview_ratio(),
            list_column_widths: ListColumnWidths::default(),
            background_blur: default_background_blur(),
            background_image: None,
            background_scope: BackgroundScope::default(),
            background_crop: default_background_crop(),
            bg_opacity_tabs: default_bg_opacity(),
            bg_opacity_main: default_bg_opacity(),
            bg_opacity_sidebars: default_bg_opacity(),
            bg_blur_tabs: default_background_blur(),
            bg_blur_main: default_background_blur(),
            bg_blur_sidebars: default_background_blur(),
            device_report_enabled: false,
            usage_stats_enabled: true,
            server_endpoint: default_server_endpoint(),
            activation_code: String::new(),
            ambient_enabled: false,
            ambient_kind: default_ambient_kind(),
            ambient_volume: default_ambient_volume(),
            word_goal: 0,
            presentation_bg: PresentationBg::Theme,
            presentation_bg_color: default_presentation_bg_color(),
            export_watermark: String::new(),
            webdav_server: String::new(),
            webdav_username: String::new(),
            webdav_last_sync: String::new(),
            ocr_command: String::new(),
            pomodoro_focus_min: default_pomodoro_focus(),
            pomodoro_short_min: default_pomodoro_short(),
            pomodoro_long_min: default_pomodoro_long(),
            pomodoro_long_every: default_pomodoro_every(),
            ai_provider: default_ai_provider(),
            ai_endpoint: String::new(),
            ai_model: String::new(),
            ai_api_key: String::new(),
            ai_context_chars: default_ai_context_chars(),
            ai_send_scope: 0,
            ai_temperature: default_ai_temperature(),
            ai_timeout_secs: default_ai_timeout_secs(),
            ai_stream: false,
            translate_popup_enabled: true,
            recent_edits: Vec::new(),
            touchpad_gestures: true,
            editor_font_scale: default_view_scale(),
            night_eye_enabled: false,
            night_eye_auto: true,
            night_eye_start: default_night_eye_start(),
            night_eye_end: default_night_eye_end(),
            night_eye_strength: default_background_blur(),
            session_restore_enabled: true,
            restore_tabs: Vec::new(),
            restore_active: 0,
            editor_line_height: default_line_height(),
            paragraph_spacing: default_paragraph_spacing(),
            quick_phrases: Vec::new(),
            auto_save_enabled: true,
            auto_save_interval_secs: default_auto_save_interval(),
            reduce_motion: false,
            animation_mode: AnimationMode::Full,
            large_text: false,
            high_contrast: false,
            onboarding_done: false,
            perf_panel: false,
            dark_schedule_enabled: false,
            dark_start: default_dark_start(),
            dark_end: default_dark_end(),
            light_theme_id: default_light_theme_id(),
            dark_theme_id: default_dark_theme_id(),
            ui_font_family: String::new(),
            editor_font_family: String::new(),
            cn_heading_font_family: String::new(),
            cn_body_font_family: String::new(),
            en_heading_font_family: String::new(),
            en_body_font_family: String::new(),
            body_font_color: String::new(),
            callouts: default_callouts(),
            imported_fonts: Vec::new(),
            print_paper: default_print_paper(),
            print_landscape: false,
            print_margin_index: default_print_margin(),
            print_font_pt: default_print_font_pt(),
            print_header_footer: true,
            keybinding_overrides: Vec::new(),
            notifications_enabled: true,
            notifications_errors_only: false,
            integration_file_association: false,
            integration_context_menu: false,
            integration_auto_start: false,
            integration_shortcuts: false,
            spectrum_enabled: true,
            spectrum_style: SpectrumStyle::default(),
            spectrum_color: default_spectrum_color(),
            score_highlight_color: default_spectrum_color(),
            table_row_height: default_table_row_height(),
        }
    }
}

impl Settings {
    /// Animation strength actually applied: the accessibility
    /// reduce-motion switch caps the chosen mode at `Reduced`
    /// (it never turns animation back on when the user picked
    /// `Off` in the animation setting itself).
    pub fn effective_animation_mode(&self) -> AnimationMode {
        if self.reduce_motion && self.animation_mode == AnimationMode::Full {
            AnimationMode::Reduced
        } else {
            self.animation_mode
        }
    }

    /// The split ratio actually applied: bounded so neither pane can
    /// be dragged away entirely, NaN-proof against edited files.
    pub fn clamped_source_preview_ratio(&self) -> f32 {
        if self.source_preview_ratio.is_finite() {
            self.source_preview_ratio.clamp(0.2, 0.8)
        } else {
            default_source_preview_ratio()
        }
    }

    /// Floating guide rect actually applied: finite, sane size.
    pub fn clamped_guide_float_rect(&self) -> [f32; 4] {
        let [x, y, w, h] = self.guide_float_rect;
        if [x, y, w, h].iter().all(|v| v.is_finite()) {
            [
                x.clamp(0., 4000.),
                y.clamp(0., 3000.),
                w.clamp(420., 2400.),
                h.clamp(360., 1800.),
            ]
        } else {
            default_guide_float_rect()
        }
    }

    /// Document-library entry scale actually applied (clamped).
    pub fn clamped_folder_view_scale(&self) -> f32 {
        clamped_view_scale(self.folder_view_scale)
    }

    /// Editor font scale actually applied (clamped, NaN-proof).
    /// Large-text accessibility mode boosts it by a quarter so
    /// every surface that reads this scale grows together.
    pub fn clamped_editor_font_scale(&self) -> f32 {
        let base = if self.editor_font_scale.is_finite() {
            self.editor_font_scale.clamp(0.7, 2.0)
        } else {
            1.0
        };
        if self.large_text {
            (base * 1.25).clamp(0.7, 2.5)
        } else {
            base
        }
    }

    /// Auto-save interval actually applied (10s..=10min).
    pub fn clamped_auto_save_interval(&self) -> u32 {
        self.auto_save_interval_secs.clamp(10, 600)
    }

    /// Ambient volume actually applied (clamped, NaN-proof).
    pub fn clamped_ambient_volume(&self) -> f32 {
        clamped_unit(self.ambient_volume, default_ambient_volume())
    }

    /// Editor line height actually applied (clamped, NaN-proof).
    pub fn clamped_editor_line_height(&self) -> f32 {
        if self.editor_line_height.is_finite() {
            self.editor_line_height.clamp(1.1, 2.4)
        } else {
            default_line_height()
        }
    }

    /// Paragraph spacing actually applied (clamped, NaN-proof).
    pub fn clamped_paragraph_spacing(&self) -> f32 {
        if self.paragraph_spacing.is_finite() {
            self.paragraph_spacing.clamp(0., 32.)
        } else {
            default_paragraph_spacing()
        }
    }

    /// Table row height actually applied (clamped, NaN-proof).
    pub fn clamped_table_row_height(&self) -> f32 {
        if self.table_row_height.is_finite() {
            self.table_row_height.clamp(24., 64.)
        } else {
            default_table_row_height()
        }
    }

    /// Night eye-care strength actually applied (clamped).
    pub fn clamped_night_eye_strength(&self) -> f32 {
        clamped_unit(self.night_eye_strength, default_background_blur())
    }
}

impl Settings {
    /// Records a vault folder as most-recently opened (deduplicated,
    /// capped), so startup can restore it and the document library can
    /// offer the recent list.
    pub fn remember_vault(&mut self, path: &Path) {
        self.recent_vaults.retain(|recent| recent != path);
        self.recent_vaults.insert(0, path.to_owned());
        self.recent_vaults.truncate(8);
    }
}

#[derive(Debug)]
pub enum SettingsError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(v0) => write!(
                f,
                "{}",
                t("读写设置失败：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Json(v0) => write!(
                f,
                "{}",
                t("设置文件损坏：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<std::io::Error> for SettingsError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for SettingsError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Default settings file location: `%APPDATA%\EIRVAN\settings.json` on
/// Windows, `$XDG_CONFIG_HOME/eirvan/settings.json` (or `~/.config/...`)
/// elsewhere so tests and development builds work off Windows too.
pub fn default_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("EIRVAN").join("settings.json");
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(config).join("eirvan").join("settings.json");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("eirvan")
            .join("settings.json");
    }
    PathBuf::from("settings.json")
}

/// User-data folder: settings, layout and `backgrounds/` live
/// here together so a future one-click user-data export/import
/// packs the whole folder.
pub fn user_data_dir() -> PathBuf {
    default_path()
        .parent()
        .map(|parent| parent.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Full path of a stored background image by file name. The name
/// is reduced to its file-name component so a hand-edited
/// settings file cannot point outside the backgrounds folder.
pub fn background_image_path(name: &str) -> PathBuf {
    let file = Path::new(name)
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    user_data_dir().join("backgrounds").join(file)
}

impl Settings {
    /// Loads settings from `path`; a missing file means defaults.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut settings: Self = serde_json::from_str(&text)?;
                if !settings.preview_default_migrated {
                    settings.default_mode = DefaultMode::Preview;
                    settings.preview_default_migrated = true;
                }
                Ok(settings)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Loads from the default location, falling back to defaults on any
    /// error so a broken settings file never blocks startup.
    pub fn load_default() -> Self {
        Self::load(&default_path()).unwrap_or_default()
    }

    /// Writes settings atomically (temp file in the same directory, then
    /// rename), creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn save_default(&self) -> Result<(), SettingsError> {
        self.save(&default_path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_bg_resolves_opaque_colours() {
        assert_eq!(PresentationBg::Theme.rgb("#FF0000"), None);
        assert_eq!(PresentationBg::Black.rgb(""), Some((0., 0., 0.)));
        assert_eq!(PresentationBg::White.rgb(""), Some((1., 1., 1.)));
        assert_eq!(
            PresentationBg::Custom.rgb("#FF8000"),
            Some((1., 128. / 255., 0.))
        );
        // Malformed custom hex: deep-slate fallback, never panic.
        assert!(PresentationBg::Custom.rgb("nope").is_some());
        assert!(prefers_dark_text((1., 1., 1.)));
        assert!(!prefers_dark_text((0., 0., 0.)));
        assert_eq!(PresentationBg::Custom.next(), PresentationBg::Theme);
        // Old settings files without the fields load as theme.
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.presentation_bg, PresentationBg::Theme);
        assert_eq!(settings.presentation_bg_color, "#20242E");
    }

    #[test]
    fn window_control_style_defaults_to_mac_left_and_cycles() {
        assert_eq!(WindowControlStyle::default(), WindowControlStyle::MacLeft);
        assert!(!WindowControlStyle::MacLeft.on_right());
        assert!(WindowControlStyle::MacRight.on_right());
        assert!(WindowControlStyle::Windows.on_right());
        assert_eq!(
            WindowControlStyle::MacLeft.next(),
            WindowControlStyle::MacRight
        );
        assert_eq!(
            WindowControlStyle::MacRight.next(),
            WindowControlStyle::Windows
        );
        assert_eq!(
            WindowControlStyle::Windows.next(),
            WindowControlStyle::MacLeft
        );
        // Old settings files without the field keep Mac-left.
        let loaded: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(loaded.window_control_style, WindowControlStyle::MacLeft);
        // Stored values round-trip under their snake_case ids.
        let stored: Settings =
            serde_json::from_str(r#"{"window_control_style":"windows"}"#).unwrap();
        assert_eq!(stored.window_control_style, WindowControlStyle::Windows);
    }

    #[test]
    fn animation_mode_cycles_and_reduce_motion_caps_it() {
        assert_eq!(AnimationMode::Full.next(), AnimationMode::Reduced);
        assert_eq!(AnimationMode::Reduced.next(), AnimationMode::Off);
        assert_eq!(AnimationMode::Off.next(), AnimationMode::Full);
        assert!(AnimationMode::Full.decorative());
        assert!(!AnimationMode::Reduced.decorative());
        assert!(!AnimationMode::Off.enabled());
        assert_eq!(AnimationMode::Off.duration_scale(), 0.0);
        assert!(AnimationMode::Reduced.duration_scale() < 1.0);
        let mut settings = Settings::default();
        assert_eq!(settings.effective_animation_mode(), AnimationMode::Full);
        settings.reduce_motion = true;
        assert_eq!(settings.effective_animation_mode(), AnimationMode::Reduced);
        settings.animation_mode = AnimationMode::Off;
        assert_eq!(settings.effective_animation_mode(), AnimationMode::Off);
        // Old settings files without the field default to full.
        let loaded: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(loaded.animation_mode, AnimationMode::Full);
    }

    #[test]
    fn defaults_match_product_spec() {
        let settings = Settings::default();
        assert_eq!(settings.default_mode, DefaultMode::Preview);
        assert!(settings.default_source_split);
        assert!(settings.keep_last_state);
        assert!(settings.guide_page_sound);
        assert!(settings.ribbon_labels);
        assert!(settings.ribbon_pinned);
        assert_eq!(settings.merge_output, MergeOutput::SourceDirAutoName);
        assert!(settings.merge_keep_sources);
        assert_eq!(settings.theme_id, eirvan_theme::DEFAULT_ID);
        assert!(settings.custom_theme.is_none());
        assert_eq!(settings.folder_view_mode, FileViewMode::LargeIcons);
        assert_eq!(settings.folder_view_scale, 1.0);
        assert_eq!(settings.source_preview_ratio, 0.5);
        assert_eq!(settings.list_column_widths, ListColumnWidths::default());
    }

    #[test]
    fn missing_file_and_missing_fields_use_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());

        // Old files stored the old source default (never a user
        // choice — no UI sets it): first load migrates to preview
        // once and marks it, so it never flips again afterwards.
        std::fs::write(&path, r#"{"default_mode":"source"}"#).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.default_mode, DefaultMode::Preview);
        assert!(loaded.preview_default_migrated);
        // After migration a stored source choice is respected.
        std::fs::write(
            &path,
            r#"{"default_mode":"source","preview_default_migrated":true}"#,
        )
        .unwrap();
        assert_eq!(
            Settings::load(&path).unwrap().default_mode,
            DefaultMode::Source
        );
        std::fs::write(&path, r#"{"default_mode":"source"}"#).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert!(loaded.keep_last_state);
        assert!(loaded.guide_page_sound);
        assert!(loaded.ribbon_labels);
        // Fields added later default in old settings files.
        assert!(loaded.ribbon_pinned);
        assert_eq!(loaded.folder_view_scale, 1.0);
        assert_eq!(loaded.source_preview_ratio, 0.5);
        assert_eq!(loaded.list_column_widths, ListColumnWidths::default());
        // A file without the field gets the Preview default.
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(
            Settings::load(&path).unwrap().default_mode,
            DefaultMode::Preview
        );
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("settings.json");
        let settings = Settings {
            // Non-default on purpose: proves the stored choice
            // survives the round trip instead of the default
            // silently filling it back in.
            default_mode: DefaultMode::Source,
            default_source_split: false,
            keep_last_state: false,
            guide_page_sound: false,
            ribbon_labels: false,
            ribbon_pinned: false,
            recent_vaults: vec![PathBuf::from("D:/notes"), PathBuf::from("D:/work")],
            merge_output: MergeOutput::VaultRootAutoName,
            merge_keep_sources: false,
            folder_view_mode: FileViewMode::List,
            folder_view_scale: 1.35,
            source_preview_ratio: 0.35,
            list_column_widths: ListColumnWidths {
                name: 240.,
                modified: 140.,
                kind: 90.,
                size: 70.,
            },
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn split_ratio_and_column_widths_clamp() {
        let mut settings = Settings {
            source_preview_ratio: 0.95,
            ..Settings::default()
        };
        assert_eq!(settings.clamped_source_preview_ratio(), 0.8);
        settings.source_preview_ratio = f32::NAN;
        assert_eq!(settings.clamped_source_preview_ratio(), 0.5);
        let widths = ListColumnWidths {
            name: 10.,
            modified: f32::INFINITY,
            kind: 5000.,
            size: 90.,
        }
        .clamped();
        assert_eq!(widths.name, 80.);
        assert_eq!(widths.modified, ListColumnWidths::default().modified);
        assert_eq!(widths.kind, 900.);
        assert_eq!(widths.size, 90.);
    }

    #[test]
    fn view_scale_clamps() {
        // Out-of-range / NaN values from an edited file clamp
        // instead of breaking the layout.
        let mut settings = Settings {
            folder_view_scale: 9.0,
            ..Settings::default()
        };
        assert_eq!(settings.clamped_folder_view_scale(), VIEW_SCALE_MAX);
        settings.folder_view_scale = 0.1;
        assert_eq!(settings.clamped_folder_view_scale(), VIEW_SCALE_MIN);
        settings.folder_view_scale = f32::NAN;
        assert_eq!(settings.clamped_folder_view_scale(), 1.0);
        settings.folder_view_scale = f32::INFINITY;
        assert_eq!(settings.clamped_folder_view_scale(), 1.0);
        settings.folder_view_scale = 1.25;
        assert_eq!(settings.clamped_folder_view_scale(), 1.25);
        assert_eq!(clamped_view_scale(0.6), 0.6);
        assert_eq!(clamped_view_scale(1.6), 1.6);
    }

    #[test]
    fn old_settings_with_left_view_keys_still_load() {
        // The left 「文件」 panel merged into the document library, so
        // left_view_mode / left_view_scale are gone; old settings.json
        // files still carrying them must load (serde ignores unknown
        // fields), keep their folder view, and default ribbon_pinned
        // to pinned since the key predates it.
        let loaded: Settings = serde_json::from_str(
            r#"{"left_view_mode":"list","left_view_scale":0.8,
                "folder_view_mode":"small_icons","folder_view_scale":1.35}"#,
        )
        .unwrap();
        assert_eq!(loaded.folder_view_mode, FileViewMode::SmallIcons);
        assert_eq!(loaded.folder_view_scale, 1.35);
        assert!(loaded.ribbon_pinned);
        // An explicitly unpinned ribbon round-trips as unpinned.
        let loaded: Settings = serde_json::from_str(r#"{"ribbon_pinned":false}"#).unwrap();
        assert!(!loaded.ribbon_pinned);
    }

    #[test]
    fn ctrl_wheel_zoom_walks_list_small_large() {
        // Shrinking past small icons lands in the list; growing
        // past the list lands in small, then large icons.
        assert_eq!(
            zoomed_view(FileViewMode::SmallIcons, 0.7, -1),
            (FileViewMode::List, 1.0)
        );
        assert_eq!(
            zoomed_view(FileViewMode::List, 1.0, 1),
            (FileViewMode::SmallIcons, 0.7)
        );
        assert_eq!(
            zoomed_view(FileViewMode::SmallIcons, 1.2, 1),
            (FileViewMode::LargeIcons, 0.7)
        );
        assert_eq!(
            zoomed_view(FileViewMode::LargeIcons, 0.7, -1),
            (FileViewMode::SmallIcons, 1.2)
        );
        // Ends clamp: smallest is the list, biggest large icons.
        assert_eq!(
            zoomed_view(FileViewMode::List, 0.8, -3),
            (FileViewMode::List, 0.8)
        );
        assert_eq!(
            zoomed_view(FileViewMode::LargeIcons, 1.6, 3),
            (FileViewMode::LargeIcons, 1.6)
        );
        // A slider size between rungs snaps to the nearest rung
        // of its own mode first.
        assert_eq!(
            zoomed_view(FileViewMode::LargeIcons, 1.1, 1),
            (FileViewMode::LargeIcons, 1.2)
        );
        assert_eq!(
            zoomed_view(FileViewMode::List, 1.6, 1),
            (FileViewMode::SmallIcons, 0.7)
        );
    }

    #[test]
    fn remember_vault_dedupes_and_caps() {
        let mut settings = Settings::default();
        for index in 0..10 {
            settings.remember_vault(Path::new(&format!("vault-{index}")));
        }
        assert_eq!(settings.recent_vaults.len(), 8);
        assert_eq!(settings.recent_vaults[0], PathBuf::from("vault-9"));
        settings.remember_vault(Path::new("vault-5"));
        assert_eq!(settings.recent_vaults[0], PathBuf::from("vault-5"));
        assert_eq!(
            settings
                .recent_vaults
                .iter()
                .filter(|path| *path == &PathBuf::from("vault-5"))
                .count(),
            1
        );
    }
    #[test]
    fn background_format_sniffed_by_content() {
        assert_eq!(
            background_image_extension(b"\x89PNG\r\n\x1a\nrest"),
            Some("png")
        );
        assert_eq!(
            background_image_extension(b"\xff\xd8\xff\xe0rest"),
            Some("jpg")
        );
        assert_eq!(
            background_image_extension(b"<?xml version=\"1.0\"?><svg xmlns=\"x\"></svg>"),
            Some("svg")
        );
        // A renamed text/exe file is rejected whatever it is called.
        assert_eq!(background_image_extension(b"MZ\x90\x00"), None);
        assert_eq!(background_image_extension(b"plain text"), None);
        assert_eq!(background_image_extension(b""), None);
    }

    #[test]
    fn background_defaults_and_clamps() {
        let settings = Settings::default();
        assert_eq!(settings.background_blur, 0.5);
        assert_eq!(settings.background_scope, BackgroundScope::All);
        assert_eq!(settings.background_crop, [0., 0., 1., 1.]);
        assert_eq!(clamped_unit(2., 0.5), 1.);
        assert_eq!(clamped_unit(-1., 0.5), 0.);
        assert_eq!(clamped_unit(f32::NAN, 0.5), 0.5);
        assert_eq!(
            clamped_background_crop([0.9, 0.9, 1., 1.]),
            [0., 0., 1., 1.]
        );
        assert_eq!(
            clamped_background_crop([f32::NAN, 0., 1., 1.]),
            [0., 0., 1., 1.]
        );
        // Old settings files without the new fields still load.
        let loaded: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(loaded.background_blur, 0.5);
        assert!(loaded.background_image.is_none());
    }

    #[test]
    fn window_glass_defaults_mica_and_veil_keeps_contrast() {
        assert_eq!(Settings::default().window_glass, WindowGlass::Mica);
        let loaded: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(loaded.window_glass, WindowGlass::Mica);
        // Cycle visits every material and returns to off.
        let mut glass = WindowGlass::Off;
        for _ in 0..4 {
            glass = glass.next();
        }
        assert_eq!(glass, WindowGlass::Off);
        assert_eq!(WindowGlass::Off.veil_alpha(0.5), None);
        // Veil alpha grows with blur, never drops under the
        // readability floor, and survives a hand-edited NaN.
        let clear = WindowGlass::Acrylic.veil_alpha(0.).unwrap();
        let frosted = WindowGlass::Acrylic.veil_alpha(1.).unwrap();
        assert!((0.35..=0.9).contains(&clear) && clear < frosted);
        assert!(WindowGlass::Mica.veil_alpha(f32::NAN).unwrap() > 0.35);
    }

    #[test]
    fn background_path_stays_in_user_data() {
        let path = background_image_path("../../etc/passwd.png");
        assert!(path.ends_with("backgrounds/passwd.png"));
    }
}
