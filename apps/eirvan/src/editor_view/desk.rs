//! Desk tools: resource packs （资源包：离线词典/离线翻译可选
//! 下载）, draft box （草稿箱）, reading mode （阅读模式）,
//! font-size / line-height quick adjust （字号行距）, document
//! properties （文档属性）, batch operations （批量操作） and
//! quick phrases （快捷短语）. Pure logic lives in
//! `eirvan_document::desk`; every entry point funnels through
//! `Command` dispatch so the registry switches (`resource_packs`
//! / `draft_box` / `reading_mode` / `typography` /
//! `document_properties` / `batch_ops` / `quick_phrases`) gate
//! menu, ribbon, right-click, shortcuts, settings and tool
//! search alike. Closing an overlay (and leaving reading mode)
//! is exempt in dispatch so a remote switch can never trap.
//!
//! Boundaries stated in the guide: pack data is never bundled —
//! an undownloaded pack occupies nothing, downloads are size +
//! blake3 verified before they touch disk, and lookup/translation
//! run fully offline over installed packs only; drafts of
//! encrypted-folder documents are refused (no plaintext leak);
//! batch rename is all-or-nothing on name collisions; batch tag
//! edits open tabs in memory instead of overwriting unsaved work.

use super::*;
use eirvan_document::desk::{
    LookupHit, PackCatalogEntry, PackError, PackKind, ResourcePack, TYPOGRAPHY_PRESETS, append_tag,
    builtin_catalog, clamp_font_scale, clamp_line_height, draft_file_name, draft_preview,
    draft_title, expand_phrase, front_matter_field, lookup_word, merge_catalog, merged_phrases,
    mirror_download_url, normalize_tag, pack_bytes_match, parse_front_matter, parse_pack,
    parse_pack_catalog, plan_batch_rename, popup_translation, reading_minutes,
    set_front_matter_fields, translate_text, upsert_phrase, verify_pack_bytes,
};

#[derive(Default)]
pub(super) struct LookupState {
    hits: Vec<LookupHit>,
    translated: Option<String>,
    note: String,
}

/// WPS-style selection card: shown under the cursor after a
/// mouse selection when an installed pack knows the text.
/// Parsed installed packs + the installed-size key they were
/// parsed from.
pub(super) type PackCache = (Vec<(String, u64)>, Vec<ResourcePack>);

pub(super) struct TranslatePopup {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) source: String,
    pub(super) result: String,
    pub(super) note: String,
    /// Selection signature it was shown for; the same selection
    /// never re-pops after dismissal.
    pub(super) sig: (usize, usize, usize),
}

pub(super) struct DraftRow {
    path: PathBuf,
    title: String,
    preview: String,
    modified: Option<i64>,
    size: u64,
}

pub(super) struct DraftState {
    rows: Vec<DraftRow>,
    note: String,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local `HH:MM` from the same offset the calendar uses.
fn local_time_hm() -> String {
    let local = now_secs() + local_utc_offset_secs();
    let secs = local.rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3_600, (secs % 3_600) / 60)
}

/// Local `YYYYMMDD-HHMMSS` stamp for draft file names.
fn local_stamp() -> String {
    let days = (now_secs() + local_utc_offset_secs()).div_euclid(86_400);
    let date = eirvan_document::productivity::format_date(days).replace('-', "");
    format!("{date}-{}", local_time_hm().replace(':', ""))
}

fn pack_error_text(error: PackError) -> &'static str {
    match error {
        PackError::TooLarge => t("资源包太大了，已拒绝"),
        PackError::BadCatalog => t("资源包目录损坏，已忽略"),
        PackError::BadPack => t("资源包文件损坏，删掉重新下载试试"),
        PackError::SizeMismatch => t("资源包大小对不上，已拒绝（可能下载不完整）"),
        PackError::HashMismatch => t("资源包哈希校验没通过，已拒绝（文件可能被改过）"),
        PackError::IdMismatch => t("下载到的不是目录里说的那个资源包，已拒绝"),
    }
}

impl EditorView {
    // ---- shared helpers ----

    /// Inserts text at the cursor of the active editing surface
    /// (preview focus paragraph while it holds the caret, else
    /// the source editor), replacing any selection.
    pub(super) fn desk_insert_text(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.folder_active {
            self.report(t("先打开一个文档再插入"), cx);
            return;
        }
        if self.tab().preview_editing.is_some() {
            let editor = self.block_editor.clone();
            editor.update(cx, |editor, cx| {
                editor.insert(text.to_owned(), window, cx);
                editor.focus(window, cx);
            });
            let value = self.block_editor.read(cx).value().to_string();
            self.apply_block_edit(&value, window, cx);
        } else {
            let editor = self.tab().editor.clone();
            editor.update(cx, |editor, cx| {
                editor.insert(text.to_owned(), window, cx);
                if self.tab().mode == Mode::Source {
                    editor.focus(window, cx);
                }
            });
        }
        cx.notify();
    }

    fn desk_today(&self) -> String {
        eirvan_document::productivity::format_date(self.today())
    }

    // ---- 资源包 ----

    fn packs_dir() -> PathBuf {
        eirvan_settings::user_data_dir().join("resource-packs")
    }

    fn pack_path(entry: &PackCatalogEntry) -> PathBuf {
        Self::packs_dir().join(format!("{}.json", entry.id))
    }

    /// Installed pack bytes on disk, if any (size only — parsing
    /// and hash checks happen on demand, never per frame).
    fn pack_installed_size(entry: &PackCatalogEntry) -> Option<u64> {
        std::fs::metadata(Self::pack_path(entry))
            .ok()
            .map(|meta| meta.len())
    }

    /// All installed packs, parsed. Corrupt files are skipped
    /// (settings 校验 reports them; lookup must not crash).
    fn installed_packs(&self) -> Vec<ResourcePack> {
        let mut packs = Vec::new();
        for entry in &self.pack_catalog {
            if let Ok(bytes) = std::fs::read(Self::pack_path(entry))
                && let Ok(pack) = parse_pack(&bytes)
                && pack.id == entry.id
            {
                packs.push(pack);
            }
        }
        packs
    }

    /// Installed packs, parsed once and cached by installed
    /// file sizes (download/delete changes a size and the cache
    /// rebuilds). The selection card runs on mouse-up, so it
    /// must not re-parse JSON per click.
    fn installed_packs_cached(&mut self) -> Vec<ResourcePack> {
        self.ensure_catalogs();
        let key: Vec<(String, u64)> = self
            .pack_catalog
            .iter()
            .filter_map(|entry| {
                Self::pack_installed_size(entry).map(|size| (entry.id.clone(), size))
            })
            .collect();
        if let Some((cached_key, packs)) = &self.pack_cache
            && *cached_key == key
        {
            return packs.clone();
        }
        let packs = self.installed_packs();
        self.pack_cache = Some((key, packs.clone()));
        packs
    }

    /// Mouse-up selection hook (root handler): pop the offline
    /// translation card under the cursor. Quiet when the
    /// setting is off, no pack is installed (the guide/settings
    ///引导安装 instead of nagging per selection), the pack does
    /// not know the text, a tool dialog/settings is open, or
    /// this exact selection already popped once.
    pub(super) fn maybe_translate_popup(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.folder_active
            || self.settings_open
            || self.lookup_state.is_some()
            || self.packs_open
            || !self.shared.settings().translate_popup_enabled
            || !self.feature("resource_packs", cx)
        {
            return;
        }
        let selected = self.selected_text_for_clipboard(cx);
        let text = selected.trim().to_owned();
        if text.is_empty() || text.chars().count() > 120 {
            if self.translate_popup.is_some() {
                self.translate_popup = None;
                cx.notify();
            }
            return;
        }
        let sig = self.selection_signature(cx);
        if self
            .translate_popup
            .as_ref()
            .is_some_and(|popup| popup.sig == sig)
            || self.translate_popup_dismissed == Some(sig)
        {
            return;
        }
        let packs = self.installed_packs_cached();
        if packs.is_empty() {
            return;
        }
        let Some((result, note)) = popup_translation(&packs, &text) else {
            return;
        };
        self.translate_popup = Some(TranslatePopup {
            x,
            y,
            source: text,
            result,
            note,
            sig,
        });
        cx.notify();
    }

    /// The selection card itself: opaque frosted, clamped into
    /// the window, click-outside/Esc/selection-change closes,
    /// 详情 opens the full lookup panel.
    pub(super) fn translate_popup_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let popup = self.translate_popup.as_ref()?;
        let width = 300_f32.min((self.viewport_w - 24.).max(220.));
        let left = popup.x.min((self.viewport_w - width - 12.).max(8.));
        let top = (popup.y + 18.).min((self.viewport_h - 170.).max(8.));
        Some(
            v_flex()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .gap_1()
                .p_3()
                .rounded(px(design::radius::PANEL))
                .border_1()
                .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                // Opaque flat frosted, no gradient.
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_lg()
                .occlude()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            gpui_component::Icon::new(gpui_kit_assets::IconName::Languages)
                                .small()
                                .when_some(
                                    super::dialog_chrome::colorful_tint(t("查词 / 翻译")),
                                    |this, color| this.text_color(color),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(popup.source.clone()),
                        )
                        .when(!popup.note.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(popup.note.clone()),
                            )
                        })
                        .child(
                            Button::new("translate-popup-close")
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Close)
                                .tooltip(t("关闭"))
                                .accessibility_label(t("关闭"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CloseTranslatePopup, window, cx);
                                })),
                        ),
                )
                .child(div().text_sm().child(popup.result.clone()))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("translate-popup-detail")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("详情"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::TranslatePopupDetail, window, cx);
                                })),
                        )
                        .child(
                            Button::new("translate-popup-copy")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("复制结果"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::TranslatePopupCopy, window, cx);
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("translate-popup-off")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("不再自动弹"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::ToggleTranslatePopup, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn open_resource_packs(&mut self, cx: &mut Context<Self>) {
        self.ensure_catalogs();
        self.packs_open = true;
        cx.notify();
    }

    /// Pulls the online catalog (signed-manifest URL first, then
    /// the dual-source mirrors) and merges it over the built-in
    /// metadata; failures keep the built-in catalog and say so.
    pub(super) fn refresh_pack_catalog(&mut self, cx: &mut Context<Self>) {
        let mut urls: Vec<String> = Vec::new();
        if let Some(url) = self
            .shared
            .online
            .read(cx)
            .config("resource_packs_url")
            .map(str::to_owned)
            && eirvan_update::endpoint_ok(&url)
        {
            urls.push(url);
        }
        urls.extend(
            eirvan_document::desk::PACK_CATALOG_URLS
                .iter()
                .map(|url| url.to_string()),
        );
        self.pack_note = t("正在拉取在线资源包目录…").to_owned();
        cx.notify();
        let fetch = cx.background_spawn(async move {
            let mut last = String::new();
            for url in &urls {
                match eirvan_update::http_get(url, eirvan_document::desk::MAX_CATALOG_BYTES as u64)
                {
                    Ok(bytes) => return Ok(bytes),
                    Err(error) => last = error.to_string(),
                }
            }
            Err(last)
        });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(bytes) => {
                        let parsed = std::str::from_utf8(&bytes)
                            .map_err(|_| PackError::BadCatalog)
                            .and_then(parse_pack_catalog);
                        match parsed {
                            Ok(catalog) => {
                                let count = catalog.packs.len();
                                this.pack_catalog = merge_catalog(builtin_catalog(), catalog.packs);
                                this.pack_note = tf(
                                    "在线目录已更新：共 {count} 个资源包",
                                    &[("count", count.to_string())],
                                );
                            }
                            Err(error) => {
                                this.pack_note = pack_error_text(error).to_owned();
                            }
                        }
                    }
                    Err(error) => {
                        this.pack_note = tf(
                            "在线目录拉取失败（{error}），继续用内置目录",
                            &[("error", error)],
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Downloads one pack in the background, verifies size +
    /// blake3 + identity, and only then writes it to disk
    /// (temp file + rename, so a crash never leaves half a pack).
    pub(super) fn download_pack(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self
            .pack_catalog
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        if self.pack_busy.is_some() {
            self.report(t("已有资源包在下载，等它完成再点"), cx);
            return;
        }
        self.pack_busy = Some(entry.id.clone());
        self.pack_note = tf(
            "正在下载「{name}」（{size}）并校验…",
            &[
                ("name", entry.name.clone()),
                ("size", format_size(entry.size_bytes)),
            ],
        );
        cx.notify();
        let mut urls = vec![entry.download_url.clone()];
        if let Some(mirror) = mirror_download_url(&entry.download_url) {
            urls.push(mirror);
        }
        let fetch = cx.background_spawn(async move {
            let mut last = String::new();
            for url in &urls {
                match eirvan_update::http_get(url, eirvan_document::desk::MAX_PACK_BYTES as u64) {
                    Ok(bytes) => return Ok(bytes),
                    Err(error) => last = error.to_string(),
                }
            }
            Err(last)
        });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                this.pack_busy = None;
                match result {
                    Ok(bytes) => match verify_pack_bytes(&entry, &bytes) {
                        Ok(pack) => {
                            let dir = Self::packs_dir();
                            let written = std::fs::create_dir_all(&dir).and_then(|()| {
                                let tmp = dir.join(format!("{}.json.tmp", entry.id));
                                std::fs::write(&tmp, &bytes)?;
                                std::fs::rename(&tmp, Self::pack_path(&entry))
                            });
                            match written {
                                Ok(()) => {
                                    this.pack_note = tf(
                                        "「{name}」已下载并通过哈希校验（{count} 条）",
                                        &[
                                            ("name", entry.name.clone()),
                                            ("count", pack.entries.len().to_string()),
                                        ],
                                    );
                                }
                                Err(error) => {
                                    this.pack_note = tf(
                                        "资源包写入失败：{error}",
                                        &[("error", error.to_string())],
                                    );
                                }
                            }
                        }
                        Err(error) => {
                            this.pack_note = pack_error_text(error).to_owned();
                        }
                    },
                    Err(error) => {
                        this.pack_note = tf("资源包下载失败：{error}", &[("error", error)]);
                    }
                }
                let note = this.pack_note.clone();
                this.report(note, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn delete_pack(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self
            .pack_catalog
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        match std::fs::remove_file(Self::pack_path(&entry)) {
            Ok(()) => {
                self.pack_note = tf(
                    "「{name}」已删除，腾出 {size}",
                    &[
                        ("name", entry.name.clone()),
                        ("size", format_size(entry.size_bytes)),
                    ],
                );
            }
            Err(_) => {
                self.pack_note = t("这个资源包本来就没有下载").to_owned();
            }
        }
        let note = self.pack_note.clone();
        self.report(note, cx);
        cx.notify();
    }

    pub(super) fn verify_pack(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self
            .pack_catalog
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        self.pack_note = match std::fs::read(Self::pack_path(&entry)) {
            Ok(bytes) if pack_bytes_match(&entry, &bytes) => tf(
                "「{name}」校验通过：大小与哈希都和目录一致",
                &[("name", entry.name.clone())],
            ),
            Ok(_) => tf(
                "「{name}」校验没通过：文件和目录对不上，删掉重新下载",
                &[("name", entry.name.clone())],
            ),
            Err(_) => t("这个资源包还没有下载").to_owned(),
        };
        let note = self.pack_note.clone();
        self.report(note, cx);
        cx.notify();
    }

    /// Pack rows shared by the settings section and the overlay
    /// panel: name/kind/version/size/status + 下载/删除/校验.
    pub(super) fn pack_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut rows = v_flex().gap_2();
        for (index, entry) in self.pack_catalog.iter().enumerate() {
            let installed = Self::pack_installed_size(entry);
            let busy = self.pack_busy.as_deref() == Some(entry.id.as_str());
            let kind = match entry.kind {
                PackKind::Dictionary => t("离线词典"),
                PackKind::Translation => t("离线翻译"),
            };
            let status = if busy {
                t("下载中…").to_owned()
            } else if let Some(size) = installed {
                if size == entry.size_bytes {
                    tf("已下载（{size}）", &[("size", format_size(size))])
                } else {
                    tf(
                        "已下载但大小对不上（{size}），建议重新下载",
                        &[("size", format_size(size))],
                    )
                }
            } else {
                t("未下载（不占体积）").to_owned()
            };
            let id = entry.id.clone();
            let id_delete = entry.id.clone();
            let id_verify = entry.id.clone();
            rows = rows.child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                gpui_component::Icon::new(gpui_kit_assets::IconName::Package)
                                    .small()
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(tf(
                                        "{kind} · v{version} · {count} 条 · {size}",
                                        &[
                                            ("kind", kind.to_owned()),
                                            ("version", entry.version.clone()),
                                            ("count", entry.entry_count.to_string()),
                                            ("size", format_size(entry.size_bytes)),
                                        ],
                                    )),
                            ),
                    )
                    .when(!entry.description.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(entry.description.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(div().text_sm().child(status))
                            .child(div().flex_1())
                            .child(
                                Button::new(("pack-download", index))
                                    .ghost()
                                    .small()
                                    .flex_none()
                                    .icon(gpui_kit_assets::IconName::Download)
                                    .label(if installed.is_some() {
                                        t("重新下载")
                                    } else {
                                        t("下载")
                                    })
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::DownloadPack(id.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .when(installed.is_some(), |this| {
                                this.child(
                                    Button::new(("pack-verify", index))
                                        .ghost()
                                        .small()
                                        .flex_none()
                                        .icon(gpui_kit_assets::IconName::ShieldCheck)
                                        .label(t("校验"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.dispatch(
                                                Command::VerifyPack(id_verify.clone()),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new(("pack-delete", index))
                                        .ghost()
                                        .small()
                                        .flex_none()
                                        .icon(gpui_kit_assets::IconName::Trash)
                                        .label(t("删除"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.dispatch(
                                                Command::DeletePack(id_delete.clone()),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            }),
                    ),
            );
        }
        rows.into_any_element()
    }

    pub(super) fn resource_packs_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.packs_open {
            return None;
        }
        Some(
            writing::writing_shell(self, "resource-packs", 520., cx)
                .child(writing::panel_header(
                    "desk-close-packs",
                    t("资源包"),
                    gpui_kit_assets::IconName::Package,
                    Command::CloseResourcePacks,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "可选下载，不下不占体积；下载后离线查词翻译，校验不过会拒绝。",
                        )),
                )
                .child(
                    div()
                        .id("pack-rows")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .child(self.pack_rows(cx)),
                )
                .when(!self.pack_note.is_empty(), |this| {
                    this.child(div().text_sm().child(self.pack_note.clone()))
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("pack-refresh-catalog")
                                .ghost()
                                .small()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::RefreshCw)
                                .label(t("刷新在线目录"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::RefreshPackCatalog, window, cx);
                                })),
                        )
                        .child(
                            Button::new("pack-open-lookup")
                                .ghost()
                                .small()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Languages)
                                .label(t("查词 / 翻译"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::OpenLookup, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Settings「资源包」section (same rows as the panel).
    pub(super) fn packs_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("可选下载，不下不占体积；选中文字右键即可离线查词翻译。")),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(t("选中文字自动翻译")))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("装好词典/翻译包后，选中文字在光标下方自动弹翻译小卡（离线）；没装包不会弹。")),
                            ),
                    )
                    .child(
                        Button::new("translate-popup-toggle-settings")
                            .ghost()
                            .small()
                            .flex_none()
                            .selected(self.shared.settings().translate_popup_enabled)
                            .label(if self.shared.settings().translate_popup_enabled {
                                t("开")
                            } else {
                                t("关")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ToggleTranslatePopup, window, cx);
                            })),
                    ),
            )
            .child(self.pack_rows(cx))
            .when(!self.pack_note.is_empty(), |this| {
                this.child(div().text_sm().child(self.pack_note.clone()))
            })
            .child(
                Button::new("pack-refresh-catalog-settings")
                    .ghost()
                    .small()
                    .flex_none()
                    .icon(gpui_kit_assets::IconName::RefreshCw)
                    .label(t("刷新在线目录"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::RefreshPackCatalog, window, cx);
                    })),
            )
            .into_any_element()
    }

    // ---- 查词 / 翻译 ----

    pub(super) fn open_lookup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_catalogs();
        let selected = self.selected_text_for_clipboard(cx);
        if !selected.trim().is_empty() {
            let text: String = selected.trim().chars().take(500).collect();
            self.lookup_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if self.lookup_state.is_none() {
            self.lookup_state = Some(LookupState {
                hits: Vec::new(),
                translated: None,
                note: String::new(),
            });
        }
        // Selection already there: answer immediately, one step.
        if !selected.trim().is_empty() {
            self.run_lookup(cx);
        }
        cx.notify();
    }

    pub(super) fn run_lookup(&mut self, cx: &mut Context<Self>) {
        let query = self.lookup_input.read(cx).value().to_string();
        let query = query.trim().to_owned();
        let packs = self.installed_packs();
        let state = self.lookup_state.get_or_insert_with(|| LookupState {
            hits: Vec::new(),
            translated: None,
            note: String::new(),
        });
        if query.is_empty() {
            state.note = t("先输入要查的词，或在文档里选中文字再打开").to_owned();
            state.hits.clear();
            state.translated = None;
        } else if packs.is_empty() {
            state.note = t("还没有下载任何资源包。点下面「去下载资源包」，下好就能离线查词翻译。")
                .to_owned();
            state.hits.clear();
            state.translated = None;
        } else {
            state.hits = lookup_word(&packs, &query, 12);
            state.translated = translate_text(&packs, &query);
            state.note = if state.hits.is_empty() && state.translated.is_none() {
                t("已下载的资源包里没查到。换个词试试，或刷新目录看看有没有更大的包。").to_owned()
            } else {
                String::new()
            };
        }
        cx.notify();
    }

    pub(super) fn lookup_result_text(&self) -> String {
        let Some(state) = &self.lookup_state else {
            return String::new();
        };
        if let Some(translated) = &state.translated {
            return translated.clone();
        }
        state
            .hits
            .iter()
            .map(|hit| {
                if hit.note.is_empty() {
                    format!("{}：{}", hit.source, hit.target)
                } else {
                    format!("{} {}：{}", hit.source, hit.note, hit.target)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn lookup_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.lookup_state.as_ref()?;
        let no_packs = self
            .pack_catalog
            .iter()
            .all(|entry| Self::pack_installed_size(entry).is_none());
        let mut hits = v_flex()
            .id("lookup-hits")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for hit in &state.hits {
            hits = hits.child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        div()
                            .min_w(px(110.))
                            .when(hit.exact, |this| {
                                this.font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .child(hit.source.clone()),
                    )
                    .when(!hit.note.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(hit.note.clone()),
                        )
                    })
                    .child(div().flex_1().child(hit.target.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(hit.pack_name.clone()),
                    ),
            );
        }
        Some(
            writing::writing_shell(self, "lookup", 500., cx)
                .child(writing::panel_header(
                    "desk-close-lookup",
                    t("查词 / 翻译"),
                    gpui_kit_assets::IconName::Languages,
                    Command::CloseLookup,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("离线查询，不联网；选中文字打开会自动填入。")),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.lookup_input).cleanable(true)),
                        )
                        .child(
                            Button::new("lookup-run")
                                .small()
                                .label(t("查词 / 翻译"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LookupRun, window, cx);
                                })),
                        ),
                )
                .when_some(state.translated.clone(), |this, translated| {
                    this.child(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(design::radius::CARD))
                            .bg(cx.theme().muted.opacity(0.5))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("翻译结果")),
                            )
                            .child(div().text_sm().child(translated)),
                    )
                })
                .when(!state.hits.is_empty(), |this| {
                    this.child(div().max_h(px(240.)).child(hits))
                })
                .when(!state.note.is_empty(), |this| {
                    this.child(div().text_sm().child(state.note.clone()))
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .when(no_packs, |this| {
                            this.child(
                                Button::new("lookup-download-packs")
                                    .small()
                                    .icon(gpui_kit_assets::IconName::Download)
                                    .label(t("去下载资源包"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::OpenResourcePacks, window, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new("lookup-insert")
                                .ghost()
                                .small()
                                .label(t("把结果插入文档"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LookupInsert, window, cx);
                                })),
                        )
                        .child(
                            Button::new("lookup-copy")
                                .ghost()
                                .small()
                                .label(t("复制结果"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LookupCopy, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- 草稿箱 ----

    fn drafts_dir(&self) -> PathBuf {
        match &self.vault {
            Some(vault) => vault.join(".eirvan").join("drafts"),
            None => eirvan_settings::user_data_dir().join("drafts"),
        }
    }

    fn scan_drafts(&self) -> DraftState {
        let dir = self.drafts_dir();
        let mut rows: Vec<DraftRow> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_draft = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
                if !is_draft || !path.is_file() {
                    continue;
                }
                let meta = std::fs::metadata(&path).ok();
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                rows.push(DraftRow {
                    title: draft_title(
                        &text,
                        &path
                            .file_stem()
                            .map(|stem| stem.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    ),
                    preview: draft_preview(&text),
                    modified: meta
                        .as_ref()
                        .and_then(|meta| meta.modified().ok())
                        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64),
                    size: meta.map(|meta| meta.len()).unwrap_or(0),
                    path,
                });
            }
        }
        rows.sort_by_key(|row| std::cmp::Reverse(row.modified.unwrap_or(0)));
        let note = if self.vault.is_some() {
            t("草稿存在仓库的 .eirvan/drafts 里，跟着仓库走。").to_owned()
        } else {
            t("还没打开仓库，草稿存在本机用户数据里；打开仓库后草稿改存仓库。").to_owned()
        };
        DraftState { rows, note }
    }

    pub(super) fn open_draft_box(&mut self, cx: &mut Context<Self>) {
        self.draft_panel = Some(self.scan_drafts());
        cx.notify();
    }

    pub(super) fn save_draft(&mut self, cx: &mut Context<Self>) {
        if self.folder_active {
            self.report(t("先打开一个文档再存草稿"), cx);
            return;
        }
        if let Some(path) = self.tab().session.path()
            && self.encrypted_root_of(path).is_some()
        {
            self.report(t("加密文件夹里的文档不存草稿，避免明文落到草稿箱"), cx);
            return;
        }
        let text = self.tab().session.text();
        if text.trim().is_empty() {
            self.report(t("当前文档是空的，没有可存的草稿"), cx);
            return;
        }
        let title = draft_title(&text, &self.tab().name());
        let dir = self.drafts_dir();
        let mut path = dir.join(draft_file_name(&title, &local_stamp()));
        let mut suffix = 2;
        while path.exists() {
            path = dir.join(draft_file_name(
                &title,
                &format!("{}-{suffix}", local_stamp()),
            ));
            suffix += 1;
        }
        let result = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &text));
        match result {
            Ok(()) => {
                self.report(tf("已存入草稿箱「{title}」", &[("title", title)]), cx);
                if self.draft_panel.is_some() {
                    self.draft_panel = Some(self.scan_drafts());
                }
            }
            Err(error) => self.report(
                tf("存草稿失败：{error}", &[("error", error.to_string())]),
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn delete_draft(&mut self, path: &Path, cx: &mut Context<Self>) {
        // Only files inside the draft box may be deleted here.
        let dir = self.drafts_dir();
        if path.parent() != Some(dir.as_path()) {
            self.report(t("只能删除草稿箱里的草稿"), cx);
            return;
        }
        match std::fs::remove_file(path) {
            Ok(()) => self.report(t("草稿已删除"), cx),
            Err(error) => self.report(
                tf("删除草稿失败：{error}", &[("error", error.to_string())]),
                cx,
            ),
        }
        self.draft_panel = Some(self.scan_drafts());
        cx.notify();
    }

    pub(super) fn draft_box_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.draft_panel.as_ref()?;
        let mut list = v_flex()
            .id("draft-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, row) in state.rows.iter().enumerate() {
            let open_path = row.path.clone();
            let insert_path = row.path.clone();
            let delete_path = row.path.clone();
            let when = row
                .modified
                .map(|secs| format_modified(secs, local_utc_offset_secs()))
                .unwrap_or_default();
            list = list.child(
                v_flex()
                    .gap_0p5()
                    .p_2()
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(row.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(tf(
                                        "{when} · {size}",
                                        &[("when", when), ("size", format_size(row.size))],
                                    )),
                            ),
                    )
                    .when(!row.preview.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(row.preview.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new(("draft-open", index))
                                    .ghost()
                                    .small()
                                    .label(t("打开"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::DraftOpen(open_path.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(("draft-insert", index))
                                    .ghost()
                                    .small()
                                    .label(t("插入到当前文档"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::DraftInsert(insert_path.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(("draft-delete", index))
                                    .ghost()
                                    .small()
                                    .icon(gpui_kit_assets::IconName::Trash)
                                    .label(t("删除"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::DraftDelete(delete_path.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            );
        }
        Some(
            writing::writing_shell(self, "draft-box", 520., cx)
                .child(writing::panel_header(
                    "desk-close-drafts",
                    t("草稿箱"),
                    gpui_kit_assets::IconName::Inbox,
                    Command::CloseDraftBox,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(state.note.clone()),
                )
                .child(if state.rows.is_empty() {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "草稿箱是空的。写到一半想先放一放，点下面「把当前文档存入草稿箱」，原文不动。",
                        ))
                        .into_any_element()
                } else {
                    div()
                        .max_h(px(360.))
                        .child(list)
                        .into_any_element()
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("draft-save-current")
                                .small()
                                .icon(gpui_kit_assets::IconName::Save)
                                .label(t("把当前文档存入草稿箱"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::SaveDraft, window, cx);
                                })),
                        )
                        .child(
                            Button::new("draft-refresh")
                                .ghost()
                                .small()
                                .icon(gpui_kit_assets::IconName::RefreshCw)
                                .label(t("刷新"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::OpenDraftBox, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- 阅读模式 ----

    pub(super) fn toggle_reading_mode(&mut self, cx: &mut Context<Self>) {
        if !self.reading_mode && self.folder_active {
            self.report(t("先打开一个文档再进阅读模式"), cx);
            return;
        }
        if !self.reading_mode {
            // Reading is read-only: collapse the preview caret
            // paragraph to rendered form first.
            self.tab_mut().preview_editing = None;
            self.tab_mut().preview_edit_insert = false;
        }
        self.reading_mode = !self.reading_mode;
        self.report(
            if self.reading_mode {
                t("阅读模式：只留正文，Esc 或右上角退出")
            } else {
                t("已退出阅读模式")
            },
            cx,
        );
        cx.notify();
    }

    /// Full-window reading surface: centred column, larger type,
    /// no chrome. Reuses the preview pane (read-only here: block
    /// clicks and right-click editing are gated off in dispatch
    /// while `reading_mode` is on).
    pub(super) fn reading_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.reading_mode {
            return None;
        }
        let settings = self.shared.settings();
        let font_scale = clamp_font_scale(settings.clamped_editor_font_scale());
        let line_height = clamp_line_height(settings.clamped_editor_line_height());
        let stats = self.tab().document_stats();
        let minutes = reading_minutes(stats.cjk_chars, stats.latin_words);
        let width = (self.viewport_w - 48.).clamp(320., 780.);
        Some(
            v_flex()
                .absolute()
                .inset_0()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .occlude()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .child(
                            gpui_component::Icon::new(gpui_kit_assets::IconName::BookOpen).small(),
                        )
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(self.tab().name()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(
                                    "约 {minutes} 分钟读完",
                                    &[("minutes", minutes.to_string())],
                                )),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("reading-font-minus")
                                .ghost()
                                .small()
                                .label("A−")
                                .tooltip(t("字号减小"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FontStep(-1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("reading-font-plus")
                                .ghost()
                                .small()
                                .label("A+")
                                .tooltip(t("字号增大"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FontStep(1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("reading-line-minus")
                                .ghost()
                                .small()
                                .label(t("行距−"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LineHeightStep(-1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("reading-line-plus")
                                .ghost()
                                .small()
                                .label(t("行距+"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LineHeightStep(1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("reading-exit")
                                .ghost()
                                .small()
                                .icon(gpui_kit_assets::IconName::Close)
                                .label(t("退出阅读"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::ToggleReadingMode, window, cx);
                                })),
                        ),
                )
                .child(
                    h_flex().flex_1().min_h_0().justify_center().child(
                        div()
                            .w(px(width))
                            .h_full()
                            .min_w_0()
                            .text_size(px(16. * font_scale))
                            .line_height(px(16. * font_scale * line_height))
                            .child(self.preview_pane(cx)),
                    ),
                )
                .into_any_element(),
        )
    }

    // ---- 字号 / 行距快捷调 ----

    pub(super) fn apply_typography(
        &mut self,
        font_scale: f32,
        line_height: f32,
        cx: &mut Context<Self>,
    ) {
        let font_scale = clamp_font_scale(font_scale);
        let line_height = clamp_line_height(line_height);
        self.shared.update_settings(|settings| {
            settings.editor_font_scale = font_scale;
            settings.editor_line_height = line_height;
        });
        self.shared.notify_all(cx);
        self.report(
            tf(
                "字号 {percent}% · 行距 {line}",
                &[
                    ("percent", format!("{:.0}", font_scale * 100.)),
                    ("line", format!("{line_height:.1}")),
                ],
            ),
            cx,
        );
        cx.notify();
    }

    pub(super) fn typography_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.typography_open {
            return None;
        }
        let settings = self.shared.settings();
        let font_scale = clamp_font_scale(settings.clamped_editor_font_scale());
        let line_height = clamp_line_height(settings.clamped_editor_line_height());
        let preset_labels = [t("紧凑"), t("标准"), t("宽松")];
        Some(
            writing::writing_shell(self, "typography", 400., cx)
                .child(writing::panel_header(
                    "desk-close-typography",
                    t("字号 / 行距"),
                    gpui_kit_assets::IconName::ALargeSmall,
                    Command::CloseTypography,
                    cx,
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_sm().child(tf(
                            "字号 {percent}%",
                            &[("percent", format!("{:.0}", font_scale * 100.))],
                        )))
                        .child(
                            Button::new("font-minus")
                                .ghost()
                                .small()
                                .label("A−")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FontStep(-1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("font-plus")
                                .ghost()
                                .small()
                                .label("A+")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FontStep(1), window, cx);
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_sm().child(tf(
                            "行距 {line}",
                            &[("line", format!("{line_height:.1}"))],
                        )))
                        .child(
                            Button::new("line-minus")
                                .ghost()
                                .small()
                                .label(t("行距−"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LineHeightStep(-1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("line-plus")
                                .ghost()
                                .small()
                                .label(t("行距+"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::LineHeightStep(1), window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .p_2()
                        .rounded(px(design::radius::CARD))
                        .bg(cx.theme().muted.opacity(0.5))
                        .text_size(px(14. * font_scale))
                        .line_height(px(14. * font_scale * line_height))
                        .child(t(
                            "预览：字号和行距会立刻作用到编辑区、预览和阅读模式，重启保留。捏合缩放改的也是这个字号。",
                        )),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .children(preset_labels.into_iter().enumerate().map(|(index, label)| {
                            let (preset_font, preset_line) = TYPOGRAPHY_PRESETS[index];
                            Button::new(("typography-preset", index))
                                .ghost()
                                .small()
                                .label(label)
                                .selected(
                                    (font_scale - preset_font).abs() < 0.01
                                        && (line_height - preset_line).abs() < 0.01,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(
                                        Command::TypographyPreset(index),
                                        window,
                                        cx,
                                    );
                                }))
                        }))
                        .child(
                            Button::new("typography-reset")
                                .ghost()
                                .small()
                                .label(t("恢复默认"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::TypographyReset, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- 文档属性 ----

    pub(super) fn open_doc_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.folder_active {
            self.report(t("先打开一个文档再看文档属性"), cx);
            return;
        }
        let text = self.tab().session.text();
        let (pairs, _) = parse_front_matter(&text);
        let field = |key: &str| {
            front_matter_field(&pairs, key)
                .unwrap_or_default()
                .to_owned()
        };
        self.props_title_input
            .update(cx, |input, cx| input.set_value(field("title"), window, cx));
        self.props_author_input
            .update(cx, |input, cx| input.set_value(field("author"), window, cx));
        self.props_tags_input
            .update(cx, |input, cx| input.set_value(field("tags"), window, cx));
        self.props_summary_input.update(cx, |input, cx| {
            input.set_value(field("summary"), window, cx)
        });
        self.doc_props_open = true;
        cx.notify();
    }

    pub(super) fn save_doc_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = |input: &Entity<InputState>| {
            let text = input.read(cx).value().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let title = value(&self.props_title_input);
        let author = value(&self.props_author_input);
        let tags = value(&self.props_tags_input);
        let summary = value(&self.props_summary_input);
        let text = self.tab().session.text();
        let updated = set_front_matter_fields(
            &text,
            &[
                ("title", title.as_deref()),
                ("author", author.as_deref()),
                ("tags", tags.as_deref()),
                ("summary", summary.as_deref()),
            ],
        );
        if updated == text {
            self.report(t("文档属性没有变化"), cx);
            return;
        }
        // Write through the editor so undo/session stay in sync.
        let editor = self.tab().editor.clone();
        let selection = editor.read(cx).selected_range();
        editor.update(cx, |editor, cx| {
            editor.set_value(updated, window, cx);
            let end = editor.value().len();
            editor.set_selected_range(selection.start.min(end)..selection.end.min(end), cx);
        });
        self.report(t("文档属性已写入文首（保存后落盘）"), cx);
        cx.notify();
    }

    pub(super) fn doc_properties_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.doc_props_open {
            return None;
        }
        let tab = self.tab();
        let stats = tab.document_stats();
        let minutes = reading_minutes(stats.cjk_chars, stats.latin_words);
        let path_text = tab
            .session
            .path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| t("未命名（还没保存）").to_owned());
        let (file_size, modified) = tab
            .session
            .path()
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|meta| {
                (
                    format_size(meta.len()),
                    meta.modified()
                        .ok()
                        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                        .map(|d| format_modified(d.as_secs() as i64, local_utc_offset_secs()))
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        let row = |label: &'static str, value: String, cx: &mut Context<Self>| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().text_sm().child(value))
        };
        let field = |label: &'static str, input: &Entity<InputState>, cx: &mut Context<Self>| {
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().child(Input::new(input).cleanable(true)))
        };
        Some(
            writing::writing_shell(self, "doc-properties", 520., cx)
                .child(writing::panel_header(
                    "desk-close-doc-props",
                    t("文档属性"),
                    gpui_kit_assets::IconName::Info,
                    Command::CloseDocProperties,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "改完点「写入文首」，保存文档后生效；清空即删掉该项。",
                        )),
                )
                .child(field(t("标题"), &self.props_title_input, cx))
                .child(field(t("作者"), &self.props_author_input, cx))
                .child(field(t("标签"), &self.props_tags_input, cx))
                .child(field(t("摘要"), &self.props_summary_input, cx))
                .child(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(design::radius::CARD))
                        .bg(cx.theme().muted.opacity(0.5))
                        .child(row(t("文件"), path_text, cx))
                        .when(!file_size.is_empty(), |this| {
                            this.child(row(t("大小"), file_size, cx))
                        })
                        .when(!modified.is_empty(), |this| {
                            this.child(row(t("修改时间"), modified, cx))
                        })
                        .child(row(
                            t("字数"),
                            tf(
                                "共 {chars} 字（不含空格 {nospace}，中文 {cjk}，英文词 {words}）",
                                &[
                                    ("chars", stats.chars.to_string()),
                                    ("nospace", stats.chars_no_space.to_string()),
                                    ("cjk", stats.cjk_chars.to_string()),
                                    ("words", stats.latin_words.to_string()),
                                ],
                            ),
                            cx,
                        ))
                        .child(row(
                            t("结构"),
                            tf(
                                "{lines} 行 · {paragraphs} 段 · {headings} 个标题 · 约 {minutes} 分钟读完",
                                &[
                                    ("lines", stats.lines.to_string()),
                                    ("paragraphs", stats.paragraphs.to_string()),
                                    ("headings", stats.headings.to_string()),
                                    ("minutes", minutes.to_string()),
                                ],
                            ),
                            cx,
                        ))
                        .child(row(
                            t("引用"),
                            tf(
                                "{links} 个链接 · {images} 张图片 · 任务 {done}/{total} · {code} 个代码块",
                                &[
                                    ("links", stats.links.to_string()),
                                    ("images", stats.images.to_string()),
                                    ("done", stats.tasks_done.to_string()),
                                    ("total", stats.tasks_total.to_string()),
                                    ("code", stats.code_blocks.to_string()),
                                ],
                            ),
                            cx,
                        ))
                        .child(row(
                            t("状态"),
                            if tab.session.is_dirty() {
                                t("有未保存修改").to_owned()
                            } else {
                                t("已保存").to_owned()
                            },
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("doc-props-save")
                                .small()
                                .label(t("写入文首"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::SaveDocProperties, window, cx);
                                })),
                        )
                        .child(
                            Button::new("doc-props-copy-path")
                                .ghost()
                                .small()
                                .label(t("复制路径"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::DocPropsCopyPath, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- 批量操作 ----

    fn batch_targets(&self) -> Vec<PathBuf> {
        self.selection_paths()
    }

    pub(super) fn open_batch_ops(&mut self, cx: &mut Context<Self>) {
        self.batch_open = true;
        cx.notify();
    }

    pub(super) fn batch_rename(&mut self, cx: &mut Context<Self>) {
        let targets = self.batch_targets();
        if targets.is_empty() {
            self.batch_note = t("先在文档库里选中要批量操作的文件（Ctrl/Shift 多选）").to_owned();
            cx.notify();
            return;
        }
        let pattern = self.batch_pattern_input.read(cx).value().to_string();
        let names: Vec<String> = targets
            .iter()
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        let Some(planned) = plan_batch_rename(&names, &pattern, 1) else {
            self.batch_note =
                t("命名规则有问题：不能为空、不能含非法字符，改完的名字也不能重名。已全部取消，一个都没改。")
                    .to_owned();
            cx.notify();
            return;
        };
        // Precheck every destination before renaming any.
        for (path, new_name) in targets.iter().zip(&planned) {
            let Some(parent) = path.parent() else {
                self.batch_note = t("有文件找不到所在文件夹，已全部取消").to_owned();
                cx.notify();
                return;
            };
            let destination = parent.join(new_name);
            if destination != *path && destination.exists() {
                self.batch_note = tf(
                    "「{name}」已经存在，已全部取消，一个都没改",
                    &[("name", new_name.clone())],
                );
                cx.notify();
                return;
            }
            if self.encrypted_root_of(path).is_some() {
                self.batch_note =
                    t("选中有加密文件夹里的文件，批量重命名不碰它们，已全部取消").to_owned();
                cx.notify();
                return;
            }
        }
        let mut renamed: Vec<PathBuf> = Vec::new();
        for (path, new_name) in targets.iter().zip(&planned) {
            if path
                .file_name()
                .is_some_and(|name| name == new_name.as_str())
            {
                renamed.push(path.clone());
                continue;
            }
            match eirvan_fileops::rename(path, new_name) {
                Ok(destination) => {
                    if let Some(vault) = self.vault.clone() {
                        self.meta.remap(&vault, path, Some(&destination));
                    }
                    self.follow_moved_all(path, &destination, cx);
                    renamed.push(destination);
                }
                Err(error) => {
                    self.batch_note = tf(
                        "批量重命名中途失败：{error}（已改 {done} 个）",
                        &[
                            ("error", error.to_string()),
                            ("done", renamed.len().to_string()),
                        ],
                    );
                    self.selection = renamed.into_iter().collect();
                    self.refresh_tree(cx);
                    cx.notify();
                    return;
                }
            }
        }
        self.selection = renamed.into_iter().collect();
        self.batch_note = tf(
            "已批量重命名 {count} 项",
            &[("count", targets.len().to_string())],
        );
        let note = self.batch_note.clone();
        self.refresh_tree(cx);
        self.report(note, cx);
        cx.notify();
    }

    pub(super) fn batch_add_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.batch_targets();
        if targets.is_empty() {
            self.batch_note = t("先在文档库里选中要批量操作的文件（Ctrl/Shift 多选）").to_owned();
            cx.notify();
            return;
        }
        let raw = self.batch_tag_input.read(cx).value().to_string();
        let Some(tag) = normalize_tag(&raw) else {
            self.batch_note = t("标签不能为空、中间不能有空格，如 工作 或 工作/周报").to_owned();
            cx.notify();
            return;
        };
        let (mut done, mut skipped) = (0usize, 0usize);
        for path in &targets {
            let is_note = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["md", "markdown", "txt", "text"]
                        .iter()
                        .any(|known| ext.eq_ignore_ascii_case(known))
                });
            if !is_note || self.encrypted_root_of(path).is_some() {
                skipped += 1;
                continue;
            }
            // Open tab wins: edit memory, never clobber unsaved work.
            if let Some(tab) = self.tabs.iter().find(|tab| {
                tab.session
                    .path()
                    .is_some_and(|open| canonical_key(open) == canonical_key(path))
            }) {
                let text = tab.session.text();
                match append_tag(&text, &tag) {
                    Some(updated) => {
                        let editor = tab.editor.clone();
                        editor.update(cx, |editor, cx| {
                            editor.set_value(updated, window, cx);
                        });
                        done += 1;
                    }
                    None => skipped += 1,
                }
                continue;
            }
            let size_ok = std::fs::metadata(path)
                .map(|meta| meta.len() <= 2 * 1024 * 1024)
                .unwrap_or(false);
            let Ok(text) = std::fs::read_to_string(path) else {
                skipped += 1;
                continue;
            };
            if !size_ok {
                skipped += 1;
                continue;
            }
            match append_tag(&text, &tag) {
                Some(updated) => {
                    if std::fs::write(path, updated).is_ok() {
                        done += 1;
                    } else {
                        skipped += 1;
                    }
                }
                None => skipped += 1,
            }
        }
        self.batch_note = tf(
            "已给 {done} 篇加上 #{tag}，跳过 {skipped} 项（已有标签/不是笔记/加密）",
            &[
                ("done", done.to_string()),
                ("tag", tag),
                ("skipped", skipped.to_string()),
            ],
        );
        let note = self.batch_note.clone();
        self.refresh_tree(cx);
        self.report(note, cx);
        cx.notify();
    }

    pub(super) fn batch_meta(&mut self, favorite: bool, on: bool, cx: &mut Context<Self>) {
        let targets = self.batch_targets();
        if targets.is_empty() {
            self.batch_note = t("先在文档库里选中要批量操作的文件（Ctrl/Shift 多选）").to_owned();
            cx.notify();
            return;
        }
        let Some(vault) = self.vault.clone() else {
            self.batch_note = t("先打开仓库文件夹，收藏/置顶存在仓库里").to_owned();
            cx.notify();
            return;
        };
        let mut done = 0usize;
        for path in &targets {
            let result = self.meta.update(&vault, path, |meta| {
                if favorite {
                    meta.favorite = on;
                } else {
                    meta.pinned = on;
                }
            });
            if result.is_ok() {
                done += 1;
            }
        }
        self.batch_note = tf(
            "已批量{action} {count} 项",
            &[
                (
                    "action",
                    match (favorite, on) {
                        (true, true) => t("收藏").to_owned(),
                        (true, false) => t("取消收藏").to_owned(),
                        (false, true) => t("置顶").to_owned(),
                        (false, false) => t("取消置顶").to_owned(),
                    },
                ),
                ("count", done.to_string()),
            ],
        );
        let note = self.batch_note.clone();
        self.refresh_tree(cx);
        self.report(note, cx);
        cx.notify();
    }

    pub(super) fn batch_copy_paths(&mut self, cx: &mut Context<Self>) {
        let targets = self.batch_targets();
        if targets.is_empty() {
            self.batch_note = t("先在文档库里选中要批量操作的文件（Ctrl/Shift 多选）").to_owned();
            cx.notify();
            return;
        }
        let text = targets
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.batch_note = tf(
            "已复制 {count} 条路径",
            &[("count", targets.len().to_string())],
        );
        let note = self.batch_note.clone();
        self.report(note, cx);
        cx.notify();
    }

    pub(super) fn batch_ops_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.batch_open {
            return None;
        }
        let targets = self.batch_targets();
        // Nothing selected: every batch action is disabled instead
        // of looking ready and only reporting after the click.
        let empty = targets.is_empty();
        let preview_names: Vec<String> = targets
            .iter()
            .take(6)
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        Some(
            writing::writing_shell(self, "batch-ops", 520., cx)
                .child(writing::panel_header(
                    "desk-close-batch",
                    t("批量操作"),
                    gpui_kit_assets::IconName::Layers,
                    Command::CloseBatchOps,
                    cx,
                ))
                .child(div().text_sm().child(if targets.is_empty() {
                    t("还没选中文件。先在文档库里 Ctrl/Shift 多选，再回来批量操作。").to_owned()
                } else {
                    tf(
                        "已选中 {count} 项：{names}",
                        &[
                            ("count", targets.len().to_string()),
                            (
                                "names",
                                if targets.len() > preview_names.len() {
                                    format!("{} …", preview_names.join("、"))
                                } else {
                                    preview_names.join("、")
                                },
                            ),
                        ],
                    )
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "命名规则：{name} 原名、{n} 序号、{ext} 扩展名；重名时整批取消。",
                        )),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.batch_pattern_input).cleanable(true)),
                        )
                        .child(
                            Button::new("batch-rename")
                                .primary()
                                .small()
                                .disabled(empty)
                                .label(t("批量重命名"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchRename, window, cx);
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.batch_tag_input).cleanable(true)),
                        )
                        .child(
                            Button::new("batch-tag")
                                .primary()
                                .small()
                                .disabled(empty)
                                .label(t("批量加标签"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchAddTag, window, cx);
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("batch-favorite")
                                .ghost()
                                .small()
                                .disabled(empty)
                                .icon(gpui_kit_assets::IconName::Star)
                                .label(t("批量收藏"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchFavorite(true), window, cx);
                                })),
                        )
                        .child(
                            Button::new("batch-unfavorite")
                                .ghost()
                                .small()
                                .disabled(empty)
                                .label(t("取消收藏"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchFavorite(false), window, cx);
                                })),
                        )
                        .child(
                            Button::new("batch-pin")
                                .ghost()
                                .small()
                                .disabled(empty)
                                .icon(gpui_kit_assets::IconName::Pin)
                                .label(t("批量置顶"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchPin(true), window, cx);
                                })),
                        )
                        .child(
                            Button::new("batch-unpin")
                                .ghost()
                                .small()
                                .disabled(empty)
                                .label(t("取消置顶"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchPin(false), window, cx);
                                })),
                        )
                        .child(
                            Button::new("batch-copy-paths")
                                .ghost()
                                .small()
                                .disabled(empty)
                                .icon(gpui_kit_assets::IconName::Copy)
                                .label(t("复制全部路径"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::BatchCopyPaths, window, cx);
                                })),
                        ),
                )
                .when(!self.batch_note.is_empty(), |this| {
                    this.child(div().text_sm().child(self.batch_note.clone()))
                })
                .into_any_element(),
        )
    }

    // ---- 快捷短语 ----

    pub(super) fn open_phrases(&mut self, cx: &mut Context<Self>) {
        self.phrases_open = true;
        cx.notify();
    }

    pub(super) fn phrase_insert(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let user = self.shared.settings().quick_phrases;
        let phrases = merged_phrases(&user);
        let Some((name, text, _)) = phrases.get(index) else {
            return;
        };
        let expanded = expand_phrase(
            text,
            &self.desk_today(),
            &local_time_hm(),
            &self.tab().name(),
        );
        self.desk_insert_text(&expanded, window, cx);
        self.report(tf("已插入短语「{name}」", &[("name", name.clone())]), cx);
    }

    pub(super) fn phrase_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.phrase_name_input.read(cx).value().to_string();
        let text = self.phrase_text_input.read(cx).value().to_string();
        let user = self.shared.settings().quick_phrases;
        match upsert_phrase(&user, &name, &text) {
            Some(updated) => {
                self.shared.update_settings(|settings| {
                    settings.quick_phrases = updated;
                });
                self.phrase_name_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.phrase_text_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.shared.notify_all(cx);
                self.report(
                    tf("短语「{name}」已保存", &[("name", name.trim().to_owned())]),
                    cx,
                );
            }
            None => self.report(t("短语名字和内容都不能为空"), cx),
        }
        cx.notify();
    }

    pub(super) fn phrase_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_text_for_clipboard(cx);
        if selected.trim().is_empty() {
            self.report(t("先在文档里选中一段文字，再存成短语"), cx);
            return;
        }
        let name = draft_title(&selected, t("我的短语"));
        self.phrase_name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.phrase_text_input
            .update(cx, |input, cx| input.set_value(selected, window, cx));
        self.phrases_open = true;
        self.report(t("已填入选中文字，改个名字点「保存短语」"), cx);
        cx.notify();
    }

    pub(super) fn phrase_delete(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut user = self.shared.settings().quick_phrases;
        let before = user.len();
        user.retain(|(held, _)| held != name);
        if user.len() == before {
            self.report(t("内置短语不能删；同名保存一条自己的可以覆盖它"), cx);
            return;
        }
        self.shared.update_settings(|settings| {
            settings.quick_phrases = user;
        });
        self.shared.notify_all(cx);
        self.report(tf("短语「{name}」已删除", &[("name", name.to_owned())]), cx);
        cx.notify();
    }

    pub(super) fn phrases_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.phrases_open {
            return None;
        }
        let user = self.shared.settings().quick_phrases;
        let phrases = merged_phrases(&user);
        let query = self
            .phrase_search_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let mut list = v_flex()
            .id("phrase-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (name, text, mine)) in phrases.iter().enumerate() {
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !text.to_lowercase().contains(&query)
            {
                continue;
            }
            let delete_name = name.clone();
            let preview: String = text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(48)
                .collect();
            list = list.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(if *mine { t("我的") } else { t("内置") }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(preview),
                            ),
                    )
                    .child(
                        Button::new(("phrase-insert", index))
                            .ghost()
                            .small()
                            .label(t("插入"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::PhraseInsert(index), window, cx);
                            })),
                    )
                    .when(*mine, |this| {
                        this.child(
                            Button::new(("phrase-delete", index))
                                .ghost()
                                .small()
                                .icon(gpui_kit_assets::IconName::Trash)
                                .label(t("删除"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(
                                        Command::PhraseDelete(delete_name.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    }),
            );
        }
        Some(
            writing::writing_shell(self, "quick-phrases", 520., cx)
                .child(writing::panel_header(
                    "desk-close-phrases",
                    t("快捷短语"),
                    gpui_kit_assets::IconName::Zap,
                    Command::ClosePhrases,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "点「插入」插到光标处；{date}/{time}/{title} 插入时自动替换。",
                        )),
                )
                .child(Input::new(&self.phrase_search_input).cleanable(true))
                .child(div().max_h(px(300.)).child(list))
                .child(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(design::radius::CARD))
                        .bg(cx.theme().muted.opacity(0.5))
                        .child(Input::new(&self.phrase_name_input).cleanable(true))
                        .child(Textarea::new(&self.phrase_text_input))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .child(
                                    Button::new("phrase-add")
                                        .small()
                                        .label(t("保存短语"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::PhraseAdd, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("phrase-from-selection")
                                        .ghost()
                                        .small()
                                        .label(t("把选中文字填进来"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::PhraseFromSelection, window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
