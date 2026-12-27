#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{cell::RefCell, rc::Rc};

use eirvan_ui_adapter::{
    shell::Shell,
    theme::{Rgba, Theme as Tokens},
};
use slint::{Color, ComponentHandle, ModelRc, VecModel};

slint::include_modules!();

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

fn status(s: &Shell) -> slint::SharedString {
    let state = if s.current().dirty {
        "未保存"
    } else {
        "无改动"
    };
    format!("{state}    {} 字", s.char_count()).into()
}

fn refresh_chrome(ui: &MainWindow, s: &Shell) {
    let tabs: Vec<TabItem> = s
        .tabs()
        .iter()
        .map(|t| TabItem {
            title: t.title.as_str().into(),
            dirty: t.dirty,
        })
        .collect();
    ui.set_tabs(ModelRc::new(VecModel::from(tabs)));
    ui.set_active(s.active() as i32);
    ui.set_status(status(s));
}

fn refresh_all(ui: &MainWindow, s: &Shell) {
    refresh_chrome(ui, s);
    ui.set_document(s.current().text.as_str().into());
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    let shell = Rc::new(RefCell::new(Shell::default()));
    let dark = Rc::new(std::cell::Cell::new(true));
    apply_theme(&ui, &Tokens::dark());
    ui.set_left_open(shell.borrow().left_open);
    ui.set_right_open(shell.borrow().right_open);
    refresh_all(&ui, &shell.borrow());

    macro_rules! on {
        ($setter:ident, |$ui:ident, $s:ident $(, $arg:ident)*| $body:block) => {{
            let weak = ui.as_weak();
            let shell = shell.clone();
            ui.$setter(move |$($arg),*| {
                let Some($ui) = weak.upgrade() else { return };
                let mut $s = shell.borrow_mut();
                $body
            });
        }};
    }

    on!(on_new_tab, |ui, s| {
        s.new_tab();
        refresh_all(&ui, &s);
    });
    on!(on_select_tab, |ui, s, i| {
        s.select(i as usize);
        refresh_all(&ui, &s);
    });
    on!(on_close_tab, |ui, s, i| {
        s.select(i as usize);
        if s.close(i as usize) {
            refresh_all(&ui, &s);
        } else {
            refresh_all(&ui, &s);
            ui.set_confirm_close(true);
        }
    });
    on!(on_discard_tab, |ui, s| {
        let i = s.active();
        s.discard(i);
        ui.set_confirm_close(false);
        refresh_all(&ui, &s);
    });
    on!(on_edited, |ui, s, text| {
        let was_dirty = s.current().dirty;
        s.edit(&text);
        if was_dirty {
            ui.set_status(status(&s));
        } else {
            refresh_chrome(&ui, &s);
        }
    });

    let weak = ui.as_weak();
    ui.on_toggle_theme(move || {
        let Some(ui) = weak.upgrade() else { return };
        dark.set(!dark.get());
        ui.set_dark(dark.get());
        apply_theme(
            &ui,
            &if dark.get() {
                Tokens::dark()
            } else {
                Tokens::light()
            },
        );
    });

    ui.run()
}
