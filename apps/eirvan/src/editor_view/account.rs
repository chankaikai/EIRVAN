//! Settings「账号」section: email register/login (no mail
//! verification — a one-time recovery code replaces it), device
//! binding list, binding this machine's activation license to
//! the account, password change/reset, and the display profile
//! (username + avatar, synced with the site; mint letter avatar
//! when no image). Publisher entry-visibility can hide the
//! login/register entries while logged out — display only, a
//! logged-in account always keeps this whole section. Every
//! button dispatches a `Command::Account*`, so the remote
//! `account` switch gates
//! all entry points at the dispatch layer. Not logging in never
//! affects activation codes or basic features.

use super::*;

impl EditorView {
    fn account_endpoint(&self, cx: &App) -> Option<String> {
        self.shared.online.read(cx).server_endpoint()
    }

    /// Register or login with the settings inputs. On register
    /// the one-time recovery code lands in `account_note` (and
    /// stays visible in the section) so the user can save it.
    pub(super) fn do_account_auth(&mut self, register: bool, cx: &mut Context<Self>) {
        if self.account_busy {
            return;
        }
        let email = self.account_email_input.read(cx).value().trim().to_owned();
        let password = self.account_password_input.read(cx).value().to_string();
        if email.is_empty() || password.is_empty() {
            self.report(t("先填邮箱和密码"), cx);
            return;
        }
        let Some(endpoint) = self.account_endpoint(cx) else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        let device = eirvan_settings::device::device_code().to_owned();
        let captcha = self
            .account_captcha
            .as_ref()
            .map(|challenge| eirvan_update::CaptchaAnswer {
                captcha_id: challenge.captcha_id.clone(),
                captcha_answer: self
                    .account_captcha_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned(),
            });
        if captcha
            .as_ref()
            .is_some_and(|a| a.captcha_answer.is_empty())
        {
            self.report(t("先填验证码答案"), cx);
            return;
        }
        self.account_busy = true;
        self.account_note = t("正在连接服务器…").to_owned();
        cx.notify();
        let work = cx.background_spawn(async move {
            if register {
                eirvan_update::account_register_with_captcha(
                    &endpoint,
                    &email,
                    &password,
                    &device,
                    captcha.as_ref(),
                )
            } else {
                eirvan_update::account_login_with_captcha(
                    &endpoint,
                    &email,
                    &password,
                    &device,
                    captcha.as_ref(),
                )
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.account_busy = false;
                match result {
                    Ok(outcome) => {
                        this.account_captcha = None;
                        this.account_delete_armed = false;
                        if let Some(foreign) = &outcome.foreign_login {
                            let place = |place: &eirvan_update::LoginPlace| {
                                [place.country.clone(), place.region.clone(), place.city.clone()]
                                    .into_iter()
                                    .filter(|part| !part.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            };
                            this.account_foreign_note = tf(
                                "异地登录提醒：这次登录在 {current}，上次在 {previous}（{at} UTC）。不是你本人登录的话，尽快改密码。",
                                &[
                                    ("current", place(&foreign.current)),
                                    ("previous", place(&foreign.previous)),
                                    ("at", eirvan_update::format_unix_ms(foreign.previous.at_ms)),
                                ],
                            );
                        } else {
                            this.account_foreign_note.clear();
                        }
                        let email = outcome.info.email.clone();
                        if register && !outcome.recovery_code.is_empty() {
                            this.account_note = tf(
                                "注册成功。恢复码（只显示这一次，忘了密码靠它重置，请立刻保存）：{code}",
                                &[("code", outcome.recovery_code.clone())],
                            );
                        } else {
                            this.account_note =
                                tf("已登录：{email}", &[("email", email.clone())]);
                        }
                        this.shared
                            .online
                            .update(cx, |online, cx| online.set_account(&outcome, cx));
                        this.report(tf("已登录：{email}", &[("email", email)]), cx);
                    }
                    Err(error) => {
                        if error.captcha_required {
                            this.do_account_refresh_captcha(cx);
                        }
                        // Device-limit errors carry the bound list:
                        // show it so the user knows what to unbind.
                        this.account_note = if error.devices.is_empty() {
                            error.message.clone()
                        } else {
                            format!(
                                "{}\n{}",
                                error.message,
                                error
                                    .devices
                                    .iter()
                                    .map(|d| d.device_code.clone())
                                    .collect::<Vec<_>>()
                                    .join("、")
                            )
                        };
                        this.report(error.message, cx);
                    }
                }
                this.shared.notify_all(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Fetches a fresh captcha challenge (first shown when the
    /// server answers `captcha_required`, refreshed on demand).
    pub(super) fn do_account_refresh_captcha(&mut self, cx: &mut Context<Self>) {
        let Some(endpoint) = self.account_endpoint(cx) else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        let work = cx.background_spawn(async move { eirvan_update::fetch_captcha(&endpoint) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(challenge) => {
                        this.account_captcha = Some(challenge);
                        this.account_note = t("失败次数有点多，先答一下验证码再试").to_owned();
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Starts account deletion: first click arms the confirm,
    /// second (with the password filled above) sends it. The
    /// account then sits in its cooling-off period.
    pub(super) fn do_account_delete(&mut self, cx: &mut Context<Self>) {
        if !self.account_delete_armed {
            self.account_delete_armed = true;
            self.account_note = t(
                "注销账号：上方密码框填当前密码，再点一次「确认注销」。提交后进入冷静期，冷静期内可取消注销；到期账号与绑定关系会被删除，本机激活码不受影响。",
            )
            .to_owned();
            cx.notify();
            return;
        }
        let password = self.account_password_input.read(cx).value().to_string();
        if password.is_empty() {
            self.report(t("注销要填当前密码（上方密码框）"), cx);
            return;
        }
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let Some(endpoint) = endpoint else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        self.account_busy = true;
        cx.notify();
        let work = cx.background_spawn(async move {
            eirvan_update::delete_account(&endpoint, &token, &password)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.account_busy = false;
                this.account_delete_armed = false;
                match result {
                    Ok(outcome) => {
                        this.account_note = tf(
                            "注销已提交：冷静期 {days} 天，{purge}（UTC）后账号将被删除。冷静期内点「取消注销」可恢复。",
                            &[
                                ("days", outcome.cooling_days.to_string()),
                                ("purge", eirvan_update::format_unix_ms(outcome.purge_after_ms)),
                            ],
                        );
                        this.shared.online.update(cx, |online, cx| online.heartbeat(cx));
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Cancels a pending account deletion inside the cooling-off
    /// period.
    pub(super) fn do_account_cancel_delete(&mut self, cx: &mut Context<Self>) {
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let Some(endpoint) = endpoint else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        self.account_busy = true;
        cx.notify();
        let work =
            cx.background_spawn(
                async move { eirvan_update::cancel_delete_account(&endpoint, &token) },
            );
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.account_busy = false;
                match result {
                    Ok(()) => {
                        this.account_note = t("已取消注销，账号恢复正常").to_owned();
                        this.shared
                            .online
                            .update(cx, |online, cx| online.heartbeat(cx));
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 注销账号 block in the logged-in account rows: cooling-off
    /// state with a cancel entry, or the delete entry itself.
    fn account_delete_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let requested_ms = self.shared.online.read(cx).account_delete_requested_ms();
        if requested_ms > 0 {
            return v_flex()
                .gap_2()
                .child(div().text_sm().text_color(cx.theme().danger).child(tf(
                    "账号注销冷静期中（{at} UTC 提交）：到期后账号将被删除，现在取消还来得及。",
                    &[("at", eirvan_update::format_unix_ms(requested_ms))],
                )))
                .child(
                    h_flex().child(
                        Button::new("account-cancel-delete")
                            .small()
                            .label(t("取消注销"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::AccountCancelDelete, window, cx);
                            })),
                    ),
                )
                .into_any_element();
        }
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "注销账号：提交后进入冷静期，冷静期内可取消；到期账号与绑定关系删除，本机激活码不受影响。",
                    )),
            )
            .child(
                h_flex().child(
                    Button::new("account-delete")
                        .small()
                        .ghost()
                        .label(if self.account_delete_armed {
                            t("确认注销（先在上方密码框填当前密码）")
                        } else {
                            t("注销账号")
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::AccountDelete, window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    pub(super) fn do_account_logout(&mut self, cx: &mut Context<Self>) {
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        self.shared
            .online
            .update(cx, |online, cx| online.clear_account(cx));
        self.account_note.clear();
        self.account_captcha = None;
        self.account_foreign_note.clear();
        self.account_delete_armed = false;
        self.report(t("已退出登录"), cx);
        if let Some(endpoint) = endpoint
            && !token.is_empty()
        {
            // Best-effort server-side revocation; local logout
            // already happened either way.
            cx.background_spawn(async move {
                let _ = eirvan_update::account_logout(&endpoint, &token);
            })
            .detach();
        }
        self.shared.notify_all(cx);
        cx.notify();
    }

    /// Refresh the account snapshot (devices/entitlement).
    pub(super) fn do_account_refresh(&mut self, cx: &mut Context<Self>) {
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let (Some(endpoint), false) = (endpoint, token.is_empty()) else {
            return;
        };
        let work = cx.background_spawn(async move { eirvan_update::account_me(&endpoint, &token) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(info) => {
                        this.shared.online.update(cx, |online, cx| {
                            online.apply_account_info(info);
                            online.heartbeat(cx);
                        });
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Fetches recent sign-ins so a foreign-login warning can
    /// be checked after the fact (settings「账号」list below).
    pub(super) fn do_account_login_history(&mut self, cx: &mut Context<Self>) {
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let (Some(endpoint), false) = (endpoint, token.is_empty()) else {
            self.report(t("先登录账号，再看登录记录"), cx);
            return;
        };
        self.account_note = t("正在查询登录记录…").to_owned();
        cx.notify();
        let work =
            cx.background_spawn(
                async move { eirvan_update::account_login_history(&endpoint, &token) },
            );
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(history) => {
                        this.account_note = if history.is_empty() {
                            t("暂无登录记录").to_owned()
                        } else {
                            tf(
                                "最近 {count} 次登录记录在下方，标「异地」的请确认是不是你本人",
                                &[("count", history.len().to_string())],
                            )
                        };
                        this.account_login_history = history;
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn do_account_change_password(&mut self, cx: &mut Context<Self>) {
        let old = self.account_password_input.read(cx).value().to_string();
        let new = self.account_new_password_input.read(cx).value().to_string();
        if old.is_empty() || new.is_empty() {
            self.report(t("改密码要填旧密码（上方密码框）和新密码"), cx);
            return;
        }
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let Some(endpoint) = endpoint else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        let logout_others = self.account_logout_others;
        let work = cx.background_spawn(async move {
            eirvan_update::account_change_password_with_options(
                &endpoint,
                &token,
                &old,
                &new,
                logout_others,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(revoked) => {
                        this.account_note = if logout_others {
                            tf(
                                "密码已修改，其他设备已下线（{count} 个会话），需要重新登录",
                                &[("count", revoked.to_string())],
                            )
                        } else {
                            t("密码已修改，其他设备保持登录").to_owned()
                        };
                        this.report(t("密码已修改"), cx);
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Saves the username from the profile box.
    pub(super) fn do_account_save_profile(&mut self, cx: &mut Context<Self>) {
        let username = self
            .account_username_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if username.is_empty() {
            self.report(t("先填用户名（2–24 字）"), cx);
            return;
        }
        self.do_account_profile_update(Some(username), None, cx);
    }

    /// Clears the avatar back to the mint letter avatar.
    pub(super) fn do_account_clear_avatar(&mut self, cx: &mut Context<Self>) {
        self.do_account_profile_update(None, Some(String::new()), cx);
    }

    fn do_account_profile_update(
        &mut self,
        username: Option<String>,
        avatar: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.account_busy {
            return;
        }
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let Some(endpoint) = endpoint else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        self.account_busy = true;
        cx.notify();
        let work = cx.background_spawn(async move {
            eirvan_update::account_update_profile(
                &endpoint,
                &token,
                username.as_deref(),
                avatar.as_deref(),
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.account_busy = false;
                match result {
                    Ok(info) => {
                        this.account_note = t("资料已保存，官网和管理端同步显示").to_owned();
                        this.shared.online.update(cx, |online, cx| {
                            online.apply_account_info(info);
                            online.heartbeat(cx);
                        });
                        this.report(t("资料已保存"), cx);
                    }
                    Err(error) => this.report(error.message, cx),
                }
                this.shared.notify_all(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Picks an image file, downscales it to a 256px PNG
    /// (well under the server's 128KB cap) and uploads it as
    /// the avatar. PNG/JPEG input (the image crate's formats);
    /// anything else gets a plain-words refusal.
    pub(super) fn do_account_upload_avatar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("选择头像图片（PNG/JPEG，会自动缩小）").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.first()
            {
                let path = path.clone();
                let prepared = cx
                    .background_spawn(async move { prepare_avatar_data_url(&path) })
                    .await;
                this.update_in(cx, |this, _, cx| match prepared {
                    Ok(data_url) => this.do_account_profile_update(None, Some(data_url), cx),
                    Err(message) => this.report(message, cx),
                })
                .ok();
            }
        })
        .detach();
    }

    /// Avatar element: uploaded image, else the mint letter
    /// avatar (username initial, white on mint — same rule as
    /// the site and the admin list).
    pub(super) fn account_avatar_element_for(
        &self,
        username: &str,
        avatar: &str,
        size: f32,
    ) -> gpui::AnyElement {
        if !avatar.is_empty() {
            let cached = {
                let cache = self.account_avatar_cache.borrow();
                cache
                    .as_ref()
                    .filter(|(key, _)| key == avatar)
                    .map(|(_, image)| image.clone())
            };
            let image = cached.or_else(|| {
                let image = decode_avatar_image(avatar)?;
                *self.account_avatar_cache.borrow_mut() = Some((avatar.to_owned(), image.clone()));
                Some(image)
            });
            if let Some(image) = image {
                return div()
                    .flex_none()
                    .w(px(size))
                    .h(px(size))
                    .rounded_full()
                    .overflow_hidden()
                    .child(
                        gpui::img(image)
                            .w(px(size))
                            .h(px(size))
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .into_any_element();
            }
        }
        div()
            .flex_none()
            .w(px(size))
            .h(px(size))
            .rounded_full()
            // Brand mint letter avatar (theme-independent).
            .bg(rgb(0x0f7a57))
            .text_color(rgb(0xffffff))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .justify_center()
            .child(eirvan_update::avatar_initial(username))
            .into_any_element()
    }

    /// Forgot-password reset with the recovery code; the fresh
    /// recovery code replaces the old one and is shown once.
    pub(super) fn do_account_reset_password(&mut self, cx: &mut Context<Self>) {
        let email = self.account_email_input.read(cx).value().trim().to_owned();
        let recovery = self
            .account_recovery_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let new = self.account_new_password_input.read(cx).value().to_string();
        if email.is_empty() || recovery.is_empty() || new.is_empty() {
            self.report(t("重置密码要填邮箱、恢复码和新密码"), cx);
            return;
        }
        let Some(endpoint) = self.account_endpoint(cx) else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        let work = cx.background_spawn(async move {
            eirvan_update::account_reset_password(&endpoint, &email, &recovery, &new)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(code) => {
                        this.account_note = tf(
                            "密码已重置，用新密码登录。新恢复码（只显示这一次，请保存）：{code}",
                            &[("code", code)],
                        );
                        this.report(t("密码已重置，用新密码登录"), cx);
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn do_account_unbind(&mut self, device: String, cx: &mut Context<Self>) {
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let Some(endpoint) = endpoint else {
            return;
        };
        let work = cx.background_spawn(async move {
            eirvan_update::account_unbind_device(&endpoint, &token, &device)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.report(t("已解绑该设备"), cx);
                        this.do_account_refresh(cx);
                    }
                    Err(error) => this.report(error.message, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Bind this machine's activation license to the account so
    /// timed-license entitlement follows the account to its
    /// other devices (permanent codes stay machine-bound).
    pub(super) fn do_account_bind_license(&mut self, cx: &mut Context<Self>) {
        let code = self.shared.settings().activation_code;
        let license_id = {
            let online = self.shared.online.read(cx);
            match online.verify_activation(&code) {
                Ok(activation) => activation.license_id,
                Err(_) => String::new(),
            }
        };
        if license_id.is_empty() {
            self.report(t("本机还没有有效激活码，先在上方激活再绑定账号"), cx);
            return;
        }
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        let Some(endpoint) = endpoint else {
            self.report(t("服务器未配置，账号功能不可用"), cx);
            return;
        };
        let work = cx.background_spawn(async move {
            eirvan_update::account_bind_license(&endpoint, &token, &license_id)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(info) => {
                        this.shared.online.update(cx, |online, cx| {
                            online.apply_account_info(info);
                            online.heartbeat(cx);
                        });
                        this.account_note =
                            t("激活码已绑定账号，时限权益在账号其他设备上也能用").to_owned();
                        this.report(t("激活码已绑定账号"), cx);
                    }
                    Err(error) => this.report(error.message, cx),
                }
                this.shared.notify_all(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The「账号」block under settings「激活」.
    pub(super) fn account_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let online = self.shared.online.read(cx);
        let email = online.account_email().to_owned();
        let username = online.account_username().to_owned();
        let avatar = online.account_avatar().to_owned();
        let visibility = online.entry_visibility();
        let info = online.account_info().cloned();
        let entitled = online.account_entitled();
        let this_device = eirvan_settings::device::device_code().to_owned();
        // Entry visibility (publisher switch, default shown):
        // while logged out, hidden login+register entries hide
        // the whole section; one hidden entry hides just its
        // button/form. Logged in: always the full section.
        if email.is_empty() && !visibility.show_login && !visibility.show_register {
            return div().into_any_element();
        }
        let mut rows = v_flex()
            .gap_2()
            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(t("账号")))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "注册账号后，激活码可以绑定账号，时限权益在账号绑定的其他电脑上也能用（默认每账号 3 台）。注册不需要邮箱验证，成功后会给一个恢复码，忘了密码靠它重置——只显示一次，务必保存。不登录不影响激活码和基本功能。",
                    )),
            );
        if email.is_empty() {
            rows = rows
                .child(Input::new(&self.account_email_input).cleanable(true))
                .child(Input::new(&self.account_password_input).cleanable(true))
                .child(
                    h_flex()
                        .gap_2()
                        .when(visibility.show_login, |this| {
                            this.child(
                                Button::new("account-login")
                                    .small()
                                    .label(t("登录"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::AccountLogin, window, cx);
                                    })),
                            )
                        })
                        .when(visibility.show_register, |this| {
                            this.child(
                                Button::new("account-register")
                                    .small()
                                    .ghost()
                                    .label(t("注册新账号"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::AccountRegister, window, cx);
                                    })),
                            )
                        }),
                )
                .when_some(self.account_captcha.clone(), |this, challenge| {
                    this.child(div().text_sm().child(tf(
                        "验证码：{question}",
                        &[("question", challenge.question.clone())],
                    )))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.account_captcha_input).cleanable(true)),
                            )
                            .child(
                                Button::new("account-captcha-refresh")
                                    .small()
                                    .ghost()
                                    .flex_none()
                                    .label(t("换一题"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(Command::AccountRefreshCaptcha, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t("填好答案后，再点上面的「登录」或「注册新账号」")),
                    )
                })
                .when(visibility.show_login, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(
                                "忘了密码：填邮箱、恢复码和新密码（下方），点「用恢复码重置密码」",
                            )),
                    )
                    .child(Input::new(&self.account_recovery_input).cleanable(true))
                    .child(Input::new(&self.account_new_password_input).cleanable(true))
                    .child(
                        Button::new("account-reset")
                            .small()
                            .ghost()
                            .label(t("用恢复码重置密码"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::AccountResetPassword, window, cx);
                            })),
                    )
                });
        } else {
            rows = rows
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(self.account_avatar_element_for(&username, &avatar, 40.))
                        .child(
                            v_flex()
                                .gap_1()
                                .child(div().text_sm().font_weight(
                                    gpui::FontWeight::SEMIBOLD,
                                ).child(if username.is_empty() {
                                    email.clone()
                                } else {
                                    username.clone()
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(tf(
                                            "已登录：{email}",
                                            &[("email", email.clone())],
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "用户名和头像与官网同一套，改完同步显示；不传头像时显示薄荷底字母头像。",
                        )),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.account_username_input).cleanable(true)),
                        )
                        .child(
                            Button::new("account-save-profile")
                                .small()
                                .flex_none()
                                .label(t("保存用户名"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(
                                        Command::AccountSaveProfile,
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("account-upload-avatar")
                                .small()
                                .ghost()
                                .label(t("上传头像"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(
                                        Command::AccountUploadAvatar,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .when(!avatar.is_empty(), |this| {
                            this.child(
                                Button::new("account-clear-avatar")
                                    .small()
                                    .ghost()
                                    .label(t("清除头像"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::AccountClearAvatar,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if entitled {
                            t("账号权益生效中：高级功能已解锁").to_owned()
                        } else {
                            t("账号暂无权益：把本机激活码绑定账号后，时限权益可跨设备使用")
                                .to_owned()
                        }),
                );
            if let Some(info) = &info {
                rows = rows.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            "已绑定设备 {count}/{limit} 台",
                            &[
                                ("count", info.devices.len().to_string()),
                                ("limit", info.device_limit.to_string()),
                            ],
                        )),
                );
                for (index, device) in info.devices.iter().enumerate() {
                    let code = device.device_code.clone();
                    let is_this = code == this_device;
                    rows = rows.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().text_sm().child(if is_this {
                                tf("{code}（本机）", &[("code", code.clone())])
                            } else {
                                code.clone()
                            }))
                            .child(
                                Button::new(("account-unbind", index))
                                    .small()
                                    .ghost()
                                    .flex_none()
                                    .label(t("解绑"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::AccountUnbindDevice(code.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    );
                }
            }
            rows = rows
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("account-bind-license")
                                .small()
                                .label(t("把本机激活码绑定账号"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AccountBindLicense, window, cx);
                                })),
                        )
                        .child(
                            Button::new("account-refresh")
                                .small()
                                .ghost()
                                .label(t("刷新账号状态"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AccountRefresh, window, cx);
                                })),
                        )
                        .child(
                            Button::new("account-login-history")
                                .small()
                                .ghost()
                                .label(t("查看登录记录"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AccountLoginHistory, window, cx);
                                })),
                        )
                        .child(
                            Button::new("account-logout")
                                .small()
                                .ghost()
                                .label(t("退出登录"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AccountLogout, window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("改密码：上方密码框填旧密码，下方填新密码")),
                )
                .child(Input::new(&self.account_password_input).cleanable(true))
                .child(Input::new(&self.account_new_password_input).cleanable(true))
                .child(
                    h_flex().child(
                        Button::new("account-logout-others")
                            .small()
                            .ghost()
                            .selected(self.account_logout_others)
                            .label(if self.account_logout_others {
                                t("☑ 改密码后其他设备下线")
                            } else {
                                t("☐ 改密码后其他设备下线")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.account_logout_others = !this.account_logout_others;
                                cx.notify();
                            })),
                    ),
                )
                .child(
                    Button::new("account-change-password")
                        .small()
                        .ghost()
                        .label(t("修改密码"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::AccountChangePassword, window, cx);
                        })),
                )
                .children(self.account_login_history.iter().take(10).map(|entry| {
                    let place = [
                        entry.country.clone(),
                        entry.region.clone(),
                        entry.city.clone(),
                    ]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                    let place = if place.is_empty() {
                        t("地点未知").to_owned()
                    } else {
                        place
                    };
                    div()
                        .text_xs()
                        .text_color(if entry.foreign {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(tf(
                            "{at} UTC · {place} · {device}{foreign}",
                            &[
                                ("at", eirvan_update::format_unix_ms(entry.at_ms)),
                                ("place", place),
                                (
                                    "device",
                                    if entry.device_code.is_empty() {
                                        t("官网登录").to_owned()
                                    } else {
                                        entry.device_code.clone()
                                    },
                                ),
                                (
                                    "foreign",
                                    if entry.foreign {
                                        t(" · 异地").to_owned()
                                    } else {
                                        String::new()
                                    },
                                ),
                            ],
                        ))
                        .into_any_element()
                }))
                .when(!self.account_foreign_note.is_empty(), |this| {
                    this.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(self.account_foreign_note.clone()),
                    )
                })
                .child(self.account_delete_rows(cx));
        }
        if !self.account_note.is_empty() {
            rows = rows.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(self.account_note.clone()),
            );
        }
        rows.into_any_element()
    }
}

/// Decodes an avatar data URL into a GPUI image (png/jpeg/webp).
fn decode_avatar_image(avatar: &str) -> Option<Arc<gpui::Image>> {
    let (meta, b64) = avatar.split_once(";base64,")?;
    let format = match meta {
        "data:image/png" => gpui::ImageFormat::Png,
        "data:image/jpeg" => gpui::ImageFormat::Jpeg,
        "data:image/webp" => gpui::ImageFormat::Webp,
        _ => return None,
    };
    let bytes = eirvan_update::base64_decode(b64)?;
    if bytes.is_empty() || bytes.len() > 128 * 1024 {
        return None;
    }
    Some(Arc::new(gpui::Image {
        format,
        bytes,
        id: image_id_of(avatar),
    }))
}

/// Reads an image file and returns a 256px PNG avatar data URL
/// (center-cropped square, well under the 128KB server cap).
fn prepare_avatar_data_url(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| tf("读头像文件失败：{error}", &[("error", error.to_string())]))?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(t("头像文件太大了，换一张 16MB 以内的图片").to_owned());
    }
    let decoded = image::load_from_memory(&bytes)
        .map_err(|_| t("这张图读不出来，换一张 PNG/JPEG 图片").to_owned())?;
    let side = decoded.width().min(decoded.height()).max(1);
    let x = (decoded.width() - side) / 2;
    let y = (decoded.height() - side) / 2;
    let square = decoded.crop_imm(x, y, side, side).thumbnail(256, 256);
    let mut png = std::io::Cursor::new(Vec::new());
    square
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| t("头像处理失败，换一张图再试").to_owned())?;
    let png = png.into_inner();
    if png.len() <= 128 * 1024 {
        return Ok(format!(
            "data:image/png;base64,{}",
            eirvan_update::base64_encode(&png)
        ));
    }
    // Noisy photo: PNG blows the cap, JPEG does not.
    let mut jpeg = std::io::Cursor::new(Vec::new());
    square
        .to_rgb8()
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .map_err(|_| t("头像处理失败，换一张图再试").to_owned())?;
    let jpeg = jpeg.into_inner();
    if jpeg.len() > 128 * 1024 {
        return Err(t("头像处理后还是超过 128KB，换一张简单点的图").to_owned());
    }
    Ok(format!(
        "data:image/jpeg;base64,{}",
        eirvan_update::base64_encode(&jpeg)
    ))
}
