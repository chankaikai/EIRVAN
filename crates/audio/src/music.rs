//! Ambient music page （氛围音音乐页） core: the built-in CC0
//! catalogue, user playlists, the playback engine and public
//! playlist-link extraction.
//!
//! Built-in tracks are real Freesound recordings (CC0 1.0, see
//! `docs/audio-licenses.md` for the per-track source/author/
//! licence record), trimmed to a short seamless loop, mixed to
//! mono 22.05 kHz and encoded as low-bitrate MP3 so all twenty
//! together stay small; like the page-turn sample they ship as
//! base64 text under `assets/ambient/` because the repo sync path
//! only carries UTF-8. Cover art is program-generated (gradient +
//! icon in the UI), no image files are bundled.
//!
//! Playlist-link extraction only reads the *public* track list
//! (title + artist) a share link exposes. It never downloads the
//! songs themselves, never touches an account and never bypasses
//! a paywall or login: imported entries are a list the user can
//! match against audio files they already own locally.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use rodio::Source as _;
use serde::{Deserialize, Serialize};

/// One built-in ambient recording.
#[derive(Clone, Copy, Debug)]
pub struct BuiltinTrack {
    /// Stable id, persisted in playlists; never rename.
    pub id: &'static str,
    /// Simplified-Chinese title; also the i18n source key.
    pub title: &'static str,
    /// Freesound author (username), for the licence record.
    pub author: &'static str,
    /// Original Freesound title.
    pub source_title: &'static str,
    /// Freesound sound page.
    pub page: &'static str,
    /// Base64 MP3 loop (mono 22.05 kHz, low bitrate).
    pub asset_b64: &'static str,
    /// Loop length in seconds (the encoded asset's duration).
    pub loop_seconds: f32,
    /// Cover gradient stops (HSL hue/sat/lightness pairs) and the
    /// Lucide icon name the UI draws over it. Program-generated
    /// art: colourful, but one hue family per sound.
    pub hue_a: f32,
    pub hue_b: f32,
    pub icon: &'static str,
}

macro_rules! builtin {
    ($id:literal, $title:literal, $author:literal, $source:literal, $page:literal, $hue_a:expr, $hue_b:expr, $icon:literal) => {
        BuiltinTrack {
            id: $id,
            title: $title,
            author: $author,
            source_title: $source,
            page: $page,
            asset_b64: include_str!(concat!("../assets/ambient/", $id, ".b64")),
            loop_seconds: LOOP_SECONDS,
            hue_a: $hue_a,
            hue_b: $hue_b,
            icon: $icon,
        }
    };
}

/// Every built-in loop is trimmed to this length before encoding.
pub const LOOP_SECONDS: f32 = 18.0;

/// The twenty built-in ambient recordings. Sources, authors and
/// the CC0 licence for each are recorded in
/// `docs/audio-licenses.md`; keep the two in sync.
pub const BUILTIN_TRACKS: &[BuiltinTrack] = &[
    builtin!(
        "rain",
        "雨声",
        "samesamesame",
        "Rain from Indoors - Perfect loop",
        "https://freesound.org/people/samesamesame/sounds/242889/",
        0.58,
        0.52,
        "cloud-rain"
    ),
    builtin!(
        "rain-roof",
        "雨打屋顶",
        "timothyd4y",
        "Rain on Shed Roof",
        "https://freesound.org/people/timothyd4y/sounds/527499/",
        0.55,
        0.62,
        "house"
    ),
    builtin!(
        "thunder",
        "雷雨",
        "skinoku",
        "Rain and thunderstorms",
        "https://freesound.org/people/skinoku/sounds/635153/",
        0.72,
        0.58,
        "cloud-lightning"
    ),
    builtin!(
        "ocean",
        "海浪",
        "L.Finck",
        "Ocean-waves-binaural.WAV",
        "https://freesound.org/people/L.Finck/sounds/636552/",
        0.52,
        0.46,
        "waves"
    ),
    builtin!(
        "stream",
        "溪流",
        "JoelMcDaniel",
        "Water Flowing Down Creek Stream",
        "https://freesound.org/people/JoelMcDaniel/sounds/829672/",
        0.45,
        0.38,
        "droplets"
    ),
    builtin!(
        "waterfall",
        "瀑布",
        "laughatlantic",
        "Wilkies Pools Waterfalls.mp3",
        "https://freesound.org/people/laughatlantic/sounds/565737/",
        0.50,
        0.42,
        "waves"
    ),
    builtin!(
        "forest-birds",
        "林间鸟鸣",
        "upkey",
        "Forest Ambience with Birds",
        "https://freesound.org/people/upkey/sounds/826326/",
        0.33,
        0.25,
        "bird"
    ),
    builtin!(
        "crickets",
        "夜虫",
        "Defelozedd94",
        "Crickets At Night - Raw sound",
        "https://freesound.org/people/Defelozedd94/sounds/522299/",
        0.75,
        0.65,
        "bug"
    ),
    builtin!(
        "fireplace",
        "篝火",
        "Davor",
        "Fire crackling in fireplace",
        "https://freesound.org/people/Davor/sounds/382616/",
        0.07,
        0.02,
        "flame"
    ),
    builtin!(
        "wind",
        "风声",
        "kkenny101",
        "Looping Wind & Noise",
        "https://freesound.org/people/kkenny101/sounds/852845/",
        0.48,
        0.55,
        "wind"
    ),
    builtin!(
        "leaves",
        "树叶沙沙",
        "Garuda1982",
        "large leaves rustle in the wind sound effect",
        "https://freesound.org/people/Garuda1982/sounds/575645/",
        0.30,
        0.36,
        "leaf"
    ),
    builtin!(
        "cafe",
        "咖啡馆",
        "samyi",
        "Ambience-cafe001.wav",
        "https://freesound.org/people/samyi/sounds/382314/",
        0.09,
        0.13,
        "coffee"
    ),
    builtin!(
        "city",
        "城市街道",
        "visionear",
        "Ciudad de Mexico DF Colonia Roma Busy Street traffic urban city ambience Ed Larez VSNR",
        "https://freesound.org/people/visionear/sounds/723607/",
        0.62,
        0.80,
        "building-2"
    ),
    builtin!(
        "train",
        "列车",
        "Anya_Media",
        "High Speed Train - 3  int high speed train entering station doors cu.mp3",
        "https://freesound.org/people/Anya_Media/sounds/556395/",
        0.60,
        0.45,
        "train-front"
    ),
    builtin!(
        "airplane",
        "机舱",
        "FillSoko",
        "Airplane cabin ambience / atmosphere Airbus A330-300",
        "https://freesound.org/people/FillSoko/sounds/456092/",
        0.56,
        0.68,
        "plane"
    ),
    builtin!(
        "typing",
        "键盘打字",
        "stu556",
        "Mechanical Keyboard Typing (Treble Version)",
        "https://freesound.org/people/stu556/sounds/450282/",
        0.68,
        0.55,
        "keyboard"
    ),
    builtin!(
        "cat-purr",
        "猫呼噜",
        "megrez7274",
        "SND_CatPurring_Loop_01.wav",
        "https://freesound.org/people/megrez7274/sounds/508688/",
        0.92,
        0.08,
        "cat"
    ),
    builtin!(
        "white-noise",
        "白噪音",
        "newagesoup",
        "WHITE_NOISE-10s.wav",
        "https://freesound.org/people/newagesoup/sounds/349315/",
        0.60,
        0.60,
        "audio-lines"
    ),
    builtin!(
        "brown-noise",
        "棕噪音",
        "newagesoup",
        "BROWN_NOISE-10s.wav",
        "https://freesound.org/people/newagesoup/sounds/349314/",
        0.08,
        0.05,
        "audio-lines"
    ),
    builtin!(
        "singing-bowl",
        "颂钵",
        "hollandm",
        "Singing Bowl, long without reverb",
        "https://freesound.org/people/hollandm/sounds/573805/",
        0.13,
        0.78,
        "bell"
    ),
];

pub fn builtin_track(id: &str) -> Option<&'static BuiltinTrack> {
    BUILTIN_TRACKS.iter().find(|track| track.id == id)
}

/// Decoded MP3 bytes for a built-in track.
pub fn builtin_mp3(track: &BuiltinTrack) -> Option<Vec<u8>> {
    crate::decode_base64(track.asset_b64)
}

/// Playback order. 「循环」 in the music-app sense is
/// [`PlayMode::RepeatAll`] (the list loops); the four modes are
/// the standard set every music app cycles through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlayMode {
    /// 顺序播放： play down the list, stop at the end.
    #[default]
    Sequential,
    /// 列表循环： play down the list, wrap to the top.
    RepeatAll,
    /// 单曲循环： repeat the current track.
    RepeatOne,
    /// 随机播放： pick a random next track.
    Shuffle,
}

impl PlayMode {
    pub const ALL: [PlayMode; 4] = [
        PlayMode::Sequential,
        PlayMode::RepeatAll,
        PlayMode::RepeatOne,
        PlayMode::Shuffle,
    ];

    pub fn next(self) -> Self {
        match self {
            PlayMode::Sequential => PlayMode::RepeatAll,
            PlayMode::RepeatAll => PlayMode::RepeatOne,
            PlayMode::RepeatOne => PlayMode::Shuffle,
            PlayMode::Shuffle => PlayMode::Sequential,
        }
    }

    /// Simplified-Chinese label; also the i18n source key.
    pub fn label(self) -> &'static str {
        match self {
            PlayMode::Sequential => "顺序播放",
            PlayMode::RepeatAll => "列表循环",
            PlayMode::RepeatOne => "单曲循环",
            PlayMode::Shuffle => "随机播放",
        }
    }
}

/// Where a track's audio comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TrackSource {
    /// One of [`BUILTIN_TRACKS`], by id. Loops seamlessly.
    Builtin { id: String },
    /// A local audio file the user imported.
    Local { path: PathBuf },
    /// An entry extracted from a shared playlist link: title and
    /// artist only, no audio. `matched` is filled when the user
    /// matches it to a local file they already own.
    Remote {
        service: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        matched: Option<PathBuf>,
    },
}

impl TrackSource {
    /// The file to play, if this track has audio at all.
    pub fn local_path(&self) -> Option<&Path> {
        match self {
            TrackSource::Local { path } => Some(path),
            TrackSource::Remote {
                matched: Some(path),
                ..
            } => Some(path),
            _ => None,
        }
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self, TrackSource::Builtin { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// Stable per-library id (never reused within a library).
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub source: TrackSource,
    /// Seconds, when known (probed on import / loop length).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f32>,
    /// Album name from playlist-link extraction, when known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub album: String,
    /// Cover image URL from playlist-link extraction.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cover_url: String,
}

impl Track {
    pub fn playable(&self) -> bool {
        match &self.source {
            TrackSource::Builtin { id } => builtin_track(id).is_some(),
            _ => self.source.local_path().is_some_and(|path| path.is_file()),
        }
    }
}

/// The ten built-in playlist covers: program-generated gradients
/// (two hue stops + a pattern the UI draws), no image files.
#[derive(Clone, Copy, Debug)]
pub struct CoverPreset {
    /// Simplified-Chinese name; also the i18n source key.
    pub name: &'static str,
    pub hue_a: f32,
    pub hue_b: f32,
    /// 0 = soft diagonal, 1 = horizon band, 2 = corner glow.
    pub pattern: u8,
    pub icon: &'static str,
}

pub const COVER_PRESETS: [CoverPreset; 10] = [
    CoverPreset {
        name: "雨夜蓝",
        hue_a: 0.58,
        hue_b: 0.70,
        pattern: 0,
        icon: "cloud-rain",
    },
    CoverPreset {
        name: "篝火橙",
        hue_a: 0.07,
        hue_b: 0.13,
        pattern: 2,
        icon: "flame",
    },
    CoverPreset {
        name: "森林绿",
        hue_a: 0.33,
        hue_b: 0.42,
        pattern: 1,
        icon: "tree-pine",
    },
    CoverPreset {
        name: "海浪青",
        hue_a: 0.50,
        hue_b: 0.56,
        pattern: 1,
        icon: "waves",
    },
    CoverPreset {
        name: "樱粉",
        hue_a: 0.93,
        hue_b: 0.98,
        pattern: 2,
        icon: "heart",
    },
    CoverPreset {
        name: "星空紫",
        hue_a: 0.75,
        hue_b: 0.85,
        pattern: 0,
        icon: "star",
    },
    CoverPreset {
        name: "暖阳黄",
        hue_a: 0.12,
        hue_b: 0.16,
        pattern: 2,
        icon: "sun",
    },
    CoverPreset {
        name: "薄荷",
        hue_a: 0.42,
        hue_b: 0.48,
        pattern: 0,
        icon: "leaf",
    },
    CoverPreset {
        name: "咖啡棕",
        hue_a: 0.08,
        hue_b: 0.05,
        pattern: 1,
        icon: "coffee",
    },
    CoverPreset {
        name: "雪原",
        hue_a: 0.55,
        hue_b: 0.62,
        pattern: 0,
        icon: "snowflake",
    },
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: u64,
    pub name: String,
    /// Index into [`COVER_PRESETS`].
    #[serde(default)]
    pub cover: usize,
    /// Custom cover image file name inside the music data folder
    /// (copied there on pick), overriding the preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// The seeded built-in ambient playlist. It can be renamed
    /// and its tracks removed (restore puts them back), but the
    /// playlist itself can never be deleted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub builtin: bool,
}

impl Playlist {
    pub fn cover_preset(&self) -> CoverPreset {
        COVER_PRESETS[self.cover.min(COVER_PRESETS.len() - 1)]
    }
}

/// The whole music library, persisted as JSON in the user-data
/// folder (`music-library.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Library {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub playlists: Vec<Playlist>,
    #[serde(default)]
    pub mode: PlayMode,
    #[serde(default = "default_volume")]
    pub volume: f32,
    /// Sleep-timer choice in minutes (0 = off), remembered.
    #[serde(default)]
    pub sleep_minutes: u32,
    #[serde(default)]
    pub next_id: u64,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn default_schema() -> u32 {
    1
}

fn default_volume() -> f32 {
    0.7
}

impl Default for Library {
    fn default() -> Self {
        let mut library = Library {
            schema: 1,
            playlists: Vec::new(),
            mode: PlayMode::RepeatAll,
            volume: default_volume(),
            sleep_minutes: 0,
            next_id: 1,
        };
        library.seed_builtin_playlist();
        library
    }
}

impl Library {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// The seeded 「氛围音」 playlist with all twenty built-in
    /// recordings. It is a normal playlist afterwards: rename it,
    /// change its cover, remove tracks — [`Library::restore_builtin`]
    /// puts back any that are missing.
    pub fn seed_builtin_playlist(&mut self) {
        let playlist_id = self.alloc_id();
        let tracks = BUILTIN_TRACKS
            .iter()
            .map(|builtin| Track {
                id: self.alloc_id(),
                title: builtin.title.to_owned(),
                artist: builtin.author.to_owned(),
                source: TrackSource::Builtin {
                    id: builtin.id.to_owned(),
                },
                duration: Some(builtin.loop_seconds),
                album: String::new(),
                cover_url: String::new(),
            })
            .collect();
        self.playlists.insert(
            0,
            Playlist {
                id: playlist_id,
                name: "氛围音".to_owned(),
                cover: 0,
                cover_image: None,
                tracks,
                builtin: true,
            },
        );
    }

    /// Re-adds built-in tracks missing from the first playlist
    /// (or a fresh one when the user deleted every playlist).
    /// Returns how many were restored.
    pub fn restore_builtin(&mut self) -> usize {
        self.ensure_builtin_playlist();
        let index = self
            .playlists
            .iter()
            .position(|playlist| playlist.builtin)
            .unwrap_or(0);
        let present: Vec<String> = self.playlists[index]
            .tracks
            .iter()
            .filter_map(|track| match &track.source {
                TrackSource::Builtin { id } => Some(id.clone()),
                _ => None,
            })
            .collect();
        let mut restored = 0;
        for builtin in BUILTIN_TRACKS {
            if !present.iter().any(|id| id == builtin.id) {
                let track = Track {
                    id: self.alloc_id(),
                    title: builtin.title.to_owned(),
                    artist: builtin.author.to_owned(),
                    source: TrackSource::Builtin {
                        id: builtin.id.to_owned(),
                    },
                    duration: Some(builtin.loop_seconds),
                    album: String::new(),
                    cover_url: String::new(),
                };
                self.playlists[index].tracks.push(track);
                restored += 1;
            }
        }
        restored
    }

    /// Guarantees exactly one built-in playlist exists. Libraries
    /// saved before the `builtin` flag existed get it stamped on
    /// the playlist holding built-in tracks (else the first one);
    /// a library whose built-in playlist was deleted in an old
    /// version gets a fresh seeded one at the front.
    pub fn ensure_builtin_playlist(&mut self) {
        // Exactly one built-in playlist: a corrupt/merged library
        // with several flags used to make every one of them
        // undeletable and hidden from the user-playlist picker.
        let holder = self.playlists.iter().position(|playlist| {
            playlist
                .tracks
                .iter()
                .any(|track| track.source.is_builtin())
        });
        let flagged: Vec<usize> = self
            .playlists
            .iter()
            .enumerate()
            .filter(|(_, playlist)| playlist.builtin)
            .map(|(index, _)| index)
            .collect();
        if !flagged.is_empty() {
            let keep = holder
                .filter(|index| flagged.contains(index))
                .unwrap_or(flagged[0]);
            for (index, playlist) in self.playlists.iter_mut().enumerate() {
                playlist.builtin = index == keep;
            }
            return;
        }
        match holder {
            Some(index) => self.playlists[index].builtin = true,
            // No playlist holds built-in tracks: seed a fresh
            // default instead of stamping the flag on the user's
            // first playlist, which made THEIR list undeletable.
            None => self.seed_builtin_playlist(),
        }
    }

    pub fn builtin_playlist(&self) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.builtin)
    }

    /// Playlists the user created (everything but the built-in).
    pub fn user_playlists(&self) -> Vec<&Playlist> {
        self.playlists
            .iter()
            .filter(|playlist| !playlist.builtin)
            .collect()
    }

    /// Deletes a user playlist. The built-in ambient playlist
    /// refuses: returns false and changes nothing.
    pub fn delete_playlist(&mut self, id: u64) -> bool {
        let Some(index) = self.playlists.iter().position(|p| p.id == id) else {
            return false;
        };
        if self.playlists[index].builtin {
            return false;
        }
        self.playlists.remove(index);
        self.ensure_builtin_playlist();
        true
    }

    pub fn new_playlist(&mut self, name: &str, cover: usize) -> u64 {
        let id = self.alloc_id();
        self.playlists.push(Playlist {
            id,
            name: name.to_owned(),
            cover: cover.min(COVER_PRESETS.len() - 1),
            cover_image: None,
            tracks: Vec::new(),
            builtin: false,
        });
        id
    }

    pub fn playlist(&self, id: u64) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.id == id)
    }

    pub fn playlist_mut(&mut self, id: u64) -> Option<&mut Playlist> {
        self.playlists.iter_mut().find(|playlist| playlist.id == id)
    }

    pub fn add_track(&mut self, playlist_id: u64, mut track: Track) -> Option<u64> {
        // Resolve the playlist BEFORE allocating an id / mutating:
        // a stale id must report failure, not burn an id and let
        // the caller claim success.
        self.playlist(playlist_id)?;
        track.id = self.alloc_id();
        let id = track.id;
        self.playlist_mut(playlist_id)?.tracks.push(track);
        Some(id)
    }

    /// Same title+artist already in the playlist (normalised),
    /// so re-adding an extracted list does not duplicate it.
    pub fn contains_track(&self, playlist_id: u64, title: &str, artist: &str) -> bool {
        let title = normalize_title(title);
        let artist = normalize_title(artist);
        self.playlist(playlist_id).is_some_and(|playlist| {
            playlist.tracks.iter().any(|track| {
                normalize_title(&track.title) == title
                    && (artist.is_empty()
                        || track.artist.is_empty()
                        || normalize_title(&track.artist) == artist)
            })
        })
    }

    pub fn clamped_volume(&self) -> f32 {
        if self.volume.is_finite() {
            self.volume.clamp(0.0, 1.0)
        } else {
            default_volume()
        }
    }

    /// Loads the library; a missing or corrupt file falls back to
    /// the seeded default instead of failing startup.
    pub fn load(path: &Path) -> Library {
        let loaded = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Library>(&bytes).ok());
        match loaded {
            Some(mut library) => {
                library.ensure_builtin_playlist();
                // Keep id allocation ahead of every persisted id.
                let max_id = library
                    .playlists
                    .iter()
                    .flat_map(|playlist| {
                        std::iter::once(playlist.id)
                            .chain(playlist.tracks.iter().map(|track| track.id))
                    })
                    .max()
                    .unwrap_or(0);
                library.next_id = library.next_id.max(max_id + 1);
                library
            }
            None => Library::default(),
        }
    }

    /// Atomic save (write temp + rename) so a crash mid-write
    /// cannot truncate the library.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, path)
    }
}

/// Index of the next track to play, or `None` to stop. `manual`
/// is a user pressing next (always wraps except shuffle picks
/// another); automatic advance honours the mode. `seed` drives
/// shuffle deterministically for tests.
pub fn next_index(
    mode: PlayMode,
    current: usize,
    len: usize,
    manual: bool,
    seed: u64,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match mode {
        PlayMode::RepeatOne if !manual => Some(current.min(len - 1)),
        PlayMode::Shuffle => {
            if len == 1 {
                return Some(0);
            }
            let mut state = seed.max(1);
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let mut pick = (state % len as u64) as usize;
            if pick == current {
                pick = (pick + 1) % len;
            }
            Some(pick)
        }
        PlayMode::Sequential if !manual => {
            if current + 1 < len {
                Some(current + 1)
            } else {
                None
            }
        }
        _ => Some((current + 1) % len),
    }
}

pub fn prev_index(mode: PlayMode, current: usize, len: usize, seed: u64) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if mode == PlayMode::Shuffle {
        return next_index(mode, current, len, true, seed);
    }
    Some(if current == 0 { len - 1 } else { current - 1 })
}

/// Sleep-timer presets in minutes (plus a custom numeric entry
/// in the UI).
pub const SLEEP_PRESETS: [u32; 8] = [5, 10, 15, 20, 30, 60, 90, 120];

/// Parses a custom sleep duration: digits only (minutes), 1..=720.
pub fn parse_sleep_minutes(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let minutes: u32 = text.parse().ok()?;
    (1..=720).contains(&minutes).then_some(minutes)
}

/// Audio file extensions the importer accepts (rodio/symphonia
/// decoders enabled in the workspace: mp3, flac, vorbis, wav,
/// mp4/aac).
pub const AUDIO_EXTENSIONS: [&str; 8] = ["mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma"];

pub fn is_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            AUDIO_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        })
}

/// Title/artist guessed from a file name: `Artist - Title.mp3`
/// splits, anything else is the title with an empty artist.
pub fn title_artist_from_path(path: &Path) -> (String, String) {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some((artist, title)) = stem.split_once(" - ") {
        let (artist, title) = (artist.trim(), title.trim());
        if !artist.is_empty() && !title.is_empty() {
            return (title.to_owned(), artist.to_owned());
        }
    }
    (stem, String::new())
}

/// Probes a local file's duration with the real decoder; `None`
/// when the format carries no duration or cannot be decoded.
pub fn probe_duration(path: &Path) -> Option<f32> {
    let file = std::fs::File::open(path).ok()?;
    let decoder = rodio::Decoder::try_from(std::io::BufReader::new(file)).ok()?;
    decoder
        .total_duration()
        .map(|duration| duration.as_secs_f32())
        .filter(|seconds| *seconds > 0.0)
}

/// Exports a playlist as M3U8. Local tracks carry their path;
/// built-in tracks carry an `#EIRVAN-BUILTIN:` marker so a
/// re-import restores them; remote-only entries export as
/// `#EXTINF` with no file line (a list, not audio).
pub fn export_m3u8(playlist: &Playlist) -> String {
    let mut out = String::from("#EXTM3U\n");
    out.push_str(&format!("#PLAYLIST:{}\n", playlist.name));
    for track in &playlist.tracks {
        let seconds = track.duration.map(|d| d.round() as i64).unwrap_or(-1);
        let label = if track.artist.is_empty() {
            track.title.clone()
        } else {
            format!("{} - {}", track.artist, track.title)
        };
        out.push_str(&format!("#EXTINF:{seconds},{label}\n"));
        match &track.source {
            TrackSource::Builtin { id } => {
                out.push_str(&format!("#EIRVAN-BUILTIN:{id}\n"));
            }
            source => {
                if let Some(path) = source.local_path() {
                    out.push_str(&format!("{}\n", path.display()));
                }
            }
        }
    }
    out
}

/// Parses an M3U/M3U8 playlist (ours or another player's).
/// Relative paths resolve against `base_dir`.
pub fn import_m3u8(text: &str, base_dir: &Path) -> (String, Vec<Track>) {
    let mut name = String::new();
    let mut tracks = Vec::new();
    let mut pending: Option<(String, String, Option<f32>)> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#PLAYLIST:") {
            name = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let (seconds, label) = rest.split_once(',').unwrap_or(("-1", rest));
            let duration = seconds
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|seconds| *seconds > 0.0);
            let (title, artist) = match label.trim().split_once(" - ") {
                Some((artist, title)) => (title.trim().to_owned(), artist.trim().to_owned()),
                None => (label.trim().to_owned(), String::new()),
            };
            pending = Some((title, artist, duration));
        } else if let Some(id) = line.strip_prefix("#EIRVAN-BUILTIN:") {
            if let Some(builtin) = builtin_track(id.trim()) {
                let (title, artist, _) = pending
                    .take()
                    .unwrap_or_else(|| (builtin.title.to_owned(), builtin.author.to_owned(), None));
                tracks.push(Track {
                    id: 0,
                    title,
                    artist,
                    source: TrackSource::Builtin {
                        id: builtin.id.to_owned(),
                    },
                    duration: Some(builtin.loop_seconds),
                    album: String::new(),
                    cover_url: String::new(),
                });
            }
        } else if line.starts_with('#') {
            continue;
        } else {
            let path = PathBuf::from(line);
            let path = if path.is_absolute() {
                path
            } else {
                base_dir.join(path)
            };
            let (title, artist, duration) = pending.take().unwrap_or_else(|| {
                let (title, artist) = title_artist_from_path(&path);
                (title, artist, None)
            });
            tracks.push(Track {
                id: 0,
                title,
                artist,
                source: TrackSource::Local { path },
                duration,
                album: String::new(),
                cover_url: String::new(),
            });
        }
    }
    // A trailing #EXTINF with no file line is a remote-only entry.
    if let Some((title, artist, duration)) = pending {
        tracks.push(Track {
            id: 0,
            title,
            artist,
            source: TrackSource::Remote {
                service: "m3u".to_owned(),
                matched: None,
            },
            duration,
            album: String::new(),
            cover_url: String::new(),
        });
    }
    (name, tracks)
}

/// Normalises a title for local-file matching: lowercase, drop
/// punctuation/space/brackets and common suffixes.
pub fn normalize_title(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

/// Matches remote entries to local files by normalised title
/// appearing in the file name. Returns how many matched.
pub fn match_local_files(tracks: &mut [Track], files: &[PathBuf]) -> usize {
    let mut matched = 0;
    for track in tracks.iter_mut() {
        let TrackSource::Remote { matched: slot, .. } = &mut track.source else {
            continue;
        };
        if slot.is_some() {
            continue;
        }
        let needle = normalize_title(&track.title);
        if needle.chars().count() < 2 {
            continue;
        }
        if let Some(file) = files.iter().find(|file| {
            file.file_stem()
                .map(|stem| normalize_title(&stem.to_string_lossy()))
                .is_some_and(|stem| stem.contains(&needle))
        }) {
            *slot = Some(file.clone());
            matched += 1;
        }
    }
    matched
}

// ---- Playlist-link extraction ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistService {
    NetEase,
    QqMusic,
    Kugou,
    Kuwo,
    Spotify,
    AppleMusic,
    Unknown,
}

impl PlaylistService {
    pub fn id(self) -> &'static str {
        match self {
            PlaylistService::NetEase => "netease",
            PlaylistService::QqMusic => "qq",
            PlaylistService::Kugou => "kugou",
            PlaylistService::Kuwo => "kuwo",
            PlaylistService::Spotify => "spotify",
            PlaylistService::AppleMusic => "apple",
            PlaylistService::Unknown => "web",
        }
    }

    /// Simplified-Chinese name; also the i18n source key.
    pub fn label(self) -> &'static str {
        match self {
            PlaylistService::NetEase => "网易云音乐",
            PlaylistService::QqMusic => "QQ音乐",
            PlaylistService::Kugou => "酷狗音乐",
            PlaylistService::Kuwo => "酷我音乐",
            PlaylistService::Spotify => "Spotify",
            PlaylistService::AppleMusic => "Apple Music",
            PlaylistService::Unknown => "网页歌单",
        }
    }
}

/// A share link resolved to a service + playlist id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistLink {
    pub service: PlaylistService,
    pub id: String,
    /// The URL to fetch for the track list (public endpoint or
    /// the share page itself).
    pub fetch_url: String,
    /// Referer some public endpoints require.
    pub referer: Option<&'static str>,
    /// Short share link (163cn.tv, c6.y.qq.com, spotify.link…):
    /// follow its redirect first, then re-parse the real URL.
    pub resolve_first: bool,
}

/// Pulls the first http(s) URL out of pasted share text. Music
/// apps share as「歌单名 https://163cn.tv/xxxx (@网易云音乐)」,
/// not a bare URL — requiring the paste to *start* with https
/// was why extraction "didn't work" for real shares. Trailing
/// sentence punctuation and closing brackets are trimmed.
pub fn extract_url_from_text(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let Some(start) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| lower.find(scheme))
        .min()
    else {
        // Schemeless share (`163cn.tv/abc`, `music.163.com/...`)
        // copied without the scheme still resolves.
        const HOSTS: &[&str] = &[
            "163cn.tv/",
            "music.163.com/",
            "c6.y.qq.com/",
            "y.qq.com/",
            "open.spotify.com/",
            "spotify.link/",
            "music.apple.com/",
            "apple.co/",
            "kugou.com/",
            "kuwo.cn/",
        ];
        let at = HOSTS.iter().filter_map(|host| lower.find(host)).min()?;
        let rest = &raw[at..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '。' | '，' | '）' | '】' | '"' | '\'')
            })
            .unwrap_or(rest.len());
        return Some(format!("https://{}", &rest[..end]));
    };
    let rest = &raw[start..];
    let end = rest
        .find(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '<'
                        | '>'
                        | '|'
                        | '\\'
                        | '（'
                        | '）'
                        | '【'
                        | '】'
                        | '《'
                        | '》'
                        | '。'
                        | '，'
                        | '、'
                        | '；'
                        | '：'
                        | '！'
                        | '？'
                        | '“'
                        | '”'
                        | '‘'
                        | '’'
                )
        })
        .unwrap_or(rest.len());
    let mut url = rest[..end]
        .trim_end_matches(['.', ',', ';', ':', '!', '?'])
        .to_owned();
    // A closing paren that the URL itself never opened is prose.
    while url.ends_with(')') && url.matches('(').count() < url.matches(')').count() {
        url.pop();
    }
    (url.len() > "https://".len()).then_some(url)
}

fn query_param(url: &str, key: &str) -> Option<String> {
    // Search every ?/# segment: hash-routed links carry the id
    // after `#/playlist?id=123`, mixed links after both.
    for segment in url.split(['?', '#']).skip(1) {
        for part in segment.split('&') {
            if let Some((name, value)) = part.split_once('=')
                && name == key
                && !value.is_empty()
            {
                let value = value.split(['/', '#']).next().unwrap_or(value);
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
    }
    None
}

fn path_segment_after(url: &str, marker: &str) -> Option<String> {
    // Path only (plus hash-route path): a marker inside the query
    // (`?next=playlist/123`) must not be taken as the playlist id.
    let after_host = url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split_once('/').map(|(_, path)| path))
        .unwrap_or(url);
    let path = after_host.split('?').next().unwrap_or(after_host);
    let rest = path.split(marker).nth(1)?;
    let segment = rest
        .split(['/', '?', '#', '&'])
        .next()?
        .trim_end_matches(".html");
    (!segment.is_empty()).then(|| segment.to_owned())
}

/// Recognises mainstream music-app playlist share links and maps
/// each to the public endpoint that lists its tracks. Unknown
/// links fall back to fetching the page and reading embedded
/// structured data. Only the list is ever read — see module docs.
pub fn parse_playlist_link(raw: &str) -> Option<PlaylistLink> {
    let url = extract_url_from_text(raw)?;
    let lower = url.to_ascii_lowercase();
    let host = lower
        .split("://")
        .nth(1)
        .unwrap_or_default()
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_owned();
    // Host equality/suffix only: `evil.example/music.163.com/x`
    // or `music.163.com.evil.example` must not classify as the
    // real service (the old substring check did both).
    let host_is = |domain: &str| {
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    };
    // Short share links carry no playlist id; they redirect to
    // the real playlist page. The fetcher resolves them first.
    let short_service = match host.as_str() {
        "163cn.tv" => Some(PlaylistService::NetEase),
        "c6.y.qq.com" => Some(PlaylistService::QqMusic),
        "spotify.link" => Some(PlaylistService::Spotify),
        "apple.co" => Some(PlaylistService::AppleMusic),
        _ => None,
    };
    if let Some(service) = short_service {
        return Some(PlaylistLink {
            service,
            id: String::new(),
            fetch_url: url,
            referer: None,
            resolve_first: true,
        });
    }
    if host_is("music.163.com") {
        let id = query_param(&url, "id").or_else(|| path_segment_after(&url, "playlist/"))?;
        return Some(PlaylistLink {
            service: PlaylistService::NetEase,
            fetch_url: format!("https://music.163.com/api/playlist/detail?id={id}"),
            id,
            referer: Some("https://music.163.com/"),
            resolve_first: false,
        });
    }
    if host_is("y.qq.com") {
        let id = path_segment_after(&url, "playlist/")
            .or_else(|| query_param(&url, "id"))
            .or_else(|| query_param(&url, "disstid"))?;
        return Some(PlaylistLink {
            service: PlaylistService::QqMusic,
            // The web player's own endpoint + the parameters it
            // sends (g_tk/loginUin/hostUin/platform). The old
            // qzone/fcg-bin path without them answers code -1.
            fetch_url: format!(
                "https://c.y.qq.com/qzone-music/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg?type=1&json=1&utf8=1&onlysong=0&disstid={id}&format=json&g_tk=5381&loginUin=0&hostUin=0&platform=yqq.json&needNewCode=0"
            ),
            id,
            referer: Some("https://y.qq.com/"),
            resolve_first: false,
        });
    }
    if host_is("kugou.com") {
        let id = path_segment_after(&url, "special/single/")
            .or_else(|| path_segment_after(&url, "songlist/"))
            .or_else(|| query_param(&url, "id"))
            .unwrap_or_default();
        return Some(PlaylistLink {
            service: PlaylistService::Kugou,
            fetch_url: url,
            id,
            referer: Some("https://www.kugou.com/"),
            resolve_first: false,
        });
    }
    if host_is("kuwo.cn") {
        let id = path_segment_after(&url, "playlist_detail/")
            .or_else(|| query_param(&url, "pid"))
            .unwrap_or_default();
        return Some(PlaylistLink {
            service: PlaylistService::Kuwo,
            // nplserver is the endpoint the Kuwo web player
            // itself lists playlists from; the api/www route
            // needs a csrf cookie pair and answers empty here.
            fetch_url: format!(
                "https://nplserver.kuwo.cn/pl.svc?op=getlistinfo&pid={id}&pn=0&rn=1000&encode=utf8&keyset=pl2012&identity=kuwo&pcmp4=1&vipver=MUSIC_9.0.5.0_W1&newver=1"
            ),
            id,
            referer: Some("https://www.kuwo.cn/"),
            resolve_first: false,
        });
    }
    if host_is("open.spotify.com") {
        let id = path_segment_after(&url, "playlist/")?;
        return Some(PlaylistLink {
            service: PlaylistService::Spotify,
            fetch_url: format!("https://open.spotify.com/embed/playlist/{id}"),
            id,
            referer: None,
            resolve_first: false,
        });
    }
    if host_is("music.apple.com") {
        let id = url.rsplit('/').next().unwrap_or_default().to_owned();
        return Some(PlaylistLink {
            service: PlaylistService::AppleMusic,
            fetch_url: url,
            id,
            referer: None,
            resolve_first: false,
        });
    }
    Some(PlaylistLink {
        service: PlaylistService::Unknown,
        id: String::new(),
        fetch_url: url,
        referer: None,
        resolve_first: false,
    })
}

/// Resolves a redirect `Location` against the URL that produced
/// it: absolute, protocol-relative, root-relative, path-relative
/// and query-only forms. Short-link chains commonly answer with
/// a relative Location; treating it as a fetchable URL failed
/// the whole extraction.
pub fn resolve_redirect_url(base: &str, location: &str) -> String {
    let location = location.trim();
    let lower = location.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return location.to_owned();
    }
    let Some(scheme_end) = base.find("://") else {
        return location.to_owned();
    };
    let scheme = &base[..scheme_end];
    if let Some(rest) = location.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    let after_scheme = &base[scheme_end + 3..];
    let host_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let origin = format!("{scheme}://{}", &after_scheme[..host_end]);
    if location.starts_with('/') {
        return format!("{origin}{location}");
    }
    let path = after_scheme[host_end..]
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    if let Some(query) = location.strip_prefix('?') {
        return format!("{origin}{path}?{query}");
    }
    let dir = match path.rfind('/') {
        Some(at) => &path[..=at],
        None => "/",
    };
    let mut segments: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in location.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("{origin}/{}", segments.join("/"))
}

/// One extracted track: what the share page itself lists.
/// Metadata only — never audio (see module docs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtractedTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: String,
}

/// A track list extracted from a share link.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtractedPlaylist {
    pub name: String,
    pub cover_url: String,
    pub tracks: Vec<ExtractedTrack>,
}

fn json_str(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|v| v.as_str())
            && !text.trim().is_empty()
        {
            return text.trim().to_owned();
        }
    }
    String::new()
}

fn artists_of(value: &serde_json::Value) -> String {
    for key in ["artists", "ar", "singer", "artist"] {
        match value.get(key) {
            Some(serde_json::Value::Array(list)) => {
                let names: Vec<String> = list
                    .iter()
                    .map(|artist| json_str(artist, &["name", "title"]))
                    .filter(|name| !name.is_empty())
                    .collect();
                if !names.is_empty() {
                    return names.join(" / ");
                }
            }
            Some(serde_json::Value::String(text)) if !text.trim().is_empty() => {
                return text.trim().to_owned();
            }
            _ => {}
        }
    }
    String::new()
}

fn album_of(value: &serde_json::Value) -> (String, String) {
    for key in ["album", "al"] {
        if let Some(album) = value.get(key) {
            if let Some(name) = album.as_str() {
                if !name.trim().is_empty() {
                    return (name.trim().to_owned(), String::new());
                }
            } else {
                let name = json_str(album, &["name", "title"]);
                let cover = json_str(album, &["picUrl", "cover", "pic"]);
                if !name.is_empty() || !cover.is_empty() {
                    return (name, cover);
                }
            }
        }
    }
    (String::new(), String::new())
}

/// Parses whichever shape the fetched body turned out to be:
/// service JSON first, then embedded page data (Spotify embed
/// JSON, Apple/Kugou/generic HTML structured data).
pub fn parse_extracted(service: PlaylistService, body: &str) -> Option<ExtractedPlaylist> {
    let parsed = match service {
        PlaylistService::NetEase => parse_netease(body),
        PlaylistService::QqMusic => parse_qq(body),
        PlaylistService::Kuwo => parse_kuwo(body),
        PlaylistService::Spotify => parse_spotify(body),
        PlaylistService::Kugou | PlaylistService::AppleMusic | PlaylistService::Unknown => {
            parse_page_tracks(body)
        }
    };
    parsed
        .filter(|list| !list.tracks.is_empty())
        .or_else(|| parse_page_tracks(body))
        .filter(|list| !list.tracks.is_empty())
}

fn parse_netease(body: &str) -> Option<ExtractedPlaylist> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let result = value
        .get("result")
        .or_else(|| value.get("playlist"))
        .unwrap_or(&value);
    let name = json_str(result, &["name"]);
    let cover_url = json_str(result, &["coverImgUrl", "picUrl"]);
    let tracks = result
        .get("tracks")?
        .as_array()?
        .iter()
        .map(|track| {
            let (album, cover_url) = album_of(track);
            ExtractedTrack {
                title: json_str(track, &["name"]),
                artist: artists_of(track),
                album,
                cover_url,
            }
        })
        .filter(|track| !track.title.is_empty())
        .collect();
    Some(ExtractedPlaylist {
        name,
        cover_url,
        tracks,
    })
}

fn parse_qq(body: &str) -> Option<ExtractedPlaylist> {
    // The endpoint sometimes wraps JSON in a callback.
    let trimmed = body.trim().trim_end_matches(';').trim();
    let json = match trimmed.split_once('(') {
        Some((name, rest))
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.'))
                && rest.trim_end().ends_with(')') =>
        {
            rest.trim_end().trim_end_matches(')').trim()
        }
        _ => trimmed,
    };
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let cd = value.get("cdlist")?.as_array()?.first()?;
    let name = json_str(cd, &["dissname", "name"]);
    let cover_url = json_str(cd, &["logo", "pic"]);
    let tracks = cd
        .get("songlist")?
        .as_array()?
        .iter()
        .map(|track| {
            let album = json_str(track, &["albumname", "album"]);
            let albummid = json_str(track, &["albummid"]);
            // QQ album art lives on the gtimg CDN by album mid.
            let cover_url = if albummid.is_empty() {
                String::new()
            } else {
                format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{albummid}.jpg")
            };
            ExtractedTrack {
                title: json_str(track, &["songname", "name", "title"]),
                artist: artists_of(track),
                album,
                cover_url,
            }
        })
        .filter(|track| !track.title.is_empty())
        .collect();
    Some(ExtractedPlaylist {
        name,
        cover_url,
        tracks,
    })
}

fn parse_kuwo(body: &str) -> Option<ExtractedPlaylist> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let data = value.get("data").unwrap_or(&value);
    let name = json_str(data, &["title", "name"]);
    let cover_url = json_str(data, &["pic", "img"]);
    let list = data
        .get("musiclist")
        .or_else(|| data.get("musicList"))
        .or_else(|| data.get("list"))?
        .as_array()?;
    let tracks = list
        .iter()
        .map(|track| ExtractedTrack {
            title: json_str(track, &["name", "title", "FSONGNAME"]),
            artist: json_str(track, &["artist", "singer", "FARTIST"]),
            album: json_str(track, &["album", "FALBUM"]),
            cover_url: json_str(track, &["albumpic", "pic"]),
        })
        .filter(|track| !track.title.is_empty())
        .collect();
    Some(ExtractedPlaylist {
        name,
        cover_url,
        tracks,
    })
}

/// Spotify's public embed page carries the track list as JSON
/// (`trackList: [{title, subtitle}]`) — readable without an
/// account, and only titles/artists are taken from it.
fn parse_spotify(body: &str) -> Option<ExtractedPlaylist> {
    let name = extract_json_string(body, "\"name\":\"")
        .or_else(|| html_title(body))
        .unwrap_or_default();
    let cover_url = extract_json_string(body, "\"image\":\"")
        .filter(|url| url.starts_with("http"))
        .unwrap_or_default();
    let mut tracks: Vec<ExtractedTrack> = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("\"title\":\"") {
        rest = &rest[at + 9..];
        let Some(title) = read_json_string(rest) else {
            break;
        };
        let window = &rest[..rest.len().min(400)];
        let artist = window
            .find("\"subtitle\":\"")
            .and_then(|at| read_json_string(&window[at + 12..]))
            .unwrap_or_default();
        if !title.is_empty()
            && !tracks
                .iter()
                .any(|held| held.title == title && held.artist == artist)
        {
            tracks.push(ExtractedTrack {
                title,
                artist,
                album: String::new(),
                cover_url: cover_url.clone(),
            });
        }
    }
    Some(ExtractedPlaylist {
        name,
        cover_url,
        tracks,
    })
}

/// Generic page extraction: JSON-LD `MusicPlaylist`/`ItemList`,
/// Apple Music's embedded `{"name":…,"artistName":…}` objects,
/// and Kugou's `data` song arrays. Deliberately conservative:
/// pairs are only taken from structured data, never guessed
/// from visible text.
fn parse_page_tracks(body: &str) -> Option<ExtractedPlaylist> {
    let name = html_title(body).unwrap_or_default();
    let cover_url = meta_property(body, "og:image").unwrap_or_default();
    let mut tracks: Vec<ExtractedTrack> = Vec::new();
    // Apple-style objects.
    let mut rest = body;
    while let Some(at) = rest.find("\"artistName\":\"") {
        let before = &rest[..at];
        rest = &rest[at + 14..];
        let Some(artist) = read_json_string(rest) else {
            break;
        };
        let window_start = before.len().saturating_sub(300);
        if let Some(name_at) = before[window_start..].rfind("\"name\":\"")
            && let Some(title) = read_json_string(&before[window_start + name_at + 8..])
            && !title.is_empty()
            && !tracks
                .iter()
                .any(|held| held.title == title && held.artist == artist)
        {
            let window = &rest[..rest.len().min(400)];
            let album = window
                .find("\"albumName\":\"")
                .and_then(|at| read_json_string(&window[at + 13..]))
                .unwrap_or_default();
            tracks.push(ExtractedTrack {
                title,
                artist,
                album,
                cover_url: cover_url.clone(),
            });
        }
    }
    if tracks.is_empty() {
        // Kugou-style: {"SongName":"…","SingerName":"…"} or
        // {"songname":…,"singername":…} in embedded JSON.
        for (title_key, artist_key, album_key) in [
            ("\"SongName\":\"", "\"SingerName\":\"", "\"AlbumName\":\""),
            ("\"songname\":\"", "\"singername\":\"", "\"album_name\":\""),
            (
                "\"audio_name\":\"",
                "\"author_name\":\"",
                "\"album_name\":\"",
            ),
        ] {
            let mut rest = body;
            while let Some(at) = rest.find(title_key) {
                rest = &rest[at + title_key.len()..];
                let Some(title) = read_json_string(rest) else {
                    break;
                };
                let window = &rest[..rest.len().min(500)];
                let artist = window
                    .find(artist_key)
                    .and_then(|at| read_json_string(&window[at + artist_key.len()..]))
                    .unwrap_or_default();
                let album = window
                    .find(album_key)
                    .and_then(|at| read_json_string(&window[at + album_key.len()..]))
                    .unwrap_or_default();
                if !title.is_empty()
                    && !tracks
                        .iter()
                        .any(|held| held.title == title && held.artist == artist)
                {
                    tracks.push(ExtractedTrack {
                        title,
                        artist,
                        album,
                        cover_url: cover_url.clone(),
                    });
                }
            }
            if !tracks.is_empty() {
                break;
            }
        }
    }
    Some(ExtractedPlaylist {
        name,
        cover_url,
        tracks,
    })
}

fn meta_property(body: &str, key: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let at = lower.find(&key.to_ascii_lowercase())?;
    let window = &body[at..body.len().min(at + 500)];
    let content_at = window.to_ascii_lowercase().find("content=")?;
    let rest = window[content_at + 8..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let value = rest[1..].split(quote).next()?.trim();
        (!value.is_empty()).then(|| value.replace("&amp;", "&"))
    } else {
        None
    }
}

fn html_title(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open = body[start..].find('>')? + start + 1;
    let end = lower[open..].find("</title>")? + open;
    let title = body[open..end].trim();
    (!title.is_empty()).then(|| title.to_owned())
}

fn extract_json_string(body: &str, marker: &str) -> Option<String> {
    let at = body.find(marker)?;
    read_json_string(&body[at + marker.len()..])
}

/// Reads a JSON string body (the part after the opening quote),
/// unescaping the common escapes.
fn read_json_string(rest: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                    }
                }
                other => out.push(other),
            },
            ch => out.push(ch),
        }
        if out.chars().count() > 300 {
            return None;
        }
    }
    Some(out.trim().to_owned())
}

// ---- Playback engine ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// What the UI reads each tick. The engine thread owns the rodio
/// sink; this snapshot is the only shared surface.
#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    pub status: PlaybackStatus,
    /// Track id currently loaded (0 = none).
    pub track_id: u64,
    /// Position within the track (loops wrap to the loop length).
    pub position: f32,
    /// Track duration when known (loop length for built-ins).
    pub duration: Option<f32>,
    pub volume: f32,
    /// Seconds left on the sleep timer, when armed.
    pub sleep_remaining: Option<f32>,
    /// Bumped every time a track ends on its own; the UI watches
    /// it to advance the queue per play mode.
    pub finished_generation: u64,
    /// Bumped when the sleep timer stops playback (fade-out done).
    pub sleep_generation: u64,
    /// Last human-readable failure (decode / device), if any.
    pub error: Option<String>,
}

enum PlayerCommand {
    Play {
        track_id: u64,
        source: PlaySource,
        loop_forever: bool,
        duration: Option<f32>,
    },
    Pause,
    Resume,
    Stop,
    Seek(f32),
    SetVolume(f32),
    SetSleep(Option<Duration>),
}

enum PlaySource {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// The music player: one engine thread per app, cheap to clone.
/// Built-in ambient tracks and single-repeat loop seamlessly;
/// other tracks end and bump `finished_generation`. The sleep
/// timer fades the volume out over its last ten seconds, then
/// stops. Any audio failure is reported in the snapshot, never
/// a panic.
#[derive(Clone)]
pub struct MusicPlayer {
    commands: mpsc::Sender<PlayerCommand>,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
    spectrum: super::spectrum::SpectrumTap,
}

impl Default for MusicPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicPlayer {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel::<PlayerCommand>();
        let snapshot = Arc::new(Mutex::new(PlayerSnapshot {
            volume: default_volume(),
            ..PlayerSnapshot::default()
        }));
        let shared = snapshot.clone();
        let spectrum = super::spectrum::SpectrumTap::new();
        let tap = spectrum.clone();
        std::thread::spawn(move || engine(receiver, shared, tap));
        MusicPlayer {
            commands: sender,
            snapshot,
            spectrum,
        }
    }

    /// Live spectrum bands from the actual samples flowing to
    /// the sink (tap source in the engine), for the ambient
    /// spectrum strip above the status bar.
    pub fn spectrum(&self) -> super::spectrum::SpectrumSnapshot {
        self.spectrum.snapshot()
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn send(&self, command: PlayerCommand) {
        let _ = self.commands.send(command);
    }

    /// Plays a track: built-in bytes, or a local file (also the
    /// matched file of a remote entry). Returns false when the
    /// track has no audio to play.
    pub fn play_track(&self, track: &Track, repeat_one: bool) -> bool {
        let (source, loop_forever, duration) = match &track.source {
            TrackSource::Builtin { id } => {
                let Some(builtin) = builtin_track(id) else {
                    return false;
                };
                let Some(bytes) = builtin_mp3(builtin) else {
                    return false;
                };
                (PlaySource::Bytes(bytes), true, Some(builtin.loop_seconds))
            }
            source => {
                let Some(path) = source.local_path() else {
                    return false;
                };
                // No duration probe here: this runs on the UI
                // thread, and probing opens a decoder (a symphonia
                // format scan) on it. The engine thread fills the
                // duration from the decoder it already opened.
                (
                    PlaySource::File(path.to_owned()),
                    repeat_one,
                    track.duration,
                )
            }
        };
        self.send(PlayerCommand::Play {
            track_id: track.id,
            source,
            loop_forever,
            duration,
        });
        true
    }

    pub fn pause(&self) {
        self.send(PlayerCommand::Pause);
    }

    pub fn resume(&self) {
        self.send(PlayerCommand::Resume);
    }

    pub fn stop(&self) {
        self.send(PlayerCommand::Stop);
    }

    /// Seeks to a position in seconds (within the loop for
    /// built-in tracks).
    pub fn seek(&self, seconds: f32) {
        self.send(PlayerCommand::Seek(seconds.max(0.0)));
    }

    pub fn set_volume(&self, volume: f32) {
        self.send(PlayerCommand::SetVolume(volume.clamp(0.0, 1.0)));
    }

    /// Arms (or clears) the sleep timer: playback fades out over
    /// the last ten seconds and stops.
    pub fn set_sleep(&self, minutes: Option<u32>) {
        self.send(PlayerCommand::SetSleep(
            minutes.map(|minutes| Duration::from_secs(u64::from(minutes) * 60)),
        ));
    }
}

/// Span-length guard around a decoder.
///
/// rodio's symphonia decoder reports `current_span_len() ==
/// Some(0)` before its first packet is decoded (measured on
/// every built-in MP3: span `Some(0)`, then `Some(576)` after
/// one sample). rodio's `Buffered` — the inside of
/// `repeat_infinite` — treats a zero span as end-of-stream, so
/// a looping decoder yielded zero samples forever: the UI said
/// 正在播放， the sink was empty, and nothing ever sounded or
/// ended. Reporting a zero span as "unknown length" (`None`)
/// makes `Buffered` pull real samples (an empty pull is still
/// a genuine end), and the uniform-format converter downstream
/// likewise stops taking a zero-length first span. Channels
/// and sample rate are already correct before the first packet,
/// so nothing else needs adjusting.
struct NonZeroSpan<S>(S);

impl<S> Iterator for NonZeroSpan<S>
where
    S: rodio::Source,
{
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<S> rodio::Source for NonZeroSpan<S>
where
    S: rodio::Source,
{
    fn current_span_len(&self) -> Option<usize> {
        match self.0.current_span_len() {
            Some(0) => None,
            span => span,
        }
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.0.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.0.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.0.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.0.try_seek(pos)
    }
}

/// The source the engine appends to the sink: guarded span
/// (see [`NonZeroSpan`]), looping when asked. Factored out so
/// tests consume exactly what playback consumes.
fn prepare_source(
    decoder: Box<dyn rodio::Source<Item = f32> + Send>,
    loop_forever: bool,
) -> Box<dyn rodio::Source<Item = f32> + Send> {
    if loop_forever {
        Box::new(NonZeroSpan(decoder).repeat_infinite())
    } else {
        Box::new(NonZeroSpan(decoder))
    }
}

fn engine(
    receiver: mpsc::Receiver<PlayerCommand>,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
    spectrum: super::spectrum::SpectrumTap,
) {
    let mut stream: Option<rodio::OutputStream> = None;
    let mut sink: Option<rodio::Sink> = None;
    let mut volume = default_volume();
    let mut loop_forever = false;
    let mut sleep_deadline: Option<Instant> = None;
    let mut was_playing = false;

    fn publish(snapshot: &Arc<Mutex<PlayerSnapshot>>, update: impl FnOnce(&mut PlayerSnapshot)) {
        let mut held = snapshot.lock().unwrap_or_else(|error| error.into_inner());
        update(&mut held);
    }

    loop {
        // Drain commands with a short tick so position, sleep
        // fade and track-end are noticed promptly.
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(command) => match command {
                PlayerCommand::Play {
                    track_id,
                    source,
                    loop_forever: loops,
                    duration,
                } => {
                    if stream.is_none() {
                        match rodio::OutputStreamBuilder::open_default_stream() {
                            Ok(opened) => stream = Some(opened),
                            Err(error) => {
                                publish(&snapshot, |held| {
                                    held.status = PlaybackStatus::Stopped;
                                    held.error = Some(error.to_string());
                                });
                                continue;
                            }
                        }
                    }
                    // Boxed so embedded bytes and local files
                    // share one decoder type; local files stream
                    // from disk instead of loading into memory.
                    let decoded: Result<Box<dyn rodio::Source<Item = f32> + Send>, String> =
                        match source {
                            PlaySource::Bytes(bytes) => {
                                rodio::Decoder::try_from(Cursor::new(bytes))
                                    .map(|decoder| {
                                        Box::new(decoder)
                                            as Box<dyn rodio::Source<Item = f32> + Send>
                                    })
                                    .map_err(|error| error.to_string())
                            }
                            PlaySource::File(path) => std::fs::File::open(&path)
                                .map_err(|error| error.to_string())
                                .and_then(|file| {
                                    rodio::Decoder::try_from(std::io::BufReader::new(file))
                                        .map(|decoder| {
                                            Box::new(decoder)
                                                as Box<dyn rodio::Source<Item = f32> + Send>
                                        })
                                        .map_err(|error| error.to_string())
                                }),
                        };
                    match decoded {
                        Ok(decoder) => {
                            let fresh = rodio::Sink::connect_new(stream.as_ref().unwrap().mixer());
                            let total = duration.or_else(|| {
                                decoder.total_duration().map(|total| total.as_secs_f32())
                            });
                            fresh.append(super::spectrum::TapSource::new(
                                prepare_source(decoder, loops),
                                spectrum.clone(),
                            ));
                            fresh.set_volume(volume);
                            if let Some(old) = sink.replace(fresh) {
                                old.stop();
                            }
                            loop_forever = loops;
                            was_playing = true;
                            publish(&snapshot, |held| {
                                held.status = PlaybackStatus::Playing;
                                held.track_id = track_id;
                                held.position = 0.0;
                                held.duration = total;
                                held.volume = volume;
                                held.error = None;
                            });
                        }
                        Err(error) => {
                            publish(&snapshot, |held| {
                                held.status = PlaybackStatus::Stopped;
                                held.error = Some(error);
                            });
                        }
                    }
                }
                PlayerCommand::Pause => {
                    if let Some(sink) = &sink {
                        sink.pause();
                    }
                    publish(&snapshot, |held| {
                        if held.status == PlaybackStatus::Playing {
                            held.status = PlaybackStatus::Paused;
                        }
                    });
                }
                PlayerCommand::Resume => {
                    if let Some(sink) = &sink {
                        sink.play();
                    }
                    publish(&snapshot, |held| {
                        if held.status == PlaybackStatus::Paused {
                            held.status = PlaybackStatus::Playing;
                        }
                    });
                }
                PlayerCommand::Stop => {
                    if let Some(sink) = sink.take() {
                        sink.stop();
                    }
                    was_playing = false;
                    sleep_deadline = None;
                    publish(&snapshot, |held| {
                        held.status = PlaybackStatus::Stopped;
                        held.track_id = 0;
                        held.position = 0.0;
                        held.sleep_remaining = None;
                    });
                }
                PlayerCommand::Seek(seconds) => {
                    if let Some(sink) = &sink {
                        // Seeking a looping source can fail in
                        // rodio; a failed seek just keeps playing.
                        let _ = sink.try_seek(Duration::from_secs_f32(seconds));
                    }
                }
                PlayerCommand::SetVolume(next) => {
                    volume = next;
                    if let Some(sink) = &sink {
                        sink.set_volume(volume);
                    }
                    publish(&snapshot, |held| held.volume = volume);
                }
                PlayerCommand::SetSleep(after) => {
                    sleep_deadline = after.map(|after| Instant::now() + after);
                    if after.is_none()
                        && let Some(sink) = &sink
                    {
                        sink.set_volume(volume);
                    }
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // Sleep timer: fade over the last ten seconds, then stop.
        if let Some(deadline) = sleep_deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if let Some(sink) = sink.take() {
                    sink.stop();
                }
                was_playing = false;
                sleep_deadline = None;
                publish(&snapshot, |held| {
                    held.status = PlaybackStatus::Stopped;
                    held.track_id = 0;
                    held.position = 0.0;
                    held.sleep_remaining = None;
                    held.sleep_generation += 1;
                });
            } else {
                if remaining <= Duration::from_secs(10)
                    && let Some(sink) = &sink
                {
                    let fade = remaining.as_secs_f32() / 10.0;
                    sink.set_volume(volume * fade.clamp(0.0, 1.0));
                }
                publish(&snapshot, |held| {
                    held.sleep_remaining = Some(remaining.as_secs_f32());
                });
            }
        }

        // Position + natural track end.
        if let Some(sink) = &sink {
            let ended = !loop_forever && sink.empty() && was_playing;
            let position = sink.get_pos().as_secs_f32();
            publish(&snapshot, |held| {
                if held.status != PlaybackStatus::Stopped {
                    held.position = match held.duration {
                        Some(total) if total > 0.0 && loop_forever => position % total,
                        _ => position,
                    };
                }
                if ended {
                    held.status = PlaybackStatus::Stopped;
                    held.position = held.duration.unwrap_or(position);
                    held.finished_generation += 1;
                }
            });
            if ended {
                was_playing = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_twenty_unique_loopable_tracks() {
        assert_eq!(BUILTIN_TRACKS.len(), 20);
        let mut ids: Vec<&str> = BUILTIN_TRACKS.iter().map(|track| track.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 20);
        for track in BUILTIN_TRACKS {
            let bytes = builtin_mp3(track).expect("base64 asset decodes");
            // MP3 frame sync or ID3 header, and small: the whole
            // catalogue must stay a minor part of the binary.
            assert!(
                bytes.starts_with(b"ID3") || (bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0),
                "{} is not mp3",
                track.id
            );
            assert!(
                bytes.len() < 160 * 1024,
                "{} too big: {}",
                track.id,
                bytes.len()
            );
            assert!(track.page.starts_with("https://freesound.org/"));
            // The real decoder reads it and reports the loop length.
            let decoder = rodio::Decoder::try_from(Cursor::new(bytes))
                .unwrap_or_else(|error| panic!("{} does not decode: {error}", track.id));
            let seconds = decoder
                .total_duration()
                .map(|duration| duration.as_secs_f32())
                .unwrap_or_default();
            assert!(
                (seconds - LOOP_SECONDS).abs() < 1.5,
                "{} duration {seconds}",
                track.id
            );
        }
        let total: usize = BUILTIN_TRACKS
            .iter()
            .map(|track| builtin_mp3(track).unwrap().len())
            .sum();
        assert!(total < 2 * 1024 * 1024, "catalogue total {total}");
    }

    #[test]
    fn builtin_loops_actually_yield_audible_samples() {
        // Regression: the symphonia decoder's initial
        // `current_span_len() == Some(0)` made rodio's
        // `repeat_infinite` (via `Buffered`) treat every
        // built-in loop as already ended — silent playback
        // that never finished. Consume the exact source the
        // engine appends, past one full loop, and require
        // audible samples on both sides of the wrap.
        let rms =
            |slice: &[f32]| (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt();
        for (index, track) in BUILTIN_TRACKS.iter().enumerate() {
            let bytes = builtin_mp3(track).expect("base64 asset decodes");
            let decoder: Box<dyn rodio::Source<Item = f32> + Send> =
                Box::new(rodio::Decoder::try_from(Cursor::new(bytes)).unwrap());
            let rate = decoder.sample_rate() as usize;
            let channels = decoder.channels() as usize;
            // Every track: one audible second through the loop
            // path (the span bug yielded zero samples at all).
            // The first track also crosses the loop wrap.
            let want = if index == 0 {
                rate * channels * (LOOP_SECONDS as usize + 1)
            } else {
                rate * channels
            };
            let samples: Vec<f32> = prepare_source(decoder, true).take(want).collect();
            assert_eq!(samples.len(), want, "{} loop ended early", track.id);
            assert!(
                rms(&samples[..rate * channels]) > 0.01,
                "{} silent",
                track.id
            );
            if index == 0 {
                let one_loop = rate * channels * LOOP_SECONDS as usize;
                assert!(
                    rms(&samples[one_loop..]) > 0.01,
                    "{} silent after wrap",
                    track.id
                );
            }
        }
    }

    #[test]
    fn library_seeds_restores_and_round_trips() {
        let mut library = Library::default();
        assert_eq!(library.playlists.len(), 1);
        assert_eq!(library.playlists[0].tracks.len(), 20);
        library.playlists[0]
            .tracks
            .retain(|track| track.title != "雨声");
        assert_eq!(library.restore_builtin(), 1);
        assert_eq!(library.restore_builtin(), 0);
        let dir = std::env::temp_dir().join(format!("eirvan-music-test-{}", std::process::id()));
        let path = dir.join("music-library.json");
        library.save(&path).unwrap();
        let loaded = Library::load(&path);
        assert_eq!(loaded.playlists[0].tracks.len(), 20);
        assert_eq!(loaded.mode, PlayMode::RepeatAll);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn play_modes_advance_as_music_apps_do() {
        assert_eq!(next_index(PlayMode::Sequential, 0, 3, false, 1), Some(1));
        assert_eq!(next_index(PlayMode::Sequential, 2, 3, false, 1), None);
        assert_eq!(next_index(PlayMode::Sequential, 2, 3, true, 1), Some(0));
        assert_eq!(next_index(PlayMode::RepeatAll, 2, 3, false, 1), Some(0));
        assert_eq!(next_index(PlayMode::RepeatOne, 1, 3, false, 1), Some(1));
        assert_eq!(next_index(PlayMode::RepeatOne, 1, 3, true, 1), Some(2));
        for seed in 1..50 {
            let pick = next_index(PlayMode::Shuffle, 1, 5, false, seed).unwrap();
            assert!(pick < 5 && pick != 1);
        }
        assert_eq!(prev_index(PlayMode::Sequential, 0, 3, 1), Some(2));
        assert_eq!(next_index(PlayMode::Sequential, 0, 0, true, 1), None);
    }

    #[test]
    fn sleep_minutes_are_digits_only() {
        assert_eq!(parse_sleep_minutes("30"), Some(30));
        assert_eq!(parse_sleep_minutes(" 45 "), Some(45));
        assert_eq!(parse_sleep_minutes(""), None);
        assert_eq!(parse_sleep_minutes("0"), None);
        assert_eq!(parse_sleep_minutes("1.5"), None);
        assert_eq!(parse_sleep_minutes("-5"), None);
        assert_eq!(parse_sleep_minutes("abc"), None);
        assert_eq!(parse_sleep_minutes("9999"), None);
    }

    #[test]
    fn m3u8_round_trips_builtin_local_and_remote() {
        let playlist = Playlist {
            id: 1,
            name: "我的歌单".to_owned(),
            cover: 0,
            cover_image: None,
            builtin: false,
            tracks: vec![
                Track {
                    id: 2,
                    title: "雨声".to_owned(),
                    artist: "samesamesame".to_owned(),
                    source: TrackSource::Builtin {
                        id: "rain".to_owned(),
                    },
                    duration: Some(24.0),
                    album: String::new(),
                    cover_url: String::new(),
                },
                Track {
                    id: 3,
                    title: "晴天".to_owned(),
                    artist: "周杰伦".to_owned(),
                    source: TrackSource::Local {
                        path: PathBuf::from("D:/music/周杰伦 - 晴天.mp3"),
                    },
                    duration: Some(269.0),
                    album: String::new(),
                    cover_url: String::new(),
                },
                Track {
                    id: 4,
                    title: "稻香".to_owned(),
                    artist: "周杰伦".to_owned(),
                    source: TrackSource::Remote {
                        service: "netease".to_owned(),
                        matched: None,
                    },
                    duration: None,
                    album: String::new(),
                    cover_url: String::new(),
                },
            ],
        };
        let text = export_m3u8(&playlist);
        let (name, tracks) = import_m3u8(&text, Path::new("D:/music"));
        assert_eq!(name, "我的歌单");
        assert_eq!(tracks.len(), 3);
        assert!(tracks[0].source.is_builtin());
        assert_eq!(tracks[1].title, "晴天");
        assert_eq!(tracks[1].artist, "周杰伦");
        assert_eq!(tracks[2].title, "稻香");
    }

    #[test]
    fn local_matching_uses_normalised_titles() {
        let mut tracks = vec![Track {
            id: 1,
            title: "晴天 (Live)".to_owned(),
            artist: "周杰伦".to_owned(),
            source: TrackSource::Remote {
                service: "qq".to_owned(),
                matched: None,
            },
            duration: None,
            album: String::new(),
            cover_url: String::new(),
        }];
        let files = vec![PathBuf::from("D:/music/周杰伦-晴天Live.flac")];
        assert_eq!(match_local_files(&mut tracks, &files), 1);
        assert!(tracks[0].source.local_path().is_some());
    }

    #[test]
    fn playlist_links_resolve_to_public_endpoints() {
        let netease = parse_playlist_link("https://music.163.com/#/playlist?id=12345").unwrap();
        assert_eq!(netease.service, PlaylistService::NetEase);
        assert!(netease.fetch_url.contains("id=12345"));
        let qq = parse_playlist_link("https://y.qq.com/n/ryqq/playlist/67890").unwrap();
        assert_eq!(qq.service, PlaylistService::QqMusic);
        assert!(qq.fetch_url.contains("disstid=67890"));
        let spotify =
            parse_playlist_link("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x")
                .unwrap();
        assert_eq!(spotify.service, PlaylistService::Spotify);
        assert!(
            spotify
                .fetch_url
                .contains("/embed/playlist/37i9dQZF1DXcBWIGoYBM5M")
        );
        let apple =
            parse_playlist_link("https://music.apple.com/cn/playlist/%E7%83%AD%E6%AD%8C/pl.abc123")
                .unwrap();
        assert_eq!(apple.service, PlaylistService::AppleMusic);
        assert!(parse_playlist_link("not a link").is_none());
        let kugou =
            parse_playlist_link("https://www.kugou.com/yy/special/single/123456.html").unwrap();
        assert_eq!(kugou.service, PlaylistService::Kugou);
        assert_eq!(kugou.id, "123456");
    }

    #[test]
    fn extracted_lists_parse_per_service() {
        let netease = parse_extracted(
            PlaylistService::NetEase,
            r#"{"result":{"name":"华语精选","tracks":[{"name":"晴天","artists":[{"name":"周杰伦"}]},{"name":"稻香","ar":[{"name":"周杰伦"}]}]}}"#,
        )
        .unwrap();
        assert_eq!(netease.name, "华语精选");
        assert_eq!(netease.tracks[0].title, "晴天");
        assert_eq!(netease.tracks[0].artist, "周杰伦");

        let qq = parse_extracted(
            PlaylistService::QqMusic,
            r#"callback({"cdlist":[{"dissname":"夜晚","songlist":[{"songname":"夜曲","singer":[{"name":"周杰伦"}]}]}]})"#,
        )
        .unwrap();
        assert_eq!(qq.tracks[0].title, "夜曲");

        let spotify = parse_extracted(
            PlaylistService::Spotify,
            r#"<html><head><title>Chill</title></head><script>{"name":"Chill","trackList":[{"title":"Rain","subtitle":"Lo-Fi"},{"title":"Waves","subtitle":"Sea"}]}</script>"#,
        )
        .unwrap();
        assert_eq!(spotify.tracks.len(), 2);
        assert_eq!(spotify.tracks[1].title, "Waves");
        assert_eq!(spotify.tracks[1].artist, "Sea");

        let apple = parse_extracted(
            PlaylistService::AppleMusic,
            r#"<title>热歌</title>{"name":"晴天","artistName":"周杰伦"}{"name":"稻香","artistName":"周杰伦"}"#,
        )
        .unwrap();
        assert_eq!(apple.tracks.len(), 2);

        let kugou = parse_extracted(
            PlaylistService::Kugou,
            r#"<title>酷狗歌单</title>[{"SongName":"晴天","SingerName":"周杰伦"}]"#,
        )
        .unwrap();
        assert_eq!(kugou.tracks[0].artist, "周杰伦");

        assert!(parse_extracted(PlaylistService::Unknown, "<title>x</title>no tracks").is_none());
    }

    #[test]
    fn share_text_and_short_links_resolve() {
        // Real shares are prose + link, not a bare URL.
        let share = "分享歌单【夜晚】https://music.163.com/playlist/12345/67890 (@网易云音乐)";
        let link = parse_playlist_link(share).unwrap();
        assert_eq!(link.service, PlaylistService::NetEase);
        assert_eq!(link.id, "12345");
        let short = parse_playlist_link("https://163cn.tv/abcDEF （分享自网易云）").unwrap();
        assert!(short.resolve_first);
        assert_eq!(short.service, PlaylistService::NetEase);
        let qq_short =
            parse_playlist_link("歌单 https://c6.y.qq.com/base/fcgi-bin/u?__=xyz").unwrap();
        assert!(qq_short.resolve_first);
        let qq = parse_playlist_link("https://y.qq.com/n/ryqq/playlist/67890").unwrap();
        assert!(qq.fetch_url.contains("qzone-music/fcg-bin"));
        assert!(qq.fetch_url.contains("g_tk=5381"));
        let kuwo = parse_playlist_link("https://www.kuwo.cn/playlist_detail/2639977853").unwrap();
        assert!(kuwo.fetch_url.contains("nplserver.kuwo.cn"));
        assert_eq!(
            extract_url_from_text("看这个 https://example.com/a?b=1。"),
            Some("https://example.com/a?b=1".to_owned())
        );
    }

    #[test]
    fn builtin_playlist_cannot_be_deleted() {
        let mut library = Library::default();
        let builtin_id = library.playlists[0].id;
        assert!(library.playlists[0].builtin);
        assert!(!library.delete_playlist(builtin_id));
        assert_eq!(library.playlists.len(), 1);
        let mine = library.new_playlist("我的", 1);
        assert_eq!(library.user_playlists().len(), 1);
        assert!(library.delete_playlist(mine));
        assert!(library.user_playlists().is_empty());
        // A pre-flag library gets the flag stamped on load.
        let mut old = Library::default();
        old.playlists[0].builtin = false;
        old.ensure_builtin_playlist();
        assert!(old.playlists[0].builtin);
    }

    #[test]
    fn extracted_tracks_carry_album_and_cover() {
        let netease = parse_extracted(
            PlaylistService::NetEase,
            r#"{"result":{"name":"x","coverImgUrl":"https://p/cover.jpg","tracks":[{"name":"晴天","artists":[{"name":"周杰伦"}],"album":{"name":"叶惠美","picUrl":"https://p/a.jpg"}}]}}"#,
        )
        .unwrap();
        assert_eq!(netease.cover_url, "https://p/cover.jpg");
        assert_eq!(netease.tracks[0].album, "叶惠美");
        assert_eq!(netease.tracks[0].cover_url, "https://p/a.jpg");
        let qq = parse_extracted(
            PlaylistService::QqMusic,
            r#"{"cdlist":[{"dissname":"x","logo":"https://p/logo.jpg","songlist":[{"songname":"夜曲","singer":[{"name":"周杰伦"}],"albumname":"十一月的萧邦","albummid":"abc123"}]}]}"#,
        )
        .unwrap();
        assert_eq!(qq.tracks[0].album, "十一月的萧邦");
        assert!(qq.tracks[0].cover_url.contains("M000abc123.jpg"));
        let kuwo = parse_extracted(
            PlaylistService::Kuwo,
            r#"{"title":"x","musiclist":[{"name":"不羁的风","artist":"张国荣","album":"哥哥的歌","albumpic":"https://p/k.jpg"}]}"#,
        )
        .unwrap();
        assert_eq!(kuwo.tracks[0].album, "哥哥的歌");
        assert_eq!(kuwo.tracks[0].cover_url, "https://p/k.jpg");
    }

    #[test]
    fn playlist_link_hosts_and_schemeless_share_text() {
        let link = parse_playlist_link("分享歌单 163cn.tv/abc123 快来听").unwrap();
        assert!(link.resolve_first);
        let link = parse_playlist_link("music.163.com/#/playlist?id=42").unwrap();
        assert_eq!(link.service, PlaylistService::NetEase);
        assert_eq!(link.id, "42");
        // Look-alike hosts must not classify as the real service.
        let link =
            parse_playlist_link("https://music.163.com.evil.example/playlist?id=42").unwrap();
        assert_ne!(link.service, PlaylistService::NetEase);
        let link =
            parse_playlist_link("https://evil.example/music.163.com/playlist?id=42").unwrap();
        assert_ne!(link.service, PlaylistService::NetEase);
        // Query spoofing: playlist/123 inside a query value is
        // not the path id.
        let link =
            parse_playlist_link("https://open.spotify.com/playlist/realid?next=playlist/fake")
                .unwrap();
        assert_eq!(link.id, "realid");
    }

    #[test]
    fn redirect_resolution_forms() {
        assert_eq!(
            resolve_redirect_url("https://163cn.tv/a", "https://music.163.com/playlist?id=1"),
            "https://music.163.com/playlist?id=1"
        );
        assert_eq!(
            resolve_redirect_url("https://163cn.tv/a", "//music.163.com/playlist?id=1"),
            "https://music.163.com/playlist?id=1"
        );
        assert_eq!(
            resolve_redirect_url("https://a.example/x/y", "/z"),
            "https://a.example/z"
        );
        assert_eq!(
            resolve_redirect_url("https://a.example/x/y", "../z"),
            "https://a.example/z"
        );
        assert_eq!(
            resolve_redirect_url("https://a.example/x/y", "?id=9"),
            "https://a.example/x/y?id=9"
        );
    }

    #[test]
    fn builtin_playlist_exactly_one_and_undeletable() {
        // Legacy library: only user playlists, no builtin flag.
        // Seeding must not stamp the user's first playlist.
        let mut library = Library {
            schema: 1,
            playlists: Vec::new(),
            mode: PlayMode::RepeatAll,
            volume: 0.8,
            sleep_minutes: 0,
            next_id: 1,
        };
        let mine = library.new_playlist("我的", 0);
        library.ensure_builtin_playlist();
        assert_eq!(library.playlists.iter().filter(|p| p.builtin).count(), 1);
        assert!(!library.playlist(mine).unwrap().builtin);
        assert!(library.delete_playlist(mine));
        let builtin_id = library.playlists.iter().find(|p| p.builtin).unwrap().id;
        assert!(!library.delete_playlist(builtin_id));
        // Corrupt double flag: normalized back to one.
        let other = library.new_playlist("另一个", 0);
        for playlist in &mut library.playlists {
            playlist.builtin = true;
        }
        library.ensure_builtin_playlist();
        assert_eq!(library.playlists.iter().filter(|p| p.builtin).count(), 1);
        assert!(library.delete_playlist(other) || library.playlist(other).unwrap().builtin);
    }
}
