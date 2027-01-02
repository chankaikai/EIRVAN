//! Export (PDF/DOCX), presentation mode, focus mode, word goal and
//! quick capture. Every entry point (menu bar, ribbon, right-click
//! glass menu, shortcuts, tool search, status bar) funnels through
//! `Command` dispatch, which checks the matching registry switch
//! (`export_pdf` / `export_docx` / `presentation` / `focus_mode` /
//! `word_goal` / `quick_capture`). Closing presentation/focus/dialogs
//! is exempt in dispatch so a remote switch can never trap the user.
//!
//! Boundaries stated in the guide: PDF Chinese uses the standard
//! CJK font reference (not embedded subset); presentation is a
//! full-window overlay (GPUI has no OS-fullscreen call in this
//! build, so the window itself is not resized); system-wide hotkey
//! (RegisterHotKey) needs `unsafe` FFI, which the workspace forbids,
//! so quick capture is an in-app shortcut + entries, not global.

use super::design;
use std::path::PathBuf;

use eirvan_document::export::{
    PdfFont, PdfTheme, export_docx, export_pdf_themed, quick_note_body, quick_note_name,
    split_slides, word_goal_progress,
};
use eirvan_i18n::{t, tf};
use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, Textarea},
    v_flex,
};

use super::{Command, EditorView, Mode, code_block, markdown_preview, score};

impl EditorView {
    // ---- Export PDF / DOCX ----

    /// PDF styling from the current theme package + font
    /// settings, so the exported page looks like the editor:
    /// background/foreground/heading/accent from the theme
    /// tokens (alpha dropped — print is opaque), code shading
    /// from `muted`, quote bar from `primary`, table header
    /// from `muted`, grid from `border`, and the nearest
    /// base-14 family for the chosen UI/editor font. Body size
    /// follows the theme font size, clamped for print.
    pub(super) fn pdf_theme(&self) -> PdfTheme {
        let package = self.shared.current_theme();
        let tokens = &package.colors;
        // Theme tokens may be translucent (glass); composite
        // over the page background so PDF colours match what
        // the preview actually shows instead of raw RGB.
        let bg = eirvan_theme::parse_color(&tokens.background)
            .map(|(r, g, b, a)| {
                let base = if (r + g + b) / 3. > 0.5 { 1. } else { 0. };
                (
                    r * a + base * (1. - a),
                    g * a + base * (1. - a),
                    b * a + base * (1. - a),
                )
            })
            .unwrap_or((1., 1., 1.));
        let rgb = |value: &str, fallback: (f32, f32, f32)| {
            eirvan_theme::parse_color(value)
                .map(|(r, g, b, a)| {
                    (
                        r * a + bg.0 * (1. - a),
                        g * a + bg.1 * (1. - a),
                        b * a + bg.2 * (1. - a),
                    )
                })
                .unwrap_or(fallback)
        };
        let settings = self.shared.settings();
        let family = [
            settings.en_body_font_family.as_str(),
            settings.cn_body_font_family.as_str(),
            settings.ui_font_family.as_str(),
            settings.editor_font_family.as_str(),
        ]
        .into_iter()
        .find(|name| !name.trim().is_empty())
        .unwrap_or("");
        PdfTheme {
            background: bg,
            foreground: if settings.body_font_color.len() == 7 {
                rgb(&settings.body_font_color, (0., 0., 0.))
            } else {
                rgb(&tokens.foreground, (0., 0., 0.))
            },
            heading: rgb(&tokens.foreground, (0., 0., 0.)),
            accent: rgb(&tokens.primary, (0.2, 0.4, 0.9)),
            muted: rgb(&tokens.muted_foreground, (0.4, 0.4, 0.4)),
            code_background: rgb(&tokens.muted, (0.96, 0.96, 0.96)),
            code_foreground: rgb(&tokens.foreground, (0., 0., 0.)),
            quote_foreground: rgb(&tokens.muted_foreground, (0.4, 0.4, 0.4)),
            quote_bar: rgb(&tokens.primary, (0.7, 0.7, 0.7)),
            table_header_background: rgb(&tokens.muted, (0.92, 0.92, 0.92)),
            table_border: rgb(&tokens.border, (0.6, 0.6, 0.6)),
            font: PdfFont::from_family(family),
            base_size: (package.font_size * settings.clamped_editor_font_scale()).clamp(9., 14.),
            callouts: settings.callouts.clone(),
        }
    }

    pub(super) fn export_document(
        &mut self,
        pdf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self.document_name();
        let stem = title
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_owned())
            .unwrap_or_else(|| title.clone());
        let text = self.tab().session.text();
        let pdf_theme = self.pdf_theme();
        let directory = self
            .tab()
            .session
            .path()
            .and_then(|path| path.parent().map(|p| p.to_owned()))
            .or_else(|| self.vault.clone())
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        let ext = if pdf { "pdf" } else { "docx" };
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.{ext}")));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut path))) = chosen.await {
                if path.extension().is_none_or(|e| e != ext) {
                    path.set_extension(ext);
                }
                let result = if pdf {
                    Ok(export_pdf_themed(&stem, &text, None, &pdf_theme))
                } else {
                    export_docx(&stem, &text)
                }
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
                this.update_in(cx, |this, _, cx| match result {
                    Ok(()) => this.report(
                        tf("已导出到 {path}", &[("path", path.display().to_string())]),
                        cx,
                    ),
                    Err(error) => this.report(tf("导出失败：{error}", &[("error", error)]), cx),
                })
                .ok();
            }
        })
        .detach();
    }

    // ---- Presentation mode ----

    /// Prominent exit pill for immersive modes （专注/演示）:
    /// fixed top-right, always visible (slightly translucent
    /// until hovered, never hidden), Esc also exits but is
    /// never the only way out.
    pub(super) fn immersive_exit_button(
        &self,
        id: &'static str,
        label: &'static str,
        command: Command,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        div()
            .id(id)
            .absolute()
            .top(px(14.))
            .right(px(16.))
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .bg(gpui::Hsla {
                a: 1.,
                ..theme.popover
            })
            .text_color(theme.popover_foreground)
            .text_sm()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .shadow_md()
            .opacity(0.85)
            .hover(|style| style.opacity(1.))
            .cursor_pointer()
            .child("✕")
            .child(t(label))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.dispatch(command.clone(), window, cx);
                }),
            )
            .into_any_element()
    }

    pub(super) fn toggle_presentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presentation.is_some() {
            self.presentation = None;
            self.report(t("已退出演示模式"), cx);
        } else {
            let slides = split_slides(&self.document_name(), &self.tab().session.text());
            let count = slides.len();
            self.presentation = Some((slides, 0));
            self.presentation_focus.focus(window, cx);
            self.report(
                tf(
                    "演示模式：共 {count} 页，方向键翻页，Esc 退出",
                    &[("count", count.to_string())],
                ),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn presentation_nav(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some((slides, index)) = &mut self.presentation {
            let next = (*index as i32 + delta).clamp(0, slides.len().saturating_sub(1) as i32);
            *index = next as usize;
            cx.notify();
        }
    }

    pub(super) fn presentation_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (slides, index) = self.presentation.as_ref()?;
        let slide = slides.get(*index)?;
        let total = slides.len();
        let index = *index;
        // Background from 设置「界面」→「演示背景」: theme /
        // black / white / custom colour, ALWAYS fully opaque —
        // the glass veil and custom background must never let
        // the document show through behind the slides. Fixed
        // colours get a contrasting text colour automatically.
        let settings = self.shared.settings();
        let (bg, fg) = match settings
            .presentation_bg
            .rgb(&settings.presentation_bg_color)
        {
            Some((r, g, b)) => {
                let dark_text = eirvan_settings::prefers_dark_text((r, g, b));
                (
                    gpui::Rgba { r, g, b, a: 1. }.into(),
                    if dark_text {
                        gpui::Rgba {
                            r: 0.08,
                            g: 0.09,
                            b: 0.11,
                            a: 1.,
                        }
                        .into()
                    } else {
                        gpui::Rgba {
                            r: 0.96,
                            g: 0.97,
                            b: 0.98,
                            a: 1.,
                        }
                        .into()
                    },
                )
            }
            // NOTE: Hsla::opacity(f) MULTIPLIES alpha, so
            // opacity(1.) on a translucent glass theme colour
            // stays translucent — that was the see-through
            // presentation background. Force alpha to 1.
            None => (
                gpui::Hsla {
                    a: 1.,
                    ..cx.theme().background
                },
                gpui::Hsla {
                    a: 1.,
                    ..cx.theme().foreground
                },
            ),
        };
        // Render the slide through the SAME preview pipeline
        // as the editor (never plain text lines): code gets
        // theme highlight + line numbers + card background,
        // mermaid/mindmap/graphviz draw as diagrams, scores
        // render as notation with playback. Long slides scroll.
        let theme = cx.theme().clone();
        let weak = cx.weak_entity();
        let resolver = self.cached_image_resolver();
        let score_feature = self.feature("score_notation", cx);
        let code_blocks_on = self.feature("code_blocks", cx);
        let mut body = v_flex().gap_3();
        for (block_index, block) in eirvan_document::split(&slide.markdown)
            .into_iter()
            .enumerate()
        {
            let trimmed = block.trim();
            if trimmed.is_empty() {
                continue;
            }
            let kind = markdown_preview::classify(trimmed);
            let element = match &kind {
                markdown_preview::BlockKind::Score(score_kind, score_body) if score_feature => {
                    score::score_block_element(
                        score::score_key_raw({
                            use std::hash::{Hash as _, Hasher as _};
                            let mut hasher = std::collections::hash_map::DefaultHasher::new();
                            slide.title.hash(&mut hasher);
                            block_index.hash(&mut hasher);
                            score_body.hash(&mut hasher);
                            hasher.finish()
                        }),
                        *score_kind,
                        score_body,
                        trimmed,
                        false,
                        900.,
                        &theme,
                        &self.score_ui,
                        &self.shared.score_player,
                        &settings,
                        self.motion_mode(cx),
                        &weak,
                        cx,
                    )
                }
                _ => {
                    let fenced = if code_blocks_on {
                        eirvan_document::code::parse_fence(trimmed)
                    } else {
                        None
                    };
                    match &fenced {
                        Some(parsed) => code_block::code_body_element(parsed, &theme),
                        None => markdown_preview::block_content(
                            &kind,
                            trimmed,
                            block_index,
                            weak.clone(),
                            &theme,
                            resolver.clone(),
                            settings.clamped_table_row_height(),
                            false,
                            None,
                            false,
                            &settings.callouts,
                        ),
                    }
                }
            };
            body = body.child(element);
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&self.presentation_focus)
                .bg(bg)
                .text_color(fg)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "right" | "down" | "pagedown" | "space" => {
                            this.dispatch(Command::PresentationNav(1), window, cx)
                        }
                        "left" | "up" | "pageup" => {
                            this.dispatch(Command::PresentationNav(-1), window, cx)
                        }
                        "escape" => this.dispatch(Command::ClosePresentation, window, cx),
                        "home" => this.dispatch(Command::PresentationNav(-10000), window, cx),
                        "end" => this.dispatch(Command::PresentationNav(10000), window, cx),
                        _ => {}
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                        this.dispatch(Command::PresentationNav(1), window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.dispatch(Command::PresentationNav(-1), window, cx);
                    }),
                )
                .child(
                    v_flex()
                        .size_full()
                        .p_10()
                        .gap_6()
                        .child(
                            div()
                                .text_3xl()
                                .font_weight(gpui::FontWeight::BOLD)
                                .child(slide.title.clone()),
                        )
                        .child(
                            // Overlong slides scroll; blocks are
                            // never cut across pages.
                            div()
                                .id("presentation-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(body),
                        )
                        .child({
                            // Chapter progress: mint fill + one
                            // tick per slide, click jumps there.
                            let fraction = if total <= 1 {
                                1.
                            } else {
                                index as f32 / (total - 1) as f32
                            };
                            let mut track = div()
                                .id("presentation-progress")
                                .relative()
                                .h(px(12.))
                                .cursor_pointer()
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .top(px(4.5))
                                        .h(px(3.))
                                        .rounded_full()
                                        .bg(fg.opacity(0.25))
                                        .child(
                                            div()
                                                .h_full()
                                                .rounded_full()
                                                .bg(rgb(0x2f_bf_a5))
                                                .w(gpui::relative(fraction)),
                                        ),
                                );
                            for slide_ix in 0..total {
                                let at = if total <= 1 {
                                    0.
                                } else {
                                    slide_ix as f32 / (total - 1) as f32
                                };
                                let current = slide_ix == index;
                                track = track.child(
                                    div()
                                        .id(("presentation-tick", slide_ix))
                                        .absolute()
                                        .top(px(if current { 1. } else { 2.5 }))
                                        .left(gpui::relative(at))
                                        .ml(px(if current { -4. } else { -2.5 }))
                                        .w(px(if current { 8. } else { 5. }))
                                        .h(px(if current { 10. } else { 7. }))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(rgb(0x2f_bf_a5))
                                        .bg(if current {
                                            rgb(0x2f_bf_a5).into()
                                        } else {
                                            bg
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                move |this,
                                                      _: &gpui::MouseDownEvent,
                                                      window,
                                                      cx| {
                                                    cx.stop_propagation();
                                                    this.dispatch(
                                                        Command::PresentationNav(
                                                            slide_ix as i32
                                                                - index as i32,
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ),
                                        ),
                                );
                            }
                            track
                        })
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .id("presentation-prev")
                                        .px_3()
                                        .py_1()
                                        .rounded(px(design::radius::CONTROL))
                                        .text_sm()
                                        .text_color(fg)
                                        .cursor_pointer()
                                        .opacity(if index == 0 { 0.35 } else { 1. })
                                        .child(t("上一页"))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                |this, _: &gpui::MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    this.dispatch(
                                                        Command::PresentationNav(-1),
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ),
                                        ),
                                )
                                .child(div().flex_1())
                                .child(div().text_sm().child(format!("{} / {total}", index + 1)))
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .id("presentation-next")
                                        .px_3()
                                        .py_1()
                                        .rounded(px(design::radius::CONTROL))
                                        .text_sm()
                                        .text_color(fg)
                                        .cursor_pointer()
                                        .opacity(if index + 1 >= total { 0.35 } else { 1. })
                                        .child(t("下一页"))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                |this, _: &gpui::MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    this.dispatch(
                                                        Command::PresentationNav(1),
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("presentation-close")
                                        .px_3()
                                        .py_1()
                                        .rounded(px(design::radius::CONTROL))
                                        .text_sm()
                                        .text_color(fg)
                                        .cursor_pointer()
                                        .child(t("退出演示"))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                |this, _: &gpui::MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    this.dispatch(
                                                        Command::ClosePresentation,
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ),
                                        ),
                                ),
                        ),
                )
                .child(self.immersive_exit_button(
                    "presentation-exit",
                    "退出演示",
                    Command::ClosePresentation,
                    cx,
                ))
                .into_any_element(),
        )
    }

    // ---- Focus mode ----

    /// Focus mode: only the document, always rendered as the
    /// preview page (see document_area) — code/flowchart/math
    /// blocks and highlight keep their preview rendering, long
    /// documents scroll continuously (wheel / arrow keys, no
    /// pagination), and clicking a paragraph edits it WYSIWYG
    /// with no syntax characters. Chrome slides out over the
    /// document on entry and back down the same path on exit
    /// (motion::ChromeMotion, interruptible). The tab's
    /// source/preview mode is untouched, so exit restores it.
    pub(super) fn toggle_focus_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_mode = !self.focus_mode;
        self.focus_chrome_begin(self.focus_mode, cx);
        if self.focus_mode {
            // Arrow keys scroll the page while no paragraph
            // holds the caret; an editing paragraph keeps focus
            // (arrows move its caret, wheel still scrolls).
            if self.tab().preview_editing.is_none() {
                self.focus_mode_focus.focus(window, cx);
            }
        } else if self.tab().preview_editing.is_none() && self.tab().mode == Mode::Source {
            self.focus_active_editor(window, cx);
        }
        self.report(
            if self.focus_mode {
                t("专注模式：只留编辑区，Esc 或 Ctrl+Alt+F 退出")
            } else {
                t("已退出专注模式")
            },
            cx,
        );
        cx.notify();
    }

    /// Focus-mode keyboard scrolling: up/down by a few lines,
    /// PageUp/PageDown by most of a screen, Home/End to the
    /// document ends. Only while no paragraph holds the caret
    /// (then arrows belong to the caret); the list itself is
    /// one continuous scroll, never paginated.
    pub(super) fn focus_scroll_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.focus_mode
            || self.tab().preview_editing.is_some()
            || (self.guide_open && !self.guide_floating)
            || self.plugin_panel.is_some()
            || self.folder_active
        {
            return false;
        }
        let list = self.tab().preview_list.clone();
        let page = (self.viewport_h * 0.85).max(120.);
        match key {
            "up" => list.scroll_by(px(-72.)),
            "down" => list.scroll_by(px(72.)),
            "pageup" => list.scroll_by(px(-page)),
            "pagedown" | "space" => list.scroll_by(px(page)),
            "home" => list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            "end" => list.scroll_to_end(),
            _ => return false,
        }
        cx.notify();
        true
    }

    // ---- Word goal ----

    pub(super) fn open_word_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let goal = self.shared.settings().word_goal;
        self.goal_input.update(cx, |input, cx| {
            input.set_value(
                if goal > 0 {
                    goal.to_string()
                } else {
                    String::new()
                },
                window,
                cx,
            );
            input.focus(window, cx);
        });
        self.goal_dialog = true;
        cx.notify();
    }

    pub(super) fn confirm_word_goal(&mut self, cx: &mut Context<Self>) {
        let raw = self.goal_input.read(cx).value().trim().to_owned();
        let goal: usize = raw.parse().unwrap_or(0);
        self.set_word_goal(goal, cx);
    }

    pub(super) fn set_word_goal(&mut self, goal: usize, cx: &mut Context<Self>) {
        self.shared
            .update_settings(|settings| settings.word_goal = goal);
        self.goal_dialog = false;
        self.goal_notified = false;
        self.shared.notify_all(cx);
        self.report(
            if goal > 0 {
                tf("字数目标已设为 {goal} 字", &[("goal", goal.to_string())])
            } else {
                t("已清除字数目标").to_owned()
            },
            cx,
        );
        cx.notify();
    }

    /// Called after the active text changes: celebrate once when the
    /// goal is crossed, re-arm when it drops back below.
    pub(super) fn check_word_goal(&mut self, cx: &mut Context<Self>) {
        let goal = self.shared.settings().word_goal;
        if goal == 0 || !self.feature("word_goal", cx) {
            return;
        }
        let (_, words) = self.tab().word_count();
        let (_, reached) = word_goal_progress(words, goal);
        if reached && !self.goal_notified {
            self.goal_notified = true;
            self.report(
                tf(
                    "字数目标达成：已写 {words} 字（目标 {goal} 字）",
                    &[("words", words.to_string()), ("goal", goal.to_string())],
                ),
                cx,
            );
        } else if !reached {
            self.goal_notified = false;
        }
    }

    /// Status-bar label + percent, when a goal is set.
    pub(super) fn word_goal_label(&self, cx: &Context<Self>) -> Option<(String, usize)> {
        let goal = self.shared.settings().word_goal;
        if goal == 0 || !self.feature("word_goal", cx) {
            return None;
        }
        let (_, words) = self.tab().word_count();
        let (percent, reached) = word_goal_progress(words, goal);
        let label = if reached {
            tf(
                "目标达成 {words}/{goal} 字",
                &[("words", words.to_string()), ("goal", goal.to_string())],
            )
        } else {
            tf(
                "目标 {words}/{goal} 字（{percent}%）",
                &[
                    ("words", words.to_string()),
                    ("goal", goal.to_string()),
                    ("percent", percent.to_string()),
                ],
            )
        };
        Some((label, percent))
    }

    pub(super) fn word_goal_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.goal_dialog {
            return None;
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.35))
                .child(
                    v_flex()
                        .w(px(360.))
                        .gap_3()
                        .p_4()
                        .rounded(px(design::radius::DIALOG))
                        .border_1()
                        .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                        .bg(cx.theme().popover)
                        .shadow_lg()
                        .text_color(cx.theme().popover_foreground)
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        |this, event: &gpui::MouseDownEvent, window, cx| {
                                            this.dispatch(
                                                Command::DialogDragBegin(
                                                    "word-goal",
                                                    event.position.x.as_f32(),
                                                    event.position.y.as_f32(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                                )
                                .child(t("字数目标")),
                        )
                        .child(div().text_sm().child(t(
                            "输入目标字数（0 或留空清除），状态栏显示进度，达成时提示。",
                        )))
                        .child(Input::new(&self.goal_input).cleanable(true).small())
                        .child(h_flex().gap_1().children(
                            [500usize, 1000, 2000, 5000].into_iter().map(|preset| {
                                Button::new(("word-goal-preset", preset))
                                    .ghost()
                                    .xsmall()
                                    .label(preset.to_string())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::SetWordGoalPreset(preset),
                                            window,
                                            cx,
                                        );
                                    }))
                            }),
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("word-goal-clear")
                                        .ghost()
                                        .small()
                                        .label(t("清除目标"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(
                                                Command::SetWordGoalPreset(0),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("word-goal-cancel")
                                        .ghost()
                                        .small()
                                        .label(t("取消"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CancelWordGoal, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("word-goal-ok")
                                        .primary()
                                        .small()
                                        .label(t("确定"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::ConfirmWordGoal, window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- Quick capture ----

    pub(super) fn open_quick_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.capture_open = true;
        cx.notify();
    }

    pub(super) fn confirm_quick_capture(&mut self, cx: &mut Context<Self>) {
        let body = quick_note_body(&self.capture_input.read(cx).value());
        if body.is_empty() {
            self.capture_open = false;
            self.report(t("速记为空，未保存"), cx);
            cx.notify();
            return;
        }
        let directory = self
            .vault
            .clone()
            .or_else(|| {
                self.tab()
                    .session
                    .path()
                    .and_then(|path| path.parent().map(|p| p.to_owned()))
            })
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        // UTC civil date/time from the epoch (no date crate in the
        // workspace; the name only needs to be unique + sortable).
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
        let tod = secs.rem_euclid(86_400);
        let mut path = directory.join(quick_note_name(
            year,
            month,
            day,
            (tod / 3600) as u32,
            (tod % 3600 / 60) as u32,
            (tod % 60) as u32,
        ));
        let mut suffix = 2;
        while path.exists() {
            path = directory.join(format!(
                "速记-{}-{suffix}.md",
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .trim_start_matches("速记-")
            ));
            suffix += 1;
        }
        match std::fs::write(&path, body) {
            Ok(()) => {
                self.capture_open = false;
                if self.vault.is_some() {
                    self.refresh_tree(cx);
                }
                self.report(
                    tf("速记已存入 {path}", &[("path", path.display().to_string())]),
                    cx,
                );
            }
            Err(error) => self.report(
                tf("速记保存失败：{error}", &[("error", error.to_string())]),
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn quick_capture_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.capture_open {
            return None;
        }
        let where_to = if self.vault.is_some() {
            t("保存到仓库根目录")
        } else {
            t("保存到当前文档所在目录（没开仓库时）")
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_start()
                .justify_center()
                .pt(px(90.))
                .bg(gpui::black().opacity(0.35))
                .child(
                    v_flex()
                        .w(px((self.viewport_w - 32.).clamp(300., 520.)))
                        .gap_3()
                        .p_4()
                        .rounded(px(design::radius::DIALOG))
                        .border_1()
                        .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                        .bg(cx.theme().popover)
                        .shadow_lg()
                        .text_color(cx.theme().popover_foreground)
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                                        this.dispatch(
                                            Command::DialogDragBegin(
                                                "quick-capture",
                                                event.position.x.as_f32(),
                                                event.position.y.as_f32(),
                                            ),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(t("快速速记")),
                                )
                                .child(div().flex_1())
                                .child(div().text_xs().child(where_to)),
                        )
                        .child(Textarea::new(&self.capture_input))
                        .child(
                            div().text_xs().child(t(
                                "速记快捷键是 Ctrl+Alt+N（菜单/功能区/工具搜索也能打开）；EIRVAN 在后台时按不了，先切回窗口。",
                            )),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("capture-cancel")
                                        .ghost()
                                        .small()
                                        .label(t("取消"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CancelQuickCapture, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("capture-save")
                                        .primary()
                                        .small()
                                        .label(t("保存速记"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(
                                                Command::ConfirmQuickCapture,
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Civil-from-days (Howard Hinnant's algorithm), UTC.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}
