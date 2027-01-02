//! Dock panels and the persisted workspace layout.
//!
//! Panel *content* still belongs to `EditorView` (file tree, history,
//! document tabs all share its state). Each dock panel is therefore a
//! thin entity holding a content slot: every frame `EditorView` builds
//! the panel contents and drops them into the slots, and the panel
//! renders whatever is in its slot. Dragging, splitting, tabbing and
//! closing are `gpui-component`'s `DockArea` (gpui-base geometry);
//! the document panel in the center is not closable, so multi-tab
//! documents and their `EditorState`s are never rebuilt by docking.
//!
//! The layout file is a versioned JSON wrapper around
//! `DockAreaState`, stored beside `settings.json` so a future
//! user-data export can pack it directly. It can be exported and
//! imported from the settings page; anything invalid falls back to
//! the default layout instead of crashing startup.

use eirvan_i18n::{t, tf};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window, div,
};
use gpui_component::dock::{
    BasePanel, DockAreaState, Panel, PanelEvent, PanelHandle, TabGroup, register_panel,
};
use serde::{Deserialize, Serialize};

/// The dockable panels. Names are persisted in layout files and
/// must never change once shipped. Workspace features are panels
/// here so they can move, merge into tab groups, split and resize
/// like the rest. Settings is deliberately NOT a panel: it is an
/// independent drawer sliding in from the left edge (2026-12-31
/// user decision), so it never enters a tab group, cannot be
/// dragged/merged/shrunk to a workspace icon, and old layouts
/// naming `eirvan.settings` are pruned on load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelKind {
    Document,
    Outline,
    History,
    Annotations,
    Library,
    Plugin,
    /// Ambient music page （氛围音音乐页）: an independent panel,
    /// opened on demand, never in the default layout.
    Ambient,
    /// Pomodoro timer workspace panel （番茄钟工作区）.
    Pomodoro,
}

impl PanelKind {
    pub const ALL: [PanelKind; 8] = [
        PanelKind::Document,
        PanelKind::Outline,
        PanelKind::History,
        PanelKind::Annotations,
        PanelKind::Library,
        PanelKind::Plugin,
        PanelKind::Ambient,
        PanelKind::Pomodoro,
    ];

    pub fn name(self) -> &'static str {
        match self {
            PanelKind::Document => "eirvan.document",
            PanelKind::Outline => "eirvan.outline",
            PanelKind::History => "eirvan.history",
            PanelKind::Annotations => "eirvan.annotations",
            PanelKind::Library => "eirvan.library",
            PanelKind::Plugin => "eirvan.plugin",
            PanelKind::Ambient => "eirvan.ambient",
            PanelKind::Pomodoro => "eirvan.pomodoro",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PanelKind::Document => t("文档"),
            PanelKind::Outline => t("大纲"),
            PanelKind::History => t("时光机"),
            PanelKind::Annotations => t("批注"),
            PanelKind::Library => t("文档库"),
            PanelKind::Plugin => t("插件"),
            PanelKind::Ambient => t("氛围音"),
            PanelKind::Pomodoro => t("番茄钟"),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// One frame of panel content, built by `EditorView` and taken by the
/// panel's render. `None` (panel re-rendered without the shell, e.g.
/// mid-drag before the next shell frame) renders an empty pane for
/// that frame; the shell observes the dock and rebuilds immediately.
pub type ContentSlot = Rc<RefCell<Option<AnyElement>>>;

/// Shared panel bookkeeping: content slots, whether each panel is
/// currently in the dock, and the live entity per kind (rebuilt by
/// the registry on every layout load).
#[derive(Clone)]
pub struct PanelHost {
    slots: HashMap<PanelKind, ContentSlot>,
    present: HashMap<PanelKind, Rc<Cell<bool>>>,
    /// Per-panel visibility (drawer toggles / narrow windows). A
    /// hidden panel keeps its place in the layout tree and its tab
    /// group gives up its slot; this replaces side-dock open/close
    /// now that every panel lives in the center split tree (the
    /// last panel of a side dock could never be dragged out —
    /// gpui-base refuses to rearrange a dock's last group).
    visible: HashMap<PanelKind, Rc<Cell<bool>>>,
    entities: Rc<RefCell<HashMap<PanelKind, Entity<DockPanel>>>>,
    /// Live tab group per kind, recorded on_added_to. The shell
    /// must notify dock -> group -> panel after filling a slot:
    /// GPUI caches each child view's prepaint/paint and reuses it
    /// unless that entity was notified, so a shell-only notify
    /// left panel content (hover fan, selection, blank-click
    /// clearing) invisible until something else dirtied the dock.
    groups: Rc<RefCell<HashMap<PanelKind, WeakEntity<TabGroup>>>>,
}

impl PanelHost {
    pub fn new() -> Self {
        Self {
            slots: PanelKind::ALL
                .into_iter()
                .map(|kind| (kind, Rc::new(RefCell::new(None))))
                .collect(),
            present: PanelKind::ALL
                .into_iter()
                .map(|kind| (kind, Rc::new(Cell::new(false))))
                .collect(),
            visible: PanelKind::ALL
                .into_iter()
                .map(|kind| (kind, Rc::new(Cell::new(true))))
                .collect(),
            entities: Rc::new(RefCell::new(HashMap::new())),
            groups: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    /// Hands this frame's content for `kind` to its panel.
    pub fn put(&self, kind: PanelKind, element: AnyElement) {
        if let Some(slot) = self.slots.get(&kind) {
            *slot.borrow_mut() = Some(element);
        }
    }

    pub fn is_visible(&self, kind: PanelKind) -> bool {
        self.visible.get(&kind).is_some_and(|flag| flag.get())
    }

    pub fn set_visible(&self, kind: PanelKind, visible: bool) {
        if let Some(flag) = self.visible.get(&kind) {
            flag.set(visible);
        }
    }

    pub fn is_present(&self, kind: PanelKind) -> bool {
        self.present.get(&kind).is_some_and(|flag| flag.get())
    }

    pub fn entity(&self, kind: PanelKind) -> Option<Entity<DockPanel>> {
        self.entities.borrow().get(&kind).cloned()
    }

    /// Tab group currently hosting `kind`, if it is in the dock.
    pub fn group(&self, kind: PanelKind) -> Option<Entity<TabGroup>> {
        self.groups
            .borrow()
            .get(&kind)
            .and_then(|group| group.upgrade())
    }

    /// Creates (or returns) the panel entity for `kind`. Used for the
    /// default layout and for reopening a closed panel; layout loads
    /// rebuild entities through the registry instead.
    pub fn panel(&self, kind: PanelKind, cx: &mut App) -> Entity<DockPanel> {
        if let Some(entity) = self.entity(kind) {
            return entity;
        }
        let entity = self.build(kind, cx);
        self.entities.borrow_mut().insert(kind, entity.clone());
        entity
    }

    fn build(&self, kind: PanelKind, cx: &mut App) -> Entity<DockPanel> {
        let slot = self.slots[&kind].clone();
        let present = self.present[&kind].clone();
        let visible = self.visible[&kind].clone();
        let groups = self.groups.clone();
        cx.new(|cx| DockPanel {
            kind,
            slot,
            present,
            visible,
            groups,
            focus_handle: cx.focus_handle(),
        })
    }

    /// Registers registry builders so `DockArea::load` can rebuild
    /// panels from a persisted layout. The registry is global, so
    /// builders route by the window being loaded into: each
    /// window's host is in `hosts` under its window id, and a
    /// layout load in an older window builds panels into that
    /// window's slots — not into whichever window registered
    /// last (the cross-window contamination when a detached
    /// window existed and the source window imported a layout).
    pub fn register(
        &self,
        hosts: &Rc<RefCell<HashMap<gpui::WindowId, PanelHost>>>,
        window: &Window,
        cx: &mut App,
    ) {
        // Drop hosts of windows that no longer exist so closed
        // detached windows do not pin their panel slots forever.
        let live: std::collections::HashSet<gpui::WindowId> = cx
            .windows()
            .iter()
            .map(|handle| handle.window_id())
            .collect();
        hosts.borrow_mut().retain(|id, _| live.contains(id));
        hosts
            .borrow_mut()
            .insert(window.window_handle().window_id(), self.clone());
        for kind in PanelKind::ALL {
            let fallback = self.clone();
            let hosts = hosts.clone();
            register_panel(cx, kind.name(), move |_, window, cx| {
                let host = hosts
                    .borrow()
                    .get(&window.window_handle().window_id())
                    .cloned()
                    .unwrap_or_else(|| fallback.clone());
                let entity = host.build(kind, cx);
                host.entities.borrow_mut().insert(kind, entity.clone());
                Arc::new(PanelHandle::new(entity))
            });
        }
    }
}

/// A dock panel: chrome and identity only, content via the slot.
pub struct DockPanel {
    kind: PanelKind,
    slot: ContentSlot,
    present: Rc<Cell<bool>>,
    visible: Rc<Cell<bool>>,
    groups: Rc<RefCell<HashMap<PanelKind, WeakEntity<TabGroup>>>>,
    focus_handle: FocusHandle,
}

impl EventEmitter<PanelEvent> for DockPanel {}

impl Focusable for DockPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for DockPanel {
    fn panel_name(&self) -> &'static str {
        self.kind.name()
    }

    fn visible(&self, _: &App) -> bool {
        self.visible.get()
    }

    fn closable(&self, _: &App) -> bool {
        // The document panel anchors the center; closing it would
        // strand every open tab. Every other panel closes and
        // reopens from the ribbon / menu / tool search.
        self.kind != PanelKind::Document
    }

    fn zoomable(&self, _: &App) -> bool {
        true
    }

    fn on_added_to(
        &mut self,
        group: gpui::WeakEntity<gpui_component::dock::TabGroup>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.present.set(true);
        self.groups.borrow_mut().insert(self.kind, group);
    }

    fn on_removed(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.present.set(false);
    }
}

impl Panel for DockPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.kind.title()
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn title_bar(&self, _: &App) -> bool {
        // Every panel keeps its tab bar: it is the drag handle for
        // moving/merging/splitting, document included.
        true
    }
}

impl Render for DockPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match self.slot.borrow_mut().take() {
            Some(element) => div().size_full().min_w_0().min_h_0().child(element),
            None => div().size_full(),
        }
    }
}

/// Versioned layout file: the wrapper version is ours, the inner
/// `DockAreaState` carries the dock's own version too.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayoutFile {
    pub version: u32,
    pub dock: DockAreaState,
    /// Drawer desired state (left = library/outline panels,
    /// right = history/annotations), persisted beside the tree
    /// because panel visibility is not part of DockAreaState.
    #[serde(default = "default_true")]
    pub left_open: bool,
    #[serde(default)]
    pub right_open: bool,
    /// Workspaces the user manually shrunk to their side icon,
    /// as `"<panel name>:left"` / `"<panel name>:right"`.
    /// Persisted beside the tree because panel visibility is
    /// not part of `DockAreaState`. Sidebar folding is separate
    /// (left_open/right_open, Adobe-style): folding hides a
    /// side's workspaces behind the resident icon bar and
    /// expanding brings them back, without touching this list.
    /// Old layout files without the field load with nothing
    /// minimised.
    #[serde(default)]
    pub minimized: Vec<String>,
    /// Last known position of every workspace panel, including
    /// closed ones: closing 时光机 while it shares a tab group
    /// with 批注 and reopening it puts it back into that group
    /// at the same index (same for every panel), instead of
    /// splitting it out beside the document to be dragged back
    /// by hand. Persisted here so the memory survives restart;
    /// old layout files without the field load with no memory
    /// and seed it from the loaded tree.
    #[serde(default)]
    pub panel_memory: Vec<PanelMemory>,
}

/// Where one workspace panel last sat: its tab group (panel
/// names in order) and index in it, plus — for a panel alone
/// in its group — the neighbouring panel it was split beside,
/// on which side, and the split size. Reopening prefers the
/// group (any surviving sibling), then the anchor split, then
/// the old home-side default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelMemory {
    pub panel: String,
    #[serde(default)]
    pub group: Vec<String>,
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub anchor: Option<String>,
    /// `left` / `right` / `top` / `bottom` relative to `anchor`.
    #[serde(default)]
    pub placement: String,
    #[serde(default)]
    pub size: Option<f32>,
}

/// Extracts the position memory of every panel in a layout
/// tree (the document panel included as an anchor/group mate,
/// but never remembered as a reopenable workspace itself).
pub fn extract_panel_memories(state: &gpui_component::dock::PanelState) -> Vec<PanelMemory> {
    fn first_leaf(state: &gpui_component::dock::PanelState) -> Option<String> {
        if PanelKind::from_name(&state.panel_name).is_some() {
            return Some(state.panel_name.clone());
        }
        state.children.iter().find_map(first_leaf)
    }
    // (axis 0=horizontal, own size, previous anchor, next anchor)
    type StackInfo = (usize, Option<f32>, Option<String>, Option<String>);
    fn walk(
        state: &gpui_component::dock::PanelState,
        stack: Option<&StackInfo>,
        out: &mut Vec<PanelMemory>,
    ) {
        use gpui_component::dock::PanelInfo;
        let remember =
            |out: &mut Vec<PanelMemory>, panel: &str, group: Vec<String>, index: usize| {
                if PanelKind::from_name(panel).is_none() || panel == PanelKind::Document.name() {
                    return;
                }
                let (anchor, placement, size) = match stack {
                    Some((axis, size, prev, next)) => {
                        if let Some(prev) = prev {
                            (
                                Some(prev.clone()),
                                if *axis == 0 { "right" } else { "bottom" }.to_owned(),
                                *size,
                            )
                        } else if let Some(next) = next {
                            (
                                Some(next.clone()),
                                if *axis == 0 { "left" } else { "top" }.to_owned(),
                                *size,
                            )
                        } else {
                            (None, String::new(), *size)
                        }
                    }
                    None => (None, String::new(), None),
                };
                out.push(PanelMemory {
                    panel: panel.to_owned(),
                    group,
                    index,
                    anchor,
                    placement,
                    size,
                });
            };
        match &state.info {
            PanelInfo::Tabs { .. } => {
                let group: Vec<String> = state
                    .children
                    .iter()
                    .map(|child| child.panel_name.clone())
                    .filter(|name| PanelKind::from_name(name).is_some())
                    .collect();
                for (index, child) in state.children.iter().enumerate() {
                    remember(out, &child.panel_name, group.clone(), index);
                }
            }
            PanelInfo::Stack { sizes, axis } => {
                for (index, child) in state.children.iter().enumerate() {
                    let prev = index
                        .checked_sub(1)
                        .and_then(|at| state.children.get(at))
                        .and_then(first_leaf);
                    let next = state.children.get(index + 1).and_then(first_leaf);
                    let info = (
                        *axis,
                        sizes.get(index).map(|size| size.as_f32()),
                        prev,
                        next,
                    );
                    walk(child, Some(&info), out);
                }
            }
            PanelInfo::Panel(_) => {
                remember(out, &state.panel_name, vec![state.panel_name.clone()], 0);
            }
        }
    }
    let mut out = Vec::new();
    walk(state, None, &mut out);
    out
}

/// Merges fresh positions (panels currently in the tree) over
/// stored ones: present panels update, closed panels keep
/// their last position, unknown/document entries drop out.
pub fn merge_panel_memories(stored: &[PanelMemory], fresh: Vec<PanelMemory>) -> Vec<PanelMemory> {
    let mut out: Vec<PanelMemory> = stored
        .iter()
        .filter(|memory| {
            PanelKind::from_name(&memory.panel).is_some_and(|kind| kind != PanelKind::Document)
        })
        .cloned()
        .collect();
    for memory in fresh {
        if let Some(held) = out.iter_mut().find(|held| held.panel == memory.panel) {
            *held = memory;
        } else {
            out.push(memory);
        }
    }
    out
}

fn default_true() -> bool {
    true
}

pub const LAYOUT_VERSION: u32 = 1;

impl LayoutFile {
    pub fn new(dock: DockAreaState) -> Self {
        Self {
            version: LAYOUT_VERSION,
            dock,
            left_open: true,
            right_open: false,
            minimized: Vec::new(),
            panel_memory: Vec::new(),
        }
    }

    /// Decodes the persisted shrunk workspaces: `(kind, on the
    /// left edge)`. Unknown names, the document panel, malformed
    /// entries and duplicates are dropped, never fatal — a layout
    /// written by a newer build must still load its tree here.
    pub fn minimized_panels(&self) -> Vec<(PanelKind, bool)> {
        let mut out: Vec<(PanelKind, bool)> = Vec::new();
        for entry in &self.minimized {
            let Some((name, side)) = entry.rsplit_once(':') else {
                continue;
            };
            let Some(kind) = PanelKind::from_name(name) else {
                continue;
            };
            if kind == PanelKind::Document || out.iter().any(|(held, _)| *held == kind) {
                continue;
            }
            match side {
                "left" => out.push((kind, true)),
                "right" => out.push((kind, false)),
                _ => {}
            }
        }
        out
    }

    pub fn set_minimized(&mut self, minimized: &[(PanelKind, bool)]) {
        self.minimized = minimized
            .iter()
            .filter(|(kind, _)| *kind != PanelKind::Document)
            .map(|(kind, left)| format!("{}:{}", kind.name(), if *left { "left" } else { "right" }))
            .collect();
    }

    /// Legacy-panel migration, two cases. Fifteenth pass: the
    /// standalone Files panel was merged into the document
    /// library; old layouts naming `eirvan.files` are rewritten
    /// to `eirvan.library` in place (same group, same size, same
    /// active tab), or pruned when a library already exists.
    /// Settings-drawer pass: settings left the dock entirely, so
    /// `eirvan.settings` leaves are pruned wherever they sit
    /// (tab group, split, side dock) and the settings workspace
    /// can never reappear from an old layout; a pruned
    /// `eirvan.settings:left/right` minimized entry is dropped
    /// by `minimized_panels` (unknown name). Returns true when
    /// the layout changed and should be re-saved.
    pub fn migrate_legacy_panels(&mut self) -> bool {
        let mut names = Vec::new();
        collect_panel_names(&self.dock.center, &mut names);
        for dock in [
            &self.dock.left_dock,
            &self.dock.right_dock,
            &self.dock.bottom_dock,
        ]
        .into_iter()
        .flatten()
        {
            collect_panel_names(dock.panel(), &mut names);
        }
        if !names
            .iter()
            .any(|name| name == "eirvan.files" || name == "eirvan.settings")
        {
            return false;
        }
        let mut library_seen = names.iter().any(|name| name == "eirvan.library");
        if let Some(center) = migrate_legacy_leaf(&mut self.dock.center, &mut library_seen) {
            self.dock.center = center;
        }
        for dock in [
            &mut self.dock.left_dock,
            &mut self.dock.right_dock,
            &mut self.dock.bottom_dock,
        ]
        .into_iter()
        .flatten()
        {
            // DockState's panel is private; rebuild it around the
            // migrated tree, keeping placement/size/open.
            let mut panel = dock.panel().clone();
            if let Some(migrated) = migrate_legacy_leaf(&mut panel, &mut library_seen) {
                *dock = gpui_component::dock::DockState::new(
                    migrated,
                    dock.placement(),
                    dock.size(),
                    dock.open(),
                );
            }
        }
        true
    }

    /// Old layouts kept library/outline in a left side dock and
    /// history/annotations in a right one. gpui-base never lets
    /// the last panel of a side dock be dragged out (it refuses
    /// to empty a dock), so those panels were fixed in place.
    /// Migration folds both side trees into the center split,
    /// preserving each tree and the drawer open flags; afterwards
    /// every panel has siblings and can move/merge/split/resize.
    /// Returns true when a migration happened.
    pub fn migrate_side_docks(&mut self) -> bool {
        use gpui_component::dock::PanelInfo;
        let left = self.dock.left_dock.take();
        let right = self.dock.right_dock.take();
        let bottom = self.dock.bottom_dock.take();
        if left.is_none() && right.is_none() && bottom.is_none() {
            return false;
        }
        if let Some(left) = &left {
            self.left_open = left.open();
        }
        if let Some(right) = &right {
            self.right_open = right.open();
        }
        let center = std::mem::replace(
            &mut self.dock.center,
            gpui_component::dock::PanelState::new(""),
        );
        let mut children = Vec::new();
        let mut sizes = Vec::new();
        if let Some(left) = left {
            sizes.push(left.size());
            children.push(left.panel().clone());
        }
        sizes.push(gpui::px(900.));
        children.push(center);
        if let Some(right) = right {
            sizes.push(right.size());
            children.push(right.panel().clone());
        }
        let mut root = gpui_component::dock::PanelState::new("");
        root.info = PanelInfo::stack(sizes, gpui::Axis::Horizontal);
        for child in children {
            root.add_child(child);
        }
        if let Some(bottom) = bottom {
            let mut outer = gpui_component::dock::PanelState::new("");
            outer.info =
                PanelInfo::stack(vec![gpui::px(700.), bottom.size()], gpui::Axis::Vertical);
            outer.add_child(root);
            outer.add_child(bottom.panel().clone());
            root = outer;
        }
        self.dock.center = root;
        true
    }

    /// Parses and validates a layout file. Unknown panels, duplicates,
    /// a missing document panel, or a version this build does not
    /// understand are all rejected so the caller can fall back to the
    /// default layout rather than load a broken workspace.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut file: LayoutFile = serde_json::from_str(text)
            .map_err(|error| tf("布局文件损坏：{error}", &[("error", (error).to_string())]))?;
        // Old layouts naming removed panels (Files, Settings)
        // migrate/prune before validation, so they load instead
        // of being rejected as unknown panels.
        file.migrate_legacy_panels();
        if file.version != LAYOUT_VERSION {
            return Err(tf(
                "布局文件版本 {} 不受支持",
                &[("", (file.version).to_string())],
            ));
        }
        let mut names = Vec::new();
        collect_panel_names(&file.dock.center, &mut names);
        for dock in [
            &file.dock.left_dock,
            &file.dock.right_dock,
            &file.dock.bottom_dock,
        ]
        .into_iter()
        .flatten()
        {
            collect_panel_names(dock.panel(), &mut names);
        }
        let mut seen = Vec::new();
        for name in &names {
            // Container nodes (tabs/stack) carry empty or structural
            // names; only leaf panel names are validated.
            if name.is_empty() {
                continue;
            }
            let Some(kind) = PanelKind::from_name(name) else {
                // Structural names from the dock schema itself are
                // not panels; anything else unknown is rejected.
                if is_structural_name(name) {
                    continue;
                }
                return Err(tf(
                    "布局文件含有未知面板「{name}」",
                    &[("name", (name).to_string())],
                ));
            };
            if seen.contains(&kind) {
                return Err(tf(
                    "布局文件里「{}」面板重复",
                    &[("", (kind.title()).to_string())],
                ));
            }
            seen.push(kind);
        }
        if !seen.contains(&PanelKind::Document) {
            return Err(t("布局文件缺少文档面板").to_owned());
        }
        Ok(file)
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|error| tf("布局序列化失败：{error}", &[("error", (error).to_string())]))
    }

    /// Atomic write (temp file + rename), creating parent folders.
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| tf("创建目录失败：{error}", &[("error", (error).to_string())]))?;
        }
        let text = self.to_json()?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .map_err(|error| tf("写入布局失败：{error}", &[("error", (error).to_string())]))?;
        std::fs::rename(&tmp, path)
            .map_err(|error| tf("写入布局失败：{error}", &[("error", (error).to_string())]))?;
        Ok(())
    }

    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| tf("读取布局失败：{error}", &[("error", (error).to_string())]))?;
        Self::parse(&text)
    }
}

/// Rewrites/prunes legacy leaves (`eirvan.files`,
/// `eirvan.settings`) in one layout tree.
/// `library_seen` tracks whether a library panel already exists
/// anywhere in the layout: the first files leaf becomes the
/// library when none exists, later/duplicate leaves are pruned.
/// Container children, stack sizes and the tabs active index are
/// kept aligned when a child is pruned. Returns the rewritten
/// tree, or `None` when this whole subtree was pruned away.
fn migrate_legacy_leaf(
    state: &mut gpui_component::dock::PanelState,
    library_seen: &mut bool,
) -> Option<gpui_component::dock::PanelState> {
    use gpui_component::dock::PanelInfo;
    if state.panel_name == "eirvan.settings" {
        // Settings is an independent drawer now, never a dock
        // panel: drop the leaf, keep siblings/sizes aligned.
        return None;
    }
    if state.panel_name == "eirvan.files" {
        if *library_seen {
            return None;
        }
        *library_seen = true;
        state.panel_name = "eirvan.library".to_owned();
        return Some(state.clone());
    }
    if state.panel_name == "eirvan.library" {
        *library_seen = true;
    }
    let mut children = Vec::new();
    let mut kept = Vec::new();
    for (index, child) in state.children.iter_mut().enumerate() {
        if let Some(child) = migrate_legacy_leaf(child, library_seen) {
            children.push(child);
            kept.push(index);
        }
    }
    if children.is_empty() && !state.children.is_empty() {
        return None;
    }
    state.children = children;
    match &mut state.info {
        PanelInfo::Stack { sizes, .. } => {
            *sizes = kept
                .iter()
                .filter_map(|index| sizes.get(*index).copied())
                .collect();
        }
        PanelInfo::Tabs { active_index } => {
            *active_index = kept
                .iter()
                .position(|index| *index == *active_index)
                .unwrap_or(0)
                .min(state.children.len().saturating_sub(1));
        }
        PanelInfo::Panel(_) => {}
    }
    Some(state.clone())
}

fn collect_panel_names(state: &gpui_component::dock::PanelState, names: &mut Vec<String>) {
    names.push(state.panel_name.clone());
    for child in &state.children {
        collect_panel_names(child, names);
    }
}

/// Names the dock schema uses for container nodes, as opposed to leaf
/// panels. Kept permissive: unknown *leaf* names are the risk, and a
/// leaf is a node without children — but `collect_panel_names` does
/// not track that, so structural names are allow-listed here and any
/// other unknown name rejects the file.
fn is_structural_name(name: &str) -> bool {
    matches!(
        name,
        "StackPanel" | "TabPanel" | "stack" | "tabs" | "Dock" | "dock"
    )
}

/// Sane sidebar slot bounds. Repeated sidebar toggles made
/// the dock's resizable state drift (proportional rescale on
/// hide, shrink on reveal): the right side came back squeezed
/// narrow and the left library huge, and the drifted sizes
/// were then persisted. Slots outside these bounds are
/// clamped back; a user-dragged width inside them is kept.
pub const SIDEBAR_MIN_W: f32 = 170.;
pub const SIDEBAR_MAX_W: f32 = 460.;

/// Clamp non-document slots of one horizontal split. Returns
/// the corrected sizes (document slot gets the remainder) or
/// `None` when everything is already sane.
pub fn clamp_sidebar_sizes(
    sizes: &[Option<f32>],
    document_ix: Option<usize>,
    viewport_w: f32,
) -> Option<Vec<f32>> {
    let mut corrected: Vec<f32> = sizes
        .iter()
        .enumerate()
        .map(|(ix, size)| {
            let size = size.unwrap_or(0.);
            if Some(ix) == document_ix {
                size
            } else {
                size.clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W)
            }
        })
        .collect();
    let changed = sizes.iter().enumerate().any(|(ix, size)| {
        Some(ix) != document_ix
            && size.is_some_and(|size| !(SIDEBAR_MIN_W..=SIDEBAR_MAX_W).contains(&size))
    });
    if !changed {
        return None;
    }
    if let Some(ix) = document_ix {
        let others: f32 = corrected
            .iter()
            .enumerate()
            .filter(|(held, _)| *held != ix)
            .map(|(_, size)| *size)
            .sum();
        // Icon bars (44px each side) + handles.
        corrected[ix] = (viewport_w - 96. - others).max(320.);
    }
    Some(corrected)
}

/// Default layout file: `layout.json` beside `settings.json`
/// (`%APPDATA%\EIRVAN\layout.json` on Windows), so user-data export
/// can pack settings and layout together.
pub fn default_layout_path() -> PathBuf {
    eirvan_settings::default_path().with_file_name("layout.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_component::dock::{DockPlacement, DockState, PanelInfo, PanelState};

    fn leaf(kind: PanelKind) -> PanelState {
        PanelState::new(kind.name())
    }

    fn sample() -> LayoutFile {
        let mut center = PanelState::new("");
        center.info = PanelInfo::stack(vec![gpui::px(800.)], gpui::Axis::Horizontal);
        let mut tabs = PanelState::new("");
        tabs.info = PanelInfo::tabs(0);
        tabs.add_child(leaf(PanelKind::Document));
        center.add_child(tabs);
        let mut left_tabs = PanelState::new("");
        left_tabs.info = PanelInfo::tabs(0);
        left_tabs.add_child(PanelState::new("eirvan.files"));
        left_tabs.add_child(leaf(PanelKind::Outline));
        LayoutFile::new(DockAreaState {
            version: Some(1),
            center,
            left_dock: Some(DockState::new(
                left_tabs,
                DockPlacement::Left,
                gpui::px(240.),
                true,
            )),
            right_dock: None,
            bottom_dock: None,
        })
    }

    fn tabs_of(kinds: &[PanelKind]) -> PanelState {
        let mut tabs = PanelState::new("");
        tabs.info = PanelInfo::tabs(0);
        for kind in kinds {
            tabs.add_child(leaf(*kind));
        }
        tabs
    }

    #[test]
    fn sidebar_sizes_clamp_drift_but_keep_user_widths() {
        // Drifted: library huge, right squeezed.
        let fixed =
            clamp_sidebar_sizes(&[Some(900.), Some(500.), Some(60.)], Some(1), 1600.).unwrap();
        assert_eq!(fixed[0], SIDEBAR_MAX_W);
        assert_eq!(fixed[2], SIDEBAR_MIN_W);
        assert!(fixed[1] >= 320.);
        // Sane user widths untouched.
        assert_eq!(
            clamp_sidebar_sizes(&[Some(300.), None, Some(260.)], Some(1), 1600.),
            None
        );
    }

    #[test]
    fn panel_memory_remembers_group_index_anchor_and_size() {
        // [library+outline | document | history+annotations],
        // the default shape: history shares its group with
        // annotations at index 0, split right of the document.
        let mut center = PanelState::new("");
        center.info = PanelInfo::stack(
            vec![gpui::px(260.), gpui::px(800.), gpui::px(300.)],
            gpui::Axis::Horizontal,
        );
        center.add_child(tabs_of(&[PanelKind::Library, PanelKind::Outline]));
        center.add_child(tabs_of(&[PanelKind::Document]));
        center.add_child(tabs_of(&[PanelKind::History, PanelKind::Annotations]));
        let memories = extract_panel_memories(&center);
        let history = memories
            .iter()
            .find(|memory| memory.panel == PanelKind::History.name())
            .unwrap();
        assert_eq!(
            history.group,
            [PanelKind::History.name(), PanelKind::Annotations.name()]
        );
        assert_eq!(history.index, 0);
        assert_eq!(history.anchor.as_deref(), Some(PanelKind::Document.name()));
        assert_eq!(history.placement, "right");
        assert_eq!(history.size, Some(300.));
        let outline = memories
            .iter()
            .find(|memory| memory.panel == PanelKind::Outline.name())
            .unwrap();
        assert_eq!(outline.index, 1);
        assert_eq!(outline.placement, "left");
        assert_eq!(outline.size, Some(260.));
        // The document itself is an anchor, never remembered.
        assert!(
            !memories
                .iter()
                .any(|memory| memory.panel == PanelKind::Document.name())
        );
        // Closing history (fresh tree without it) keeps its
        // stored memory; present panels update in place.
        let mut closed = PanelState::new("");
        closed.info = PanelInfo::stack(
            vec![gpui::px(260.), gpui::px(800.), gpui::px(320.)],
            gpui::Axis::Horizontal,
        );
        closed.add_child(tabs_of(&[PanelKind::Library, PanelKind::Outline]));
        closed.add_child(tabs_of(&[PanelKind::Document]));
        closed.add_child(tabs_of(&[PanelKind::Annotations]));
        let merged = merge_panel_memories(&memories, extract_panel_memories(&closed));
        let history = merged
            .iter()
            .find(|memory| memory.panel == PanelKind::History.name())
            .unwrap();
        assert_eq!(history.group.len(), 2, "closed panel keeps its group");
        let annotations = merged
            .iter()
            .find(|memory| memory.panel == PanelKind::Annotations.name())
            .unwrap();
        assert_eq!(annotations.size, Some(320.), "present panel updates");
        // Round-trips through the layout file; old files load.
        let mut layout = sample();
        layout.panel_memory = merged;
        let parsed = LayoutFile::parse(&layout.to_json().unwrap()).unwrap();
        assert_eq!(parsed.panel_memory.len(), layout.panel_memory.len());
    }

    #[test]
    fn layout_round_trips_and_validates() {
        let json = sample().to_json().unwrap();
        let parsed = LayoutFile::parse(&json).unwrap();
        assert_eq!(parsed.version, LAYOUT_VERSION);
    }

    #[test]
    fn side_docks_migrate_into_center() {
        let mut layout = sample();
        assert!(layout.migrate_legacy_panels());
        assert!(!layout.migrate_legacy_panels());
        assert!(layout.migrate_side_docks());
        assert!(layout.dock.left_dock.is_none());
        assert!(layout.left_open);
        assert!(!layout.right_open);
        // Library (migrated from the old files panel) and outline
        // now live in the center tree, so their tab group has a
        // sibling and stays draggable.
        let mut names = Vec::new();
        collect_names(&layout.dock.center, &mut names);
        assert!(names.iter().any(|n| n == PanelKind::Library.name()));
        assert!(names.iter().any(|n| n == PanelKind::Outline.name()));
        assert!(names.iter().any(|n| n == PanelKind::Document.name()));
        // Migrated layout still validates and round-trips.
        let parsed = LayoutFile::parse(&layout.to_json().unwrap()).unwrap();
        assert!(parsed.left_open);
        // Second migration is a no-op.
        let mut again = parsed;
        assert!(!again.migrate_side_docks());
    }

    fn collect_names(state: &PanelState, out: &mut Vec<String>) {
        if !state.panel_name.is_empty() {
            out.push(state.panel_name.clone());
        }
        for child in &state.children {
            collect_names(child, out);
        }
    }

    #[test]
    fn files_panel_migrates_to_library_without_duplicating() {
        // Layout already has a library in the center and the old
        // files panel on the left: the files leaf is pruned, the
        // outline beside it survives, and the result validates.
        let mut layout = sample();
        layout.dock.center.children[0].add_child(leaf(PanelKind::Library));
        assert!(layout.migrate_legacy_panels());
        assert!(layout.migrate_side_docks());
        let mut names = Vec::new();
        collect_names(&layout.dock.center, &mut names);
        assert_eq!(
            names
                .iter()
                .filter(|n| *n == PanelKind::Library.name())
                .count(),
            1
        );
        assert!(names.iter().any(|n| n == PanelKind::Outline.name()));
        assert!(!names.iter().any(|n| n == "eirvan.files"));
        LayoutFile::parse(&layout.to_json().unwrap()).unwrap();
    }

    #[test]
    fn minimized_workspaces_round_trip_and_tolerate_junk() {
        let mut layout = sample();
        layout.set_minimized(&[
            (PanelKind::Library, true),
            (PanelKind::History, false),
            (PanelKind::Document, true),
        ]);
        let parsed = LayoutFile::parse(&layout.to_json().unwrap()).unwrap();
        assert_eq!(
            parsed.minimized_panels(),
            vec![(PanelKind::Library, true), (PanelKind::History, false)]
        );
        // Junk entries (unknown panel, document, duplicate, bad
        // side, no side) are dropped, not fatal.
        let mut junk = sample();
        junk.minimized = vec![
            "eirvan.library:left".into(),
            "eirvan.library:right".into(),
            "eirvan.document:left".into(),
            "eirvan.nope:left".into(),
            "eirvan.outline:up".into(),
            "eirvan.outline".into(),
        ];
        assert_eq!(junk.minimized_panels(), vec![(PanelKind::Library, true)]);
        // Old layout files without the field load empty.
        let old = sample()
            .to_json()
            .unwrap()
            .replace(",\n  \"minimized\": []", "");
        assert!(
            LayoutFile::parse(&old)
                .unwrap()
                .minimized_panels()
                .is_empty()
        );
    }

    #[test]
    fn settings_panel_is_pruned_from_old_layouts() {
        // Settings is an independent drawer, not a dock panel:
        // an old layout with `eirvan.settings` merged into the
        // document tab group (and shrunk to a side icon) loads
        // with the leaf pruned, siblings intact, and the
        // minimized entry dropped instead of resurrecting it.
        let mut layout = sample();
        layout.dock.center.children[0].add_child(PanelState::new("eirvan.settings"));
        layout.minimized = vec!["eirvan.settings:right".into()];
        let parsed = LayoutFile::parse(&layout.to_json().unwrap()).unwrap();
        let mut names = Vec::new();
        collect_names(&parsed.dock.center, &mut names);
        assert!(!names.iter().any(|n| n == "eirvan.settings"));
        assert!(names.iter().any(|n| n == PanelKind::Document.name()));
        assert!(parsed.minimized_panels().is_empty());
        // Migration is idempotent: a second pass changes nothing.
        let mut again = parsed;
        assert!(!again.migrate_legacy_panels());
    }

    #[test]
    fn invalid_layouts_are_rejected() {
        assert!(LayoutFile::parse("not json").is_err());
        assert!(LayoutFile::parse(r#"{"version":99,"dock":{}}"#).is_err());

        let mut missing_document = sample();
        missing_document.dock.center.children[0].children[0] = leaf(PanelKind::Outline);
        assert!(LayoutFile::parse(&missing_document.to_json().unwrap()).is_err());

        let mut duplicate = sample();
        duplicate.dock.center.children[0].add_child(leaf(PanelKind::Document));
        assert!(LayoutFile::parse(&duplicate.to_json().unwrap()).is_err());

        let mut unknown = sample();
        unknown.dock.center.children[0].children[0] = PanelState::new("eirvan.nope");
        assert!(LayoutFile::parse(&unknown.to_json().unwrap()).is_err());
    }
}
