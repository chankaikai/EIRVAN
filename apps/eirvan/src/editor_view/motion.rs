//! Animation suite （动画全套） + update popup （更新弹窗）.
//!
//! One switch drives everything: settings「界面」→「动画效果」
//! （完整/减弱/关闭， `eirvan_settings::AnimationMode`), capped at
//! reduced by the accessibility reduce-motion switch, and gated
//! remotely by the `animations` feature-registry entry. `Off`
//! (or the remote switch) renders every surface in its end state
//! and also sets GPUI's own `App::set_reduce_motion`, so the
//! pre-existing spring/animation elements (fan cards, guide page
//! turn, delete particles) stop too instead of only the new ones.
//!
//! Surfaces: panel elastic transitions (overlay shells, search
//! results, announcement panel), tab slide-in with width make-room,
//! ribbon/tab button press feedback, folder-scroll inertia, theme
//! crossfade, guide page cast shadow (guide_book.rs), loading
//! skeletons, smooth typewriter caret trail, selection-highlight
//! spread, fan-card shadow lift (fan_glass.rs) and the slide-in
//! notification toast. The update popup lives bottom-right above
//! the toast: new version found, silent install / update later /
//! view notes, real download progress, restart prompt when done.
//!
//! Boundaries stated in the guide: GPUI has no element scale or
//! text rotation, so elasticity is offset + opacity + width with
//! an overshoot ease, not a true scale spring; the editor caret
//! itself is painted by gpui-component, so the smooth caret is a
//! gliding trail bar that fades out as it lands on the native
//! caret (hiding the native caret would also hide it in every
//! search/name/settings input, which this overlay does not draw).

use super::*;
use eirvan_settings::AnimationMode;
use gpui::Focusable as _;
use std::time::Instant;

/// Slide-in toast for the latest status report （通知滑入）.
/// `seq` restarts the slide animation per report and lets the
/// auto-dismiss timer ignore stale generations.
pub(super) struct Toast {
    pub text: SharedString,
    pub seq: u64,
    /// Exit in flight: fading/sliding out (160ms, faster than
    /// the entrance) before removal. A newer report replaces
    /// it instantly — exits never queue behind entrances.
    pub closing: bool,
}

/// Theme crossfade state: previous background colour fading out
/// over the new theme. Shared across windows (see SharedState).
pub(super) struct ThemeFade {
    pub from: gpui::Hsla,
    pub started: Instant,
    pub generation: u64,
}

/// Smoothed caret trail position (window px) + timing.
pub(super) struct CaretSmooth {
    pub x: f32,
    pub y: f32,
    pub h: f32,
    pub last_frame: Instant,
    /// When the trail last settled on the native caret; the bar
    /// fades out after this so only the native blinking caret
    /// remains at rest.
    pub settled_at: Option<Instant>,
}

// ---- Pure motion math (unit-tested) ----

pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Panel entrance pose at raw progress `t`: (vertical offset px,
/// opacity). Full is a short strong ease-out rise;
/// reduced is a fade with a whisper of movement; off is there.
pub(super) fn panel_pose(t: f32, mode: AnimationMode) -> (f32, f32) {
    // Emil rules: strong ease-out, no overshoot/bounce in chrome,
    // a few px of rise only. Reduced = fade with a whisper of
    // movement; off = end state.
    match mode {
        AnimationMode::Full => (
            (1. - design::ease_out_strong(t)) * 28.,
            design::ease_out_strong((t * 1.6).min(1.)),
        ),
        AnimationMode::Reduced => (
            (1. - design::ease_out_strong(t)) * 3.,
            design::ease_out_strong((t * 1.6).min(1.)),
        ),
        AnimationMode::Off => (0., 1.),
    }
}

/// Menu/popover entrance pose: smaller and faster than a panel,
/// anchored feel — 6px rise, no overshoot.
pub(super) fn menu_pose(t: f32, mode: AnimationMode) -> (f32, f32) {
    match mode {
        AnimationMode::Full => (
            (1. - design::ease_out_strong(t)) * 16.,
            design::ease_out_strong((t * 1.8).min(1.)),
        ),
        AnimationMode::Reduced => (0., design::ease_out_strong(t)),
        AnimationMode::Off => (0., 1.),
    }
}

/// Drawer pose from a mid-flight shown-factor, for paired
/// enter/exit (settings drawer): closing retraces the entrance
/// path back to its edge instead of unmounting instantly.
pub(super) fn drawer_pose_from(
    t: f32,
    mode: AnimationMode,
    distance: f32,
    from: f32,
    closing: bool,
) -> (f32, f32) {
    let factor = match mode {
        AnimationMode::Off => {
            if closing {
                0.
            } else {
                1.
            }
        }
        _ => {
            let eased = design::ease_drawer(t);
            if closing {
                from * (1. - eased)
            } else {
                from + (1. - from) * eased
            }
        }
    };
    let offset = match mode {
        AnimationMode::Full => (1. - factor) * distance,
        _ => 0.,
    };
    (offset, factor.clamp(0., 1.))
}

/// Sidebar veil opacity at shown-factor `factor`. The veil
/// is only a translucent tint cue sliding with the sidebar —
/// never an opaque sheet. The previous near-opaque (0.96)
/// panel-coloured blank rectangle WAS the white sidebar
/// flashing over the document on close (user screenshot:
/// a big empty white panel, content already gone): in light
/// themes background/popover mixes are near-white, so any
/// blank opaque sheet reads as a white flash no matter how
/// it is tinted. Cap the tint low enough that the real
/// panels/document always show through; motion visibility
/// comes from the slide + accent edge, not from covering.
pub(super) fn sidebar_veil_opacity(factor: f32, _closing: bool) -> f32 {
    (1. - factor.clamp(0., 1.)) * 0.16
}

/// Horizontal slide-in pose (toast / update popup from the right
/// edge): (horizontal offset px, opacity).
pub(super) fn slide_pose(t: f32, mode: AnimationMode, distance: f32) -> (f32, f32) {
    match mode {
        AnimationMode::Full => (
            (1. - design::ease_out_strong(t)) * distance,
            design::ease_out_strong((t * 1.6).min(1.)),
        ),
        AnimationMode::Reduced => (
            (1. - design::ease_out_strong(t)) * distance * 0.3,
            design::ease_out_strong((t * 1.6).min(1.)),
        ),
        AnimationMode::Off => (0., 1.),
    }
}

/// Tab width spring （标签滑入收缩让位）: full is soft enough to
/// overshoot a touch as neighbours make room; reduced is stiff
/// and critically damped; off is effectively instant (and GPUI
/// reduce-motion also snaps it).
pub(super) fn tab_spring(mode: AnimationMode) -> SpringConfig {
    match mode {
        AnimationMode::Full => SpringConfig::new(320., 34., 1.),
        AnimationMode::Reduced => SpringConfig::new(420., 42., 1.),
        AnimationMode::Off => SpringConfig::new(2000., 120., 1.),
    }
}

/// One inertia step: (displacement px, new velocity px/s) after
/// `dt` seconds of exponential decay. Full glides longest;
/// reduced decays fast; off never glides. Velocities under the
/// stop threshold settle to exactly zero so the loop can end.
pub(super) fn inertia_step(velocity: f32, dt: f32, mode: AnimationMode) -> (f32, f32) {
    let lambda = match mode {
        AnimationMode::Full => 3.1,
        AnimationMode::Reduced => 6.5,
        AnimationMode::Off => return (0., 0.),
    };
    if velocity.abs() < 14. || dt <= 0. {
        return (0., 0.);
    }
    let decay = (-lambda * dt).exp();
    let displacement = velocity * (1. - decay) / lambda;
    let next = velocity * decay;
    if next.abs() < 14. {
        (displacement, 0.)
    } else {
        (displacement, next)
    }
}

/// Wheel delta (px, GPUI sign: negative = scroll down) folded
/// into glide velocity. The native scroll already applied the
/// delta itself; this only adds the after-glide, so a notch
/// travels a little further and eases out instead of stopping
/// dead. Opposite-direction wheels brake first.
pub(super) fn wheel_velocity(current: f32, delta_px: f32, mode: AnimationMode) -> f32 {
    if !mode.decorative() {
        return 0.;
    }
    let gain = 6.5;
    let next = if current.signum() != delta_px.signum() && current != 0. {
        delta_px * gain
    } else {
        current * 0.45 + delta_px * gain
    };
    next.clamp(-2600., 2600.)
}

/// Skeleton shimmer alpha at phase `t` (0..1, repeating): a soft
/// breathing pulse, static in reduced/off.
pub(super) fn skeleton_alpha(t: f32, mode: AnimationMode) -> f32 {
    match mode {
        AnimationMode::Full => {
            let wave = (t.clamp(0., 1.) * std::f32::consts::TAU).sin();
            0.55 + 0.30 * wave
        }
        AnimationMode::Reduced | AnimationMode::Off => 0.6,
    }
}

/// Selection-highlight spread at progress `t`: (background alpha
/// multiplier, shadow lift px). The highlight blooms slightly
/// past its resting strength then settles （选中高亮扩散）.
pub(super) fn selection_spread(t: f32, mode: AnimationMode) -> (f32, f32) {
    match mode {
        AnimationMode::Full => {
            let eased = design::ease_out_strong(t);
            (0.55 + 0.45 * eased, 6. * ease_out_cubic(t))
        }
        AnimationMode::Reduced => (0.8 + 0.2 * ease_out_cubic(t), 2. * ease_out_cubic(t)),
        AnimationMode::Off => (1., 0.),
    }
}

/// Exponential caret smoothing: move `current` toward `target`
/// covering a frame-rate-independent fraction of the gap.
/// Large jumps (click across the document, tab switch) snap
/// instead of flying across the window.
pub(super) fn smooth_caret(current: f32, target: f32, dt: f32, mode: AnimationMode) -> f32 {
    if !mode.enabled() || (target - current).abs() > 420. {
        return target;
    }
    let rate = match mode {
        AnimationMode::Full => 22.,
        AnimationMode::Reduced => 34.,
        AnimationMode::Off => return target,
    };
    let fraction = 1. - (-rate * dt.max(0.)).exp();
    current + (target - current) * fraction
}

/// Theme crossfade alpha of the *old* surface at progress `t`.
pub(super) fn theme_fade_alpha(t: f32, mode: AnimationMode) -> f32 {
    match mode {
        AnimationMode::Full => 1. - ease_out_cubic(t),
        AnimationMode::Reduced => 1. - ease_out_cubic(t * 1.4),
        AnimationMode::Off => 0.,
    }
}

/// Download progress fraction, NaN/zero-total safe.
pub(super) fn progress_fraction(downloaded: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (downloaded as f64 / total as f64).clamp(0., 1.) as f32
    }
}

/// Ribbon tab-switch content pose: slides in from the side the
/// new tab sits on (`dir` = sign of tab-order movement) with a
/// fade; switching back retraces it.
pub(super) fn ribbon_tab_pose(t: f32, mode: AnimationMode, dir: f32) -> (f32, f32) {
    match mode {
        AnimationMode::Full => (
            dir * (1. - design::ease_out_strong(t)) * 22.,
            design::ease_out_strong((t * 1.8).min(1.)),
        ),
        AnimationMode::Reduced => (0., design::ease_out_strong(t)),
        AnimationMode::Off => (0., 1.),
    }
}

/// Current shown-factor of an interruptible surface: where a
/// reversal picks up from, so toggling mid-animation retraces
/// from the present pose instead of jumping to an endpoint.
pub(super) fn current_factor(
    started: Option<Instant>,
    from: f32,
    closing: bool,
    duration: Duration,
) -> f32 {
    let Some(started) = started else {
        return if closing { 0. } else { 1. };
    };
    let t = (started.elapsed().as_secs_f32() / duration.as_secs_f32().max(0.001)).min(1.);
    let eased = design::ease_out_strong(t);
    if closing {
        from * (1. - eased)
    } else {
        from + (1. - from) * eased
    }
}

/// Duration for the remaining travel when reversing mid-flight:
/// proportional to the distance left, floored so it never
/// feels instant, capped at the designed duration.
pub(super) fn remaining_duration(designed: Duration, from: f32, closing: bool) -> Duration {
    let distance = if closing { from } else { 1. - from }.clamp(0., 1.);
    designed.mul_f32(distance.max(0.35)).min(designed)
}

/// Ribbon body pose from a possibly mid-flight start factor
/// (interruptible reversal): height/opacity/dy all derive from
/// the shown factor so the path is the same either direction.
pub(super) fn ribbon_body_pose_from(
    t: f32,
    mode: AnimationMode,
    from: f32,
    closing: bool,
) -> (f32, f32, f32) {
    let factor = match mode {
        AnimationMode::Off => {
            if closing {
                0.
            } else {
                1.
            }
        }
        _ => {
            let eased = design::ease_out_strong(t);
            if closing {
                from * (1. - eased)
            } else {
                from + (1. - from) * eased
            }
        }
    };
    let dy = match mode {
        AnimationMode::Full => -(1. - factor) * 6.,
        _ => 0.,
    };
    (factor, factor.clamp(0., 1.), dy)
}

/// Sidebar pose from a mid-flight start factor (same contract
/// as `ribbon_body_pose_from`).
pub(super) fn sidebar_pose_from(
    t: f32,
    mode: AnimationMode,
    from: f32,
    closing: bool,
) -> (f32, f32, f32) {
    let factor = match mode {
        AnimationMode::Off => {
            if closing {
                0.
            } else {
                1.
            }
        }
        _ => {
            let eased = design::ease_drawer(t);
            if closing {
                from * (1. - eased)
            } else {
                from + (1. - from) * eased
            }
        }
    };
    let offset = match mode {
        AnimationMode::Full => (1. - factor) * 18.,
        _ => 0.,
    };
    (factor, factor.clamp(0., 1.), offset)
}

/// Chrome shown-factor pose: dy/opacity from the factor, so
/// enter and exit (and mid-flight reversals) share one path —
/// chrome lives at the top edge, slides up to leave.
pub(super) fn chrome_pose_from(
    t: f32,
    mode: AnimationMode,
    from: f32,
    closing: bool,
) -> (f32, f32) {
    let factor = match mode {
        AnimationMode::Off => {
            if closing {
                0.
            } else {
                1.
            }
        }
        _ => {
            let eased = design::ease_out_strong(t);
            if closing {
                from * (1. - eased)
            } else {
                from + (1. - from) * eased
            }
        }
    };
    let dy = match mode {
        AnimationMode::Full => -(1. - factor) * 20.,
        _ => 0.,
    };
    (dy, factor.clamp(0., 1.))
}

/// Paired enter/exit state for the shell chrome surfaces:
/// ribbon body, focus-mode chrome, both sidebars. Every toggle
/// bumps the surface's sequence; an exit keeps the surface
/// mounted (closing flag) until its timer fires, and reopening
/// mid-exit bumps the sequence again so the pending removal is
/// cancelled — motions are interruptible and never queue.
pub(super) struct ChromeMotion {
    pub focus_seq: u64,
    /// Focus mode is on but the chrome is still sliding out
    /// (kept mounted as an overlay until the exit lands).
    pub chrome_exiting: bool,
    /// Shown-factor the current chrome motion started from,
    /// when it started, and its (possibly shortened) duration —
    /// reversing mid-flight picks up from the present pose.
    pub focus_from: f32,
    pub focus_started: Option<Instant>,
    pub focus_anim: Duration,
    pub ribbon_seq: u64,
    /// Ribbon body folding shut (kept mounted while it folds).
    pub ribbon_closing: bool,
    pub ribbon_from: f32,
    pub ribbon_started: Option<Instant>,
    pub ribbon_anim: Duration,
    pub ribbon_tab_seq: u64,
    /// Direction of the last tab switch (+1 right, -1 left).
    pub ribbon_tab_dir: f32,
    pub left_seq: u64,
    pub left_closing: bool,
    pub left_veiling: bool,
    pub left_from: f32,
    pub left_started: Option<Instant>,
    pub left_anim: Duration,
    pub right_seq: u64,
    pub right_closing: bool,
    pub right_veiling: bool,
    pub right_from: f32,
    pub right_started: Option<Instant>,
    pub right_anim: Duration,
}

impl Default for ChromeMotion {
    fn default() -> Self {
        Self {
            focus_seq: 0,
            chrome_exiting: false,
            focus_from: 1.,
            focus_started: None,
            focus_anim: Duration::from_millis(design::duration::PANEL),
            ribbon_seq: 0,
            ribbon_closing: false,
            ribbon_from: 1.,
            ribbon_started: None,
            ribbon_anim: Duration::from_millis(design::duration::PANEL),
            ribbon_tab_seq: 0,
            ribbon_tab_dir: 0.,
            left_seq: 0,
            left_closing: false,
            left_veiling: false,
            left_from: 1.,
            left_started: None,
            left_anim: Duration::from_millis(design::duration::PANEL),
            right_seq: 0,
            right_closing: false,
            right_veiling: false,
            right_from: 1.,
            right_started: None,
            right_anim: Duration::from_millis(design::duration::PANEL),
        }
    }
}

impl EditorView {
    /// Effective animation mode: settings choice capped by the
    /// accessibility switch, forced off when the remote
    /// `animations` switch is off (the registry is the defense,
    /// this is where presentation obeys it).
    pub(super) fn motion_mode(&self, cx: &App) -> AnimationMode {
        if !self.feature("animations", cx) {
            return AnimationMode::Off;
        }
        self.shared.settings().effective_animation_mode()
    }

    /// Designed duration scaled by mode; off collapses to 1ms so
    /// animation elements land in their end state immediately.
    pub(super) fn motion_duration(&self, designed_ms: u64, cx: &App) -> Duration {
        let scale = self.motion_mode(cx).duration_scale();
        Duration::from_millis(((designed_ms as f32 * scale) as u64).max(1))
    }

    /// Elastic panel entrance wrapper （面板弹性过渡）.
    pub(super) fn panel_motion<E>(
        &self,
        id: impl Into<gpui::ElementId>,
        element: E,
        cx: &App,
    ) -> gpui::AnimationElement<E>
    where
        E: IntoElement + gpui::Styled + 'static,
    {
        let mode = self.motion_mode(cx);
        element.with_animation(
            id,
            gpui::Animation::new(self.motion_duration(design::duration::PANEL, cx)),
            move |element, t| {
                let (dy, opacity) = panel_pose(t, mode);
                element.mt(px(dy)).opacity(opacity)
            },
        )
    }

    /// Slide-in wrapper for toast / update popup （通知滑入）.
    pub(super) fn slide_motion<E>(
        &self,
        id: impl Into<gpui::ElementId>,
        element: E,
        cx: &App,
    ) -> gpui::AnimationElement<E>
    where
        E: IntoElement + gpui::Styled + 'static,
    {
        let mode = self.motion_mode(cx);
        element.with_animation(
            id,
            gpui::Animation::new(self.motion_duration(design::duration::TOAST, cx)),
            move |element, t| {
                let (dx, opacity) = slide_pose(t, mode, 56.);
                element.ml(px(dx)).opacity(opacity)
            },
        )
    }

    /// Menu/popover entrance wrapper: 160ms, 6px rise.
    pub(super) fn menu_motion<E>(
        &self,
        id: impl Into<gpui::ElementId>,
        element: E,
        cx: &App,
    ) -> gpui::AnimationElement<E>
    where
        E: IntoElement + gpui::Styled + 'static,
    {
        let mode = self.motion_mode(cx);
        element.with_animation(
            id,
            gpui::Animation::new(self.motion_duration(design::duration::MENU, cx)),
            move |element, t| {
                let (dy, opacity) = menu_pose(t, mode);
                element.mt(px(dy)).opacity(opacity)
            },
        )
    }

    /// Paired drawer enter/exit: closing retraces the entrance
    /// path (faster, EXIT tier) from the present factor.
    pub(super) fn drawer_motion_from<E>(
        &self,
        id: impl Into<gpui::ElementId>,
        element: E,
        distance: f32,
        from: f32,
        closing: bool,
        cx: &App,
    ) -> gpui::AnimationElement<E>
    where
        E: IntoElement + gpui::Styled + 'static,
    {
        let mode = self.motion_mode(cx);
        let designed = if closing {
            design::duration::EXIT
        } else {
            design::duration::DRAWER
        };
        element.with_animation(
            id,
            gpui::Animation::new(self.motion_duration(designed, cx)),
            move |element, t| {
                let (dx, opacity) = drawer_pose_from(t, mode, distance, from, closing);
                element.ml(px(dx)).opacity(opacity)
            },
        )
    }

    /// Ribbon body open/fold with paired motion. Reversing
    /// mid-flight picks up from the present height factor (no
    /// jump, no queue); folding keeps the body mounted until
    /// the exit lands, and the removal timer checks the
    /// sequence so a reopen always wins.
    pub(super) fn ribbon_set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        let was_open = self.ribbon_peek || self.chrome.ribbon_closing;
        if open == self.ribbon_peek && !self.chrome.ribbon_closing {
            return;
        }
        let current = if was_open {
            current_factor(
                self.chrome.ribbon_started,
                self.chrome.ribbon_from,
                self.chrome.ribbon_closing,
                self.chrome.ribbon_anim,
            )
        } else {
            0.
        };
        let designed = self.motion_duration(
            if open {
                design::duration::PANEL
            } else {
                design::duration::EXIT
            },
            cx,
        );
        self.chrome.ribbon_seq += 1;
        self.chrome.ribbon_from = current;
        self.chrome.ribbon_started = Some(Instant::now());
        self.chrome.ribbon_anim = remaining_duration(designed, current, !open);
        self.chrome.ribbon_closing = !open;
        self.ribbon_peek = open;
        if !open {
            let seq = self.chrome.ribbon_seq;
            let wait = self.chrome.ribbon_anim;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    if this.chrome.ribbon_seq == seq && this.chrome.ribbon_closing {
                        this.chrome.ribbon_closing = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Ribbon tab switch: content slides from the new tab's
    /// side; switching back retraces the path.
    pub(super) fn ribbon_switch_tab(&mut self, value: RibbonTab, cx: &mut Context<Self>) {
        let order = |tab: RibbonTab| -> i32 {
            match tab {
                RibbonTab::Home => 0,
                RibbonTab::Insert => 1,
                RibbonTab::View => 2,
                RibbonTab::Writing => 3,
                RibbonTab::Knowledge => 4,
                RibbonTab::Export => 5,
                RibbonTab::Apps => 6,
            }
        };
        let dir = (order(value) - order(self.ribbon)).signum() as f32;
        if dir != 0. {
            self.chrome.ribbon_tab_dir = dir;
            self.chrome.ribbon_tab_seq += 1;
        }
        self.ribbon = value;
        cx.notify();
    }

    /// Focus-mode chrome pairing: entering focus keeps the
    /// chrome mounted sliding out over the document; leaving
    /// focus brings it back down the same path. Toggling
    /// mid-flight reverses from the present pose.
    pub(super) fn focus_chrome_begin(&mut self, entering: bool, cx: &mut Context<Self>) {
        let current = current_factor(
            self.chrome.focus_started,
            self.chrome.focus_from,
            self.chrome.chrome_exiting,
            self.chrome.focus_anim,
        );
        // At rest with no motion in flight, entering starts
        // fully shown and leaving starts fully hidden.
        let current = if self.chrome.focus_started.is_none() {
            if entering { 1. } else { 0. }
        } else {
            current
        };
        let designed = self.motion_duration(
            if entering {
                design::duration::EXIT
            } else {
                design::duration::PANEL
            },
            cx,
        );
        self.chrome.focus_seq += 1;
        self.chrome.focus_from = current;
        self.chrome.focus_started = Some(Instant::now());
        self.chrome.focus_anim = remaining_duration(designed, current, entering);
        self.chrome.chrome_exiting = entering;
        if entering {
            let seq = self.chrome.focus_seq;
            let wait = self.chrome.focus_anim;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    if this.chrome.focus_seq == seq && this.chrome.chrome_exiting {
                        this.chrome.chrome_exiting = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Sidebar open/fold pairing. The non-dock containers
    /// animate width/opacity from this state; in dock mode an
    /// edge veil slides the same path as the cue (dock panel
    /// visibility itself is gpui-component's instant toggle).
    /// Reversing mid-flight picks up from the present factor.
    pub(super) fn sidebar_motion_begin(&mut self, left: bool, open: bool, cx: &mut Context<Self>) {
        let (started, from, closing, anim) = if left {
            (
                self.chrome.left_started,
                self.chrome.left_from,
                self.chrome.left_closing,
                self.chrome.left_anim,
            )
        } else {
            (
                self.chrome.right_started,
                self.chrome.right_from,
                self.chrome.right_closing,
                self.chrome.right_anim,
            )
        };
        let current = if started.is_none() {
            if open { 0. } else { 1. }
        } else {
            current_factor(started, from, closing, anim)
        };
        let designed = self.motion_duration(
            if open {
                design::duration::DRAWER
            } else {
                design::duration::EXIT
            },
            cx,
        );
        let duration = remaining_duration(designed, current, !open);
        let seq = if left {
            self.chrome.left_seq += 1;
            self.chrome.left_closing = !open;
            self.chrome.left_veiling = true;
            self.chrome.left_from = current;
            self.chrome.left_started = Some(Instant::now());
            self.chrome.left_anim = duration;
            self.chrome.left_seq
        } else {
            self.chrome.right_seq += 1;
            self.chrome.right_closing = !open;
            self.chrome.right_veiling = true;
            self.chrome.right_from = current;
            self.chrome.right_started = Some(Instant::now());
            self.chrome.right_anim = duration;
            self.chrome.right_seq
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| {
                let current_seq = if left {
                    this.chrome.left_seq
                } else {
                    this.chrome.right_seq
                };
                if current_seq == seq {
                    if left {
                        this.chrome.left_closing = false;
                        this.chrome.left_veiling = false;
                    } else {
                        this.chrome.right_closing = false;
                        this.chrome.right_veiling = false;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Chrome entrance wrapper (title/menu/ribbon/status
    /// returning from focus mode): slides down from the top
    /// edge, from whatever factor a mid-exit reversal left.
    pub(super) fn chrome_enter_wrap<E>(
        &self,
        id: impl Into<gpui::ElementId>,
        element: E,
        from_bottom: bool,
        cx: &App,
    ) -> gpui::AnyElement
    where
        E: IntoElement + 'static,
    {
        let mode = self.motion_mode(cx);
        let from = self.chrome.focus_from;
        div()
            .flex_none()
            .w_full()
            .child(element)
            .with_animation(
                id,
                gpui::Animation::new(self.chrome.focus_anim),
                move |element, t| {
                    let (dy, opacity) = chrome_pose_from(t, mode, from, false);
                    // Bottom chrome (status bar) rises from its
                    // own edge instead of dropping from the top.
                    let dy = if from_bottom { -dy } else { dy };
                    element.mt(px(dy)).opacity(opacity)
                },
            )
            .into_any_element()
    }

    /// Dock-mode sidebar cue: a soft edge strip sliding the
    /// same path the sidebar travels (from its own edge on
    /// open, back to it on fold), paired with the non-dock
    /// containers' width animation. The dock tree's own panel
    /// visibility is gpui-component's instant toggle; this veil
    /// is the honest motion layer the app owns there.
    pub(super) fn sidebar_veil(&self, left: bool, cx: &App) -> Option<gpui::AnyElement> {
        let (veiling, closing, from, seq, anim) = if left {
            (
                self.chrome.left_veiling,
                self.chrome.left_closing,
                self.chrome.left_from,
                self.chrome.left_seq,
                self.chrome.left_anim,
            )
        } else {
            (
                self.chrome.right_veiling,
                self.chrome.right_closing,
                self.chrome.right_from,
                self.chrome.right_seq,
                self.chrome.right_anim,
            )
        };
        if !veiling {
            return None;
        }
        // Full-width panel slide: the old 14px/16%-alpha edge
        // strip was invisible on a real machine, so the dock
        // sidebar looked like it snapped with no animation.
        // A sidebar-width surface slides in from its edge over
        // the dock area (open: dock appears beneath as it
        // lands; close: it slides back out over the document).
        let width = if left { LEFT_WIDTH } else { RIGHT_WIDTH };
        let mode = self.motion_mode(cx);
        // Match the chrome actually on screen: ribbon expanded
        // pushes the workspace down (same tops the announcement
        // panel uses); a fixed 112px left a floating gap or
        // covered the ribbon depending on state.
        let ribbon_expanded = self.shared.settings().ribbon_pinned || self.ribbon_peek;
        let top = if ribbon_expanded { 196. } else { 96. };
        // Translucent accent tint only — no opaque blank
        // sheet, no shadow: the real content stays visible
        // through it in both directions, so nothing white can
        // flash. The accent edge carries the motion cue.
        let strip = div()
            .absolute()
            .top(px(top))
            .bottom(px(40.))
            .w(px(width))
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(cx.theme().primary.opacity(0.45))
            .bg(cx.theme().primary);
        Some(
            strip
                .with_animation(
                    (
                        if left {
                            "sidebar-veil-left"
                        } else {
                            "sidebar-veil-right"
                        },
                        seq as usize * 2 + closing as usize,
                    ),
                    gpui::Animation::new(anim),
                    move |element, t| {
                        let (factor, _, _) = sidebar_pose_from(t, mode, from, closing);
                        let opacity = sidebar_veil_opacity(factor, closing);
                        // Curtain: animate the absolute
                        // position itself (margin on an
                        // absolutely-positioned sheet did not
                        // move it on a real machine — only the
                        // fade showed, as a white flash).
                        // Opening: sheet slides toward its
                        // edge revealing the panels. Closing:
                        // it slides back covering them.
                        let offset = factor * width;
                        if left {
                            element.left(px(44. - offset)).opacity(opacity)
                        } else {
                            element.right(px(44. - offset)).opacity(opacity)
                        }
                    },
                )
                .into_any_element(),
        )
    }

    /// Settings「界面」→「动画效果」: cycle 完整 → 减弱 → 关闭.
    /// Also syncs GPUI's global reduce-motion so pre-existing
    /// springs/animations obey the same switch, and re-applies
    /// the theme (caret/veil surfaces read the mode).
    pub(super) fn cycle_animation_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.shared.settings().animation_mode.next();
        self.shared
            .update_settings(|settings| settings.animation_mode = next);
        self.sync_motion_global(cx);
        self.report(
            tf("动画效果：{mode}", &[("mode", next.label().to_owned())]),
            cx,
        );
        self.shared.notify_all(cx);
        cx.notify();
    }

    /// Pushes the effective mode into GPUI's global reduce-motion
    /// flag (off = static end states for every animation element
    /// in the app, including fan/guide/particles).
    pub(super) fn sync_motion_global(&self, cx: &mut App) {
        let off = self.motion_mode(cx) == AnimationMode::Off;
        cx.set_reduce_motion(off);
    }

    /// Records a slide-in toast for a status report. Gated by the
    /// notification-centre switch + settings exactly like the
    /// recorded history, so turning notifications off silences
    /// the toast too. Auto-dismisses; a newer report replaces it.
    pub(super) fn show_toast(&mut self, text: &str, cx: &mut Context<Self>) {
        let settings = self.shared.settings();
        if !self.feature("notification_center", cx) || !settings.notifications_enabled {
            return;
        }
        if settings.notifications_errors_only
            && !eirvan_settings::workspace_plus::looks_like_error(text)
        {
            return;
        }
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some(Toast {
            text: text.to_owned().into(),
            seq,
            closing: false,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(4600))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|toast| toast.seq == seq) {
                    this.dismiss_toast(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        let Some(toast) = &mut self.toast else {
            return;
        };
        if toast.closing {
            return;
        }
        toast.closing = true;
        let seq = toast.seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(design::duration::EXIT))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .toast
                    .as_ref()
                    .is_some_and(|toast| toast.seq == seq && toast.closing)
                {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Bottom-right stack: update popup above, toast below.
    /// Both slide in from the right edge; neither blocks the
    /// document (occluded only over their own card).
    pub(super) fn motion_overlays(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let popup = self.update_popup(cx);
        let toast = self.toast_card(cx);
        if popup.is_none() && toast.is_none() {
            return None;
        }
        Some(
            v_flex()
                .absolute()
                .right(px(16.))
                .bottom(px(44.))
                .w(px(340.))
                .gap_2()
                .children(popup)
                .children(toast)
                .into_any_element(),
        )
    }

    fn toast_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let toast = self.toast.as_ref()?;
        let card = h_flex()
            .id(("toast", toast.seq as usize))
            .items_start()
            .gap_2()
            .p_3()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| {
                this.dismiss_toast(cx);
                this.dispatch(Command::OpenNotifications, window, cx);
            }))
            .child(
                gpui_component::Icon::new(gpui_kit_assets::IconName::Bell)
                    .small()
                    .text_color(
                        self.colorful_tint(&toast.text)
                            .unwrap_or(cx.theme().primary),
                    ),
            )
            .child(div().flex_1().min_w_0().text_sm().child(toast.text.clone()))
            .child(
                Button::new(("toast-close", toast.seq as usize))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label(t("关闭"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_toast(cx);
                    })),
            );
        if toast.closing {
            // Exit: same path as the entrance, faster (160ms).
            let mode = self.motion_mode(cx);
            Some(
                card.with_animation(
                    ("toast-exit", toast.seq as usize),
                    gpui::Animation::new(self.motion_duration(design::duration::EXIT, cx)),
                    move |element, t| {
                        let (dx, opacity) = slide_pose(1. - t, mode, 40.);
                        element.ml(px(dx)).opacity(opacity)
                    },
                )
                .into_any_element(),
            )
        } else {
            Some(
                self.slide_motion(("toast-slide", toast.seq as usize), card, cx)
                    .into_any_element(),
            )
        }
    }

    /// Dismisses the update popup with its exit leg: slide back
    /// out to the right (the entrance path reversed, faster),
    /// then record the dismissal. Installing mid-exit cancels it
    /// via the generation bump in the DownloadUpdate dispatch.
    pub(super) fn dismiss_update_popup(&mut self, cx: &mut Context<Self>) {
        if self.shared.update_popup_closing.get() {
            return;
        }
        self.shared.update_popup_closing.set(true);
        let generation = self.shared.update_popup_gen.get() + 1;
        self.shared.update_popup_gen.set(generation);
        let dismissed = match self.shared.online.read(cx).phase() {
            UpdatePhase::Available { version, .. } => version,
            _ => "ready".to_owned(),
        };
        let duration = self.motion_duration(design::duration::EXIT, cx);
        self.shared.notify_all(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| {
                if this.shared.update_popup_gen.get() == generation
                    && this.shared.update_popup_closing.get()
                {
                    this.shared.update_popup_closing.set(false);
                    *this.shared.update_popup_dismissed.borrow_mut() = Some(dismissed);
                    this.shared.update_notes_open.set(false);
                    this.shared.notify_all(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Update popup （更新右下角弹窗）: appears on its own when a
    /// new version is found — 静默安装 (download + install in the
    /// background, restart whenever) / 等会更新 (dismiss for this
    /// version; the status-bar hint stays) / 看说明 (expand the
    /// release notes in place). While downloading it shows the
    /// real byte progress; when installed it prompts to restart.
    /// Gated by both `check_updates` and `update_popup`.
    fn update_popup(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.feature("check_updates", cx) || !self.feature("update_popup", cx) {
            return None;
        }
        let phase = self.shared.online.read(cx).phase();
        let (key, title, body, actions): (String, String, gpui::AnyElement, Vec<gpui::AnyElement>) =
            match &phase {
                UpdatePhase::Idle => return None,
                UpdatePhase::Available { version, notes } => {
                    if self.shared.update_popup_dismissed.borrow().as_deref()
                        == Some(version.as_str())
                    {
                        return None;
                    }
                    let notes_open = self.shared.update_notes_open.get();
                    let notes_body = if notes_open {
                        div()
                            .id("update-popup-notes")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if notes.trim().is_empty() {
                                t("这次更新没有附说明。").to_owned()
                            } else {
                                notes.clone()
                            })
                            .into_any_element()
                    } else {
                        div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("新版本已经准备好，可以在后台静默安装，装好后重启生效，不打断你写东西。"))
                        .into_any_element()
                    };
                    // Expand/collapse are a pair: notes rise in
                    // when opened, the summary settles back when
                    // closed — same fade+rise, keyed by generation
                    // so rapid toggling interrupts cleanly.
                    let notes_body = {
                        let mode = self.motion_mode(cx);
                        div()
                            .with_animation(
                                (
                                    "update-popup-notes-motion",
                                    self.shared.update_notes_gen.get() as usize,
                                ),
                                gpui::Animation::new(
                                    self.motion_duration(design::duration::MENU, cx),
                                ),
                                move |element, t| {
                                    let (dy, opacity) = menu_pose(t, mode);
                                    element.mt(px(dy)).opacity(opacity)
                                },
                            )
                            .child(notes_body)
                            .into_any_element()
                    };
                    (
                        format!("available-{version}"),
                        tf("发现新版本 v{version}", &[("version", version.clone())]),
                        notes_body,
                        vec![
                            press_feedback(
                                Button::new("update-popup-install")
                                    .small()
                                    .label(t("静默安装"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::DownloadUpdate, window, cx);
                                    })),
                                self.motion_mode(cx),
                            )
                            .into_any_element(),
                            press_feedback(
                                Button::new("update-popup-later")
                                    .ghost()
                                    .small()
                                    .label(t("等会更新"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::DismissUpdatePopup, window, cx);
                                    })),
                                self.motion_mode(cx),
                            )
                            .into_any_element(),
                            press_feedback(
                                Button::new("update-popup-notes")
                                    .ghost()
                                    .small()
                                    .label(if self.shared.update_notes_open.get() {
                                        t("收起说明")
                                    } else {
                                        t("看说明")
                                    })
                                    .selected(self.shared.update_notes_open.get())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::ToggleUpdateNotes, window, cx);
                                    })),
                                self.motion_mode(cx),
                            )
                            .into_any_element(),
                        ],
                    )
                }
                UpdatePhase::Downloading { downloaded, total } => (
                    "downloading".to_owned(),
                    t("正在下载更新…").to_owned(),
                    v_flex()
                        .gap_2()
                        .child(self.progress_bar(*downloaded, *total, cx))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(progress_label(*downloaded, *total)),
                        )
                        .child(self.skeleton_lines(2, cx))
                        .into_any_element(),
                    Vec::new(),
                ),
                UpdatePhase::Ready => {
                    if self.shared.update_popup_dismissed.borrow().as_deref() == Some("ready") {
                        return None;
                    }
                    (
                    "ready".to_owned(),
                    t("更新已安装，重启后生效").to_owned(),
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("新版本已经装好。现在重启就用上新版；等会重启也行，未保存的文档会先让你确认。"))
                        .into_any_element(),
                    vec![
                        press_feedback(
                            Button::new("update-popup-restart")
                                .small()
                                .label(t("立即重启"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::RestartUpdate, window, cx);
                                })),
                            self.motion_mode(cx),
                        )
                        .into_any_element(),
                        press_feedback(
                            Button::new("update-popup-restart-later")
                                .ghost()
                                .small()
                                .label(t("等会更新"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::DismissUpdatePopup, window, cx);
                                })),
                            self.motion_mode(cx),
                        )
                        .into_any_element(),
                    ],
                )
                }
            };
        let card = v_flex()
            .id("update-popup")
            .gap_2()
            .p_4()
            .rounded(px(design::radius::DIALOG))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        gpui_component::Icon::new(gpui_kit_assets::IconName::Download)
                            .small()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            )
            .child(body)
            .when(!actions.is_empty(), |this| {
                this.child(h_flex().gap_2().flex_wrap().children(actions))
            });
        if self.shared.update_popup_closing.get() {
            // Exit: the entrance path reversed (back out to the
            // right), faster — dismiss_update_popup unmounts it
            // when the leg lands.
            let mode = self.motion_mode(cx);
            Some(
                card.with_animation(
                    (
                        "update-popup-exit",
                        self.shared.update_popup_gen.get() as usize,
                    ),
                    gpui::Animation::new(self.motion_duration(design::duration::EXIT, cx)),
                    move |element, t| {
                        let (dx, opacity) = slide_pose(1. - t, mode, 40.);
                        element.ml(px(dx)).opacity(opacity)
                    },
                )
                .into_any_element(),
            )
        } else {
            Some(
                self.slide_motion(format!("update-popup-{key}"), card, cx)
                    .into_any_element(),
            )
        }
    }

    /// Download progress bar with a smoothly widening fill.
    pub(super) fn progress_bar(&self, downloaded: u64, total: u64, cx: &App) -> gpui::AnyElement {
        let fraction = progress_fraction(downloaded, total);
        div()
            .w_full()
            .h(px(8.))
            .rounded_full()
            .bg(cx.theme().muted.opacity(0.7))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(cx.theme().primary)
                    .w(gpui::relative(fraction.max(0.02))),
            )
            .into_any_element()
    }

    /// Loading skeleton lines （加载骨架）: shimmering placeholder
    /// bars shown while content is on its way (AI generation,
    /// update download). Static in reduced/off.
    pub(super) fn skeleton_lines(&self, lines: usize, cx: &App) -> gpui::AnyElement {
        let mode = self.motion_mode(cx);
        let widths = [0.92f32, 0.78, 0.85, 0.6];
        let mut column = v_flex().gap_2().w_full();
        for index in 0..lines.max(1) {
            let bar = div()
                .h(px(12.))
                .rounded(px(design::radius::ROW))
                .bg(cx.theme().muted)
                .w(gpui::relative(widths[index % widths.len()]));
            column = column.child(if mode.decorative() {
                bar.with_animation(
                    ("skeleton", index),
                    gpui::Animation::new(Duration::from_millis(1400))
                        .repeat()
                        .with_easing(|t| t),
                    move |element, t| {
                        element.opacity(skeleton_alpha((t + index as f32 * 0.13).fract(), mode))
                    },
                )
                .into_any_element()
            } else {
                bar.opacity(skeleton_alpha(0., mode)).into_any_element()
            });
        }
        column.into_any_element()
    }

    /// Theme crossfade overlay （主题渐变）: the old theme's
    /// background fading out over the new one. Pointer-transparent
    /// (no hitbox handlers), cleared lazily once landed.
    pub(super) fn theme_fade_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let mode = self.motion_mode(cx);
        let fade = {
            let mut slot = self.shared.theme_fade.borrow_mut();
            let fade = slot.take()?;
            let total = match mode {
                AnimationMode::Full => 380.,
                AnimationMode::Reduced => 200.,
                AnimationMode::Off => 0.,
            };
            let elapsed = fade.started.elapsed().as_millis() as f32;
            if total <= 0. || elapsed >= total {
                return None;
            }
            // Still fading: put it back for the next frame.
            let alpha = theme_fade_alpha(elapsed / total, mode);
            let element = (fade.from, alpha, fade.generation);
            *slot = Some(fade);
            element
        };
        window.request_animation_frame();
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(fade.0.opacity(fade.1))
                .into_any_element(),
        )
    }

    /// Smooth typewriter caret trail （打字机光标平滑）: a soft bar
    /// gliding after the native caret while typing/moving, fading
    /// out once it lands. Source mode only, focused editor only,
    /// hidden while text is selected.
    pub(super) fn smooth_caret_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let mode = self.motion_mode(cx);
        if !mode.enabled() || self.folder_active || self.settings_open || self.guide_open {
            return None;
        }
        let tab = self.tab();
        if tab.mode != Mode::Source {
            return None;
        }
        let editor = tab.editor.read(cx);
        if !editor.focus_handle(cx).is_focused(window) {
            return None;
        }
        let range = editor.selected_range();
        if range.start != range.end {
            return None;
        }
        let geometry = editor.prepaint_caret_geometry()?;
        let bounds = geometry.cursor_bounds();
        let (target_x, target_y) = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
        let height = geometry.line_height().as_f32().max(10.);
        let now = Instant::now();
        let (x, y, alpha, moving) = {
            let mut slot = self.caret_smooth.borrow_mut();
            let state = slot.get_or_insert(CaretSmooth {
                x: target_x,
                y: target_y,
                h: height,
                last_frame: now,
                settled_at: Some(now),
            });
            let dt = now.duration_since(state.last_frame).as_secs_f32().min(0.05);
            state.last_frame = now;
            state.x = smooth_caret(state.x, target_x, dt, mode);
            state.y = smooth_caret(state.y, target_y, dt, mode);
            state.h = height;
            let gap = ((target_x - state.x).powi(2) + (target_y - state.y).powi(2)).sqrt();
            if gap > 0.6 {
                state.settled_at = None;
            } else if state.settled_at.is_none() {
                state.settled_at = Some(now);
                state.x = target_x;
                state.y = target_y;
            }
            let alpha = match state.settled_at {
                None => 0.85,
                Some(at) => {
                    let since = now.duration_since(at).as_millis() as f32;
                    (0.85 * (1. - since / 260.)).clamp(0., 0.85)
                }
            };
            (state.x, state.y, alpha, gap > 0.6)
        };
        if alpha <= 0.01 {
            return None;
        }
        if moving {
            window.request_animation_frame();
        }
        Some(
            div()
                .absolute()
                .left(px(x - 1.))
                .top(px(y + 1.))
                .w(px(2.5))
                .h(px(height - 2.))
                .rounded_full()
                .bg(cx.theme().caret.opacity(alpha))
                .into_any_element(),
        )
    }

    /// Selection-highlight spread overlay （选中高亮扩散）: an
    /// absolutely-positioned bloom behind the entry content,
    /// present only while selected so the animation restarts on
    /// each new selection and settles to the resting highlight.
    pub(super) fn selection_overlay(
        &self,
        index: usize,
        bg: gpui::Hsla,
        cx: &App,
    ) -> gpui::AnyElement {
        let mode = self.motion_mode(cx);
        div()
            .absolute()
            .inset_0()
            .rounded(px(design::radius::PANEL))
            .bg(bg)
            .with_animation(
                ("selection-spread", index),
                gpui::Animation::new(self.motion_duration(300, cx)),
                move |element, t| {
                    let (alpha, lift) = selection_spread(t, mode);
                    element
                        .opacity(alpha.clamp(0., 1.))
                        .mt(px(-lift * 0.35))
                        .mb(px(-lift * 0.35))
                        .ml(px(-lift * 0.5))
                        .mr(px(-lift * 0.5))
                },
            )
            .into_any_element()
    }

    /// Folder-scroll wheel: native scroll applies the delta; this
    /// records glide velocity and runs the inertia loop
    /// （平滑滚动惯性）. Ctrl+wheel is zoom, never glide.
    pub(super) fn folder_scroll_wheel(
        &mut self,
        event: &gpui::ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        if event.modifiers.control {
            return;
        }
        let mode = self.motion_mode(cx);
        if !mode.decorative() {
            return;
        }
        let delta = match event.delta {
            gpui::ScrollDelta::Lines(lines) => lines.y * 20.,
            gpui::ScrollDelta::Pixels(pixels) => pixels.y.as_f32(),
        };
        if delta == 0. {
            return;
        }
        self.scroll_velocity = wheel_velocity(self.scroll_velocity, delta, mode);
        if self.scroll_inertia_running || self.scroll_velocity == 0. {
            return;
        }
        self.scroll_inertia_running = true;
        cx.spawn(async move |this, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let now = Instant::now();
                let dt = now.duration_since(last).as_secs_f32().min(0.05);
                last = now;
                let keep_going = this
                    .update(cx, |this, cx| {
                        let mode = this.motion_mode(cx);
                        let (displacement, velocity) = inertia_step(this.scroll_velocity, dt, mode);
                        this.scroll_velocity = velocity;
                        if displacement != 0. {
                            let offset = this.folder_scroll.offset();
                            let max = this.folder_scroll.max_offset();
                            let y = (offset.y.as_f32() + displacement).clamp(-max.y.as_f32(), 0.);
                            this.folder_scroll.set_offset(gpui::point(offset.x, px(y)));
                            cx.notify();
                        }
                        if velocity == 0. {
                            this.scroll_inertia_running = false;
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Button press feedback （按钮反馈）: the pressed state dips in
/// opacity (and, in full mode, settles with a soft shadow) so a
/// click visibly lands. Off mode keeps the component default.
pub(super) fn press_feedback(button: Button, mode: AnimationMode) -> Button {
    match mode {
        AnimationMode::Full => button.active(|style| style.opacity(0.78)),
        AnimationMode::Reduced => button.active(|style| style.opacity(0.88)),
        AnimationMode::Off => button,
    }
}

/// "12.3 MB / 45.6 MB · 27%" progress label; percent-only until
/// the artifact size is known.
pub(super) fn progress_label(downloaded: u64, total: u64) -> String {
    if total == 0 {
        return t("正在连接下载…").to_owned();
    }
    let percent = (progress_fraction(downloaded, total) * 100.).round() as u64;
    tf(
        "已下载 {done} / {total} · {percent}%",
        &[
            ("done", format_bytes(downloaded)),
            ("total", format_bytes(total)),
            ("percent", percent.to_string()),
        ],
    )
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_and_slide_poses_land_at_rest() {
        for mode in [AnimationMode::Full, AnimationMode::Reduced] {
            let (dy, opacity) = panel_pose(1., mode);
            assert!(dy.abs() < 0.01, "{mode:?} dy {dy}");
            assert_eq!(opacity, 1.);
            let (dx, _) = slide_pose(1., mode, 56.);
            assert!(dx.abs() < 0.01);
        }
        assert_eq!(panel_pose(0.5, AnimationMode::Off), (0., 1.));
        // No overshoot anywhere in the chrome (emil rules):
        // offsets stay on the entrance side and shrink to rest.
        for mode in [AnimationMode::Full, AnimationMode::Reduced] {
            let mut previous = f32::MAX;
            for step in 0..=10 {
                let (dy, opacity) = panel_pose(step as f32 / 10., mode);
                assert!(dy >= 0. && dy <= previous, "{mode:?} dy {dy}");
                assert!((0. ..=1.).contains(&opacity));
                previous = dy;
            }
            assert_eq!(menu_pose(1., mode), (0., 1.));
            assert_eq!(drawer_pose_from(1., mode, -320., 0., false), (0., 1.));
        }
        assert_eq!(menu_pose(0.5, AnimationMode::Off), (0., 1.));
    }

    #[test]
    fn chrome_poses_are_paired_and_land_at_rest() {
        for mode in [AnimationMode::Full, AnimationMode::Reduced] {
            // Entrance lands at rest; exit ends gone, same path.
            assert_eq!(chrome_pose_from(1., mode, 0., false), (0., 1.));
            let (dy, opacity) = chrome_pose_from(1., mode, 1., true);
            assert_eq!(opacity, 0.);
            assert!(dy <= 0., "exit slides up, dy {dy}");
            // Ribbon open/fold are mirror paths.
            assert_eq!(ribbon_body_pose_from(1., mode, 0., false).0, 1.);
            assert_eq!(ribbon_body_pose_from(1., mode, 1., true).0, 0.);
            assert_eq!(ribbon_body_pose_from(0., mode, 1., true).0, 1.);
            // Sidebar open/fold mirror; tab slide direction flips.
            assert_eq!(sidebar_pose_from(1., mode, 0., false).0, 1.);
            assert_eq!(sidebar_pose_from(1., mode, 1., true).0, 0.);
            let (right, _) = ribbon_tab_pose(0., mode, 1.);
            let (left, _) = ribbon_tab_pose(0., mode, -1.);
            assert_eq!(right, -left);
            assert_eq!(ribbon_tab_pose(1., mode, 1.), (0., 1.));
            // No overshoot: factors stay in [0, 1] throughout.
            for step in 0..=10 {
                let t = step as f32 / 10.;
                for closing in [false, true] {
                    let (h, opacity, _) = ribbon_body_pose_from(t, mode, 0.5, closing);
                    assert!((0. ..=1.).contains(&h) && (0. ..=1.).contains(&opacity));
                    let (w, opacity, _) = sidebar_pose_from(t, mode, 0.5, closing);
                    assert!((0. ..=1.).contains(&w) && (0. ..=1.).contains(&opacity));
                }
            }
        }
        assert_eq!(
            ribbon_body_pose_from(0.5, AnimationMode::Off, 0., false),
            (1., 1., 0.)
        );
        assert_eq!(
            ribbon_body_pose_from(0.5, AnimationMode::Off, 1., true),
            (0., 0., 0.)
        );
        assert_eq!(
            chrome_pose_from(0.5, AnimationMode::Off, 0., false),
            (0., 1.)
        );
    }

    #[test]
    fn interruptible_poses_pick_up_mid_flight() {
        // Reversal start factor is the pose at t=0, rest at t=1.
        for mode in [AnimationMode::Full, AnimationMode::Reduced] {
            assert_eq!(ribbon_body_pose_from(0., mode, 0.4, false).0, 0.4);
            assert_eq!(ribbon_body_pose_from(0., mode, 0.4, true).0, 0.4);
            assert_eq!(ribbon_body_pose_from(1., mode, 0.4, false).0, 1.);
            assert_eq!(ribbon_body_pose_from(1., mode, 0.4, true).0, 0.);
            assert_eq!(sidebar_pose_from(0., mode, 0.7, true).0, 0.7);
            assert_eq!(chrome_pose_from(1., mode, 0.3, false), (0., 1.));
            assert_eq!(chrome_pose_from(1., mode, 0.3, true).1, 0.);
        }
        // Remaining duration shrinks with distance left.
        let designed = Duration::from_millis(220);
        assert!(remaining_duration(designed, 0.9, false) < designed);
        assert_eq!(remaining_duration(designed, 0., false), designed);
        assert!(remaining_duration(designed, 1., false) >= Duration::from_millis(70));
        // No motion started: factor is the rest state.
        assert_eq!(current_factor(None, 0.5, false, designed), 1.);
        assert_eq!(current_factor(None, 0.5, true, designed), 0.);
    }

    #[test]
    fn motion_amplitude_is_visible_on_a_real_machine() {
        // Regression: 18px/12px rises with a pow-3.2 ease over
        // ~280ms finished 90% of travel in the first frames and
        // read as "no animation" on the user's machine.
        assert_eq!(panel_pose(0., AnimationMode::Full).0, 28.);
        assert_eq!(menu_pose(0., AnimationMode::Full).0, 16.);
        // Half-way through the duration a visible share of the
        // travel must remain (not the old ~11%).
        let remaining = panel_pose(0.5, AnimationMode::Full).0 / 28.;
        assert!(remaining > 0.15, "remaining {remaining}");
        // Drawer exit retraces to its edge and fades out.
        assert_eq!(
            drawer_pose_from(1., AnimationMode::Full, -960., 1., true),
            (-960., 0.)
        );
        assert_eq!(
            drawer_pose_from(1., AnimationMode::Full, -960., 0., false),
            (0., 1.)
        );
        // Veil: a translucent tint cue only. Regression (user
        // screenshot): a near-opaque blank sheet flashed as a
        // big empty white sidebar on close. Opacity must stay
        // low at every factor, both directions, while still
        // being visible mid-slide.
        for closing in [false, true] {
            for step in 0..=20 {
                let factor = step as f32 / 20.;
                assert!(
                    sidebar_veil_opacity(factor, closing) <= 0.16,
                    "factor {factor} closing {closing}"
                );
            }
            assert!(sidebar_veil_opacity(0., closing) > 0.1);
            assert_eq!(sidebar_veil_opacity(1., closing), 0.);
        }
    }

    #[test]
    fn tab_spring_softens_with_mode() {
        let full = tab_spring(AnimationMode::Full);
        let reduced = tab_spring(AnimationMode::Reduced);
        let off = tab_spring(AnimationMode::Off);
        assert!(full.stiffness < reduced.stiffness);
        assert!(reduced.stiffness < off.stiffness);
        // Near-critically damped: neighbours make room without
        // a visible bounce past their resting place.
        assert!(full.canonical().1 >= 0.9);
        assert!(reduced.canonical().1 >= 1.);
    }

    #[test]
    fn inertia_glides_then_stops() {
        let (disp, vel) = inertia_step(-900., 0.016, AnimationMode::Full);
        assert!(disp < 0. && vel.abs() < 900. && vel != 0.);
        // Repeated steps converge to a full stop.
        let mut velocity = -900.;
        let mut total = 0.;
        for _ in 0..600 {
            let (d, v) = inertia_step(velocity, 0.016, AnimationMode::Full);
            total += d;
            velocity = v;
            if velocity == 0. {
                break;
            }
        }
        assert_eq!(velocity, 0.);
        assert!(total < -150. && total > -320., "glide {total}");
        assert_eq!(inertia_step(-900., 0.016, AnimationMode::Off), (0., 0.));
        assert_eq!(wheel_velocity(0., -60., AnimationMode::Off), 0.);
        assert!(wheel_velocity(0., -60., AnimationMode::Full) < 0.);
        // Opposite wheel brakes instead of adding.
        assert!(wheel_velocity(-800., 60., AnimationMode::Full) > 0.);
    }

    #[test]
    fn caret_smoothing_is_frame_rate_independent_and_snaps_far() {
        let one = smooth_caret(0., 100., 0.032, AnimationMode::Full);
        let half = smooth_caret(0., 100., 0.016, AnimationMode::Full);
        let two = smooth_caret(half, 100., 0.016, AnimationMode::Full);
        assert!((one - two).abs() < 0.5, "{one} vs {two}");
        assert_eq!(smooth_caret(0., 900., 0.016, AnimationMode::Full), 900.);
        assert_eq!(smooth_caret(0., 100., 0.016, AnimationMode::Off), 100.);
    }

    #[test]
    fn skeleton_selection_theme_and_progress_bounds() {
        for step in 0..=10 {
            let t = step as f32 / 10.;
            let alpha = skeleton_alpha(t, AnimationMode::Full);
            assert!((0.2..=0.9).contains(&alpha));
            let (mult, lift) = selection_spread(t, AnimationMode::Full);
            assert!(mult > 0.4 && lift >= 0.);
            assert!((0. ..=1.).contains(&theme_fade_alpha(t, AnimationMode::Full)));
        }
        assert_eq!(selection_spread(1., AnimationMode::Off), (1., 0.));
        assert_eq!(progress_fraction(5, 0), 0.);
        assert_eq!(progress_fraction(15, 10), 1.);
        assert!((progress_fraction(1, 4) - 0.25).abs() < f32::EPSILON);
    }
}
