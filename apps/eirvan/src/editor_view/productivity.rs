//! Productivity tools: pomodoro timer, web clipping, calendar +
//! writing heatmap, `#tag` panel, encrypted sharing. Pure logic
//! lives in `eirvan_document::productivity` (and
//! `eirvan_vault_crypto::share`); this module is presentation plus
//! vault scanning, and every entry point funnels through `Command`
//! dispatch so the registry switches (`pomodoro` / `web_clip` /
//! `calendar_heatmap` / `tag_system` / `encrypted_share`) gate
//! menu, ribbon, right-click, shortcuts and tool search alike.
//! Closing an overlay (or pausing the timer) is exempt in dispatch
//! so a remote switch can never trap the user.
//!
//! Boundaries stated in the guide: the pomodoro is one timer per
//! app (shared across windows, status bar shows the countdown);
//! clipping fetches static HTML natively (no webview, no JS, so
//! JS-only pages clip to whatever HTML they ship); writing stats
//! live in the user-data folder, never in the vault; notes inside
//! encrypted folders never enter tag/calendar scans; an encrypted
//! share is only as safe as the password agreed out of band.

use super::*;
use eirvan_document::productivity::{
    ClippedPage, Pomodoro, PomodoroConfig, PomodoroEvent, PomodoroPhase, WritingStats,
    civil_from_days, clip_blocked_reason, clip_file_name, clip_from_pasted, clip_note,
    clip_remote_images, format_date, has_tag, heat_level, heatmap_cell_px, heatmap_columns,
    html_to_markdown, local_day, month_grid, normalize_tag, parse_tags, rewrite_clip_images,
    tag_counts, validate_clip_url,
};
use std::collections::BTreeMap;

pub(super) type SharedPomodoro = Rc<RefCell<Pomodoro>>;
pub(super) type SharedWritingStats = Rc<RefCell<WritingStats>>;

/// Local file name for a downloaded clip image: sanitised URL
/// basename + index (collision-proof), extension from the URL
/// or the response content type.
fn clip_image_name(url: &str, content_type: &str, index: usize) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let base = path.rsplit('/').next().unwrap_or_default();
    let (stem, ext) = match base.rsplit_once('.') {
        Some((stem, ext))
            if (2..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (stem, ext.to_ascii_lowercase())
        }
        _ => (
            base,
            match content_type.split(';').next().unwrap_or_default().trim() {
                "image/png" => "png",
                "image/gif" => "gif",
                "image/webp" => "webp",
                "image/svg+xml" => "svg",
                "image/avif" => "avif",
                _ => "jpg",
            }
            .to_owned(),
        ),
    };
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    let stem = if stem.is_empty() { "image" } else { stem };
    format!("{stem}-{index}.{ext}")
}

pub(super) fn writing_stats_path() -> PathBuf {
    eirvan_settings::user_data_dir().join("writing-stats.json")
}

pub(super) fn load_writing_stats() -> WritingStats {
    std::fs::read(writing_stats_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn pomodoro_config(settings: &Settings) -> PomodoroConfig {
    PomodoroConfig {
        focus_min: settings.pomodoro_focus_min,
        short_break_min: settings.pomodoro_short_min,
        long_break_min: settings.pomodoro_long_min,
        long_every: settings.pomodoro_long_every,
    }
    .clamped()
}

pub(super) struct CalendarState {
    pub(super) year: i32,
    pub(super) month: u32,
    pub(super) selected: i64,
    pub(super) hover: Option<i64>,
    /// Recorded stats merged with vault-mtime estimates for days
    /// before tracking existed.
    pub(super) stats: WritingStats,
    pub(super) note: String,
}

pub(super) struct TagsState {
    pub(super) tags: Vec<(String, usize)>,
    pub(super) selected: Option<String>,
    /// Notes carrying the selected tag: (path, relative label).
    pub(super) notes: Vec<(PathBuf, String)>,
    pub(super) note: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShareMode {
    Create,
    Open,
}

pub(super) struct ShareState {
    pub(super) mode: ShareMode,
    /// For Open: the chosen `.eshare` file.
    pub(super) path: Option<PathBuf>,
}

impl EditorView {
    pub(super) fn today(&self) -> i64 {
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        local_day(secs, local_utc_offset_secs())
    }

    fn save_writing_stats(&self) {
        let stats = self.shared.writing_stats.borrow();
        if let Ok(text) = serde_json::to_string(&*stats) {
            let path = writing_stats_path();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, text);
        }
    }

    /// Records net new words typed in a tab into today's stats.
    /// Baseline per tab id (shared, so a migrated tab keeps its
    /// baseline); deletions never subtract — this measures writing
    /// volume, and the guide says so.
    pub(super) fn record_writing(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if !self.feature("calendar_heatmap", cx) && !self.feature("word_count_chart", cx) {
            return;
        }
        // Revision-cached count from the tab itself; scanning
        // the full text here cost ~21ms per keystroke at 100k
        // lines on top of the status bar doing the same.
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        let (_, words) = tab.word_count();
        let mut baselines = self.shared.word_baselines.borrow_mut();
        let baseline = baselines.entry(tab_id).or_insert(words);
        if words > *baseline {
            let delta = (words - *baseline) as u64;
            *baseline = words;
            drop(baselines);
            self.shared
                .writing_stats
                .borrow_mut()
                .record_words(self.today(), delta);
            // Throttle disk writes while typing, but always
            // schedule the trailing flush: without it, closing
            // the app inside the 5s window lost the last words.
            let now = std::time::Instant::now();
            let last = self.shared.stats_saved_at.get();
            if last.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(5)) {
                self.shared.stats_saved_at.set(Some(now));
                self.save_writing_stats();
            } else if !self.shared.stats_flush_pending.get() {
                self.shared.stats_flush_pending.set(true);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    this.update(cx, |this, _| {
                        this.shared.stats_flush_pending.set(false);
                        this.shared
                            .stats_saved_at
                            .set(Some(std::time::Instant::now()));
                        this.save_writing_stats();
                    })
                    .ok();
                })
                .detach();
            }
        } else {
            *baseline = words;
        }
    }

    // ---- Pomodoro ----

    /// Pomodoro lives in the workspace panel; floating mode
    /// shows the same card as an overlay instead. The entry
    /// toggles whichever surface is current.
    pub(super) fn open_pomodoro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Invariant: exactly one surface — floating overlay XOR
        // workspace panel. Every transition below maintains it;
        // the old code could show both, or keep `floating` set
        // with the overlay closed so the next entry reopened the
        // overlay instead of the workspace.
        if self.pomodoro_floating || !self.dock_enabled(cx) {
            self.pomodoro_floating = true;
            self.pomodoro_open = !self.pomodoro_open;
            if self.pomodoro_open
                && self.panel_displayed(PanelKind::Pomodoro, cx)
                && !self.is_minimized(PanelKind::Pomodoro)
            {
                self.minimize_panel(PanelKind::Pomodoro, cx);
            }
            if !self.pomodoro_open {
                self.pomodoro_floating = false;
            }
            self.pomodoro_float_seq += 1;
            cx.notify();
        } else if self.panel_displayed(PanelKind::Pomodoro, cx)
            && !self.is_minimized(PanelKind::Pomodoro)
        {
            self.minimize_panel(PanelKind::Pomodoro, cx);
        } else {
            self.pomodoro_open = false;
            self.expand_workspace(PanelKind::Pomodoro, window, cx);
        }
    }

    /// Float <-> workspace switch (side-icon toggle + card
    /// button). Animated: overlay slides in, returning
    /// expands the workspace with the sidebar motion.
    pub(super) fn pomodoro_float_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pomodoro_float_seq += 1;
        if self.pomodoro_floating {
            self.pomodoro_floating = false;
            self.pomodoro_open = false;
            if self.dock_enabled(cx) {
                self.expand_workspace(PanelKind::Pomodoro, window, cx);
            }
        } else {
            self.pomodoro_floating = true;
            self.pomodoro_open = true;
            if self.panel_displayed(PanelKind::Pomodoro, cx)
                && !self.is_minimized(PanelKind::Pomodoro)
            {
                self.minimize_panel(PanelKind::Pomodoro, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn pomodoro_panel(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .id("pomodoro-panel")
            .h_full()
            .overflow_y_scroll()
            .p_3()
            .child(self.pomodoro_card(false, cx))
            .into_any_element()
    }

    pub(super) fn pomodoro_toggle(&mut self, cx: &mut Context<Self>) {
        let running = {
            let mut pomo = self.shared.pomodoro.borrow_mut();
            if pomo.running {
                pomo.pause();
            } else {
                pomo.set_config(pomodoro_config(&self.shared.settings()));
                pomo.start();
            }
            pomo.running
        };
        if running {
            self.spawn_pomodoro_tick(cx);
        }
        cx.notify();
    }

    /// One tick loop per app: starting bumps the generation, any
    /// older loop sees the mismatch and exits, so windows never
    /// double-tick the shared timer.
    fn spawn_pomodoro_tick(&mut self, cx: &mut Context<Self>) {
        let generation = self.shared.pomodoro_gen.get() + 1;
        self.shared.pomodoro_gen.set(generation);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this.update(cx, |this, cx| {
                    if this.shared.pomodoro_gen.get() != generation {
                        return false;
                    }
                    if !this.feature("pomodoro", cx) {
                        this.shared.pomodoro.borrow_mut().pause();
                        this.shared.notify_all(cx);
                        return false;
                    }
                    let event = this.shared.pomodoro.borrow_mut().tick(1);
                    match event {
                        Some(PomodoroEvent::FocusDone) => {
                            let today = this.today();
                            this.shared
                                .writing_stats
                                .borrow_mut()
                                .record_pomodoro(today);
                            this.save_writing_stats();
                            this.report(t("专注完成，休息一下。番茄钟已记录到今天。"), cx);
                        }
                        Some(PomodoroEvent::BreakDone) => {
                            this.report(t("休息结束，点「开始专注」继续。"), cx);
                        }
                        None => {}
                    }
                    let running = this.shared.pomodoro.borrow().running;
                    this.shared.notify_all(cx);
                    running
                });
                match keep {
                    Ok(true) => {}
                    _ => break,
                }
            }
        })
        .detach();
    }

    pub(super) fn pomodoro_preset(&mut self, preset: u8, cx: &mut Context<Self>) {
        let (focus, short, long) = match preset {
            1 => (50, 10, 20),
            2 => (15, 3, 10),
            _ => (25, 5, 15),
        };
        self.shared.update_settings(|settings| {
            settings.pomodoro_focus_min = focus;
            settings.pomodoro_short_min = short;
            settings.pomodoro_long_min = long;
        });
        self.shared
            .pomodoro
            .borrow_mut()
            .set_config(pomodoro_config(&self.shared.settings()));
        cx.notify();
    }

    pub(super) fn pomodoro_adjust_focus(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.shared.update_settings(|settings| {
            settings.pomodoro_focus_min =
                (settings.pomodoro_focus_min as i32 + delta).clamp(1, 180) as u32;
        });
        self.shared
            .pomodoro
            .borrow_mut()
            .set_config(pomodoro_config(&self.shared.settings()));
        cx.notify();
    }

    fn pomodoro_phase_label(phase: PomodoroPhase) -> &'static str {
        match phase {
            PomodoroPhase::Focus => t("专注"),
            PomodoroPhase::ShortBreak => t("短休息"),
            PomodoroPhase::LongBreak => t("长休息"),
        }
    }

    /// Status-bar countdown, shown whenever the timer is running
    /// or mid-phase; click opens the pomodoro panel.
    pub(super) fn pomodoro_status_label(&self, cx: &App) -> Option<String> {
        if !self.feature("pomodoro", cx) {
            return None;
        }
        let pomo = self.shared.pomodoro.borrow();
        if !pomo.running && pomo.completed_focus == 0 && pomo.phase == PomodoroPhase::Focus {
            return None;
        }
        Some(format!(
            "{} {}",
            Self::pomodoro_phase_label(pomo.phase),
            pomo.remaining_label()
        ))
    }

    pub(super) fn pomodoro_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.pomodoro_open {
            return None;
        }
        // No modal backdrop (see render): the card floats over
        // the editor and the editor stays usable underneath.
        // Drag offset from the card header still applies.
        let (dx, dy) = self
            .dialog_offsets
            .get("pomodoro")
            .copied()
            .unwrap_or((0., 0.));
        Some(
            self.slide_motion(
                ("pomodoro-float", self.pomodoro_float_seq as usize),
                div()
                    .absolute()
                    .top(px(64. + dy))
                    .right(px(16. - dx))
                    .w(px(320.))
                    .child(self.pomodoro_card(true, cx)),
                cx,
            )
            .into_any_element(),
        )
    }

    fn pomodoro_card(&self, floating: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pomo = self.shared.pomodoro.borrow().clone();
        let today_stat = self.shared.writing_stats.borrow().stat(self.today());
        let button =
            |id: &'static str, label: &'static str, command: Command, cx: &mut Context<Self>| {
                Button::new(id).small().label(label).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.dispatch(command.clone(), window, cx);
                    },
                ))
            };
        v_flex()
            .w_full()
            .gap_3()
            .p_4()
            .rounded(px(design::radius::PANEL))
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
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            this.dispatch(
                                Command::DialogDragBegin(
                                    "pomodoro",
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                ),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Timer).small())
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(t("番茄钟")),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("pomodoro-float")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit_assets::IconName::PictureInPicture2)
                            .selected(floating)
                            .tooltip(if floating {
                                t("回到工作区")
                            } else {
                                t("悬浮")
                            })
                            .accessibility_label(t("番茄钟悬浮开关"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::PomodoroFloatToggle, window, cx);
                            })),
                    )
                    .children(floating.then(|| {
                        Button::new("pomodoro-close")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit_assets::IconName::Close)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ClosePomodoro, window, cx);
                            }))
                    })),
            )
            .child({
                // Ring progress (14px stroke) around the countdown:
                // the old 6px bar was nearly invisible, especially
                // floating over the document.
                let progress = pomo.progress().clamp(0., 1.);
                let track = cx.theme().muted;
                let arc = cx.theme().primary;
                div()
                    .relative()
                    .w(px(176.))
                    .h(px(176.))
                    .mx_auto()
                    .child(
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let centre = gpui::point(
                                    bounds.origin.x + bounds.size.width / 2.,
                                    bounds.origin.y + bounds.size.height / 2.,
                                );
                                let radius = bounds.size.width.as_f32() / 2. - 10.;
                                let ring =
                                    |window: &mut gpui::Window,
                                     fraction: f32,
                                     color: gpui::Hsla| {
                                        if fraction <= 0. {
                                            return;
                                        }
                                        let steps = ((fraction * 96.) as usize).max(2);
                                        let mut builder = gpui::PathBuilder::stroke(px(14.));
                                        for step in 0..=steps {
                                            let angle = -std::f32::consts::FRAC_PI_2
                                                + fraction * std::f32::consts::TAU * step as f32
                                                    / steps as f32;
                                            let point = gpui::point(
                                                centre.x + px(radius * angle.cos()),
                                                centre.y + px(radius * angle.sin()),
                                            );
                                            if step == 0 {
                                                builder.move_to(point);
                                            } else {
                                                builder.line_to(point);
                                            }
                                        }
                                        if let Ok(path) = builder.build() {
                                            window.paint_path(path, color);
                                        }
                                    };
                                ring(window, 1., track);
                                ring(window, progress, arc);
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_size(px(40.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(pomo.remaining_label()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(Self::pomodoro_phase_label(pomo.phase)),
                            ),
                    )
            })
            .child(
                div()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "{phase} · 本轮已完成 {done} 个专注 · 今天 {today} 个",
                        &[
                            ("phase", Self::pomodoro_phase_label(pomo.phase).to_owned()),
                            ("done", pomo.completed_focus.to_string()),
                            ("today", today_stat.pomodoros.to_string()),
                        ],
                    )),
            )
            .child(
                // Thick linear bar under the ring too: readable at
                // a glance from across the desk.
                div().h(px(12.)).rounded_full().bg(cx.theme().muted).child(
                    div()
                        .h_full()
                        .w(gpui::relative(pomo.progress().clamp(0.02, 1.)))
                        .rounded_full()
                        .bg(cx.theme().primary),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_center()
                    .child(button(
                        "pomodoro-toggle",
                        if pomo.running {
                            t("暂停")
                        } else if pomo.phase == PomodoroPhase::Focus {
                            t("开始专注")
                        } else {
                            t("继续休息")
                        },
                        Command::PomodoroToggle,
                        cx,
                    ))
                    .child(button(
                        "pomodoro-skip",
                        t("跳过这一段"),
                        Command::PomodoroSkip,
                        cx,
                    ))
                    .child(button(
                        "pomodoro-reset",
                        t("重置"),
                        Command::PomodoroReset,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(
                                "专注 {focus} 分钟",
                                &[("focus", pomo.config.focus_min.to_string())],
                            )),
                    )
                    .child(button(
                        "pomodoro-focus-minus",
                        "−5",
                        Command::PomodoroAdjustFocus(-5),
                        cx,
                    ))
                    .child(button(
                        "pomodoro-focus-plus",
                        "+5",
                        Command::PomodoroAdjustFocus(5),
                        cx,
                    ))
                    .child(button(
                        "pomodoro-preset-25",
                        "25/5",
                        Command::PomodoroPreset(0),
                        cx,
                    ))
                    .child(button(
                        "pomodoro-preset-50",
                        "50/10",
                        Command::PomodoroPreset(1),
                        cx,
                    ))
                    .child(button(
                        "pomodoro-preset-15",
                        "15/3",
                        Command::PomodoroPreset(2),
                        cx,
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("完成的专注记到日历热力图里")),
            )
            .into_any_element()
    }

    // ---- Web clipping ----

    pub(super) fn open_web_clip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Prefill from the clipboard when it holds a URL — the
        // usual flow is copy link in the browser, come here, clip.
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
            && let Some(url) = validate_clip_url(&text)
        {
            self.clip_url_input.update(cx, |input, cx| {
                input.set_value(url, window, cx);
            });
            self.clip_mode = 0;
        }
        self.clip_open = true;
        self.clip_note.clear();
        self.clip_url_input
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Paste tab: pull the system clipboard (article copied in
    /// the user's own browser, where they are already logged
    /// in) into the paste box. Nothing is fetched.
    pub(super) fn clip_paste_from_clipboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cx.read_from_clipboard().and_then(|item| item.text()) {
            Some(text) if !text.trim().is_empty() => {
                if let Some(url) = validate_clip_url(&text) {
                    self.clip_url_input
                        .update(cx, |input, cx| input.set_value(url, window, cx));
                    self.clip_note =
                        t("剪贴板里是网址，已填到上面；切回「粘贴网址」点剪藏，或继续粘贴全文。")
                            .to_owned();
                } else {
                    self.clip_paste_input
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                    self.clip_note = t("已把剪贴板内容填进来，检查后点「保存剪藏」。").to_owned();
                }
            }
            _ => {
                self.clip_note =
                    t("剪贴板里没有文字。先在浏览器里选中文章复制，再点这个按钮。").to_owned();
            }
        }
        cx.notify();
    }

    pub(super) fn confirm_web_clip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clip_mode == 1 {
            self.confirm_web_clip_paste(window, cx);
            return;
        }
        let raw = self.clip_url_input.read(cx).value().to_string();
        let Some(url) = validate_clip_url(&raw) else {
            self.clip_note =
                t("没找到可剪藏的网址：粘贴 https://… 链接、分享文本，或直接粘贴域名开头的地址")
                    .to_owned();
            cx.notify();
            return;
        };
        if self.clip_running {
            self.report(t("正在剪藏，等它完成再点"), cx);
            return;
        }
        self.clip_running = true;
        self.clip_note.clear();
        self.report(tf("正在剪藏 {url}…", &[("url", url.clone())]), cx);
        cx.spawn_in(window, async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let (final_url, html) =
                        eirvan_sync::fetch_web_page_final(&url).map_err(|e| e.to_string())?;
                    let mut page = html_to_markdown(&html, &final_url);
                    let url = final_url;
                    let blocked = clip_blocked_reason(&html, &page.markdown);
                    // Download body images into a local assets
                    // folder next to the clip: GPUI cannot fetch
                    // http images, so remote references rendered
                    // as alt text / broken icons. Failures become
                    // a clean link placeholder, never raw syntax.
                    let mut images: Vec<(String, Vec<u8>)> = Vec::new();
                    if blocked.is_none() {
                        let mut map: Vec<(String, Option<String>)> = Vec::new();
                        for (n, image_url) in
                            clip_remote_images(&page.markdown).into_iter().take(40).enumerate()
                        {
                            match eirvan_sync::fetch_clip_image(&image_url, &url) {
                                Ok((bytes, content_type)) => {
                                    let name = clip_image_name(&image_url, &content_type, n);
                                    map.push((image_url, Some(format!("assets/{name}"))));
                                    images.push((name, bytes));
                                }
                                Err(_) => map.push((image_url, None)),
                            }
                        }
                        if !map.is_empty() {
                            page.markdown = rewrite_clip_images(&page.markdown, &map);
                        }
                    }
                    Ok::<(
                        String,
                        ClippedPage,
                        Option<&'static str>,
                        Vec<(String, Vec<u8>)>,
                    ), String>((url.clone(), page, blocked, images))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.clip_running = false;
                if !this.clip_open {
                    // Dialog closed while fetching: do not save
                    // and pop the clip open out of nowhere.
                    return;
                }
                match fetched {
                    Ok((url, page, blocked, images)) => {
                        if let Some(reason) = blocked {
                            // Login/paywall/captcha shell: do not
                            // save junk; switch to the paste tab
                            // and say exactly what to do instead.
                            this.clip_mode = 1;
                            this.clip_note = tf(
                                "{reason}。可以这样剪：在你自己的浏览器里打开这篇（登录状态在浏览器里），选中全文复制，回来点「从剪贴板填入」，再保存。EIRVAN 不存你的账号密码，也不绕付费墙。",
                                &[("reason", t(reason).to_owned())],
                            );
                            cx.notify();
                        } else if let Some(path) = this.save_clip(&url, &page, &images, cx) {
                            this.dispatch(Command::OpenTreeFile(path), window, cx);
                        }
                    }
                    Err(error) => {
                        this.clip_mode = 1;
                        this.clip_note = tf(
                            "直接抓取失败：{error}。可以改用粘贴：在浏览器里选中全文复制，回来点「从剪贴板填入」，再保存。",
                            &[("error", error)],
                        );
                        cx.notify();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn confirm_web_clip_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pasted = self.clip_paste_input.read(cx).value().to_string();
        // Pasted just a link (or share text with a link) into the
        // full-text tab: fetch the article instead of saving the
        // link's title line as the whole clip.
        if pasted.chars().count() < 300
            && let Some(url) = validate_clip_url(&pasted)
        {
            self.clip_mode = 0;
            self.clip_url_input.update(cx, |input, cx| {
                input.set_value(url, window, cx);
            });
            self.confirm_web_clip(window, cx);
            return;
        }
        if pasted.trim().is_empty() {
            self.clip_note = t(
                "先粘贴文章内容：浏览器里选中全文复制，回来点「从剪贴板填入」，或直接粘贴到框里。",
            )
            .to_owned();
            cx.notify();
            return;
        }
        let source = validate_clip_url(&self.clip_url_input.read(cx).value()).unwrap_or_default();
        let page = clip_from_pasted(&pasted, &source);
        if page.markdown.trim().is_empty() {
            self.clip_note = t("粘贴的内容里没找到正文，检查一下复制的是不是文章全文。").to_owned();
            cx.notify();
            return;
        }
        if let Some(path) = self.save_clip(&source, &page, &[], cx) {
            self.dispatch(Command::OpenTreeFile(path), window, cx);
        }
    }

    fn save_clip(
        &mut self,
        url: &str,
        page: &ClippedPage,
        images: &[(String, Vec<u8>)],
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        if page.markdown.trim().is_empty() {
            self.clip_mode = 1;
            self.clip_note = t(
                "这个网页没抓到正文（可能要靠 JavaScript 渲染，或要登录）。改用粘贴：在浏览器里选中全文复制，回来点「从剪贴板填入」。",
            )
            .to_owned();
            cx.notify();
            return None;
        }
        let directory = self
            .vault
            .clone()
            .map(|vault| vault.join("剪藏"))
            .or_else(|| {
                self.tab()
                    .session
                    .path()
                    .and_then(|path| path.parent().map(|p| p.to_owned()))
            })
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        if directory.as_os_str().is_empty() {
            self.clip_mode = 1;
            self.clip_note = t("找不到保存位置：先打开一个仓库或一篇笔记，再剪藏。").to_owned();
            cx.notify();
            return None;
        }
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.report(
                tf("剪藏保存失败：{error}", &[("error", error.to_string())]),
                cx,
            );
            return None;
        }
        let today = self.today();
        let base_name = clip_file_name(&page.title, url, today);
        let base_stem = base_name.trim_end_matches(".md").to_owned();
        let mut path = directory.join(&base_name);
        let mut suffix = 2;
        while path.exists() {
            // Keep the original stem: re-deriving it from the
            // suffixed path produced `title-2-3-4.md`.
            path = directory.join(format!("{base_stem}-{suffix}.md"));
            suffix += 1;
        }
        // Downloaded clip images land in assets/ beside the
        // note; the Markdown references them relatively.
        if !images.is_empty() {
            let assets = directory.join("assets");
            if std::fs::create_dir_all(&assets).is_ok() {
                for (name, bytes) in images {
                    let _ = std::fs::write(assets.join(name), bytes);
                }
            }
        }
        match std::fs::write(&path, clip_note(page, url, today)) {
            Ok(()) => {
                self.clip_open = false;
                self.clip_note.clear();
                if self.vault.is_some() {
                    self.refresh_tree(cx);
                }
                self.report(
                    tf("已剪藏到 {path}", &[("path", path.display().to_string())]),
                    cx,
                );
                // Caller opens the clip so the user sees what landed.
                Some(path)
            }
            Err(error) => {
                self.report(
                    tf("剪藏保存失败：{error}", &[("error", error.to_string())]),
                    cx,
                );
                None
            }
        }
    }

    pub(super) fn web_clip_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.clip_open {
            return None;
        }
        let paste = self.clip_mode == 1;
        Some(
            self.dialog_overlay(
                t("网页剪藏"),
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("clip-mode-url")
                                    .small()
                                    .selected(!paste)
                                    .label(t("粘贴网址"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::WebClipMode(0), window, cx);
                                    })),
                            )
                            .child(
                                Button::new("clip-mode-paste")
                                    .small()
                                    .selected(paste)
                                    .label(t("粘贴全文"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::WebClipMode(1), window, cx);
                                    })),
                            ),
                    )
                    .when(!paste, |this| {
                        this.child(self.input_menu_wrap(
                            "clip-url",
                            Input::new(&self.clip_url_input).cleanable(true),
                            cx,
                        ))
                    })
                    .when(paste, |this| {
                        this.child(self.input_menu_wrap(
                            "clip-url",
                            Input::new(&self.clip_url_input).cleanable(true),
                            cx,
                        ))
                        .child(div().h(px(160.)).child(self.input_menu_wrap(
                            "clip-paste",
                            Textarea::new(&self.clip_paste_input).h_full(),
                            cx,
                        )))
                        .child(
                            h_flex().child(
                                Button::new("clip-paste-clipboard")
                                    .small()
                                    .flex_none()
                                    .label(t("从剪贴板填入"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::WebClipPasteClipboard, window, cx);
                                    })),
                            ),
                        )
                    })
                    .when(!self.clip_note.is_empty(), |this| {
                        this.child(div().text_sm().child(self.clip_note.clone()))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("clip-cancel")
                                    .ghost()
                                    .small()
                                    .label(t("取消"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::CloseWebClip, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("clip-confirm")
                                    .primary()
                                    .small()
                                    .label(if self.clip_running {
                                        t("剪藏中…")
                                    } else if paste {
                                        t("保存剪藏")
                                    } else {
                                        t("剪藏")
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::ConfirmWebClip, window, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
                cx,
            ),
        )
    }

    // ---- Calendar + heatmap ----

    pub(super) fn open_calendar(&mut self, cx: &mut Context<Self>) {
        let today = self.today();
        let (year, month, _) = civil_from_days(today);
        // Estimates for days before tracking: vault notes by mtime
        // day, words counted once here (open-time scan, capped).
        let mut estimates: BTreeMap<i64, u64> = BTreeMap::new();
        let (notes, truncated, skipped_encrypted) = self.scan_notes();
        for note in &notes {
            if let Ok(meta) = std::fs::metadata(&note.path)
                && let Ok(modified) = meta.modified()
            {
                let secs = modified
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let day = local_day(secs, local_utc_offset_secs());
                if let Some(text) = self.note_text(&note.path) {
                    let (_, words) = eirvan_document::word_count(&text);
                    *estimates.entry(day).or_default() += words as u64;
                }
            }
        }
        let stats = self
            .shared
            .writing_stats
            .borrow()
            .with_estimates(&estimates);
        let mut note = String::new();
        if truncated {
            note.push_str(t("仓库笔记超过 1000 篇，只统计了前 1000 篇。"));
        }
        if skipped_encrypted {
            note.push_str(t("加密文件夹里的笔记不参与统计。"));
        }
        self.calendar = Some(CalendarState {
            year,
            month,
            selected: today,
            hover: None,
            stats,
            note,
        });
        cx.notify();
    }

    pub(super) fn calendar_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.calendar.as_ref()?;
        let today = self.today();
        let focus_day = state.hover.unwrap_or(state.selected);
        let focus_stat = state.stats.stat(focus_day);
        let today_key = format_date(today);
        let max_words = state
            .stats
            .days
            .iter()
            .filter(|(date, _)| date.as_str() <= today_key.as_str())
            .map(|(_, day)| day.words)
            .max()
            .unwrap_or(0);
        let heat_color = |level: u8, cx: &mut Context<Self>| match level {
            0 => cx.theme().muted.opacity(0.55),
            1 => cx.theme().primary.opacity(0.25),
            2 => cx.theme().primary.opacity(0.45),
            3 => cx.theme().primary.opacity(0.7),
            _ => cx.theme().primary,
        };
        // Card + heatmap geometry: the heatmap spans the full
        // card width, cells sized to fill it (53 week columns).
        let card_w = (self.viewport_w - 32.).clamp(300., 1080.);
        let heat_gap = 3.;
        // Cell shrinks to fit (see heatmap_cell_px): the old
        // 9px floor needed ~663px inside a 360px-minimum card.
        let cell = heatmap_cell_px(card_w - 32.);
        let month_cell = ((card_w - 32. - 24.) / 7.).clamp(32., 46.);
        // Month calendar (left, roomy cells).
        let mut month_rows = v_flex().gap_1();
        month_rows = month_rows.child(
            h_flex().gap_1().children(
                [
                    t("一"),
                    t("二"),
                    t("三"),
                    t("四"),
                    t("五"),
                    t("六"),
                    t("日"),
                ]
                .into_iter()
                .map(|label| {
                    div()
                        .w(px(month_cell))
                        .text_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label)
                }),
            ),
        );
        for week in month_grid(state.year, state.month) {
            let mut row = h_flex().gap_1();
            for cell_day in week {
                row = match cell_day {
                    None => row.child(div().w(px(month_cell)).h(px(40.))),
                    Some(day) => {
                        let (_, _, day_no) = civil_from_days(day);
                        let stat = state.stats.stat(day);
                        let level = heat_level(stat.words, max_words);
                        let selected = day == state.selected;
                        row.child(
                            div()
                                .id(("calendar-day", day as usize))
                                .w(px(month_cell))
                                .h(px(40.))
                                .rounded(px(design::radius::ROW))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_base()
                                .bg(heat_color(level, cx))
                                .when(selected, |this| {
                                    this.border_2().border_color(cx.theme().primary)
                                })
                                .when(day == today, |this| {
                                    this.font_weight(gpui::FontWeight::BOLD)
                                })
                                .tooltip({
                                    let tip = tf(
                                        "{date} · {words} 字 · {pomos} 个番茄",
                                        &[
                                            ("date", format_date(day)),
                                            ("words", stat.words.to_string()),
                                            ("pomos", stat.pomodoros.to_string()),
                                        ],
                                    );
                                    move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    }
                                })
                                .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                    this.dispatch(
                                        Command::CalendarHover(hovered.then_some(day)),
                                        window,
                                        cx,
                                    );
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |this, _: &gpui::MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.dispatch(Command::CalendarSelect(day), window, cx);
                                        },
                                    ),
                                )
                                .child(day_no.to_string()),
                        )
                    }
                };
            }
            month_rows = month_rows.child(row);
        }
        // Stats tiles (right of the month, filling the space the
        // old layout left blank).
        // Tiles follow the month on screen, not always today.
        let month_prefix = format!("{:04}-{:02}-", state.year, state.month);
        let month_words: u64 = state
            .stats
            .days
            .iter()
            .filter(|(date, _)| date.starts_with(&month_prefix))
            .map(|(_, day)| day.words)
            .sum();
        let active_days = state
            .stats
            .days
            .iter()
            .filter(|(date, day)| date.as_str() <= today_key.as_str() && day.words > 0)
            .count();
        let recorded = self.shared.writing_stats.borrow();
        let tiles: Vec<(String, String)> = vec![
            (recorded.total_words().to_string(), t("累计字数").to_owned()),
            (
                recorded.streak(today).to_string(),
                t("连续写作（天）").to_owned(),
            ),
            (
                recorded.stat(today).words.to_string(),
                t("今天字数").to_owned(),
            ),
            (
                recorded.stat(today).pomodoros.to_string(),
                t("今天番茄").to_owned(),
            ),
            (
                month_words.to_string(),
                tf("{month}月字数", &[("month", state.month.to_string())]),
            ),
            (active_days.to_string(), t("写作天数").to_owned()),
            (max_words.to_string(), t("单日最高").to_owned()),
        ];
        drop(recorded);
        let mut tile_grid = v_flex().gap_2().flex_1().min_w_0();
        for chunk in tiles.chunks(3) {
            let mut row = h_flex().gap_2();
            for (value, label) in chunk {
                row = row.child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .p_3()
                        .rounded(px(design::radius::CARD))
                        .bg(cx.theme().muted.opacity(0.45))
                        .child(
                            div()
                                .text_xl()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(value.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(label.clone()),
                        ),
                );
            }
            tile_grid = tile_grid.child(row);
        }
        // Full-width heatmap: month labels, weekday labels, cells.
        let columns = heatmap_columns(today, 53);
        let mut month_labels = h_flex().gap(px(heat_gap)).pl(px(30.));
        let mut last_month = 0u32;
        for column in &columns {
            let (_, column_month, _) = civil_from_days(column[0]);
            let label = if column_month != last_month {
                last_month = column_month;
                tf("{month}月", &[("month", column_month.to_string())])
            } else {
                String::new()
            };
            month_labels = month_labels.child(
                div()
                    .w(px(cell))
                    .flex_none()
                    .text_xs()
                    .whitespace_nowrap()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            );
        }
        let weekday_labels = v_flex().gap(px(heat_gap)).w(px(26.)).flex_none().children(
            [t("一"), "", t("三"), "", t("五"), "", t("日")]
                .into_iter()
                .map(|label| {
                    div()
                        .h(px(cell))
                        .flex()
                        .items_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label)
                }),
        );
        let mut heat = h_flex().gap(px(heat_gap));
        for (week_index, column) in columns.iter().enumerate() {
            let mut col = v_flex().gap(px(heat_gap));
            for day in column {
                let day = *day;
                let stat = state.stats.stat(day);
                let level = if day > today {
                    0
                } else {
                    heat_level(stat.words, max_words)
                };
                col = col.child(
                    div()
                        .id((
                            "heatmap-cell",
                            (week_index * 7 + day.rem_euclid(7) as usize),
                        ))
                        .w(px(cell))
                        .h(px(cell))
                        .flex_none()
                        .rounded(px((cell * 0.28).max(2.)))
                        .bg(heat_color(level, cx))
                        .when(day == state.selected, |this| {
                            this.border_1().border_color(cx.theme().foreground)
                        })
                        .tooltip({
                            let tip = tf(
                                "{date} · {words} 字 · {pomos} 个番茄",
                                &[
                                    ("date", format_date(day)),
                                    ("words", stat.words.to_string()),
                                    ("pomos", stat.pomodoros.to_string()),
                                ],
                            );
                            move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            }
                        })
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            this.dispatch(
                                Command::CalendarHover(hovered.then_some(day)),
                                window,
                                cx,
                            );
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.dispatch(Command::CalendarSelect(day), window, cx);
                            }),
                        ),
                );
            }
            heat = heat.child(col);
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
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::CloseCalendar, window, cx);
                    }),
                )
                .child(
                    v_flex()
                        .id("calendar-card")
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .w(px(card_w))
                        .max_h(px((self.viewport_h - 32.).clamp(420., 820.)))
                        .overflow_y_scroll()
                        .gap_3()
                        .p_4()
                        .rounded(px(design::radius::PANEL))
                        .border_1()
                        .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                        .bg(cx.theme().popover)
                        .text_color(cx.theme().popover_foreground)
                        .shadow_lg()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        |this, event: &gpui::MouseDownEvent, window, cx| {
                                            this.dispatch(
                                                Command::DialogDragBegin(
                                                    "calendar",
                                                    event.position.x.as_f32(),
                                                    event.position.y.as_f32(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                                )
                                .child(
                                    gpui_component::Icon::new(
                                        gpui_kit_assets::IconName::CalendarDays,
                                    )
                                    .small(),
                                )
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(t("日历与写作热力图")),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("calendar-prev")
                                        .ghost()
                                        .xsmall()
                                        .label(t("上个月"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CalendarNav(-1), window, cx);
                                        })),
                                )
                                .child(div().text_sm().child(tf(
                                    "{year} 年 {month} 月",
                                    &[
                                        ("year", state.year.to_string()),
                                        ("month", state.month.to_string()),
                                    ],
                                )))
                                .child(
                                    Button::new("calendar-next")
                                        .ghost()
                                        .xsmall()
                                        .label(t("下个月"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CalendarNav(1), window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("calendar-today")
                                        .ghost()
                                        .xsmall()
                                        .label(t("回到今天"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(
                                                Command::CalendarSelect(this.today()),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("calendar-close")
                                        .ghost()
                                        .xsmall()
                                        .icon(gpui_kit_assets::IconName::Close)
                                        .tooltip(t("关闭"))
                                        .accessibility_label(t("关闭"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CloseCalendar, window, cx);
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_4()
                                .items_start()
                                .child(month_rows)
                                .child(tile_grid),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(t("最近一年写作热力图")),
                                        )
                                        .child(div().flex_1())
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(t("少")),
                                        )
                                        .children((0..=4).map(|level| {
                                            div()
                                                .w(px(cell))
                                                .h(px(cell))
                                                .rounded(px((cell * 0.28).max(2.)))
                                                .bg(heat_color(level, cx))
                                        }))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(t("多")),
                                        ),
                                )
                                .child(month_labels)
                                .child(h_flex().gap_1().child(weekday_labels).child(heat)),
                        )
                        .child(div().text_sm().child(tf(
                            "{date}：{words} 字 · {pomos} 个番茄",
                            &[
                                ("date", format_date(focus_day)),
                                ("words", focus_stat.words.to_string()),
                                ("pomos", focus_stat.pomodoros.to_string()),
                            ],
                        )))
                        .when(!state.note.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(state.note.clone()),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    // ---- Tags ----

    pub(super) fn open_tags(&mut self, cx: &mut Context<Self>) {
        let (notes, truncated, skipped_encrypted) = self.scan_notes();
        let mut texts: Vec<String> = Vec::new();
        if notes.is_empty() {
            // No vault: tags of open tabs still work.
            texts = self.tabs.iter().map(|tab| tab.session.text()).collect();
        } else {
            for note in &notes {
                if let Some(text) = self.note_text(&note.path) {
                    texts.push(text);
                }
            }
        }
        let tags = tag_counts(texts.iter().map(String::as_str));
        let mut note = String::new();
        if self.vault.is_none() {
            note.push_str(t("还没打开仓库，标签只统计已打开的标签页。"));
        }
        if truncated {
            note.push_str(t("仓库笔记超过 1000 篇，只统计了前 1000 篇。"));
        }
        if skipped_encrypted {
            note.push_str(t("加密文件夹里的笔记不参与统计。"));
        }
        self.tags_panel = Some(TagsState {
            tags,
            selected: None,
            notes: Vec::new(),
            note,
        });
        cx.notify();
    }

    pub(super) fn select_tag(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        let Some(tag) = tag else {
            if let Some(state) = &mut self.tags_panel {
                state.selected = None;
                state.notes.clear();
            }
            cx.notify();
            return;
        };
        let (notes, _, _) = self.scan_notes();
        let mut hits: Vec<(PathBuf, String)> = Vec::new();
        for note in &notes {
            if let Some(text) = self.note_text(&note.path)
                && has_tag(&text, &tag)
            {
                hits.push((note.path.clone(), note.rel.clone()));
            }
        }
        if notes.is_empty() {
            for tab in &self.tabs {
                if has_tag(&tab.session.text(), &tag)
                    && let Some(path) = tab.session.path().map(Path::to_owned)
                {
                    hits.push((path.clone(), tab.name()));
                }
            }
        }
        if let Some(state) = &mut self.tags_panel {
            state.selected = Some(tag);
            state.notes = hits;
        }
        cx.notify();
    }

    pub(super) fn insert_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.tag_input.read(cx).value().to_string();
        let tag = normalize_tag(&raw);
        if tag.is_empty() {
            self.report(t("先输入标签名，如 工作/周报"), cx);
            return;
        }
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.insert(format!("#{tag} "), window, cx);
        });
        self.tag_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.report(tf("已插入 #{tag}", &[("tag", tag)]), cx);
        // Refresh counts so the new tag shows immediately.
        self.open_tags(cx);
    }

    /// Tags <-> file search interop: jump into file search with
    /// the tag query and the 标签 scope already picked.
    pub(super) fn tag_search_in_files(
        &mut self,
        tag: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_search_scope = FileSearchScope::Tags;
        self.file_search.update(cx, |input, cx| {
            input.set_value(format!("#{tag}"), window, cx);
            input.focus(window, cx);
        });
        self.active_search = Some(SearchKind::File);
        self.tags_panel = None;
        cx.notify();
    }

    pub(super) fn tags_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.tags_panel.as_ref()?;
        let current_tags = parse_tags(&self.tab().session.text());
        let mut chips = h_flex().flex_wrap().gap_1();
        for (index, (tag, count)) in state.tags.iter().enumerate() {
            let selected = state.selected.as_deref() == Some(tag.as_str());
            let tag_name = tag.clone();
            chips = chips.child(
                Button::new(("tag-chip", index))
                    .ghost()
                    .xsmall()
                    .selected(selected)
                    .label(format!("#{tag} · {count}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            this.dispatch(Command::TagSelect(Some(tag_name.clone())), window, cx);
                        }),
                    ),
            );
        }
        let mut list = v_flex()
            .id("tag-notes")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (path, label)) in state.notes.iter().enumerate() {
            let target = path.clone();
            list = list.child(
                h_flex()
                    .id(("tag-note", index))
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.dispatch(Command::TagOpenNote(target.clone()), window, cx);
                        }),
                    )
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::FileText).small())
                    .child(div().flex_1().min_w_0().text_sm().child(label.clone())),
            );
        }
        Some(
            v_flex()
                .absolute()
                .top(px(64.))
                .right(px(16.))
                .w(px(420.))
                .max_h(px((self.viewport_h - 110.).max(260.)))
                .gap_3()
                .p_4()
                .rounded(px(design::radius::PANEL))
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
                        .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Tags).small())                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                                this.dispatch(
                                    Command::DialogDragBegin(
                                        "tags",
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
                                .child(t("标签")),
                        )
                        .child(div().flex_1())
                        .when_some(state.selected.clone(), |this, tag| {
                            this.child(
                                Button::new("tag-search-files")
                                    .ghost()
                                    .xsmall()
                                    .label(t("在文件搜索里找"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::TagSearchInFiles(tag.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                        })
                        .child(
                            Button::new("tags-close")
                                .ghost()
                                .xsmall()
                                .icon(gpui_kit_assets::IconName::Close)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CloseTags, window, cx);
                                })),
                        ),
                )
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t(
                    "正文里写 #标签 就能打标，#工作/周报 是嵌套标签（点 #工作 也能找到它）。点标签筛选带这个标签的笔记，点笔记打开。文件搜索里搜 #标签 或切到「标签」范围也能找。",
                )))
                .when(!current_tags.is_empty(), |this| {
                    this.child(div().text_xs().child(tf(
                        "当前文档：{tags}",
                        &[(
                            "tags",
                            current_tags
                                .iter()
                                .map(|tag| format!("#{tag}"))
                                .collect::<Vec<_>>()
                                .join(" "),
                        )],
                    )))
                })
                .child(if state.tags.is_empty() {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("还没有标签。在正文里写 #工作 这样的标记，这里就会出现。"))
                        .into_any_element()
                } else {
                    chips.into_any_element()
                })
                .when_some(state.selected.clone(), |this, tag| {
                    this.child(div().text_sm().child(tf(
                        "#{tag} · {count} 篇",
                        &[("tag", tag), ("count", state.notes.len().to_string())],
                    )))
                })
                .child(list)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&self.tag_input).cleanable(true)))
                        .child(
                            Button::new("tag-insert")
                                .small()
                                .label(t("插入到光标处"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::InsertTag, window, cx);
                                })),
                        ),
                )
                .when(!state.note.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(state.note.clone()),
                    )
                })
                .into_any_element(),
        )
    }

    // ---- Encrypted sharing ----

    pub(super) fn open_encrypted_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share_pw_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.share_pw2_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.share_dialog = Some(ShareState {
            mode: ShareMode::Create,
            path: None,
        });
        self.share_pw_input
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn open_share_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(window, cx, |this, path, window, cx| {
            this.share_pw_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            this.share_dialog = Some(ShareState {
                mode: ShareMode::Open,
                path: Some(path.to_owned()),
            });
            this.share_pw_input
                .clone()
                .update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        });
    }

    pub(super) fn confirm_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.share_dialog else {
            return;
        };
        let password = self.share_pw_input.read(cx).value().to_string();
        match state.mode {
            ShareMode::Create => {
                let confirm = self.share_pw2_input.read(cx).value().to_string();
                if password != confirm {
                    self.report(t("两次输入的口令不一致"), cx);
                    return;
                }
                let name = self.document_name();
                let content = self.tab().session.text().into_bytes();
                let bytes =
                    match eirvan_vault_crypto::share::encrypt_share(&name, &content, &password) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            self.report(error.to_string(), cx);
                            return;
                        }
                    };
                let directory = self
                    .tab()
                    .session
                    .path()
                    .and_then(|path| path.parent().map(|p| p.to_owned()))
                    .or_else(|| self.vault.clone())
                    .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                    .unwrap_or_default();
                let stem = name
                    .rsplit_once('.')
                    .map(|(stem, _)| stem.to_owned())
                    .unwrap_or_else(|| name.clone());
                let chosen = cx.prompt_for_new_path(
                    &directory,
                    Some(&format!(
                        "{stem}.{}",
                        eirvan_vault_crypto::share::SHARE_EXTENSION
                    )),
                );
                self.share_dialog = None;
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(path))) = chosen.await {
                        this.update_in(cx, |this, _, cx| match std::fs::write(&path, &bytes) {
                            Ok(()) => this.report(
                                tf(
                                    "已生成加密分享 {path}，把文件和口令分开告诉对方",
                                    &[("path", path.display().to_string())],
                                ),
                                cx,
                            ),
                            Err(error) => this.report(
                                tf("加密分享保存失败：{error}", &[("error", error.to_string())]),
                                cx,
                            ),
                        })
                        .ok();
                    }
                })
                .detach();
            }
            ShareMode::Open => {
                let Some(path) = state.path.clone() else {
                    return;
                };
                let bytes = match std::fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        self.report(tf("读取失败：{error}", &[("error", error.to_string())]), cx);
                        return;
                    }
                };
                match eirvan_vault_crypto::share::decrypt_share(&bytes, &password) {
                    Ok((name, content)) => {
                        self.share_dialog = None;
                        let text = String::from_utf8_lossy(&content).into_owned();
                        let mut session = Session::default();
                        session.set_text(&text);
                        // Name the tab after the shared document by
                        // parking it at a same-named path in the
                        // vault (not written until the user saves).
                        if let Some(vault) = &self.vault {
                            let safe = name.replace(['/', '\\'], " ");
                            let target = vault.join(safe);
                            // Never preset a path that already
                            // exists: saving would overwrite that
                            // note. Untitled + save-as instead.
                            if !target.exists() {
                                session.set_path(target);
                            }
                        }
                        self.push_tab(session, window, cx);
                        self.report(
                            tf(
                                "已打开加密分享「{name}」，保存前不会写到磁盘",
                                &[("name", name)],
                            ),
                            cx,
                        );
                    }
                    Err(error) => {
                        self.report(
                            tf(
                                "打不开：{error}（口令错误或文件已损坏）",
                                &[("error", error.to_string())],
                            ),
                            cx,
                        );
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn share_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.share_dialog.as_ref()?;
        let (title, body) = match state.mode {
            ShareMode::Create => (
                t("加密分享当前文档"),
                v_flex()
                    .gap_2()
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(tf(
                        "把「{name}」加密成一个 .eshare 文件发给别人，对方在 EIRVAN 里用口令打开。文件名和正文都加密；口令至少 8 位，忘了无法恢复，请把文件和口令分开告诉对方。",
                        &[("name", self.document_name())],
                    )))
                    .child(Input::new(&self.share_pw_input).cleanable(true))
                    .child(Input::new(&self.share_pw2_input).cleanable(true)),
            ),
            ShareMode::Open => (
                t("打开加密分享"),
                v_flex()
                    .gap_2()
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(tf(
                        "输入对方告诉你的口令打开 {path}。打开后是新标签页，保存前不会写到磁盘。",
                        &[(
                            "path",
                            state
                                .path
                                .as_ref()
                                .map(|path| path.display().to_string())
                                .unwrap_or_default(),
                        )],
                    )))
                    .child(Input::new(&self.share_pw_input).cleanable(true)),
            ),
        };
        Some(
            self.dialog_overlay(
                title,
                body.child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("share-cancel")
                                .ghost()
                                .small()
                                .label(t("取消"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CloseShare, window, cx);
                                })),
                        )
                        .child(
                            Button::new("share-confirm")
                                .primary()
                                .small()
                                .label(match state.mode {
                                    ShareMode::Create => t("生成加密分享…"),
                                    ShareMode::Open => t("打开"),
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::ConfirmShare, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
                cx,
            ),
        )
    }
}
