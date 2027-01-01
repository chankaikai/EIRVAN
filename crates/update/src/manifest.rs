use ed25519_dalek::{Signature, VerifyingKey};
use eirvan_i18n::t;
use semver::Version;
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;
/// Separates these signatures from any other use of the same key.
const DOMAIN: &[u8] = b"eirvan-channel-v1\n";
/// Domain for the recovery key's proof that a new main key is authorized.
const ROTATION_DOMAIN: &[u8] = b"eirvan-key-rotation-v1\n";

/// Every user-facing feature that can be switched off or rolled out
/// remotely. This registry is the single source of truth: the editor's
/// command dispatch checks it before running any command (menu, ribbon,
/// shortcut, context menu, drag — every entry point), and the admin app
/// lists exactly these ids. New features must register here first.
pub const FEATURES: &[(&str, &str)] = &[
    ("new_document", "新建文件"),
    ("open_document", "打开文件"),
    ("save_document", "保存"),
    ("save_as", "另存为"),
    ("close_tab", "关闭标签页"),
    ("history", "时光机（含记录版本与回溯）"),
    ("insert_file", "插入文件"),
    ("preview", "实时预览"),
    ("mode_switch", "源码/预览模式切换"),
    ("left_workspace", "左侧工作区"),
    ("right_workspace", "右侧工作区"),
    ("announcements", "公告"),
    ("check_updates", "检查更新"),
    ("guide", "指南（用户手册）"),
    ("settings", "设置"),
    ("preview_edit", "预览编辑"),
    ("tool_search", "工具搜索"),
    ("file_search", "文件搜索"),
    ("multi_tab", "多标签页"),
    ("detach_tab", "标签页拖出独立窗口/跨窗口合并"),
    ("vault", "仓库文件夹"),
    ("folder_tab", "文件夹标签页"),
    ("document_library", "文档库"),
    ("file_view_mode", "文件显示方式（列表/小图标/大图标）"),
    (
        "file_ops",
        "文件操作（复制/剪切/粘贴/移动/删除/重命名/标记）",
    ),
    ("merge_docs", "合并文档"),
    ("folder_encrypt", "文件夹加密上锁"),
    ("dock", "工作区 Dock（面板拖动/分离/合并）"),
    ("layout", "工作区布局（导出/导入/恢复默认）"),
    ("outline", "大纲面板"),
    ("annotations", "批注面板"),
    ("theme", "主题（切换/导入/导出）"),
    ("language", "系统语言（10 国语言切换）"),
    ("plugin", "插件（声明式插件与权限）"),
    ("delete_particles", "删除粒子消散动效"),
    (
        "window_glass",
        "真毛玻璃（系统 Mica/亚克力材质透桌面，设置可关）",
    ),
    ("context_menu", "玻璃右键菜单（全软件右键）"),
    ("text_edit", "文本编辑（剪切/复制/粘贴/全选/查找）"),
    (
        "find_replace",
        "查找和替换（选中内容或整篇、计数、上一个/下一个、替换/全部替换）",
    ),
    (
        "colorful_ui",
        "缤纷多彩界面（图标/侧边栏/事件反馈配色，设置可关）",
    ),
    (
        "custom_background",
        "自定义背景（图片上传/裁剪/生效区域/透明度/模糊度）",
    ),
    ("workspace_minimize", "工作区缩小到侧边图标/恢复"),
    ("ribbon_pin", "选项卡折叠图钉（常驻/折叠）"),
    (
        "window_controls",
        "窗口按钮组风格（Mac 红黄绿左/右、Windows 默认，设置可切换；按钮本身不受开关限制）",
    ),
    (
        "markdown_format",
        "Markdown 格式（标题/加粗/列表/对齐/链接/表格/Mermaid/公式/脚注/目录）",
    ),
    (
        "code_blocks",
        "代码块（160 种语言注册表/语法高亮/补全/报错/思维导图与流程图渲染/复制代码与透明 PNG）",
    ),
    ("word_count", "字数统计（选区/全文实时）"),
    ("device_code", "设备码（设置关于页显示/复制）"),
    (
        "device_report",
        "设备上报（可选版本分布统计，默认关；授权心跳/封禁校验不走此开关）",
    ),
    ("feedback", "用户反馈（设置页发送）"),
    (
        "activation",
        "激活码（签名授权证书离线验签；无激活码只用基本功能）",
    ),
    (
        "account",
        "账号（邮箱注册/登录、绑定设备与激活码、恢复码找回）",
    ),
    (
        "theme_store",
        "主题商店（浏览/预览/安装，内置精选+在线目录）",
    ),
    (
        "plugin_store",
        "插件商店（浏览/安装/权限提示，内置精选+在线目录）",
    ),
    (
        "store_submit",
        "商店投稿（设置页投主题/插件到审核队列，需登录账号）",
    ),
    (
        "user_data",
        "用户数据一键导出/导入（设置/布局/主题/背景/插件）",
    ),
    ("crash_log", "崩溃日志（记录/导出日志包/一键发送）"),
    (
        "ambient_sound",
        "氛围音（雨声/篝火/风声/打字声，开关与音量）",
    ),
    ("file_search_scope", "文件搜索范围（全文/标签/收藏/文件名）"),
    ("export_pdf", "导出 PDF（原生生成，带当前主题样式）"),
    ("export_docx", "导出 Word .docx（原生 OOXML）"),
    ("presentation", "演示模式（按标题分页，背景黑/白/自定义色）"),
    ("focus_mode", "专注模式（只留编辑区）"),
    ("word_goal", "字数目标（状态栏进度/达成提示）"),
    ("quick_capture", "快速速记（应用内快捷键小窗）"),
    (
        "webdav_sync",
        "WebDAV 同步（仓库上传/下载/双向同步，冲突保留双份）",
    ),
    ("image_ocr", "图片 OCR（本地引擎识别文字/资源包/手动粘贴）"),
    ("mind_map", "思维导图（标题层级成图/拖动缩放/点节点跳段落）"),
    (
        "wiki_links",
        "双向链接（[[笔记名]] 补全/点击跳转/反向链接面板）",
    ),
    (
        "link_graph",
        "图谱视图（仓库笔记节点连线/拖动缩放/点开笔记）",
    ),
    (
        "clipboard_history",
        "剪贴板历史（应用内复制历史/点选粘贴/只存内存）",
    ),
    (
        "text_to_speech",
        "朗读（Windows 系统语音读选中或全文/停止/语速）",
    ),
    (
        "pomodoro",
        "番茄钟（专注/休息计时、状态栏倒计时、完成记录）",
    ),
    (
        "web_clip",
        "网页剪藏（网址抓正文/粘贴全文兜底，公众号知乎B站小红书微博等站点规则，不存账号不绕付费墙）",
    ),
    (
        "calendar_heatmap",
        "日历与写作热力图（月历、GitHub 式格子、悬停当天字数）",
    ),
    (
        "tag_system",
        "标签系统（#标签解析、标签面板筛选、文件搜索按标签找）",
    ),
    (
        "encrypted_share",
        "加密分享（口令加密 .eshare 文件发给别人、打开加密分享）",
    ),
    (
        "ai_writing",
        "AI 续写/润色（预设服务商/接口模型key/上下文/发送范围/温度/超时/流式/测试连接，用户自填 key 存本地）",
    ),
    (
        "template_library",
        "模板库（内置文档模板 + 仓库自定义模板，新建/插入）",
    ),
    (
        "full_text_search",
        "全文搜索高亮（当前文档/全部文档，命中高亮点选跳转）",
    ),
    ("recent_edits", "最近编辑（最近打开/保存的文档列表）"),
    ("favorites", "收藏夹（收藏/置顶的文件与文件夹集中打开）"),
    ("split_compare", "分屏对照（当前文档与另一篇左右对照差异）"),
    (
        "touchpad_gestures",
        "触控板手势（捏合缩放字号/双指横扫切标签）",
    ),
    (
        "todo_summary",
        "待办汇总（整个文件库/仅当前文档，集中查看/勾选/跳转）",
    ),
    (
        "citation_manager",
        "引用库（BibTeX 文献库后台扫描/插入引用/生成参考文献）",
    ),
    ("image_compress", "图片压缩（选图按档位压缩另存/插入文档）"),
    ("night_eye", "夜间护眼（暖色滤镜/定时自动开关/强度）"),
    (
        "session_restore",
        "启动恢复（记住打开的标签页，启动时恢复）",
    ),
    (
        "resource_packs",
        "资源包（离线词典/离线翻译可选下载，大小与哈希校验，选中文字光标下方自动弹翻译小卡可关）",
    ),
    ("draft_box", "草稿箱（当前文档存草稿/打开/删除）"),
    ("reading_mode", "阅读模式（居中大字阅读/退出）"),
    ("typography", "字号行距快捷调（A−/A+/行距/预设）"),
    (
        "document_properties",
        "文档属性（标题/作者/标签/摘要与字数统计）",
    ),
    (
        "batch_ops",
        "批量操作（批量重命名/加标签/收藏/置顶/复制路径）",
    ),
    ("quick_phrases", "快捷短语（内置+自定义短语一键插入）"),
    (
        "auto_save",
        "自动保存（有路径的已修改文档按间隔自动写入，设置「编辑」可关）",
    ),
    (
        "accessibility",
        "无障碍（减少动效/大字模式/高对比度，设置「界面」）",
    ),
    (
        "onboarding",
        "首次引导（第一次打开的分步介绍，可跳过，设置「关于」可重看）",
    ),
    (
        "performance_panel",
        "性能面板（帧率/启动耗时/内存估算/缓存清理，设置「关于」）",
    ),
    (
        "human_errors",
        "人话错误提示（把系统错误翻成能照着做的话，原文保留在括号里）",
    ),
    (
        "dark_schedule",
        "深色定时（按时间自动切深色/浅色主题，设置「界面」）",
    ),
    (
        "font_manager",
        "字体（系统字体列表、界面/编辑字体、导入字体文件）",
    ),
    (
        "print_preview",
        "打印排版预览（纸张/方向/页边距/字号分页预览，Ctrl+P）",
    ),
    (
        "keybindings",
        "快捷键自定义（录制改键、冲突提示、禁用与恢复默认）",
    ),
    (
        "workspace_snapshots",
        "工作区快照（命名保存布局+标签页+仓库，一键恢复）",
    ),
    (
        "notification_center",
        "通知中心（状态提示历史、未读标记、只看错误）",
    ),
    (
        "van_password",
        "单 .van 密码（给单个 .van 设置/修改/移除密码、打开带密码的 .van）",
    ),
    (
        "export_watermark",
        "水印导出（PDF/Word 斜排水印文字，记住上次水印）",
    ),
    (
        "word_count_chart",
        "字数统计图表（热力图方块图标，近 7/14/30 天柱状图、日均与最佳日、当前文档构成）",
    ),
    (
        "plugin_dev_docs",
        "插件开发文档（应用内开发说明、复制示例清单、导出开发文档）",
    ),
    (
        "multilingual_guide",
        "多语言指南（指南标题/分类/章节摘要随界面语言，位置与用法缺译回退简体）",
    ),
    (
        "animations",
        "动画全套（面板弹性过渡/标签滑入收缩让位/按钮反馈/平滑滚动惯性/主题渐变/指南页影/加载骨架/光标平滑/选中扩散/扇形影子/通知滑入，设置「界面」可关/减弱）",
    ),
    (
        "update_popup",
        "更新弹窗（右下角发现新版本/静默安装/等会更新/看说明/下载进度/装完提示重启）",
    ),
    (
        "system_integration",
        "系统集成（安装注册/.md 与 .van 文件关联/资源管理器右键用 EIRVAN 打开/开机启动/桌面与开始菜单快捷方式/卸载入口，设置「关于」）",
    ),
    ("paste_table", "Excel 表格粘贴为 Markdown 表格"),
    ("drop_files", "拖入文件打开/插入图片与链接"),
    ("pinyin_search", "拼音首字母搜索"),
    ("redeem_code", "兑换码（设置「激活」里兑换延期）"),
    (
        "support_contact",
        "客服联系方式（设置「关于」/指南菜单，服务器下发）",
    ),
    ("invite_friends", "邀请好友（设置「关于」复制邀请文案）"),
    (
        "score_notation",
        "乐谱（ABC 记谱/吉他六线谱/工尺谱渲染、播放、隐藏代码或谱图、复制透明 PNG、MuseScore 的 MusicXML/MIDI 导出与 MusicXML 导入）",
    ),
    (
        "audio_spectrum",
        "频谱（状态栏上方透明频谱、样式与颜色在设置「主题」→「频谱」、乐谱播放频谱动画）",
    ),
];

/// Features usable without an activation code: the core writing
/// loop (new/open/save/close, source+preview editing, Markdown
/// formatting, find/replace, tabs, document library, outline, theme,
/// language, settings, guide, updates, feedback, activation itself).
/// Everything else in [`FEATURES`] — history, merge, folder
/// encryption, annotations, plugins/stores, exports, presentation,
/// WebDAV, OCR, mind map, wiki/graph, AI, ambient music, calendar,
/// citations, encrypted share, custom background, detach-tab, … —
/// needs a valid signed activation code. This list is the single
/// definition; the editor's command dispatch enforces it at the same
/// layer as the remote feature switches, so no entry point (menu,
/// ribbon, shortcut, context menu, drag, tool search) bypasses it.
pub const BASIC_FEATURES: &[&str] = &[
    "new_document",
    "open_document",
    "save_document",
    "save_as",
    "close_tab",
    "preview",
    "mode_switch",
    "left_workspace",
    "right_workspace",
    "announcements",
    "check_updates",
    "guide",
    "settings",
    "preview_edit",
    "tool_search",
    "file_search",
    "multi_tab",
    "vault",
    "folder_tab",
    "document_library",
    "file_view_mode",
    "file_ops",
    "dock",
    "outline",
    "theme",
    "language",
    "context_menu",
    "text_edit",
    "find_replace",
    "colorful_ui",
    "workspace_minimize",
    "ribbon_pin",
    "window_controls",
    "markdown_format",
    "code_blocks",
    "word_count",
    "device_code",
    "device_report",
    "feedback",
    "activation",
    "account",
    // Redeem/support/invite must work before activation: they
    // are how an unactivated user extends a trial or asks for
    // help, so they are basic like activation itself.
    "redeem_code",
    "support_contact",
    "invite_friends",
    "crash_log",
    "reading_mode",
    "typography",
    "auto_save",
    "accessibility",
    "onboarding",
    "human_errors",
    "session_restore",
];

/// Whether `id` is in the no-activation basic set.
pub fn is_basic_feature(id: &str) -> bool {
    BASIC_FEATURES.contains(&id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Editor,
    Admin,
}

impl Product {
    pub fn key(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Admin => "admin",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    /// Grows with every publication; older manifests are ignored.
    pub sequence: u64,
    #[serde(default)]
    pub editor: Vec<Release>,
    #[serde(default)]
    pub admin: Vec<Release>,
    #[serde(default)]
    pub features: Vec<FeatureRule>,
    #[serde(default)]
    pub announcements: Vec<Announcement>,
    /// Set once the main signing key has been rotated with the recovery
    /// key, and kept in every later manifest so clients that missed the
    /// rotation publication can still follow. See `verify_trusted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_rotation: Option<KeyRotation>,
    /// Emergency stop: no client is offered any update while set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub updates_paused: bool,
    /// Maintenance mode: clients show the message and restrict use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<Maintenance>,
    /// Per-device feature overrides (targeted on/off by device code).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_rules: Vec<DeviceFeatureRule>,
    /// Device codes blocked from updates (manifest-distributed list;
    /// a server-side list can replace this later).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blacklist: Vec<BlacklistEntry>,
    /// Device codes that also receive beta-channel releases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beta_devices: Vec<String>,
    /// Remote configuration key/values applied by the client.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_config: Vec<ConfigEntry>,
    /// Optional reporting/feedback server. Absent = no server yet:
    /// clients never report and feedback stays in a local outbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerConfig>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Maintenance mode published in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maintenance {
    pub message: String,
}

/// Force one feature on or off for one device code, overriding the
/// global rule and rollout for that device only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFeatureRule {
    pub device_code: String,
    pub feature_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlacklistEntry {
    pub device_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Timed ban end (unix ms). `None` = permanent. Once passed, the
    /// ban lifts by itself even if the entry is still published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
}

impl BlacklistEntry {
    pub fn is_active(&self, now_ms: u64) -> bool {
        self.until_ms.is_none_or(|until| now_ms < until)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigEntry {
    pub key: String,
    pub value: String,
}

/// Reporting/feedback server base URL, e.g. `https://example.com`.
/// Contract: `POST {endpoint}/report`, `POST {endpoint}/feedback`,
/// `GET {endpoint}/devices`, `GET {endpoint}/feedback`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    pub endpoint: String,
}

/// Release channel. Beta releases are only offered to device codes
/// listed in `Manifest::beta_devices`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn key(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

/// Device codes compare ignoring case, dashes and spaces, so a code
/// typed by hand in the admin app still matches the client's.
pub fn normalize_device_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn code_matches(listed: &str, device_code: &str) -> bool {
    !device_code.is_empty() && normalize_device_code(listed) == normalize_device_code(device_code)
}

/// Authorization, signed by the embedded recovery key (issuance
/// lives in the private publisher repository; this crate only
/// verifies), to replace the
/// main signing key. The proof is independent of the manifest signature
/// so it can ride along in manifests signed by the new main key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRotation {
    /// Hex Ed25519 public key that takes over as the main key.
    pub new_public_key: String,
    /// Hex Ed25519 signature by the recovery key over
    /// `ROTATION_DOMAIN + new_public_key` (hex text).
    pub proof: String,
}

fn rotation_message(new_public_key_hex: &str) -> Vec<u8> {
    [ROTATION_DOMAIN, new_public_key_hex.trim().as_bytes()].concat()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub notes: String,
    /// Percentage of installations offered this release.
    pub rollout: u8,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "is_stable")]
    pub channel: Channel,
    pub artifact: Artifact,
    #[serde(default)]
    pub patches: Vec<Patch>,
}

fn is_stable(channel: &Channel) -> bool {
    *channel == Channel::Stable
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub size: u64,
    pub blake3: String,
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    pub from_blake3: String,
    pub artifact: Artifact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureRule {
    pub id: String,
    pub enabled: bool,
    pub rollout: u8,
    /// Inclusive bounds; `None` means unbounded.
    pub min_version: Option<Version>,
    pub max_version: Option<Version>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Info,
    Important,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announcement {
    pub id: u64,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub level: Level,
    pub published_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub min_version: Option<Version>,
    pub max_version: Option<Version>,
    /// Optional call-to-action link shown under the body. Absent in
    /// manifests published before links existed; `serde(default)`
    /// keeps those (already signed) manifests readable, and skipping
    /// `None` on write keeps link-less announcements byte-identical
    /// to the old format. The signature covers the manifest text as
    /// published either way, so verification is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_url: Option<String>,
    /// Empty = everyone; otherwise only these device codes see it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_codes: Vec<String>,
}

impl Announcement {
    /// The link to offer, as `(display name, url)`. `None` unless the
    /// URL is a well-formed http/https address — checked again here,
    /// at display time, so a hand-edited or future-format manifest
    /// can never make the client open `file:`/`javascript:`/etc.
    /// A missing/blank name falls back to showing the URL itself.
    pub fn link(&self) -> Option<(&str, &str)> {
        let url = self.link_url.as_deref()?.trim();
        if !valid_link_url(url) {
            return None;
        }
        let name = self
            .link_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(url);
        Some((name, url))
    }
}

/// Whether `url` may be published/opened as an announcement link:
/// http or https, a non-empty host, and no whitespace or control
/// characters (which could smuggle a second target past a browser).
pub fn valid_link_url(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        &url[url.len() - rest.len()..]
    } else if let Some(rest) = lower.strip_prefix("http://") {
        &url[url.len() - rest.len()..]
    } else {
        return false;
    };
    // Host is everything up to the first path/query/fragment marker;
    // strip an optional `user@` and `:port` before checking it.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = host_port
        .strip_prefix('[')
        .and_then(|v6| v6.split(']').next())
        .unwrap_or_else(|| host_port.split(':').next().unwrap_or_default());
    !host.is_empty()
}

fn in_range(version: &Version, min: &Option<Version>, max: &Option<Version>) -> bool {
    min.as_ref().is_none_or(|m| version >= m) && max.as_ref().is_none_or(|m| version <= m)
}

/// Stable position in 0..100 for one installation and one rollout subject.
pub fn bucket(install_id: &str, subject: &str) -> u8 {
    let hash = blake3::hash(format!("{install_id}\n{subject}").as_bytes());
    let mut first = [0; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    (u64::from_le_bytes(first) % 100) as u8
}

impl Manifest {
    pub fn releases(&self, product: Product) -> &[Release] {
        match product {
            Product::Editor => &self.editor,
            Product::Admin => &self.admin,
        }
    }

    pub fn releases_mut(&mut self, product: Product) -> &mut Vec<Release> {
        match product {
            Product::Editor => &mut self.editor,
            Product::Admin => &mut self.admin,
        }
    }

    /// The newest release this installation should move to.
    pub fn update_for(
        &self,
        product: Product,
        current: &Version,
        install_id: &str,
        blocked: &[Version],
    ) -> Option<&Release> {
        self.releases(product)
            .iter()
            .filter(|r| r.version > *current && !r.paused && !blocked.contains(&r.version))
            .filter(|r| {
                let subject = format!("{}-{}", product.key(), r.version);
                bucket(install_id, &subject) < r.rollout
            })
            .max_by(|a, b| a.version.cmp(&b.version))
    }

    /// Features without a matching rule are on.
    pub fn feature_enabled(&self, id: &str, version: &Version, install_id: &str) -> bool {
        self.feature_enabled_for(id, version, install_id, "")
    }

    /// Like `feature_enabled`, with per-device overrides: a device
    /// rule forces the feature on (even if globally off / not rolled
    /// out) or off (even if globally on) for that device only. An
    /// "off" rule wins over an "on" rule for the same device.
    pub fn feature_enabled_for(
        &self,
        id: &str,
        version: &Version,
        install_id: &str,
        device_code: &str,
    ) -> bool {
        let mut forced_on = false;
        for rule in self
            .device_rules
            .iter()
            .filter(|r| r.feature_id == id && code_matches(&r.device_code, device_code))
        {
            if !rule.enabled {
                return false;
            }
            forced_on = true;
        }
        if forced_on {
            return true;
        }
        self.features
            .iter()
            .filter(|f| f.id == id && in_range(version, &f.min_version, &f.max_version))
            .all(|f| f.enabled && bucket(install_id, id) < f.rollout)
    }

    /// The blacklist entry for this device, if any (expired timed
    /// bans included; use [`Manifest::active_ban`] for enforcement).
    pub fn blacklisted(&self, device_code: &str) -> Option<&BlacklistEntry> {
        self.blacklist
            .iter()
            .find(|entry| code_matches(&entry.device_code, device_code))
    }

    /// The currently-effective ban for this device: a manifest
    /// blacklist entry whose timed ban has not yet expired. This is
    /// the signed, works-offline half of device banning; the
    /// Cloudflare heartbeat is the live half.
    pub fn active_ban(&self, device_code: &str, now_ms: u64) -> Option<&BlacklistEntry> {
        self.blacklisted(device_code)
            .filter(|entry| entry.is_active(now_ms))
    }

    pub fn is_beta_device(&self, device_code: &str) -> bool {
        self.beta_devices
            .iter()
            .any(|code| code_matches(code, device_code))
    }

    /// One remote-configuration value by key.
    pub fn config(&self, key: &str) -> Option<&str> {
        self.remote_config
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.value.as_str())
    }

    pub fn config_bool(&self, key: &str) -> bool {
        matches!(
            self.config(key).map(str::trim),
            Some("true" | "1" | "yes" | "on")
        )
    }

    /// Newest release for this device: emergency pause blocks
    /// everyone, the blacklist blocks that editor device, and beta
    /// releases only reach listed beta devices.
    pub fn update_for_device(
        &self,
        product: Product,
        current: &Version,
        install_id: &str,
        blocked: &[Version],
        device_code: &str,
    ) -> Option<&Release> {
        if self.updates_paused {
            return None;
        }
        if product == Product::Editor && self.blacklisted(device_code).is_some() {
            return None;
        }
        let beta = self.is_beta_device(device_code);
        self.releases(product)
            .iter()
            .filter(|r| beta || r.channel == Channel::Stable)
            .filter(|r| r.version > *current && !r.paused && !blocked.contains(&r.version))
            .filter(|r| {
                let subject = format!("{}-{}", product.key(), r.version);
                bucket(install_id, &subject) < r.rollout
            })
            .max_by(|a, b| a.version.cmp(&b.version))
    }

    /// Announcements to show, newest first. Targeted announcements
    /// (non-empty `device_codes`) need the matching device code, so
    /// the no-device form never leaks them.
    pub fn announcements_for(&self, version: &Version, now_ms: u64) -> Vec<&Announcement> {
        self.announcements_for_device(version, now_ms, "")
    }

    pub fn announcements_for_device(
        &self,
        version: &Version,
        now_ms: u64,
        device_code: &str,
    ) -> Vec<&Announcement> {
        let mut list: Vec<_> = self
            .announcements
            .iter()
            .filter(|a| in_range(version, &a.min_version, &a.max_version))
            .filter(|a| a.expires_at_ms.is_none_or(|end| now_ms < end))
            .filter(|a| {
                a.device_codes.is_empty()
                    || a.device_codes
                        .iter()
                        .any(|code| code_matches(code, device_code))
            })
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse((a.published_at_ms, a.id)));
        list
    }
}

#[derive(Debug)]
pub enum ManifestError {
    Malformed,
    BadSignature,
    NoKey,
    Unsupported,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed => write!(f, "{}", t("更新清单格式错误").to_owned()),
            Self::BadSignature => write!(f, "{}", t("更新清单签名无效").to_owned()),
            Self::NoKey => write!(f, "{}", t("尚未配置签名公钥").to_owned()),
            Self::Unsupported => write!(f, "{}", t("更新清单需要更新版本的程序").to_owned()),
        }
    }
}

impl std::error::Error for ManifestError {}

/// One file, so manifest and signature can never be out of step on a mirror.
#[derive(Serialize, Deserialize)]
struct Envelope {
    manifest: String,
    signature: String,
}

fn message(manifest: &str) -> Vec<u8> {
    [DOMAIN, manifest.as_bytes()].concat()
}

fn parse_key(public_key_hex: &str) -> Result<VerifyingKey, ManifestError> {
    let mut key = [0; 32];
    hex::decode_to_slice(public_key_hex.trim(), &mut key).map_err(|_| ManifestError::NoKey)?;
    VerifyingKey::from_bytes(&key).map_err(|_| ManifestError::NoKey)
}

fn parse_envelope(bytes: &[u8]) -> Result<(Manifest, Signature, String), ManifestError> {
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| ManifestError::Malformed)?;
    let mut signature = [0; 64];
    hex::decode_to_slice(&envelope.signature, &mut signature)
        .map_err(|_| ManifestError::BadSignature)?;
    let manifest: Manifest =
        serde_json::from_str(&envelope.manifest).map_err(|_| ManifestError::Malformed)?;
    if manifest.schema > SCHEMA {
        return Err(ManifestError::Unsupported);
    }
    Ok((
        manifest,
        Signature::from_bytes(&signature),
        envelope.manifest,
    ))
}

fn signature_ok(key: &VerifyingKey, manifest_text: &str, signature: &Signature) -> bool {
    key.verify_strict(&message(manifest_text), signature)
        .is_ok()
}

pub fn verify(bytes: &[u8], public_key_hex: &str) -> Result<Manifest, ManifestError> {
    let key = parse_key(public_key_hex)?;
    let (manifest, signature, text) = parse_envelope(bytes)?;
    if signature_ok(&key, &text, &signature) {
        Ok(manifest)
    } else {
        Err(ManifestError::BadSignature)
    }
}

/// A manifest that passed `verify_trusted`, plus the main key the client
/// must trust from now on when a rotation was accepted.
#[derive(Debug)]
pub struct VerifiedManifest {
    pub manifest: Manifest,
    /// `Some(new main public key hex)` when this manifest rotates the
    /// main key away from the one the client currently trusts.
    pub rotated_to: Option<String>,
}

/// Verifies a manifest against the embedded main + recovery keys and the
/// main key a previous rotation installed (`rotated_main`, persisted by
/// the client; `None` before any rotation).
///
/// Rules:
/// - No rotation record: only the current main key may sign. A normal
///   manifest signed by the recovery key is rejected, so the recovery
///   key cannot be used for day-to-day publishing.
/// - Rotation record present: the recovery key's proof over the new
///   main key must verify, and the manifest itself must be signed by
///   the new main key or by the recovery key (the rotation publication
///   itself). The old main key is never accepted again once a rotation
///   record is present, which also lets clients that missed the
///   rotation publication follow later manifests signed by the new key.
pub fn verify_trusted(
    bytes: &[u8],
    embedded_main_hex: &str,
    embedded_recovery_hex: &str,
    rotated_main_hex: Option<&str>,
) -> Result<VerifiedManifest, ManifestError> {
    // Validated even when a rotated key supersedes it: a malformed
    // embedded key means the build itself is not configured.
    parse_key(embedded_main_hex)?;
    let recovery = parse_key(embedded_recovery_hex)?;
    let current_main_hex = rotated_main_hex
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| embedded_main_hex.trim());
    let current_main = parse_key(current_main_hex)?;
    let (manifest, signature, text) = parse_envelope(bytes)?;
    let Some(rotation) = &manifest.key_rotation else {
        if signature_ok(&current_main, &text, &signature) {
            return Ok(VerifiedManifest {
                manifest,
                rotated_to: None,
            });
        }
        return Err(ManifestError::BadSignature);
    };
    let new_main = parse_key(&rotation.new_public_key).map_err(|_| ManifestError::BadSignature)?;
    if rotation.new_public_key.trim() == embedded_recovery_hex.trim() {
        return Err(ManifestError::BadSignature);
    }
    let mut proof = [0; 64];
    hex::decode_to_slice(&rotation.proof, &mut proof).map_err(|_| ManifestError::BadSignature)?;
    recovery
        .verify_strict(
            &rotation_message(&rotation.new_public_key),
            &Signature::from_bytes(&proof),
        )
        .map_err(|_| ManifestError::BadSignature)?;
    if !signature_ok(&new_main, &text, &signature) && !signature_ok(&recovery, &text, &signature) {
        return Err(ManifestError::BadSignature);
    }
    let rotated_to = (rotation.new_public_key.trim() != current_main_hex)
        .then(|| rotation.new_public_key.trim().to_owned());
    Ok(VerifiedManifest {
        manifest,
        rotated_to,
    })
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer as _, SigningKey};

    use super::*;

    /// Test-only signing mirroring the private publisher, so
    /// verification runs against real signed manifests.
    fn sign(manifest: &Manifest, key: &SigningKey) -> Result<Vec<u8>, ManifestError> {
        let manifest = serde_json::to_string(manifest).map_err(|_| ManifestError::Malformed)?;
        let signature = hex::encode(key.sign(&message(&manifest)).to_bytes());
        serde_json::to_vec_pretty(&Envelope {
            manifest,
            signature,
        })
        .map_err(|_| ManifestError::Malformed)
    }

    fn make_rotation(new_public_key: String, recovery_key: &SigningKey) -> KeyRotation {
        KeyRotation {
            proof: hex::encode(
                recovery_key
                    .sign(&rotation_message(&new_public_key))
                    .to_bytes(),
            ),
            new_public_key,
        }
    }

    fn release(version: &str, rollout: u8) -> Release {
        Release {
            version: Version::parse(version).unwrap(),
            notes: String::new(),
            rollout,
            paused: false,
            channel: Channel::Stable,
            artifact: Artifact {
                size: 0,
                blake3: String::new(),
                urls: vec![],
            },
            patches: vec![],
        }
    }

    #[test]
    fn rollout_and_blocking() {
        let manifest = Manifest {
            editor: vec![release("0.2.0", 100), release("0.3.0", 0)],
            ..Manifest::default()
        };
        let v1 = Version::new(0, 1, 0);
        let found = manifest.update_for(Product::Editor, &v1, "id", &[]);
        assert_eq!(found.unwrap().version, Version::new(0, 2, 0));
        let blocked = [Version::new(0, 2, 0)];
        assert!(
            manifest
                .update_for(Product::Editor, &v1, "id", &blocked)
                .is_none()
        );
    }

    #[test]
    fn switches_respect_version_range() {
        let manifest = Manifest {
            features: vec![FeatureRule {
                id: "history".into(),
                enabled: false,
                rollout: 100,
                min_version: None,
                max_version: Some(Version::new(0, 1, 0)),
            }],
            ..Manifest::default()
        };
        assert!(!manifest.feature_enabled("history", &Version::new(0, 1, 0), "a"));
        assert!(manifest.feature_enabled("history", &Version::new(0, 2, 0), "a"));
    }

    #[test]
    fn feature_registry_ids_are_unique() {
        let mut ids: Vec<_> = FEATURES.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), FEATURES.len());
        // The original three switches stay registered.
        for id in ["history", "insert_file", "preview"] {
            assert!(FEATURES.iter().any(|(known, _)| *known == id));
        }
    }

    #[test]
    fn basic_features_are_registered_and_pro_features_are_not_basic() {
        for id in BASIC_FEATURES {
            assert!(
                FEATURES.iter().any(|(known, _)| known == id),
                "basic feature {id} must be registered"
            );
            assert!(is_basic_feature(id));
        }
        // Core writing stays free; the advanced set needs activation.
        for id in [
            "new_document",
            "save_document",
            "markdown_format",
            "activation",
        ] {
            assert!(is_basic_feature(id), "{id}");
        }
        for id in [
            "history",
            "merge_docs",
            "folder_encrypt",
            "export_pdf",
            "webdav_sync",
            "ai_writing",
            "theme_store",
            "ambient_sound",
        ] {
            assert!(!is_basic_feature(id), "{id} must require activation");
        }
    }

    #[test]
    fn timed_ban_expires_by_itself() {
        let manifest = Manifest {
            blacklist: vec![BlacklistEntry {
                device_code: "E-AAAA-BBBB".into(),
                note: "timed".into(),
                until_ms: Some(1_000),
            }],
            ..Manifest::default()
        };
        assert!(manifest.active_ban("EAAAABBBB", 999).is_some());
        assert!(manifest.active_ban("EAAAABBBB", 1_000).is_none());
        assert!(manifest.active_ban("E-CCCC-DDDD", 999).is_none());
    }

    #[test]
    fn tampering_is_rejected() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let manifest = Manifest {
            schema: SCHEMA,
            sequence: 1,
            ..Manifest::default()
        };
        let bytes = sign(&manifest, &key).unwrap();
        assert_eq!(verify(&bytes, &public).unwrap(), manifest);
        let forged = String::from_utf8(bytes)
            .unwrap()
            .replace("\\\"sequence\\\":1", "\\\"sequence\\\":9");
        assert!(verify(forged.as_bytes(), &public).is_err());
        assert!(verify(&sign(&manifest, &key).unwrap(), "").is_err());
    }

    #[test]
    fn announcement_links_are_optional_and_validated() {
        // A manifest published before links existed (no link fields)
        // still parses, and a link-less announcement serializes
        // without the new keys, so old and new formats coincide.
        let old = r#"{"id":1,"title":"t","body":"b","level":"info","published_at_ms":1,"expires_at_ms":null,"min_version":null,"max_version":null}"#;
        let parsed: Announcement = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.link_name, None);
        assert_eq!(parsed.link_url, None);
        assert_eq!(parsed.link(), None);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), old);

        // With a link: round-trips, name shown, signature still covers it.
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let mut linked = parsed.clone();
        linked.link_name = Some("查看详情".into());
        linked.link_url = Some("https://example.com/a?b=1".into());
        assert_eq!(
            linked.link(),
            Some(("查看详情", "https://example.com/a?b=1"))
        );
        let manifest = Manifest {
            schema: SCHEMA,
            sequence: 1,
            announcements: vec![linked],
            ..Manifest::default()
        };
        let verified = verify(&sign(&manifest, &key).unwrap(), &public).unwrap();
        assert_eq!(verified, manifest);

        // Blank name falls back to the URL; bad schemes never link.
        let mut unnamed = parsed.clone();
        unnamed.link_url = Some("http://example.com".into());
        assert_eq!(
            unnamed.link(),
            Some(("http://example.com", "http://example.com"))
        );
        for bad in [
            "",
            "example.com",
            "ftp://example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "https:///path",
            "https://exa mple.com",
            "https://example.com/\npath",
        ] {
            assert!(!valid_link_url(bad), "{bad:?}");
            let mut a = parsed.clone();
            a.link_url = Some(bad.into());
            assert_eq!(a.link(), None, "{bad:?}");
        }
        for good in [
            "https://example.com",
            "http://localhost:8080/x",
            "HTTPS://Example.COM/Path",
            "https://user@example.com/a#frag",
            "https://[::1]:443/",
        ] {
            assert!(valid_link_url(good), "{good:?}");
        }
    }

    fn pubhex(key: &SigningKey) -> String {
        hex::encode(key.verifying_key().to_bytes())
    }

    #[test]
    fn recovery_key_only_signs_rotations() {
        let main = SigningKey::from_bytes(&[1; 32]);
        let recovery = SigningKey::from_bytes(&[2; 32]);
        let new_main = SigningKey::from_bytes(&[3; 32]);
        let plain = Manifest {
            schema: SCHEMA,
            sequence: 1,
            ..Manifest::default()
        };
        // Main key signs a normal manifest: accepted.
        let ok = verify_trusted(
            &sign(&plain, &main).unwrap(),
            &pubhex(&main),
            &pubhex(&recovery),
            None,
        )
        .unwrap();
        assert_eq!(ok.rotated_to, None);
        // Recovery key signs a normal manifest: rejected.
        assert!(
            verify_trusted(
                &sign(&plain, &recovery).unwrap(),
                &pubhex(&main),
                &pubhex(&recovery),
                None
            )
            .is_err()
        );
        // Recovery key signs a rotation manifest: accepted, key rotates.
        let rotation = Manifest {
            schema: SCHEMA,
            sequence: 2,
            key_rotation: Some(make_rotation(pubhex(&new_main), &recovery)),
            ..Manifest::default()
        };
        let accepted = verify_trusted(
            &sign(&rotation, &recovery).unwrap(),
            &pubhex(&main),
            &pubhex(&recovery),
            None,
        )
        .unwrap();
        assert_eq!(
            accepted.rotated_to.as_deref(),
            Some(pubhex(&new_main).as_str())
        );
        // After rotation: new main key (carrying the record) accepted,
        // old main key rejected even with the record attached.
        let later = Manifest {
            schema: SCHEMA,
            sequence: 3,
            key_rotation: rotation.key_rotation.clone(),
            ..Manifest::default()
        };
        let rotated = Some(pubhex(&new_main));
        assert!(
            verify_trusted(
                &sign(&later, &new_main).unwrap(),
                &pubhex(&main),
                &pubhex(&recovery),
                rotated.as_deref()
            )
            .is_ok()
        );
        assert!(
            verify_trusted(
                &sign(&later, &main).unwrap(),
                &pubhex(&main),
                &pubhex(&recovery),
                rotated.as_deref()
            )
            .is_err()
        );
        // A client that missed the rotation publication follows the
        // later manifest straight from the embedded keys.
        let followed = verify_trusted(
            &sign(&later, &new_main).unwrap(),
            &pubhex(&main),
            &pubhex(&recovery),
            None,
        )
        .unwrap();
        assert_eq!(
            followed.rotated_to.as_deref(),
            Some(pubhex(&new_main).as_str())
        );
        // Forged proof (signed by the old main key, not recovery): rejected.
        let forged = Manifest {
            key_rotation: Some(make_rotation(pubhex(&new_main), &main)),
            ..later.clone()
        };
        assert!(
            verify_trusted(
                &sign(&forged, &new_main).unwrap(),
                &pubhex(&main),
                &pubhex(&recovery),
                None
            )
            .is_err()
        );
        // Tampering with a rotation manifest is rejected.
        let bytes = sign(&rotation, &recovery).unwrap();
        let tampered = String::from_utf8(bytes)
            .unwrap()
            .replace("\\\"sequence\\\":2", "\\\"sequence\\\":9");
        assert!(
            verify_trusted(
                tampered.as_bytes(),
                &pubhex(&main),
                &pubhex(&recovery),
                None
            )
            .is_err()
        );
    }
    #[test]
    fn device_targeting_blacklist_beta_and_pause() {
        let mut beta = release("0.4.0", 100);
        beta.channel = Channel::Beta;
        let manifest = Manifest {
            editor: vec![release("0.2.0", 100), beta],
            features: vec![FeatureRule {
                id: "history".into(),
                enabled: false,
                rollout: 100,
                min_version: None,
                max_version: None,
            }],
            device_rules: vec![
                DeviceFeatureRule {
                    device_code: "e-aaaa-bbbb".into(),
                    feature_id: "history".into(),
                    enabled: true,
                },
                DeviceFeatureRule {
                    device_code: "E-CCCC-DDDD".into(),
                    feature_id: "preview".into(),
                    enabled: false,
                },
            ],
            blacklist: vec![BlacklistEntry {
                device_code: "E-XXXX-YYYY".into(),
                note: "test".into(),
                until_ms: None,
            }],
            beta_devices: vec!["E-AAAA-BBBB".into()],
            announcements: vec![Announcement {
                id: 1,
                title: "targeted".into(),
                body: String::new(),
                level: Level::Info,
                published_at_ms: 1,
                expires_at_ms: None,
                min_version: None,
                max_version: None,
                link_name: None,
                link_url: None,
                device_codes: vec!["E-AAAA-BBBB".into()],
            }],
            remote_config: vec![ConfigEntry {
                key: "require_activation".into(),
                value: "true".into(),
            }],
            ..Manifest::default()
        };
        let v = Version::new(0, 1, 0);
        // Beta device sees the beta release; others only stable.
        assert_eq!(
            manifest
                .update_for_device(Product::Editor, &v, "id", &[], "E-AAAA-BBBB")
                .unwrap()
                .version,
            Version::new(0, 4, 0)
        );
        assert_eq!(
            manifest
                .update_for_device(Product::Editor, &v, "id", &[], "E-CCCC-DDDD")
                .unwrap()
                .version,
            Version::new(0, 2, 0)
        );
        // Blacklisted device (typed without dashes) gets nothing.
        assert!(
            manifest
                .update_for_device(Product::Editor, &v, "id", &[], "EXXXXYYYY")
                .is_none()
        );
        // Emergency pause blocks everyone.
        let paused = Manifest {
            updates_paused: true,
            ..manifest.clone()
        };
        assert!(
            paused
                .update_for_device(Product::Editor, &v, "id", &[], "E-AAAA-BBBB")
                .is_none()
        );
        // Device rules force on/off, case/dash-insensitive.
        assert!(manifest.feature_enabled_for("history", &v, "id", "EAAAABBBB"));
        assert!(!manifest.feature_enabled_for("history", &v, "id", "E-CCCC-DDDD"));
        assert!(!manifest.feature_enabled_for("preview", &v, "id", "E-CCCC-DDDD"));
        assert!(manifest.feature_enabled_for("preview", &v, "id", "E-AAAA-BBBB"));
        // Targeted announcement only for its device.
        assert_eq!(
            manifest
                .announcements_for_device(&v, 10, "E-AAAA-BBBB")
                .len(),
            1
        );
        assert!(
            manifest
                .announcements_for_device(&v, 10, "E-CCCC-DDDD")
                .is_empty()
        );
        assert!(manifest.announcements_for(&v, 10).is_empty());
        assert!(manifest.config_bool("require_activation"));
        // Old manifests without the new fields still parse, and a
        // default manifest serializes without them.
        let old: Manifest = serde_json::from_str(
            r#"{"schema":1,"sequence":1,"editor":[],"admin":[],"features":[],"announcements":[]}"#,
        )
        .unwrap();
        assert!(!old.updates_paused && old.server.is_none());
        let text = serde_json::to_string(&Manifest::default()).unwrap();
        assert!(!text.contains("updates_paused"), "{text}");
        assert!(!text.contains("device_rules"), "{text}");
    }
}
