//! In-app plugin developer documentation: the user-facing version
//! of `docs/plugin-development.md` (keep the two in sync when the
//! plugin model changes), kept as data so the editor can show
//! it in a panel, copy the example manifest, and export the whole
//! document as Markdown without reading files from the repository.

use super::{Manifest, example_manifest};

/// One documentation section: (title, body). Bodies are plain text
/// with `code` spans kept literal; the panel renders them as-is and
/// [`plugin_docs_markdown`] wraps them into a Markdown document.
pub const DOC_SECTIONS: &[(&str, &str)] = &[
    (
        "插件是什么",
        "EIRVAN 插件是纯数据：一个 plugin.json 清单声明它贡献的命令、面板和导出格式，宿主用内置动作执行。插件不执行任何代码——没有脚本运行时、没有原生库加载。执行第三方代码（脚本/原生）必须先单独设计安全模型（沙箱、签名、资源限额），目前不放开。",
    ),
    (
        "五分钟做一个插件",
        "1. 新建文件夹，里面放 plugin.json（可从本页「复制示例清单」开始改）。\n2. 把 id 改成你自己的（小写字母、数字、-、_、.，最长 64），填名称、版本、作者、说明。\n3. 在 permissions 里声明要用到的全部权限，在 contributes 里写命令/面板。\n4. 在 EIRVAN 设置「插件」里点「导入插件包」，选这个 plugin.json（或打包成 zip，plugin.json 放根目录）。\n5. 导入后插件默认禁用、权限全部未授予：在设置里启用它，并逐项授予权限。\n6. 启用后命令出现在工具搜索和功能区「应用」的「插件」组，面板从设置里打开。",
    ),
    (
        "清单字段",
        "schema：清单版本，目前只能是 1。\nid：稳定标识，小写字母/数字/-/_/.，最长 64；同 id 已存在时导入会被拒绝，先删旧的。\nname：显示名称，不能为空，最长 80。\nversion：版本字符串，不能为空，最长 32（如 1.0.0）。\nauthor / description：作者与一句话说明，可省略。\npermissions：预先声明全部要用的权限；命令用到未声明权限，清单在校验阶段直接拒绝。\ncontributes.commands / contributes.panels：贡献的命令与面板，id 在插件内唯一，规则同插件 id。",
    ),
    (
        "权限模型",
        "read_document：读取当前文档文本/标题（统计、导出）。\nmodify_document：修改当前文档（插入模板、全文替换）。\ncommands：注册命令（工具搜索 + 功能区「应用」插件组）；贡献命令必须声明它。\npanels：注册面板（设置页打开的声明式面板页）；贡献面板必须声明它。\nexport_file：导出文件——只能经宿主保存对话框写用户选定的路径。\n用户只授予子集时，需要未授予权限的命令不执行。启用/授权状态存 plugins/state.json，与插件包分离，更新插件包不会悄悄扩大授权。",
    ),
    (
        "命令动作（封闭集合）",
        "word_count：显示当前文档字符/词/行数，需要 read_document。\ninsert_template：文末插入模板 text（最长 16 KiB），{{title}}、{{date}} 由宿主替换，需要 modify_document。\nreplace_all：全文替换 find（非空、最长 1 KiB）→ replace（最长 16 KiB），需要 modify_document。\nexport_text：模板 template（最长 64 KiB，{{title}}、{{content}} 由宿主替换）导出为 extension（字母数字、最长 16）文件，经保存对话框，需要 read_document + export_file。\n命令标题不能为空、最长 80；keywords 是工具搜索关键词，中英文都写上更容易搜到。",
    ),
    (
        "面板",
        "面板是声明式静态行 lines（最多 64 行）+ 该插件命令按钮，不支持标记语言或脚本。面板标题不能为空。适合放说明文字和常用命令入口。",
    ),
    (
        "打包与导入",
        "插件目录：用户数据目录 plugins/（Windows 为 %APPDATA%\\EIRVAN\\plugins\\），每个插件一个子目录，内含 plugin.json。\n导入接受 .zip（根目录含 plugin.json，可带数据文件，永不执行）或裸 plugin.json。导入先校验清单，坏包拒绝且不写任何文件；解压防路径穿越。上限：清单 256 KiB、包 8 MiB、包内 64 个文件。",
    ),
    (
        "安全边界",
        "所有插件入口（设置、功能区、工具搜索、面板按钮）走统一命令分发，先查远程功能开关 plugin：后台关掉后插件全停。\n执行时再查：插件已启用 + 命令所需权限已逐项授予。\n加密文件夹里的文档不向插件开放（即使已解锁），防明文泄露；带密码的 .van 同理不开放。\n插件不能直接碰文档对象或文件系统；导出只能写用户在对话框里选的路径。",
    ),
    (
        "发布到插件商店",
        "商店目录是一个 JSON 文档（schema 1，plugins 数组），条目含 id/名称/作者/描述/版本/权限清单，以及内嵌 manifest 或 download_url（裸 plugin.json）+ blake3 哈希和/或 signature（Ed25519 发布者签名，hex）。客户端校验目录与条目：权限清单必须与插件清单一致，少报即整目录拒绝；下载后先验哈希/签名再解析清单，两者皆无拒绝安装。装好默认禁用、零授权。发布前请确认：id 稳定不变、权限只声明真正用到的、keywords 中英文齐全、示例文档里写清每个命令做什么。",
    ),
    (
        "常见报错",
        "「插件 id 只能用小写字母、数字、-、_、.」：id 里有大写或中文，改成小写英文。\n「命令用到了未声明的权限」：把动作需要的权限补进 permissions。\n「贡献命令必须声明 commands 权限」/「贡献面板必须声明 panels 权限」：同上补声明。\n「同 id 插件已存在」：先在设置里删掉旧插件再导入新版。\n「插件包缺少 plugin.json」：zip 里 plugin.json 必须在根目录，不要套一层文件夹。\n命令点了没反应：检查插件是否启用、所需权限是否逐项授予、当前文档是否在加密文件夹/带密码 .van 里（这类文档不向插件开放）。",
    ),
];

/// The bundled example manifest as pretty JSON, ready to copy into a
/// new plugin folder and edit.
pub fn example_manifest_json() -> String {
    serde_json::to_string_pretty(&example_manifest()).unwrap_or_default()
}

/// The full developer document as Markdown (export / share).
pub fn plugin_docs_markdown() -> String {
    let mut out = String::from("# EIRVAN 插件开发说明（声明式插件）\n");
    for (title, body) in DOC_SECTIONS {
        out.push_str(&format!("\n## {title}\n\n{body}\n"));
    }
    out.push_str("\n## 示例清单 plugin.json\n\n```json\n");
    out.push_str(&example_manifest_json());
    out.push_str("\n```\n");
    out
}

/// Sanity anchor for tests and the panel: the example we hand out
/// must always parse and validate.
pub fn example_is_valid() -> bool {
    Manifest::parse(&example_manifest_json()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docs_sections_and_example() {
        assert!(DOC_SECTIONS.len() >= 8);
        let mut titles: Vec<_> = DOC_SECTIONS.iter().map(|(t, _)| *t).collect();
        titles.sort_unstable();
        titles.dedup();
        assert_eq!(titles.len(), DOC_SECTIONS.len());
        for (title, body) in DOC_SECTIONS {
            assert!(!title.is_empty() && body.len() > 40, "{title}");
        }
        assert!(example_is_valid());
        let md = plugin_docs_markdown();
        for needle in [
            "read_document",
            "export_text",
            "plugin.json",
            "eirvan.example.word-tools",
            "## 安全边界",
        ] {
            assert!(md.contains(needle), "{needle}");
        }
    }
}
