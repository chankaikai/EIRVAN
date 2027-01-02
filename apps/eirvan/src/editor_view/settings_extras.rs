//! Settings extras: theme store, plugin store, user-data
//! export/import, crash logs and ambient sound.
//!
//! Every control here dispatches a `Command` (see editor_view.rs),
//! so the remote feature switches (`theme_store`, `plugin_store`,
//! `user_data`, `crash_log`, `ambient_sound`) gate menu, ribbon,
//! right-click, shortcut and tool-search entries alike. The store
//! catalogs start as the built-in curated lists — fully usable
//! with no server — and "刷新在线目录" merges an online catalog
//! over them when one can be fetched; failure is reported plainly
//! and the built-in list stays.

use super::*;
use eirvan_audio::ambient::AmbientKind;

fn swatch(value: &str) -> gpui::AnyElement {
    let (r, g, b, a) = eirvan_theme::parse_color(value).unwrap_or((0., 0., 0., 1.));
    div()
        .flex_none()
        .w(px(22.))
        .h(px(22.))
        .rounded(px(design::radius::ROW))
        .border_1()
        .border_color(gpui::Rgba {
            r: 0.5,
            g: 0.5,
            b: 0.5,
            a: 0.35,
        })
        .bg(gpui::Rgba { r, g, b, a })
        .into_any_element()
}

/// One approved store submission as a theme-store entry. The
/// payload is the submitted theme-package JSON; it must parse
/// and validate exactly like a bundled package, otherwise the
/// item is skipped (a bad approval must not break the store).
/// Approved items are publisher-reviewed, so no signature pin
/// applies — the review is the trust step, validation is ours.
fn approved_theme_entry(
    item: &eirvan_update::StoreItem,
) -> Option<eirvan_theme::store::StoreEntry> {
    let package =
        eirvan_theme::ThemePackage::from_json(std::str::from_utf8(&item.payload).ok()?).ok()?;
    Some(eirvan_theme::store::StoreEntry {
        id: package.id.clone(),
        name: if item.name.trim().is_empty() {
            package.name.clone()
        } else {
            item.name.clone()
        },
        author: t("商店投稿").to_owned(),
        description: item.description.clone(),
        version: if item.version.trim().is_empty() {
            "1.0".to_owned()
        } else {
            item.version.clone()
        },
        mode: package.mode,
        package: Some(package),
        download_url: String::new(),
        blake3: String::new(),
        signature: String::new(),
    })
}

/// Same for plugins: payload is the submitted manifest JSON,
/// parsed/validated like a bundled manifest; permissions come
/// from the manifest itself so the card shows the real ask and
/// install stays default-disabled with per-permission grants.
fn approved_plugin_entry(
    item: &eirvan_update::StoreItem,
) -> Option<eirvan_plugin::store::StoreEntry> {
    let manifest = eirvan_plugin::Manifest::parse(std::str::from_utf8(&item.payload).ok()?).ok()?;
    Some(eirvan_plugin::store::StoreEntry {
        id: manifest.id.clone(),
        name: if item.name.trim().is_empty() {
            manifest.name.clone()
        } else {
            item.name.clone()
        },
        author: t("商店投稿").to_owned(),
        description: item.description.clone(),
        version: if item.version.trim().is_empty() {
            manifest.version.clone()
        } else {
            item.version.clone()
        },
        permissions: manifest.permissions.clone(),
        manifest: Some(manifest),
        download_url: String::new(),
        blake3: String::new(),
        signature: String::new(),
    })
}

impl EditorView {
    // ---- Theme store ----

    /// Standalone theme-store page: a centered overlay (not a
    /// settings section) with search, filter chips and a card
    /// grid — each card previews the theme as a mini editor
    /// window in its own colours.
    pub(super) fn theme_store_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.theme_store_open {
            return None;
        }
        // Cached on open/install: loading+parsing every installed
        // package from disk on every render frame made typing in
        // the search box and hovering cards stutter.
        let installed: Vec<String> = self.theme_installed_ids.clone();
        let current_id = self.shared.settings().theme_id;
        let query = self
            .theme_store_search
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let filter = self.theme_store_filter;
        let visible: Vec<(usize, eirvan_theme::store::StoreEntry)> = self
            .theme_store
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let is_installed = installed.contains(&entry.id) || entry.is_bundled();
                let filter_ok = match filter {
                    1 => !entry.mode.is_dark(),
                    2 => entry.mode.is_dark(),
                    3 => is_installed,
                    4 => entry.is_bundled(),
                    5 => !entry.is_bundled(),
                    _ => true,
                };
                let query_ok = query.is_empty()
                    || entry.name.to_ascii_lowercase().contains(&query)
                    || entry.author.to_ascii_lowercase().contains(&query)
                    || entry.description.to_ascii_lowercase().contains(&query);
                filter_ok && query_ok
            })
            .map(|(index, entry)| (index, entry.clone()))
            .collect();
        let card_w = (self.viewport_w - 32.).clamp(300., 1020.);
        let card_h = (self.viewport_h - 32.).clamp(420., 800.);
        let mut chips = h_flex().flex_wrap().gap_1();
        for (value, label) in [
            (0u8, t("全部")),
            (1, t("浅色")),
            (2, t("深色")),
            (3, t("已安装")),
            (4, t("内置")),
            (5, t("在线")),
        ] {
            chips = chips.child(
                Button::new(format!("theme-store-filter-{value}"))
                    .small()
                    .flex_none()
                    .selected(filter == value)
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(Command::ThemeStoreFilter(value), window, cx);
                    })),
            );
        }
        let mut grid = h_flex().flex_wrap().gap_3().items_start();
        if visible.is_empty() {
            grid = grid.child(
                div()
                    .p_4()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("没有符合的主题")),
            );
        }
        for (index, entry) in &visible {
            grid = grid.child(self.theme_store_card(
                (card_w - 32.).clamp(240., 296.),
                *index,
                entry,
                installed.contains(&entry.id),
                current_id == entry.id,
                cx,
            ));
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
                        this.dispatch(Command::CloseThemeStore, window, cx);
                    }),
                )
                .child(
                    v_flex()
                        .id("theme-store-card")
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .w(px(card_w))
                        .h(px(card_h))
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
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    gpui_component::Icon::new(gpui_kit_assets::IconName::Palette)
                                        .small(),
                                )
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(t("主题商店")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(tf(
                                            "{count} 个主题",
                                            &[("count", visible.len().to_string())],
                                        )),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .w(px((card_w - 220.).clamp(140., 220.)))
                                        .flex_none()
                                        .child(
                                            self.input_menu_wrap(
                                                "theme-store-search",
                                                Input::new(&self.theme_store_search)
                                                    .cleanable(true)
                                                    .small(),
                                                cx,
                                            ),
                                        ),
                                )
                                .child(
                                    Button::new("theme-store-refresh")
                                        .ghost()
                                        .small()
                                        .flex_none()
                                        .icon(gpui_kit_assets::IconName::RefreshCw)
                                        .label(t("刷新在线目录"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::RefreshThemeStore, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("theme-store-close")
                                        .ghost()
                                        .small()
                                        .flex_none()
                                        .icon(gpui_kit_assets::IconName::Close)
                                        .tooltip(t("关闭"))
                                        .accessibility_label(t("关闭"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CloseThemeStore, window, cx);
                                        })),
                                ),
                        )
                        .child(chips)
                        .when_some(self.store_note.clone(), |this, note| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(note),
                            )
                        })
                        .child(
                            div()
                                .id("theme-store-grid")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(grid),
                        ),
                )
                .into_any_element(),
        )
    }

    fn theme_store_card(
        &self,
        card_w: f32,
        index: usize,
        entry: &eirvan_theme::store::StoreEntry,
        is_installed: bool,
        is_current: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let is_previewing = self.theme_preview.as_deref() == Some(entry.id.as_str());
        let preview_id = entry.id.clone();
        let install_id = entry.id.clone();
        // Mini editor window in the theme's own colours.
        let mock = match &entry.package {
            Some(package) => {
                let color = |value: &str| {
                    let (r, g, b, a) = eirvan_theme::parse_color(value).unwrap_or((0., 0., 0., 1.));
                    gpui::Rgba { r, g, b, a }
                };
                let colors = &package.colors;
                div()
                    .w_full()
                    .h(px(104.))
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(gpui::Rgba {
                        r: 0.5,
                        g: 0.5,
                        b: 0.5,
                        a: 0.3,
                    })
                    .overflow_hidden()
                    .bg(color(&colors.background))
                    .flex()
                    .child(
                        v_flex()
                            .w(px(64.))
                            .flex_none()
                            .h_full()
                            .gap_1()
                            .p_2()
                            .bg(color(&colors.surface))
                            .child(
                                div()
                                    .w(px(34.))
                                    .h(px(7.))
                                    .rounded(px(3.))
                                    .bg(color(&colors.primary)),
                            )
                            .children((0..4).map(|_| {
                                div()
                                    .w_full()
                                    .h(px(5.))
                                    .rounded(px(2.))
                                    .bg(color(&colors.foreground).opacity(0.25))
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .p_3()
                            .child(
                                div()
                                    .w(px(90.))
                                    .h(px(10.))
                                    .rounded(px(3.))
                                    .bg(color(&colors.foreground).opacity(0.8)),
                            )
                            .children((0..4).map(|line| {
                                div()
                                    .w(if line == 3 { px(110.) } else { px(170.) })
                                    .h(px(6.))
                                    .rounded(px(3.))
                                    .bg(color(&colors.foreground).opacity(0.35))
                            }))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(6.))
                                            .bg(color(&colors.primary))
                                            .text_xs()
                                            .text_color(color(&colors.primary_foreground))
                                            .child("Aa"),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(6.))
                                            .bg(color(&colors.accent))
                                            .text_xs()
                                            .text_color(color(&colors.accent_foreground))
                                            .child("Aa"),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            None => div()
                .w_full()
                .h(px(104.))
                .rounded(px(design::radius::CARD))
                .bg(cx.theme().muted.opacity(0.5))
                .flex()
                .items_center()
                .justify_center()
                .child(gpui_component::Icon::new(
                    gpui_kit_assets::IconName::Palette,
                ))
                .into_any_element(),
        };
        v_flex()
            .w(px(card_w))
            .flex_none()
            .gap_2()
            .p_3()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(if is_current {
                cx.theme().primary
            } else {
                cx.theme().border.opacity(design::hairline::SHELL)
            })
            .bg(cx.theme().background)
            .child(mock)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(if entry.mode.is_dark() {
                                t("深色")
                            } else {
                                t("浅色")
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} · v{}", entry.author, entry.version)),
            )
            .when(!entry.description.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(entry.description.clone()),
                )
            })
            .when_some(entry.package.as_ref(), |this, package| {
                this.child(
                    h_flex()
                        .gap_1()
                        .child(swatch(&package.colors.background))
                        .child(swatch(&package.colors.surface))
                        .child(swatch(&package.colors.primary))
                        .child(swatch(&package.colors.accent))
                        .child(swatch(&package.colors.chart_1))
                        .child(swatch(&package.colors.chart_5)),
                )
            })
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(("theme-store-preview", index))
                            .ghost()
                            .small()
                            .flex_none()
                            .label(if is_previewing {
                                t("预览中")
                            } else {
                                t("预览")
                            })
                            .selected(is_previewing)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(
                                    Command::PreviewStoreTheme(preview_id.clone()),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(("theme-store-install", index))
                            .primary()
                            .small()
                            .flex_none()
                            .icon(gpui_kit_assets::IconName::Download)
                            .label(if is_current {
                                t("正在使用")
                            } else if is_installed {
                                t("应用")
                            } else {
                                t("安装并应用")
                            })
                            .selected(is_current)
                            .disabled(is_current)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(
                                    Command::InstallStoreTheme(install_id.clone()),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .into_any_element()
    }

    fn theme_store_entry(&self, id: &str) -> Option<eirvan_theme::store::StoreEntry> {
        self.theme_store.iter().find(|e| e.id == id).cloned()
    }

    /// Applies a store theme as a preview only: nothing is saved,
    /// closing the store (or picking another theme) reverts it.
    fn preview_theme_package(
        &mut self,
        package: eirvan_theme::ThemePackage,
        cx: &mut Context<Self>,
    ) {
        self.theme_preview = Some(package.id.clone());
        let name = package.name.clone();
        self.shared.apply_theme_package(package, cx);
        self.report(
            tf(
                "正在预览主题「{name}」，点「安装并应用」保存，关掉商店自动恢复",
                &[("name", name)],
            ),
            cx,
        );
    }

    pub(super) fn revert_theme_preview(&mut self, cx: &mut Context<Self>) {
        if self.theme_preview.take().is_some() {
            self.shared.apply_selected_theme(cx);
        }
    }

    pub(super) fn preview_store_theme(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.theme_preview.as_deref() == Some(id) {
            self.revert_theme_preview(cx);
            self.report(t("已取消预览，恢复当前主题"), cx);
            cx.notify();
            return;
        }
        let Some(entry) = self.theme_store_entry(id) else {
            return;
        };
        if let Some(package) = entry.package.clone() {
            self.preview_theme_package(package, cx);
            return;
        }
        // Online entry: download + verify first, preview second.
        self.fetch_store_theme(entry, cx, |this, package, cx| {
            this.preview_theme_package(package, cx);
        });
    }

    pub(super) fn install_store_theme(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.theme_store_entry(id) else {
            return;
        };
        if let Some(package) = entry.package.clone() {
            self.apply_installed_theme(package, cx);
            return;
        }
        self.fetch_store_theme(entry, cx, |this, package, cx| {
            this.apply_installed_theme(package, cx);
        });
    }

    fn apply_installed_theme(
        &mut self,
        package: eirvan_theme::ThemePackage,
        cx: &mut Context<Self>,
    ) {
        let dir = eirvan_theme::store::themes_dir(&eirvan_settings::user_data_dir());
        match eirvan_theme::store::install(&dir, &package) {
            Ok(_) => {
                self.theme_preview = None;
                if !self.theme_installed_ids.contains(&package.id) {
                    self.theme_installed_ids.push(package.id.clone());
                }
                let name = package.name.clone();
                self.shared.update_settings(|settings| {
                    settings.theme_id = package.id.clone();
                    // Keep the package in settings too, so the theme
                    // survives even if the themes folder is cleared.
                    settings.custom_theme = Some(package);
                });
                self.shared.apply_selected_theme(cx);
                self.report(tf("主题「{name}」已安装并应用", &[("name", name)]), cx);
            }
            Err(error) => self.report(error.to_string(), cx),
        }
        cx.notify();
    }

    /// Downloads an online theme package and verifies its
    /// hash/signature pin before handing it to `then`.
    fn fetch_store_theme(
        &mut self,
        entry: eirvan_theme::store::StoreEntry,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, eirvan_theme::ThemePackage, &mut Context<Self>) + 'static,
    ) {
        self.report(t("正在下载主题包并校验…"), cx);
        let url = entry.download_url.clone();
        let fetch = cx.background_spawn(async move {
            eirvan_update::http_get(&url, eirvan_theme::MAX_PACKAGE_BYTES as u64)
        });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                if !this.theme_store_open {
                    // Store closed while downloading: applying a
                    // preview/install now would change the theme
                    // out of nowhere.
                    return;
                }
                match result {
                    Ok(bytes) => match eirvan_theme::store::verify_package_bytes(
                        &entry,
                        &bytes,
                        eirvan_update::PUBLIC_KEY,
                    ) {
                        Ok(package) => then(this, package, cx),
                        Err(error) => this.report(error.to_string(), cx),
                    },
                    Err(error) => this.report(
                        tf("主题包下载失败：{error}", &[("error", error.to_string())]),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn refresh_theme_store(&mut self, cx: &mut Context<Self>) {
        let mut urls: Vec<String> = Vec::new();
        if let Some(url) = self
            .shared
            .online
            .read(cx)
            .config("theme_store_url")
            .map(str::to_owned)
            && eirvan_update::endpoint_ok(&url)
        {
            urls.push(url);
        }
        urls.extend(
            eirvan_theme::store::CATALOG_URLS
                .iter()
                .map(|url| url.to_string()),
        );
        let endpoint = self.shared.online.read(cx).server_endpoint();
        self.report(t("正在拉取在线主题目录…"), cx);
        let fetch = cx.background_spawn(async move {
            // Approved store submissions ride along with the
            // static catalog: either source may succeed alone.
            let approved = endpoint
                .as_deref()
                .and_then(|endpoint| eirvan_update::fetch_store_items(endpoint, "theme").ok())
                .unwrap_or_default();
            let mut last = String::new();
            for url in &urls {
                match eirvan_update::http_get(url, eirvan_theme::store::MAX_CATALOG_BYTES as u64) {
                    Ok(bytes) => return (Ok(bytes), approved),
                    Err(error) => last = error.to_string(),
                }
            }
            (Err(last), approved)
        });
        cx.spawn(async move |this, cx| {
            let (result, approved) = fetch.await;
            this.update(cx, |this, cx| {
                // Merge approved submissions first; a static
                // catalog entry with the same id wins over them.
                let mut approved_count = 0usize;
                for item in &approved {
                    if let Some(entry) = approved_theme_entry(item) {
                        approved_count += 1;
                        if let Some(slot) =
                            this.theme_store.iter_mut().find(|e| e.id == entry.id)
                        {
                            *slot = entry;
                        } else {
                            this.theme_store.push(entry);
                        }
                    }
                }
                match result {
                    Ok(bytes) => {
                        let parsed = std::str::from_utf8(&bytes)
                            .map_err(|_| t("商店目录损坏：不是 UTF-8 文本").to_owned())
                            .and_then(|text| {
                                eirvan_theme::store::parse_catalog(text)
                                    .map_err(|error| error.to_string())
                            });
                        match parsed {
                            Ok(catalog) => {
                                let online = catalog.themes.len();
                                for entry in catalog.themes {
                                    if let Some(slot) =
                                        this.theme_store.iter_mut().find(|e| e.id == entry.id)
                                    {
                                        *slot = entry;
                                    } else {
                                        this.theme_store.push(entry);
                                    }
                                }
                                this.store_note = Some(
                                    tf(
                                        "在线主题目录已合并（{count} 个条目，含审核通过的投稿 {approved} 个）",
                                        &[
                                            ("count", online.to_string()),
                                            ("approved", approved_count.to_string()),
                                        ],
                                    )
                                    .into(),
                                );
                                this.report(t("在线主题目录已更新"), cx);
                            }
                            Err(error) => {
                                this.store_note = Some(error.clone().into());
                                this.report(error, cx);
                            }
                        }
                    }
                    Err(_) if approved_count > 0 => {
                        this.store_note = Some(
                            tf(
                                "审核通过的投稿已合并（{approved} 个），内置精选主题照常可装",
                                &[("approved", approved_count.to_string())],
                            )
                            .into(),
                        );
                        this.report(t("商店投稿已更新"), cx);
                    }
                    Err(_) => {
                        // No server yet is the expected state today:
                        // say so and keep the built-in catalog.
                        this.store_note = Some(
                            t("在线目录暂时拉取不到（服务器尚未配置），内置精选主题照常可装")
                                .into(),
                        );
                        this.report(t("在线目录暂时拉取不到，内置精选主题照常可装"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- Plugin store ----

    pub(super) fn plugin_store_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let installed: Vec<String> = self
            .shared
            .plugins
            .borrow()
            .iter()
            .map(|plugin| plugin.manifest.id.clone())
            .collect();
        let mut section = v_flex()
            .gap_1()
            .child(
                div()
                    .pt_2()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t("插件商店")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "内置精选插件不用联网就能装；在线目录拉取成功后会合并进来，在线插件包安装前会校验哈希或签名。装好后默认禁用、权限一项都不授予，要在上面逐项启用授权。",
                    )),
            )
            .child(
                h_flex().flex_wrap().gap_1().child(
                    Button::new("plugin-store-refresh")
                        .ghost()
                        .small()
                        .flex_none()
                        .icon(gpui_kit_assets::IconName::RefreshCw)
                        .label(t("刷新在线目录"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::RefreshPluginStore, window, cx);
                        })),
                ),
            );
        if let Some(note) = &self.plugin_store_note {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(note.clone()),
            );
        }
        for (index, entry) in self.plugin_store.iter().enumerate() {
            let id = entry.id.clone();
            let is_installed = installed.contains(&entry.id);
            let permissions = entry
                .permissions
                .iter()
                .map(|permission| t(permission.label()).to_owned())
                .collect::<Vec<_>>()
                .join(" · ");
            let card = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(design::radius::CARD))
                .border_1()
                .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Puzzle).small())
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().child(format!(
                                    "{} · {} · v{}",
                                    entry.name, entry.author, entry.version
                                )))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(entry.description.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(tf(
                                            "需要的权限：{permissions}",
                                            &[("permissions", permissions)],
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if entry.is_bundled() {
                                            t("内置精选 · 无需联网")
                                        } else {
                                            t("在线目录 · 安装前校验哈希/签名")
                                        }),
                                ),
                        )
                        .child(
                            Button::new(("plugin-store-install", index))
                                .small()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Download)
                                .label(if is_installed {
                                    t("已安装")
                                } else {
                                    t("安装")
                                })
                                .selected(is_installed)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(
                                        Command::InstallStorePlugin(id.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                );
            section = section.child(card);
        }
        section.into_any_element()
    }

    pub(super) fn install_store_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.plugin_store.iter().find(|e| e.id == id).cloned() else {
            return;
        };
        if let Some(manifest) = entry.manifest.clone() {
            self.apply_installed_plugin(manifest, cx);
            return;
        }
        self.report(t("正在下载插件包并校验…"), cx);
        let url = entry.download_url.clone();
        let fetch = cx.background_spawn(async move {
            eirvan_update::http_get(&url, eirvan_plugin::MAX_MANIFEST_BYTES)
        });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(bytes) => match eirvan_plugin::store::verify_package_bytes(
                        &entry,
                        &bytes,
                        eirvan_update::PUBLIC_KEY,
                    ) {
                        Ok(manifest) => this.apply_installed_plugin(manifest, cx),
                        Err(error) => this.report(error.to_string(), cx),
                    },
                    Err(error) => this.report(
                        tf("插件包下载失败：{error}", &[("error", error.to_string())]),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_installed_plugin(
        &mut self,
        manifest: eirvan_plugin::Manifest,
        cx: &mut Context<Self>,
    ) {
        match eirvan_plugin::store::install_manifest(&eirvan_plugin::plugins_dir(), &manifest) {
            Ok(plugin) => {
                let name = plugin.manifest.name.clone();
                self.shared.plugins.borrow_mut().push(plugin);
                self.report(
                    tf(
                        "插件「{name}」已安装，默认禁用，请在设置里启用并逐项授权",
                        &[("name", name)],
                    ),
                    cx,
                );
            }
            Err(error) => self.report(error.to_string(), cx),
        }
        self.shared.notify_all(cx);
        cx.notify();
    }

    pub(super) fn refresh_plugin_store(&mut self, cx: &mut Context<Self>) {
        let mut urls: Vec<String> = Vec::new();
        if let Some(url) = self
            .shared
            .online
            .read(cx)
            .config("plugin_store_url")
            .map(str::to_owned)
            && eirvan_update::endpoint_ok(&url)
        {
            urls.push(url);
        }
        urls.extend(
            eirvan_plugin::store::CATALOG_URLS
                .iter()
                .map(|url| url.to_string()),
        );
        let endpoint = self.shared.online.read(cx).server_endpoint();
        self.report(t("正在拉取在线插件目录…"), cx);
        let fetch = cx.background_spawn(async move {
            let approved = endpoint
                .as_deref()
                .and_then(|endpoint| eirvan_update::fetch_store_items(endpoint, "plugin").ok())
                .unwrap_or_default();
            let mut last = String::new();
            for url in &urls {
                match eirvan_update::http_get(url, eirvan_plugin::store::MAX_CATALOG_BYTES as u64) {
                    Ok(bytes) => return (Ok(bytes), approved),
                    Err(error) => last = error.to_string(),
                }
            }
            (Err(last), approved)
        });
        cx.spawn(async move |this, cx| {
            let (result, approved) = fetch.await;
            this.update(cx, |this, cx| {
                let mut approved_count = 0usize;
                for item in &approved {
                    if let Some(entry) = approved_plugin_entry(item) {
                        approved_count += 1;
                        if let Some(slot) =
                            this.plugin_store.iter_mut().find(|e| e.id == entry.id)
                        {
                            *slot = entry;
                        } else {
                            this.plugin_store.push(entry);
                        }
                    }
                }
                match result {
                    Ok(bytes) => {
                        let parsed = std::str::from_utf8(&bytes)
                            .map_err(|_| t("商店目录损坏：不是 UTF-8 文本").to_owned())
                            .and_then(|text| {
                                eirvan_plugin::store::parse_catalog(text)
                                    .map_err(|error| error.to_string())
                            });
                        match parsed {
                            Ok(catalog) => {
                                let online = catalog.plugins.len();
                                for entry in catalog.plugins {
                                    if let Some(slot) =
                                        this.plugin_store.iter_mut().find(|e| e.id == entry.id)
                                    {
                                        *slot = entry;
                                    } else {
                                        this.plugin_store.push(entry);
                                    }
                                }
                                this.plugin_store_note = Some(
                                    tf(
                                        "在线插件目录已合并（{count} 个条目，含审核通过的投稿 {approved} 个）",
                                        &[
                                            ("count", online.to_string()),
                                            ("approved", approved_count.to_string()),
                                        ],
                                    )
                                    .into(),
                                );
                                this.report(t("在线插件目录已更新"), cx);
                            }
                            Err(error) => {
                                this.plugin_store_note = Some(error.clone().into());
                                this.report(error, cx);
                            }
                        }
                    }
                    Err(_) if approved_count > 0 => {
                        this.plugin_store_note = Some(
                            tf(
                                "审核通过的投稿已合并（{approved} 个），内置精选插件照常可装",
                                &[("approved", approved_count.to_string())],
                            )
                            .into(),
                        );
                        this.report(t("商店投稿已更新"), cx);
                    }
                    Err(_) => {
                        this.plugin_store_note = Some(
                            t("在线目录暂时拉取不到（服务器尚未配置），内置精选插件照常可装")
                                .into(),
                        );
                        this.report(t("在线目录暂时拉取不到，内置精选插件照常可装"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- User data export / import ----

    pub(super) fn export_user_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = eirvan_settings::user_data_dir();
        let chosen = cx.prompt_for_new_path(&directory, Some("eirvan-user-data.zip"));
        let version = self.shared.online.read(cx).version();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                this.update_in(cx, |this, _, cx| {
                    match eirvan_settings::userdata::export_user_data(
                        &eirvan_settings::user_data_dir(),
                        &path,
                        &version,
                    ) {
                        Ok(report) => this.report(
                            tf(
                                "用户数据已导出（{count} 个文件）：{path}",
                                &[
                                    ("count", report.files.to_string()),
                                    ("path", path.display().to_string()),
                                ],
                            ),
                            cx,
                        ),
                        Err(error) => this.report(
                            tf("用户数据导出失败：{error}", &[("error", error.to_string())]),
                            cx,
                        ),
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn import_user_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = self.shared.online.read(cx).version();
        self.choose_file(window, cx, move |this, path, window, cx| {
            match eirvan_settings::userdata::import_user_data(
                &eirvan_settings::user_data_dir(),
                path,
                &version,
            ) {
                Ok(report) => {
                    // Reload everything the package may have replaced:
                    // settings/language/theme/plugins/ambient in the
                    // shared state, layout in this window.
                    this.shared.reload_after_import(cx);
                    this.reload_layout_from_disk(window, cx);
                    this.report(
                        tf(
                            "用户数据已导入（{count} 个文件），导入前的备份在 {backup}",
                            &[
                                ("count", report.files.to_string()),
                                ("backup", report.backup.display().to_string()),
                            ],
                        ),
                        cx,
                    );
                }
                Err(error) => this.report(
                    tf(
                        "用户数据导入失败（现有数据未动）：{error}",
                        &[("error", error.to_string())],
                    ),
                    cx,
                ),
            }
            cx.notify();
        });
    }

    /// Re-applies `layout.json` from disk (after a user-data
    /// import replaced it). A missing/broken layout keeps the
    /// current one.
    fn reload_layout_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(mut file) = LayoutFile::load(&default_layout_path()) else {
            return;
        };
        file.migrate_side_docks();
        self.left_desired = file.left_open;
        self.right_desired = file.right_open;
        self.minimized = file.minimized_panels();
        if self
            .dock
            .update(cx, |dock, cx| dock.load(file.dock, window, cx))
            .is_ok()
        {
            self.minimized
                .retain(|(kind, _)| self.panels.is_present(*kind));
            self.minimized = prune_folded_minimized(
                std::mem::take(&mut self.minimized),
                self.left_desired,
                self.right_desired,
            );
            self.apply_drawer_visibility(window, cx);
            self.sync_dock_state(cx);
        }
    }

    // ---- Crash logs ----

    pub(super) fn export_crash_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = eirvan_settings::user_data_dir();
        let chosen = cx.prompt_for_new_path(&directory, Some("eirvan-crash-logs.zip"));
        let version = self.shared.online.read(cx).version();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                this.update_in(cx, |this, _, cx| {
                    match eirvan_settings::crash::export_crash_bundle(
                        &eirvan_settings::user_data_dir(),
                        &path,
                        &version,
                        eirvan_settings::device::device_code(),
                    ) {
                        Ok(0) => this.report(t("还没有崩溃日志，日志包里只有版本和设备码信息"), cx),
                        Ok(count) => this.report(
                            tf(
                                "崩溃日志包已导出（{count} 条记录）：{path}",
                                &[
                                    ("count", count.to_string()),
                                    ("path", path.display().to_string()),
                                ],
                            ),
                            cx,
                        ),
                        Err(error) => this.report(
                            tf("崩溃日志导出失败：{error}", &[("error", error.to_string())]),
                            cx,
                        ),
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn send_crash_log(&mut self, cx: &mut Context<Self>) {
        match eirvan_settings::crash::latest_crash_text(
            &eirvan_settings::user_data_dir(),
            64 * 1024,
        ) {
            Some(log) => {
                self.shared
                    .online
                    .update(cx, |online, cx| online.send_crash_report(log, cx));
            }
            None => self.report(t("还没有崩溃日志可发送"), cx),
        }
        cx.notify();
    }

    // ---- Ambient sound ----

    pub(super) fn ambient_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let typing_on = settings.ambient_enabled
            && AmbientKind::from_id(&settings.ambient_kind) == AmbientKind::Typing;
        let volume = settings.clamped_ambient_volume();
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "氛围音有单独的音乐页：20 首真实录音（雨声、海浪、篝火等，CC0 授权）、自建歌单、导入本地歌曲、从音乐软件歌单链接提取清单、定时淡出停止。打字声是跟随你按键的咔哒声，在这里开关。",
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().text_sm().child(t("氛围音音乐页")))
                    .child(
                        Button::new("ambient-open-page")
                            .ghost()
                            .small()
                            .flex_none()
                            .icon(gpui_kit_assets::IconName::Music)
                            .label(t("打开"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ToggleAmbient, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().text_sm().child(t("打字声")))
                    .child(
                        Button::new("ambient-typing-toggle")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(if typing_on { t("开") } else { t("关") })
                            .selected(typing_on)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(
                                    Command::SetAmbientKind("typing".to_owned()),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().min_w(px(160.)).text_sm().child(t("打字声音量")))
                    .child(
                        Button::new(("ambient-volume", 0usize))
                            .ghost()
                            .small()
                            .flex_none()
                            .label("−")
                            .accessibility_label(t("减小"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(
                                    Command::SetAmbientVolume(volume - 0.05),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(self.percent_slider(
                        "ambient-volume-slider",
                        t("打字声音量"),
                        volume,
                        Some(140.),
                        std::rc::Rc::new(Command::SetAmbientVolume),
                        cx,
                    ))
                    .child(
                        div()
                            .w(px(44.))
                            .text_sm()
                            .child(format!("{}%", (volume * 100.).round() as i32)),
                    )
                    .child(
                        Button::new(("ambient-volume", 1usize))
                            .ghost()
                            .small()
                            .flex_none()
                            .label("+")
                            .accessibility_label(t("增大"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(
                                    Command::SetAmbientVolume(volume + 0.05),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .into_any_element()
    }

    /// Legacy ambient-kind commands (tool search / menus):
    /// rain/fireplace/wind now play the real recording on the
    /// music page; typing toggles the keystroke clicks.
    pub(super) fn set_ambient_kind(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = AmbientKind::from_id(id);
        if kind == AmbientKind::Typing {
            let settings = self.shared.settings();
            let enabled = !(settings.ambient_enabled
                && AmbientKind::from_id(&settings.ambient_kind) == AmbientKind::Typing);
            self.shared.update_settings(|settings| {
                settings.ambient_kind = AmbientKind::Typing.id().to_owned();
                settings.ambient_enabled = enabled;
            });
            self.shared.sync_ambient(cx);
            self.report(
                if enabled {
                    t("打字声已开启")
                } else {
                    t("打字声已关闭")
                },
                cx,
            );
            self.shared.notify_all(cx);
            cx.notify();
            return;
        }
        let builtin_id = kind.id();
        let found = {
            let shared = self.shared.music.borrow();
            shared.library.playlists.iter().find_map(|playlist| {
                playlist
                    .tracks
                    .iter()
                    .position(|track| {
                        matches!(
                            &track.source,
                            eirvan_audio::music::TrackSource::Builtin { id }
                                if id == builtin_id
                        )
                    })
                    .map(|index| (playlist.id, index))
            })
        };
        match found {
            Some((playlist_id, index)) => {
                self.music_play_at(playlist_id, index, window, cx);
            }
            None => {
                self.open_panel(PanelKind::Ambient, window, cx);
                self.music_ui.note =
                    t("这首内置氛围音被移除了，点「恢复内置氛围音」找回来").to_owned();
                cx.notify();
            }
        }
    }

    pub(super) fn set_ambient_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        let volume = eirvan_settings::clamped_unit(volume, 0.5);
        self.shared.update_settings(|settings| {
            settings.ambient_volume = volume;
        });
        self.shared.ambient.set_volume(volume);
        cx.notify();
    }

    /// Typing click hook: called on real editor text changes.
    /// Silent unless ambient typing sound is on and the remote
    /// switch allows it.
    pub(super) fn typing_click(&self, cx: &App) {
        let settings = self.shared.settings();
        if settings.ambient_enabled
            && AmbientKind::from_id(&settings.ambient_kind) == AmbientKind::Typing
            && self.feature("ambient_sound", cx)
        {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            eirvan_audio::ambient::play_key_click(settings.clamped_ambient_volume(), seed);
        }
    }

    /// Settings「数据与日志」rows: user-data export/import and
    /// crash-log export/send. Buttons dispatch commands so the
    /// `user_data` / `crash_log` switches gate every entry.
    pub(super) fn data_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let crash_count =
            eirvan_settings::crash::crash_log_count(&eirvan_settings::user_data_dir());
        let server_configured = self.shared.online.read(cx).server_endpoint().is_some();
        v_flex()
            .gap_1()
            .when(self.feature("user_data", cx), |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .py_1()
                        .child(div().text_sm().child(t("用户数据一键导出 / 导入")))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(
                                    "把设置、布局、主题、背景、插件和插件状态打包成一个 zip，换电脑导入就恢复。文档和仓库不在包里。导入前会自动备份现有数据，包损坏会被拒绝、现有数据不动。",
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .child(
                                    Button::new("export-user-data")
                                        .small()
                                        .flex_none()
                                        .icon(gpui_kit_assets::IconName::Download)
                                        .label(t("导出用户数据"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::ExportUserData, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("import-user-data")
                                        .ghost()
                                        .small()
                                        .flex_none()
                                        .label(t("导入用户数据…"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::ImportUserData, window, cx);
                                        })),
                                ),
                        ),
                )
            })
            .when(self.feature("crash_log", cx), |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .py_1()
                        .child(div().text_sm().child(t("崩溃日志")))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(
                                    "程序崩溃时会自动把记录存在本机（现在有 {count} 条）。{send_hint}",
                                    &[
                                        ("count", crash_count.to_string()),
                                        (
                                            "send_hint",
                                            if server_configured {
                                                t("点「一键发送」把最新一条连同设备码和版本号发给发布者。")
                                                    .to_owned()
                                            } else {
                                                t("服务器尚未配置：一键发送先暂存在本机，服务器配置后会自动发送；也可以导出日志包自己发。")
                                                    .to_owned()
                                            },
                                        ),
                                    ],
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .child(
                                    Button::new("export-crash-log")
                                        .ghost()
                                        .small()
                                        .flex_none()
                                        .icon(gpui_kit_assets::IconName::Download)
                                        .label(t("导出日志包"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::ExportCrashLog, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("send-crash-log")
                                        .small()
                                        .flex_none()
                                        .label(t("一键发送崩溃日志"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::SendCrashLog, window, cx);
                                        })),
                                ),
                        ),
                )
            })
            .into_any_element()
    }
}
