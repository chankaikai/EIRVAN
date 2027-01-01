//! Maps a pure-data theme package (`eirvan-theme`) onto the
//! gpui-component global theme, so every surface that reads
//! `cx.theme()` — title bar, menu bar, ribbon, workspaces, editor,
//! preview, status bar, settings page, guide book, merge dialog,
//! update popovers — switches together, in every window.

use eirvan_theme::{Mode, ThemePackage, parse_color};
use gpui::{App, Hsla, Rgba, WindowAppearance, px};
use gpui_component::{Theme, ThemeColor, ThemeMode};

fn color(value: &str) -> Hsla {
    let (r, g, b, a) = parse_color(value).unwrap_or((0., 0., 0., 1.));
    Rgba { r, g, b, a }.into()
}

/// Lightens (positive) or darkens (negative) by shifting lightness.
fn shift(color: Hsla, amount: f32) -> Hsla {
    Hsla {
        l: (color.l + amount).clamp(0., 1.),
        ..color
    }
}

/// Hover/active direction: light themes darken on hover, dark
/// themes lighten.
fn hover(color: Hsla, dark: bool) -> Hsla {
    shift(color, if dark { 0.05 } else { -0.04 })
}

fn active(color: Hsla, dark: bool) -> Hsla {
    shift(color, if dark { 0.09 } else { -0.08 })
}

/// Builds the full component colour set from the package tokens.
/// Fields the package does not name (button variants, list, tab,
/// table, sidebar…) derive from the named tokens so no surface is
/// left half-themed.
fn theme_colors(package: &ThemePackage, veil: Option<f32>) -> ThemeColor {
    let t = &package.colors;
    let dark = package.mode.is_dark();
    // True window glass: the system Mica/acrylic material sits
    // behind the window, so the theme base becomes a veil over
    // it instead of an opaque fill (the Root surface paints
    // `background`; opaque would hide the material entirely).
    // Solid surfaces keep a higher alpha so lists/editor stay
    // readable; glass tokens already carry their own alpha.
    let background = match veil {
        Some(alpha) => color(&t.background).opacity(alpha),
        None => color(&t.background),
    };
    let surface = match veil {
        Some(_) => color(&t.surface).opacity(0.92),
        None => color(&t.surface),
    };
    let glass = color(&t.glass);
    let glass_sidebar = color(&t.glass_sidebar);
    let foreground = color(&t.foreground);
    let muted = color(&t.muted);
    let muted_foreground = color(&t.muted_foreground);
    let primary = color(&t.primary);
    let primary_foreground = color(&t.primary_foreground);
    let accent = color(&t.accent);
    let accent_foreground = color(&t.accent_foreground);
    let secondary = color(&t.secondary);
    let secondary_foreground = color(&t.secondary_foreground);
    let border = color(&t.border);
    let danger = color(&t.danger);
    let danger_foreground = color(&t.danger_foreground);
    let success = color(&t.success);
    let success_foreground = color(&t.success_foreground);
    let warning = color(&t.warning);
    let warning_foreground = color(&t.warning_foreground);
    let info = color(&t.info);
    let info_foreground = color(&t.info_foreground);

    let mut colors = if dark {
        *ThemeColor::dark()
    } else {
        *ThemeColor::light()
    };
    colors.background = background;
    colors.foreground = foreground;
    colors.border = border;
    colors.input = color(&t.input);
    colors.ring = color(&t.ring);
    colors.caret = color(&t.caret);
    colors.selection = color(&t.selection);
    colors.link = color(&t.link);
    colors.link_hover = hover(colors.link, dark);
    colors.link_active = active(colors.link, dark);
    colors.muted = muted;
    colors.muted_foreground = muted_foreground;
    colors.accent = accent;
    colors.accent_foreground = accent_foreground;
    colors.primary = primary;
    colors.primary_hover = hover(primary, dark);
    colors.primary_active = active(primary, dark);
    colors.primary_foreground = primary_foreground;
    colors.secondary = secondary;
    colors.secondary_hover = hover(secondary, dark);
    colors.secondary_active = active(secondary, dark);
    colors.secondary_foreground = secondary_foreground;
    colors.danger = danger;
    colors.danger_hover = hover(danger, dark);
    colors.danger_active = active(danger, dark);
    colors.danger_foreground = danger_foreground;
    colors.success = success;
    colors.success_hover = hover(success, dark);
    colors.success_active = active(success, dark);
    colors.success_foreground = success_foreground;
    colors.warning = warning;
    colors.warning_hover = hover(warning, dark);
    colors.warning_active = active(warning, dark);
    colors.warning_foreground = warning_foreground;
    colors.info = info;
    colors.info_hover = hover(info, dark);
    colors.info_active = active(info, dark);
    colors.info_foreground = info_foreground;
    // Only the workspace side bars and the main window surface
    // keep translucent glass. Popovers/dialogs/menus are opaque
    // frosted: the surface colour nudged toward the theme's
    // primary so it still reads as frosted glass matched to the
    // theme, but text behind a dialog can never show through
    // (the old `glass` alpha made every tool dialog see-through).
    colors.popover = Hsla {
        h: primary.h,
        s: (surface.s + primary.s * 0.18).min(1.),
        l: surface.l,
        a: 1.,
    };
    colors.popover_foreground = foreground;
    colors.sidebar = glass_sidebar;
    colors.sidebar_foreground = foreground;
    colors.sidebar_border = border;
    colors.sidebar_accent = accent;
    colors.sidebar_accent_foreground = accent_foreground;
    colors.sidebar_primary = primary;
    colors.sidebar_primary_foreground = primary_foreground;
    colors.title_bar = glass;
    colors.title_bar_border = border;
    colors.status_bar = glass;
    colors.status_bar_border = border;
    colors.accordion = surface;
    colors.group_box = surface;
    colors.group_box_foreground = foreground;
    colors.description_list_label = muted;
    colors.description_list_label_foreground = muted_foreground;
    colors.list = surface;
    colors.list_hover = muted.opacity(0.55);
    colors.list_active = accent;
    colors.list_active_border = primary;
    colors.list_even = muted.opacity(0.35);
    colors.list_head = muted;
    colors.list_highlight_foreground = primary;
    colors.tab = muted.opacity(0.6);
    colors.tab_active = surface;
    colors.tab_active_foreground = foreground;
    colors.tab_foreground = muted_foreground;
    colors.tab_bar = glass_sidebar;
    // Workspace panel tabs use the segmented variant: the bar is
    // the same frosted glass as the side workspaces, and the
    // selected tab floats on it as a rounded rectangle.
    colors.tab_bar_segmented = glass_sidebar;
    colors.table = surface;
    colors.table_active = accent;
    colors.table_active_border = primary;
    colors.table_even = muted.opacity(0.35);
    colors.table_head = muted;
    colors.table_head_foreground = muted_foreground;
    colors.table_foot = muted;
    colors.table_foot_foreground = muted_foreground;
    colors.table_hover = muted.opacity(0.55);
    colors.table_row_border = border;
    colors.button = secondary;
    colors.button_hover = hover(secondary, dark);
    colors.button_active = active(secondary, dark);
    colors.button_foreground = secondary_foreground;
    colors.button_primary = primary;
    colors.button_primary_hover = hover(primary, dark);
    colors.button_primary_active = active(primary, dark);
    colors.button_primary_foreground = primary_foreground;
    colors.button_secondary = secondary;
    colors.button_secondary_hover = hover(secondary, dark);
    colors.button_secondary_active = active(secondary, dark);
    colors.button_secondary_foreground = secondary_foreground;
    colors.button_danger = danger;
    colors.button_danger_hover = hover(danger, dark);
    colors.button_danger_active = active(danger, dark);
    colors.button_danger_foreground = danger_foreground;
    colors.button_success = success;
    colors.button_success_hover = hover(success, dark);
    colors.button_success_active = active(success, dark);
    colors.button_success_foreground = success_foreground;
    colors.button_warning = warning;
    colors.button_warning_hover = hover(warning, dark);
    colors.button_warning_active = active(warning, dark);
    colors.button_warning_foreground = warning_foreground;
    colors.button_info = info;
    colors.button_info_hover = hover(info, dark);
    colors.button_info_active = active(info, dark);
    colors.button_info_foreground = info_foreground;
    colors.drag_border = primary;
    colors.drop_target = accent;
    colors.progress_bar = primary;
    colors.scrollbar = border.opacity(0.4);
    colors.scrollbar_thumb = muted_foreground.opacity(0.45);
    colors.scrollbar_thumb_hover = muted_foreground.opacity(0.7);
    colors.skeleton = muted;
    colors.slider_bar = muted;
    colors.slider_thumb = primary;
    colors.switch = muted;
    colors.switch_thumb = surface;
    colors.overlay = color(&t.shadow);
    colors.window_border = border;
    colors.chart_1 = color(&t.chart_1);
    colors.chart_2 = color(&t.chart_2);
    colors.chart_3 = color(&t.chart_3);
    colors.chart_4 = color(&t.chart_4);
    colors.chart_5 = color(&t.chart_5);
    colors.chart_bullish = success;
    colors.chart_bearish = danger;
    colors.chart_grid = border;
    colors.red = danger;
    colors.red_light = hover(danger, !dark);
    colors.green = success;
    colors.green_light = hover(success, !dark);
    colors.blue = info;
    colors.blue_light = hover(info, !dark);
    colors.yellow = warning;
    colors.yellow_light = hover(warning, !dark);
    colors.magenta = color(&t.chart_5);
    colors.magenta_light = hover(colors.magenta, !dark);
    colors.cyan = color(&t.chart_2);
    colors.cyan_light = hover(colors.cyan, !dark);
    colors
}

/// Applies a theme package to the global component theme and
/// refreshes every window. `follow_system` leaves the OS window
/// appearance alone; otherwise the window chrome is pinned to the
/// theme's light/dark so edges match.
pub fn apply(package: &ThemePackage, follow_system: bool, veil: Option<f32>, cx: &mut App) {
    let mode = match package.mode {
        Mode::Light => ThemeMode::Light,
        Mode::Dark => ThemeMode::Dark,
    };
    // Setting the mode loads that mode's registered config (and its
    // highlight theme), which would overwrite colours edited in the
    // same closure — so switch mode first, then paint our tokens.
    if Theme::global(cx).mode != mode {
        Theme::update(cx, |theme| theme.mode = mode);
    }
    let colors = theme_colors(package, veil);
    Theme::update(cx, |theme| {
        theme.colors = colors;
        theme.radius = px(package.radius);
        // Workspace panel tabs (Segmented) take radius_lg; the
        // full theme value made their corners look heavy, so cap
        // it — still clearly rounded, just a smaller arc.
        theme.radius_lg = px(package.radius_lg.min(12.));
        theme.font_size = px(package.font_size);
        theme.mono_font_size = px(package.mono_font_size);
        theme.shadow = true;
        // Drop-placeholder spring: the component default
        // (280ms, damping 0.85) overshoots its target, so while
        // dragging a workspace panel the placeholder glided
        // past / lagged behind the cursor and showed a landing
        // spot the pointer had not reached. A pointer-driven
        // indicator must track the pointer: faster response,
        // no overshoot.
        theme.motion.spring_move =
            gpui_base::Spring::new(std::time::Duration::from_millis(110)).with_damping(1.0);
    });
    cx.set_window_appearance(if follow_system {
        None
    } else {
        Some(match package.mode {
            Mode::Light => WindowAppearance::Light,
            Mode::Dark => WindowAppearance::Dark,
        })
    });
}

/// True when the OS currently reports a dark appearance.
pub fn system_is_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}
