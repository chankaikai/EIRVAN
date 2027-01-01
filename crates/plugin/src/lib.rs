//! Declarative plugin interface boundary.
//!
//! Plugins are pure data (`plugin.json` manifests). This crate never
//! executes third-party code: a plugin can only *declare* commands,
//! panels and export formats that map onto a small set of built-in,
//! host-implemented actions, each gated by a per-plugin permission the
//! user grants item by item. Anything beyond that (a script runtime,
//! native code) needs a separate security design first — see
//! `docs/plugin-development.md`.

pub mod docs;
pub mod store;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Current manifest schema version.
pub const SCHEMA: u32 = 1;
/// Manifest file name inside a plugin directory / package.
pub const MANIFEST_NAME: &str = "plugin.json";
/// Hard caps so a hostile or broken package cannot stall loading.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
pub const MAX_PACKAGE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_PACKAGE_FILES: usize = 64;

/// What a plugin may ask for. Default is nothing: every permission is
/// granted by the user individually, and a contribution whose required
/// permission is not granted simply does not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Read the active document's text/title (statistics, export).
    ReadDocument,
    /// Change the active document (insert / replace text).
    ModifyDocument,
    /// Register commands in tool search and the ribbon.
    Commands,
    /// Register a workspace panel.
    Panels,
    /// Write an exported file to a path the user picks in a dialog.
    /// Never silent filesystem access: the host owns the dialog and
    /// the write.
    ExportFile,
}

impl Permission {
    pub fn id(self) -> &'static str {
        match self {
            Permission::ReadDocument => "read_document",
            Permission::ModifyDocument => "modify_document",
            Permission::Commands => "commands",
            Permission::Panels => "panels",
            Permission::ExportFile => "export_file",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Permission::ReadDocument => "读取当前文档",
            Permission::ModifyDocument => "修改当前文档",
            Permission::Commands => "注册命令",
            Permission::Panels => "注册面板",
            Permission::ExportFile => "导出文件（经保存对话框）",
        }
    }

    pub const ALL: [Permission; 5] = [
        Permission::ReadDocument,
        Permission::ModifyDocument,
        Permission::Commands,
        Permission::Panels,
        Permission::ExportFile,
    ];
}

/// The closed set of host actions a declarative command may map to.
/// There is deliberately no "run this code" variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// Show character / word / line counts of the active document.
    WordCount,
    /// Append a fixed text template at the end of the document.
    /// `{{title}}` and `{{date}}` are substituted by the host.
    InsertTemplate { text: String },
    /// Replace every occurrence of `find` with `replace`.
    ReplaceAll { find: String, replace: String },
    /// Export the document through a template (`{{title}}`,
    /// `{{content}}`) to a user-picked path with this extension.
    ExportText { extension: String, template: String },
}

impl Action {
    /// Permissions this action needs beyond `Commands`.
    pub fn required(&self) -> &'static [Permission] {
        match self {
            Action::WordCount => &[Permission::ReadDocument],
            Action::InsertTemplate { .. } | Action::ReplaceAll { .. } => {
                &[Permission::ModifyDocument]
            }
            Action::ExportText { .. } => &[Permission::ReadDocument, Permission::ExportFile],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub keywords: String,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelContribution {
    pub id: String,
    pub title: String,
    /// Declarative static lines shown in the panel, plus the plugin's
    /// own commands as buttons. No markup, no code.
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Contributions {
    pub commands: Vec<CommandContribution>,
    pub panels: Vec<PanelContribution>,
}

/// `plugin.json`: pure data, versioned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    /// Stable id: lowercase letters, digits, `-`, `_`, `.`.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// Permissions the plugin asks for; the user grants a subset.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub contributes: Contributions,
}

#[derive(Debug)]
pub enum PluginError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Invalid(String),
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginError::Io(error) => write!(f, "插件读写失败：{error}"),
            PluginError::Json(error) => write!(f, "插件清单损坏：{error}"),
            PluginError::Invalid(message) => write!(f, "插件包无效：{message}"),
        }
    }
}

impl std::error::Error for PluginError {}

impl From<std::io::Error> for PluginError {
    fn from(value: std::io::Error) -> Self {
        PluginError::Io(value)
    }
}

impl From<serde_json::Error> for PluginError {
    fn from(value: serde_json::Error) -> Self {
        PluginError::Json(value)
    }
}

fn invalid(message: &str) -> PluginError {
    PluginError::Invalid(message.to_owned())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, PluginError> {
        if text.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(invalid("清单过大"));
        }
        let manifest: Manifest = serde_json::from_str(text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), PluginError> {
        if self.schema != SCHEMA {
            return Err(invalid("不支持的清单版本"));
        }
        if !valid_id(&self.id) {
            return Err(invalid("插件 id 只能用小写字母、数字、-、_、."));
        }
        if self.name.trim().is_empty() || self.name.len() > 80 {
            return Err(invalid("插件名称为空或过长"));
        }
        if self.version.trim().is_empty() || self.version.len() > 32 {
            return Err(invalid("插件版本为空或过长"));
        }
        let mut command_ids = BTreeSet::new();
        for command in &self.contributes.commands {
            if !valid_id(&command.id) || !command_ids.insert(&command.id) {
                return Err(invalid("命令 id 无效或重复"));
            }
            if command.title.trim().is_empty() || command.title.len() > 80 {
                return Err(invalid("命令标题为空或过长"));
            }
            match &command.action {
                Action::InsertTemplate { text } if text.len() > 16 * 1024 => {
                    return Err(invalid("插入模板过长"));
                }
                Action::ReplaceAll { find, replace }
                    if find.is_empty() || find.len() > 1024 || replace.len() > 16 * 1024 =>
                {
                    return Err(invalid("替换规则无效"));
                }
                Action::ExportText {
                    extension,
                    template,
                } if extension.is_empty()
                    || extension.len() > 16
                    || !extension.chars().all(|c| c.is_ascii_alphanumeric())
                    || template.len() > 64 * 1024 =>
                {
                    return Err(invalid("导出格式无效"));
                }
                _ => {}
            }
            // A plugin may only use permissions it declared up front:
            // the user sees the full ask before granting anything.
            for needed in command.action.required() {
                if !self.permissions.contains(needed) {
                    return Err(invalid("命令用到了未声明的权限"));
                }
            }
            if !self.permissions.contains(&Permission::Commands) {
                return Err(invalid("贡献命令必须声明 commands 权限"));
            }
        }
        let mut panel_ids = BTreeSet::new();
        for panel in &self.contributes.panels {
            if !valid_id(&panel.id) || !panel_ids.insert(&panel.id) {
                return Err(invalid("面板 id 无效或重复"));
            }
            if panel.title.trim().is_empty() || panel.lines.len() > 64 {
                return Err(invalid("面板标题为空或内容过多"));
            }
            if !self.permissions.contains(&Permission::Panels) {
                return Err(invalid("贡献面板必须声明 panels 权限"));
            }
        }
        Ok(())
    }
}

/// Per-plugin user state: enabled flag + granted permissions.
/// Stored in `plugins/state.json`, separate from plugin packages so
/// updating a package never silently widens grants.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginState {
    pub enabled: bool,
    pub granted: BTreeSet<Permission>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StateFile {
    plugins: BTreeMap<String, PluginState>,
}

/// One discovered plugin: manifest + where it lives + user state.
#[derive(Clone, Debug)]
pub struct Plugin {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub state: PluginState,
}

impl Plugin {
    /// A command may run only when the plugin is enabled and every
    /// permission it needs was granted. The host additionally checks
    /// the remote `plugin` feature switch in command dispatch.
    pub fn command_allowed(&self, command: &CommandContribution) -> bool {
        self.state.enabled
            && self.state.granted.contains(&Permission::Commands)
            && command
                .action
                .required()
                .iter()
                .all(|permission| self.state.granted.contains(permission))
    }

    pub fn panel_allowed(&self) -> bool {
        self.state.enabled && self.state.granted.contains(&Permission::Panels)
    }
}

/// The plugins directory inside the user data dir
/// (`%APPDATA%\EIRVAN\plugins` on Windows, beside `settings.json`).
pub fn plugins_dir() -> PathBuf {
    eirvan_settings_dir().join("plugins")
}

fn eirvan_settings_dir() -> PathBuf {
    // Mirrors eirvan-settings' default_path parent without depending
    // on that crate (plugin is its own category).
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("EIRVAN");
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(config).join("eirvan");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("eirvan");
    }
    PathBuf::from(".")
}

fn load_state(dir: &Path) -> StateFile {
    std::fs::read_to_string(dir.join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Scans `dir` for plugin subdirectories with a valid `plugin.json`.
/// Broken packages are skipped (reported by name), never fatal.
pub fn load_plugins(dir: &Path) -> (Vec<Plugin>, Vec<String>) {
    let state = load_state(dir);
    let mut plugins = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (plugins, errors);
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    paths.sort();
    for path in paths {
        let manifest_path = path.join(MANIFEST_NAME);
        let Ok(text) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        match Manifest::parse(&text) {
            Ok(manifest) => {
                let plugin_state = state.plugins.get(&manifest.id).cloned().unwrap_or_default();
                plugins.push(Plugin {
                    manifest,
                    dir: path,
                    state: plugin_state,
                });
            }
            Err(error) => errors.push(format!(
                "{}：{error}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    (plugins, errors)
}

/// Persists enabled/granted state for all plugins atomically.
pub fn save_state(dir: &Path, plugins: &[Plugin]) -> Result<(), PluginError> {
    std::fs::create_dir_all(dir)?;
    let file = StateFile {
        plugins: plugins
            .iter()
            .map(|plugin| (plugin.manifest.id.clone(), plugin.state.clone()))
            .collect(),
    };
    let tmp = dir.join("state.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&file)?)?;
    std::fs::rename(&tmp, dir.join("state.json"))?;
    Ok(())
}

/// Imports a plugin package: a `.zip` containing `plugin.json` at its
/// root (extra data files allowed, never executed), or a bare
/// `plugin.json`. Validates before writing anything; extraction is
/// path-traversal-safe and size-capped. Returns the installed plugin
/// (disabled, no permissions granted — the user opts in afterwards).
pub fn import_package(dir: &Path, package: &Path) -> Result<Plugin, PluginError> {
    let manifest = if package.extension().is_some_and(|ext| ext == "json") {
        let text = std::fs::read_to_string(package)?;
        Manifest::parse(&text)?
    } else {
        read_zip_manifest(package)?
    };
    let target = dir.join(&manifest.id);
    if target.exists() {
        return Err(invalid("同 id 插件已存在，先删除旧的再导入"));
    }
    std::fs::create_dir_all(&target)?;
    let result = (|| -> Result<(), PluginError> {
        if package.extension().is_some_and(|ext| ext == "json") {
            std::fs::copy(package, target.join(MANIFEST_NAME))?;
        } else {
            extract_zip(package, &target)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&target);
        return Err(error);
    }
    Ok(Plugin {
        manifest,
        dir: target,
        state: PluginState::default(),
    })
}

fn read_zip_manifest(package: &Path) -> Result<Manifest, PluginError> {
    let file = std::fs::File::open(package)?;
    if file.metadata()?.len() > MAX_PACKAGE_BYTES {
        return Err(invalid("插件包过大"));
    }
    let mut archive = zip::ZipArchive::new(file).map_err(|_| invalid("不是有效的插件包（zip）"))?;
    if archive.len() > MAX_PACKAGE_FILES {
        return Err(invalid("插件包文件过多"));
    }
    let mut entry = archive
        .by_name(MANIFEST_NAME)
        .map_err(|_| invalid("插件包缺少 plugin.json"))?;
    if entry.size() > MAX_MANIFEST_BYTES {
        return Err(invalid("清单过大"));
    }
    let mut text = String::new();
    entry.read_to_string(&mut text)?;
    Manifest::parse(&text)
}

fn extract_zip(package: &Path, target: &Path) -> Result<(), PluginError> {
    let file = std::fs::File::open(package)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| invalid("不是有效的插件包（zip）"))?;
    let mut total: u64 = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| invalid("插件包损坏"))?;
        // enclosed_name rejects absolute paths and `..` traversal.
        let Some(name) = entry.enclosed_name() else {
            return Err(invalid("插件包含非法路径"));
        };
        total += entry.size();
        if total > MAX_PACKAGE_BYTES {
            return Err(invalid("插件包解压后过大"));
        }
        let out = target.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            std::fs::write(&out, bytes)?;
        }
    }
    Ok(())
}

/// The bundled example plugin: word count + export-as-txt + a panel,
/// all declarative. Installed on request from the settings page so
/// users can see the interface working end to end.
pub fn example_manifest() -> Manifest {
    Manifest {
        schema: SCHEMA,
        id: "eirvan.example.word-tools".to_owned(),
        name: "字数工具（示例插件）".to_owned(),
        version: "1.0.0".to_owned(),
        author: "EIRVAN".to_owned(),
        description: "声明式示例：字数统计、导出纯文本、插入落款。".to_owned(),
        permissions: vec![
            Permission::ReadDocument,
            Permission::ModifyDocument,
            Permission::Commands,
            Permission::Panels,
            Permission::ExportFile,
        ],
        contributes: Contributions {
            commands: vec![
                CommandContribution {
                    id: "word-count".to_owned(),
                    title: "字数统计".to_owned(),
                    keywords: "word count 字数 统计".to_owned(),
                    action: Action::WordCount,
                },
                CommandContribution {
                    id: "export-txt".to_owned(),
                    title: "导出为纯文本".to_owned(),
                    keywords: "export txt 导出 纯文本".to_owned(),
                    action: Action::ExportText {
                        extension: "txt".to_owned(),
                        template: "{{title}}\n\n{{content}}".to_owned(),
                    },
                },
                CommandContribution {
                    id: "insert-signoff".to_owned(),
                    title: "插入落款".to_owned(),
                    keywords: "signoff 落款 日期".to_owned(),
                    action: Action::InsertTemplate {
                        text: "\n\n—— {{date}}\n".to_owned(),
                    },
                },
            ],
            panels: vec![PanelContribution {
                id: "word-tools".to_owned(),
                title: "字数工具".to_owned(),
                lines: vec![
                    "这是示例插件的声明式面板。".to_owned(),
                    "下面的按钮来自插件贡献的命令，执行前会检查你授予的权限。".to_owned(),
                ],
            }],
        },
    }
}

/// Writes the example plugin into `dir` (error if present).
pub fn install_example(dir: &Path) -> Result<Plugin, PluginError> {
    store::install_manifest(dir, &example_manifest())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_manifest_is_valid() {
        example_manifest().validate().unwrap();
    }

    #[test]
    fn rejects_undeclared_permission_and_bad_id() {
        let mut manifest = example_manifest();
        manifest
            .permissions
            .retain(|p| *p != Permission::ExportFile);
        assert!(manifest.validate().is_err());
        let mut manifest = example_manifest();
        manifest.id = "../evil".to_owned();
        assert!(manifest.validate().is_err());
        let mut manifest = example_manifest();
        manifest.schema = 99;
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn load_import_and_state_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let mut plugin = install_example(&plugins_dir).unwrap();
        assert!(!plugin.state.enabled);
        assert!(!plugin.command_allowed(&plugin.manifest.contributes.commands[0].clone()));
        plugin.state.enabled = true;
        plugin.state.granted.insert(Permission::Commands);
        plugin.state.granted.insert(Permission::ReadDocument);
        assert!(plugin.command_allowed(&plugin.manifest.contributes.commands[0].clone()));
        // Export still blocked: export_file not granted.
        assert!(!plugin.command_allowed(&plugin.manifest.contributes.commands[1].clone()));
        save_state(&plugins_dir, &[plugin]).unwrap();

        let (loaded, errors) = load_plugins(&plugins_dir);
        assert!(errors.is_empty());
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].state.enabled);
        assert!(loaded[0].state.granted.contains(&Permission::ReadDocument));

        // Bare plugin.json import; duplicate id rejected.
        let bare = dir.path().join("plugin.json");
        let mut other = example_manifest();
        other.id = "other.plugin".to_owned();
        std::fs::write(&bare, serde_json::to_string(&other).unwrap()).unwrap();
        import_package(&plugins_dir, &bare).unwrap();
        assert!(import_package(&plugins_dir, &bare).is_err());

        // Broken package rejected, nothing written.
        let broken = dir.path().join("broken.json");
        std::fs::write(&broken, "{not json").unwrap();
        assert!(import_package(&plugins_dir, &broken).is_err());
    }

    #[test]
    fn zip_import_rejects_traversal() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("evil.zip");
        let file = std::fs::File::create(&package).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file(MANIFEST_NAME, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(
            serde_json::to_string(&example_manifest())
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        zip.start_file("../escape.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"escape").unwrap();
        zip.finish().unwrap();
        let plugins_dir = dir.path().join("plugins");
        assert!(import_package(&plugins_dir, &package).is_err());
        assert!(!dir.path().join("escape.txt").exists());
    }
}
