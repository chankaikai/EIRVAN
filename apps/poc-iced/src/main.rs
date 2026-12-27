#![cfg_attr(windows, windows_subsystem = "windows")]

use eirvan_ui_adapter::{
    shell::Shell,
    theme::{Rgba, Theme as Tokens},
};
use iced::widget::{button, center, column, container, opaque, row, stack, text, text_editor};
use iced::{keyboard, Color, Element, Fill, Subscription, Task, Theme};

fn color(c: Rgba) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, f32::from(c.a) / 255.0)
}

struct App {
    shell: Shell,
    // 与 shell 的标签一一对应，保留各标签的光标和撤销状态
    editors: Vec<text_editor::Content>,
    dark: bool,
    confirm_close: bool,
}

#[derive(Debug, Clone)]
enum Message {
    New,
    Select(usize),
    Close,
    Discard,
    Cancel,
    Edit(text_editor::Action),
    Left,
    Right,
    ToggleTheme,
}

impl App {
    fn boot() -> Self {
        Self {
            shell: Shell::default(),
            editors: vec![text_editor::Content::new()],
            dark: true,
            confirm_close: false,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        // 确认框打开时忽略其它操作
        if self.confirm_close && !matches!(message, Message::Discard | Message::Cancel) {
            return Task::none();
        }
        match message {
            Message::New => {
                self.shell.new_tab();
                self.editors.push(text_editor::Content::new());
            }
            Message::Select(i) => self.shell.select(i),
            Message::Close => {
                let i = self.shell.active();
                if self.shell.close(i) {
                    self.drop_editor(i);
                } else {
                    self.confirm_close = true;
                }
            }
            Message::Discard => {
                let i = self.shell.active();
                self.shell.discard(i);
                self.drop_editor(i);
                self.confirm_close = false;
            }
            Message::Cancel => self.confirm_close = false,
            Message::Edit(action) => {
                let edit = action.is_edit();
                let i = self.shell.active();
                self.editors[i].perform(action);
                if edit {
                    let content = self.editors[i].text();
                    self.shell.edit(&content);
                }
            }
            Message::Left => self.shell.left_open = !self.shell.left_open,
            Message::Right => self.shell.right_open = !self.shell.right_open,
            Message::ToggleTheme => self.dark = !self.dark,
        }
        Task::none()
    }

    fn drop_editor(&mut self, i: usize) {
        self.editors.remove(i);
        if self.editors.len() < self.shell.tabs().len() {
            self.editors.push(text_editor::Content::new());
        }
    }

    fn tokens(&self) -> Tokens {
        if self.dark {
            Tokens::dark()
        } else {
            Tokens::light()
        }
    }

    fn theme(&self) -> Theme {
        let t = self.tokens();
        let base = if self.dark { Theme::Dark } else { Theme::Light };
        let mut palette = base.palette();
        palette.background = color(t.color.surface.base);
        palette.text = color(t.color.text.primary);
        palette.primary = color(t.color.accent.primary);
        Theme::custom("EIRVAN", palette)
    }

    fn view(&self) -> Element<'_, Message> {
        let tool = |label: &'static str, m: Message| button(label).style(button::text).on_press(m);
        let tabs = row(self.shell.tabs().iter().enumerate().map(|(i, t)| {
            let mark = if t.dirty { "  ●" } else { "" };
            button(text(format!("{}{mark}", t.title)))
                .style(if i == self.shell.active() {
                    button::secondary
                } else {
                    button::text
                })
                .on_press(Message::Select(i))
                .into()
        }))
        .spacing(2);

        let mut body = row![];
        if self.shell.left_open {
            body = body.push(container("文件（占位）").width(200).padding(8));
        }
        body = body.push(
            text_editor(&self.editors[self.shell.active()])
                .on_action(Message::Edit)
                .height(Fill),
        );
        if self.shell.right_open {
            body = body.push(container("大纲（占位）").width(220).padding(8));
        }

        let state = if self.shell.current().dirty {
            "未保存"
        } else {
            "无改动"
        };
        let main = column![
            row![
                tool("左侧栏", Message::Left),
                tool("右侧栏", Message::Right),
                tool("深色/亮色", Message::ToggleTheme),
            ],
            row![
                tool("新建  Ctrl+N", Message::New),
                tool("关闭  Ctrl+W", Message::Close),
            ],
            tabs,
            body.height(Fill),
            text(format!("{state}    {} 字", self.shell.char_count())),
        ];

        if !self.confirm_close {
            return main.into();
        }
        let dialog = container(
            column![
                text("此标签有未保存内容"),
                row![
                    tool("取消", Message::Cancel),
                    tool("放弃并关闭", Message::Discard)
                ],
            ]
            .spacing(12),
        )
        .padding(16)
        .style(container::rounded_box);
        stack![main, opaque(center(dialog))].into()
    }

    fn subscription(&self) -> Subscription<Message> {
        keyboard::listen().filter_map(|event| match event {
            keyboard::Event::KeyPressed { key, modifiers, .. } if modifiers.control() => {
                match key.as_ref() {
                    keyboard::Key::Character("n") => Some(Message::New),
                    keyboard::Key::Character("w") => Some(Message::Close),
                    _ => None,
                }
            }
            _ => None,
        })
    }
}

fn main() -> iced::Result {
    iced::application(App::boot, App::update, App::view)
        .title("EIRVAN POC (Iced)")
        .theme(App::theme)
        .subscription(App::subscription)
        .window_size((1100.0, 720.0))
        .run()
}
