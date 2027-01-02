//! EIRVAN design tokens — one visual language for every box.
//!
//! Direction (new skill set, 2027-01-01): a quiet writing desk.
//! Character: calm, exact, a little warm. World: paper, ink and
//! frosted glass matched to the theme. The document is the one
//! bright element; every chrome surface stays quiet — opaque
//! frosted popover colour, hairline border, one soft shadow,
//! no gradient, no glow (folder fan / guide curl / music covers
//! keep their material gradients by user rule).
//!
//! Radius ladder (nested surfaces concentric: inner ≈ outer −
//! padding): control 8 · row 10 · card 12 · panel/menu 14 ·
//! dialog/drawer 16 · pill only for intentional pills.
//! Spacing on the 4px grid: panel padding 16, group gap 12,
//! row gap 8, tight gap 4. Borders are hairlines: shell 0.72,
//! inner row 0.55 of the theme border colour. Elevation by
//! layer only: dialog/toast shadow_lg, menu/popover shadow_md,
//! in-flow cards no shadow (hairline + surface step instead).
//!
//! Motion (emilkowalski rules): strong ease-out, durations by
//! frequency — press 120ms, menu/popover 240ms, panel/dialog
//! 340ms, drawer 380ms, toast 300ms; exits faster than entrances
//! where an exit state exists; only opacity + offset (GPUI has
//! no element scale, offset is the transform equivalent and is
//! applied as margin on an absolutely-anchored shell so layout
//! of siblings never moves). Reduced mode: fade only, shorter.
//! Off / reduced-motion: end state immediately. Keyboard-first
//! surfaces (command palette) do not animate at all.

use super::*;

/// Radius ladder, px.
pub(super) mod radius {
    pub const CONTROL: f32 = 8.;
    pub const ROW: f32 = 10.;
    pub const CARD: f32 = 12.;
    pub const PANEL: f32 = 14.;
    pub const DIALOG: f32 = 16.;
}

/// Spacing tokens, px (4px grid).
pub(super) mod spacing {
    /// Gap between ribbon groups, each side of the divider
    /// (Word-style: groups breathe, a hairline separates them).
    pub const RIBBON_GROUP_GAP: f32 = 12.;
    /// Ribbon group inner horizontal padding.
    pub const RIBBON_GROUP_PAD: f32 = 8.;
    /// Ribbon divider height: spans both button rows, stops
    /// short of the caption line and the body edges.
    pub const RIBBON_DIVIDER_H: f32 = 74.;
    /// Ribbon body height: two 36px button rows + gaps + the
    /// group caption line pinned just above the bottom edge.
    /// Every tab is exactly this tall, expanded or animating.
    pub const RIBBON_BODY_H: f32 = 100.;
    /// One ribbon button row (icon over label).
    pub const RIBBON_ROW_H: f32 = 36.;
    /// Group caption line height (子类标题), always the last
    /// line above the ribbon's bottom border.
    pub const RIBBON_CAPTION_H: f32 = 16.;
    /// Ribbon icon sizes: large stacked buttons / dense small
    /// buttons. 15/14 read as shrunk on a real machine; these
    /// are the original generous sizes (icon + 13px label line
    /// still fits the 36px row).
    pub const RIBBON_ICON: f32 = 20.;
    pub const RIBBON_ICON_SMALL: f32 = 18.;
    /// Focus-mode reading column: preview page centred at a
    /// comfortable measure instead of stretching full width.
    pub const FOCUS_COLUMN_W: f32 = 880.;
}

/// Hairline border alphas by layer.
pub(super) mod hairline {
    pub const SHELL: f32 = 0.72;
    pub const ROW: f32 = 0.55;
    pub const DIVIDER: f32 = 0.45;
}

/// Motion durations by frequency tier, ms (designed values;
/// `motion_duration` scales them by animation mode).
pub(super) mod duration {
    pub const MENU: u64 = 240;
    pub const PANEL: u64 = 340;
    pub const DRAWER: u64 = 380;
    pub const TOAST: u64 = 300;
    pub const EXIT: u64 = 220;
}

/// Announcement centre colour tokens （公告栏五彩缤纷）: the one
/// deliberately colourful surface — mainstream-app category
/// colours, solid only, zero gradients. The panel itself lives in
/// `crates/update-ui` (shared with the admin program) and mirrors
/// these alphas; the colours are theme tokens (info / chart_1..5 /
/// danger / success / warning) so every theme restyles both.
/// Category mapping: 服务器公告 info · 反馈回复 chart_2 ·
/// 我的反馈工单 chart_4 · 未读公告 chart_1 · 历史公告 chart_5 ·
/// 重要 danger. Motion is paired: 220ms out of the bell, 160ms
/// back into it, detail slide 180ms, all interruptible.
// The panel-side alphas are consumed in crates/update-ui, which
// cannot import this module; they are recorded here as the token
// source both sides mirror, hence dead_code on the host side.
#[allow(dead_code)]
pub(super) mod announcement {
    /// Icon-chip tile tint alpha.
    pub const CHIP_BG_ALPHA: f32 = 0.16;
    /// Category/status pill tint alpha.
    pub const PILL_BG_ALPHA: f32 = 0.14;
    /// Card tint alpha.
    pub const CARD_BG_ALPHA: f32 = 0.06;
    /// Card coloured-hairline alpha.
    pub const CARD_BORDER_ALPHA: f32 = 0.32;
    /// Card hover tint alpha.
    pub const CARD_HOVER_ALPHA: f32 = 0.12;
    /// Bell backdrop tint while unread announcements wait.
    pub const BELL_UNREAD_ALPHA: f32 = 0.16;
}

/// Strong ease-out (emil `--ease-out: cubic-bezier(0.23,1,0.32,1)`
/// approximated by its polynomial fit): fast start, long settle,
/// never overshoots. Entrances and exits both use it; nothing
/// in the chrome bounces.
pub(super) fn ease_out_strong(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powf(2.4)
}

/// Drawer curve (iOS-like, emil `--ease-drawer`): even faster
/// start for large surfaces sliding from an edge.
pub(super) fn ease_drawer(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powf(2.8)
}

/// Apply the shared floating-shell treatment to a div: opaque
/// frosted popover surface, hairline border, panel radius,
/// one soft shadow, occluded. `dialog` picks the dialog tier
/// (larger radius + stronger shadow) over the panel tier.
pub(super) fn floating_shell(div: gpui::Div, dialog: bool, cx: &App) -> gpui::Div {
    div.rounded(px(if dialog {
        radius::DIALOG
    } else {
        radius::PANEL
    }))
    .border_1()
    .border_color(cx.theme().border.opacity(hairline::SHELL))
    .bg(cx.theme().popover)
    .text_color(cx.theme().popover_foreground)
    .when(dialog, |this| this.shadow_lg())
    .when(!dialog, |this| this.shadow_md())
    .occlude()
}

/// Small icon chip for panel headers: the one place a tint of
/// colour may live in the chrome (colourful mode), on a quiet
/// muted tile so headers read as one family.
pub(super) fn header_chip(
    icon: gpui_kit_assets::IconName,
    tint: Option<gpui::Hsla>,
    cx: &App,
) -> gpui::Div {
    div()
        .flex_none()
        .size(px(26.))
        .rounded(px(radius::CONTROL))
        .bg(cx.theme().muted.opacity(0.6))
        .flex()
        .items_center()
        .justify_center()
        .child(
            gpui_component::Icon::new(icon)
                .small()
                .text_color(tint.unwrap_or(cx.theme().muted_foreground)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn radius_ladder_is_nested_and_ordered() {
        assert!(radius::CONTROL < radius::ROW);
        assert!(radius::ROW < radius::CARD);
        assert!(radius::CARD < radius::PANEL);
        assert!(radius::PANEL < radius::DIALOG);
        // Concentric: panel 14 with 16 padding would go negative,
        // so inner rows use the row tier, never the panel tier.
        assert!(radius::ROW >= 4.);
    }

    #[test]
    fn easings_land_without_overshoot() {
        for ease in [ease_out_strong, ease_drawer] {
            assert_eq!(ease(0.), 0.);
            assert_eq!(ease(1.), 1.);
            let mut previous = 0.;
            for step in 0..=20 {
                let value = ease(step as f32 / 20.);
                assert!((0. ..=1.).contains(&value));
                assert!(value >= previous);
                previous = value;
            }
            // Strong ease-out: most of the travel happens early.
            assert!(ease(0.5) > 0.7 && ease(0.5) < 0.9);
        }
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn durations_follow_frequency_tiers() {
        assert!(duration::MENU < duration::PANEL);
        assert!(duration::PANEL <= duration::DRAWER);
        assert!(duration::EXIT < duration::PANEL);
        assert!(duration::DRAWER <= 400);
    }
}
