//! EIRVAN 正式应用（Rust + Slint，原生渲染，无 WebView）。
//!
//! 性能策略（2026-12-28 所有者定）：10 万行内文件打开可正常运转、负载不大。
//! - 普通文档：Slint TextEdit 直接编辑。
//! - 大文档（>8000 行或 >1MB）：行虚拟化只读视图，模型只按需切出可见行，
//!   不整篇排版、不为每一行分配字符串。
//! 核心逻辑全部在 eirvan-workspace，界面只做呈现与转发。

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use eirvan_domain::ObjectId;
use eirvan_ui_adapter::theme::{Rgba, Theme as Tokens};
use eirvan_workspace::command_registry::{full_registry, CommandContext, ImplState};
use eirvan_workspace::Workspace;
use slint::{
    Color, ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel,
};

slint::include_modules!();

const LARGE_LINE_THRESHOLD: usize = 8_000;
const LARGE_BYTE_THRESHOLD: usize = 1_000_000;

/// 大文件行模型：只存全文与每行起始偏移，界面要哪行才切哪行。
struct LineModel {
    text: Rc<str>,
    offsets: Rc<Vec<u32>>,
    notify: ModelNotify,
}

impl LineModel {
    fn new(text: Rc<str>) -> Self {
        let mut offsets = vec![0u32];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' && i + 1 < text.len() {
                offsets.push((i + 1) as u32);
            }
        }
        Self {
            text,
            offsets: Rc::new(offsets),
            notify: ModelNotify::default(),
        }
    }
}

impl Model for LineModel {
    type Data = SharedString;

    fn row_count(&self) -> usize {
        self.offsets.len()
    }

    fn row_data(&self, row: usize) -> Option<SharedString> {
        let start = *self.offsets.get(row)? as usize;
        let end = self
            .offsets
            .get(row + 1)
            .map(|o| *o as usize)
            .unwrap_or(self.text.len());
        Some(self.text[start..end].trim_end_matches(['\n', '\r']).into())
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

#[derive(Clone, PartialEq)]
enum Filter {
    All,
    Search(String),
    Tag(String),
}

struct App {
    ws: Workspace,
    /// 当前列表里显示的文档（受搜索/标签筛选影响）
    doc_ids: Vec<ObjectId>,
    tag_names: Vec<String>,
    heading_lines: Vec<usize>,
    heading_texts: Vec<String>,
    link_targets: Vec<Option<ObjectId>>,
    link_names: Vec<String>,
    link_ambiguous: Vec<bool>,
    backlink_sources: Vec<ObjectId>,
    backlink_names: Vec<String>,
    version_ts: Vec<u64>,
    trashed_ids: Vec<ObjectId>,
    asset_refs: Vec<String>,
    asset_paths: Vec<String>,
    large_text: Rc<str>,
    edit_line: Option<usize>,
    dark: bool,
    template_names: Vec<String>,
    pending_replace: Option<(String, String)>,
    graph_ids: Vec<ObjectId>,
    graph_base: Vec<(f32, f32, f32, String)>,
    graph_edge_pairs: Vec<(usize, usize)>,
    graph_scale: f32,
    graph_off: (f32, f32),
    tasks_mode: bool,
    task_refs: Vec<(ObjectId, usize)>,
    task_texts: Vec<String>,
    find_lines: Vec<usize>,
    find_pos: i32,
    pending_empty_trash: bool,
    pending_clean_empty: bool,
    unresolved_mode: bool,
    unresolved_names: Vec<String>,
    daily_goal: i64,
    preview_mode: bool,
    settings_mode: bool,
    wrap_mode: bool,
    code_execution: bool,
    last_probe: Option<std::time::Instant>,
    pending_probe: bool,
    last_sel_count: i64,
    clipboard: Option<arboard::Clipboard>,
    nav_back: Vec<ObjectId>,
    nav_fwd: Vec<ObjectId>,
    nav_jump: bool,
    pending_delete_trashed: Option<ObjectId>,
    palette_mode: bool,
    palette_ids: Vec<String>,
    palette_plugin: Vec<(String, String, String)>,
    prev_text: String,
    tabs: Vec<ObjectId>,
    pinned: std::collections::HashSet<ObjectId>,
    density: u8,
    closed_tabs: Vec<ObjectId>,
    font_size: f32,
    graph_mode: bool,
    sort_mode: u8, // 0 名称 1 最近打开 2 最近修改
    recent: Vec<ObjectId>,
    favorites: Vec<ObjectId>,
    current_id: Option<ObjectId>,
    filter: Filter,
    active: Option<usize>,
    dirty: bool,
    large: bool,
}

fn color(c: Rgba) -> Color {
    Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

fn apply_theme(ui: &MainWindow, t: &Tokens) {
    let g = ui.global::<Theme>();
    g.set_base(color(t.color.surface.base));
    g.set_surface(color(t.color.surface.primary));
    g.set_elevated(color(t.color.surface.elevated));
    g.set_text_primary(color(t.color.text.primary));
    g.set_text_secondary(color(t.color.text.secondary));
    g.set_border(color(t.color.border.default));
    g.set_accent(color(t.color.accent.primary));
    // 手册 7.8 液态玻璃近似：工具栏 G2 不透明度 0.82、侧栏 G1 0.90（无背景采样模糊）
    let mut gt = t.color.surface.primary;
    gt.a = 209;
    g.set_glass_toolbar(color(gt));
    let mut gs = t.color.surface.primary;
    gs.a = 230;
    g.set_glass_sidebar(color(gs));
    g.set_radius(t.radius.control);
    g.set_space(t.spacing.s2);
    g.set_motion(i64::from(t.motion.normal_ms));
}

fn set_line_numbers(ui: &MainWindow, content: &str) {
    let n = content.lines().count().max(1);
    let mut text = String::with_capacity(n * 4);
    for i in 1..=n {
        if i > 1 {
            text.push('\n');
        }
        text.push_str(&i.to_string());
    }
    ui.set_line_numbers(text.into());
}

fn set_stats(ui: &MainWindow, content: &str) {
    let st = eirvan_workspace::text_stats(content);
    ui.set_stats_label(
        format!(
            "{} 字 · {} 段 · 约 {} 分钟",
            st.non_space_chars, st.paragraphs, st.reading_minutes
        )
        .into(),
    );
}

fn refresh_templates(ui: &MainWindow, app: &mut App) {
    let templates = app.ws.list_templates();
    app.template_names = templates.iter().map(|(n, _)| n.clone()).collect();
    let items: Vec<TagItem> = templates
        .iter()
        .map(|(n, _)| TagItem {
            label: n.as_str().into(),
        })
        .collect();
    ui.set_templates(ModelRc::new(VecModel::from(items)));
}

/// 力导向布局：圆周初始位置 + 斥力/弹簧/向心迭代，确定性无随机。
fn layout_graph(count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let (w, h) = (640.0f32, 520.0f32);
    let mut pos: Vec<(f32, f32)> = (0..count)
        .map(|i| {
            let angle = i as f32 / count.max(1) as f32 * std::f32::consts::TAU;
            (
                w / 2.0 + angle.cos() * w * 0.36,
                h / 2.0 + angle.sin() * h * 0.36,
            )
        })
        .collect();
    for _ in 0..140 {
        let mut force = vec![(0.0f32, 0.0f32); count];
        for i in 0..count {
            for j in (i + 1)..count {
                let (dx, dy) = (pos[i].0 - pos[j].0, pos[i].1 - pos[j].1);
                let dist2 = (dx * dx + dy * dy).max(25.0);
                let f = 9000.0 / dist2;
                let dist = dist2.sqrt();
                force[i].0 += dx / dist * f;
                force[i].1 += dy / dist * f;
                force[j].0 -= dx / dist * f;
                force[j].1 -= dy / dist * f;
            }
        }
        for &(a, b) in edges {
            let (dx, dy) = (pos[b].0 - pos[a].0, pos[b].1 - pos[a].1);
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            let f = (dist - 130.0) * 0.02;
            force[a].0 += dx / dist * f;
            force[a].1 += dy / dist * f;
            force[b].0 -= dx / dist * f;
            force[b].1 -= dy / dist * f;
        }
        for i in 0..count {
            force[i].0 += (w / 2.0 - pos[i].0) * 0.01;
            force[i].1 += (h / 2.0 - pos[i].1) * 0.01;
            pos[i].0 = (pos[i].0 + force[i].0.clamp(-12.0, 12.0)).clamp(30.0, w - 30.0);
            pos[i].1 = (pos[i].1 + force[i].1.clamp(-12.0, 12.0)).clamp(30.0, h - 50.0);
        }
    }
    pos
}

fn apply_graph(ui: &MainWindow, app: &App) {
    let (ox, oy) = app.graph_off;
    let sc = app.graph_scale;
    let items: Vec<GraphNode> = app
        .graph_base
        .iter()
        .map(|(x, y, d, label)| GraphNode {
            label: label.as_str().into(),
            x: 320.0 + (x - 320.0) * sc + ox,
            y: 260.0 + (y - 260.0) * sc + oy,
            d: d * sc.sqrt(),
        })
        .collect();
    let pos: Vec<(f32, f32)> = items.iter().map(|n| (n.x, n.y)).collect();
    let edge_items: Vec<GraphEdge> = app
        .graph_edge_pairs
        .iter()
        .map(|(a, b)| GraphEdge {
            commands: format!(
                "M {} {} L {} {}",
                pos[*a].0, pos[*a].1, pos[*b].0, pos[*b].1
            )
            .as_str()
            .into(),
        })
        .collect();
    ui.set_graph_nodes(ModelRc::new(VecModel::from(items)));
    ui.set_graph_edges(ModelRc::new(VecModel::from(edge_items)));
}

fn refresh_graph(ui: &MainWindow, app: &mut App) {
    let (nodes, edges) = app.ws.link_graph();
    let cap = nodes.len().min(120);
    let edges: Vec<(usize, usize)> = edges
        .into_iter()
        .filter(|(a, b)| *a < cap && *b < cap)
        .collect();
    let pos = layout_graph(cap, &edges);
    app.graph_ids = nodes[..cap].iter().map(|n| n.0).collect();
    app.graph_base = nodes[..cap]
        .iter()
        .enumerate()
        .map(|(i, n)| {
            (
                pos[i].0,
                pos[i].1,
                12.0 + (n.2.min(10) as f32) * 2.4,
                n.1.clone(),
            )
        })
        .collect();
    app.graph_edge_pairs = edges;
    app.graph_scale = 1.0;
    app.graph_off = (0.0, 0.0);
    apply_graph(ui, app);
    ui.set_status(
        format!(
            "关系图谱：{} 个节点 · {} 条链接（滚轮缩放、拖动平移、点节点打开）",
            cap,
            app.graph_edge_pairs.len()
        )
        .into(),
    );
}
fn sort_label(mode: u8) -> &'static str {
    match mode {
        1 => "排序：最近打开",
        2 => "排序：最近修改",
        3 => "排序：字数多",
        _ => "排序：名称",
    }
}

fn refresh_docs(ui: &MainWindow, app: &mut App) {
    let all = app.ws.list_documents();
    let title_of = |id: ObjectId| {
        all.iter()
            .find(|d| d.object_id == id)
            .map(|d| d.display_name.clone())
            .unwrap_or_default()
    };
    app.doc_ids = match &app.filter {
        Filter::All => {
            let mut ids: Vec<ObjectId> = all.iter().map(|d| d.object_id).collect();
            match app.sort_mode {
                1 => ids.sort_by_key(|id| {
                    app.recent
                        .iter()
                        .position(|r| r == id)
                        .unwrap_or(usize::MAX)
                }),
                2 => ids.sort_by_key(|id| {
                    std::cmp::Reverse(
                        all.iter()
                            .find(|d| d.object_id == *id)
                            .map(|d| d.modified_at)
                            .unwrap_or(0),
                    )
                }),
                _ => {}
            }
            ids
        }
        Filter::Search(q) => app.ws.search(q).iter().map(|h| h.object_id).collect(),
        Filter::Tag(tag) => app.ws.documents_with_tag(tag, true),
    };
    app.doc_ids
        .sort_by_key(|id| if app.favorites.contains(id) { 0 } else { 1 });
    let items: Vec<DocItem> = app
        .doc_ids
        .iter()
        .map(|&id| DocItem {
            title: if app.favorites.contains(&id) {
                format!("★ {}", title_of(id))
            } else {
                title_of(id)
            }
            .as_str()
            .into(),
            date: {
                let rec = all.iter().find(|d| d.object_id == id);
                let day = relative_day(rec.map(|d| d.modified_at).unwrap_or(0));
                let size = rec
                    .and_then(|d| std::fs::metadata(app.ws.root().join(&d.relative_path)).ok())
                    .map(|m| m.len())
                    .unwrap_or(0);
                let size_label = if size >= 1024 * 1024 {
                    format!("{:.1}MB", size as f64 / 1048576.0)
                } else if size >= 1024 {
                    format!("{:.1}KB", size as f64 / 1024.0)
                } else {
                    format!("{size}B")
                };
                format!("{day} · {size_label}").as_str().into()
            },
            snippet: match &app.filter {
                Filter::Search(q) => app
                    .ws
                    .read_document(id)
                    .ok()
                    .and_then(|c| {
                        let ql = q.to_lowercase();
                        c.lines().find(|l| l.to_lowercase().contains(&ql)).map(|l| {
                            let t = l.trim();
                            let mut out: String = t.chars().take(60).collect();
                            if t.chars().count() > 60 {
                                out.push('…');
                            }
                            out
                        })
                    })
                    .unwrap_or_default()
                    .as_str()
                    .into(),
                _ => "".into(),
            },
        })
        .collect();
    let label = match &app.filter {
        Filter::All => String::new(),
        Filter::Search(q) => format!("搜索「{q}」· {} 篇", items.len()),
        Filter::Tag(tag) => format!("#{tag} · {} 篇", items.len()),
    };
    ui.set_filter_label(label.into());
    ui.set_docs(ModelRc::new(VecModel::from(items)));
    ui.set_active(app.active.map(|i| i as i32).unwrap_or(-1));
}

fn refresh_tags(ui: &MainWindow, app: &mut App) {
    let tags = app.ws.all_tags();
    app.tag_names = tags.iter().map(|(t, _)| t.clone()).collect();
    let items: Vec<TagItem> = tags
        .iter()
        .map(|(t, n)| TagItem {
            label: format!("#{t}  {n}").as_str().into(),
        })
        .collect();
    ui.set_tags(ModelRc::new(VecModel::from(items)));
}

fn refresh_assets(ui: &MainWindow, app: &mut App) {
    let orphans: std::collections::HashSet<ObjectId> =
        app.ws.orphan_assets().iter().map(|a| a.object_id).collect();
    let assets = app.ws.list_assets();
    app.asset_refs = assets
        .iter()
        .map(|a| format!("![{}]({})", a.display_name, a.relative_path))
        .collect();
    app.asset_paths = assets.iter().map(|a| a.relative_path.clone()).collect();
    let items: Vec<LinkItem> = assets
        .iter()
        .map(|a| LinkItem {
            label: a.display_name.as_str().into(),
            note: format!(
                "{} · {} 字节{}",
                a.relative_path,
                a.file_size.unwrap_or(0),
                if orphans.contains(&a.object_id) {
                    " · 未引用"
                } else {
                    ""
                }
            )
            .as_str()
            .into(),
        })
        .collect();
    ui.set_assets(ModelRc::new(VecModel::from(items)));
}

fn refresh_outline(ui: &MainWindow, app: &mut App, id: ObjectId) {
    let outline = app.ws.document_outline(id).unwrap_or_default();
    app.heading_lines = outline.iter().map(|h| h.line).collect();
    app.heading_texts = outline.iter().map(|h| h.text.clone()).collect();
    let items: Vec<LinkItem> = outline
        .iter()
        .map(|h| LinkItem {
            label: format!("{}{}", "    ".repeat((h.level - 1) as usize), h.text)
                .as_str()
                .into(),
            note: format!("第 {} 行", h.line).as_str().into(),
        })
        .collect();
    ui.set_outline(ModelRc::new(VecModel::from(items)));
}

fn refresh_links(ui: &MainWindow, app: &mut App, id: ObjectId) {
    let outgoing = app.ws.outgoing_links(id).unwrap_or_default();
    app.link_targets = outgoing.iter().map(|l| l.target_id).collect();
    app.link_names = outgoing.iter().map(|l| l.link.target.clone()).collect();
    app.link_ambiguous = outgoing.iter().map(|l| l.candidates.len() > 1).collect();
    let out_items: Vec<LinkItem> = outgoing
        .iter()
        .map(|l| {
            let label = l.link.alias.clone().unwrap_or_else(|| {
                if l.link.target.is_empty() {
                    "本文".to_owned()
                } else {
                    l.link.target.clone()
                }
            });
            let note = if l.target_id.is_some() {
                "点击打开".to_owned()
            } else if l.candidates.len() > 1 {
                format!("同名歧义（{} 篇）", l.candidates.len())
            } else {
                "未解析：点击新建这篇".to_owned()
            };
            LinkItem {
                label: label.as_str().into(),
                note: note.as_str().into(),
            }
        })
        .collect();
    ui.set_out_links(ModelRc::new(VecModel::from(out_items)));

    let backlinks = app.ws.backlinks(id).unwrap_or_default();
    app.backlink_sources = backlinks.iter().map(|b| b.source_id).collect();
    app.backlink_names = backlinks.iter().map(|b| b.source_name.clone()).collect();
    let back_items: Vec<LinkItem> = backlinks
        .iter()
        .map(|b| LinkItem {
            label: b.source_name.as_str().into(),
            note: b.link.raw.as_str().into(),
        })
        .collect();
    ui.set_back_links(ModelRc::new(VecModel::from(back_items)));
}

fn jump_to(ui: &MainWindow, app: &mut App, id: ObjectId) {
    app.filter = Filter::All;
    refresh_docs(ui, app);
    if let Some(index) = app.doc_ids.iter().position(|&d| d == id) {
        open_doc(ui, app, index);
    }
}

/// 毫秒时间戳 -> 北京时间字符串（无第三方日期库，手算历法）。
/// 文档列表日期：今天/昨天/6 天内显示天数、更早显示月-日（北京时间）。
fn relative_day(modified_at: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let day = |t: i64| (t + 8 * 3600).div_euclid(86400);
    match day(now) - day(modified_at.max(0)) {
        0 => "今天".to_owned(),
        1 => "昨天".to_owned(),
        d @ 2..=6 => format!("{d}天前"),
        _ => fmt_ts_ms((modified_at.max(0) as u64) * 1000)[5..10].to_owned(),
    }
}

fn fmt_ts_ms(ts: u64) -> String {
    let secs = (ts / 1000) as i64 + 8 * 3600;
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    // civil-from-days 算法（Howard Hinnant）
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn refresh_history_trash(ui: &MainWindow, app: &mut App) {
    let versions = app
        .current_id
        .and_then(|id| app.ws.history(id).ok())
        .unwrap_or_default();
    // 最新在前
    let versions: Vec<_> = versions.into_iter().rev().collect();
    app.version_ts = versions.iter().map(|v| v.ts).collect();
    let items: Vec<LinkItem> = versions
        .iter()
        .map(|v| LinkItem {
            label: match &v.tag {
                Some(tag) => format!("★ {tag}").as_str().into(),
                None => fmt_ts_ms(v.ts).as_str().into(),
            },
            note: format!("{} 字节", v.size).as_str().into(),
        })
        .collect();
    ui.set_versions(ModelRc::new(VecModel::from(items)));

    let trashed = app.ws.list_trashed();
    app.trashed_ids = trashed.iter().map(|d| d.object_id).collect();
    let items: Vec<LinkItem> = trashed
        .iter()
        .map(|d| LinkItem {
            label: d.display_name.as_str().into(),
            note: SharedString::default(),
        })
        .collect();
    ui.set_trashed(ModelRc::new(VecModel::from(items)));
}

fn save_current(ui: &MainWindow, app: &mut App, auto: bool) {
    if app.large {
        if !auto {
            ui.set_status("大文件逐行编辑：点一行改完回车即保存".into());
        }
        return;
    }
    let Some(id) = app.current_id else { return };
    let text = ui.get_document().to_string();
    match app.ws.save_document(id, &text) {
        Ok(()) => {
            app.dirty = false;
            refresh_tags(ui, app);
            refresh_links(ui, app, id);
            refresh_outline(ui, app, id);
            refresh_history_trash(ui, app);
            refresh_assets(ui, app);
            let lines = text.matches('\n').count() + 1;
            ui.set_status(
                format!(
                    "{}（旧版在时光机）· {lines} 行 · {} 字",
                    if auto { "已自动保存" } else { "已保存" },
                    text.chars().count()
                )
                .into(),
            );
        }
        Err(e) => ui.set_status(format!("保存失败：{e}").into()),
    }
}

fn apply_density(ui: &MainWindow, density: u8) {
    // 手册 7.7.3 密度：舒适/平衡(默认)/紧凑，只改控件高度与间距
    let (h, label) = match density {
        0 => (38.0, "舒适"),
        2 => (26.0, "紧凑"),
        _ => (32.0, "平衡"),
    };
    ui.global::<Theme>().set_btn_h(h);
    ui.set_density_label(label.into());
}

fn refresh_tabs(ui: &MainWindow, app: &App) {
    let docs = app.ws.list_documents();
    let names: Vec<slint::SharedString> = app
        .tabs
        .iter()
        .map(|id| {
            let mut name = docs
                .iter()
                .find(|d| d.object_id == *id)
                .map(|d| d.display_name.clone())
                .unwrap_or_else(|| "(已删除)".to_string());
            if app.pinned.contains(id) {
                name = format!("★ {name}");
            }
            if app.dirty && app.current_id == Some(*id) {
                name = format!("{name} ●");
            }
            name.into()
        })
        .collect();
    ui.set_tabs(slint::ModelRc::new(slint::VecModel::from(names)));
    ui.set_tab_active(
        app.current_id
            .and_then(|c| app.tabs.iter().position(|t| *t == c))
            .map(|i| i as i32)
            .unwrap_or(-1),
    );
}

fn open_doc(ui: &MainWindow, app: &mut App, index: usize) {
    let Some(&id) = app.doc_ids.get(index) else {
        return;
    };
    if !app.nav_jump {
        if let Some(prev) = app.current_id {
            if prev != id {
                app.nav_back.push(prev);
                if app.nav_back.len() > 100 {
                    app.nav_back.remove(0);
                }
                app.nav_fwd.clear();
            }
        }
    }
    // 切换文档前先自动保存未保存内容
    if app.dirty && app.current_id != Some(id) {
        save_current(ui, app, true);
    }
    let title = app
        .ws
        .list_documents()
        .iter()
        .find(|d| d.object_id == id)
        .map(|d| d.display_name.clone())
        .unwrap_or_default();
    match app.ws.read_document(id) {
        Ok(content) => {
            let lines = content.matches('\n').count() + 1;
            app.active = Some(index);
            app.current_id = Some(id);
            if !app.tabs.contains(&id) {
                app.tabs.push(id);
            }
            refresh_tabs(ui, app);
            app.dirty = false;
            app.large = lines > LARGE_LINE_THRESHOLD || content.len() > LARGE_BYTE_THRESHOLD;
            ui.set_current_title(title.into());
            set_stats(ui, &content);
            set_line_numbers(ui, &content);
            if app.large {
                app.large_text = Rc::from(content.as_str());
                app.edit_line = None;
                ui.set_lines(ModelRc::new(LineModel::new(app.large_text.clone())));
                ui.set_document(SharedString::default());
                ui.set_large_mode(true);
                ui.set_edit_line_label("未选中行".into());
                ui.set_edit_line_text(SharedString::default());
                ui.set_status(
                    format!("大文件模式（行虚拟化）：{lines} 行，点一行在底部编辑").into(),
                );
            } else {
                let chars = content.chars().count();
                app.prev_text = content.clone();
                ui.set_document(content.into());
                ui.set_large_mode(false);
                ui.set_status(format!("{lines} 行 · {chars} 字").into());
            }
            ui.set_favorite_label(
                if app.favorites.contains(&id) {
                    "★ 已收藏"
                } else {
                    "☆ 收藏"
                }
                .into(),
            );
            app.recent.retain(|r| *r != id);
            app.recent.insert(0, id);
            app.recent.truncate(100);
            let recent_file = app.ws.root().join(".eirvan/settings/recent.txt");
            let _ = std::fs::write(
                &recent_file,
                app.recent
                    .iter()
                    .map(|r| r.to_string())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            ui.set_active(index as i32);
            refresh_links(ui, app, id);
            refresh_outline(ui, app, id);
            refresh_history_trash(ui, app);
        }
        Err(e) => ui.set_status(format!("打开失败：{e}").into()),
    }
}

fn probe_selection(ui: &MainWindow, app: &mut App) -> Option<String> {
    if app.clipboard.is_none() {
        app.clipboard = arboard::Clipboard::new().ok();
    }
    let clipboard = app.clipboard.as_mut()?;
    let old = clipboard.get_text().ok();
    let marker = "\u{1}eirvan-selection-probe\u{1}";
    let _ = clipboard.set_text(marker.to_owned());
    ui.set_copy_counter(ui.get_copy_counter() + 1);
    let selected = clipboard.get_text().unwrap_or_default();
    if let Some(old) = old {
        let _ = clipboard.set_text(old);
    }
    if selected == marker || selected.is_empty() {
        None
    } else {
        Some(selected)
    }
}

fn update_selection_label(ui: &MainWindow, app: &mut App) {
    match probe_selection(ui, app) {
        Some(selected) => {
            let non_space = selected.chars().filter(|c| !c.is_whitespace()).count() as i64;
            if non_space != app.last_sel_count {
                app.last_sel_count = non_space;
                ui.set_selection_label(format!("已选 {non_space} 字").into());
            }
        }
        None => {
            if app.last_sel_count != -1 {
                app.last_sel_count = -1;
                ui.set_selection_label("".into());
            }
        }
    }
}

#[allow(unused_mut)] // on! 宏统一借 mut，个别回调只读

/// 命令分发：工具栏/命令面板只存命令 ID，统一经注册表守卫后在此执行。
fn dispatch_command(ui: &MainWindow, id: &str) -> bool {
    match id {
        "doc.new" => ui.invoke_new_doc(),
        "doc.today" => ui.invoke_today(),
        "doc.save" => ui.invoke_save(),
        "view.preview" => ui.invoke_toggle_preview(),
        "view.graph" => ui.invoke_toggle_graph(),
        "panel.tasks" => ui.invoke_toggle_tasks(),
        "doc.duplicate" => ui.invoke_duplicate_doc(),
        "export.html" => ui.invoke_export_html(),
        "export.all" => ui.invoke_export_all(),
        "export.favorites" => ui.invoke_export_favorites(),
        "export.txt" => ui.invoke_export_txt(),
        "export.tasks" => ui.invoke_export_tasks(),
        "panel.favorites" => ui.invoke_show_favorites(),
        "panel.search-history" => ui.invoke_show_search_history(),
        "doc.copy-path" => ui.invoke_copy_path(),
        "stats.week" => ui.invoke_show_week(),
        "stats.month" => ui.invoke_show_month(),
        "doc.split" => ui.invoke_split_current(),
        "stats.hot" => ui.invoke_show_hot(),
        "stats.tags" => ui.invoke_show_tag_stats(),
        "stats.doctor" => ui.invoke_show_doctor(),
        "stats.health-detail" => ui.invoke_show_health_detail(),
        "stats.orphans" => ui.invoke_show_orphans(),
        "doc.clean-empty" => ui.invoke_clean_empty_docs(),
        "panel.unresolved" => ui.invoke_toggle_unresolved(),
        "doc.diff-previous" => ui.invoke_diff_previous(),
        "doc.random" => ui.invoke_random_doc(),
        "doc.weekly" => ui.invoke_new_weekly(),
        "plugin.list" => ui.invoke_show_plugins(),
        "plugin.sample" => ui.invoke_plugin_sample(),
        "plugin.commands" => ui.invoke_show_plugin_commands(),
        "plugin.permissions" => ui.invoke_show_plugin_permissions(),
        "plugin.catalog" => ui.invoke_show_plugin_catalog(),
        "app.announcements" => ui.invoke_show_announcements(),
        "app.announcement-sample" => ui.invoke_announcement_sample(),
        "app.check-update" => ui.invoke_check_update(),
        "app.about" => ui.invoke_show_about(),
        "code.list" => ui.invoke_show_code_blocks(),
        "code.stats" => ui.invoke_show_code_stats(),
        "export.portable-manifest" => ui.invoke_portable_manifest(),
        "app.settings" => ui.invoke_toggle_settings(),
        "code.toggle-execution" => ui.invoke_toggle_code_execution(),
        "app.help" => ui.invoke_show_help(),
        "doc.trash" => ui.invoke_trash_current(),
        "nav.back" => ui.invoke_nav_back(),
        "nav.forward" => ui.invoke_nav_forward(),
        "doc.toggle-favorite" => ui.invoke_toggle_favorite(),
        "insert.table" => ui.invoke_insert_snippet(0),
        "insert.codeblock" => ui.invoke_insert_snippet(1),
        "insert.task" => ui.invoke_insert_snippet(2),
        "insert.time" => ui.invoke_insert_snippet(3),
        "edit.format-tables" => ui.invoke_format_tables(),
        "edit.count-selection" => ui.invoke_count_selection(),
        "export.portable-zip" => ui.invoke_portable_zip(),
        "stats.workspace" => ui.invoke_show_stats(),
        "code.run" => ui.invoke_run_code(),
        "view.palette" => ui.invoke_toggle_palette(),
        "view.theme" => ui.invoke_toggle_theme(),
        "view.font-smaller" => ui.invoke_font_delta(-1),
        "view.font-larger" => ui.invoke_font_delta(1),
        "view.bottom-panel" => ui.invoke_toggle_bottom(),
        "view.density" => ui.invoke_cycle_density(),
        "view.focus" => ui.set_focus_mode(!ui.get_focus_mode()),
        "view.sidebar" => ui.set_show_left(!ui.get_show_left()),
        "panel.notes" => ui.invoke_show_legacy_notes(),
        "fmt.strong" => ui.invoke_format_selection(0),
        "fmt.em" => ui.invoke_format_selection(1),
        "fmt.wikilink" => ui.invoke_format_selection(2),
        "fmt.h1" => ui.invoke_heading_level(1),
        "fmt.h2" => ui.invoke_heading_level(2),
        "fmt.h3" => ui.invoke_heading_level(3),
        _ => return false,
    }
    true
}

/// 注册表守卫后执行命令；未迁移/守卫拒绝时返回原因，不冒充可用。
fn run_registered_command(ui: &MainWindow, app: &App, id: &str) -> Result<(), String> {
    let reg = full_registry();
    reg.check(
        id,
        CommandContext {
            code_execution_enabled: app.ws.code_execution_enabled(),
        },
    )?;
    if dispatch_command(ui, id) {
        Ok(())
    } else {
        Err(format!("命令已登记但无分发实现：{id}"))
    }
}

fn refresh_palette(ui: &MainWindow, app: &mut App, query: &str) {
    let reg = full_registry();
    app.palette_plugin = app.ws.plugin_commands();
    let mut ids: Vec<String> = Vec::new();
    let mut rows: Vec<slint::SharedString> = Vec::new();
    for def in reg.search(query) {
        ids.push(def.id.to_string());
        rows.push(
            if def.state == ImplState::NotMigrated {
                format!("未迁移：{}（{}）", def.title, def.id)
            } else if def.shortcut.is_empty() {
                def.title.to_string()
            } else {
                format!("{}  {}", def.title, def.shortcut)
            }
            .into(),
        );
    }
    for (i, (cmd, _id, name)) in app.palette_plugin.iter().enumerate() {
        let label = format!("插件命令 {cmd}（{name}）");
        if query.is_empty() || label.contains(query) {
            ids.push(format!("plugin:{i}"));
            rows.push(label.into());
        }
    }
    app.palette_ids = ids;
    ui.set_palette_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
}

fn main() -> Result<(), slint::PlatformError> {
    let root: PathBuf = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("EIRVAN_WORKSPACE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("EIRVAN-Workspace"));
    let ws = Workspace::create(&root, "我的工作空间").expect("工作空间打开失败");
    let app = Rc::new(RefCell::new(App {
        ws,
        doc_ids: Vec::new(),
        tag_names: Vec::new(),
        heading_lines: Vec::new(),
        heading_texts: Vec::new(),
        link_targets: Vec::new(),
        link_names: Vec::new(),
        link_ambiguous: Vec::new(),
        backlink_sources: Vec::new(),
        backlink_names: Vec::new(),
        version_ts: Vec::new(),
        trashed_ids: Vec::new(),
        asset_refs: Vec::new(),
        asset_paths: Vec::new(),
        large_text: Rc::from(""),
        edit_line: None,
        dark: true,
        template_names: Vec::new(),
        pending_replace: None,
        graph_ids: Vec::new(),
        graph_base: Vec::new(),
        graph_edge_pairs: Vec::new(),
        graph_scale: 1.0,
        graph_off: (0.0, 0.0),
        tasks_mode: false,
        task_refs: Vec::new(),
        task_texts: Vec::new(),
        find_lines: Vec::new(),
        find_pos: -1,
        pending_empty_trash: false,
        pending_clean_empty: false,
        unresolved_mode: false,
        unresolved_names: Vec::new(),
        daily_goal: 0,
        preview_mode: false,
        settings_mode: false,
        wrap_mode: false,
        code_execution: false,
        last_probe: None,
        pending_probe: false,
        last_sel_count: -1,
        clipboard: None,
        nav_back: Vec::new(),
        nav_fwd: Vec::new(),
        nav_jump: false,
        pending_delete_trashed: None,
        palette_mode: false,
        palette_ids: Vec::new(),
        palette_plugin: Vec::new(),
        prev_text: String::new(),
        tabs: Vec::new(),
        pinned: std::collections::HashSet::new(),
        density: 1,
        closed_tabs: Vec::new(),
        font_size: 17.0,
        graph_mode: false,
        sort_mode: 0,
        recent: Vec::new(),
        favorites: Vec::new(),
        current_id: None,
        filter: Filter::All,
        active: None,
        dirty: false,
        large: false,
    }));

    let ui = MainWindow::new()?;
    // 主题选择记在工作空间设置里，下次打开沿用
    let theme_file = app.borrow().ws.root().join(".eirvan/settings/theme.txt");
    app.borrow_mut().dark = std::fs::read_to_string(&theme_file)
        .map(|v| v.trim() == "dark")
        .unwrap_or(false);
    let tokens = if app.borrow().dark {
        Tokens::dark()
    } else {
        Tokens::light()
    };
    apply_theme(&ui, &tokens);
    {
        let mut app = app.borrow_mut();
        let settings = app.ws.root().join(".eirvan/settings");
        app.wrap_mode = std::fs::read_to_string(settings.join("wrap.txt"))
            .map(|v| v.trim() == "on")
            .unwrap_or(false);
        ui.set_wrap_mode(app.wrap_mode);
        app.code_execution = app.ws.code_execution_enabled();
        ui.set_code_execution_enabled(app.code_execution);
        app.daily_goal = std::fs::read_to_string(settings.join("goal.txt"))
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        app.sort_mode = match std::fs::read_to_string(settings.join("sort.txt"))
            .map(|v| v.trim().to_owned())
            .unwrap_or_default()
            .as_str()
        {
            "recent" => 1,
            "modified" => 2,
            "size" => 3,
            _ => 0,
        };
        if let Ok(text) = std::fs::read_to_string(settings.join("favorites.txt")) {
            app.favorites = text
                .lines()
                .filter_map(|l| l.trim().parse::<ObjectId>().ok())
                .collect();
        }
        if let Ok(text) = std::fs::read_to_string(settings.join("recent.txt")) {
            app.recent = text
                .lines()
                .filter_map(|l| l.trim().parse::<ObjectId>().ok())
                .collect();
        }
        ui.set_sort_label(sort_label(app.sort_mode).into());
        app.wrap_mode = std::fs::read_to_string(settings.join("wrap.txt"))
            .map(|v| v.trim() == "on")
            .unwrap_or(false);
        ui.set_wrap_mode(app.wrap_mode);
    }
    ui.set_theme_label(
        if app.borrow().dark {
            "亮色主题"
        } else {
            "深色主题"
        }
        .into(),
    );
    {
        let mut app = app.borrow_mut();
        refresh_docs(&ui, &mut app);
        refresh_tags(&ui, &mut app);
        refresh_assets(&ui, &mut app);
        refresh_templates(&ui, &mut app);
        if !app.doc_ids.is_empty() {
            open_doc(&ui, &mut app, 0);
        }
        let unread = app.ws.unread_announcements_count();
        if unread > 0 {
            ui.set_status(format!("有 {unread} 条未读公告，点顶栏「公告」查看").into());
        } else {
            match app.ws.days_since_backup() {
                None => ui.set_status("还没有备份过：左侧栏粘贴目标目录回车即可全量备份".into()),
                Some(d) if d >= 7 => ui.set_status(
                    format!("已 {d} 天没备份，建议备份一次（左侧栏粘贴目录回车）").into(),
                ),
                _ => {}
            }
        }
    }

    macro_rules! on {
        ($setter:ident, |$ui:ident, $app:ident $(, $arg:ident)*| $body:block) => {{
            let weak = ui.as_weak();
            let app = app.clone();
            ui.$setter(move |$($arg),*| {
                let Some($ui) = weak.upgrade() else { return };
                let mut $app = app.borrow_mut();
                $body
            });
        }};
    }

    on!(on_open_doc, |ui, app, i| {
        open_doc(&ui, &mut app, i as usize);
    });
    on!(on_new_doc, |ui, app| {
        match app.ws.create_document("未命名文档", "# 未命名文档\n") {
            Ok(_) => {
                app.filter = Filter::All;
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                let last = app.doc_ids.len() - 1;
                open_doc(&ui, &mut app, last);
            }
            Err(e) => ui.set_status(format!("新建失败：{e}").into()),
        }
    });
    on!(on_save, |ui, app| {
        save_current(&ui, &mut app, false);
    });
    on!(on_edited, |ui, app, text| {
        let text = match eirvan_workspace::list_continuation(&app.prev_text, &text) {
            Some((continued, offset)) => {
                ui.set_document(continued.clone().into());
                ui.set_sel_offset(offset as i32);
                ui.set_sel_counter(ui.get_sel_counter() + 1);
                continued
            }
            None => text.to_string(),
        };
        app.prev_text = text.clone();
        set_stats(&ui, &text);
        set_line_numbers(&ui, &text);
        if !app.dirty {
            app.dirty = true;
            refresh_tabs(&ui, &app);
            ui.set_status("编辑中…（3 秒后自动保存）".into());
        }
    });

    on!(on_search, |ui, app, q| {
        let q = q.trim().to_owned();
        if !q.is_empty() {
            let dir = app.ws.root().join(".eirvan/settings");
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join("search-history.txt");
            let mut hist: Vec<String> = std::fs::read_to_string(&file)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .filter(|h| h != &q)
                .collect();
            hist.insert(0, q.clone());
            hist.truncate(20);
            let _ = std::fs::write(&file, hist.join("\n"));
        }
        app.filter = if q.is_empty() {
            Filter::All
        } else {
            Filter::Search(q)
        };
        app.active = None;
        refresh_docs(&ui, &mut app);
    });
    on!(on_pick_tag, |ui, app, i| {
        if let Some(tag) = app.tag_names.get(i as usize).cloned() {
            app.filter = Filter::Tag(tag);
            app.active = None;
            refresh_docs(&ui, &mut app);
        }
    });
    on!(on_tag_action, |ui, app, i, kind| {
        let Some(tag) = app.tag_names.get(i as usize).cloned() else {
            return;
        };
        match kind {
            0 => {
                app.filter = Filter::Tag(tag);
                app.active = None;
                refresh_docs(&ui, &mut app);
            }
            1 => {
                if app.dirty {
                    save_current(&ui, &mut app, true);
                }
                match app.ws.export_tag_html(&tag) {
                    Ok((0, _)) => ui.set_status(format!("标签 #{tag} 下没有文档").into()),
                    Ok((n, path)) => {
                        ui.set_status(format!("已导出 {n} 篇到 {}", path.display()).into())
                    }
                    Err(e) => ui.set_status(format!("导出失败：{e}").into()),
                }
            }
            _ => {
                if app.clipboard.is_none() {
                    app.clipboard = arboard::Clipboard::new().ok();
                }
                if let Some(c) = app.clipboard.as_mut() {
                    let _ = c.set_text(format!("#{tag}"));
                    ui.set_status(format!("已复制 #{tag}").into());
                }
            }
        }
    });
    on!(on_clear_filter, |ui, app| {
        app.filter = Filter::All;
        app.active = None;
        refresh_docs(&ui, &mut app);
    });

    on!(on_open_link, |ui, app, i| {
        let idx = i as usize;
        match app.link_targets.get(idx).copied().flatten() {
            Some(id) => jump_to(&ui, &mut app, id),
            None => {
                if app.link_ambiguous.get(idx).copied().unwrap_or(false) {
                    ui.set_status("同名歧义：有多篇同名文档，先改名消歧".into());
                    return;
                }
                let name = app.link_names.get(idx).cloned().unwrap_or_default();
                if name.is_empty() {
                    return;
                }
                if app.dirty {
                    save_current(&ui, &mut app, true);
                }
                match app.ws.create_document(&name, &format!("# {name}\n\n")) {
                    Ok(id) => {
                        jump_to(&ui, &mut app, id);
                        ui.set_status(format!("已新建「{name}」，链接已解析").into());
                    }
                    Err(e) => ui.set_status(format!("新建失败：{e}").into()),
                }
            }
        }
    });
    on!(on_copy_link, |ui, app, i| {
        let Some(name) = app.link_names.get(i as usize).cloned() else {
            return;
        };
        if name.is_empty() {
            ui.set_status("这是本文内小节链接，没有可复制的双链".into());
            return;
        }
        let link = format!("[[{name}]]");
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(link.clone());
            ui.set_status(format!("已复制 {link}").into());
        }
    });
    on!(on_copy_backlink, |ui, app, i| {
        let Some(name) = app.backlink_names.get(i as usize).cloned() else {
            return;
        };
        let link = format!("[[{name}]]");
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(link.clone());
            ui.set_status(format!("已复制 {link}").into());
        }
    });
    on!(on_open_backlink, |ui, app, i| {
        if let Some(&id) = app.backlink_sources.get(i as usize) {
            jump_to(&ui, &mut app, id);
        }
    });

    on!(on_open_heading, |ui, app, i| {
        if let Some(&line) = app.heading_lines.get(i as usize) {
            if app.large {
                // 大文件行虚拟化视图：每行 22px，直接滚到标题行
                ui.set_lines_viewport_y(-((line - 1) as f32) * 22.0);
            } else {
                ui.set_editor_scroll_y(-((line - 1) as f32) * app.font_size * 1.25);
                ui.set_status(format!("已定位到第 {line} 行").into());
            }
        }
    });

    on!(on_doc_action, |ui, app, idx, kind| {
        let Some(&id) = app.doc_ids.get(idx as usize) else {
            return;
        };
        match kind {
            0 => open_doc(&ui, &mut app, idx as usize),
            1 => match app.ws.duplicate_document(id) {
                Ok(new_id) => {
                    app.filter = Filter::All;
                    refresh_docs(&ui, &mut app);
                    jump_to(&ui, &mut app, new_id);
                    ui.set_status("已复制文档并打开副本".into());
                }
                Err(e) => ui.set_status(format!("复制失败：{e}").into()),
            },
            2 => {
                if app.favorites.contains(&id) {
                    app.favorites.retain(|f| *f != id);
                    ui.set_status("已取消收藏".into());
                } else {
                    app.favorites.push(id);
                    ui.set_status("已收藏并置顶".into());
                }
                let file = app.ws.root().join(".eirvan/settings/favorites.txt");
                let _ = std::fs::write(
                    &file,
                    app.favorites
                        .iter()
                        .map(|f| f.to_string())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
                refresh_docs(&ui, &mut app);
            }
            _ => match app.ws.trash_document(id) {
                Ok(()) => {
                    let was_current = app.current_id == Some(id);
                    if was_current {
                        app.current_id = None;
                        app.active = None;
                        ui.set_document(SharedString::default());
                        ui.set_current_title(SharedString::default());
                    }
                    refresh_docs(&ui, &mut app);
                    refresh_tags(&ui, &mut app);
                    refresh_history_trash(&ui, &mut app);
                    ui.set_status("已移到回收站（右侧栏可恢复）".into());
                    if was_current && !app.doc_ids.is_empty() {
                        open_doc(&ui, &mut app, 0);
                    }
                }
                Err(e) => ui.set_status(format!("删除失败：{e}").into()),
            },
        }
    });
    on!(on_trash_current, |ui, app| {
        let Some(id) = app.current_id else { return };
        match app.ws.trash_document(id) {
            Ok(()) => {
                app.current_id = None;
                app.active = None;
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                refresh_history_trash(&ui, &mut app);
                ui.set_document(SharedString::default());
                ui.set_current_title(SharedString::default());
                ui.set_status("已移到回收站（右侧栏可恢复）".into());
                if !app.doc_ids.is_empty() {
                    open_doc(&ui, &mut app, 0);
                }
            }
            Err(e) => ui.set_status(format!("删除失败：{e}").into()),
        }
    });
    on!(on_restore_version, |ui, app, i| {
        let (Some(id), Some(&ts)) = (app.current_id, app.version_ts.get(i as usize)) else {
            return;
        };
        match app.ws.restore_version(id, ts) {
            Ok(()) => {
                // 恢复前当前版已自动留档，恢复本身可撤销
                if let Some(index) = app.doc_ids.iter().position(|&d| d == id) {
                    open_doc(&ui, &mut app, index);
                }
                ui.set_status(format!("已恢复到 {} 的版本", fmt_ts_ms(ts)).into());
            }
            Err(e) => ui.set_status(format!("恢复失败：{e}").into()),
        }
    });
    on!(on_version_action, |ui, app, i, kind| {
        let (Some(id), Some(&ts)) = (app.current_id, app.version_ts.get(i as usize)) else {
            return;
        };
        if kind == 0 {
            match app.ws.restore_version(id, ts) {
                Ok(()) => {
                    if let Some(index) = app.doc_ids.iter().position(|&d| d == id) {
                        open_doc(&ui, &mut app, index);
                    }
                    ui.set_status(format!("已恢复到 {} 的版本", fmt_ts_ms(ts)).into());
                }
                Err(e) => ui.set_status(format!("恢复失败：{e}").into()),
            }
        } else {
            match app.ws.read_version(id, ts) {
                Ok(content) => {
                    let text = format!("# {} 的版本（只读查看）\n\n{content}", fmt_ts_ms(ts));
                    ui.set_preview_text(slint::StyledText::from_plain_text(&text));
                    ui.set_has_preview_image(false);
                    app.preview_mode = true;
                    ui.set_preview_mode(true);
                    ui.set_status("正在查看旧版，点「返回编辑」退出，不影响当前内容".into());
                }
                Err(e) => ui.set_status(format!("读取失败：{e}").into()),
            }
        }
    });
    on!(on_restore_trashed, |ui, app, i| {
        let Some(&id) = app.trashed_ids.get(i as usize) else {
            return;
        };
        match app.ws.restore_document(id) {
            Ok(()) => {
                refresh_history_trash(&ui, &mut app);
                jump_to(&ui, &mut app, id);
                ui.set_status("已从回收站恢复".into());
            }
            Err(e) => ui.set_status(format!("恢复失败：{e}").into()),
        }
    });

    on!(on_trash_action, |ui, app, i, kind| {
        let Some(&id) = app.trashed_ids.get(i as usize) else {
            return;
        };
        if kind == 0 {
            app.pending_delete_trashed = None;
            if app.ws.restore_document(id).is_ok() {
                refresh_history_trash(&ui, &mut app);
                jump_to(&ui, &mut app, id);
                ui.set_status("已从回收站恢复".into());
            }
            return;
        }
        if app.pending_delete_trashed != Some(id) {
            app.pending_delete_trashed = Some(id);
            ui.set_status("再右键选一次「永久删除这一篇」确认，不可恢复".into());
            return;
        }
        app.pending_delete_trashed = None;
        match app.ws.delete_trashed(id) {
            Ok(()) => {
                refresh_history_trash(&ui, &mut app);
                ui.set_status("已永久删除".into());
            }
            Err(e) => ui.set_status(format!("删除失败：{e}").into()),
        }
    });
    on!(on_today, |ui, app| {
        let date = eirvan_workspace::today_beijing();
        match app.ws.open_or_create_daily(&date) {
            Ok(id) => {
                refresh_tags(&ui, &mut app);
                jump_to(&ui, &mut app, id);
            }
            Err(e) => ui.set_status(format!("今日笔记打开失败：{e}").into()),
        }
    });

    on!(on_import_asset, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        if path.is_empty() {
            return;
        }
        match app.ws.import_asset(std::path::Path::new(&path)) {
            Ok(result) => {
                refresh_assets(&ui, &mut app);
                ui.set_status(
                    if result.deduplicated {
                        format!("已存在相同内容，复用资源：{}", result.relative_path)
                    } else {
                        format!("资源已导入：{}", result.relative_path)
                    }
                    .into(),
                );
            }
            Err(e) => ui.set_status(format!("导入失败：{e}").into()),
        }
    });
    on!(on_insert_asset, |ui, app, i| {
        let Some(reference) = app.asset_refs.get(i as usize).cloned() else {
            return;
        };
        if app.large || app.current_id.is_none() {
            ui.set_status("先打开一篇可编辑文档再插入资源".into());
            return;
        }
        let mut text = ui.get_document().to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&reference);
        text.push('\n');
        ui.set_document(text.into());
        app.dirty = true;
        ui.set_status("已插入资源引用（Ctrl+S 保存）".into());
    });

    on!(on_pick_line, |ui, app, i| {
        let index = i as usize;
        let line_text = app
            .large_text
            .lines()
            .nth(index)
            .unwrap_or_default()
            .to_owned();
        app.edit_line = Some(index);
        ui.set_edit_line_label(format!("第 {} 行", index + 1).into());
        ui.set_edit_line_text(line_text.into());
    });
    on!(on_apply_line, |ui, app, text| {
        let (Some(id), Some(index)) = (app.current_id, app.edit_line) else {
            ui.set_status("先点选一行再编辑".into());
            return;
        };
        let Some(updated) = eirvan_workspace::replace_line(&app.large_text, index, &text) else {
            ui.set_status("行号越界，未保存".into());
            return;
        };
        match app.ws.save_document(id, &updated) {
            Ok(()) => {
                app.large_text = Rc::from(updated.as_str());
                ui.set_lines(ModelRc::new(LineModel::new(app.large_text.clone())));
                refresh_links(&ui, &mut app, id);
                refresh_outline(&ui, &mut app, id);
                refresh_history_trash(&ui, &mut app);
                ui.set_status(format!("第 {} 行已保存（旧版在时光机）", index + 1).into());
            }
            Err(e) => ui.set_status(format!("保存失败：{e}").into()),
        }
    });

    on!(on_toggle_theme, |ui, app| {
        app.dark = !app.dark;
        let tokens = if app.dark {
            Tokens::dark()
        } else {
            Tokens::light()
        };
        apply_theme(&ui, &tokens);
        ui.set_theme_label(
            if app.dark {
                "亮色主题"
            } else {
                "深色主题"
            }
            .into(),
        );
        let theme_file = app.ws.root().join(".eirvan/settings/theme.txt");
        let _ = std::fs::write(&theme_file, if app.dark { "dark" } else { "light" });
        ui.set_status(
            if app.dark {
                "已切换深色主题"
            } else {
                "已切换亮色主题"
            }
            .into(),
        );
    });

    on!(on_show_stats, |ui, app| {
        let (docs, assets, total) = app.ws.workspace_stats();
        let today = app.ws.written_today_chars();
        ui.set_goal_progress(if app.daily_goal > 0 {
            (today.max(0) as f32 / app.daily_goal as f32).min(1.0)
        } else {
            -1.0
        });
        let goal_note = if app.daily_goal > 0 {
            format!(
                " · 目标 {} 字（{}%）",
                app.daily_goal,
                (today.max(0) * 100 / app.daily_goal).min(999)
            )
        } else {
            String::new()
        };
        ui.set_status(
            format!(
                "全空间：{docs} 篇文档 · {assets} 个资源 · 共 {total} 字 · 今日净增 {today} 字{goal_note} · 连续写作 {} 天",
                app.ws.writing_streak_days()
            )
            .into(),
        );
    });

    on!(on_export_html, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再导出".into());
            return;
        };
        match app.ws.export_html(id) {
            Ok(path) => ui.set_status(format!("已导出：{}", path.display()).into()),
            Err(e) => ui.set_status(format!("导出失败：{e}").into()),
        }
    });

    on!(on_rename, |ui, app, title| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再重命名".into());
            return;
        };
        match app.ws.rename_document(id, &title) {
            Ok(()) => {
                refresh_docs(&ui, &mut app);
                // 刷新后重新定位当前文档的选中行
                if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
                    app.active = Some(pos);
                    ui.set_active(pos as i32);
                }
                let name = app
                    .ws
                    .list_documents()
                    .iter()
                    .find(|d| d.object_id == id)
                    .map(|d| d.display_name.clone())
                    .unwrap_or_default();
                ui.set_current_title(name.clone().into());
                ui.set_status(format!("已重命名为《{name}》（ID 与双链不变）").into());
            }
            Err(e) => ui.set_status(format!("重命名失败：{e}").into()),
        }
    });

    on!(on_pick_template, |ui, app, i| {
        let Some(name) = app.template_names.get(i as usize).cloned() else {
            return;
        };
        match app.ws.create_from_template(&name, "") {
            Ok(id) => {
                app.filter = Filter::All;
                ui.set_filter_label(SharedString::default());
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
                    open_doc(&ui, &mut app, pos);
                }
                ui.set_status(format!("已按模板《{name}》新建，顶栏可改标题").into());
            }
            Err(e) => ui.set_status(format!("模板新建失败：{e}").into()),
        }
    });

    on!(on_replace_all, |ui, app, from, to| {
        let from = from.to_string();
        let to = to.to_string();
        if from.is_empty() {
            ui.set_status("先输入要查找的词".into());
            return;
        }
        // 两段式：第一次点只预览，内容不变再点一次才执行
        if app.pending_replace.as_ref() == Some(&(from.clone(), to.clone())) {
            app.pending_replace = None;
            match app.ws.replace_all(&from, &to) {
                Ok((docs, hits)) => {
                    refresh_docs(&ui, &mut app);
                    refresh_tags(&ui, &mut app);
                    if let Some(pos) = app.active {
                        if pos < app.doc_ids.len() {
                            open_doc(&ui, &mut app, pos);
                        }
                    }
                    ui.set_status(format!("已替换 {docs} 篇共 {hits} 处（旧版在时光机）").into());
                }
                Err(e) => ui.set_status(format!("替换失败：{e}").into()),
            }
        } else {
            let (docs, hits) = app.ws.preview_replace(&from);
            app.pending_replace = Some((from.clone(), to.clone()));
            ui.set_status(
                format!("预览：「{from}」在 {docs} 篇中共 {hits} 处，再点一次替换执行").into(),
            );
        }
    });

    on!(on_toggle_graph, |ui, app| {
        app.graph_mode = !app.graph_mode;
        ui.set_graph_mode(app.graph_mode);
        if app.graph_mode {
            refresh_graph(&ui, &mut app);
        }
    });
    on!(on_pick_node, |ui, app, i| {
        let Some(&id) = app.graph_ids.get(i as usize) else {
            return;
        };
        app.graph_mode = false;
        ui.set_graph_mode(false);
        app.filter = Filter::All;
        ui.set_filter_label(SharedString::default());
        refresh_docs(&ui, &mut app);
        if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
            open_doc(&ui, &mut app, pos);
        }
    });

    on!(on_toggle_sort, |ui, app| {
        app.sort_mode = (app.sort_mode + 1) % 4;
        let sort_file = app.ws.root().join(".eirvan/settings/sort.txt");
        let _ = std::fs::write(
            &sort_file,
            match app.sort_mode {
                1 => "recent",
                2 => "modified",
                3 => "size",
                _ => "name",
            },
        );
        ui.set_sort_label(sort_label(app.sort_mode).into());
        refresh_docs(&ui, &mut app);
        if let Some(id) = app.current_id {
            if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
                app.active = Some(pos);
                ui.set_active(pos as i32);
            }
        }
    });

    on!(on_toggle_favorite, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再收藏".into());
            return;
        };
        if app.favorites.contains(&id) {
            app.favorites.retain(|f| *f != id);
            ui.set_status("已取消收藏".into());
        } else {
            app.favorites.push(id);
            ui.set_status("已收藏并置顶".into());
        }
        let file = app.ws.root().join(".eirvan/settings/favorites.txt");
        let _ = std::fs::write(
            &file,
            app.favorites
                .iter()
                .map(|f| f.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        ui.set_favorite_label(
            if app.favorites.contains(&id) {
                "★ 已收藏"
            } else {
                "☆ 收藏"
            }
            .into(),
        );
        refresh_docs(&ui, &mut app);
        if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
            app.active = Some(pos);
            ui.set_active(pos as i32);
        }
    });

    on!(on_import_dir, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        if path.is_empty() {
            return;
        }
        match app.ws.import_markdown_dir(std::path::Path::new(&path)) {
            Ok((imported, skipped)) => {
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                ui.set_status(format!("导入完成：新增 {imported} 篇，跳过 {skipped} 篇").into());
            }
            Err(e) => ui.set_status(format!("导入失败：{e}").into()),
        }
    });

    on!(on_duplicate_doc, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再复制".into());
            return;
        };
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.duplicate_document(id) {
            Ok(new_id) => {
                app.filter = Filter::All;
                ui.set_filter_label(SharedString::default());
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                if let Some(pos) = app.doc_ids.iter().position(|d| *d == new_id) {
                    open_doc(&ui, &mut app, pos);
                }
                ui.set_status("已复制并打开副本".into());
            }
            Err(e) => ui.set_status(format!("复制失败：{e}").into()),
        }
    });

    fn refresh_tasks(ui: &MainWindow, app: &mut App) {
        let tasks = app.ws.all_tasks();
        let open = tasks.iter().filter(|t| !t.4).count();
        app.task_refs = tasks.iter().map(|t| (t.0, t.2)).collect();
        app.task_texts = tasks.iter().map(|t| t.3.clone()).collect();
        let rows: Vec<SharedString> = tasks
            .iter()
            .map(|t| format!("{} {}（{}）", if t.4 { "☑" } else { "☐" }, t.3, t.1).into())
            .collect();
        ui.set_task_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_status(format!("待办汇总：未完成 {open} 项，共 {} 项", tasks.len()).into());
    }
    on!(on_toggle_tasks, |ui, app| {
        app.tasks_mode = !app.tasks_mode;
        if app.tasks_mode && app.dirty {
            save_current(&ui, &mut app, true);
        }
        ui.set_tasks_mode(app.tasks_mode);
        if app.tasks_mode {
            refresh_tasks(&ui, &mut app);
        }
    });
    on!(on_toggle_task, |ui, app, idx| {
        if let Some((id, line)) = app.task_refs.get(idx as usize).copied() {
            match app.ws.toggle_task(id, line) {
                Ok(_) => refresh_tasks(&ui, &mut app),
                Err(e) => ui.set_status(format!("切换失败：{e}").into()),
            }
        }
    });
    on!(on_copy_task_text, |ui, app, idx| {
        let Some(text) = app.task_texts.get(idx as usize).cloned() else {
            return;
        };
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(text.clone());
            ui.set_status(format!("已复制待办：{text}").into());
        }
    });
    on!(on_open_task_doc, |ui, app, idx| {
        if let Some((id, _)) = app.task_refs.get(idx as usize).copied() {
            app.tasks_mode = false;
            ui.set_tasks_mode(false);
            app.filter = Filter::All;
            ui.set_filter_label(SharedString::default());
            refresh_docs(&ui, &mut app);
            if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
                open_doc(&ui, &mut app, pos);
            }
        }
    });

    on!(on_find_in_doc, |ui, app, q| {
        let q = q.to_string();
        let content: String = if app.large {
            app.large_text.to_string()
        } else {
            ui.get_document().to_string()
        };
        let ql = q.to_lowercase();
        let mut rows: Vec<SharedString> = Vec::new();
        app.find_lines.clear();
        app.find_pos = -1;
        if !q.trim().is_empty() {
            for (i, line) in content.lines().enumerate() {
                if line.to_lowercase().contains(&ql) {
                    app.find_lines.push(i);
                    rows.push(format!("第{}行 {}", i + 1, line.trim()).into());
                    if rows.len() >= 200 {
                        break;
                    }
                }
            }
        }
        let n = rows.len();
        ui.set_find_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_status(format!("文档内查找「{q}」：{n} 行命中").into());
    });
    on!(on_find_step, |ui, app, step| {
        let n = app.find_lines.len() as i32;
        if n == 0 {
            ui.set_status("先 Ctrl+F 查找，再用 ↑↓ 跳转命中".into());
            return;
        }
        app.find_pos = if app.find_pos < 0 {
            if step > 0 {
                0
            } else {
                n - 1
            }
        } else {
            (app.find_pos + step).rem_euclid(n)
        };
        let line = app.find_lines[app.find_pos as usize];
        if app.large {
            ui.set_lines_viewport_y(-(line as f32) * 22.0);
        } else {
            ui.set_editor_scroll_y(-(line as f32) * app.font_size * 1.25);
        }
        ui.set_status(format!("第 {}/{} 处命中 · 第 {} 行", app.find_pos + 1, n, line + 1).into());
    });
    on!(on_copy_find_line, |ui, app, idx| {
        let Some(&line) = app.find_lines.get(idx as usize) else {
            return;
        };
        let content: String = if app.large {
            app.large_text.to_string()
        } else {
            ui.get_document().to_string()
        };
        let Some(text) = content.lines().nth(line) else {
            return;
        };
        let text = text.to_string();
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(text);
            ui.set_status(format!("已复制第 {} 行", line + 1).into());
        }
    });
    on!(on_open_find_hit, |ui, app, idx| {
        app.find_pos = idx;
        if let Some(line) = app.find_lines.get(idx as usize).copied() {
            if app.large {
                ui.set_lines_viewport_y(-(line as f32) * 22.0);
                ui.set_status(format!("已定位到第 {} 行", line + 1).into());
            } else {
                ui.set_editor_scroll_y(-(line as f32) * app.font_size * 1.25);
                ui.set_status(format!("已定位到第 {} 行", line + 1).into());
            }
        }
    });

    on!(on_goto_line, |ui, app, t| {
        let Ok(n) = t.trim().parse::<usize>() else {
            ui.set_status("行号要填数字，比如 120".into());
            return;
        };
        let line = n.saturating_sub(1);
        if app.large {
            ui.set_lines_viewport_y(-(line as f32) * 22.0);
        } else {
            ui.set_editor_scroll_y(-(line as f32) * app.font_size * 1.25);
        }
        ui.set_status(format!("已跳到第 {n} 行").into());
    });
    on!(on_copy_path, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档".into());
            return;
        };
        let rel = app
            .ws
            .list_documents()
            .iter()
            .find(|d| d.object_id == id)
            .map(|d| d.relative_path.clone());
        let Some(rel) = rel else { return };
        let path = app.ws.root().join(rel).display().to_string();
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        match app.clipboard.as_mut() {
            Some(c) => {
                let _ = c.set_text(path.clone());
                ui.set_status(format!("已复制路径：{path}").into());
            }
            None => ui.set_status("剪贴板不可用".into()),
        }
    });
    on!(on_font_delta, |ui, app, d| {
        app.font_size = if d == 0 {
            15.0
        } else {
            (app.font_size + d as f32).clamp(11.0, 28.0)
        };
        ui.set_editor_font_size(app.font_size);
        let dir = app.ws.root().join(".eirvan/settings");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("font.txt"), app.font_size.to_string());
        ui.set_status(format!("字号 {}", app.font_size as i32).into());
    });

    on!(on_export_all, |ui, app| {
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.export_all_html() {
            Ok((n, path)) => {
                ui.set_status(format!("已导出 {n} 篇，目录页 {}", path.display()).into())
            }
            Err(e) => ui.set_status(format!("导出全部失败：{e}").into()),
        }
    });

    on!(on_backup_to, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        if path.is_empty() {
            return;
        }
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.backup_to(std::path::Path::new(&path)) {
            Ok(r) => ui.set_status(
                format!(
                    "备份完成：{} 个文件，{} KB → {}",
                    r.files,
                    r.bytes / 1024,
                    r.path.display()
                )
                .into(),
            ),
            Err(e) => ui.set_status(format!("备份失败：{e}").into()),
        }
    });

    on!(on_milestone, |ui, app, tag| {
        let tag = tag.trim().to_owned();
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再打里程碑".into());
            return;
        };
        if tag.is_empty() {
            return;
        }
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.milestone(id, &tag) {
            Ok(()) => {
                refresh_history_trash(&ui, &mut app);
                ui.set_status(format!("已打里程碑 ★ {tag}").into());
            }
            Err(e) => ui.set_status(format!("里程碑失败：{e}").into()),
        }
    });

    on!(on_rename_tag, |ui, app, text| {
        let text = text.to_string();
        let mut parts = text.split_whitespace();
        let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
            ui.set_status("格式：旧标签 新标签（空格分隔）".into());
            return;
        };
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.rename_tag(old, new) {
            Ok(n) => {
                refresh_tags(&ui, &mut app);
                if let Some(id) = app.current_id {
                    if let Some(pos) = app.doc_ids.iter().position(|d| *d == id) {
                        open_doc(&ui, &mut app, pos);
                    }
                }
                ui.set_status(format!("标签 #{old} → #{new}，改了 {n} 篇").into());
            }
            Err(e) => ui.set_status(format!("标签改名失败：{e}").into()),
        }
    });

    on!(on_clean_orphans, |ui, app| {
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.trash_orphan_assets() {
            Ok(0) => ui.set_status("没有未引用的资源".into()),
            Ok(n) => {
                refresh_assets(&ui, &mut app);
                ui.set_status(
                    format!("已清理 {n} 个未引用资源到回收站（.eirvan/trash/assets）").into(),
                );
            }
            Err(e) => ui.set_status(format!("清理失败：{e}").into()),
        }
    });

    on!(on_empty_trash, |ui, app| {
        let n = app.ws.trash_count();
        if n == 0 {
            app.pending_empty_trash = false;
            ui.set_status("回收站是空的".into());
            return;
        }
        if !app.pending_empty_trash {
            app.pending_empty_trash = true;
            ui.set_status(format!("回收站有 {n} 项，清空后不可恢复。再点一次「清空」确认").into());
            return;
        }
        app.pending_empty_trash = false;
        match app.ws.empty_trash() {
            Ok(n) => {
                refresh_history_trash(&ui, &mut app);
                ui.set_status(format!("回收站已清空，删除 {n} 项").into());
            }
            Err(e) => ui.set_status(format!("清空失败：{e}").into()),
        }
    });

    fn refresh_unresolved(ui: &MainWindow, app: &mut App) {
        let list = app.ws.unresolved_links();
        // 按目标名去重汇总：目标 ← 来源篇数
        let mut names: Vec<String> = Vec::new();
        let mut counts: Vec<usize> = Vec::new();
        for (_, _, link) in &list {
            if link.candidates.len() > 1 || link.link.target.is_empty() {
                continue;
            }
            match names.iter().position(|n| *n == link.link.target) {
                Some(i) => counts[i] += 1,
                None => {
                    names.push(link.link.target.clone());
                    counts.push(1);
                }
            }
        }
        let rows: Vec<SharedString> = names
            .iter()
            .zip(&counts)
            .map(|(n, c)| format!("[[{n}]]（{c} 处引用）").into())
            .collect();
        ui.set_status(format!("未解析清单：{} 个目标待建档", names.len()).into());
        app.unresolved_names = names;
        ui.set_unresolved_rows(ModelRc::new(VecModel::from(rows)));
    }
    on!(on_toggle_unresolved, |ui, app| {
        app.unresolved_mode = !app.unresolved_mode;
        if app.unresolved_mode && app.dirty {
            save_current(&ui, &mut app, true);
        }
        ui.set_unresolved_mode(app.unresolved_mode);
        if app.unresolved_mode {
            refresh_unresolved(&ui, &mut app);
        }
    });
    on!(on_copy_unresolved_name, |ui, app, idx| {
        let Some(name) = app.unresolved_names.get(idx as usize).cloned() else {
            return;
        };
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(name.clone());
            ui.set_status(format!("已复制：{name}").into());
        }
    });
    on!(on_create_unresolved, |ui, app, idx| {
        if let Some(name) = app.unresolved_names.get(idx as usize).cloned() {
            match app.ws.create_document(&name, &format!("# {name}\n\n")) {
                Ok(id) => {
                    app.unresolved_mode = false;
                    ui.set_unresolved_mode(false);
                    jump_to(&ui, &mut app, id);
                    ui.set_status(format!("已建档「{name}」").into());
                }
                Err(e) => ui.set_status(format!("建档失败：{e}").into()),
            }
        }
    });

    on!(on_random_doc, |ui, app| {
        let docs = app.ws.list_documents();
        if docs.is_empty() {
            ui.set_status("还没有文档".into());
            return;
        }
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as usize)
            .unwrap_or(0);
        let mut idx = seed % docs.len();
        if docs.len() > 1 && Some(docs[idx].object_id) == app.current_id {
            idx = (idx + 1) % docs.len();
        }
        let id = docs[idx].object_id;
        jump_to(&ui, &mut app, id);
        ui.set_status("随机打开一篇".into());
    });

    on!(on_export_tag, |ui, app, tag| {
        let tag = tag.trim().to_string();
        if tag.is_empty() {
            return;
        }
        if app.dirty {
            save_current(&ui, &mut app, true);
        }
        match app.ws.export_tag_html(&tag) {
            Ok((0, _)) => ui.set_status(format!("标签 #{tag} 下没有文档").into()),
            Ok((n, path)) => ui.set_status(format!("已导出 {n} 篇到 {}", path.display()).into()),
            Err(e) => ui.set_status(format!("导出失败：{e}").into()),
        }
    });

    on!(on_set_goal, |ui, app, text| {
        match text.trim().parse::<i64>() {
            Ok(n) if n >= 0 => {
                app.daily_goal = n;
                let dir = app.ws.root().join(".eirvan/settings");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("goal.txt"), n.to_string());
                if n == 0 {
                    ui.set_status("每日字数目标已取消".into());
                } else {
                    ui.set_status(
                        format!("每日字数目标设为 {n} 字，点「全空间统计」看进度").into(),
                    );
                }
            }
            _ => ui.set_status("目标要填非负整数，如 1000".into()),
        }
    });

    on!(on_insert_snippet, |ui, app, kind| {
        if app.large || app.current_id.is_none() {
            ui.set_status("先打开一篇可编辑文档再插入".into());
            return;
        }
        let owned;
        let snippet = match kind {
            0 => "| 列1 | 列2 | 列3 |\n| --- | --- | --- |\n|  |  |  |\n|  |  |  |\n",
            1 => "```\n\n```\n",
            3 => {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                owned = format!("{} \n", &fmt_ts_ms(ms)[..16]);
                &owned
            }
            _ => "- [] 待办事项\n",
        };
        let mut text = ui.get_document().to_string();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(snippet);
        ui.set_document(text.into());
        app.dirty = true;
        ui.set_status("已插入到文末（3 秒后自动保存）".into());
    });

    on!(on_toggle_preview, |ui, app| {
        ui.set_has_preview_image(false);
        app.preview_mode = !app.preview_mode;
        if app.preview_mode {
            if app.dirty && !app.large {
                save_current(&ui, &mut app, true);
            }
            let text = if app.large {
                app.large_text.to_string()
            } else {
                ui.get_document().to_string()
            };
            // 双链转普通文本，避免预览解析报错
            let cleaned = text.replace("[[", "").replace("]]", "");
            match slint::StyledText::from_markdown(&cleaned) {
                Ok(st) => ui.set_preview_text(st),
                Err(_) => ui.set_preview_text(slint::StyledText::from_plain_text(&text)),
            }
        }
        ui.set_preview_mode(app.preview_mode);
    });

    on!(on_diff_previous, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档".into());
            return;
        };
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.diff_with_previous(id) {
            Ok(Some(diff)) => {
                ui.set_preview_text(slint::StyledText::from_plain_text(&diff));
                app.preview_mode = true;
                ui.set_preview_mode(true);
                ui.set_status("与上一版差异（+ 新增 / - 删除），点「返回编辑」退出".into());
            }
            Ok(None) => ui.set_status("还没有上一版可对比".into()),
            Err(e) => ui.set_status(format!("对比失败：{e}").into()),
        }
    });

    on!(on_show_help, |ui, app| {
        let help = "# EIRVAN 快捷键与常用操作\n\n- Ctrl+N 新建文档\n- Ctrl+S 保存（平时 3 秒自动保存）\n- Ctrl+D 复制当前文档\n- Ctrl+G 关系图谱\n- Ctrl+T 今日笔记\n- Ctrl+E 导出当前文档 HTML / Ctrl+Shift+E 导出全部\n- Ctrl+L 切换深色/亮色主题\n- Ctrl+F 文档内查找\n- Ctrl+P 预览/编辑切换\n- Ctrl+B 选中文字加粗 / Ctrl+I 斜体 / Ctrl+K 双链\n- Ctrl+J 专注模式 / Ctrl+, 设置 / Esc 返回编辑\n- Ctrl+O 跳到搜索框\n- Ctrl+[ 后退 / Ctrl+] 前进（文档浏览历史）\n- Ctrl+= 放大字号 / Ctrl+- 缩小 / Ctrl+0 恢复默认\n- Ctrl+. 下一处命中 / Ctrl+/ 上一处命中\n- Ctrl+; 跳到指定行\n- Ctrl+M 在文末插入当前时间 / Ctrl+U 插入待办\n- Ctrl+H 收藏/取消收藏当前文档 / Ctrl+R 随机一篇\n- Ctrl+W 待办汇总开关 / Ctrl+? 帮助\n- Ctrl+Y 未解析清单开关 / Ctrl+Q 对比上一版\n- Ctrl+Shift+P 命令面板（搜功能名执行，插件命令在 WASM 沙箱真执行）\n- Ctrl+Tab 切到最近打开的上一篇文档（再按切回来）\n\n## 常用操作\n\n- 双链：正文写 [[文档名]]，右侧栏看链接与反向链接\n- 标签：正文写 #标签，左侧栏点标签筛选\n- 待办：正文写 - [] 事项，顶栏「待办汇总」统一勾选\n- 历史版本：右侧栏点版本恢复；里程碑给版本打星\n- 备份：左侧栏粘贴目标目录回车\n- 大文档：超过 8000 行自动行虚拟化，点一行在底部改\n- 右键菜单：文档/标签/资源/模板/大纲/链接/历史版本/回收站/待办/未解析/查找命中都有\n- 选区字数：选中文字状态栏实时显示已选字数\n- 粘贴图片：Ctrl+V 粘贴图片自动存入 Assets 并插入文末（文字粘贴不受影响）\n- 拖拽导入：把 .md/图片等文件拖进窗口，文档建档、其余进 Assets\n- 表格对齐：顶栏「表格对齐」把本文 Markdown 表格列宽对齐\n- 列表续行：列表/引用行尾回车自动续下一项（数字递增、待办续空框）\n- Ctrl+1/2/3 当前行设为一/二/三级标题，再按一次取消\n- 复制路径：顶栏第二行或 Ctrl+Shift+C，当前文档完整路径进剪贴板\n- 顶栏双层（手册4.3.4/7.10）：第一层点分类（编辑/导出/统计/系统/视图），第二层只显示该类操作；左栏/右栏按钮可隐藏侧栏；左侧栏「更多工具」展开低频输入框；打开的文档在顶栏下成标签栏，点标签切换、× 关闭；视图分类「底部面板」看输出汇总，状态栏只显示当前上下文；侧栏边缘可拖拽调宽，尺寸自动记忆；标签右键可固定（★靠前、不能误关）/关闭其他/关闭右侧，未保存标签带 ●；视图分类「密度」切舒适/平衡/紧凑；工具栏「更多」是溢出菜单（全部命令可搜索）；Ctrl+Shift+T 恢复最近关闭的标签\n- 公告：顶栏「公告」看本地公告，未读在前，看完自动标记已读；启动时状态栏提醒未读条数，「生成示例公告」一键生成示例；顶栏「检查更新」看本地更新清单，「关于」看版本与数据目录，「代码块清单」列本文代码块，「代码统计」按语言汇总，「便携包清单」生成文件清单与哈希\n- 代码块执行：默认关闭（安全止血，宿主子进程无隔离）；确认只运行自己信任的代码后，在「设置」里开启「代码块执行」，顶栏「运行代码块」才运行本文 Python/JS 块；检查更新只认验签通过的清单，未签名不提示\n- 旧 Flowriter 预检：左侧栏「更多工具」里粘贴旧工作空间目录回车，只读扫描生成导入清单与预检报告（无损/需转换/暂不支持但保全三档、断链、暂不支持清单），不修改源目录；确认无误后在「旧 Flowriter 导入」框粘贴同一目录回车导入：无损项进 Documents（保留 Bundle 结构），需转换/暂不支持项原样归档登记，同名冲突先备份，重复导入幂等，需转换项随后转换落位：.inkwell 便条/参考资料（含 FWENC1 加密旁档，密钥 sidecar.key）转入可查看的便条/参考（「更多工具」查看旧便条与参考资料），history 快照映射到时光机可列出/恢复，设置逐键映射（无落点登记保全），转换失败显式报告且原归档保留；导入报告在预览面板与 .eirvan/legacy-import-reports；撤销导入在「更多工具」撤销框回车（留空撤销最近一次，含转换回滚）\n- 插件：放进工作空间 Plugins/ 文件夹，顶栏「插件列表」看验证结果，「生成示例插件」一键生成示例，「插件命令」看已注册命令，「插件权限」看权限清单，左侧栏输入插件ID回车切换启用/禁用，卸载框输入ID移入回收站\n\n命令注册表：工具栏与命令面板统一按命令 ID 分发，面板可按名称/拼音/关键词搜索；Flowriter 未迁移命令在面板中标「未迁移」，点击会明确提示；代码执行等守卫命令在注册表层拒绝。详细说明见仓库 docs/USAGE.md。点「返回编辑」退出帮助。";
        match slint::StyledText::from_markdown(help) {
            Ok(st) => ui.set_preview_text(st),
            Err(_) => ui.set_preview_text(slint::StyledText::from_plain_text(help)),
        }
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_replace_in_doc, |ui, app, from, to| {
        let from = from.to_string();
        let to = to.to_string();
        if from.is_empty() || app.large || app.current_id.is_none() {
            ui.set_status("先在查找框填要找的词（大文档模式不支持本篇替换）".into());
            return;
        }
        let text = ui.get_document().to_string();
        let n = text.matches(&from).count();
        if n == 0 {
            ui.set_status(format!("本篇没有「{from}」").into());
            return;
        }
        ui.set_document(text.replace(&from, &to).into());
        app.dirty = true;
        save_current(&ui, &mut app, true);
        ui.set_status(format!("本篇已替换 {n} 处（旧版在时光机）").into());
    });

    on!(on_restore_all_trash, |ui, app| {
        match app.ws.restore_all_trashed() {
            Ok(n) => {
                refresh_docs(&ui, &mut app);
                refresh_history_trash(&ui, &mut app);
                ui.set_status(format!("回收站已全部恢复 {n} 篇").into());
            }
            Err(e) => ui.set_status(format!("恢复失败：{e}").into()),
        }
    });

    on!(on_show_doctor, |ui, app| {
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        let text = format!("# 健康检查\n\n{}", app.ws.doctor_report());
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });
    on!(on_new_weekly, |ui, app| {
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.create_weekly_review() {
            Ok(id) => {
                app.preview_mode = false;
                ui.set_preview_mode(false);
                jump_to(&ui, &mut app, id);
                ui.set_status("已生成本周周记".into());
            }
            Err(e) => ui.set_status(format!("周记生成失败：{e}").into()),
        }
    });
    on!(on_show_orphans, |ui, app| {
        let orphans = app.ws.orphan_documents();
        let text = if orphans.is_empty() {
            "# 孤立文档\n\n没有孤立文档，全部文档都有链接。".to_owned()
        } else {
            format!(
                "# 孤立文档（{} 篇）\n\n{}",
                orphans.len(),
                orphans
                    .iter()
                    .map(|n| format!("- {n}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_export_favorites, |ui, app| {
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.export_favorites_html() {
            Ok((n, dir)) => ui.set_status(format!("已导出收藏 {n} 篇到 {}", dir.display()).into()),
            Err(e) => ui.set_status(format!("导出收藏失败：{e}").into()),
        }
    });
    on!(on_show_favorites, |ui, app| {
        let names: Vec<String> = app
            .ws
            .list_documents()
            .iter()
            .filter(|d| app.favorites.contains(&d.object_id))
            .map(|d| format!("- ★ {}", d.display_name))
            .collect();
        let text = if names.is_empty() {
            "# 收藏列表\n\n还没有收藏。打开文档点顶栏星标收藏。".to_owned()
        } else {
            format!("# 收藏列表（{} 篇）\n\n{}", names.len(), names.join("\n"))
        };
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });
    on!(on_show_search_history, |ui, app| {
        let file = app.ws.root().join(".eirvan/settings/search-history.txt");
        let hist = std::fs::read_to_string(&file).unwrap_or_default();
        let text = if hist.trim().is_empty() {
            "# 搜索历史\n\n还没有搜索记录。".to_owned()
        } else {
            format!(
                "# 搜索历史（最近在前）\n\n{}",
                hist.lines()
                    .map(|h| format!("- {h}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_export_txt, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再导出".into());
            return;
        };
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.export_txt(id) {
            Ok(path) => ui.set_status(format!("已导出纯文本：{}", path.display()).into()),
            Err(e) => ui.set_status(format!("导出失败：{e}").into()),
        }
    });
    on!(on_export_tasks, |ui, app| {
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.export_open_tasks() {
            Ok((n, path)) => {
                ui.set_status(format!("已导出未完成待办 {n} 项到 {}", path.display()).into())
            }
            Err(e) => ui.set_status(format!("导出待办失败：{e}").into()),
        }
    });
    on!(on_show_week, |ui, app| {
        let text = format!(
            "# 本周汇总\n\n- 今日净增 {} 字\n- 最近 7 天净增 {} 字\n- 最近 30 天净增 {} 字\n- 连续写作 {} 天\n",
            app.ws.written_today_chars(),
            app.ws.written_since_days(6),
            app.ws.written_since_days(29),
            app.ws.writing_streak_days()
        );
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_split_current, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再拆分".into());
            return;
        };
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.split_by_headings(id) {
            Ok(parts) => {
                refresh_docs(&ui, &mut app);
                ui.set_status(format!("已按二级标题拆出 {} 篇（原文档保留）", parts.len()).into());
            }
            Err(e) => ui.set_status(format!("拆分失败：{e}").into()),
        }
    });
    on!(on_merge_with, |ui, app, title| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档再合并".into());
            return;
        };
        let title = title.trim().to_owned();
        let other = app
            .ws
            .list_documents()
            .iter()
            .find(|d| d.display_name == title)
            .map(|d| d.object_id);
        let Some(other) = other else {
            ui.set_status(format!("找不到文档「{title}」").into());
            return;
        };
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match app.ws.merge_documents(id, other) {
            Ok(new_id) => {
                jump_to(&ui, &mut app, new_id);
                ui.set_status("已合并为新文档（原两篇保留）".into());
            }
            Err(e) => ui.set_status(format!("合并失败：{e}").into()),
        }
    });

    on!(on_portable_manifest, |ui, app| {
        match app.ws.portable_manifest() {
            Ok((path, count)) => ui.set_status(
                format!("便携包清单已生成（{count} 个文件）：{}", path.display()).into(),
            ),
            Err(e) => ui.set_status(format!("生成失败：{e}").into()),
        }
    });

    on!(on_show_code_stats, |ui, app| {
        let stats = app.ws.code_stats();
        let mut text = String::from("# 全空间代码块统计\n\n");
        if stats.is_empty() {
            text.push_str("全空间没有代码块。");
        }
        for (lang, blocks, lines) in stats {
            text.push_str(&format!("- {lang}：{blocks} 块，共 {lines} 行\n"));
        }
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_show_code_blocks, |ui, app| {
        let Some(id) = app.current_id else {
            ui.set_status("先打开一篇文档".into());
            return;
        };
        let blocks = app.ws.code_blocks(id).unwrap_or_default();
        let mut text = String::from("# 代码块清单（只识别，不执行）\n\n");
        if blocks.is_empty() {
            text.push_str("这篇文档没有代码块。用 ```语言 包裹代码即可被识别。");
        }
        for (lang, start, lines, first) in blocks {
            text.push_str(&format!(
                "- [{}] 第{start}行起 {lines} 行：{first}\n",
                if lang.is_empty() {
                    "无语言".into()
                } else {
                    lang
                }
            ));
        }
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_show_about, |ui, app| {
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&app.ws.about_report()));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_check_update, |ui, app| {
        let u = app.ws.check_update();
        let text = if !u.error.is_empty() {
            format!("# 检查更新\n\n当前版本 {}\n\n{}", u.current, u.error)
        } else if u.has_update {
            format!(
                "# 检查更新\n\n当前版本 {}，有新版本 {}{}\n\n{}\n\n下载：{}\n\n（只提示，不自动下载安装）",
                u.current,
                u.latest,
                if u.signed == Some(true) {
                    "（签名已验证）"
                } else {
                    ""
                },
                u.notes,
                u.download_url
            )
        } else {
            format!(
                "# 检查更新\n\n当前版本 {}，已是最新版本（清单版本 {}）。",
                u.current, u.latest
            )
        };
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_announcement_sample, |ui, app| {
        match app.ws.create_sample_announcement() {
            Ok(path) => ui
                .set_status(format!("示例公告已生成：{}（点「公告」查看）", path.display()).into()),
            Err(e) => ui.set_status(format!("{e}").into()),
        }
    });

    on!(on_show_announcements, |ui, app| {
        let anns = app.ws.list_announcements();
        let text = if anns.is_empty() {
            "# 公告\n\n没有公告。把公告 JSON 放进工作空间 Announcements/ 文件夹。".to_owned()
        } else {
            let lines: Vec<String> = anns
                .iter()
                .map(|a| {
                    let sig = match a.signed {
                        Some(true) => " · 签名已验证",
                        Some(false) => " · 签名未验证",
                        None => "",
                    };
                    let mut t = format!(
                        "## [{}] {}\n\n{} · {} rev{}{sig}",
                        a.severity, a.title, a.category, a.id, a.revision
                    );
                    if !a.summary.is_empty() {
                        t.push_str(&format!("\n\n{}", a.summary));
                    }
                    if !a.body.is_empty() {
                        t.push_str(&format!("\n\n{}", a.body));
                    }
                    t
                })
                .collect();
            format!("# 公告\n\n{}", lines.join("\n\n---\n\n"))
        };
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
        let _ = app.ws.mark_announcements_read();
    });

    on!(on_show_plugin_catalog, |ui, app| {
        let cat = app.ws.plugin_catalog();
        let mut lines = vec!["# 插件市场".to_string(), String::new()];
        if cat.is_empty() {
            lines.push("暂无市场清单（Plugins/catalog.json）。".to_string());
        }
        for (id, name, version, desc, installed) in cat {
            lines.push(format!(
                "- {name} {version}（{id}）{} {desc}",
                if installed { "[已安装]" } else { "" }
            ));
        }
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&lines.join("\n")));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });
    on!(on_show_plugin_permissions, |ui, app| {
        let perms = app.ws.plugin_permissions();
        let text = if perms.is_empty() {
            "# 插件权限\n\n没有已启用插件声明权限。".to_owned()
        } else {
            format!(
                "# 插件权限\n\n{}",
                perms
                    .iter()
                    .map(|(perm, pid, pname)| format!("- {perm} ← {pname}（{pid}）"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_show_plugin_commands, |ui, app| {
        let cmds = app.ws.plugin_commands();
        let text = if cmds.is_empty() {
            "# 插件命令\n\n没有已注册的插件命令（需要已启用且验证通过的插件）。".to_owned()
        } else {
            format!(
                "# 插件命令\n\n{}",
                cmds.iter()
                    .map(|(c, pid, pname)| format!("- {c} ← {pname}（{pid}）"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_plugin_sample, |ui, app| {
        match app.ws.create_sample_plugin() {
            Ok(dir) => ui.set_status(
                format!("示例插件已生成：{}（点「插件列表」验证）", dir.display()).into(),
            ),
            Err(e) => ui.set_status(format!("{e}").into()),
        }
    });

    on!(on_plugin_uninstall, |ui, app, id| {
        let id = id.trim().to_owned();
        match app.ws.uninstall_plugin(&id) {
            Ok(dest) => ui.set_status(
                format!("插件 {id} 已卸载，移入 {}（可手动找回）", dest.display()).into(),
            ),
            Err(e) => ui.set_status(format!("{e}").into()),
        }
    });

    on!(on_plugin_toggle, |ui, app, id| {
        let id = id.trim().to_owned();
        match app.ws.list_plugins().into_iter().find(|p| p.id == id) {
            Some(p) if p.valid => match app.ws.set_plugin_enabled(&id, !p.enabled) {
                Ok(now) => ui.set_status(
                    format!("插件 {id} 已{}", if now { "启用" } else { "禁用" }).into(),
                ),
                Err(e) => ui.set_status(format!("切换失败：{e}").into()),
            },
            Some(_) => ui.set_status(format!("插件 {id} 未通过验证，不能启用").into()),
            None => ui.set_status(format!("找不到插件 {id}（先点「插件列表」看 ID）").into()),
        }
    });

    on!(on_show_plugins, |ui, app| {
        let list = app.ws.list_plugins();
        let text = if list.is_empty() {
            "# 插件列表\n\n还没有插件。把插件文件夹放进工作空间的 Plugins/ 目录（内含 eirvan.plugin.json），再点「插件列表」。".to_owned()
        } else {
            let lines: Vec<String> = list
                .iter()
                .map(|p| {
                    if p.valid {
                        format!(
                            "- {}（{}）v{} 作者 {} · 权限 [{}] · 命令 [{}]",
                            p.name,
                            p.id,
                            p.version,
                            p.author,
                            p.permissions.join(", "),
                            p.commands.join(", ")
                        )
                    } else {
                        format!("- {}（文件夹 {}）未通过验证：{}", p.name, p.folder, p.error)
                    }
                })
                .collect();
            format!("# 插件列表\n\n{}", lines.join("\n"))
        };
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_show_hot, |ui, app| {
        let hot = app.ws.hot_documents(20);
        let text = if hot.is_empty() {
            "# 链接最热榜\n\n还没有已解析的双链。".to_owned()
        } else {
            format!(
                "# 链接最热榜\n\n{}",
                hot.iter()
                    .map(|(n, c)| format!("- {n}（入链 {c}）"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_show_health_detail, |ui, app| {
        let dups = app.ws.duplicate_documents();
        let broken = app.ws.broken_asset_refs();
        let empty = app.ws.empty_documents();
        let mut text = String::from("# 健康明细\n\n## 重复文档\n");
        if dups.is_empty() {
            text.push_str("- 无\n");
        }
        for g in &dups {
            text.push_str(&format!("- {}\n", g.join(" = ")));
        }
        text.push_str("\n## 失效引用\n");
        if broken.is_empty() {
            text.push_str("- 无\n");
        }
        for (doc, target) in &broken {
            text.push_str(&format!("- {doc} -> {target}\n"));
        }
        text.push_str("\n## 空文档\n");
        if empty.is_empty() {
            text.push_str("- 无\n");
        }
        for name in &empty {
            text.push_str(&format!("- {name}\n"));
        }
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_clean_empty_docs, |ui, app| {
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        let n = app.ws.empty_documents().len();
        if n == 0 {
            app.pending_clean_empty = false;
            ui.set_status("没有空文档".into());
            return;
        }
        if !app.pending_clean_empty {
            app.pending_clean_empty = true;
            ui.set_status(
                format!("将把 {n} 篇空文档移入回收站，再点一次「清理空文档」确认").into(),
            );
            return;
        }
        app.pending_clean_empty = false;
        match app.ws.trash_empty_documents() {
            Ok(m) => {
                refresh_docs(&ui, &mut app);
                refresh_history_trash(&ui, &mut app);
                ui.set_status(format!("已把 {m} 篇空文档移入回收站").into());
            }
            Err(e) => ui.set_status(format!("清理失败：{e}").into()),
        }
    });

    on!(on_show_tag_stats, |ui, app| {
        let mut tags = app.ws.all_tags();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let text = if tags.is_empty() {
            "# 标签统计\n\n还没有标签。".to_owned()
        } else {
            format!(
                "# 标签统计\n\n{}",
                tags.iter()
                    .map(|(t, n)| format!("- #{t}（{n} 篇）"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });
    on!(on_show_month, |ui, app| {
        let text = format!(
            "# 月度汇总\n\n- 最近 30 天净增 {} 字\n- 连续写作 {} 天\n",
            app.ws.written_since_days(29),
            app.ws.writing_streak_days()
        );
        ui.set_preview_text(slint::StyledText::from_plain_text(&text));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });
    on!(on_verify_backup, |ui, _app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        match eirvan_workspace::verify_backup(std::path::Path::new(&path)) {
            Ok(r) if r.valid => {
                ui.set_status(format!("备份校验通过：{} 个文件完好", r.files_checked).into())
            }
            Ok(r) => ui.set_status(
                format!(
                    "备份有问题（{} 处）：{}",
                    r.issues.len(),
                    r.issues.join("；")
                )
                .into(),
            ),
            Err(e) => ui.set_status(format!("校验失败：{e}").into()),
        }
    });

    on!(on_scan_legacy_workspace, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        match eirvan_workspace::scan_legacy_workspace(std::path::Path::new(&path)) {
            Ok(report) => {
                ui.set_status(
                    format!(
                        "旧工作空间预检完成：{} 个文件（无损 {} / 需转换 {} / 暂不支持但保全 {}），断链 {} 处",
                        report.items.len(),
                        report.count_by_tier(eirvan_workspace::LegacyTier::Lossless),
                        report.count_by_tier(eirvan_workspace::LegacyTier::Convert),
                        report.count_by_tier(
                            eirvan_workspace::LegacyTier::PreserveUnsupported
                        ),
                        report.broken_links.len()
                    )
                    .into(),
                );
                ui.set_has_preview_image(false);
                ui.set_preview_text(slint::StyledText::from_plain_text(&report.render()));
                app.preview_mode = true;
                ui.set_preview_mode(true);
            }
            Err(e) => ui.set_status(format!("旧工作空间预检失败：{e}").into()),
        }
    });

    on!(on_import_legacy_workspace, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        let scan = match eirvan_workspace::scan_legacy_workspace(std::path::Path::new(&path)) {
            Ok(s) => s,
            Err(e) => {
                ui.set_status(format!("旧工作空间导入失败（预检）：{e}").into());
                return;
            }
        };
        match app.ws.import_legacy(&scan) {
            Ok(report) => {
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                refresh_assets(&ui, &mut app);
                ui.set_status(
                    format!(
                        "旧工作空间导入完成：导入 {} / 跳过 {} / 归档保全 {} / 转换落位 {} / 转换失败 {} / 冲突备份 {}",
                        report.count(eirvan_workspace::LegacyImportAction::Imported),
                        report.count(eirvan_workspace::LegacyImportAction::SkippedIdentical),
                        report.count(eirvan_workspace::LegacyImportAction::Archived),
                        report.count(eirvan_workspace::LegacyImportAction::Converted),
                        report.count(eirvan_workspace::LegacyImportAction::ConversionFailed),
                        report.backed_up()
                    )
                    .into(),
                );
                ui.set_has_preview_image(false);
                ui.set_preview_text(slint::StyledText::from_plain_text(&report.render()));
                app.preview_mode = true;
                ui.set_preview_mode(true);
            }
            Err(e) => ui.set_status(format!("旧工作空间导入失败：{e}").into()),
        }
    });

    on!(on_undo_legacy_import, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        let report = if path.is_empty() {
            None
        } else {
            Some(std::path::Path::new(&path))
        };
        match app.ws.undo_legacy_import(report) {
            Ok((undone, kept)) => {
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                refresh_assets(&ui, &mut app);
                ui.set_status(
                    format!("已撤销旧导入 {undone} 项；{kept} 项因导入后被修改而保留").into(),
                );
            }
            Err(e) => ui.set_status(format!("撤销旧导入失败：{e}").into()),
        }
    });

    on!(on_show_legacy_notes, |ui, app| {
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(
            &app.ws.legacy_notes_report(),
        ));
        app.preview_mode = true;
        ui.set_preview_mode(true);
        ui.set_status(
            format!(
                "旧便条 {} 条 · 参考资料 {} 条",
                app.ws.legacy_notes().len(),
                app.ws.legacy_refs().len()
            )
            .into(),
        );
    });

    on!(on_copy_template_name, |ui, app, i| {
        let Some(name) = app.template_names.get(i as usize).cloned() else {
            return;
        };
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(name.clone());
            ui.set_status(format!("已复制模板名：{name}").into());
        }
    });
    on!(on_copy_heading_link, |ui, app, i| {
        let (Some(text), Some(id)) = (app.heading_texts.get(i as usize).cloned(), app.current_id)
        else {
            return;
        };
        let title = app
            .ws
            .list_documents()
            .into_iter()
            .find(|d| d.object_id == id)
            .map(|d| d.display_name.clone())
            .unwrap_or_default();
        let link = format!("[[{title}#{text}]]");
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(link.clone());
            ui.set_status(format!("已复制 {link}").into());
        }
    });
    on!(on_copy_asset_path, |ui, app, i| {
        let Some(rel) = app.asset_paths.get(i as usize).cloned() else {
            return;
        };
        let path = app.ws.root().join(rel).display().to_string();
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(c) = app.clipboard.as_mut() {
            let _ = c.set_text(path.clone());
            ui.set_status(format!("已复制路径：{path}").into());
        }
    });
    on!(on_preview_asset, |ui, app, i| {
        let Some(rel) = app.asset_paths.get(i as usize).cloned() else {
            return;
        };
        let lower = rel.to_lowercase();
        if !(lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".gif")
            || lower.ends_with(".webp")
            || lower.ends_with(".bmp"))
        {
            ui.set_status("这个资源不是图片，不能预览".into());
            return;
        }
        let path = app.ws.root().join(&rel);
        match slint::Image::load_from_path(&path) {
            Ok(img) => {
                ui.set_preview_image(img);
                ui.set_has_preview_image(true);
                ui.set_preview_text(slint::StyledText::from_plain_text(&rel));
                app.preview_mode = true;
                ui.set_preview_mode(true);
                ui.set_status(format!("预览图片 {rel}").into());
            }
            Err(e) => ui.set_status(format!("图片加载失败：{e}").into()),
        }
    });

    on!(on_switch_workspace, |ui, app, path| {
        let path = path.trim().trim_matches('"').to_owned();
        if path.is_empty() {
            return;
        }
        if app.dirty && !app.large {
            save_current(&ui, &mut app, true);
        }
        match Workspace::create(std::path::Path::new(&path), "我的工作空间") {
            Ok(ws) => {
                app.ws = ws;
                app.current_id = None;
                app.filter = Filter::All;
                app.dirty = false;
                app.large = false;
                app.preview_mode = false;
                app.graph_mode = false;
                app.tasks_mode = false;
                app.unresolved_mode = false;
                let settings = app.ws.root().join(".eirvan/settings");
                app.code_execution = app.ws.code_execution_enabled();
                ui.set_code_execution_enabled(app.code_execution);
                app.daily_goal = std::fs::read_to_string(settings.join("goal.txt"))
                    .ok()
                    .and_then(|t| t.trim().parse().ok())
                    .unwrap_or(0);
                app.favorites = std::fs::read_to_string(settings.join("favorites.txt"))
                    .map(|t| {
                        t.lines()
                            .filter_map(|l| l.trim().parse::<ObjectId>().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                app.recent = std::fs::read_to_string(settings.join("recent.txt"))
                    .map(|t| {
                        t.lines()
                            .filter_map(|l| l.trim().parse::<ObjectId>().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                ui.set_preview_mode(false);
                ui.set_graph_mode(false);
                ui.set_tasks_mode(false);
                ui.set_unresolved_mode(false);
                ui.set_has_preview_image(false);
                refresh_docs(&ui, &mut app);
                refresh_tags(&ui, &mut app);
                refresh_assets(&ui, &mut app);
                refresh_templates(&ui, &mut app);
                if !app.doc_ids.is_empty() {
                    open_doc(&ui, &mut app, 0);
                }
                ui.set_status(format!("已切换工作空间：{path}").into());
            }
            Err(e) => ui.set_status(format!("切换失败：{e}").into()),
        }
    });

    on!(on_graph_zoom, |ui, app, dir| {
        if dir == 0 {
            app.graph_scale = 1.0;
            app.graph_off = (0.0, 0.0);
        } else if dir > 0 {
            app.graph_scale = (app.graph_scale * 1.2).min(4.0);
        } else {
            app.graph_scale = (app.graph_scale / 1.2).max(0.3);
        }
        apply_graph(&ui, &app);
    });
    on!(on_graph_pan, |ui, app, dx, dy| {
        app.graph_off.0 += dx;
        app.graph_off.1 += dy;
        apply_graph(&ui, &app);
    });

    on!(on_toggle_settings, |ui, app| {
        app.settings_mode = !app.settings_mode;
        if app.settings_mode {
            let backup = match app.ws.days_since_backup() {
                None => "从未备份".to_owned(),
                Some(0) => "今天已备份".to_owned(),
                Some(d) => format!("{d} 天前备份"),
            };
            ui.set_settings_info(
                format!(
                    "工作空间：{}\n每日目标：{} 字 · {}",
                    app.ws.root().display(),
                    app.daily_goal,
                    backup
                )
                .into(),
            );
        }
        ui.set_settings_mode(app.settings_mode);
    });

    on!(on_toggle_wrap, |ui, app| {
        app.wrap_mode = !app.wrap_mode;
        ui.set_wrap_mode(app.wrap_mode);
        let dir = app.ws.root().join(".eirvan/settings");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join("wrap.txt"),
            if app.wrap_mode { "on" } else { "off" },
        );
        ui.set_status(
            if app.wrap_mode {
                "自动换行已开启（长行折行，行号可能错位）"
            } else {
                "自动换行已关闭（行号对齐，长行横向滚动）"
            }
            .into(),
        );
    });

    on!(on_toggle_code_execution, |ui, app| {
        let next = !app.ws.code_execution_enabled();
        match app.ws.set_code_execution_enabled(next) {
            Ok(on) => {
                app.code_execution = on;
                ui.set_code_execution_enabled(on);
                ui.set_status(
                    if on {
                        "代码块执行已开启：Python/JS 将以宿主权限运行，只运行你信任的代码"
                    } else {
                        "代码块执行已关闭（默认安全状态）"
                    }
                    .into(),
                );
            }
            Err(e) => ui.set_status(format!("保存代码执行开关失败：{e}").into()),
        }
    });

    on!(on_count_selection, |ui, app| {
        match probe_selection(&ui, &mut app) {
            Some(selected) => {
                let total = selected.chars().count();
                let non_space = selected.chars().filter(|c| !c.is_whitespace()).count();
                let lines = selected.lines().count();
                ui.set_status(
                    format!("选区：{non_space} 字（共 {total} 字符 · {lines} 行）").into(),
                );
            }
            None => ui.set_status("先在编辑器里选中一段文字，再点「选区字数」".into()),
        }
    });
    on!(on_selection_probe, |ui, app| {
        let now = std::time::Instant::now();
        let due = app
            .last_probe
            .map(|t| now.duration_since(t).as_millis() >= 120)
            .unwrap_or(true);
        if !due {
            app.pending_probe = true;
            return;
        }
        app.last_probe = Some(now);
        app.pending_probe = false;
        update_selection_label(&ui, &mut app);
    });

    on!(on_format_selection, |ui, app, kind| {
        let Some(selected) = probe_selection(&ui, &mut app) else {
            ui.set_status("先选中文字，再按 Ctrl+B/I/K 格式化".into());
            return;
        };
        let wrapped = match kind {
            0 => format!("**{selected}**"),
            1 => format!("*{selected}*"),
            _ => format!("[[{selected}]]"),
        };
        if app.clipboard.is_none() {
            app.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(clipboard) = app.clipboard.as_mut() {
            let old = clipboard.get_text().ok();
            let _ = clipboard.set_text(wrapped);
            ui.set_paste_counter(ui.get_paste_counter() + 1);
            if let Some(old) = old {
                let _ = clipboard.set_text(old);
            }
        }
    });

    // Ctrl+V：剪贴板是图片时存入 Assets 并在文末插入引用，返回 true 拦截；
    // 不是图片返回 false，放行编辑器正常粘贴文字。
    ui.on_paste_image({
        let weak = ui.as_weak();
        let app = app.clone();
        move || {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            let mut app = app.borrow_mut();
            if app.large || app.current_id.is_none() || app.preview_mode {
                return false;
            }
            if app.clipboard.is_none() {
                app.clipboard = arboard::Clipboard::new().ok();
            }
            let Some(cb) = app.clipboard.as_mut() else {
                return false;
            };
            let Ok(img) = cb.get_image() else {
                return false;
            };
            // RGBA 编码为 PNG
            let mut png_bytes: Vec<u8> = Vec::new();
            {
                let mut encoder =
                    png::Encoder::new(&mut png_bytes, img.width as u32, img.height as u32);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                let Ok(mut writer) = encoder.write_header() else {
                    return false;
                };
                if writer.write_image_data(&img.bytes).is_err() {
                    return false;
                }
            }
            let name = format!("paste-{}.png", eirvan_workspace::today_beijing());
            match app.ws.import_asset_bytes(&name, &png_bytes) {
                Ok(imported) => {
                    let reference = format!(
                        "![{}]({})",
                        imported
                            .relative_path
                            .rsplit('/')
                            .next()
                            .unwrap_or("image.png"),
                        imported.relative_path
                    );
                    let mut text = ui.get_document().to_string();
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&reference);
                    text.push('\n');
                    ui.set_document(text.into());
                    app.dirty = true;
                    refresh_assets(&ui, &mut app);
                    ui.set_status(
                        format!("图片已存入 {} 并插入文末", imported.relative_path).into(),
                    );
                    true
                }
                Err(e) => {
                    ui.set_status(format!("图片导入失败：{e}").into());
                    true
                }
            }
        }
    });

    // 拖拽文件导入：.md/.markdown 建文档，其余文件进 Assets
    ui.on_files_dropped({
        let weak = ui.as_weak();
        let app = app.clone();
        move |data: slint::DataTransfer| {
            let Some(ui) = weak.upgrade() else { return };
            let mut app = app.borrow_mut();
            let paths: Vec<std::path::PathBuf> = match data.file_paths() {
                Ok(iter) => iter.map(|p| p.to_path_buf()).collect(),
                Err(_) => return,
            };
            if paths.is_empty() {
                return;
            }
            let mut docs = 0usize;
            let mut assets = 0usize;
            let mut failed = 0usize;
            for path in &paths {
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if ext == "md" || ext == "markdown" {
                    let title = path
                        .file_stem()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "导入文档".into());
                    match std::fs::read_to_string(path) {
                        Ok(content) => {
                            if app.ws.create_document(&title, &content).is_ok() {
                                docs += 1;
                            } else {
                                failed += 1;
                            }
                        }
                        Err(_) => failed += 1,
                    }
                } else if app.ws.import_asset(path).is_ok() {
                    assets += 1;
                } else {
                    failed += 1;
                }
            }
            refresh_docs(&ui, &mut app);
            refresh_tags(&ui, &mut app);
            refresh_assets(&ui, &mut app);
            ui.set_status(
                format!("拖拽导入：文档 {docs} 篇，资源 {assets} 个，失败 {failed} 个").into(),
            );
        }
    });

    on!(on_portable_zip, |ui, app| {
        match app.ws.portable_zip() {
            Ok((path, n)) => {
                ui.set_status(format!("便携包已打包 {n} 个文件：{}", path.display()).into())
            }
            Err(e) => ui.set_status(format!("打包失败：{e}").into()),
        }
    });

    on!(on_run_code, |ui, app| {
        if !app.ws.code_execution_enabled() {
            ui.set_status("代码执行已关闭（默认）：请先在「设置」里开启「代码块执行」".into());
            ui.set_has_preview_image(false);
            ui.set_preview_text(slint::StyledText::from_plain_text(
                "# 运行代码块\n\n代码执行默认关闭。当前执行是宿主子进程、无操作系统级隔离，开启后文档里的 Python/JS 会以你的用户权限运行。\n\n确认只运行自己信任的代码后，到「设置」里开启「代码块执行」再试。",
            ));
            app.preview_mode = true;
            ui.set_preview_mode(true);
            return;
        }
        if app.current_id.is_none() {
            ui.set_status("先打开一篇文档".into());
            return;
        }
        let text = ui.get_document().to_string();
        let blocks: Vec<_> = eirvan_workspace::code_block_bodies(&text)
            .into_iter()
            .filter(|(lang, _, _)| matches!(lang.as_str(), "python" | "py" | "js" | "javascript"))
            .collect();
        let out = if blocks.is_empty() {
            "# 运行代码块\n\n这篇文档没有可运行代码块（```python / ```js）。".to_string()
        } else {
            let mut parts = vec!["# 运行代码块".to_string()];
            for (i, (lang, start, code)) in blocks.iter().enumerate() {
                let result = app
                    .ws
                    .run_code_block(lang, code)
                    .unwrap_or_else(|e| format!("[失败] {e}"));
                parts.push(format!(
                    "## 第 {} 块（第 {start} 行）\n\n```\n{result}\n```",
                    i + 1
                ));
            }
            parts.join("\n\n")
        };
        ui.set_has_preview_image(false);
        ui.set_preview_text(slint::StyledText::from_plain_text(&out));
        app.preview_mode = true;
        ui.set_preview_mode(true);
    });

    on!(on_heading_level, |ui, app, level| {
        if app.large || app.current_id.is_none() {
            return;
        }
        let text = ui.get_document().to_string();
        let line_no = ui.get_cursor_line().max(0) as usize;
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if line_no >= lines.len() {
            return;
        }
        let cur_level = lines[line_no]
            .trim_start()
            .chars()
            .take_while(|c| *c == '#')
            .count() as i32;
        let level = if cur_level == level { 0 } else { level };
        let stripped = lines[line_no]
            .trim_start()
            .trim_start_matches('#')
            .trim_start()
            .to_string();
        lines[line_no] = if level == 0 {
            stripped
        } else {
            format!("{} {}", "#".repeat(level as usize), stripped)
        };
        let mut out = lines.join("\n");
        if text.ends_with('\n') {
            out.push('\n');
        }
        app.prev_text = out.clone();
        ui.set_document(out.into());
        app.dirty = true;
        ui.set_status(
            if level == 0 {
                "已取消标题".to_string()
            } else {
                format!("已设为 {level} 级标题")
            }
            .into(),
        );
    });

    on!(on_format_tables, |ui, app| {
        if app.large || app.current_id.is_none() {
            ui.set_status("先打开一篇可编辑文档".into());
            return;
        }
        let text = ui.get_document().to_string();
        let (formatted, tables) = eirvan_workspace::format_tables(&text);
        if tables == 0 {
            ui.set_status("这篇文档里没有 Markdown 表格".into());
        } else if formatted == text {
            ui.set_status(format!("{tables} 个表格已经对齐").into());
        } else {
            ui.set_document(formatted.into());
            app.dirty = true;
            ui.set_status(format!("已对齐 {tables} 个表格（自动保存）").into());
        }
    });

    on!(on_switch_recent, |ui, app| {
        let target = app
            .recent
            .iter()
            .find(|id| Some(**id) != app.current_id)
            .copied();
        match target {
            Some(id) => jump_to(&ui, &mut app, id),
            None => ui.set_status("还没有其他最近打开的文档".into()),
        }
    });

    on!(on_toggle_palette, |ui, app| {
        app.palette_mode = !app.palette_mode;
        ui.set_palette_mode(app.palette_mode);
        if app.palette_mode {
            refresh_palette(&ui, &mut app, "");
        }
    });
    on!(on_palette_filter, |ui, app, q| {
        refresh_palette(&ui, &mut app, q.trim());
    });
    on!(on_pick_tab, |ui, app, idx| {
        if let Some(&id) = app.tabs.get(idx as usize) {
            jump_to(&ui, &mut app, id);
        }
    });
    on!(on_close_tab, |ui, app, idx| {
        let i = idx as usize;
        if i < app.tabs.len() {
            if app.pinned.contains(&app.tabs[i]) {
                ui.set_status("固定标签不能直接关闭，先右键取消固定".into());
                return;
            }
            let closed = app.tabs.remove(i);
            app.closed_tabs.push(closed);
            if app.current_id == Some(closed) {
                if let Some(&next) = app.tabs.get(i).or_else(|| app.tabs.last()) {
                    jump_to(&ui, &mut app, next);
                }
            }
            refresh_tabs(&ui, &app);
        }
    });
    on!(on_toggle_bottom, |ui, app| {
        let show = !ui.get_show_bottom();
        ui.set_show_bottom(show);
        if show {
            let (docs, assets, chars) = app.ws.workspace_stats();
            let tasks = app.ws.all_tasks();
            let open = tasks.iter().filter(|t| !t.4).count();
            ui.set_bottom_text(
                format!(
                    "工作空间：{docs} 篇文档 · {assets} 个资源 · 共 {chars} 字\n待办：未完成 {open} / 共 {} 项\n未读公告：{} 条\n回收站：{} 篇",
                    tasks.len(),
                    app.ws.unread_announcements_count(),
                    app.ws.trash_count()
                )
                .into(),
            );
        }
    });
    on!(on_save_layout, |ui, app, left, right| {
        let _ = std::fs::write(
            app.ws.root().join(".eirvan/settings/layout.txt"),
            format!("{} {}", left as i32, right as i32),
        );
        let _ = &ui;
    });
    on!(on_tab_action, |ui, app, idx, act| {
        let i = idx as usize;
        let Some(&id) = app.tabs.get(i) else { return };
        match act {
            0 => {
                if !app.pinned.remove(&id) {
                    app.pinned.insert(id);
                    // 固定标签移到最前（手册 7.10.4）
                    app.tabs.retain(|t| *t != id);
                    let pos = app
                        .tabs
                        .iter()
                        .take_while(|t| app.pinned.contains(t))
                        .count();
                    app.tabs.insert(pos, id);
                }
            }
            1 => {
                let pinned = app.pinned.clone();
                app.tabs.retain(|t| *t == id || pinned.contains(t));
            }
            _ => {
                let keep: Vec<ObjectId> = app
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(j, t)| *j <= i || app.pinned.contains(t))
                    .map(|(_, t)| *t)
                    .collect();
                app.tabs = keep;
            }
        }
        refresh_tabs(&ui, &app);
    });
    on!(on_cycle_density, |ui, app| {
        app.density = (app.density + 1) % 3;
        apply_density(&ui, app.density);
        let _ = std::fs::write(
            app.ws.root().join(".eirvan/settings/density.txt"),
            app.density.to_string(),
        );
    });
    on!(on_reopen_tab, |ui, app| {
        // 手册 7.9.3 标签恢复：最近关闭优先
        while let Some(id) = app.closed_tabs.pop() {
            if !app.tabs.contains(&id) {
                jump_to(&ui, &mut app, id);
                ui.set_status("已恢复最近关闭的标签".into());
                return;
            }
        }
        ui.set_status("没有可恢复的关闭标签".into());
    });
    on!(on_run_command_id, |ui, app, id| {
        if let Err(e) = run_registered_command(&ui, &app, id.as_str()) {
            ui.set_status(e.into());
        }
    });
    on!(on_run_command, |ui, app, idx| {
        let Some(entry) = app.palette_ids.get(idx as usize).cloned() else {
            return;
        };
        app.palette_mode = false;
        ui.set_palette_mode(false);
        if let Some(plugin_idx) = entry.strip_prefix("plugin:") {
            let Ok(pi) = plugin_idx.parse::<usize>() else { return };
            if let Some((cmd, plugin_id, name)) = app.palette_plugin.get(pi).cloned() {
                match app.ws.plugin_wasm_path(&plugin_id) {
                    Some(path) => {
                        let perms: Vec<String> = app
                            .ws
                            .list_plugins()
                            .iter()
                            .find(|p| p.id == plugin_id)
                            .map(|p| p.permissions.clone())
                            .unwrap_or_default();
                        let can_read = perms.iter().any(|x| x == "documents.read");
                        let can_write =
                            perms.iter().any(|x| x == "documents.write") && app.current_id.is_some();
                        let doc_text = ui.get_document().to_string();
                        match eirvan_plugin_runtime::run_plugin_command(
                            &path,
                            &cmd,
                            if can_read && app.current_id.is_some() {
                                Some(&doc_text)
                            } else {
                                None
                            },
                            can_write,
                        ) {
                            Ok(r) => {
                                if !r.appended.is_empty() {
                                    let cur = ui.get_document().to_string();
                                    let sep = if cur.ends_with('\n') || cur.is_empty() {
                                        ""
                                    } else {
                                        "\n"
                                    };
                                    let new_text = format!("{cur}{sep}{}", r.appended);
                                    app.prev_text = new_text.clone();
                                    ui.set_document(new_text.into());
                                    app.dirty = true;
                                }
                                let log = if r.logs.is_empty() {
                                    String::new()
                                } else {
                                    format!("：{}", r.logs.join(" / "))
                                };
                                ui.set_status(
                                    format!("插件命令 {cmd}（{name}）执行完成，返回 {}{log}", r.code)
                                        .into(),
                                );
                            }
                            Err(e) => ui.set_status(format!("插件命令 {cmd} 失败：{e}").into()),
                        }
                    }
                    None => ui.set_status(
                        format!("插件 {name} 没有 plugin.wasm/plugin.wat，无法执行 {cmd}").into(),
                    ),
                }
            }
        } else if let Err(e) = run_registered_command(&ui, &app, &entry) {
            ui.set_status(e.into());
        }
    });

    on!(on_escape_views, |ui, app| {
        app.preview_mode = false;
        app.graph_mode = false;
        app.tasks_mode = false;
        app.unresolved_mode = false;
        app.settings_mode = false;
        app.palette_mode = false;
        ui.set_palette_mode(false);
        ui.set_preview_mode(false);
        ui.set_graph_mode(false);
        ui.set_tasks_mode(false);
        ui.set_unresolved_mode(false);
        ui.set_settings_mode(false);
        ui.set_focus_mode(false);
        ui.set_status("已返回编辑".into());
    });

    on!(on_nav_back, |ui, app| {
        if let Some(id) = app.nav_back.pop() {
            if let Some(cur) = app.current_id {
                app.nav_fwd.push(cur);
            }
            app.nav_jump = true;
            jump_to(&ui, &mut app, id);
            app.nav_jump = false;
        } else {
            ui.set_status("没有更早的浏览记录".into());
        }
    });
    on!(on_nav_forward, |ui, app| {
        if let Some(id) = app.nav_fwd.pop() {
            if let Some(cur) = app.current_id {
                app.nav_back.push(cur);
            }
            app.nav_jump = true;
            jump_to(&ui, &mut app, id);
            app.nav_jump = false;
        } else {
            ui.set_status("没有更晚的浏览记录".into());
        }
    });

    // 自动保存：每 3 秒检查，有未保存编辑就保存进时光机
    let autosave = slint::Timer::default();
    {
        let weak = ui.as_weak();
        let app = app.clone();
        autosave.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_secs(3),
            move || {
                let Some(ui) = weak.upgrade() else { return };
                let mut app = app.borrow_mut();
                if app.dirty && !app.large && app.current_id.is_some() {
                    save_current(&ui, &mut app, true);
                }
            },
        );
    }

    // 选区探针节流的尾随补测：拖选停下后补上最后一次计数
    let probe_timer = slint::Timer::default();
    {
        let weak = ui.as_weak();
        let app = app.clone();
        probe_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(150),
            move || {
                let Some(ui) = weak.upgrade() else { return };
                let mut app = app.borrow_mut();
                if app.pending_probe {
                    app.pending_probe = false;
                    app.last_probe = Some(std::time::Instant::now());
                    update_selection_label(&ui, &mut app);
                }
            },
        );
    }

    {
        let mut a = app.borrow_mut();
        if let Ok(t) = std::fs::read_to_string(a.ws.root().join(".eirvan/settings/font.txt")) {
            if let Ok(v) = t.trim().parse::<f32>() {
                a.font_size = v.clamp(11.0, 28.0);
                ui.set_editor_font_size(a.font_size);
            }
        }
        if let Ok(t) = std::fs::read_to_string(a.ws.root().join(".eirvan/settings/density.txt")) {
            a.density = t.trim().parse::<u8>().unwrap_or(1).min(2);
            apply_density(&ui, a.density);
        }
        if let Ok(t) = std::fs::read_to_string(a.ws.root().join(".eirvan/settings/layout.txt")) {
            let mut it = t.split_whitespace().filter_map(|x| x.parse::<f32>().ok());
            if let (Some(l), Some(r)) = (it.next(), it.next()) {
                ui.set_left_w(l.clamp(160.0, 480.0));
                ui.set_right_w(r.clamp(160.0, 480.0));
            }
        }
    }
    ui.run()
}

#[cfg(test)]
mod tests {
    use super::fmt_ts_ms;

    #[test]
    fn fmt_ts_beijing_time() {
        // 2026-12-28T02:14:09Z = 北京时间 10:14:09
        assert_eq!(fmt_ts_ms(1798424049000), "2026-12-28 10:14:09");
        assert_eq!(fmt_ts_ms(0), "1970-01-01 08:00:00");
    }
}
