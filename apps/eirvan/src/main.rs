//! EIRVAN entry point: window and application setup only.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dock_panels;
mod editor_view;

use eirvan_i18n::tf;
use std::path::PathBuf;

use eirvan_update::{Client, Product};
use eirvan_update_ui::handle_startup;
use gpui::AppContext as _;
use gpui_component::{Root, TitleBar};

use crate::editor_view::{EditorView, SharedState};

// The default icon bundle does not carry every icon the UI uses
// (ribbon/file-tree icons, the guide speaker); embed just those extra
// Lucide icons and compose them over the default bundle instead of
// embedding the whole catalog.
gpui_kit_assets::icon_assets!(
    ExtraIcons,
    [
        ArchiveRestore,
        Bookmark,
        BookOpen,
        ClipboardPaste,
        Clock,
        Combine,
        FilePlus,
        FolderInput,
        FolderPlus,
        FolderTree,
        FolderX,
        Highlighter,
        Grid2x2,
        GripVertical,
        LayoutGrid,
        LayoutList,
        Library,
        ListTree,
        MessageSquare,
        Paperclip,
        Pencil,
        Pin,
        Puzzle,
        Download,
        Save,
        SaveAll,
        Scissors,
        Trash,
        Volume2,
        VolumeX,
        Undo,
        Redo,
        X,
        ListChecks,
        PictureInPicture2,
        Bold,
        Italic,
        Underline,
        Strikethrough,
        Heading,
        Heading1,
        List,
        ListOrdered,
        Quote,
        Minus,
        TextAlignStart,
        TextAlignCenter,
        TextAlignEnd,
        Superscript,
        Subscript,
        Link,
        Image,
        Table,
        Code,
        Sigma,
        Workflow,
        SquareFunction,
        CloudSync,
        ScanText,
        Waypoints,
        Link2,
        ClipboardList,
        Speech,
        Timer,
        CalendarDays,
        Tags,
        LockKeyhole,
        Sparkles,
        LayoutTemplate,
        Columns2,
        Moon,
        Square,
        SquareCheck,
        RotateCcw,
        Languages,
        Package,
        Layers,
        Zap,
        ShieldCheck,
        SunMoon,
        Type,
        Printer,
        Keyboard,
        Camera,
        BellRing,
        ChartColumn,
        Stamp,
        FileLock,
        BookOpenText,
        // Ambient music page: covers, transport, playlists.
        Music,
        Play,
        Pause,
        SkipBack,
        SkipForward,
        Repeat,
        Repeat1,
        Shuffle,
        ListOrdered,
        AudioLines,
        CloudRain,
        CloudLightning,
        WavesHorizontal,
        Droplets,
        Bird,
        Bug,
        Flame,
        Wind,
        Leaf,
        Coffee,
        Building2,
        TrainFront,
        Plane,
        Cat,
        Bell,
        TreePine,
        Heart,
        Star,
        Sun,
        Snowflake,
        House,
        Import,
        FolderOpen,
        Image,
        // Score blocks: pill + secondary menu + player.
        Eye,
        EyeOff,
        Copy,
        Check
    ]
);

struct AppAssets;

impl gpui::AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Ok(Some(bytes)) = gpui::AssetSource::load(&ExtraIcons, path) {
            return Ok(Some(bytes));
        }
        gpui::AssetSource::load(&gpui_kit_assets::Assets, path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        let mut paths = gpui::AssetSource::list(&gpui_kit_assets::Assets, path)?;
        paths.extend(gpui::AssetSource::list(&ExtraIcons, path)?);
        Ok(paths)
    }
}

fn main() {
    // Crash hook first, before any window: panics are recorded to
    // <user data>/logs/ with version + device code. Sending is a
    // separate explicit action in settings; the hook never sends.
    eirvan_settings::crash::install_panic_hook(
        eirvan_settings::user_data_dir(),
        env!("CARGO_PKG_VERSION").to_owned(),
        eirvan_settings::device::device_code().to_owned(),
    );
    // Installer / uninstaller entry points (see
    // crates/settings/src/install.rs): register or remove the
    // Windows integration and exit without opening a window.
    // The double-click install package and the Add/Remove
    // Programs entry both come through here, so the registry
    // layout has one source of truth.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = handle_integration_args(&args) {
        std::process::exit(code);
    }
    // Set when a file is opened through Explorer. `--autostart`
    // (the Run-key launch) is not a file.
    let initial = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|path| path.as_os_str() != "--autostart");
    let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .unwrap_or_else(|_| semver::Version::new(0, 0, 0));
    let client = Client::new(Product::Editor, version);
    let Some(exe) = handle_startup(&client) else {
        return;
    };
    gpui_platform::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            editor_view::bind_keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let shared = SharedState::new(client.clone(), exe, cx);
            // User keybinding overrides ride over the defaults.
            shared.apply_keybindings(cx);
            cx.spawn(async move |cx| {
                // Start on the saved glass material so the first
                // frame already shows it; render re-checks the
                // remote switch and corrects if it is off.
                let mut options = TitleBar::window_options();
                options.icon = window_icon();
                options.window_background = match eirvan_settings::Settings::load_default()
                    .window_glass
                {
                    eirvan_settings::WindowGlass::Off => gpui::WindowBackgroundAppearance::Opaque,
                    eirvan_settings::WindowGlass::Mica => {
                        gpui::WindowBackgroundAppearance::MicaBackdrop
                    }
                    eirvan_settings::WindowGlass::MicaAlt => {
                        gpui::WindowBackgroundAppearance::MicaAltBackdrop
                    }
                    eirvan_settings::WindowGlass::Acrylic => {
                        gpui::WindowBackgroundAppearance::Blurred
                    }
                };
                let opened = cx
                    .open_window(options, move |window, cx| {
                        let view = cx.new(|cx| EditorView::new(initial, shared, None, window, cx));
                        cx.new(|cx| Root::new(view, window, cx))
                    })
                    .await;
                match opened {
                    Ok(_) => client.startup_succeeded(),
                    Err(error) => {
                        eprintln!(
                            "{}",
                            tf("无法创建窗口：{error}", &[("error", (error).to_string())])
                        );
                        cx.update(|cx| cx.quit());
                    }
                }
            })
            .detach();
        });
}

/// The app icon for `WindowOptions` (used by X11; on Windows the
/// taskbar/Alt-Tab icon comes from the exe resource embedded by
/// build.rs at ID 1, which GPUI's Windows backend loads as the
/// window class icon). Decoded from the same artwork in assets/icon/.
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    const PNG: &[u8] = include_bytes!("../../../assets/icon/eirvan-256.png");
    image::load_from_memory(PNG)
        .ok()
        .map(|img| std::sync::Arc::new(img.to_rgba8()))
}

/// Handles `--register-integration`, `--unregister-integration`
/// and `--uninstall`; returns the process exit code when one of
/// them was given, `None` for a normal launch.
///
/// Register options: `--autostart` also enables 开机启动，
/// `--no-association` / `--no-context-menu` / `--no-shortcuts`
/// skip those parts. Uninstall unregisters everything, removes
/// shortcuts, and — only when running from the per-user install
/// folder — schedules that folder for deletion after exit.
/// User data (`%APPDATA%\\EIRVAN`) is always kept.
fn handle_integration_args(args: &[String]) -> Option<i32> {
    use eirvan_settings::install::{self, IntegrationOptions};
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    if !has("--register-integration") && !has("--unregister-integration") && !has("--uninstall") {
        return None;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            eprintln!("{error}");
            return Some(1);
        }
    };
    let version = env!("CARGO_PKG_VERSION");
    let result = if has("--register-integration") {
        let options = IntegrationOptions {
            file_association: !has("--no-association"),
            context_menu: !has("--no-context-menu"),
            auto_start: has("--autostart"),
            shortcuts: !has("--no-shortcuts"),
        };
        let size_kb = std::fs::metadata(&exe)
            .map(|meta| (meta.len() / 1024) as u32)
            .ok();
        install::apply_plan(&install::register_plan(&exe, version, size_kb, options))
            .and_then(|()| {
                if options.shortcuts {
                    install::apply_shortcuts(&exe, true)
                } else {
                    Ok(())
                }
            })
            .map(|()| {
                remember_integration(options);
            })
    } else {
        // --unregister-integration and --uninstall share the
        // registry/shortcut removal; uninstall additionally
        // deletes the install folder when running from it.
        let removed = install::apply_plan(&install::unregister_plan(&exe))
            .and_then(|()| install::apply_shortcuts(&exe, false));
        if removed.is_ok() {
            remember_integration(IntegrationOptions {
                file_association: false,
                context_menu: false,
                auto_start: false,
                shortcuts: false,
            });
            if has("--uninstall")
                && let (Some(dir), Some(local)) = (
                    exe.parent(),
                    std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
                )
                && install::is_install_dir(dir, &local)
            {
                install::spawn_delayed_delete(dir);
            }
        }
        removed
    };
    match result {
        Ok(()) => Some(0),
        Err(error) => {
            eprintln!("{error}");
            Some(1)
        }
    }
}

/// Mirrors the integration choices into settings.json so the
/// settings「关于」toggles agree with what the installer did
/// (they also re-read the machine when settings open).
fn remember_integration(options: eirvan_settings::install::IntegrationOptions) {
    let mut settings = eirvan_settings::Settings::load_default();
    settings.integration_file_association = options.file_association;
    settings.integration_context_menu = options.context_menu;
    settings.integration_auto_start = options.auto_start;
    settings.integration_shortcuts = options.shortcuts;
    settings.save(&eirvan_settings::default_path()).ok();
}
