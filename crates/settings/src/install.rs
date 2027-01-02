//! Windows system integration （系统集成）: per-user install
//! registration — `.md` / `.van` file association, Explorer
//! "用 EIRVAN 打开" context menu, auto-start on login, desktop /
//! Start-menu shortcuts and the Add/Remove Programs uninstall
//! entry.
//!
//! Everything is per-user (`HKCU`, `%LOCALAPPDATA%\Programs\EIRVAN`)
//! so installing never needs administrator rights. The registry
//! writes are modelled as a pure plan ([`RegOp`] lists) built by
//! the `*_plan` functions, which keeps the exact keys/values
//! unit-testable on any platform; [`apply_plan`] is the only part
//! that touches the machine, through `reg.exe` with no console
//! window (the same approach `device.rs` uses for reads, and no
//! `unsafe` / Win32 FFI anywhere). Shortcuts go through a
//! generated PowerShell script using `WScript.Shell`, because
//! creating a `.lnk` otherwise needs COM.
//!
//! The installer scripts in `installer/` stay thin on purpose:
//! they copy the exe into place and then run
//! `eirvan.exe --register-integration`, so the registry layout has
//! exactly one source of truth — this module. The Inno Setup
//! config in `installer/eirvan.iss` mirrors the same keys for a
//! future packaged setup; keep the two in sync when changing
//! ProgIds or key names.

use std::path::{Path, PathBuf};

/// Display name used in Explorer, shortcuts and uninstall list.
pub const APP_NAME: &str = "EIRVAN";
/// ProgId for `.md` files.
pub const PROG_ID_MD: &str = "EIRVAN.Markdown";
/// ProgId for `.van` files.
pub const PROG_ID_VAN: &str = "EIRVAN.Van";
/// Context-menu verb key name (under `*\shell`, `Directory\shell`
/// and `Directory\Background\shell`).
pub const CONTEXT_VERB: &str = "EIRVAN.Open";
/// Value name under the `Run` key for auto-start.
pub const RUN_VALUE: &str = "EIRVAN";

const CLASSES: &str = r"HKCU\Software\Classes";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\EIRVAN";
const CAPABILITIES_KEY: &str = r"HKCU\Software\EIRVAN\Capabilities";
const REGISTERED_APPS_KEY: &str = r"HKCU\Software\RegisteredApplications";

/// One registry operation. `name: None` is the key's default
/// value (`/ve` in `reg.exe` terms).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegOp {
    SetString {
        key: String,
        name: Option<String>,
        value: String,
    },
    SetDword {
        key: String,
        name: String,
        value: u32,
    },
    DeleteKey {
        key: String,
    },
    DeleteValue {
        key: String,
        name: String,
    },
    /// Delete a value only when it still holds `expected`, so
    /// turning our association off never removes another app's
    /// default that replaced ours in the meantime.
    DeleteValueIfEquals {
        key: String,
        name: Option<String>,
        expected: String,
    },
}

fn set(key: impl Into<String>, name: Option<&str>, value: impl Into<String>) -> RegOp {
    RegOp::SetString {
        key: key.into(),
        name: name.map(str::to_owned),
        value: value.into(),
    }
}

/// `"C:\path\eirvan.exe" "%1"` — the shell open command. The exe
/// path is quoted so install folders with spaces still work.
pub fn open_command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// `"C:\path\eirvan.exe" "%V"` for the folder-background verb,
/// where Explorer passes the folder itself as `%V`.
pub fn open_folder_command(exe: &Path) -> String {
    format!("\"{}\" \"%V\"", exe.display())
}

/// `"C:\path\eirvan.exe",0` — icon reference (first icon in exe).
pub fn icon_ref(exe: &Path) -> String {
    format!("\"{}\",0", exe.display())
}

/// The `Run` value: plain launch, with a flag so a future
/// start-minimized behaviour has something to key on and the
/// argument is never mistaken for a file to open.
pub fn auto_start_command(exe: &Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

fn prog_id_ops(exe: &Path, prog_id: &str, description: &str) -> Vec<RegOp> {
    let base = format!(r"{CLASSES}\{prog_id}");
    vec![
        set(&base, None, description),
        set(format!(r"{base}\DefaultIcon"), None, icon_ref(exe)),
        set(
            format!(r"{base}\shell\open"),
            Some("FriendlyAppName"),
            APP_NAME,
        ),
        set(
            format!(r"{base}\shell\open\command"),
            None,
            open_command(exe),
        ),
    ]
}

/// File-association plan. Enabling registers both ProgIds, lists
/// them under each extension's `OpenWithProgids` (so EIRVAN shows
/// in "打开方式"), points the extension default at our ProgId
/// (effective when the user has no `UserChoice` yet — Windows
/// deliberately prevents apps from overriding an existing user
/// choice), and registers Capabilities so EIRVAN appears in
/// Windows 设置 → 默认应用 for the user to pick. Disabling
/// removes exactly those, guarding the extension defaults.
pub fn association_plan(exe: &Path, enabled: bool) -> Vec<RegOp> {
    if !enabled {
        let mut ops = Vec::new();
        for (ext, prog_id) in [(".md", PROG_ID_MD), (".van", PROG_ID_VAN)] {
            ops.push(RegOp::DeleteValueIfEquals {
                key: format!(r"{CLASSES}\{ext}"),
                name: None,
                expected: prog_id.to_owned(),
            });
            ops.push(RegOp::DeleteValue {
                key: format!(r"{CLASSES}\{ext}\OpenWithProgids"),
                name: prog_id.to_owned(),
            });
            ops.push(RegOp::DeleteKey {
                key: format!(r"{CLASSES}\{prog_id}"),
            });
        }
        ops.push(RegOp::DeleteValue {
            key: REGISTERED_APPS_KEY.to_owned(),
            name: APP_NAME.to_owned(),
        });
        ops.push(RegOp::DeleteKey {
            key: CAPABILITIES_KEY.to_owned(),
        });
        return ops;
    }
    let mut ops = Vec::new();
    ops.extend(prog_id_ops(exe, PROG_ID_MD, "EIRVAN Markdown 文档"));
    ops.extend(prog_id_ops(exe, PROG_ID_VAN, "EIRVAN 文档包"));
    for (ext, prog_id) in [(".md", PROG_ID_MD), (".van", PROG_ID_VAN)] {
        ops.push(set(format!(r"{CLASSES}\{ext}"), None, prog_id));
        ops.push(set(
            format!(r"{CLASSES}\{ext}\OpenWithProgids"),
            Some(prog_id),
            "",
        ));
        ops.push(set(
            format!(r"{CAPABILITIES_KEY}\FileAssociations"),
            Some(ext),
            prog_id,
        ));
    }
    ops.push(set(CAPABILITIES_KEY, Some("ApplicationName"), APP_NAME));
    ops.push(set(
        CAPABILITIES_KEY,
        Some("ApplicationDescription"),
        "EIRVAN Markdown 编辑器",
    ));
    ops.push(set(
        REGISTERED_APPS_KEY,
        Some(APP_NAME),
        r"Software\EIRVAN\Capabilities",
    ));
    ops
}

/// Explorer context-menu plan: "用 EIRVAN 打开" on every file,
/// on folders, and on folder background. Opening a folder passes
/// the folder path, which the editor treats as a vault to open.
pub fn context_menu_plan(exe: &Path, enabled: bool) -> Vec<RegOp> {
    let verbs = [
        (
            format!(r"{CLASSES}\*\shell\{CONTEXT_VERB}"),
            open_command(exe),
        ),
        (
            format!(r"{CLASSES}\Directory\shell\{CONTEXT_VERB}"),
            open_command(exe),
        ),
        (
            format!(r"{CLASSES}\Directory\Background\shell\{CONTEXT_VERB}"),
            open_folder_command(exe),
        ),
    ];
    if !enabled {
        return verbs
            .into_iter()
            .map(|(key, _)| RegOp::DeleteKey { key })
            .collect();
    }
    let mut ops = Vec::new();
    for (key, command) in verbs {
        ops.push(set(&key, None, "用 EIRVAN 打开"));
        ops.push(set(&key, Some("Icon"), icon_ref(exe)));
        ops.push(set(format!(r"{key}\command"), None, command));
    }
    ops
}

/// Auto-start （开机启动） plan: the per-user `Run` key.
pub fn auto_start_plan(exe: &Path, enabled: bool) -> Vec<RegOp> {
    if enabled {
        vec![set(RUN_KEY, Some(RUN_VALUE), auto_start_command(exe))]
    } else {
        vec![RegOp::DeleteValueIfEquals {
            key: RUN_KEY.to_owned(),
            name: Some(RUN_VALUE.to_owned()),
            expected: auto_start_command(exe),
        }]
    }
}

/// Add/Remove Programs entry. `UninstallString` re-invokes the
/// installed exe with `--uninstall`, which unregisters everything
/// and schedules its own install folder for deletion.
pub fn uninstall_entry_plan(
    exe: &Path,
    version: &str,
    estimated_size_kb: Option<u32>,
    enabled: bool,
) -> Vec<RegOp> {
    if !enabled {
        return vec![RegOp::DeleteKey {
            key: UNINSTALL_KEY.to_owned(),
        }];
    }
    let install_dir = exe
        .parent()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    let mut ops = vec![
        set(UNINSTALL_KEY, Some("DisplayName"), APP_NAME),
        set(UNINSTALL_KEY, Some("DisplayVersion"), version),
        set(UNINSTALL_KEY, Some("Publisher"), APP_NAME),
        set(UNINSTALL_KEY, Some("DisplayIcon"), icon_ref(exe)),
        set(UNINSTALL_KEY, Some("InstallLocation"), install_dir),
        set(
            UNINSTALL_KEY,
            Some("UninstallString"),
            format!("\"{}\" --uninstall", exe.display()),
        ),
        set(
            UNINSTALL_KEY,
            Some("QuietUninstallString"),
            format!("\"{}\" --uninstall --quiet", exe.display()),
        ),
        RegOp::SetDword {
            key: UNINSTALL_KEY.to_owned(),
            name: "NoModify".to_owned(),
            value: 1,
        },
        RegOp::SetDword {
            key: UNINSTALL_KEY.to_owned(),
            name: "NoRepair".to_owned(),
            value: 1,
        },
    ];
    if let Some(size_kb) = estimated_size_kb {
        ops.push(RegOp::SetDword {
            key: UNINSTALL_KEY.to_owned(),
            name: "EstimatedSize".to_owned(),
            value: size_kb,
        });
    }
    ops
}

/// What a full install registration turns on. Shortcuts are
/// handled separately (they are files, not registry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntegrationOptions {
    pub file_association: bool,
    pub context_menu: bool,
    pub auto_start: bool,
    pub shortcuts: bool,
}

impl Default for IntegrationOptions {
    /// Installer defaults: association + context menu + shortcuts
    /// on, auto-start off (the user opts in from settings).
    fn default() -> Self {
        Self {
            file_association: true,
            context_menu: true,
            auto_start: false,
            shortcuts: true,
        }
    }
}

/// Full registration plan for `--register-integration`: the
/// chosen integrations plus the uninstall entry.
pub fn register_plan(
    exe: &Path,
    version: &str,
    estimated_size_kb: Option<u32>,
    options: IntegrationOptions,
) -> Vec<RegOp> {
    let mut ops = Vec::new();
    ops.extend(association_plan(exe, options.file_association));
    ops.extend(context_menu_plan(exe, options.context_menu));
    ops.extend(auto_start_plan(exe, options.auto_start));
    ops.extend(uninstall_entry_plan(exe, version, estimated_size_kb, true));
    ops
}

/// Full removal plan for `--uninstall` / `--unregister-integration`:
/// every key we may have written, auto-start included.
pub fn unregister_plan(exe: &Path) -> Vec<RegOp> {
    let mut ops = Vec::new();
    ops.extend(association_plan(exe, false));
    ops.extend(context_menu_plan(exe, false));
    // Auto-start removal must also catch a Run value pointing at
    // an older install path, so delete unconditionally here
    // (the value name is ours); the settings toggle uses the
    // guarded variant instead.
    ops.push(RegOp::DeleteValue {
        key: RUN_KEY.to_owned(),
        name: RUN_VALUE.to_owned(),
    });
    ops.extend(uninstall_entry_plan(exe, "", None, false));
    ops
}

/// `%LOCALAPPDATA%\Programs\EIRVAN` given the LocalAppData root.
pub fn install_dir_from(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Programs").join(APP_NAME)
}

/// Install folder for this machine, when `LOCALAPPDATA` is set.
pub fn install_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|root| install_dir_from(Path::new(&root)))
}

/// True when `dir` is exactly the per-user install folder under
/// `local_app_data`. The self-uninstall path only ever deletes a
/// folder passing this check, so running `--uninstall` from a
/// Downloads copy unregisters but never deletes that folder.
pub fn is_install_dir(dir: &Path, local_app_data: &Path) -> bool {
    dir == install_dir_from(local_app_data)
}

/// Where a shortcut lives. Resolved through
/// `[Environment]::GetFolderPath` in the generated script so a
/// OneDrive-redirected Desktop still gets the shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutFolder {
    Desktop,
    /// Start-menu Programs folder; shortcuts go in an `EIRVAN`
    /// subfolder there.
    StartMenu,
}

/// One `.lnk` to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub folder: ShortcutFolder,
    pub file_name: &'static str,
    pub target: PathBuf,
    pub arguments: &'static str,
    pub description: &'static str,
}

/// Desktop + Start-menu shortcuts (app and uninstaller).
pub fn shortcuts(exe: &Path) -> Vec<Shortcut> {
    vec![
        Shortcut {
            folder: ShortcutFolder::Desktop,
            file_name: "EIRVAN.lnk",
            target: exe.to_owned(),
            arguments: "",
            description: "EIRVAN Markdown 编辑器",
        },
        Shortcut {
            folder: ShortcutFolder::StartMenu,
            file_name: "EIRVAN.lnk",
            target: exe.to_owned(),
            arguments: "",
            description: "EIRVAN Markdown 编辑器",
        },
        Shortcut {
            folder: ShortcutFolder::StartMenu,
            file_name: "卸载 EIRVAN.lnk",
            target: exe.to_owned(),
            arguments: "--uninstall",
            description: "卸载 EIRVAN",
        },
    ]
}

/// PowerShell single-quoted literal (quotes doubled).
fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// PowerShell script creating (`create = true`) or removing the
/// shortcuts. Pure string building so the escaping is testable.
pub fn shortcut_script(exe: &Path, create: bool) -> String {
    let mut script = String::from("$ErrorActionPreference = 'Stop'\n");
    if create {
        script.push_str("$shell = New-Object -ComObject WScript.Shell\n");
    }
    for shortcut in shortcuts(exe) {
        let folder_expr = match shortcut.folder {
            ShortcutFolder::Desktop => "[Environment]::GetFolderPath('Desktop')".to_owned(),
            ShortcutFolder::StartMenu => format!(
                "Join-Path ([Environment]::GetFolderPath('Programs')) {}",
                ps_quote(APP_NAME)
            ),
        };
        if create {
            script.push_str(&format!(
                "$dir = {folder_expr}\n\
                 New-Item -ItemType Directory -Force -Path $dir | Out-Null\n\
                 $link = $shell.CreateShortcut((Join-Path $dir {name}))\n\
                 $link.TargetPath = {target}\n\
                 $link.Arguments = {arguments}\n\
                 $link.WorkingDirectory = {workdir}\n\
                 $link.IconLocation = {icon}\n\
                 $link.Description = {description}\n\
                 $link.Save()\n",
                name = ps_quote(shortcut.file_name),
                target = ps_quote(&shortcut.target.display().to_string()),
                arguments = ps_quote(shortcut.arguments),
                workdir = ps_quote(
                    &shortcut
                        .target
                        .parent()
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_default()
                ),
                icon = ps_quote(&icon_ref(&shortcut.target).replace('"', "")),
                description = ps_quote(shortcut.description),
            ));
        } else {
            script.push_str(&format!(
                "Remove-Item -LiteralPath (Join-Path ({folder_expr}) {name}) -Force -ErrorAction SilentlyContinue\n",
                name = ps_quote(shortcut.file_name),
            ));
        }
    }
    if !create {
        // Drop the Start-menu subfolder once it is empty.
        script.push_str(&format!(
            "Remove-Item -LiteralPath (Join-Path ([Environment]::GetFolderPath('Programs')) {}) -Force -ErrorAction SilentlyContinue\n",
            ps_quote(APP_NAME)
        ));
    }
    script
}

/// PowerShell script that waits, then deletes the install folder.
/// Used by `--uninstall`: the running exe cannot delete itself,
/// so a detached script removes the folder after it exits.
/// Callers must gate this on [`is_install_dir`].
pub fn delayed_delete_script(dir: &Path) -> String {
    format!(
        "Start-Sleep -Seconds 2\nRemove-Item -LiteralPath {} -Recurse -Force -ErrorAction SilentlyContinue\n",
        ps_quote(&dir.display().to_string())
    )
}

/// Current integration state, read back from the registry /
/// shortcut files so settings toggles show the truth even when
/// the installer script (not the settings page) set things up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntegrationState {
    pub file_association: bool,
    pub context_menu: bool,
    pub auto_start: bool,
    pub shortcuts: bool,
}

#[derive(Debug)]
pub enum InstallError {
    /// Integration only exists on Windows.
    Unsupported,
    /// A `reg.exe` / PowerShell step failed; carries its output.
    Failed(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => write!(f, "系统集成只支持 Windows"),
            Self::Failed(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for InstallError {}

/// Parses one value out of `reg query` output
/// (`    Name    REG_SZ    the value`); `(Default)` matches the
/// default value row.
#[cfg(any(windows, test))]
fn parse_reg_value(output: &str, name: Option<&str>) -> Option<String> {
    let want = name.unwrap_or("(Default)");
    let line = output
        .lines()
        .find(|line| line.trim_start().starts_with(want))?;
    let after_type = line.split("REG_SZ").nth(1)?;
    Some(after_type.trim().to_owned())
}

#[cfg(windows)]
fn reg_command(args: &[&str]) -> Result<std::process::Output, InstallError> {
    use std::os::windows::process::CommandExt as _;
    let mut command = std::process::Command::new("reg");
    command.args(args);
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
        .output()
        .map_err(|error| InstallError::Failed(error.to_string()))
}

/// Reads one registry string value; `None` when absent.
#[cfg(windows)]
fn query_value(key: &str, name: Option<&str>) -> Option<String> {
    let mut args = vec!["query", key];
    match name {
        Some(name) => args.extend(["/v", name]),
        None => args.push("/ve"),
    }
    let output = reg_command(&args).ok()?;
    if !output.status.success() {
        return None;
    }
    parse_reg_value(&String::from_utf8_lossy(&output.stdout), name)
}

/// Applies a registry plan. Deletes of missing keys/values are
/// fine (idempotent uninstall); a failed set aborts with the
/// `reg.exe` output so the user sees why.
#[cfg(windows)]
pub fn apply_plan(ops: &[RegOp]) -> Result<(), InstallError> {
    for op in ops {
        match op {
            RegOp::SetString { key, name, value } => {
                let mut args = vec!["add", key.as_str()];
                match name {
                    Some(name) => args.extend(["/v", name.as_str()]),
                    None => args.push("/ve"),
                }
                args.extend(["/t", "REG_SZ", "/d", value.as_str(), "/f"]);
                let output = reg_command(&args)?;
                if !output.status.success() {
                    return Err(InstallError::Failed(format!(
                        "写入注册表失败 {key}：{}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )));
                }
            }
            RegOp::SetDword { key, name, value } => {
                let value = value.to_string();
                let output = reg_command(&[
                    "add",
                    key,
                    "/v",
                    name,
                    "/t",
                    "REG_DWORD",
                    "/d",
                    &value,
                    "/f",
                ])?;
                if !output.status.success() {
                    return Err(InstallError::Failed(format!(
                        "写入注册表失败 {key}：{}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )));
                }
            }
            RegOp::DeleteKey { key } => {
                reg_command(&["delete", key, "/f"]).ok();
            }
            RegOp::DeleteValue { key, name } => {
                reg_command(&["delete", key, "/v", name, "/f"]).ok();
            }
            RegOp::DeleteValueIfEquals {
                key,
                name,
                expected,
            } => {
                if query_value(key, name.as_deref()).as_deref() == Some(expected.as_str()) {
                    match name {
                        Some(name) => {
                            reg_command(&["delete", key, "/v", name, "/f"]).ok();
                        }
                        None => {
                            reg_command(&["delete", key, "/ve", "/f"]).ok();
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn apply_plan(_ops: &[RegOp]) -> Result<(), InstallError> {
    Err(InstallError::Unsupported)
}

/// Creates or removes the desktop / Start-menu shortcuts.
#[cfg(windows)]
pub fn apply_shortcuts(exe: &Path, create: bool) -> Result<(), InstallError> {
    use std::os::windows::process::CommandExt as _;
    let mut command = std::process::Command::new("powershell");
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &shortcut_script(exe, create),
    ]);
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = command
        .output()
        .map_err(|error| InstallError::Failed(error.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(InstallError::Failed(format!(
            "快捷方式{}失败：{}",
            if create { "创建" } else { "删除" },
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

#[cfg(not(windows))]
pub fn apply_shortcuts(_exe: &Path, _create: bool) -> Result<(), InstallError> {
    Err(InstallError::Unsupported)
}

/// Reads the current state back. Association counts as on when
/// both ProgIds point at this exe; the shortcut check looks at
/// the Start-menu link (the desktop may be OneDrive-redirected,
/// the Start menu path is stable under `%APPDATA%`).
#[cfg(windows)]
pub fn query_state(exe: &Path) -> IntegrationState {
    let command = open_command(exe);
    let association = [PROG_ID_MD, PROG_ID_VAN].iter().all(|prog_id| {
        query_value(&format!(r"{CLASSES}\{prog_id}\shell\open\command"), None).as_deref()
            == Some(command.as_str())
    });
    let context = query_value(&format!(r"{CLASSES}\*\shell\{CONTEXT_VERB}\command"), None)
        .as_deref()
        == Some(command.as_str());
    let auto_start =
        query_value(RUN_KEY, Some(RUN_VALUE)).as_deref() == Some(auto_start_command(exe).as_str());
    let shortcuts = std::env::var_os("APPDATA")
        .map(|appdata| {
            PathBuf::from(appdata)
                .join(r"Microsoft\Windows\Start Menu\Programs")
                .join(APP_NAME)
                .join("EIRVAN.lnk")
                .is_file()
        })
        .unwrap_or(false);
    IntegrationState {
        file_association: association,
        context_menu: context,
        auto_start,
        shortcuts,
    }
}

#[cfg(not(windows))]
pub fn query_state(_exe: &Path) -> IntegrationState {
    IntegrationState::default()
}

/// Spawns the detached delayed-delete script for self-uninstall.
/// Only call after [`is_install_dir`] passes.
#[cfg(windows)]
pub fn spawn_delayed_delete(dir: &Path) {
    use std::os::windows::process::CommandExt as _;
    let mut command = std::process::Command::new("powershell");
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &delayed_delete_script(dir),
    ]);
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command.spawn().ok();
}

#[cfg(not(windows))]
pub fn spawn_delayed_delete(_dir: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe() -> PathBuf {
        PathBuf::from(r"C:\Users\me\AppData\Local\Programs\EIRVAN\eirvan.exe")
    }

    fn sets(ops: &[RegOp]) -> Vec<(&str, Option<&str>, &str)> {
        ops.iter()
            .filter_map(|op| match op {
                RegOp::SetString { key, name, value } => {
                    Some((key.as_str(), name.as_deref(), value.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn association_registers_prog_ids_open_with_and_capabilities() {
        let ops = association_plan(&exe(), true);
        let sets = sets(&ops);
        let command = open_command(&exe());
        for (ext, prog_id) in [(".md", PROG_ID_MD), (".van", PROG_ID_VAN)] {
            assert!(sets.contains(&(
                format!(r"{CLASSES}\{prog_id}\shell\open\command").as_str(),
                None,
                command.as_str()
            )));
            assert!(sets.contains(&(format!(r"{CLASSES}\{ext}").as_str(), None, prog_id)));
            assert!(sets.iter().any(|(key, name, _)| {
                *key == format!(r"{CLASSES}\{ext}\OpenWithProgids") && *name == Some(prog_id)
            }));
            assert!(sets.contains(&(
                format!(r"{CAPABILITIES_KEY}\FileAssociations").as_str(),
                Some(ext),
                prog_id
            )));
        }
        assert!(sets.contains(&(
            REGISTERED_APPS_KEY,
            Some(APP_NAME),
            r"Software\EIRVAN\Capabilities"
        )));
        // Everything stays per-user: no HKLM anywhere.
        assert!(ops.iter().all(|op| match op {
            RegOp::SetString { key, .. } | RegOp::SetDword { key, .. } => {
                key.starts_with("HKCU\\")
            }
            _ => true,
        }));
    }

    #[test]
    fn association_off_guards_extension_defaults() {
        let ops = association_plan(&exe(), false);
        assert!(ops.contains(&RegOp::DeleteValueIfEquals {
            key: format!(r"{CLASSES}\.md"),
            name: None,
            expected: PROG_ID_MD.to_owned(),
        }));
        assert!(ops.contains(&RegOp::DeleteKey {
            key: format!(r"{CLASSES}\{PROG_ID_VAN}"),
        }));
        assert!(
            !ops.iter()
                .any(|op| matches!(op, RegOp::SetString { .. } | RegOp::SetDword { .. })),
            "disabling must not write values"
        );
    }

    #[test]
    fn context_menu_covers_files_folders_and_background() {
        let ops = context_menu_plan(&exe(), true);
        let sets = sets(&ops);
        for (verb, command) in [
            (r"*\shell", open_command(&exe())),
            (r"Directory\shell", open_command(&exe())),
            (r"Directory\Background\shell", open_folder_command(&exe())),
        ] {
            let key = format!(r"{CLASSES}\{verb}\{CONTEXT_VERB}");
            assert!(sets.contains(&(key.as_str(), None, "用 EIRVAN 打开")));
            assert!(sets.contains(&(format!(r"{key}\command").as_str(), None, command.as_str())));
        }
        let off = context_menu_plan(&exe(), false);
        assert_eq!(off.len(), 3);
        assert!(off.iter().all(|op| matches!(op, RegOp::DeleteKey { .. })));
    }

    #[test]
    fn auto_start_uses_run_key_and_guarded_removal() {
        let on = auto_start_plan(&exe(), true);
        assert_eq!(
            sets(&on),
            vec![(
                RUN_KEY,
                Some(RUN_VALUE),
                auto_start_command(&exe()).as_str()
            )]
        );
        assert!(auto_start_command(&exe()).ends_with("--autostart"));
        let off = auto_start_plan(&exe(), false);
        assert!(matches!(
            off.as_slice(),
            [RegOp::DeleteValueIfEquals { .. }]
        ));
    }

    #[test]
    fn uninstall_entry_points_back_at_exe() {
        let ops = uninstall_entry_plan(&exe(), "0.1.0", Some(12_345), true);
        let sets = sets(&ops);
        assert!(sets.contains(&(UNINSTALL_KEY, Some("DisplayName"), APP_NAME)));
        assert!(sets.contains(&(UNINSTALL_KEY, Some("DisplayVersion"), "0.1.0")));
        assert!(sets.iter().any(|(_, name, value)| {
            *name == Some("UninstallString") && value.ends_with("--uninstall")
        }));
        assert!(sets.iter().any(|(_, name, value)| {
            *name == Some("QuietUninstallString") && value.ends_with("--uninstall --quiet")
        }));
        assert!(ops.contains(&RegOp::SetDword {
            key: UNINSTALL_KEY.to_owned(),
            name: "EstimatedSize".to_owned(),
            value: 12_345,
        }));
    }

    #[test]
    fn register_and_unregister_plans_are_mirror_images() {
        let register = register_plan(&exe(), "0.1.0", None, IntegrationOptions::default());
        // Default options leave auto-start off via a guarded delete.
        assert!(register.iter().any(|op| matches!(
            op,
            RegOp::DeleteValueIfEquals { key, .. } if key == RUN_KEY
        )));
        let unregister = unregister_plan(&exe());
        assert!(
            !unregister
                .iter()
                .any(|op| matches!(op, RegOp::SetString { .. } | RegOp::SetDword { .. })),
            "unregister only deletes"
        );
        for key in [
            format!(r"{CLASSES}\{PROG_ID_MD}"),
            format!(r"{CLASSES}\*\shell\{CONTEXT_VERB}"),
            UNINSTALL_KEY.to_owned(),
        ] {
            assert!(unregister.contains(&RegOp::DeleteKey { key }));
        }
    }

    #[test]
    fn install_dir_check_is_exact() {
        let local = Path::new(r"C:\Users\me\AppData\Local");
        assert!(is_install_dir(&install_dir_from(local), local));
        assert!(!is_install_dir(Path::new(r"C:\Users\me\Downloads"), local));
        assert!(!is_install_dir(&install_dir_from(local).join("sub"), local));
    }

    #[test]
    fn shortcut_script_escapes_quotes_and_covers_both_folders() {
        let odd = PathBuf::from(r"C:\Users\o'brien\Programs\EIRVAN\eirvan.exe");
        let create = shortcut_script(&odd, true);
        assert!(create.contains("o''brien"), "{create}");
        assert!(create.contains("GetFolderPath('Desktop')"));
        assert!(create.contains("GetFolderPath('Programs')"));
        assert!(create.contains("卸载 EIRVAN.lnk"));
        assert!(create.contains("'--uninstall'"));
        let remove = shortcut_script(&odd, false);
        assert_eq!(remove.matches("Remove-Item").count(), 4);
        assert!(!remove.contains("CreateShortcut"));
    }

    #[test]
    fn delayed_delete_quotes_the_path() {
        let script = delayed_delete_script(Path::new(r"C:\a'b\EIRVAN"));
        assert!(script.contains(r"'C:\a''b\EIRVAN'"), "{script}");
        assert!(script.contains("Start-Sleep"));
    }

    #[test]
    fn reg_query_output_parses() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Classes\\.md\r\n    (Default)    REG_SZ    EIRVAN.Markdown\r\n";
        assert_eq!(
            parse_reg_value(output, None).as_deref(),
            Some("EIRVAN.Markdown")
        );
        let run = "    EIRVAN    REG_SZ    \"C:\\eirvan.exe\" --autostart\r\n";
        assert_eq!(
            parse_reg_value(run, Some("EIRVAN")).as_deref(),
            Some("\"C:\\eirvan.exe\" --autostart")
        );
        assert_eq!(parse_reg_value(run, Some("Other")), None);
    }
}
