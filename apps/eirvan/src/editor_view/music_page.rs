//! Ambient music page （氛围音音乐页）: an independent workspace
//! panel (dock panel `eirvan.ambient`, draggable/mergeable like
//! the library), not a tool-dialog popup. Layout follows music
//! apps: now-playing card with cover art and transport controls
//! on top, playlist rail, then the selected playlist's tracks.
//!
//! Core logic (catalogue, playlists, player engine, link
//! extraction) lives in `eirvan_audio::music`; this module is
//! presentation plus file picking. Every entry point (ribbon,
//! menu, right-click, Ctrl+Alt+A, tool search, settings) funnels
//! through `Command` dispatch, so the `ambient_sound` registry
//! switch gates them all; stopping/pausing is exempt so a remote
//! switch-off can never trap sound playing.
//!
//! Boundaries, stated in the UI and the guide: playlist-link
//! extraction reads only the public track list (title + artist)
//! a share link exposes — it does not download songs, log into
//! accounts or bypass paywalls; entries play after the user
//! matches them to local files they already own. Built-in tracks
//! are real CC0 recordings (docs/audio-licenses.md) trimmed to
//! short seamless loops; cover art is program-generated.

use super::*;
use eirvan_audio::music::{
    BUILTIN_TRACKS, COVER_PRESETS, ExtractedPlaylist, Library, MusicPlayer, PlayMode,
    PlaybackStatus, Playlist, PlaylistService, SLEEP_PRESETS, Track, TrackSource, builtin_track,
    export_m3u8, import_m3u8, is_audio_path, match_local_files, next_index, parse_extracted,
    parse_playlist_link, prev_index, probe_duration, resolve_redirect_url, title_artist_from_path,
};

/// Shared music state: one library + one player per app, so
/// windows never stack two sounds or overwrite each other's
/// playlists.
pub(super) struct MusicShared {
    pub(super) library: Library,
    pub(super) player: MusicPlayer,
    /// Playlist the current queue came from.
    pub(super) current_playlist: Option<u64>,
    finished_seen: u64,
    sleep_seen: u64,
    tick_gen: u64,
    /// Generation for the debounced volume save (slider drags
    /// fire per mouse-move; the library JSON must not be
    /// rewritten synchronously on every event).
    volume_save_gen: u64,
}

pub(super) type SharedMusic = Rc<RefCell<MusicShared>>;

pub(super) fn music_library_path() -> PathBuf {
    eirvan_settings::user_data_dir().join("music-library.json")
}

fn music_covers_dir() -> PathBuf {
    eirvan_settings::user_data_dir().join("music-covers")
}

pub(super) fn load_shared_music() -> SharedMusic {
    let library = Library::load(&music_library_path());
    let player = MusicPlayer::new();
    player.set_volume(library.clamped_volume());
    Rc::new(RefCell::new(MusicShared {
        library,
        player,
        current_playlist: None,
        finished_seen: 0,
        sleep_seen: 0,
        tick_gen: 0,
        volume_save_gen: 0,
    }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MusicRename {
    Playlist(u64),
    Track(u64, u64),
}

/// Per-window music page UI state (the library/player are shared).
#[derive(Default)]
pub(super) struct MusicUi {
    pub(super) selected: Option<u64>,
    pub(super) rename: Option<MusicRename>,
    pub(super) cover_picker: bool,
    pub(super) note: String,
    pub(super) extracting: bool,
    /// Playlist awaiting delete confirmation (two-step, so a
    /// stray click cannot wipe a list).
    pub(super) confirm_delete: Option<u64>,
    /// Last extracted list, shown for picking songs into a
    /// playlist (extraction no longer auto-creates one).
    pub(super) extracted: Option<(PlaylistService, ExtractedPlaylist)>,
    /// Track index whose 「加入歌单」picker is open
    /// (`usize::MAX` = add the whole extracted list).
    pub(super) extract_picker: Option<usize>,
}

fn icon_by_name(name: &str) -> gpui_kit_assets::IconName {
    use gpui_kit_assets::IconName as Icon;
    match name {
        "cloud-rain" => Icon::CloudRain,
        "house" => Icon::House,
        "cloud-lightning" => Icon::CloudLightning,
        "waves" => Icon::WavesHorizontal,
        "droplets" => Icon::Droplets,
        "bird" => Icon::Bird,
        "bug" => Icon::Bug,
        "flame" => Icon::Flame,
        "wind" => Icon::Wind,
        "leaf" => Icon::Leaf,
        "coffee" => Icon::Coffee,
        "building-2" => Icon::Building2,
        "train-front" => Icon::TrainFront,
        "plane" => Icon::Plane,
        "keyboard" => Icon::Keyboard,
        "cat" => Icon::Cat,
        "audio-lines" => Icon::AudioLines,
        "bell" => Icon::Bell,
        "tree-pine" => Icon::TreePine,
        "heart" => Icon::Heart,
        "star" => Icon::Star,
        "sun" => Icon::Sun,
        "snowflake" => Icon::Snowflake,
        _ => Icon::Music,
    }
}

fn format_clock(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

impl EditorView {
    pub(super) fn save_music_library(&self) {
        let shared = self.shared.music.borrow();
        let _ = shared.library.save(&music_library_path());
    }

    pub(super) fn music_selected_playlist(&self) -> Option<u64> {
        let shared = self.shared.music.borrow();
        self.music_ui
            .selected
            .filter(|id| shared.library.playlist(*id).is_some())
            .or_else(|| shared.library.playlists.first().map(|playlist| playlist.id))
    }

    /// Opens (or folds) the music panel. This is what every
    /// 氛围音 entry point does now; the old synth toggle lives on
    /// as the typing-click switch in settings.
    pub(super) fn toggle_music_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock_enabled(cx) && self.panel_displayed(PanelKind::Ambient, cx) {
            self.close_panel(PanelKind::Ambient, window, cx);
        } else {
            self.open_panel(PanelKind::Ambient, window, cx);
        }
        cx.notify();
    }

    pub(super) fn music_playing(&self) -> bool {
        self.shared.music.borrow().player.snapshot().status == PlaybackStatus::Playing
    }

    /// Stops the old synthesized ambient loop (rain/fire/wind)
    /// when real playback starts, so two rains never stack.
    /// Typing clicks are separate and stay.
    fn stop_synth_ambient(&mut self, cx: &mut Context<Self>) {
        let settings = self.shared.settings();
        if settings.ambient_enabled && settings.ambient_kind != "typing" {
            self.shared.update_settings(|settings| {
                settings.ambient_enabled = false;
            });
            self.shared.sync_ambient(cx);
        }
    }

    pub(super) fn music_play_at(
        &mut self,
        playlist_id: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let track = {
            let shared = self.shared.music.borrow();
            shared
                .library
                .playlist(playlist_id)
                .and_then(|playlist| playlist.tracks.get(index).cloned())
        };
        let Some(track) = track else {
            return false;
        };
        if !track.playable() {
            self.music_ui.note = if matches!(track.source, TrackSource::Remote { .. }) {
                t("这首只有歌名（从歌单链接提取的清单），先点「匹配本地文件」选你电脑里已有的音频文件夹，匹配上就能播。")
                    .to_owned()
            } else {
                t("这首歌的文件找不到了，可能被移动或删除了。").to_owned()
            };
            cx.notify();
            return false;
        }
        self.stop_synth_ambient(cx);
        {
            let mut shared = self.shared.music.borrow_mut();
            shared.current_playlist = Some(playlist_id);
            let repeat_one = shared.library.mode == PlayMode::RepeatOne;
            shared.player.set_volume(shared.library.clamped_volume());
            if !shared.player.play_track(&track, repeat_one) {
                return false;
            }
        }
        self.music_ui.selected = Some(playlist_id);
        self.music_ui.note.clear();
        self.music_start_ticker(window, cx);
        self.report(
            tf("正在播放：{title}", &[("title", t_owned_title(&track))]),
            cx,
        );
        cx.notify();
        true
    }

    /// Volume from the slider: applies immediately, renders
    /// coalesced to the next frame, and persists debounced —
    /// a drag fires this per mouse-move, and rewriting the
    /// library JSON synchronously each time (plus a full-shell
    /// notify per event) was a visible drag lag.
    pub(super) fn music_set_volume(
        &mut self,
        volume: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let volume = volume.clamp(0.0, 1.0);
        let generation = {
            let mut shared = self.shared.music.borrow_mut();
            shared.library.volume = volume;
            shared.player.set_volume(volume);
            shared.volume_save_gen += 1;
            shared.volume_save_gen
        };
        self.queue_drag_frame(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            this.update_in(cx, |this, _, _| {
                if this.shared.music.borrow().volume_save_gen == generation {
                    this.save_music_library();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 1 s ticker while playing: refreshes progress, advances
    /// the queue when a track ends, reports sleep-timer stop.
    /// Generation-guarded so restarts never stack tickers.
    /// The progress clock only shows whole seconds, and a
    /// notify rebuilds the whole shell, so ticking faster —
    /// or notifying while the panel is not even displayed —
    /// was pure lag (worst while a silent loop "played"
    /// forever and the ticker never stopped).
    fn music_start_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = {
            let mut shared = self.shared.music.borrow_mut();
            shared.tick_gen += 1;
            shared.tick_gen
        };
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
                let keep = this
                    .update_in(cx, |this, window, cx| {
                        let (snapshot, current) = {
                            let shared = this.shared.music.borrow();
                            if shared.tick_gen != generation {
                                return false;
                            }
                            (shared.player.snapshot(), shared.current_playlist)
                        };
                        let (finished, slept) = {
                            let mut shared = this.shared.music.borrow_mut();
                            let finished = snapshot.finished_generation > shared.finished_seen;
                            let slept = snapshot.sleep_generation > shared.sleep_seen;
                            shared.finished_seen = snapshot.finished_generation;
                            shared.sleep_seen = snapshot.sleep_generation;
                            (finished, slept)
                        };
                        if slept {
                            this.report(t("定时播放结束，已淡出停止"), cx);
                        }
                        if finished && !slept {
                            this.music_advance(current, snapshot.track_id, false, window, cx);
                        }
                        let mut changed = finished || slept;
                        if let Some(error) = &snapshot.error {
                            let note = tf("播放失败：{error}", &[("error", error.clone())]);
                            if this.music_ui.note != note {
                                this.music_ui.note = note;
                                changed = true;
                            }
                        }
                        // Progress only needs a repaint while the
                        // panel is actually on screen; queue
                        // advance / sleep / errors above already
                        // notified through report/music_advance.
                        if changed || this.panel_displayed(PanelKind::Ambient, cx) {
                            cx.notify();
                        }
                        snapshot.status != PlaybackStatus::Stopped
                            || snapshot.sleep_remaining.is_some()
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// Moves the queue after a track ended (`manual` = next
    /// button), skipping entries without audio.
    fn music_advance(
        &mut self,
        playlist_id: Option<u64>,
        from_track_id: u64,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(playlist_id) = playlist_id.or_else(|| self.music_selected_playlist()) else {
            return;
        };
        let (mode, len, current) = {
            let shared = self.shared.music.borrow();
            let Some(playlist) = shared.library.playlist(playlist_id) else {
                return;
            };
            let current = playlist
                .tracks
                .iter()
                .position(|track| track.id == from_track_id)
                .unwrap_or(0);
            (shared.library.mode, playlist.tracks.len(), current)
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(1);
        let mut index = current;
        for _ in 0..len.max(1) {
            let Some(next) = next_index(mode, index, len, manual, seed) else {
                self.report(t("歌单播完了"), cx);
                cx.notify();
                return;
            };
            index = next;
            if self.music_play_at(playlist_id, index, window, cx) {
                return;
            }
            if mode == PlayMode::RepeatOne && !manual {
                break;
            }
        }
        cx.notify();
    }

    pub(super) fn music_toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.shared.music.borrow().player.snapshot();
        match snapshot.status {
            PlaybackStatus::Playing => {
                self.shared.music.borrow().player.pause();
                cx.notify();
            }
            PlaybackStatus::Paused => {
                self.stop_synth_ambient(cx);
                self.shared.music.borrow().player.resume();
                self.music_start_ticker(window, cx);
                cx.notify();
            }
            PlaybackStatus::Stopped => {
                if let Some(playlist_id) = self.music_selected_playlist() {
                    // Play the first playable track of the list.
                    let first = {
                        let shared = self.shared.music.borrow();
                        shared.library.playlist(playlist_id).and_then(|playlist| {
                            playlist.tracks.iter().position(|track| track.playable())
                        })
                    };
                    match first {
                        Some(index) => {
                            self.music_play_at(playlist_id, index, window, cx);
                        }
                        None => {
                            self.music_ui.note =
                                t("这个歌单里还没有能播的歌：导入本地歌曲，或先匹配本地文件。")
                                    .to_owned();
                            cx.notify();
                        }
                    }
                }
            }
        }
    }

    pub(super) fn music_step(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (snapshot, current_playlist) = {
            let shared = self.shared.music.borrow();
            (shared.player.snapshot(), shared.current_playlist)
        };
        let Some(playlist_id) = current_playlist.or_else(|| self.music_selected_playlist()) else {
            return;
        };
        if forward {
            self.music_advance(Some(playlist_id), snapshot.track_id, true, window, cx);
            return;
        }
        let (mode, len, current) = {
            let shared = self.shared.music.borrow();
            let Some(playlist) = shared.library.playlist(playlist_id) else {
                return;
            };
            (
                shared.library.mode,
                playlist.tracks.len(),
                playlist
                    .tracks
                    .iter()
                    .position(|track| track.id == snapshot.track_id)
                    .unwrap_or(0),
            )
        };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(1);
        let mut index = current;
        for _ in 0..len.max(1) {
            let Some(prev) = prev_index(mode, index, len, seed) else {
                return;
            };
            index = prev;
            if self.music_play_at(playlist_id, index, window, cx) {
                return;
            }
        }
    }

    pub(super) fn music_new_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, name) = {
            let mut shared = self.shared.music.borrow_mut();
            let number = shared.library.playlists.len() + 1;
            let name = tf("我的歌单 {number}", &[("number", number.to_string())]);
            let cover = (number - 1) % COVER_PRESETS.len();
            let id = shared.library.new_playlist(&name, cover);
            (id, name)
        };
        self.save_music_library();
        self.music_ui.selected = Some(id);
        self.music_begin_rename(MusicRename::Playlist(id), &name, window, cx);
        cx.notify();
    }

    pub(super) fn music_begin_rename(
        &mut self,
        target: MusicRename,
        current: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.music_ui.rename = Some(target);
        let value = current.to_owned();
        self.music_rename_input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.focus(window, cx);
        });
    }

    pub(super) fn music_confirm_rename(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.music_ui.rename.take() else {
            return;
        };
        let name = self.music_rename_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.music_ui.note = t("名字不能为空").to_owned();
            cx.notify();
            return;
        }
        {
            let mut shared = self.shared.music.borrow_mut();
            match target {
                MusicRename::Playlist(id) => {
                    if let Some(playlist) = shared.library.playlist_mut(id) {
                        playlist.name = name;
                    }
                }
                MusicRename::Track(playlist_id, track_id) => {
                    if let Some(playlist) = shared.library.playlist_mut(playlist_id)
                        && let Some(track) = playlist
                            .tracks
                            .iter_mut()
                            .find(|track| track.id == track_id)
                    {
                        track.title = name;
                    }
                }
            }
        }
        self.save_music_library();
        cx.notify();
    }

    pub(super) fn music_import_songs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.music_selected_playlist() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                this.update_in(cx, |this, _, cx| {
                    if !this.feature("ambient_sound", cx) {
                        return;
                    }
                    let mut added = 0;
                    let mut skipped = 0;
                    for path in paths {
                        if !is_audio_path(&path) {
                            skipped += 1;
                            continue;
                        }
                        let (title, artist) = title_artist_from_path(&path);
                        let duration = probe_duration(&path);
                        let track = Track {
                            id: 0,
                            title,
                            artist,
                            source: TrackSource::Local { path },
                            duration,
                            album: String::new(),
                            cover_url: String::new(),
                        };
                        let mut shared = this.shared.music.borrow_mut();
                        if shared.library.add_track(playlist_id, track).is_some() {
                            added += 1;
                        }
                    }
                    this.save_music_library();
                    this.music_ui.note = if skipped > 0 {
                        tf(
                            "导入了 {added} 首，跳过 {skipped} 个不是音频的文件",
                            &[
                                ("added", added.to_string()),
                                ("skipped", skipped.to_string()),
                            ],
                        )
                    } else {
                        tf("导入了 {added} 首歌", &[("added", added.to_string())])
                    };
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn music_import_playlist_file(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_file(window, cx, |this, path, _, cx| {
            let Ok(text) = std::fs::read_to_string(path) else {
                this.music_ui.note = t("这个歌单文件读不了").to_owned();
                cx.notify();
                return;
            };
            let base = path.parent().unwrap_or(Path::new("."));
            let (name, tracks) = import_m3u8(&text, base);
            if tracks.is_empty() {
                this.music_ui.note = t("文件里没找到歌曲（支持 .m3u / .m3u8 歌单）").to_owned();
                cx.notify();
                return;
            }
            let name = if name.is_empty() {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| t("导入的歌单").to_owned())
            } else {
                name
            };
            let count = tracks.len();
            let id = {
                let mut shared = this.shared.music.borrow_mut();
                let cover = shared.library.playlists.len() % COVER_PRESETS.len();
                let id = shared.library.new_playlist(&name, cover);
                for track in tracks {
                    shared.library.add_track(id, track);
                }
                id
            };
            this.save_music_library();
            this.music_ui.selected = Some(id);
            this.music_ui.note = tf(
                "导入歌单「{name}」，共 {count} 首",
                &[("name", name), ("count", count.to_string())],
            );
            cx.notify();
        });
    }

    pub(super) fn music_export_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.music_selected_playlist() else {
            return;
        };
        let playlist = {
            let shared = self.shared.music.borrow();
            shared.library.playlist(playlist_id).cloned()
        };
        let Some(playlist) = playlist else {
            return;
        };
        let directory = self
            .vault
            .clone()
            .unwrap_or_else(eirvan_settings::user_data_dir);
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{}.m3u8", playlist.name)));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                this.update_in(cx, |this, _, cx| {
                    match std::fs::write(&path, export_m3u8(&playlist)) {
                        Ok(()) => {
                            this.music_ui.note = tf(
                                "歌单已导出到 {path}",
                                &[("path", path.display().to_string())],
                            );
                        }
                        Err(error) => {
                            this.music_ui.note =
                                tf("导出失败：{error}", &[("error", error.to_string())]);
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Copies the playlist's local song files into a chosen
    /// folder （导出歌曲）. Built-in and unmatched entries have no
    /// file to copy and are counted as skipped.
    pub(super) fn music_export_songs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.music_selected_playlist() else {
            return;
        };
        let files: Vec<PathBuf> = {
            let shared = self.shared.music.borrow();
            shared
                .library
                .playlist(playlist_id)
                .map(|playlist| {
                    playlist
                        .tracks
                        .iter()
                        .filter_map(|track| track.source.local_path().map(Path::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        if files.is_empty() {
            self.music_ui.note =
                t("这个歌单里没有本地歌曲文件可导出（内置氛围音和未匹配的清单条目没有文件）")
                    .to_owned();
            cx.notify();
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(dirs))) = paths.await
                && let Some(dir) = dirs.into_iter().next()
            {
                this.update_in(cx, |this, _, cx| {
                    let mut copied = 0;
                    for file in &files {
                        if let Some(name) = file.file_name()
                            && std::fs::copy(file, dir.join(name)).is_ok()
                        {
                            copied += 1;
                        }
                    }
                    this.music_ui.note = tf(
                        "已导出 {copied} 首歌到 {path}",
                        &[
                            ("copied", copied.to_string()),
                            ("path", dir.display().to_string()),
                        ],
                    );
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn music_pick_cover_image(
        &mut self,
        playlist_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_file(window, cx, move |this, path, _, cx| {
            let Ok(bytes) = std::fs::read(path) else {
                this.music_ui.note = t("这张图片读不了").to_owned();
                cx.notify();
                return;
            };
            let Some(ext) = eirvan_settings::background_image_extension(&bytes) else {
                this.music_ui.note =
                    t("封面只支持 SVG、JPG、PNG 图片（按文件内容检查）").to_owned();
                cx.notify();
                return;
            };
            let dir = music_covers_dir();
            let name = format!("cover-{playlist_id}.{ext}");
            if std::fs::create_dir_all(&dir).is_err()
                || std::fs::write(dir.join(&name), &bytes).is_err()
            {
                this.music_ui.note = t("封面保存失败").to_owned();
                cx.notify();
                return;
            }
            {
                let mut shared = this.shared.music.borrow_mut();
                if let Some(playlist) = shared.library.playlist_mut(playlist_id) {
                    playlist.cover_image = Some(name);
                }
            }
            this.save_music_library();
            this.music_ui.cover_picker = false;
            cx.notify();
        });
    }

    /// Matches remote entries in the selected playlist against a
    /// folder of the user's own audio files.
    pub(super) fn music_match_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.music_selected_playlist() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(dirs))) = paths.await
                && let Some(dir) = dirs.into_iter().next()
            {
                // Walk the folder off the UI thread; cap the scan.
                let files = cx
                    .background_executor()
                    .spawn(async move {
                        let mut files = Vec::new();
                        let mut stack = vec![dir];
                        while let Some(current) = stack.pop() {
                            if files.len() > 20_000 {
                                break;
                            }
                            if let Ok(entries) = std::fs::read_dir(&current) {
                                for entry in entries.flatten() {
                                    let path = entry.path();
                                    if path.is_dir() {
                                        stack.push(path);
                                    } else if is_audio_path(&path) {
                                        files.push(path);
                                    }
                                }
                            }
                        }
                        files
                    })
                    .await;
                this.update_in(cx, |this, _, cx| {
                    let matched = {
                        let mut shared = this.shared.music.borrow_mut();
                        match shared.library.playlist_mut(playlist_id) {
                            Some(playlist) => match_local_files(&mut playlist.tracks, &files),
                            None => 0,
                        }
                    };
                    this.save_music_library();
                    this.music_ui.note = tf(
                        "匹配上 {matched} 首本地歌曲，现在可以播放了",
                        &[("matched", matched.to_string())],
                    );
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Extracts a public playlist link's track list and shows
    /// it for picking into a playlist. Only metadata the share
    /// page itself lists is read (see module docs).
    pub(super) fn music_extract_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.music_link_input.read(cx).value().to_string();
        let Some(link) = parse_playlist_link(&raw) else {
            self.music_ui.note =
                t("粘贴歌单分享链接或整段分享文案（网易云 / QQ音乐 / 酷狗 / 酷我 / Spotify / Apple Music）")
                    .to_owned();
            cx.notify();
            return;
        };
        if self.music_ui.extracting {
            self.music_ui.note = t("正在提取上一条链接，等它完成再点。").to_owned();
            cx.notify();
            return;
        }
        self.music_ui.extracting = true;
        self.music_ui.note = tf(
            "正在提取{service}歌单…",
            &[("service", t(link.service.label()).to_owned())],
        );
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { fetch_extracted_playlist(link) })
                .await;
            this.update_in(cx, |this, _, cx| {
                this.music_ui.extracting = false;
                match fetched {
                    Ok((service, list)) => {
                        let count = list.tracks.len();
                        this.music_ui.note = tf(
                            "提取到 {count} 首，点每首右边的「加入歌单」选歌单加入。",
                            &[("count", count.to_string())],
                        );
                        this.music_ui.extracted = Some((service, list));
                        this.music_ui.extract_picker = None;
                    }
                    Err(error) => {
                        // Clear the previous list: leaving it up
                        // let the user add tracks from a stale
                        // extraction thinking it was the new one.
                        this.music_ui.extracted = None;
                        this.music_ui.extract_picker = None;
                        this.music_ui.note = tf(
                            "没提取到歌单（{error}）：换公开歌单的分享链接再试。",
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

    /// Adds one extracted track (or all, `usize::MAX`) to a
    /// playlist. `None` target creates a new playlist first —
    /// named after the extracted list for add-all.
    pub(super) fn music_extract_add_to(&mut self, target: Option<u64>, cx: &mut Context<Self>) {
        let Some(picker) = self.music_ui.extract_picker else {
            return;
        };
        let Some((service, list)) = self.music_ui.extracted.clone() else {
            return;
        };
        let picked: Vec<_> = if picker == usize::MAX {
            list.tracks.clone()
        } else {
            list.tracks.get(picker).cloned().into_iter().collect()
        };
        if picked.is_empty() {
            return;
        }
        if let Some(id) = target
            && self.shared.music.borrow().library.playlist(id).is_none()
        {
            self.music_ui.note = t("这个歌单已经不在了，重新选一个歌单加入。").to_owned();
            cx.notify();
            return;
        }
        let (playlist_id, playlist_name, added, skipped) = {
            let mut shared = self.shared.music.borrow_mut();
            let id = match target {
                Some(id) => id,
                None => {
                    let cover = shared.library.playlists.len() % COVER_PRESETS.len();
                    let name = if picker == usize::MAX && !list.name.trim().is_empty() {
                        list.name.trim().to_owned()
                    } else {
                        let number = shared.library.user_playlists().len() + 1;
                        tf("我的歌单 {number}", &[("number", number.to_string())])
                    };
                    shared.library.new_playlist(&name, cover)
                }
            };
            let mut added = 0usize;
            let mut skipped = 0usize;
            for track in &picked {
                if shared
                    .library
                    .contains_track(id, &track.title, &track.artist)
                {
                    skipped += 1;
                    continue;
                }
                if shared
                    .library
                    .add_track(
                        id,
                        Track {
                            id: 0,
                            title: track.title.clone(),
                            artist: track.artist.clone(),
                            source: TrackSource::Remote {
                                service: service.id().to_owned(),
                                matched: None,
                            },
                            duration: None,
                            album: track.album.clone(),
                            cover_url: track.cover_url.clone(),
                        },
                    )
                    .is_some()
                {
                    added += 1;
                }
            }
            let name = shared
                .library
                .playlist(id)
                .map(|playlist| playlist.name.clone())
                .unwrap_or_default();
            (id, name, added, skipped)
        };
        self.save_music_library();
        self.music_ui.selected = Some(playlist_id);
        self.music_ui.extract_picker = None;
        self.music_ui.note = if added == 0 && skipped > 0 {
            tf(
                "这些歌已经都在「{name}」里了，没有重复加入。",
                &[("name", playlist_name)],
            )
        } else if skipped > 0 {
            tf(
                "已加入「{name}」{count} 首，{skipped} 首已在歌单里跳过。",
                &[
                    ("name", playlist_name),
                    ("count", added.to_string()),
                    ("skipped", skipped.to_string()),
                ],
            )
        } else {
            tf(
                "已加入「{name}」{count} 首。",
                &[("name", playlist_name), ("count", added.to_string())],
            )
        };
        cx.notify();
    }

    pub(super) fn music_set_sleep(
        &mut self,
        minutes: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut shared = self.shared.music.borrow_mut();
            shared.library.sleep_minutes = minutes;
            shared.player.set_sleep((minutes > 0).then_some(minutes));
        }
        self.save_music_library();
        if minutes > 0 {
            self.music_start_ticker(window, cx);
            self.report(
                tf(
                    "定时播放 {minutes} 分钟，到时淡出停止",
                    &[("minutes", minutes.to_string())],
                ),
                cx,
            );
        } else {
            self.report(t("定时播放已关闭"), cx);
        }
        cx.notify();
    }

    /// Cover art: custom image if set, else the flat frosted
    /// tile. Colours desaturate to the theme when 缤纷多彩 is
    /// off, so the page never shouts against the theme.
    fn music_cover(
        &self,
        playlist: &Playlist,
        size: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if let Some(name) = &playlist.cover_image {
            let path = music_covers_dir().join(name);
            if path.is_file() {
                return div()
                    .w(px(size))
                    .h(px(size))
                    .flex_none()
                    .rounded(px(design::radius::CARD))
                    .overflow_hidden()
                    .child(
                        gpui::img(path)
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .into_any_element();
            }
        }
        let preset = playlist.cover_preset();
        self.frosted_art(preset.hue_a, preset.icon, size, cx)
    }

    /// Playlist/track tile: flat frosted glass, no gradient.
    /// One pale solid tint (the preset hue, heavily desaturated),
    /// a hairline edge and a deeper flat icon — the same
    /// opaque-frosted language as the rest of the shell.
    fn frosted_art(
        &self,
        hue: f32,
        icon: &str,
        size: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colourful = dialog_chrome::colorful_tint(t("氛围音")).is_some();
        let dark = cx.theme().background.l < 0.5;
        let (bg, fg) = if colourful {
            (
                gpui::Hsla {
                    h: hue,
                    s: 0.32,
                    l: if dark { 0.24 } else { 0.90 },
                    a: 1.,
                },
                gpui::Hsla {
                    h: hue,
                    s: 0.45,
                    l: if dark { 0.78 } else { 0.38 },
                    a: 1.,
                },
            )
        } else {
            (
                cx.theme().primary.opacity(if dark { 0.22 } else { 0.12 }),
                cx.theme().primary,
            )
        };
        div()
            .w(px(size))
            .h(px(size))
            .flex_none()
            .rounded(px(design::radius::CARD))
            .bg(bg)
            .border_1()
            .border_color(if dark {
                gpui::white().opacity(0.14)
            } else {
                gpui::black().opacity(0.06)
            })
            .shadow_sm()
            .flex()
            .items_center()
            .justify_center()
            .text_color(fg)
            .child(Icon::new(icon_by_name(icon)).with_size(px((size * 0.46).max(12.))))
            .into_any_element()
    }

    fn track_art(&self, track: &Track, size: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        match &track.source {
            TrackSource::Builtin { id } => match builtin_track(id) {
                Some(builtin) => self.frosted_art(builtin.hue_a, builtin.icon, size, cx),
                None => self.frosted_art(0.58, "music", size, cx),
            },
            TrackSource::Local { .. } => self.frosted_art(0.75, "music", size, cx),
            TrackSource::Remote { matched, .. } => {
                if !track.cover_url.is_empty() {
                    return div()
                        .w(px(size))
                        .h(px(size))
                        .flex_none()
                        .rounded(px(design::radius::CARD))
                        .overflow_hidden()
                        .bg(cx.theme().muted.opacity(0.5))
                        .child(
                            gpui::img(track.cover_url.clone())
                                .size_full()
                                .object_fit(gpui::ObjectFit::Cover),
                        )
                        .into_any_element();
                }
                self.frosted_art(
                    if matched.is_some() { 0.42 } else { 0.6 },
                    if matched.is_some() { "music" } else { "link-2" },
                    size,
                    cx,
                )
            }
        }
    }

    /// Extracted list: cover left, title/artist/album, and a
    /// per-song「加入歌单」that opens the playlist picker
    /// (user playlists, or create-new when there are none).
    fn extracted_section(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (service, list) = self.music_ui.extracted.as_ref()?;
        let user_playlists: Vec<(u64, String)> = {
            let shared = self.shared.music.borrow();
            shared
                .library
                .user_playlists()
                .iter()
                .map(|playlist| (playlist.id, playlist.name.clone()))
                .collect()
        };
        let picker = self.music_ui.extract_picker;
        let mut section = v_flex()
            .gap_1()
            .p_3()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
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
                            .child(if list.name.trim().is_empty() {
                                tf(
                                    "{service}歌单 · {count} 首",
                                    &[
                                        ("service", t(service.label()).to_owned()),
                                        ("count", list.tracks.len().to_string()),
                                    ],
                                )
                            } else {
                                tf(
                                    "{name} · {count} 首",
                                    &[
                                        ("name", list.name.clone()),
                                        ("count", list.tracks.len().to_string()),
                                    ],
                                )
                            }),
                    )
                    .child(
                        Button::new("music-extract-add-all")
                            .small()
                            .flex_none()
                            .icon(gpui_kit_assets::IconName::Plus)
                            .label(t("全部加入歌单"))
                            .selected(picker == Some(usize::MAX))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::MusicExtractPick(usize::MAX), window, cx);
                            })),
                    )
                    .child(
                        Button::new("music-extract-close")
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .icon(gpui_kit_assets::IconName::Close)
                            .tooltip(t("关闭提取结果"))
                            .accessibility_label(t("关闭提取结果"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::MusicExtractClose, window, cx);
                            })),
                    ),
            );
        if picker == Some(usize::MAX) {
            section = section.child(self.extract_picker_row(&user_playlists, cx));
        }
        // Cap rendered rows: a 1000-track extraction built 1000
        // rows (with cover images) on every frame. Add-all still
        // adds every track.
        for (index, track) in list.tracks.iter().enumerate().take(200) {
            let cover = if track.cover_url.is_empty() {
                self.frosted_art(0.6, "music", 44., cx)
            } else {
                div()
                    .w(px(44.))
                    .h(px(44.))
                    .flex_none()
                    .rounded(px(design::radius::CARD))
                    .overflow_hidden()
                    .bg(cx.theme().muted.opacity(0.5))
                    .child(
                        gpui::img(track.cover_url.clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .into_any_element()
            };
            section = section.child(
                h_flex()
                    .id(("music-extracted", index))
                    .items_center()
                    .gap_2()
                    .p_1p5()
                    .rounded(px(design::radius::CARD))
                    .bg(if picker == Some(index) {
                        cx.theme().primary.opacity(0.10)
                    } else {
                        gpui::transparent_black()
                    })
                    .child(cover)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(if track.album.is_empty() {
                                        track.artist.clone()
                                    } else {
                                        format!("{} · {}", track.artist, track.album)
                                    }),
                            ),
                    )
                    .child(
                        Button::new(("music-extract-add", index))
                            .small()
                            .flex_none()
                            .icon(gpui_kit_assets::IconName::Plus)
                            .label(t("加入歌单"))
                            .selected(picker == Some(index))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::MusicExtractPick(index), window, cx);
                            })),
                    ),
            );
            if picker == Some(index) {
                section = section.child(self.extract_picker_row(&user_playlists, cx));
            }
        }
        if list.tracks.len() > 200 {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "只显示前 200 首（共 {count} 首），「全部加入歌单」会加入全部。",
                        &[("count", list.tracks.len().to_string())],
                    )),
            );
        }
        Some(section.into_any_element())
    }

    fn extract_picker_row(
        &self,
        user_playlists: &[(u64, String)],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut row = h_flex().flex_wrap().items_center().gap_1().pl(px(56.));
        if user_playlists.is_empty() {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("还没有自建歌单")),
            );
        } else {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("加入到")),
            );
            for (id, name) in user_playlists {
                let id = *id;
                row = row.child(
                    Button::new(("music-extract-to", id as usize))
                        .small()
                        .flex_none()
                        .label(name.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::MusicExtractAddTo(id), window, cx);
                        })),
                );
            }
        }
        row.child(
            Button::new("music-extract-create")
                .primary()
                .small()
                .flex_none()
                .icon(gpui_kit_assets::IconName::Plus)
                .label(if user_playlists.is_empty() {
                    t("新建歌单并加入")
                } else {
                    t("新建歌单")
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dispatch(Command::MusicExtractCreateAdd, window, cx);
                })),
        )
        .into_any_element()
    }

    /// The music page panel content.
    pub(super) fn music_panel(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Borrow, never clone, the library: this runs on every
        // shell render while the panel is displayed, and cloning
        // every playlist/track each frame was part of the
        // ambient-page lag. Nothing built below borrows the
        // shared music state again (closures capture ids only).
        let shared = self.shared.music.borrow();
        let library = &shared.library;
        let snapshot = shared.player.snapshot();
        let current_playlist = shared.current_playlist;
        let selected_id = self
            .music_ui
            .selected
            .filter(|id| library.playlist(*id).is_some())
            .or_else(|| library.playlists.first().map(|playlist| playlist.id));
        let selected = selected_id.and_then(|id| library.playlist(id));
        let current_track = library
            .playlists
            .iter()
            .flat_map(|playlist| playlist.tracks.iter())
            .find(|track| track.id == snapshot.track_id && snapshot.track_id != 0);
        let playing = snapshot.status == PlaybackStatus::Playing;

        // Inner flex_none column inside the scroll container:
        // sections as direct children of the scroll flex were
        // shrunk to fit the viewport, so there was nothing to
        // scroll and the wheel did nothing (same root cause
        // the settings drawer already documented).
        let mut page = v_flex().flex_none().w_full().gap_3();

        // ---- Now playing ----
        let mut now = v_flex()
            .gap_2()
            .p_3()
            .rounded(px(design::radius::PANEL))
            .bg(cx.theme().muted.opacity(0.55));
        let (now_title, now_artist) = match current_track {
            Some(track) => (t_owned_title(track), track.artist.clone()),
            None => (
                t("还没开始播放").to_owned(),
                t("点下面任意一首开始").to_owned(),
            ),
        };
        let now_art = match current_track {
            Some(track) => self.track_art(track, 72., cx),
            None => match selected {
                Some(playlist) => self.music_cover(playlist, 72., cx),
                None => self.frosted_art(0.58, "music", 72., cx),
            },
        };
        now = now.child(
            h_flex().gap_3().items_center().child(now_art).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(now_title),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(now_artist),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(match current_track {
                                Some(track) if track.source.is_builtin() => {
                                    t("内置氛围音 · 无缝循环").to_owned()
                                }
                                Some(_) => t(library.mode.label()).to_owned(),
                                None => String::new(),
                            }),
                    ),
            ),
        );
        // Progress + times.
        let duration = snapshot.duration.unwrap_or(0.0);
        let progress = if duration > 0.0 {
            (snapshot.position / duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        now = now.child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(40.))
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format_clock(snapshot.position)),
                )
                .child(div().flex_1().min_w_0().child(self.percent_slider(
                    "music-progress",
                    t("播放进度"),
                    progress,
                    None,
                    Rc::new(Command::MusicSeek),
                    cx,
                )))
                .child(
                    div()
                        .w(px(40.))
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if duration > 0.0 {
                            format_clock(duration)
                        } else {
                            "--:--".to_owned()
                        }),
                ),
        );
        // Transport + mode + volume.
        now = now.child(
            h_flex()
                .items_center()
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new("music-prev")
                        .ghost()
                        .icon(gpui_kit_assets::IconName::SkipBack)
                        .tooltip(t("上一首"))
                        .accessibility_label(t("上一首"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicPrev, window, cx);
                        })),
                )
                .child(
                    Button::new("music-play")
                        .primary()
                        .icon(if playing {
                            gpui_kit_assets::IconName::Pause
                        } else {
                            gpui_kit_assets::IconName::Play
                        })
                        .label(if playing { t("暂停") } else { t("播放") })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicTogglePlay, window, cx);
                        })),
                )
                .child(
                    Button::new("music-next")
                        .ghost()
                        .icon(gpui_kit_assets::IconName::SkipForward)
                        .tooltip(t("下一首"))
                        .accessibility_label(t("下一首"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicNext, window, cx);
                        })),
                )
                .child(
                    Button::new("music-stop")
                        .ghost()
                        .icon(gpui_kit_assets::IconName::Square)
                        .tooltip(t("停止"))
                        .accessibility_label(t("停止"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicStop, window, cx);
                        })),
                )
                .child(
                    Button::new("music-mode")
                        .ghost()
                        .small()
                        .icon(match library.mode {
                            PlayMode::Sequential => gpui_kit_assets::IconName::ListOrdered,
                            PlayMode::RepeatAll => gpui_kit_assets::IconName::Repeat,
                            PlayMode::RepeatOne => gpui_kit_assets::IconName::Repeat1,
                            PlayMode::Shuffle => gpui_kit_assets::IconName::Shuffle,
                        })
                        .label(t(library.mode.label()))
                        .tooltip(t("播放类型"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicCycleMode, window, cx);
                        })),
                )
                .child(
                    div().flex_1().min_w(px(120.)).child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(gpui_kit_assets::IconName::Volume2)
                                    .small()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(self.percent_slider(
                                "music-volume",
                                t("音量"),
                                library.clamped_volume(),
                                None,
                                Rc::new(Command::MusicSetVolume),
                                cx,
                            )),
                    ),
                ),
        );
        page = page.child(now);

        // ---- Sleep timer ----
        let mut sleep = v_flex().gap_1().child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(gpui_kit_assets::IconName::Timer)
                        .small()
                        .when_some(self.colorful_tint(t("定时播放")), |this, color| {
                            this.text_color(color)
                        }),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t("定时播放")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(match snapshot.sleep_remaining {
                            Some(remaining) => tf(
                                "还剩 {time}，到时淡出停止",
                                &[("time", format_clock(remaining))],
                            ),
                            None => t("到时淡出停止").to_owned(),
                        }),
                ),
        );
        sleep = sleep.child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(SLEEP_PRESETS.into_iter().map(|minutes| {
                    Button::new(("music-sleep", minutes as usize))
                        .ghost()
                        .small()
                        .flex_none()
                        .label(tf("{minutes} 分钟", &[("minutes", minutes.to_string())]))
                        .selected(library.sleep_minutes == minutes)
                        .aria_selected(library.sleep_minutes == minutes)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::MusicSetSleep(minutes), window, cx);
                        }))
                }))
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .child(Input::new(&self.music_sleep_input).cleanable(true).small()),
                )
                .child(
                    Button::new("music-sleep-custom")
                        .ghost()
                        .small()
                        .flex_none()
                        .label(t("自定义"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicCustomSleep, window, cx);
                        })),
                )
                .child(
                    Button::new("music-sleep-off")
                        .ghost()
                        .small()
                        .flex_none()
                        .label(t("关闭定时"))
                        .selected(library.sleep_minutes == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::MusicSetSleep(0), window, cx);
                        })),
                ),
        );
        page = page.child(sleep);

        // ---- Playlist rail ----
        let mut rail = h_flex().flex_wrap().gap_2().items_start();
        for playlist in &library.playlists {
            let id = playlist.id;
            let is_selected = Some(id) == selected_id;
            rail = rail.child(
                v_flex()
                    .id(("music-playlist", id as usize))
                    .w(px(92.))
                    .gap_1()
                    .p_1p5()
                    .rounded(px(design::radius::PANEL))
                    .border_1()
                    .border_color(if is_selected {
                        cx.theme().primary
                    } else {
                        cx.theme().border.opacity(0.6)
                    })
                    .bg(if is_selected {
                        cx.theme().primary.opacity(0.10)
                    } else {
                        cx.theme().muted.opacity(0.35)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(Command::MusicSelectPlaylist(id), window, cx);
                    }))
                    .child(self.music_cover(playlist, 76., cx))
                    .child(
                        div()
                            .text_sm()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(playlist.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(
                                "{count} 首",
                                &[("count", playlist.tracks.len().to_string())],
                            )),
                    ),
            );
        }
        rail = rail.child(
            v_flex()
                .id("music-new-playlist")
                .w(px(92.))
                .gap_1()
                .p_1p5()
                .rounded(px(design::radius::PANEL))
                .border_1()
                .border_color(cx.theme().border.opacity(design::hairline::ROW))
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dispatch(Command::MusicNewPlaylist, window, cx);
                }))
                .child(
                    div()
                        .w(px(76.))
                        .h(px(76.))
                        .rounded(px(design::radius::CARD))
                        .bg(cx.theme().muted.opacity(0.5))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(gpui_kit_assets::IconName::Plus)),
                )
                .child(div().text_sm().child(t("新建歌单"))),
        );
        page = page.child(rail);

        // ---- Rename bar ----
        if self.music_ui.rename.is_some() {
            page = page.child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.music_rename_input).cleanable(true).small()),
                    )
                    .child(
                        Button::new("music-rename-ok")
                            .primary()
                            .small()
                            .label(t("确定"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::MusicConfirmRename, window, cx);
                            })),
                    )
                    .child(
                        Button::new("music-rename-cancel")
                            .ghost()
                            .small()
                            .label(t("取消"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::MusicCancelRename, window, cx);
                            })),
                    ),
            );
        }

        // ---- Selected playlist header + actions ----
        if let Some(playlist) = selected {
            let playlist_id = playlist.id;
            let is_builtin = playlist.builtin;
            let mut header = v_flex().gap_2().child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(self.music_cover(playlist, 56., cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(playlist.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(tf(
                                        "{count} 首 · 封面「{cover}」",
                                        &[
                                            ("count", playlist.tracks.len().to_string()),
                                            ("cover", t(playlist.cover_preset().name).to_owned()),
                                        ],
                                    )),
                            ),
                    ),
            );
            let action = |id: &'static str,
                          label: &'static str,
                          icon: gpui_kit_assets::IconName,
                          command: Command,
                          cx: &mut Context<Self>| {
                Button::new(id)
                    .ghost()
                    .small()
                    .flex_none()
                    .icon(icon)
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(command.clone(), window, cx);
                    }))
            };
            header = header.child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(action(
                        "music-play-all",
                        t("播放全部"),
                        gpui_kit_assets::IconName::Play,
                        Command::MusicPlayAll,
                        cx,
                    ))
                    .child(action(
                        "music-import-songs",
                        t("导入歌曲"),
                        gpui_kit_assets::IconName::Import,
                        Command::MusicImportSongs,
                        cx,
                    ))
                    .child(action(
                        "music-import-playlist",
                        t("导入歌单"),
                        gpui_kit_assets::IconName::FolderOpen,
                        Command::MusicImportPlaylistFile,
                        cx,
                    ))
                    .child(action(
                        "music-export-playlist",
                        t("导出歌单"),
                        gpui_kit_assets::IconName::Download,
                        Command::MusicExportPlaylist,
                        cx,
                    ))
                    .child(action(
                        "music-export-songs",
                        t("导出歌曲"),
                        gpui_kit_assets::IconName::Save,
                        Command::MusicExportSongs,
                        cx,
                    ))
                    .child(action(
                        "music-match-local",
                        t("匹配本地文件"),
                        gpui_kit_assets::IconName::FolderOpen,
                        Command::MusicMatchLocal,
                        cx,
                    ))
                    .child(action(
                        "music-cover-picker",
                        t("换封面"),
                        gpui_kit_assets::IconName::Image,
                        Command::MusicToggleCoverPicker,
                        cx,
                    ))
                    .child(action(
                        "music-rename-playlist",
                        t("重命名歌单"),
                        gpui_kit_assets::IconName::Pencil,
                        Command::MusicRenamePlaylist(playlist_id),
                        cx,
                    ))
                    .when(is_builtin, |this| {
                        this.child(action(
                            "music-restore-builtin",
                            t("恢复内置氛围音"),
                            gpui_kit_assets::IconName::RotateCcw,
                            Command::MusicRestoreBuiltin,
                            cx,
                        ))
                    })
                    .when(!is_builtin, |this| {
                        this.child(
                            Button::new("music-delete-playlist")
                                .ghost()
                                .small()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Trash)
                                .label(if self.music_ui.confirm_delete == Some(playlist_id) {
                                    t("确认删除？")
                                } else {
                                    t("删除歌单")
                                })
                                .text_color(cx.theme().danger)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(
                                        Command::MusicDeletePlaylist(playlist_id),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    }),
            );
            if self.music_ui.cover_picker {
                let mut covers = h_flex().flex_wrap().gap_2().items_start();
                for (index, preset) in COVER_PRESETS.iter().enumerate() {
                    let is_current = playlist.cover == index && playlist.cover_image.is_none();
                    covers = covers.child(
                        v_flex()
                            .id(("music-cover", index))
                            .w(px(64.))
                            .gap_0p5()
                            .p_1()
                            .rounded(px(design::radius::CARD))
                            .border_1()
                            .border_color(if is_current {
                                cx.theme().primary
                            } else {
                                cx.theme().border.opacity(0.6)
                            })
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(
                                    Command::MusicSetCover(playlist_id, index),
                                    window,
                                    cx,
                                );
                            }))
                            .child(self.frosted_art(preset.hue_a, preset.icon, 52., cx))
                            .child(div().text_xs().child(t(preset.name))),
                    );
                }
                covers = covers.child(
                    v_flex()
                        .id("music-cover-custom")
                        .w(px(64.))
                        .gap_0p5()
                        .p_1()
                        .rounded(px(design::radius::CARD))
                        .border_1()
                        .border_color(cx.theme().border.opacity(design::hairline::ROW))
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::MusicPickCoverImage(playlist_id), window, cx);
                        }))
                        .child(
                            div()
                                .w(px(52.))
                                .h(px(52.))
                                .rounded(px(design::radius::CARD))
                                .bg(cx.theme().muted.opacity(0.5))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(gpui_kit_assets::IconName::Image)),
                        )
                        .child(div().text_xs().child(t("自定义图片"))),
                );
                header = header.child(covers);
            }
            page = page.child(header);

            // ---- Track list ----
            let mut list = v_flex().gap_0p5();
            if playlist.tracks.is_empty() {
                list = list.child(
                    div()
                        .p_3()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("歌单是空的")),
                );
            }
            for (index, track) in playlist.tracks.iter().enumerate() {
                let track_id = track.id;
                let is_current = snapshot.track_id == track_id && track_id != 0;
                let playable = track.playable();
                let subtitle = match &track.source {
                    TrackSource::Builtin { .. } => {
                        tf("内置氛围音 · {artist}", &[("artist", track.artist.clone())])
                    }
                    TrackSource::Local { .. } => track.artist.clone(),
                    TrackSource::Remote { matched, .. } => {
                        if matched.is_some() {
                            tf(
                                "已匹配本地文件 · {artist}",
                                &[("artist", track.artist.clone())],
                            )
                        } else {
                            tf(
                                "清单条目，未匹配本地文件 · {artist}",
                                &[("artist", track.artist.clone())],
                            )
                        }
                    }
                };
                list = list.child(
                    h_flex()
                        .id(("music-track", track_id as usize))
                        .items_center()
                        .gap_2()
                        .p_1p5()
                        .rounded(px(design::radius::CARD))
                        .bg(if is_current {
                            cx.theme().primary.opacity(0.12)
                        } else {
                            gpui::transparent_black()
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::MusicPlayTrack(playlist_id, index), window, cx);
                        }))
                        .child(self.track_art(track, 40., cx))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .when(is_current, |this| {
                                            this.font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(cx.theme().primary)
                                        })
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(t_owned_title(track)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(match track.duration {
                                    Some(_) if track.source.is_builtin() => t("循环").to_owned(),
                                    Some(seconds) => format_clock(seconds),
                                    None => String::new(),
                                }),
                        )
                        .when(is_current && playing, |this| {
                            this.child(
                                Icon::new(gpui_kit_assets::IconName::AudioLines)
                                    .small()
                                    .text_color(cx.theme().primary),
                            )
                        })
                        .child(
                            Button::new(("music-track-rename", track_id as usize))
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Pencil)
                                .tooltip(t("重命名歌曲"))
                                .accessibility_label(t("重命名歌曲"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(
                                        Command::MusicRenameTrack(playlist_id, track_id),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(("music-track-delete", track_id as usize))
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Trash)
                                .tooltip(t("从歌单移除"))
                                .accessibility_label(t("从歌单移除"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(
                                        Command::MusicDeleteTrack(playlist_id, track_id),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .when(!playable, |this| this.opacity(0.75)),
                );
            }
            page = page.child(list);
        }

        // ---- Playlist-link extraction ----
        page = page.child(
            v_flex()
                .gap_1()
                .p_3()
                .rounded(px(design::radius::PANEL))
                .bg(cx.theme().muted.opacity(0.45))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t("从音乐软件歌单链接提取")),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(div().flex_1().min_w_0().child(self.input_menu_wrap(
                            "music-link",
                            Input::new(&self.music_link_input).cleanable(true).small(),
                            cx,
                        )))
                        .child(
                            Button::new("music-extract-link")
                                .primary()
                                .small()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Link2)
                                .label(if self.music_ui.extracting {
                                    t("提取中…")
                                } else {
                                    t("提取歌单")
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::MusicExtractLink, window, cx);
                                })),
                        ),
                ),
        );

        if let Some(section) = self.extracted_section(cx) {
            page = page.child(section);
        }

        if !self.music_ui.note.is_empty() {
            page = page.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.music_ui.note.clone()),
            );
        }
        let _ = current_playlist;
        let _ = BUILTIN_TRACKS;
        v_flex()
            .id("music-page")
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .p_3()
            .rounded(px(design::radius::DIALOG))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .child(page)
            .into_any_element()
    }
}

/// Fetches an extracted playlist, resolving short share links
/// (163cn.tv / c6.y.qq.com / spotify.link) through their
/// redirect first. Goes through the Windows system proxy like
/// the rest of the app's traffic.
fn fetch_extracted_playlist(
    mut link: eirvan_audio::music::PlaylistLink,
) -> Result<(PlaylistService, ExtractedPlaylist), String> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(eirvan_update::server_proxy())
            .timeout_global(Some(Duration::from_secs(25)))
            .build(),
    );
    let get = |url: &str, referer: Option<&str>| -> Result<(u16, Option<String>, String), String> {
        let mut request = ureq::http::Request::builder()
            .method(ureq::http::Method::GET)
            .uri(url)
            .header(
                "user-agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
            )
            .header("accept", "application/json,text/html,*/*")
            .header("accept-language", "zh-CN,zh;q=0.9");
        if let Some(referer) = referer {
            request = request.header("referer", referer);
        }
        let request = request.body(Vec::new()).map_err(|e| e.to_string())?;
        let mut response = agent.run(request).map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        use std::io::Read as _;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .reader()
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        // GBK pages (Kugou/Kuwo) mojibake under lossy UTF-8;
        // share the clipper's charset-aware decoder.
        Ok((status, location, eirvan_sync::decode_html_bytes(&bytes)))
    };
    if link.resolve_first {
        let mut url = link.fetch_url.clone();
        for _ in 0..5 {
            let (status, location, _) = get(&url, None)?;
            if (300..400).contains(&status) {
                let Some(next) = location else { break };
                url = resolve_redirect_url(&url, &next);
                if let Some(parsed) = parse_playlist_link(&url)
                    && !parsed.resolve_first
                    && parsed.service != PlaylistService::Unknown
                {
                    link = parsed;
                    break;
                }
            } else {
                break;
            }
        }
        if link.resolve_first {
            // Redirect chain never landed on a known playlist
            // page; parse whatever the last URL was as a page.
            link.fetch_url = url;
            link.resolve_first = false;
        }
    }
    let mut url = link.fetch_url.clone();
    for _ in 0..5 {
        let (status, location, body) = get(&url, link.referer)?;
        if (300..400).contains(&status) {
            let Some(next) = location else {
                return Err(format!("HTTP {status}"));
            };
            url = resolve_redirect_url(&url, &next);
            continue;
        }
        if !(200..=299).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        return parse_extracted(link.service, &body)
            .map(|list| (link.service, list))
            .ok_or_else(|| t("清单为空或平台拦了").to_owned());
    }
    Err(t("跳转次数太多").to_owned())
}

/// Built-in track titles are i18n keys; user titles pass through.
fn t_owned_title(track: &Track) -> String {
    match &track.source {
        TrackSource::Builtin { id } => match builtin_track(id) {
            // Renamed built-ins keep the user's name; untouched
            // ones follow the UI language.
            Some(builtin) if track.title == builtin.title => t(builtin.title).to_owned(),
            _ => track.title.clone(),
        },
        _ => track.title.clone(),
    }
}
