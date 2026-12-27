#![cfg_attr(windows, windows_subsystem = "windows")]

use eframe::egui;
use eirvan_ui_adapter::{
    shell::Shell,
    theme::{Rgba, Theme},
};

fn color(c: Rgba) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

fn apply_theme(ctx: &egui::Context, t: &Theme, dark: bool) {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = color(t.color.surface.primary);
    v.window_fill = color(t.color.surface.elevated);
    v.extreme_bg_color = color(t.color.surface.base);
    v.override_text_color = Some(color(t.color.text.primary));
    v.selection.bg_fill = color(t.color.accent.primary).gamma_multiply(0.35);
    v.selection.stroke.color = color(t.color.accent.primary);
    ctx.set_visuals(v);
}

struct App {
    shell: Shell,
    dark: bool,
    confirm_close: bool,
}

impl App {
    fn close_active(&mut self) {
        let i = self.shell.active();
        if !self.shell.close(i) {
            self.confirm_close = true;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (new, close) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::CTRL, egui::Key::N),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::W),
            )
        });
        if new {
            self.shell.new_tab();
        }
        if close {
            self.close_active();
        }

        egui::Panel::top("global").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.toggle_value(&mut self.shell.left_open, "左侧栏");
                ui.toggle_value(&mut self.shell.right_open, "右侧栏");
                if ui.button("深色/亮色").clicked() {
                    self.dark = !self.dark;
                    let t = if self.dark {
                        Theme::dark()
                    } else {
                        Theme::light()
                    };
                    apply_theme(&ctx, &t, self.dark);
                }
            });
        });
        egui::Panel::top("context").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("新建  Ctrl+N").clicked() {
                    self.shell.new_tab();
                }
                if ui.button("关闭  Ctrl+W").clicked() {
                    self.close_active();
                }
            });
        });
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut selected = None;
                for (i, t) in self.shell.tabs().iter().enumerate() {
                    let mark = if t.dirty { "  ●" } else { "" };
                    let label = format!("{}{mark}", t.title);
                    if ui
                        .selectable_label(i == self.shell.active(), label)
                        .clicked()
                    {
                        selected = Some(i);
                    }
                }
                if let Some(i) = selected {
                    self.shell.select(i);
                }
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            let state = if self.shell.current().dirty {
                "未保存"
            } else {
                "无改动"
            };
            ui.label(format!("{state}    {} 字", self.shell.char_count()));
        });
        if self.shell.left_open {
            egui::Panel::left("left").show(ui, |ui| {
                ui.label("文件（占位）");
            });
        }
        if self.shell.right_open {
            egui::Panel::right("right").show(ui, |ui| {
                ui.label("大纲（占位）");
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let mut text = self.shell.current().text.clone();
            egui::ScrollArea::vertical()
                .id_salt(&self.shell.current().title)
                .show(ui, |ui| {
                    let size = ui.available_size();
                    let edit =
                        egui::TextEdit::multiline(&mut text).id_salt(&self.shell.current().title);
                    if ui.add_sized(size, edit).changed() {
                        self.shell.edit(&text);
                    }
                });
        });

        if self.confirm_close {
            egui::Modal::new(egui::Id::unique("confirm")).show(&ctx, |ui| {
                ui.label("此标签有未保存内容");
                ui.horizontal(|ui| {
                    if ui.button("取消").clicked() {
                        self.confirm_close = false;
                    }
                    if ui.button("放弃并关闭").clicked() {
                        let i = self.shell.active();
                        self.shell.discard(i);
                        self.confirm_close = false;
                    }
                });
            });
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "EIRVAN POC (egui)",
        options,
        Box::new(|cc| {
            apply_theme(&cc.egui_ctx, &Theme::dark(), true);
            Ok(Box::new(App {
                shell: Shell::default(),
                dark: true,
                confirm_close: false,
            }))
        }),
    )
}
