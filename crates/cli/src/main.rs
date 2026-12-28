//! EIRVAN 命令行入口：在原生 UI 定版前，先让核心引擎能被真实使用和验证。
//!
//! 用法：
//!   eirvan init <目录> [工作空间名]
//!   eirvan -w <目录> new <标题> [正文...]
//!   eirvan -w <目录> list
//!   eirvan -w <目录> show <标题或ID>
//!   eirvan -w <目录> search <关键词>
//!   eirvan -w <目录> trash <标题或ID>
//!   eirvan -w <目录> restore <ID>
//! 不带 -w 时读环境变量 EIRVAN_WORKSPACE，再没有则用当前目录。

use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

use eirvan_domain::ObjectId;
use eirvan_workspace::Workspace;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("错误：{msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut workspace_path: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg == "-w" || arg == "--workspace" {
            workspace_path = it.next().map(PathBuf::from);
            if workspace_path.is_none() {
                return Err("-w 后面要跟工作空间目录".into());
            }
        } else {
            rest.push(arg);
            rest.extend(it.by_ref());
            break;
        }
    }
    let (cmd, params) = rest.split_first().ok_or_else(|| usage().to_owned())?;
    if matches!(cmd.as_str(), "--help" | "-h" | "help") {
        println!("{}", usage());
        return Ok(());
    }
    match cmd.as_str() {
        "init" => {
            let path = params.first().ok_or("用法：eirvan init <目录> [名称]")?;
            let name = params.get(1).map(String::as_str).unwrap_or("我的工作空间");
            let ws = Workspace::create(path, name).map_err(|e| e.to_string())?;
            println!(
                "工作空间「{}」已就绪：{}（{} 篇文档）",
                ws.meta().name,
                ws.root().display(),
                ws.list_documents().len()
            );
            Ok(())
        }
        "new"
        | "list"
        | "show"
        | "search"
        | "trash"
        | "restore"
        | "links"
        | "backlinks"
        | "unresolved"
        | "edit"
        | "history"
        | "show-version"
        | "restore-version"
        | "milestone"
        | "import"
        | "assets"
        | "orphans"
        | "tags"
        | "tag"
        | "rename-tag"
        | "backup"
        | "outline"
        | "today"
        | "stats"
        | "export"
        | "rename"
        | "templates"
        | "new-from"
        | "replace"
        | "graph"
        | "import-dir"
        | "legacy-import"
        | "legacy-undo"
        | "legacy-notes"
        | "legacy-refs"
        | "dup"
        | "tasks"
        | "export-all"
        | "export-tag"
        | "clean-orphans"
        | "empty-trash"
        | "diff"
        | "week"
        | "export-txt"
        | "export-favorites"
        | "tag-stats"
        | "restore-all"
        | "orphan-docs"
        | "hot"
        | "weekly"
        | "merge"
        | "split"
        | "month"
        | "duplicates"
        | "broken-refs"
        | "empty-docs"
        | "doctor"
        | "export-tasks"
        | "plugins"
        | "plugin-toggle"
        | "plugin-sample"
        | "plugin-commands"
        | "plugin-permissions"
        | "plugin-uninstall"
        | "announcements"
        | "announcements-read"
        | "announcement-sample"
        | "check-update"
        | "about"
        | "code-blocks"
        | "code-stats"
        | "portable-manifest"
        | "portable-zip" => {
            let root = workspace_path
                .or_else(|| std::env::var_os("EIRVAN_WORKSPACE").map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from("."));
            let mut ws = Workspace::open(&root).map_err(|e| e.to_string())?;
            match cmd.as_str() {
                "new" => {
                    let title = params.first().ok_or("用法：eirvan new <标题> [正文...]")?;
                    let content = if params.len() > 1 {
                        params[1..].join(" ")
                    } else {
                        format!("# {title}\n")
                    };
                    let id = ws
                        .create_document(title, &content)
                        .map_err(|e| e.to_string())?;
                    println!("已创建《{title}》 {id}");
                }
                "list" => {
                    for doc in ws.list_documents() {
                        println!("{}  {}", doc.object_id, doc.display_name);
                    }
                }
                "show" => {
                    let id = find(&ws, params.first().ok_or("用法：eirvan show <标题或ID>")?)?;
                    print!("{}", ws.read_document(id).map_err(|e| e.to_string())?);
                }
                "search" => {
                    let q = params.first().ok_or("用法：eirvan search <关键词>")?;
                    let hits = ws.search(q);
                    if hits.is_empty() {
                        println!("没有找到包含「{q}」的文档");
                    }
                    for hit in hits {
                        println!(
                            "{}  {}（正文命中 {} 次）",
                            hit.object_id, hit.display_name, hit.matches
                        );
                    }
                }
                "trash" => {
                    let id = find(&ws, params.first().ok_or("用法：eirvan trash <标题或ID>")?)?;
                    ws.trash_document(id).map_err(|e| e.to_string())?;
                    println!("已移入回收站 {id}（可用 restore 恢复）");
                }
                "restore" => {
                    let key = params.first().ok_or("用法：eirvan restore <ID>")?;
                    let id = ObjectId::from_str(key)
                        .map_err(|_| format!("restore 需要完整的文档 ID，收到的是 {key}"))?;
                    ws.restore_document(id).map_err(|e| e.to_string())?;
                    println!("已恢复 {id}");
                }
                "links" => {
                    let id = find(&ws, params.first().ok_or("用法：eirvan links <标题或ID>")?)?;
                    for r in ws.outgoing_links(id).map_err(|e| e.to_string())? {
                        match r.target_id {
                            Some(t) => println!("{} -> {}", r.link.raw, t),
                            None if r.candidates.len() > 1 => {
                                println!("{} -> 同名 {} 篇，待消歧", r.link.raw, r.candidates.len())
                            }
                            None => println!("{} -> 未解析（目标不存在）", r.link.raw),
                        }
                    }
                }
                "backlinks" => {
                    let id = find(
                        &ws,
                        params.first().ok_or("用法：eirvan backlinks <标题或ID>")?,
                    )?;
                    let back = ws.backlinks(id).map_err(|e| e.to_string())?;
                    if back.is_empty() {
                        println!("还没有文档链接到它");
                    }
                    for b in back {
                        println!("{}  《{}》 {}", b.source_id, b.source_name, b.link.raw);
                    }
                }
                "unresolved" => {
                    let list = ws.unresolved_links();
                    if list.is_empty() {
                        println!("没有未解析的双链");
                    }
                    for (_id, name, r) in list {
                        println!(
                            "《{name}》 {}（{}）",
                            r.link.raw,
                            if r.candidates.len() > 1 {
                                "同名歧义"
                            } else {
                                "目标不存在"
                            }
                        );
                    }
                }
                "edit" => {
                    let id = find(
                        &ws,
                        params
                            .first()
                            .ok_or("用法：eirvan edit <标题或ID> <新正文...>")?,
                    )?;
                    if params.len() < 2 {
                        return Err("用法：eirvan edit <标题或ID> <新正文...>".into());
                    }
                    ws.save_document(id, &params[1..].join(" "))
                        .map_err(|e| e.to_string())?;
                    println!("已保存，旧版已进时光机（history 可查看）");
                }
                "history" => {
                    let id = find(
                        &ws,
                        params.first().ok_or("用法：eirvan history <标题或ID>")?,
                    )?;
                    for v in ws.history(id).map_err(|e| e.to_string())? {
                        match &v.tag {
                            Some(tag) => println!("{}  {} 字节  里程碑：{tag}", v.ts, v.size),
                            None => println!("{}  {} 字节", v.ts, v.size),
                        }
                    }
                }
                "show-version" => {
                    let id = find(
                        &ws,
                        params
                            .first()
                            .ok_or("用法：eirvan show-version <标题或ID> <版本时间戳>")?,
                    )?;
                    let ts: u64 = params
                        .get(1)
                        .and_then(|t| t.parse().ok())
                        .ok_or("版本时间戳要是 history 里列出的数字")?;
                    print!("{}", ws.read_version(id, ts).map_err(|e| e.to_string())?);
                }
                "restore-version" => {
                    let id = find(
                        &ws,
                        params
                            .first()
                            .ok_or("用法：eirvan restore-version <标题或ID> <版本时间戳>")?,
                    )?;
                    let ts: u64 = params
                        .get(1)
                        .and_then(|t| t.parse().ok())
                        .ok_or("版本时间戳要是 history 里列出的数字")?;
                    ws.restore_version(id, ts).map_err(|e| e.to_string())?;
                    println!("已恢复到版本 {ts}（恢复前的内容也留了版本，可再恢复回去）");
                }
                "milestone" => {
                    let id = find(
                        &ws,
                        params
                            .first()
                            .ok_or("用法：eirvan milestone <标题或ID> <标签>")?,
                    )?;
                    let tag = params
                        .get(1)
                        .ok_or("用法：eirvan milestone <标题或ID> <标签>")?;
                    ws.milestone(id, tag).map_err(|e| e.to_string())?;
                    println!("已标记里程碑「{tag}」");
                }
                "import" => {
                    let path = params.first().ok_or("用法：eirvan import <文件路径>")?;
                    let r = ws
                        .import_asset(std::path::Path::new(path))
                        .map_err(|e| e.to_string())?;
                    if r.deduplicated {
                        println!(
                            "内容已存在，复用已有资源 {}（{}）",
                            r.object_id, r.relative_path
                        );
                    } else {
                        println!("已导入 {} -> {}", r.object_id, r.relative_path);
                    }
                }
                "assets" => {
                    for a in ws.list_assets() {
                        println!(
                            "{}  {}  {}（{} 字节）",
                            a.object_id,
                            a.display_name,
                            a.relative_path,
                            a.file_size.unwrap_or(0)
                        );
                    }
                }
                "orphans" => {
                    let list = ws.orphan_assets();
                    if list.is_empty() {
                        println!("没有孤立资源");
                    }
                    for a in list {
                        println!("{}  {}  {}", a.object_id, a.display_name, a.relative_path);
                    }
                }
                "tags" => {
                    let list = ws.all_tags();
                    if list.is_empty() {
                        println!("还没有标签（正文里写 #标签 即可）");
                    }
                    for (tag, count) in list {
                        println!("#{tag}  {count} 篇");
                    }
                }
                "tag" => {
                    let tag = params.first().ok_or("用法：eirvan tag <标签>")?;
                    let ids = ws.documents_with_tag(tag, true);
                    if ids.is_empty() {
                        println!("没有带 #{tag} 的文档");
                    }
                    for doc in ws.list_documents() {
                        if ids.contains(&doc.object_id) {
                            println!("{}  {}", doc.object_id, doc.display_name);
                        }
                    }
                }
                "rename-tag" => {
                    let old = params.first().ok_or("用法：eirvan rename-tag <旧标签> <新标签>\n  eirvan -w <目录> backup <备份目录>\n  eirvan verify-backup <备份目录>\n  eirvan legacy-scan <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-import <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-undo [导入报告JSON]（缺省撤销最近一次）\n  eirvan -w <目录> legacy-notes / legacy-refs（查看已转换便条与参考资料）\n  eirvan restore-backup <备份目录> <目标目录>\n  eirvan -w <目录> outline <标题或ID>\n  eirvan -w <目录> today [YYYY-MM-DD]
  eirvan -w <目录> stats / week / month / doctor
  eirvan -w <目录> export <文档> / export-all / export-tag <标签> / export-favorites / export-txt <文档> / export-tasks
  eirvan -w <目录> rename <文档> <新标题> / dup <文档> / merge <甲> <乙> / split <文档>
  eirvan -w <目录> templates / new-from <模板> [标题] / replace <查找> <替换> [--yes]
  eirvan -w <目录> graph / import-dir <文件夹> / tasks / diff <文档>
  eirvan -w <目录> clean-orphans / empty-trash [--yes] / restore-all
  eirvan -w <目录> tag-stats / orphan-docs / hot / weekly
  eirvan -w <目录> duplicates / broken-refs / empty-docs [--trash]
  eirvan -w <目录> rename-tag <旧> <新> [--preview]\n  eirvan -w <目录> plugins / plugin-toggle <插件ID> / plugin-sample\n  eirvan -w <目录> plugin-commands / plugin-permissions / plugin-uninstall <插件ID>\n  eirvan -w <目录> announcements / announcements-read / announcement-sample\n  eirvan -w <目录> check-update / about / code-stats / portable-manifest / portable-zip\n  eirvan -w <目录> code-blocks <文档>")?;
                    let new = params.get(1).ok_or("用法：eirvan rename-tag <旧标签> <新标签>\n  eirvan -w <目录> backup <备份目录>\n  eirvan verify-backup <备份目录>\n  eirvan legacy-scan <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-import <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-undo [导入报告JSON]（缺省撤销最近一次）\n  eirvan -w <目录> legacy-notes / legacy-refs（查看已转换便条与参考资料）\n  eirvan restore-backup <备份目录> <目标目录>\n  eirvan -w <目录> outline <标题或ID>\n  eirvan -w <目录> today [YYYY-MM-DD]
  eirvan -w <目录> stats / week / month / doctor
  eirvan -w <目录> export <文档> / export-all / export-tag <标签> / export-favorites / export-txt <文档> / export-tasks
  eirvan -w <目录> rename <文档> <新标题> / dup <文档> / merge <甲> <乙> / split <文档>
  eirvan -w <目录> templates / new-from <模板> [标题] / replace <查找> <替换> [--yes]
  eirvan -w <目录> graph / import-dir <文件夹> / tasks / diff <文档>
  eirvan -w <目录> clean-orphans / empty-trash [--yes] / restore-all
  eirvan -w <目录> tag-stats / orphan-docs / hot / weekly
  eirvan -w <目录> duplicates / broken-refs / empty-docs [--trash]
  eirvan -w <目录> rename-tag <旧> <新> [--preview]\n  eirvan -w <目录> plugins / plugin-toggle <插件ID> / plugin-sample\n  eirvan -w <目录> plugin-commands / plugin-permissions / plugin-uninstall <插件ID>\n  eirvan -w <目录> announcements / announcements-read / announcement-sample\n  eirvan -w <目录> check-update / about / code-stats / portable-manifest / portable-zip\n  eirvan -w <目录> code-blocks <文档>")?;
                    if params.iter().any(|p| p == "--preview") {
                        let n = ws.documents_with_tag(old, true).len();
                        println!("预览：将改动 {n} 篇（未执行）");
                    } else {
                        let changed = ws.rename_tag(old, new).map_err(|e| e.to_string())?;
                        println!("已把 #{old} 改为 #{new}，改动 {changed} 篇（旧版在时光机里）");
                    }
                }
                "backup" => {
                    let dest = params.first().ok_or("用法：eirvan backup <备份目录>")?;
                    let report = ws
                        .backup_to(std::path::Path::new(dest))
                        .map_err(|e| e.to_string())?;
                    println!(
                        "备份完成并校验通过：{}（{} 个文件，{} 字节）",
                        report.path.display(),
                        report.files,
                        report.bytes
                    );
                }
                "outline" => {
                    let key = params.first().ok_or(
                        "用法：eirvan outline <标题或ID>\n  eirvan -w <目录> today [YYYY-MM-DD]
  eirvan -w <目录> stats / week / month / doctor
  eirvan -w <目录> export <文档> / export-all / export-tag <标签> / export-favorites / export-txt <文档> / export-tasks
  eirvan -w <目录> rename <文档> <新标题> / dup <文档> / merge <甲> <乙> / split <文档>
  eirvan -w <目录> templates / new-from <模板> [标题] / replace <查找> <替换> [--yes]
  eirvan -w <目录> graph / import-dir <文件夹> / tasks / diff <文档>
  eirvan -w <目录> clean-orphans / empty-trash [--yes] / restore-all
  eirvan -w <目录> tag-stats / orphan-docs / hot / weekly
  eirvan -w <目录> duplicates / broken-refs / empty-docs [--trash]
  eirvan -w <目录> rename-tag <旧> <新> [--preview]\n  eirvan -w <目录> plugins / plugin-toggle <插件ID> / plugin-sample\n  eirvan -w <目录> plugin-commands / plugin-permissions / plugin-uninstall <插件ID>\n  eirvan -w <目录> announcements / announcements-read / announcement-sample\n  eirvan -w <目录> check-update / about / code-stats / portable-manifest / portable-zip\n  eirvan -w <目录> code-blocks <文档>",
                    )?;
                    let id = find(&ws, key)?;
                    for h in ws.document_outline(id).map_err(|e| e.to_string())? {
                        println!(
                            "{}{}  (第 {} 行)",
                            "  ".repeat((h.level - 1) as usize),
                            h.text,
                            h.line
                        );
                    }
                }
                "today" => {
                    let date = params
                        .first()
                        .cloned()
                        .unwrap_or_else(eirvan_workspace::today_beijing);
                    let id = ws.open_or_create_daily(&date).map_err(|e| e.to_string())?;
                    println!("{id}  {date} 每日笔记已就绪");
                    println!("{}", ws.read_document(id).map_err(|e| e.to_string())?);
                }
                "empty-trash" => {
                    if !params.iter().any(|p| p == "--yes") {
                        println!(
                            "回收站有 {} 项。确认清空（不可恢复）请加 --yes",
                            ws.trash_count()
                        );
                    } else {
                        let n = ws.empty_trash().map_err(|e| e.to_string())?;
                        println!("回收站已清空，删除 {n} 项");
                    }
                }
                "clean-orphans" => {
                    let n = ws.trash_orphan_assets().map_err(|e| e.to_string())?;
                    println!("已清理 {n} 个未引用资源到回收站");
                }
                "doctor" => print!("{}", ws.doctor_report()),
                "about" => println!("{}", ws.about_report()),
                "portable-zip" => match ws.portable_zip() {
                    Ok((path, n)) => println!("便携包已打包 {n} 个文件：{}", path.display()),
                    Err(e) => return Err(e.to_string()),
                },
                "portable-manifest" => match ws.portable_manifest() {
                    Ok((path, count)) => {
                        println!("便携包清单已生成（{count} 个文件）：{}", path.display())
                    }
                    Err(e) => println!("生成失败：{e}"),
                },
                "code-stats" => {
                    let stats = ws.code_stats();
                    if stats.is_empty() {
                        println!("全空间没有代码块");
                    }
                    for (lang, blocks, lines) in stats {
                        println!("{lang}：{blocks} 块，共 {lines} 行");
                    }
                }
                "code-blocks" => {
                    let key = params.first().map(String::as_str).unwrap_or("");
                    match find(&ws, key) {
                        Ok(id) => {
                            let blocks = ws.code_blocks(id).unwrap_or_default();
                            if blocks.is_empty() {
                                println!("这篇文档没有代码块");
                            }
                            for (lang, start, lines, first) in blocks {
                                println!(
                                    "[{}] 第{start}行起 {lines} 行：{first}",
                                    if lang.is_empty() { "无语言" } else { &lang }
                                );
                            }
                        }
                        Err(e) => println!("{e}"),
                    }
                }
                "check-update" => {
                    let u = ws.check_update();
                    println!("当前版本 {}", u.current);
                    if !u.error.is_empty() {
                        println!("{}", u.error);
                    } else if u.has_update {
                        println!("有新版本 {}：{}", u.latest, u.notes);
                        if !u.download_url.is_empty() {
                            println!("下载：{}", u.download_url);
                        }
                    } else {
                        println!("已是最新版本（清单版本 {}）", u.latest);
                    }
                }
                "announcement-sample" => match ws.create_sample_announcement() {
                    Ok(path) => println!("示例公告已生成：{}", path.display()),
                    Err(e) => println!("{e}"),
                },
                "announcements-read" => {
                    let n = ws.mark_announcements_read().map_err(|e| e.to_string())?;
                    println!("已标记 {n} 条公告为已读");
                }
                "announcements" => {
                    let anns = ws.list_announcements();
                    if anns.is_empty() {
                        println!("没有公告（把公告 JSON 放进工作空间 Announcements/ 文件夹）");
                    }
                    for a in anns {
                        println!(
                            "{}[{}][{}] {}（{} rev{}）{}",
                            format!(
                                "{}{}",
                                if a.read { "" } else { "[未读]" },
                                match a.signed {
                                    Some(true) => "[签名已验证]",
                                    Some(false) => "[签名未验证]",
                                    None => "",
                                }
                            ),
                            a.severity,
                            a.category,
                            a.title,
                            a.id,
                            a.revision,
                            if a.summary.is_empty() {
                                String::new()
                            } else {
                                format!(" — {}", a.summary)
                            }
                        );
                    }
                }
                "plugin-uninstall" => {
                    let id = params
                        .first()
                        .ok_or("用法：eirvan plugin-uninstall <插件ID>")?;
                    match ws.uninstall_plugin(id) {
                        Ok(dest) => println!("插件 {id} 已卸载，移入 {}", dest.display()),
                        Err(e) => println!("{e}"),
                    }
                }
                "plugin-permissions" => {
                    let perms = ws.plugin_permissions();
                    if perms.is_empty() {
                        println!("没有已启用插件声明权限");
                    }
                    for (perm, pid, pname) in perms {
                        println!("{perm}  ← {pname}（{pid}）");
                    }
                }
                "plugin-commands" => {
                    let cmds = ws.plugin_commands();
                    if cmds.is_empty() {
                        println!("没有已注册的插件命令（需要已启用且验证通过的插件）");
                    }
                    for (cmd, pid, pname) in cmds {
                        println!("{cmd}  ← {pname}（{pid}）");
                    }
                }
                "plugin-sample" => match ws.create_sample_plugin() {
                    Ok(dir) => println!("示例插件已生成：{}", dir.display()),
                    Err(e) => println!("{e}"),
                },
                "plugin-toggle" => {
                    let id = params
                        .first()
                        .ok_or("用法：eirvan plugin-toggle <插件ID>")?;
                    let cur = ws.list_plugins().into_iter().find(|p| &p.id == id);
                    match cur {
                        Some(p) if p.valid => {
                            let now = ws
                                .set_plugin_enabled(id, !p.enabled)
                                .map_err(|e| e.to_string())?;
                            println!("插件 {id} 已{}", if now { "启用" } else { "禁用" });
                        }
                        Some(_) => println!("插件 {id} 未通过验证，不能启用"),
                        None => println!("找不到插件 {id}"),
                    }
                }
                "plugins" => {
                    let list = ws.list_plugins();
                    if list.is_empty() {
                        println!("没有插件（把插件放进工作空间 Plugins/ 文件夹）");
                    }
                    for p in list {
                        if p.valid {
                            println!(
                                "{} {} v{} 作者 {} {} 权限 [{}] 命令 [{}]",
                                p.id,
                                p.name,
                                p.version,
                                p.author,
                                if p.enabled {
                                    "[已启用]"
                                } else {
                                    "[已禁用]"
                                },
                                p.permissions.join(","),
                                p.commands.join(",")
                            );
                        } else {
                            println!("{}（{}）未通过验证：{}", p.name, p.folder, p.error);
                        }
                    }
                }
                "export-tasks" => {
                    let (n, path) = ws.export_open_tasks().map_err(|e| e.to_string())?;
                    println!("已导出未完成待办 {n} 项到 {}", path.display());
                }
                "duplicates" => {
                    for group in ws.duplicate_documents() {
                        println!("{}", group.join(" = "));
                    }
                }
                "broken-refs" => {
                    for (doc, target) in ws.broken_asset_refs() {
                        println!("{doc}\t{target}");
                    }
                }
                "empty-docs" => {
                    if params.iter().any(|p| p == "--trash") {
                        println!(
                            "已移入回收站 {} 篇",
                            ws.trash_empty_documents().map_err(|e| e.to_string())?
                        );
                    } else {
                        for name in ws.empty_documents() {
                            println!("{name}");
                        }
                    }
                }
                "merge" => {
                    let a = find(&ws, params.first().ok_or("用法：merge <甲> <乙>")?)?;
                    let b = find(&ws, params.get(1).ok_or("用法：merge <甲> <乙>")?)?;
                    println!("{}", ws.merge_documents(a, b).map_err(|e| e.to_string())?);
                }
                "split" => {
                    let id = find(&ws, params.first().ok_or("用法：split <标题或ID>")?)?;
                    let parts = ws.split_by_headings(id).map_err(|e| e.to_string())?;
                    println!("已拆出 {} 篇", parts.len());
                }
                "month" => {
                    println!("最近 30 天净增 {} 字", ws.written_since_days(29));
                    println!("连续写作 {} 天", ws.writing_streak_days());
                }
                "orphan-docs" => {
                    for name in ws.orphan_documents() {
                        println!("{name}");
                    }
                }
                "hot" => {
                    for (name, n) in ws.hot_documents(20) {
                        println!("{name}\t入链 {n}");
                    }
                }
                "weekly" => {
                    let id = ws.create_weekly_review().map_err(|e| e.to_string())?;
                    println!("{id}");
                }
                "export-favorites" => {
                    let (n, dir) = ws.export_favorites_html().map_err(|e| e.to_string())?;
                    println!("已导出收藏 {n} 篇到 {}", dir.display());
                }
                "tag-stats" => {
                    let mut tags = ws.all_tags();
                    tags.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                    for (tag, n) in tags {
                        println!("#{tag}\t{n} 篇");
                    }
                }
                "restore-all" => {
                    println!(
                        "已恢复 {} 篇",
                        ws.restore_all_trashed().map_err(|e| e.to_string())?
                    );
                }
                "week" => {
                    println!("今日净增 {} 字", ws.written_today_chars());
                    println!("最近 7 天净增 {} 字", ws.written_since_days(6));
                    println!("连续写作 {} 天", ws.writing_streak_days());
                }
                "export-txt" => {
                    let key = params.first().ok_or("用法：export-txt <标题或ID>")?;
                    let id = find(&ws, key)?;
                    println!(
                        "{}",
                        ws.export_txt(id).map_err(|e| e.to_string())?.display()
                    );
                }
                "diff" => {
                    let key = params.first().ok_or("用法：diff <标题或ID>")?;
                    let id = find(&ws, key)?;
                    match ws.diff_with_previous(id).map_err(|e| e.to_string())? {
                        Some(d) => println!("{d}"),
                        None => println!("还没有上一版可对比"),
                    }
                }
                "export-tag" => {
                    let tag = params.first().ok_or("用法：export-tag <标签>")?;
                    let (n, path) = ws.export_tag_html(tag).map_err(|e| e.to_string())?;
                    println!("已导出 {n} 篇到 {}", path.display());
                }
                "export-all" => {
                    let (n, path) = ws.export_all_html().map_err(|e| e.to_string())?;
                    println!("已导出 {n} 篇，目录页 {}", path.display());
                }
                "tasks" => {
                    for (_, name, line, text, done) in ws.all_tasks() {
                        println!(
                            "{} {}（{} 第{}行）",
                            if done { "[x]" } else { "[ ]" },
                            text,
                            name,
                            line + 1
                        );
                    }
                }
                "dup" => {
                    let key = params.first().ok_or("用法：eirvan dup <标题或ID>")?;
                    let id = find(&ws, key)?;
                    let new_id = ws.duplicate_document(id).map_err(|e| e.to_string())?;
                    println!("{new_id}  已复制");
                }
                "import-dir" => {
                    let dir = params.first().ok_or("用法：eirvan import-dir <文件夹>")?;
                    let (imported, skipped) = ws
                        .import_markdown_dir(std::path::Path::new(dir))
                        .map_err(|e| e.to_string())?;
                    println!("导入完成：新增 {imported} 篇，跳过 {skipped} 篇");
                }
                "legacy-import" => {
                    let dir = params.first().ok_or(
                        "用法：eirvan -w <目录> legacy-import <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-undo [导入报告JSON]（缺省撤销最近一次）\n  eirvan -w <目录> legacy-notes / legacy-refs（查看已转换便条与参考资料）",
                    )?;
                    let scan = eirvan_workspace::scan_legacy_workspace(std::path::Path::new(dir))
                        .map_err(|e| e.to_string())?;
                    let report = ws.import_legacy(&scan).map_err(|e| e.to_string())?;
                    print!("{}", report.render());
                }
                "legacy-undo" => {
                    let report = params.first().map(std::path::Path::new);
                    let (undone, kept) =
                        ws.undo_legacy_import(report).map_err(|e| e.to_string())?;
                    println!("已撤销旧导入 {undone} 项；{kept} 项因导入后被修改而保留");
                }
                "legacy-notes" | "legacy-refs" => {
                    print!("{}", ws.legacy_notes_report());
                }
                "graph" => {
                    let (nodes, edges) = ws.link_graph();
                    println!("{} 个节点 · {} 条链接", nodes.len(), edges.len());
                    for (a, b) in &edges {
                        println!("{} -> {}", nodes[*a].1, nodes[*b].1);
                    }
                }
                "replace" => {
                    let from = params
                        .first()
                        .ok_or("用法：eirvan replace <查找> <替换为> [--yes]")?;
                    let to = params
                        .get(1)
                        .ok_or("用法：eirvan replace <查找> <替换为> [--yes]")?;
                    let (docs, hits) = ws.preview_replace(from);
                    println!("预览：「{from}」在 {docs} 篇中共 {hits} 处");
                    if params.iter().any(|p| p == "--yes") {
                        let (docs, hits) = ws.replace_all(from, to).map_err(|e| e.to_string())?;
                        println!("已替换 {docs} 篇共 {hits} 处（旧版在时光机）");
                    } else {
                        println!("未执行；确认无误后加 --yes 再运行");
                    }
                }
                "templates" => {
                    for (name, _) in ws.list_templates() {
                        println!("{name}");
                    }
                }
                "new-from" => {
                    let tpl = params
                        .first()
                        .ok_or("用法：eirvan new-from <模板名> [标题]")?;
                    let title = params.get(1).map(String::as_str).unwrap_or("");
                    let id = ws
                        .create_from_template(tpl, title)
                        .map_err(|e| e.to_string())?;
                    println!("{id}  已按模板《{tpl}》新建");
                }
                "rename" => {
                    let key = params
                        .first()
                        .ok_or("用法：eirvan rename <标题或ID> <新标题>")?;
                    let new_title = params
                        .get(1)
                        .ok_or("用法：eirvan rename <标题或ID> <新标题>")?;
                    let id = find(&ws, key)?;
                    ws.rename_document(id, new_title)
                        .map_err(|e| e.to_string())?;
                    println!("已重命名为《{new_title}》");
                }
                "export" => {
                    let key = params.first().ok_or("用法：eirvan export <标题或ID>")?;
                    let id = find(&ws, key)?;
                    let path = ws.export_html(id).map_err(|e| e.to_string())?;
                    println!("已导出：{}", path.display());
                }
                "stats" => {
                    println!(
                        "今日净增 {} 字 · 连续写作 {} 天",
                        ws.written_today_chars(),
                        ws.writing_streak_days()
                    );
                    let (docs, assets, total) = ws.workspace_stats();
                    println!("{docs} 篇文档 · {assets} 个资源 · 共 {total} 字");
                }
                _ => unreachable!(),
            }
            Ok(())
        }
        "legacy-scan" => {
            let dir = params
                .first()
                .ok_or("用法：eirvan legacy-scan <旧 Flowriter 工作空间目录>")?;
            let report = eirvan_workspace::scan_legacy_workspace(std::path::Path::new(dir))
                .map_err(|e| e.to_string())?;
            print!("{}", report.render());
            Ok(())
        }
        "verify-backup" => {
            let dir = params
                .first()
                .ok_or("用法：eirvan verify-backup <备份目录>")?;
            let report = eirvan_workspace::verify_backup(std::path::Path::new(dir))
                .map_err(|e| e.to_string())?;
            if report.valid {
                println!("备份完整有效：校验了 {} 个文件", report.files_checked);
                Ok(())
            } else {
                Err(format!("备份损坏：{}", report.issues.join("；")))
            }
        }
        "restore-backup" => {
            let dir = params.first().ok_or("用法：eirvan restore-backup <备份目录> <目标目录>\n  eirvan -w <目录> outline <标题或ID>\n  eirvan -w <目录> today [YYYY-MM-DD]
  eirvan -w <目录> stats / week / month / doctor
  eirvan -w <目录> export <文档> / export-all / export-tag <标签> / export-favorites / export-txt <文档> / export-tasks
  eirvan -w <目录> rename <文档> <新标题> / dup <文档> / merge <甲> <乙> / split <文档>
  eirvan -w <目录> templates / new-from <模板> [标题] / replace <查找> <替换> [--yes]
  eirvan -w <目录> graph / import-dir <文件夹> / tasks / diff <文档>
  eirvan -w <目录> clean-orphans / empty-trash [--yes] / restore-all
  eirvan -w <目录> tag-stats / orphan-docs / hot / weekly
  eirvan -w <目录> duplicates / broken-refs / empty-docs [--trash]
  eirvan -w <目录> rename-tag <旧> <新> [--preview]\n  eirvan -w <目录> plugins / plugin-toggle <插件ID> / plugin-sample\n  eirvan -w <目录> plugin-commands / plugin-permissions / plugin-uninstall <插件ID>\n  eirvan -w <目录> announcements / announcements-read / announcement-sample\n  eirvan -w <目录> check-update / about / code-stats / portable-manifest / portable-zip\n  eirvan -w <目录> code-blocks <文档>")?;
            let target = params.get(1).ok_or("用法：eirvan restore-backup <备份目录> <目标目录>\n  eirvan -w <目录> outline <标题或ID>\n  eirvan -w <目录> today [YYYY-MM-DD]
  eirvan -w <目录> stats / week / month / doctor
  eirvan -w <目录> export <文档> / export-all / export-tag <标签> / export-favorites / export-txt <文档> / export-tasks
  eirvan -w <目录> rename <文档> <新标题> / dup <文档> / merge <甲> <乙> / split <文档>
  eirvan -w <目录> templates / new-from <模板> [标题] / replace <查找> <替换> [--yes]
  eirvan -w <目录> graph / import-dir <文件夹> / tasks / diff <文档>
  eirvan -w <目录> clean-orphans / empty-trash [--yes] / restore-all
  eirvan -w <目录> tag-stats / orphan-docs / hot / weekly
  eirvan -w <目录> duplicates / broken-refs / empty-docs [--trash]
  eirvan -w <目录> rename-tag <旧> <新> [--preview]\n  eirvan -w <目录> plugins / plugin-toggle <插件ID> / plugin-sample\n  eirvan -w <目录> plugin-commands / plugin-permissions / plugin-uninstall <插件ID>\n  eirvan -w <目录> announcements / announcements-read / announcement-sample\n  eirvan -w <目录> check-update / about / code-stats / portable-manifest / portable-zip\n  eirvan -w <目录> code-blocks <文档>")?;
            let report = eirvan_workspace::restore_backup(
                std::path::Path::new(dir),
                std::path::Path::new(target),
            )
            .map_err(|e| e.to_string())?;
            println!(
                "恢复完成：{}（{} 个文件，{} 字节）",
                report.path.display(),
                report.files,
                report.bytes
            );
            Ok(())
        }
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            Ok(())
        }
        other => Err(format!("未知命令 {other}\n{}", usage())),
    }
}

/// 按完整 ID 或精确标题找文档。
fn find(ws: &Workspace, key: &str) -> Result<ObjectId, String> {
    if let Ok(id) = ObjectId::from_str(key) {
        return Ok(id);
    }
    ws.list_documents()
        .iter()
        .find(|d| d.display_name == key)
        .map(|d| d.object_id)
        .ok_or_else(|| format!("找不到文档《{key}》，先用 list 看看有哪些"))
}

fn usage() -> &'static str {
    "用法：\n  eirvan init <目录> [工作空间名]\n  eirvan -w <目录> new <标题> [正文...]\n  eirvan -w <目录> list\n  eirvan -w <目录> show <标题或ID>\n  eirvan -w <目录> search <关键词>\n  eirvan -w <目录> trash <标题或ID>\n  eirvan -w <目录> restore <ID>\n  eirvan -w <目录> links <标题或ID>\n  eirvan -w <目录> backlinks <标题或ID>\n  eirvan -w <目录> unresolved\n  eirvan -w <目录> edit <标题或ID> <新正文...>\n  eirvan -w <目录> history <标题或ID>\n  eirvan -w <目录> show-version <标题或ID> <版本时间戳>\n  eirvan -w <目录> restore-version <标题或ID> <版本时间戳>\n  eirvan -w <目录> milestone <标题或ID> <标签>\n  eirvan -w <目录> import <文件路径>\n  eirvan -w <目录> assets\n  eirvan -w <目录> orphans\n  eirvan -w <目录> tags\n  eirvan -w <目录> tag <标签>\n  eirvan -w <目录> rename-tag <旧标签> <新标签>\n  eirvan -w <目录> backup <备份目录>\n  eirvan verify-backup <备份目录>\n  eirvan legacy-scan <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-import <旧 Flowriter 工作空间目录>\n  eirvan -w <目录> legacy-undo [导入报告JSON]（缺省撤销最近一次）\n  eirvan -w <目录> legacy-notes / legacy-refs（查看已转换便条与参考资料）\n  eirvan restore-backup <备份目录> <目标目录>\n  eirvan -w <目录> outline <标题或ID>\n  eirvan -w <目录> today [YYYY-MM-DD]
  eirvan -w <目录> stats / week / month / doctor
  eirvan -w <目录> export <文档> / export-all / export-tag <标签> / export-favorites / export-txt <文档> / export-tasks
  eirvan -w <目录> rename <文档> <新标题> / dup <文档> / merge <甲> <乙> / split <文档>
  eirvan -w <目录> templates / new-from <模板> [标题] / replace <查找> <替换> [--yes]
  eirvan -w <目录> graph / import-dir <文件夹> / tasks / diff <文档>
  eirvan -w <目录> clean-orphans / empty-trash [--yes] / restore-all
  eirvan -w <目录> tag-stats / orphan-docs / hot / weekly
  eirvan -w <目录> duplicates / broken-refs / empty-docs [--trash]
  eirvan -w <目录> rename-tag <旧> <新> [--preview]\n  eirvan -w <目录> plugins / plugin-toggle <插件ID> / plugin-sample\n  eirvan -w <目录> plugin-commands / plugin-permissions / plugin-uninstall <插件ID>\n  eirvan -w <目录> announcements / announcements-read / announcement-sample\n  eirvan -w <目录> check-update / about / code-stats / portable-manifest / portable-zip\n  eirvan -w <目录> code-blocks <文档>"
}
