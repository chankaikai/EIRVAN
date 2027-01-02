//! LAN peer-to-peer collaborative editing UI + networking.
//!
//! No server anywhere: discovery is UDP broadcast on the local
//! network (the job mDNS does, without a daemon), sync is a
//! direct TCP connection to the sharing machine, and merging
//! is the three-way line merge in `eirvan_sync::collab`
//! (principles from Yjs/Automerge local-first collab: presence
//! is ephemeral, concurrent edits merge, host sequences).
//! The host chooses read-only vs editable and a 6-digit room
//! code gates joining; read-only guests are rejected by the
//! host when they try to push edits, not merely greyed out.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use eirvan_i18n::{t, tf};
use eirvan_sync::collab::{
    Announce, DISCOVERY_PORT, Frame, FrameDecoder, Permission, decode_announce, encode_announce,
    encode_frame, merge3, room_code,
};
use gpui::{Context, IntoElement, ParentElement as _, Styled as _, Window, div, px};
use gpui_component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
};

use super::writing;
use super::{Command, EditorView};

type Writer = Arc<Mutex<TcpStream>>;

pub(super) enum CollabEvent {
    Discovered(String, Announce),
    GuestJoined(u64, Writer),
    GuestFrame(u64, Frame),
    GuestLeft(u64),
    HostFrame(Frame),
    HostClosed(String),
}

struct Guest {
    name: String,
    writer: Writer,
    caret: usize,
}

#[derive(Clone)]
pub(super) struct Discovered {
    pub ip: String,
    pub announce: Announce,
    seen: Instant,
}

pub(super) struct CollabState {
    pub open: bool,
    pub permission: Permission,
    // Host side.
    hosting: bool,
    code: String,
    guests: HashMap<u64, Guest>,
    // Guest side.
    joined: Option<(String, Writer)>, // host label, writer
    joined_permission: Permission,
    // Shared sync state.
    seq: u64,
    last_synced: String,
    history: HashMap<u64, String>,
    last_local: String,
    local_dirty_since: Option<Instant>,
    peers: Vec<String>,
    presence: HashMap<String, usize>,
    pub discovered: Vec<Discovered>,
    status: String,
    stop: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<CollabEvent>>,
    tx: Option<mpsc::Sender<CollabEvent>>,
    poll_started: bool,
    discovery_started: bool,
}

impl Default for CollabState {
    fn default() -> Self {
        Self {
            open: false,
            permission: Permission::Editable,
            hosting: false,
            code: String::new(),
            guests: HashMap::new(),
            joined: None,
            joined_permission: Permission::Editable,
            seq: 0,
            last_synced: String::new(),
            history: HashMap::new(),
            last_local: String::new(),
            local_dirty_since: None,
            peers: Vec::new(),
            presence: HashMap::new(),
            discovered: Vec::new(),
            status: String::new(),
            stop: Arc::new(AtomicBool::new(false)),
            rx: None,
            tx: None,
            poll_started: false,
            discovery_started: false,
        }
    }
}

impl CollabState {
    fn active(&self) -> bool {
        self.hosting || self.joined.is_some()
    }

    fn channel(&mut self) -> mpsc::Sender<CollabEvent> {
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        self.tx.clone().expect("channel just made")
    }
}

fn send(writer: &Writer, frame: &Frame) {
    if let Ok(mut stream) = writer.lock() {
        let _ = stream.write_all(&encode_frame(frame));
    }
}

fn reader_thread(
    mut stream: TcpStream,
    mut on_frame: impl FnMut(Frame) + Send + 'static,
    on_close: impl FnOnce() + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 16384];
        loop {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    for frame in decoder.push(&buf[..n]) {
                        on_frame(frame);
                    }
                }
            }
        }
        on_close();
    });
}

impl EditorView {
    fn collab_name(&self, cx: &Context<Self>) -> String {
        let name = self.shared.online.read(cx).account_username().to_owned();
        if name.trim().is_empty() {
            t("协作者").to_owned()
        } else {
            name
        }
    }

    pub(super) fn collab_open(&mut self, cx: &mut Context<Self>) {
        self.collab.open = true;
        self.collab_start_discovery(cx);
        self.collab_start_poll(cx);
        cx.notify();
    }

    fn collab_start_poll(&mut self, cx: &mut Context<Self>) {
        if self.collab.poll_started {
            return;
        }
        self.collab.poll_started = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if this.update(cx, |this, cx| this.collab_poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn collab_start_discovery(&mut self, cx: &mut Context<Self>) {
        if self.collab.discovery_started {
            return;
        }
        self.collab.discovery_started = true;
        let tx = self.collab.channel();
        let stop = self.collab.stop.clone();
        std::thread::spawn(move || {
            let Ok(socket) = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) else {
                return;
            };
            let _ = socket.set_read_timeout(Some(Duration::from_secs(1)));
            let mut buf = [0u8; 4096];
            while !stop.load(Ordering::Relaxed) {
                if let Ok((n, from)) = socket.recv_from(&mut buf)
                    && let Some(announce) = decode_announce(&buf[..n])
                {
                    let _ = tx.send(CollabEvent::Discovered(from.ip().to_string(), announce));
                }
            }
        });
        let _ = cx;
    }

    pub(super) fn collab_share_toggle(&mut self, cx: &mut Context<Self>) {
        if self.collab.hosting {
            self.collab_stop(cx);
            return;
        }
        let listener = match TcpListener::bind(("0.0.0.0", 0)) {
            Ok(listener) => listener,
            Err(error) => {
                self.report_error(
                    tf("开启共享失败：{error}", &[("error", error.to_string())]),
                    cx,
                );
                return;
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        self.collab.code = room_code(seed);
        self.collab.hosting = true;
        self.collab.seq = 0;
        self.collab.last_synced = self.tab().session.text();
        self.collab.last_local = self.collab.last_synced.clone();
        self.collab.history.clear();
        self.collab
            .history
            .insert(0, self.collab.last_synced.clone());
        self.collab.status = tf(
            "正在共享《{title}》，房间码 {code}（{permission}）",
            &[
                ("title", self.document_name()),
                ("code", self.collab.code.clone()),
                ("permission", t(self.collab.permission.label()).to_owned()),
            ],
        );
        let tx = self.collab.channel();
        let stop = self.collab.stop.clone();
        // Accept loop.
        let accept_tx = tx.clone();
        let accept_stop = stop.clone();
        std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            let mut next_id = 1u64;
            while !accept_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let id = next_id;
                        next_id += 1;
                        let writer: Writer =
                            Arc::new(Mutex::new(stream.try_clone().expect("clone guest stream")));
                        let _ = accept_tx.send(CollabEvent::GuestJoined(id, writer));
                        let frame_tx = accept_tx.clone();
                        let left_tx = accept_tx.clone();
                        reader_thread(
                            stream,
                            move |frame| {
                                let _ = frame_tx.send(CollabEvent::GuestFrame(id, frame));
                            },
                            move || {
                                let _ = left_tx.send(CollabEvent::GuestLeft(id));
                            },
                        );
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        });
        // Announce loop (UDP broadcast, mDNS's job).
        let announce = Announce {
            name: self.collab_name(cx),
            title: self.document_name(),
            tcp_port: port,
            permission: self.collab.permission,
        };
        std::thread::spawn(move || {
            let Ok(socket) = UdpSocket::bind(("0.0.0.0", 0)) else {
                return;
            };
            let _ = socket.set_broadcast(true);
            while !stop.load(Ordering::Relaxed) {
                let _ = socket.send_to(
                    &encode_announce(&announce),
                    ("255.255.255.255", DISCOVERY_PORT),
                );
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        self.collab_start_poll(cx);
        self.report(self.collab.status.clone(), cx);
        cx.notify();
    }

    pub(super) fn collab_join(
        &mut self,
        ip: String,
        port: u16,
        code: String,
        cx: &mut Context<Self>,
    ) {
        let addr = format!("{ip}:{port}");
        let stream = match TcpStream::connect_timeout(
            &addr
                .parse()
                .unwrap_or_else(|_| "127.0.0.1:1".parse().expect("addr")),
            Duration::from_secs(5),
        ) {
            Ok(stream) => stream,
            Err(error) => {
                self.report_error(tf("连接失败：{error}", &[("error", error.to_string())]), cx);
                return;
            }
        };
        let writer: Writer = Arc::new(Mutex::new(stream.try_clone().expect("clone host stream")));
        send(
            &writer,
            &Frame::Hello {
                name: self.collab_name(cx),
                code,
            },
        );
        self.collab.joined = Some((addr, writer));
        self.collab.status = t("已连接，等待共享文档…").to_owned();
        let tx = self.collab.channel();
        let close_tx = tx.clone();
        reader_thread(
            stream,
            move |frame| {
                let _ = tx.send(CollabEvent::HostFrame(frame));
            },
            move || {
                let _ = close_tx.send(CollabEvent::HostClosed("与共享方的连接已断开".to_owned()));
            },
        );
        self.collab_start_poll(cx);
        cx.notify();
    }

    pub(super) fn collab_stop(&mut self, cx: &mut Context<Self>) {
        if self.collab.hosting {
            for guest in self.collab.guests.values() {
                send(&guest.writer, &Frame::Bye);
            }
        }
        if let Some((_, writer)) = &self.collab.joined {
            send(writer, &Frame::Bye);
        }
        self.collab.stop.store(true, Ordering::Relaxed);
        self.collab.stop = Arc::new(AtomicBool::new(false));
        self.collab.discovery_started = false;
        self.collab.hosting = false;
        self.collab.joined = None;
        self.collab.guests.clear();
        self.collab.peers.clear();
        self.collab.status = t("协作已停止").to_owned();
        self.report(t("局域网协作已停止"), cx);
        cx.notify();
    }

    fn collab_apply_remote(
        &mut self,
        text: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.tab().session.text() == text {
            return;
        }
        self.doc_snapshot(false, cx);
        self.tab_mut().session.set_text(text);
        self.tab_mut().preview_editing = None;
        self.preview_markup = None;
        self.preview_markup_tab = None;
        let editor = self.tab().editor.clone();
        let caret = editor.read(cx).selected_range().start.min(text.len());
        editor.update(cx, |editor, cx| {
            if let Some(window) = window {
                editor.set_value(text.to_owned(), window, cx);
            }
            editor.set_selected_range(caret..caret, cx);
        });
        self.collab.last_local = text.to_owned();
        cx.notify();
    }

    fn collab_poll(&mut self, cx: &mut Context<Self>) {
        // Drain network events.
        let events: Vec<CollabEvent> = match &self.collab.rx {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        for event in events {
            match event {
                CollabEvent::Discovered(ip, announce) => {
                    if self.collab.hosting && announce.title == self.document_name() {
                        continue; // our own announce
                    }
                    if let Some(found) = self
                        .collab
                        .discovered
                        .iter_mut()
                        .find(|d| d.ip == ip && d.announce.tcp_port == announce.tcp_port)
                    {
                        found.announce = announce;
                        found.seen = Instant::now();
                    } else {
                        self.collab.discovered.push(Discovered {
                            ip,
                            announce,
                            seen: Instant::now(),
                        });
                    }
                    cx.notify();
                }
                CollabEvent::GuestJoined(id, writer) => {
                    self.collab.guests.insert(
                        id,
                        Guest {
                            name: String::new(),
                            writer,
                            caret: 0,
                        },
                    );
                }
                CollabEvent::GuestLeft(id) => {
                    self.collab.guests.remove(&id);
                    self.collab_broadcast_peers(cx);
                }
                CollabEvent::GuestFrame(id, frame) => self.collab_guest_frame(id, frame, cx),
                CollabEvent::HostFrame(frame) => self.collab_host_frame(frame, cx),
                CollabEvent::HostClosed(reason) => {
                    self.collab.status = reason;
                    self.collab.joined = None;
                    cx.notify();
                }
            }
        }
        self.collab
            .discovered
            .retain(|d| d.seen.elapsed() < Duration::from_secs(7));
        if !self.collab.active() {
            return;
        }
        // Local edits -> sync (debounced 500ms of quiet).
        let text = self.tab().session.text();
        if text != self.collab.last_local {
            self.collab.last_local = text.clone();
            self.collab.local_dirty_since = Some(Instant::now());
        }
        let dirty_ready = self
            .collab
            .local_dirty_since
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(500));
        if dirty_ready && text != self.collab.last_synced {
            self.collab.local_dirty_since = None;
            if self.collab.hosting {
                self.collab.seq += 1;
                self.collab.last_synced = text.clone();
                self.collab.history.insert(self.collab.seq, text.clone());
                self.collab_trim_history();
                let frame = Frame::Synced {
                    seq: self.collab.seq,
                    text,
                    from: self.collab_name(cx),
                };
                for guest in self.collab.guests.values() {
                    if !guest.name.is_empty() {
                        send(&guest.writer, &frame);
                    }
                }
            } else if let Some((_, writer)) = &self.collab.joined {
                if self.collab.joined_permission == Permission::Editable {
                    send(
                        writer,
                        &Frame::Update {
                            base_seq: self.collab.seq,
                            text,
                        },
                    );
                } else {
                    // Read-only: revert to the synced text.
                    let synced = self.collab.last_synced.clone();
                    self.collab_apply_remote(&synced, None, cx);
                    self.report(t("只读共享，不能修改"), cx);
                }
            }
        }
        // Presence heartbeat (ephemeral, Yjs awareness style).
        let caret = self.tab().editor.read(cx).selected_range().start;
        let presence = Frame::Presence {
            name: self.collab_name(cx),
            caret,
        };
        if self.collab.hosting {
            for guest in self.collab.guests.values() {
                if !guest.name.is_empty() {
                    send(&guest.writer, &presence);
                }
            }
        } else if let Some((_, writer)) = &self.collab.joined {
            send(writer, &presence);
        }
    }

    fn collab_trim_history(&mut self) {
        if self.collab.history.len() > 60 {
            let floor = self.collab.seq.saturating_sub(50);
            self.collab.history.retain(|seq, _| *seq >= floor);
        }
    }

    fn collab_broadcast_peers(&mut self, cx: &mut Context<Self>) {
        let peers: Vec<String> = self
            .collab
            .guests
            .values()
            .filter(|g| !g.name.is_empty())
            .map(|g| g.name.clone())
            .collect();
        self.collab.peers = peers.clone();
        let frame = Frame::Peers { peers };
        for guest in self.collab.guests.values() {
            if !guest.name.is_empty() {
                send(&guest.writer, &frame);
            }
        }
        cx.notify();
    }

    fn collab_guest_frame(&mut self, id: u64, frame: Frame, cx: &mut Context<Self>) {
        match frame {
            Frame::Hello { name, code } => {
                let Some(guest) = self.collab.guests.get_mut(&id) else {
                    return;
                };
                if code != self.collab.code {
                    send(
                        &guest.writer,
                        &Frame::Denied {
                            reason: t("房间码不对").to_owned(),
                        },
                    );
                    self.collab.guests.remove(&id);
                    return;
                }
                guest.name = name.clone();
                let writer = guest.writer.clone();
                send(
                    &writer,
                    &Frame::Welcome {
                        title: self.document_name(),
                        text: self.collab.last_synced.clone(),
                        seq: self.collab.seq,
                        permission: self.collab.permission,
                        peers: self.collab.peers.clone(),
                    },
                );
                self.report(tf("{name} 已加入协作", &[("name", name)]), cx);
                self.collab_broadcast_peers(cx);
            }
            Frame::Update { base_seq, text } => {
                if self.collab.permission == Permission::ReadOnly {
                    if let Some(guest) = self.collab.guests.get(&id) {
                        send(
                            &guest.writer,
                            &Frame::Synced {
                                seq: self.collab.seq,
                                text: self.collab.last_synced.clone(),
                                from: self.collab_name(cx),
                            },
                        );
                    }
                    return;
                }
                let base = self
                    .collab
                    .history
                    .get(&base_seq)
                    .cloned()
                    .unwrap_or_else(|| self.collab.last_synced.clone());
                let merged = merge3(&base, &self.collab.last_synced, &text);
                let from = self
                    .collab
                    .guests
                    .get(&id)
                    .map(|g| g.name.clone())
                    .unwrap_or_default();
                self.collab.seq += 1;
                self.collab.last_synced = merged.clone();
                self.collab.history.insert(self.collab.seq, merged.clone());
                self.collab_trim_history();
                self.collab_apply_remote(&merged, None, cx);
                let frame = Frame::Synced {
                    seq: self.collab.seq,
                    text: merged,
                    from,
                };
                for guest in self.collab.guests.values() {
                    if !guest.name.is_empty() {
                        send(&guest.writer, &frame);
                    }
                }
            }
            Frame::Presence { name, caret } => {
                self.collab.presence.insert(name.clone(), caret);
                if let Some(guest) = self.collab.guests.get_mut(&id) {
                    guest.caret = caret;
                }
                // Relay presence to other guests.
                let frame = Frame::Presence { name, caret };
                for (other, guest) in &self.collab.guests {
                    if *other != id && !guest.name.is_empty() {
                        send(&guest.writer, &frame);
                    }
                }
                cx.notify();
            }
            Frame::Bye => {
                self.collab.guests.remove(&id);
                self.collab_broadcast_peers(cx);
            }
            _ => {}
        }
    }

    fn collab_host_frame(&mut self, frame: Frame, cx: &mut Context<Self>) {
        match frame {
            Frame::Welcome {
                title,
                text,
                seq,
                permission,
                peers,
            } => {
                self.collab.seq = seq;
                self.collab.last_synced = text.clone();
                self.collab.joined_permission = permission;
                self.collab.peers = peers;
                self.collab.status = tf(
                    "正在协作《{title}》（{permission}）",
                    &[
                        ("title", title),
                        ("permission", t(permission.label()).to_owned()),
                    ],
                );
                self.collab_apply_remote(&text, None, cx);
                self.report(self.collab.status.clone(), cx);
            }
            Frame::Denied { reason } => {
                self.collab.status = reason.clone();
                self.collab.joined = None;
                self.report_error(reason, cx);
            }
            Frame::Synced { seq, text, from } => {
                let local = self.tab().session.text();
                if local != self.collab.last_synced && local != text {
                    // We typed while this was in flight: merge,
                    // then push the merged result back.
                    let merged = merge3(&self.collab.last_synced, &local, &text);
                    self.collab.seq = seq;
                    self.collab.last_synced = text;
                    self.collab_apply_remote(&merged, None, cx);
                    self.collab.local_dirty_since = Some(Instant::now());
                } else {
                    self.collab.seq = seq;
                    self.collab.last_synced = text.clone();
                    self.collab_apply_remote(&text, None, cx);
                }
                let _ = from;
            }
            Frame::Presence { name, caret } => {
                self.collab.presence.insert(name, caret);
                cx.notify();
            }
            Frame::Peers { peers } => {
                self.collab.peers = peers;
                cx.notify();
            }
            Frame::Bye => {
                self.collab.status = t("共享已结束").to_owned();
                self.collab.joined = None;
                self.report(t("对方已停止共享"), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn collab_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.collab.open {
            return None;
        }
        let mut body = writing::writing_shell(self, "collab", 520., cx)
            .child(writing::panel_header(
                "collab-close",
                t("局域网协作"),
                gpui_kit_assets::IconName::Waypoints,
                Command::CloseCollab,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "纯局域网点对点：广播发现、直连同步，不经过任何服务器。同一个 Wi-Fi/网线下打开本面板就能看到对方共享的文档。",
                    )),
            );
        if !self.collab.status.is_empty() {
            body = body.child(div().text_sm().child(self.collab.status.clone()));
        }
        if self.collab.active() {
            let peers = if self.collab.hosting {
                self.collab
                    .guests
                    .values()
                    .filter(|g| !g.name.is_empty())
                    .map(|g| g.name.clone())
                    .collect::<Vec<_>>()
            } else {
                self.collab.peers.clone()
            };
            body = body
                .child(div().text_sm().child(tf(
                    "协作者：{peers}",
                    &[(
                        "peers",
                        if peers.is_empty() {
                            t("暂无，等对方加入").to_owned()
                        } else {
                            peers.join("、")
                        },
                    )],
                )))
                .children(self.collab.presence.iter().map(|(name, caret)| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            "{name} 光标在第 {caret} 字节处",
                            &[("name", name.clone()), ("caret", caret.to_string())],
                        ))
                }))
                .child(
                    Button::new("collab-stop")
                        .danger()
                        .small()
                        .flex_none()
                        .label(t("停止协作"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::CollabStop, window, cx);
                        })),
                );
        } else {
            body = body
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(div().text_sm().child(t("共享当前文档，权限：")))
                        .child(
                            Button::new("collab-permission")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(format!("{} \u{25be}", t(self.collab.permission.label())))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CollabPermissionToggle, window, cx);
                                })),
                        )
                        .child(
                            Button::new("collab-share")
                                .primary()
                                .small()
                                .flex_none()
                                .label(t("开始共享"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CollabShareToggle, window, cx);
                                })),
                        ),
                )
                .child(div().text_sm().child(t("局域网里正在共享的文档：")));
            if self.collab.discovered.is_empty() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "还没发现，等对方开始共享（几秒内出现）；也可以在下面手动填 IP 加入。",
                        )),
                );
            }
            for (index, found) in self.collab.discovered.iter().enumerate() {
                body = body.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(div().flex_1().min_w(px(180.)).text_sm().child(format!(
                            "《{}》 · {} · {}",
                            found.announce.title,
                            found.announce.name,
                            t(found.announce.permission.label())
                        )))
                        .child(
                            Button::new(("collab-join", index))
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("加入"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(Command::CollabJoin(index), window, cx);
                                })),
                        ),
                );
            }
            body = body.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .w(px(170.))
                            .child(Input::new(&self.collab_ip_input).cleanable(true)),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .child(Input::new(&self.collab_code_input).cleanable(true)),
                    )
                    .child(
                        Button::new("collab-join-manual")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("手动加入"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::CollabJoinManual, window, cx);
                            })),
                    ),
            );
        }
        Some(body.into_any_element())
    }
}
