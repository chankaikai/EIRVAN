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
use eirvan_workspace::Workspace;
use slint::{Color, ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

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
    fn new(text: String) -> Self {
        let mut offsets = vec![0u32];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' && i + 1 < text.len() {
                offsets.push((i + 1) as u32);
            }
        }
        Self {
            text: Rc::from(text.as_str()),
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

struct App {
    ws: Workspace,
    doc_ids: Vec<ObjectId>,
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
    g.set_radius(t.radius.control);
    g.set_space(t.spacing.s2);
    g.set_motion(i64::from(t.motion.normal_ms));
}

fn refresh_docs(ui: &MainWindow, app: &mut App) {
    let docs = app.ws.list_documents();
    app.doc_ids = docs.iter().map(|d| d.object_id).collect();
    let items: Vec<DocItem> = docs
        .iter()
        .map(|d| DocItem {
            title: d.display_name.as_str().into(),
        })
        .collect();
    ui.set_docs(ModelRc::new(VecModel::from(items)));
    ui.set_active(app.active.map(|i| i as i32).unwrap_or(-1));
}

fn open_doc(ui: &MainWindow, app: &mut App, index: usize) {
    let Some(&id) = app.doc_ids.get(index) else {
        return;
    };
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
            app.dirty = false;
            app.large = lines > LARGE_LINE_THRESHOLD || content.len() > LARGE_BYTE_THRESHOLD;
            ui.set_current_title(title.into());
            if app.large {
                ui.set_lines(ModelRc::new(LineModel::new(content)));
                ui.set_document(SharedString::default());
                ui.set_large_mode(true);
                ui.set_status(
                    format!("大文件模式（行虚拟化，只读）：{lines} 行").into(),
                );
            } else {
                let chars = content.chars().count();
                ui.set_document(content.into());
                ui.set_large_mode(false);
                ui.set_status(format!("{lines} 行 · {chars} 字").into());
            }
            ui.set_active(index as i32);
        }
        Err(e) => ui.set_status(format!("打开失败：{e}").into()),
    }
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
        active: None,
        dirty: false,
        large: false,
    }));

    let ui = MainWindow::new()?;
    apply_theme(&ui, &Tokens::dark());
    {
        let mut app = app.borrow_mut();
        refresh_docs(&ui, &mut app);
        if !app.doc_ids.is_empty() {
            open_doc(&ui, &mut app, 0);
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
                refresh_docs(&ui, &mut app);
                let last = app.doc_ids.len() - 1;
                open_doc(&ui, &mut app, last);
            }
            Err(e) => ui.set_status(format!("新建失败：{e}").into()),
        }
    });
    on!(on_save, |ui, app| {
        if app.large {
            ui.set_status("大文件模式为只读，未保存".into());
            return;
        }
        let Some(index) = app.active else { return };
        let Some(&id) = app.doc_ids.get(index) else { return };
        let text = ui.get_document().to_string();
        match app.ws.save_document(id, &text) {
            Ok(()) => {
                app.dirty = false;
                let lines = text.matches('\n').count() + 1;
                ui.set_status(
                    format!("已保存（旧版在时光机）· {lines} 行 · {} 字", text.chars().count())
                        .into(),
                );
            }
            Err(e) => ui.set_status(format!("保存失败：{e}").into()),
        }
    });
    on!(on_edited, |ui, app, _text| {
        if !app.dirty {
            app.dirty = true;
            ui.set_status("未保存（Ctrl+S 保存）".into());
        }
    });

    ui.run()
}
