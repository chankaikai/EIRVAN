//! Keyboard reachability for the hand-drawn clickable divs
//! (design audit slice 3): document tabs, document-library
//! entries, list sort headers, sliders, the traffic-light window
//! buttons and the settings choice rows.
//!
//! Model, following the WAI-ARIA composite patterns and the
//! GPUI focus rules in MUSE.md:
//!
//! - Small fixed sets (tabs, sort columns, window buttons,
//!   sliders) get one persistent [`FocusHandle`] per item, cached
//!   by stable id — never rebuilt per render — with
//!   `tab_index(0)`, a `focus_visible` ring in the theme `ring`
//!   token, an `active` press style, role + aria label, and
//!   Enter/Space activation. Arrow keys move focus inside the
//!   set (tabs, sort columns).
//! - The document library is a large, virtualised set, so it
//!   keeps the existing single container focus (`folder_focus`,
//!   FileTree key context) as one Tab stop and moves a roving
//!   cursor with the arrow keys; the cursor entry carries
//!   `aria_active_descendant` + `aria_selected` and a ring
//!   overlay while keyboard navigation is in use. Enter opens
//!   (the same dispatch path as a double-click, so the feature
//!   switches still gate it); Space keeps its established
//!   meaning there (selection properties).
//! - Nothing here focuses anything on open: panels keep the
//!   existing rule that opening them does not steal focus from
//!   the editor. Focus only moves when the user Tabs or arrows
//!   to a control, and mouse / drag / right-click paths are
//!   untouched.
//!
//! Tab / Shift+Tab themselves come from the gpui-base Root
//! keybindings; this module only makes sure every hand-drawn
//! control is actually a tab stop in a sane order (render
//! order: title bar, tab strip, library header, entries,
//! settings nav, settings rows).

use super::*;

/// Enter / Space activate a focused hand-drawn control, the
/// same pair gpui-component `Button` uses.
pub(super) fn is_activation_key(key: &str) -> bool {
    matches!(key, "enter" | "space")
}

/// Move a roving cursor over `len` items. `current` is the
/// cursor position (may be stale / out of range after items
/// were removed); the result is always inside `0..len`, or
/// `None` for an empty set. With `wrap` the cursor cycles
/// (tab strip, sort header); without it clamps at the ends
/// (document library, where wrapping would lose the user's
/// place in a long list).
pub(super) fn roving_cursor(
    current: Option<isize>,
    len: isize,
    delta: isize,
    wrap: bool,
) -> Option<isize> {
    if len <= 0 {
        return None;
    }
    let Some(current) = current else {
        return Some(if delta < 0 { len - 1 } else { 0 });
    };
    let next = current + delta;
    if wrap {
        Some(next.rem_euclid(len))
    } else {
        Some(next.clamp(0, len - 1))
    }
}

/// New slider value for a key press, or `None` when the key is
/// not a slider key. Left/Down step down, Right/Up step up,
/// PageDown/PageUp move ten steps, Home/End jump to the ends
/// (the ARIA slider pattern). `large` (Shift held) makes the
/// arrow step ten times finer instead, for precise values.
pub(super) fn slider_value_for_key(
    value: f32,
    key: &str,
    step: f32,
    min: f32,
    max: f32,
    large: bool,
) -> Option<f32> {
    let arrow = if large { step / 10. } else { step };
    let next = match key {
        "left" | "down" => value - arrow,
        "right" | "up" => value + arrow,
        "pagedown" => value - step * 10.,
        "pageup" => value + step * 10.,
        "home" => min,
        "end" => max,
        _ => return None,
    };
    Some(next.clamp(min, max))
}

/// Settings drawer width. Settings is an independent left
/// drawer (not a dock panel), so its width is fixed by design
/// instead of whatever a tab group happened to give it: 480px
/// leaves ~448px of content after padding, enough for the
/// label/description column plus the fixed control column on
/// every row without maximising anything. On a narrow window
/// the drawer takes the window minus a 16px reveal of the
/// document behind it, and rows wrap their control below the
/// text (see `setting_row`).
pub(super) const SETTINGS_DRAWER_WIDTH: f32 = 960.;

pub(super) fn settings_drawer_width(viewport_w: f32) -> f32 {
    SETTINGS_DRAWER_WIDTH.min((viewport_w - 32.).max(320.))
}

/// Left category-nav width inside the settings drawer. Fixed
/// 212px at the designed 960px drawer, shrinking on narrow
/// windows so the content column keeps at least ~300px for
/// label + control rows (a fixed 212px nav in a 464px drawer
/// left 252px of content and rows squeezed/overflowed).
pub(super) fn settings_nav_width(drawer_w: f32) -> f32 {
    (drawer_w * 0.24).clamp(132., 212.)
}

/// Anchor a caret popup (wiki/code completion) in window
/// coordinates: below the caret line, flipped above it when
/// the popup would run off the bottom, clamped inside the
/// viewport on both axes. The popups used to sit at a fixed
/// left:24/bottom:56, i.e. the window's bottom-left corner
/// wherever the caret actually was.
pub(super) fn popup_anchor(
    caret_x: f32,
    caret_top: f32,
    caret_bottom: f32,
    popup_w: f32,
    popup_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    // One geometry implementation for every caret popup
    // (code_block::popup_position, regression-tested there);
    // this wrapper keeps the keyboard-a11y call sites/tests.
    super::code_block::popup_position(
        caret_x,
        caret_top,
        caret_bottom,
        popup_w,
        popup_h,
        viewport_w,
        viewport_h,
    )
}

/// One library entry's painted rectangle (window coordinates),
/// for geometric grid navigation.
#[derive(Clone, Copy, Debug)]
pub(super) struct EntryRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Index of the entry visually above (`down == false`) or below
/// the current one in a wrapping grid: nearest row in that
/// direction, then nearest column centre within the row.
/// `None` when there is no row that way (caller clamps).
pub(super) fn grid_neighbor(rects: &[EntryRect], current: usize, down: bool) -> Option<usize> {
    let here = rects.get(current)?;
    let (cx, cy) = (here.x + here.w / 2., here.y + here.h / 2.);
    let mut best: Option<(usize, f32, f32)> = None;
    for (index, rect) in rects.iter().enumerate() {
        if index == current {
            continue;
        }
        let (x, y) = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
        let dy = y - cy;
        // Same row (centres within half a row height) is not a
        // vertical neighbour.
        if dy.abs() < here.h.max(rect.h) / 2. || (down && dy < 0.) || (!down && dy > 0.) {
            continue;
        }
        let candidate = (index, dy.abs(), (x - cx).abs());
        let better = match best {
            None => true,
            Some((_, best_dy, best_dx)) => {
                candidate.1 < best_dy - 1. || (candidate.1 <= best_dy + 1. && candidate.2 < best_dx)
            }
        };
        if better {
            best = Some(candidate);
        }
    }
    best.map(|(index, _, _)| index)
}

impl EditorView {
    /// Persistent focus handle for a hand-drawn control, cached
    /// by its stable id. Handles must outlive renders (a fresh
    /// handle per frame would drop focus and break the tab
    /// order), so they live in a RefCell map on the view, the
    /// same pattern as `slider_bounds`.
    pub(super) fn a11y_focus(&self, key: &'static str, cx: &mut Context<Self>) -> FocusHandle {
        if let Some(handle) = self.a11y_focus_handles.borrow().get(key) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.a11y_focus_handles
            .borrow_mut()
            .insert(key, handle.clone());
        handle
    }

    /// Persistent focus handle for one document tab, keyed by
    /// the tab's stable id (index-keyed handles would follow
    /// the wrong tab after a close/reorder). Handles of closed
    /// tabs are pruned on render.
    pub(super) fn tab_focus(&self, tab_id: u64, cx: &mut Context<Self>) -> FocusHandle {
        if let Some(handle) = self.tab_focus_handles.borrow().get(&tab_id) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.tab_focus_handles
            .borrow_mut()
            .insert(tab_id, handle.clone());
        handle
    }

    /// Focus ring overlay for the library roving cursor: an
    /// absolute inset border in the theme `ring` token, so it
    /// never shifts layout (the selection background/shadow
    /// stays the mouse-selection language; the ring is the
    /// keyboard cursor on top of it).
    pub(super) fn keyboard_ring(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .absolute()
            .inset_0()
            .rounded(px(design::radius::PANEL))
            .border_2()
            .border_color(cx.theme().ring)
    }

    /// Arrow/Home/End/Enter handling for the document library
    /// container. Only runs while `folder_focus` itself holds
    /// focus, so keys aimed at header buttons, sliders, the
    /// rename input or an open menu never reach it. Returns
    /// true when the key was consumed.
    pub(super) fn library_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.folder_focus.is_focused(window) {
            return false;
        }
        if self.renaming.is_some() || self.naming.is_some() || self.context_menu.is_some() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return false;
        }
        let paths = self.visible_paths();
        if paths.is_empty() {
            return false;
        }
        let current = self
            .tree_selected
            .as_ref()
            .and_then(|path| paths.iter().position(|p| p == path));
        if key == "enter" {
            // Open exactly like a double-click: same dispatch,
            // so feature switches and the encrypted-folder
            // unlock path behave identically.
            let Some(path) = current.map(|index| paths[index].clone()) else {
                return false;
            };
            self.library_keyboard = true;
            self.dispatch(
                Command::SelectTree(
                    path,
                    ClickInfo {
                        count: 2,
                        ctrl: false,
                        shift: false,
                        x: 0.,
                        y: 0.,
                    },
                ),
                window,
                cx,
            );
            return true;
        }
        let list_mode = self.view_mode(EditSurface::Folder) == FileViewMode::List;
        let page = 10isize;
        let target: Option<usize> = match key {
            "left" => roving_cursor(current.map(|i| i as isize), paths.len() as isize, -1, false)
                .map(|i| i as usize),
            "right" => roving_cursor(current.map(|i| i as isize), paths.len() as isize, 1, false)
                .map(|i| i as usize),
            "up" | "down" => {
                let down = key == "down";
                match current {
                    None => Some(if down { 0 } else { paths.len() - 1 }),
                    Some(index) if list_mode => roving_cursor(
                        Some(index as isize),
                        paths.len() as isize,
                        if down { 1 } else { -1 },
                        false,
                    )
                    .map(|i| i as usize),
                    Some(index) => self
                        .library_grid_neighbor(&paths, index, down)
                        .or(Some(index)),
                }
            }
            "home" => Some(0),
            "end" => Some(paths.len() - 1),
            "pageup" => roving_cursor(
                current.map(|i| i as isize),
                paths.len() as isize,
                -page,
                false,
            )
            .map(|i| i as usize),
            "pagedown" => roving_cursor(
                current.map(|i| i as isize),
                paths.len() as isize,
                page,
                false,
            )
            .map(|i| i as usize),
            _ => return false,
        };
        let Some(target) = target else {
            return false;
        };
        self.library_keyboard = true;
        let path = paths[target].clone();
        if modifiers.shift {
            // Shift+arrow extends the range from the anchor,
            // like Shift+click.
            let anchor = self
                .selection_anchor
                .clone()
                .unwrap_or_else(|| path.clone());
            if let (Some(from), Some(to)) = (paths.iter().position(|p| p == &anchor), Some(target))
            {
                let (low, high) = (from.min(to), from.max(to));
                self.selection = paths[low..=high].iter().cloned().collect();
            } else {
                self.selection = HashSet::from([path.clone()]);
            }
        } else {
            self.selection = HashSet::from([path.clone()]);
            self.selection_anchor = Some(path.clone());
        }
        self.tree_selected = Some(path.clone());
        self.active_surface = EditSurface::Folder;
        self.scroll_library_entry_into_view(&path);
        cx.notify();
        true
    }

    /// Geometric up/down neighbour in the icon grids, from the
    /// entry bounds painted last frame. Falls back to a
    /// one-column step when bounds are missing (first frame,
    /// fan cards not yet painted).
    fn library_grid_neighbor(&self, paths: &[PathBuf], index: usize, down: bool) -> Option<usize> {
        let bounds = self.entry_bounds.borrow();
        let rects: Vec<EntryRect> = paths
            .iter()
            .map(
                |path| match bounds.get(&(EditSurface::Folder, path.clone())) {
                    Some(rect) => EntryRect {
                        x: rect.origin.x.as_f32(),
                        y: rect.origin.y.as_f32(),
                        w: rect.size.width.as_f32(),
                        h: rect.size.height.as_f32(),
                    },
                    // Unpainted entries park far away so they never
                    // win the nearest-row contest.
                    None => EntryRect {
                        x: 1.0e6,
                        y: 1.0e6,
                        w: 1.,
                        h: 1.,
                    },
                },
            )
            .collect();
        drop(bounds);
        if rects[index].x >= 1.0e6 {
            return roving_cursor(
                Some(index as isize),
                paths.len() as isize,
                if down { 1 } else { -1 },
                false,
            )
            .map(|i| i as usize);
        }
        grid_neighbor(&rects, index, down)
    }

    /// Best-effort scroll follow for the keyboard cursor: if
    /// the entry's last painted bounds sit outside the library
    /// surface, shift the scroll offset by the overshoot. The
    /// next frame repaints (and virtualised list rows rebuild)
    /// around the new offset.
    fn scroll_library_entry_into_view(&self, path: &Path) {
        let entry = self
            .entry_bounds
            .borrow()
            .get(&(EditSurface::Folder, path.to_owned()))
            .copied();
        let surface = self
            .surface_bounds
            .borrow()
            .get(&EditSurface::Folder)
            .copied();
        let (Some(entry), Some(surface)) = (entry, surface) else {
            return;
        };
        let top = entry.origin.y.as_f32();
        let bottom = top + entry.size.height.as_f32();
        let view_top = surface.origin.y.as_f32();
        let view_bottom = view_top + surface.size.height.as_f32();
        let delta = if top < view_top {
            top - view_top
        } else if bottom > view_bottom {
            bottom - view_bottom
        } else {
            return;
        };
        let offset = self.folder_scroll.offset();
        self.folder_scroll
            .set_offset(gpui::point(offset.x, px(offset.y.as_f32() - delta)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_keys_are_enter_and_space() {
        assert!(is_activation_key("enter"));
        assert!(is_activation_key("space"));
        assert!(!is_activation_key("tab"));
        assert!(!is_activation_key("left"));
    }

    #[test]
    fn roving_cursor_wraps_or_clamps() {
        assert_eq!(roving_cursor(None, 0, 1, true), None);
        assert_eq!(roving_cursor(None, 3, 1, true), Some(0));
        assert_eq!(roving_cursor(None, 3, -1, false), Some(2));
        assert_eq!(roving_cursor(Some(2), 3, 1, true), Some(0));
        assert_eq!(roving_cursor(Some(0), 3, -1, true), Some(2));
        assert_eq!(roving_cursor(Some(2), 3, 1, false), Some(2));
        assert_eq!(roving_cursor(Some(0), 3, -1, false), Some(0));
        // Stale cursor past the end clamps back inside.
        assert_eq!(roving_cursor(Some(9), 3, 1, false), Some(2));
        assert_eq!(roving_cursor(Some(1), 5, 10, false), Some(4));
    }

    #[test]
    fn slider_keys_step_page_and_jump() {
        let step = |value, key, large| slider_value_for_key(value, key, 0.05, 0., 1., large);
        assert_eq!(step(0.5, "right", false), Some(0.55));
        assert_eq!(step(0.5, "down", false), Some(0.45));
        assert_eq!(step(0.5, "right", true), Some(0.505));
        assert_eq!(step(0.5, "pageup", false), Some(1.));
        assert_eq!(step(0.5, "pagedown", false), Some(0.));
        assert_eq!(step(0.5, "home", false), Some(0.));
        assert_eq!(step(0.5, "end", false), Some(1.));
        assert_eq!(step(0.98, "right", false), Some(1.));
        assert_eq!(step(0.5, "tab", false), None);
        assert_eq!(step(0.5, "enter", false), None);
    }

    #[test]
    fn settings_drawer_width_is_fixed_then_window_bound() {
        // Claude-desktop-style settings page: left category nav
        // + right content, designed 960px wide.
        assert_eq!(settings_drawer_width(1920.), 960.);
        assert_eq!(settings_drawer_width(1200.), 960.);
        assert_eq!(settings_drawer_width(800.), 768.);
        // Narrow windows: window minus a 32px reveal, floored so
        // rows stay operable.
        assert_eq!(settings_drawer_width(496.), 464.);
        assert_eq!(settings_drawer_width(300.), 320.);
        // Nav shrinks with the drawer; content keeps room.
        assert_eq!(settings_nav_width(960.), 212.);
        assert_eq!(settings_nav_width(464.), 132.);
        assert!(464. - settings_nav_width(464.) >= 300.);
        assert_eq!(settings_nav_width(320.), 132.);
    }

    #[test]
    fn popup_anchor_follows_caret_and_flips() {
        // Below the caret when there is room.
        assert_eq!(
            popup_anchor(400., 200., 220., 320., 280., 1280., 800.),
            (400., 224.)
        );
        // Near the bottom: flips above the caret line.
        assert_eq!(
            popup_anchor(400., 700., 720., 320., 280., 1280., 800.),
            (400., 416.)
        );
        // Near the right edge: clamped inside.
        assert_eq!(
            popup_anchor(1200., 200., 220., 320., 280., 1280., 800.).0,
            952.
        );
        // Tiny viewport: still on screen.
        let (x, y) = popup_anchor(10., 10., 30., 320., 280., 300., 200.);
        assert!(x >= 8. && y >= 8.);
    }

    #[test]
    fn grid_neighbor_picks_nearest_row_then_column() {
        // Two rows of three 100x80 cells, 10px gaps.
        let mut rects = Vec::new();
        for row in 0..2 {
            for col in 0..3 {
                rects.push(EntryRect {
                    x: col as f32 * 110.,
                    y: row as f32 * 90.,
                    w: 100.,
                    h: 80.,
                });
            }
        }
        assert_eq!(grid_neighbor(&rects, 1, true), Some(4));
        assert_eq!(grid_neighbor(&rects, 4, false), Some(1));
        assert_eq!(grid_neighbor(&rects, 0, false), None);
        assert_eq!(grid_neighbor(&rects, 5, true), None);
        // Ragged last row: from column 2 down lands on the only
        // cell below even though its column differs.
        let ragged = &rects[..4];
        assert_eq!(grid_neighbor(ragged, 2, true), Some(3));
    }
}
