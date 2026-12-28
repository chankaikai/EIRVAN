//! B4 命令系统注册表：命令定义、注册查询、搜索、冲突检测与功能守卫。
//!
//! 菜单/工具栏/命令面板只存命令 ID，统一经注册表分发；Flowriter 135 条
//! 静态命令全部登记，已有等价实现的映射到 EIRVAN 命令，未实现的明确
//! 标记未迁移（可见、不冒充可用）。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    None,
    /// 代码执行安全开关：关闭时函数层拒绝。
    CodeExecution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplState {
    Implemented,
    NotMigrated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandDef {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub shortcut: &'static str,
    pub keywords: &'static str,
    pub guard: Guard,
    pub state: ImplState,
    /// 对应的 Flowriter 原命令 ID（等价映射时填写）。
    pub flowriter_id: Option<&'static str>,
}

const fn cmd(
    id: &'static str,
    title: &'static str,
    category: &'static str,
    shortcut: &'static str,
    keywords: &'static str,
    guard: Guard,
) -> CommandDef {
    CommandDef {
        id,
        title,
        category,
        shortcut,
        keywords,
        guard,
        state: ImplState::Implemented,
        flowriter_id: None,
    }
}

/// Flowriter 原命令登记：mapped 为空表示尚未迁移。
const fn flowriter(
    id: &'static str,
    title: &'static str,
    category: &'static str,
    shortcut: &'static str,
    mapped: &'static str,
) -> CommandDef {
    CommandDef {
        id,
        title,
        category,
        shortcut,
        keywords: "",
        guard: Guard::None,
        state: if mapped.is_empty() {
            ImplState::NotMigrated
        } else {
            ImplState::Implemented
        },
        flowriter_id: if mapped.is_empty() { None } else { Some(mapped) },
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CommandContext {
    pub code_execution_enabled: bool,
}

#[derive(Debug, Default)]
pub struct CommandRegistry {
    defs: Vec<CommandDef>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册命令；ID 重复返回错误，不静默覆盖。
    pub fn register(&mut self, def: CommandDef) -> Result<(), String> {
        if self.defs.iter().any(|d| d.id == def.id) {
            return Err(format!("命令 ID 重复：{}", def.id));
        }
        self.defs.push(def);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&CommandDef> {
        self.defs.iter().find(|d| d.id == id)
    }

    pub fn all(&self) -> &[CommandDef] {
        &self.defs
    }

    /// 按名称/ID/分类/关键词（含拼音）搜索，大小写不敏感；空查询返回全部。
    pub fn search(&self, query: &str) -> Vec<&CommandDef> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.defs.iter().collect();
        }
        self.defs
            .iter()
            .filter(|d| {
                d.title.to_lowercase().contains(&q)
                    || d.id.to_lowercase().contains(&q)
                    || d.category.contains(&q)
                    || d.keywords.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// 快捷键冲突报告：同一快捷键绑定多个已实现命令时列出。
    pub fn shortcut_conflicts(&self) -> Vec<(String, Vec<String>)> {
        let mut by_key: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
        for d in self.defs.iter().filter(|d| {
            d.state == ImplState::Implemented && !d.shortcut.is_empty()
        }) {
            by_key.entry(d.shortcut).or_default().push(d.id.to_string());
        }
        by_key
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .map(|(k, ids)| (k.to_string(), ids))
            .collect()
    }

    /// 执行前检查：未迁移命令明确拒绝；守卫不满足时函数层拒绝。
    pub fn check(&self, id: &str, ctx: CommandContext) -> Result<&CommandDef, String> {
        let def = self
            .get(id)
            .ok_or_else(|| format!("未知命令：{id}"))?;
        if def.state == ImplState::NotMigrated {
            return Err(format!(
                "该 Flowriter 命令尚未迁移：{}（{}）",
                def.title, def.id
            ));
        }
        match def.guard {
            Guard::None => Ok(def),
            Guard::CodeExecution if ctx.code_execution_enabled => Ok(def),
            Guard::CodeExecution => Err(
                "代码块执行默认关闭（安全止血）：请先在「设置」里开启「代码块执行」".to_string(),
            ),
        }
    }
}

/// EIRVAN 已实现命令（命令面板与工具栏统一来源）。
pub fn builtin_commands() -> Vec<CommandDef> {
    vec![
    cmd("doc.new","新建文档","文件","Ctrl+N","xinjian new", Guard::None),
    cmd("doc.today","今日笔记","文件","","jinri today", Guard::None),
    cmd("doc.save","保存","文件","Ctrl+S","baocun save", Guard::None),
    cmd("view.preview","预览切换","视图","Ctrl+P","yulan preview", Guard::None),
    cmd("view.graph","关系图谱","视图","Ctrl+G","tupu graph guanxi", Guard::None),
    cmd("panel.tasks","待办汇总","面板","Ctrl+W","daiban tasks", Guard::None),
    cmd("doc.duplicate","复制文档","文件","Ctrl+D","fuzhi duplicate", Guard::None),
    cmd("export.html","导出 HTML","导出","Ctrl+E","daochu export html", Guard::None),
    cmd("export.all","导出全部","导出","Ctrl+Shift+E","daochu quanbu", Guard::None),
    cmd("export.favorites","导出收藏","导出","","daochu shoucang", Guard::None),
    cmd("export.txt","导出 TXT","导出","","daochu txt", Guard::None),
    cmd("export.tasks","导出待办","导出","","daochu daiban", Guard::None),
    cmd("panel.favorites","收藏列表","面板","","shoucang liebiao", Guard::None),
    cmd("panel.search-history","搜索历史","面板","","sousuo lishi", Guard::None),
    cmd("doc.copy-path","复制路径","文件","Ctrl+Shift+C","fuzhi lujing path", Guard::None),
    cmd("stats.week","本周汇总","统计","","benzhou huizong", Guard::None),
    cmd("stats.month","月度汇总","统计","","yuedu huizong", Guard::None),
    cmd("doc.split","按标题拆分","文件","","chaifen split", Guard::None),
    cmd("stats.hot","链接最热榜","统计","","lianjie re bang", Guard::None),
    cmd("stats.tags","标签统计","统计","","biaoqian tongji", Guard::None),
    cmd("stats.doctor","健康检查","统计","","jiankang jiancha doctor", Guard::None),
    cmd("stats.health-detail","健康明细","统计","","jiankang mingxi", Guard::None),
    cmd("stats.orphans","孤立文档","统计","","guli orphans", Guard::None),
    cmd("doc.clean-empty","清理空文档","文件","","qingli kong", Guard::None),
    cmd("panel.unresolved","未解析清单","面板","Ctrl+Y","weijiexi unresolved", Guard::None),
    cmd("doc.diff-previous","对比上一版","文件","Ctrl+Q","duibi diff", Guard::None),
    cmd("doc.random","随机一篇","文件","Ctrl+R","suiji random", Guard::None),
    cmd("doc.weekly","周记","文件","","zhouji weekly", Guard::None),
    cmd("plugin.list","插件列表","系统","","chajian plugin", Guard::None),
    cmd("plugin.sample","生成示例插件","系统","","shili chajian", Guard::None),
    cmd("plugin.commands","插件命令","系统","","chajian mingling", Guard::None),
    cmd("plugin.permissions","插件权限","系统","","chajian quanxian", Guard::None),
    cmd("plugin.catalog","插件市场","系统","","chajian shichang", Guard::None),
    cmd("app.announcements","公告","系统","","gonggao announcements", Guard::None),
    cmd("app.announcement-sample","生成示例公告","系统","","shili gonggao", Guard::None),
    cmd("app.check-update","检查更新","系统","","gengxin update", Guard::None),
    cmd("app.about","关于","系统","","guanyu about", Guard::None),
    cmd("code.list","代码块清单","系统","","daima qingdan", Guard::None),
    cmd("code.stats","代码统计","系统","","daima tongji", Guard::None),
    cmd("export.portable-manifest","便携包清单","导出","","bianxie qingdan", Guard::None),
    cmd("app.settings","设置","系统","Ctrl+,","shezhi settings", Guard::None),
    cmd("code.toggle-execution","代码块执行开关","系统","","daima zhixing kaiguan", Guard::None),
    cmd("app.help","帮助","系统","Ctrl+?","bangzhu help", Guard::None),
    cmd("doc.trash","删除到回收站","文件","","shanchu huishouzhan trash", Guard::None),
    cmd("nav.back","后退","导航","Ctrl+[","houtui back", Guard::None),
    cmd("nav.forward","前进","导航","Ctrl+]","qianjin forward", Guard::None),
    cmd("doc.toggle-favorite","收藏/取消收藏","文件","Ctrl+H","shoucang favorite", Guard::None),
    cmd("insert.table","插入表格","插入","","charu biaoge table", Guard::None),
    cmd("insert.codeblock","插入代码块","插入","","charu daima codeblock", Guard::None),
    cmd("insert.task","插入待办","插入","Ctrl+U","charu daiban task", Guard::None),
    cmd("insert.time","插入时间","插入","Ctrl+M","charu shijian time", Guard::None),
    cmd("edit.format-tables","表格对齐","编辑","","biaoge duiqi", Guard::None),
    cmd("edit.count-selection","选区字数","编辑","","xuanqu zishu", Guard::None),
    cmd("export.portable-zip","便携包打包","导出","","bianxie dabao zip", Guard::None),
    cmd("stats.workspace","全空间统计","统计","","tongji stats", Guard::None),
    cmd("code.run","运行代码块","系统","","yunxing daima run python js", Guard::CodeExecution),
    cmd("view.palette","命令面板","视图","Ctrl+Shift+P","mingling mianban palette", Guard::None),
    cmd("view.theme","切换主题","视图","Ctrl+L","zhuti theme", Guard::None),
    cmd("view.font-smaller","减小字号","视图","Ctrl+-","ziti suoxiao", Guard::None),
    cmd("view.font-larger","放大字号","视图","Ctrl+=","ziti fangda", Guard::None),
    cmd("view.bottom-panel","底部面板","视图","","dibu mianban", Guard::None),
    cmd("view.density","切换密度","视图","","midu density", Guard::None),
    cmd("view.focus","专注模式","视图","Ctrl+J","zhuanzhu focus", Guard::None),
    cmd("view.sidebar","切换侧边栏","视图","","cebianlan sidebar", Guard::None),
    cmd("panel.notes","页边便条","面板","","yebian biantiao notes", Guard::None),
    cmd("fmt.strong","加粗","格式","Ctrl+B","jiacu strong bold", Guard::None),
    cmd("fmt.em","斜体","格式","Ctrl+I","xieti em italic", Guard::None),
    cmd("fmt.wikilink","插入双链","格式","Ctrl+K","shuanglian wikilink", Guard::None),
    cmd("fmt.h1","一级标题","格式","Ctrl+1","biaoti h1", Guard::None),
    cmd("fmt.h2","二级标题","格式","Ctrl+2","biaoti h2", Guard::None),
    cmd("fmt.h3","三级标题","格式","Ctrl+3","biaoti h3", Guard::None),
    ]
}

/// Flowriter 135 条静态命令登记表（源自原 commands.ts 逐条提取）。
pub fn flowriter_catalog() -> Vec<CommandDef> {
    vec![
    flowriter("file.new", "新建文件", "檔案", "Ctrl+N", "doc.new"),
    flowriter("file.open", "開啟檔案…", "檔案", "Ctrl+O", ""),
    flowriter("doc.compare", "文件比對…", "文件", "", ""),
    flowriter("file.newWindow", "新視窗", "檔案", "Ctrl+Shift+N", ""),
    flowriter("tree.open", "開啟文件樹", "檢視", "", ""),
    flowriter("tree.close", "關閉文件樹（不關閉已開啟的文件）", "檢視", "", ""),
    flowriter("tree.change", "更換文件樹資料夾…", "檢視", "", ""),
    flowriter("file.openFolder", "開啟資料夾…", "檔案", "Ctrl+Shift+O", ""),
    flowriter("tab.close", "關閉分頁", "檔案", "Ctrl+W", ""),
    flowriter("tab.next", "下一個分頁", "導航", "Ctrl+Alt+ArrowRight", ""),
    flowriter("tab.prev", "上一個分頁", "導航", "Ctrl+Alt+ArrowLeft", ""),
    flowriter("file.save", "儲存", "檔案", "Ctrl+S", "doc.save"),
    flowriter("file.saveAs", "另存為…", "檔案", "Ctrl+Shift+S", ""),
    flowriter("export.html", "匯出為 HTML…", "匯出", "", "export.html"),
    flowriter("file.print", "列印…", "檔案", "", ""),
    flowriter("export.pdf", "匯出為 PDF…", "匯出", "", ""),
    flowriter("export.docx", "匯出為 Word…", "匯出", "", ""),
    flowriter("export.png", "匯出為分享長圖…", "匯出", "", ""),
    flowriter("export.cards", "匯出為輪播圖 3:4（ZIP）…", "匯出", "", ""),
    flowriter("export.cards45", "匯出為輪播圖 4:5（ZIP）…", "匯出", "", ""),
    flowriter("export.cardsPng", "匯出為輪播圖（多張 PNG，存到資料夾）…", "匯出", "", ""),
    flowriter("export.md", "匯出為 Markdown…", "匯出", "", ""),
    flowriter("nav.quickOpen", "快速開啟檔案", "導航", "Ctrl+P", ""),
    flowriter("nav.recent", "最近開啟…", "導航", "Ctrl+Alt+O", ""),
    flowriter("nav.commands", "命令面板", "導航", "Ctrl+Shift+P", "view.palette"),
    flowriter("nav.find", "查找", "導航", "Ctrl+F", ""),
    flowriter("nav.replace", "替換", "導航", "Ctrl+H", ""),
    flowriter("nav.folderSearch", "在資料夾中搜尋", "導航", "Ctrl+Shift+F", ""),
    flowriter("nav.folderReplace", "在資料夾中替換", "導航", "Ctrl+Shift+H", ""),
    flowriter("file.fromTemplate", "從模板新建文件…", "檔案", "", ""),
    flowriter("file.saveAsTemplate", "把目前文件另存為模板…", "檔案", "", ""),
    flowriter("nav.outline", "顯示大綱", "導航", "Ctrl+Shift+L", ""),
    flowriter("nav.files", "顯示文件樹", "導航", "", ""),
    flowriter("view.sidebar", "切換側邊欄", "檢視", "Ctrl+Backslash", "view.sidebar"),
    flowriter("view.source", "切換源碼模式", "檢視", "Ctrl+Slash", ""),
    flowriter("view.focus", "聚焦模式", "檢視", "F8", "view.focus"),
    flowriter("view.typewriter", "打字機模式", "檢視", "F9", ""),
    flowriter("view.fullscreen", "全螢幕", "檢視", "F11", ""),
    flowriter("view.zoomIn", "放大字體", "檢視", "Ctrl+Equal", "view.font-larger"),
    flowriter("view.zoomOut", "縮小字體", "檢視", "Ctrl+Minus", "view.font-smaller"),
    flowriter("view.theme", "切換主題", "檢視", "Ctrl+Alt+T", "view.theme"),
    flowriter("theme.system", "主題：跟隨系統", "主題", "", ""),
    flowriter("view.reading", "閱讀模式", "檢視", "Ctrl+Alt+R", ""),
    flowriter("view.sticky", "迷你置頂便籤模式", "檢視", "Ctrl+Alt+M", ""),
    flowriter("doc.resumeHint", "添加接續提示（記住目前位置，下次打開時回到這裡）", "文件", "", ""),
    flowriter("workspace.left", "目前面板：停靠到左側", "面板", "", ""),
    flowriter("workspace.float", "目前面板：浮動視窗", "面板", "", ""),
    flowriter("workspace.right", "目前面板：停靠到右側", "面板", "", ""),
    flowriter("workspace.reset", "重置工作區佈局", "面板", "", ""),
    flowriter("panel.history", "版本時光機", "面板", "Ctrl+Alt+H", ""),
    flowriter("panel.ai", "AI 改寫選取文字", "面板", "Ctrl+Alt+I", ""),
    flowriter("panel.focus", "番茄鐘", "面板", "Ctrl+Alt+P", ""),
    flowriter("panel.ambient", "氛圍音", "面板", "", ""),
    flowriter("panel.dashboard", "寫作儀表板", "面板", "Ctrl+Alt+D", ""),
    flowriter("panel.radar", "本地知識雷達", "面板", "Ctrl+Alt+G", ""),
    flowriter("panel.kb", "知識庫：問答、查重、自動大綱", "面板", "Ctrl+Alt+A", ""),
    flowriter("panel.reverse", "逆向大綱與重複段落（AI）", "面板", "Ctrl+Alt+S", ""),
    flowriter("panel.refs", "參考資料抽屜", "面板", "Ctrl+Alt+U", ""),
    flowriter("doc.audit", "文件體檢：數字一致性＋重跑代碼塊", "面板", "", ""),
    flowriter("doc.seal", "封存目前文件（重跑代碼並簽名）", "文件", "", ""),
    flowriter("doc.perf", "效能自檢（量一下這份文件各步驟花多久）", "文件", "", ""),
    flowriter("doc.verifyseal", "驗證封存（文件與計算結果有沒有被改過）", "文件", "", ""),
    flowriter("doc.collab", "區域網路協作（同一個 Wi-Fi 一起編輯，不經雲端）", "文件", "", ""),
    flowriter("doc.ask", "問本機文件（用一句話找資料夾裡的段落）", "文件", "", ""),
    flowriter("doc.replay", "書寫回放（看這份文件怎麼寫出來的）", "文件", "", ""),
    flowriter("doc.univerguide", "開啟試算表（univer）使用指南", "面板", "", ""),
    flowriter("doc.syntaxhelp", "語法說明與示範（univer、chart、sql、@data、綁定、題註、樂譜…）", "面板", "", ""),
    flowriter("doc.depgraph", "依賴圖：表格、代碼、圖表的關聯與依序重跑", "面板", "", ""),
    flowriter("panel.runner", "執行游標所在的代碼塊（JavaScript／Python）", "面板", "Ctrl+Alt+E", "code.run"),
    flowriter("panel.resumes", "接續列表", "面板", "", ""),
    flowriter("panel.notes", "頁邊便條", "面板", "Ctrl+Alt+N", "panel.notes"),
    flowriter("panel.tasks", "任務收集", "面板", "Ctrl+Alt+J", "panel.tasks"),
    flowriter("panel.vault", "時間膠囊與加密抽屜", "面板", "Ctrl+Alt+V", ""),
    flowriter("doc.milestone", "標記目前版本為里程碑…", "檔案", "", ""),
    flowriter("panel.diag", "排版檢驗、文風與 AI 檢查", "面板", "Ctrl+Alt+K", ""),
    flowriter("panel.clips", "剪貼簿收集", "面板", "Ctrl+Alt+B", ""),
    flowriter("view.lens", "讀者視角（標出未解釋的縮寫與跳躍的轉折）", "檢視", "Ctrl+Alt+X", ""),
    flowriter("insert.voice", "錄製語音便籤（釘在游標所在段落）", "插入", "Ctrl+Alt+Z", ""),
    flowriter("view.weight", "顯示／隱藏段落權重", "檢視", "Ctrl+Alt+W", ""),
    flowriter("nav.graph", "連結關係圖", "導航", "", "view.graph"),
    flowriter("file.git", "發佈到 Git（GitHub／Gitee…）…", "檔案", "", ""),
    flowriter("image.uploadAll", "上傳本文的本地圖片到圖床", "檔案", "", ""),
    flowriter("doc.speak", "朗讀校對（選取處或從游標開始）", "檔案", "Ctrl+Alt+Y", ""),
    flowriter("panel.links", "連結與反向連結", "面板", "Ctrl+Alt+L", ""),
    flowriter("app.about", "關於 Flowriter／說明與回饋", "檢視", "", "app.about"),
    flowriter("app.checkUpdate", "檢查更新", "檢視", "", "app.check-update"),
    flowriter("view.lineHeight", "行高設定（段落內／段落間／清單）", "檢視", "", ""),
    flowriter("tool.aiModel", "AI 模型設定", "面板", "", ""),
    flowriter("app.themeStore", "主題市場…", "檢視", "", ""),
    flowriter("app.settings", "偏好設定", "檢視", "Ctrl+Comma", "app.settings"),
    flowriter("edit.cut", "剪下", "編輯", "", ""),
    flowriter("edit.copy", "複製", "編輯", "", ""),
    flowriter("edit.paste", "貼上", "編輯", "", ""),
    flowriter("edit.selectAll", "全選", "編輯", "", ""),
    flowriter("edit.lock", "鎖定／解鎖游標所在段落", "編輯", "Ctrl+Alt+Q", ""),
    flowriter("inbox.capture", "快速收集到收件匣…", "檔案", "", ""),
    flowriter("inbox.open", "開啟收件匣檔案", "檔案", "", ""),
    flowriter("app.quit", "結束", "檔案", "", ""),
    flowriter("edit.undo", "復原", "編輯", "", ""),
    flowriter("edit.redo", "重做", "編輯", "", ""),
    flowriter("fmt.strong", "粗體", "格式", "Ctrl+B", "fmt.strong"),
    flowriter("fmt.em", "斜體", "格式", "Ctrl+I", "fmt.em"),
    flowriter("fmt.strike", "刪除線", "格式", "Alt+Shift+5", ""),
    flowriter("fmt.code", "行內代碼", "格式", "Ctrl+Shift+Backquote", ""),
    flowriter("fmt.wikilink", "插入筆記連結 [[ ]]", "格式", "", "fmt.wikilink"),
    flowriter("fmt.link", "插入鏈接", "格式", "Ctrl+K", ""),
    flowriter("fmt.h1", "標題 1", "格式", "Ctrl+1", "fmt.h1"),
    flowriter("fmt.h2", "標題 2", "格式", "Ctrl+2", "fmt.h2"),
    flowriter("fmt.h3", "標題 3", "格式", "Ctrl+3", "fmt.h3"),
    flowriter("fmt.h4", "標題 4", "格式", "Ctrl+4", ""),
    flowriter("fmt.h5", "標題 5", "格式", "Ctrl+5", ""),
    flowriter("fmt.h6", "標題 6", "格式", "Ctrl+6", ""),
    flowriter("fmt.p", "正文段落", "格式", "Ctrl+0", ""),
    flowriter("fmt.quote", "引用", "格式", "Ctrl+Shift+Q", ""),
    flowriter("fmt.ul", "無序列表", "格式", "Ctrl+Shift+BracketLeft", ""),
    flowriter("fmt.ol", "有序列表", "格式", "Ctrl+Shift+BracketRight", ""),
    flowriter("fmt.task", "任務列表", "格式", "", "insert.task"),
    flowriter("fmt.codeblock", "代碼塊", "格式", "Ctrl+Shift+K", "insert.codeblock"),
    flowriter("fmt.math", "數學公式塊", "格式", "Ctrl+Shift+M", ""),
    flowriter("fmt.table", "插入表格", "格式", "Ctrl+T", "insert.table"),
    flowriter("fmt.toc", "插入目錄 [TOC]", "格式", "", ""),
    flowriter("fmt.footnote", "腳註（新建／引用）", "格式", "Ctrl+Alt+F", ""),
    flowriter("table.sortAsc", "表格依目前欄位升序排序", "格式", "", ""),
    flowriter("table.sortDesc", "表格依目前欄位降序排序", "格式", "", ""),
    flowriter("fmt.bilingual", "插入雙語對照", "格式", "", ""),
    flowriter("fmt.callout", "插入提示框", "格式", "", ""),
    flowriter("fmt.callout.tip", "提示框：提醒", "格式", "", ""),
    flowriter("fmt.callout.warning", "提示框：警告", "格式", "", ""),
    flowriter("fmt.callout.important", "提示框：重點", "格式", "", ""),
    flowriter("fmt.callout.note", "提示框：備註", "格式", "", ""),
    flowriter("fmt.callout.summary", "提示框：總結", "格式", "", ""),
    flowriter("fmt.callout.quote", "提示框：引言", "格式", "", ""),
    flowriter("fmt.frontmatter.remove", "移除前置資料", "格式", "", ""),
    flowriter("fmt.frontmatter", "前置資料（插入／移除）", "格式", "", ""),
    flowriter("fmt.hr", "分隔線", "格式", "", ""),
    ]
}

/// 完整注册表：已实现命令在前，Flowriter 未迁移命令随后（可见但拒绝执行）。
pub fn full_registry() -> CommandRegistry {
    let mut reg = CommandRegistry::new();
    for def in builtin_commands() {
        let _ = reg.register(def);
    }
    for def in flowriter_catalog() {
        if def.state == ImplState::NotMigrated {
            let _ = reg.register(def);
        }
    }
    reg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_register_search_conflict_guard() {
        let mut reg = CommandRegistry::new();
        reg.register(cmd("a.one", "新建文档", "文件", "Ctrl+N", "xinjian", Guard::None))
            .unwrap();
        assert!(reg
            .register(cmd("a.one", "重复", "文件", "", "", Guard::None))
            .is_err());
        reg.register(cmd("a.two", "保存", "文件", "Ctrl+N", "baocun", Guard::None))
            .unwrap();
        assert_eq!(reg.search("xinjian").len(), 1);
        assert_eq!(reg.search("新建").len(), 1);
        assert_eq!(reg.search("").len(), 2);
        let conflicts = reg.shortcut_conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].0, "Ctrl+N");
        // 守卫：代码执行关闭时拒绝，开启后放行
        reg.register(cmd("code.run", "运行", "系统", "", "", Guard::CodeExecution))
            .unwrap();
        assert!(reg
            .check("code.run", CommandContext::default())
            .is_err());
        assert!(reg
            .check(
                "code.run",
                CommandContext { code_execution_enabled: true }
            )
            .is_ok());
        assert!(reg.check("nope", CommandContext::default()).is_err());
    }

    #[test]
    fn builtin_and_flowriter_catalog_complete() {
        let builtin = builtin_commands();
        let mut ids: Vec<&str> = builtin.iter().map(|d| d.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), builtin.len(), "内置命令 ID 不得重复");
        // 原命令面板 43 条不丢失（抽查首尾与关键项）
        for id in ["doc.new", "doc.today", "export.html", "plugin.catalog", "doc.trash"] {
            assert!(builtin.iter().any(|d| d.id == id), "缺少原命令 {id}");
        }
        let catalog = flowriter_catalog();
        assert_eq!(catalog.len(), 135, "Flowriter 静态命令须为 135 条");
        let mut fids: Vec<&str> = catalog.iter().map(|d| d.id).collect();
        fids.sort();
        fids.dedup();
        assert_eq!(fids.len(), 135);
        // 已映射的等价命令必须真实存在于内置表
        for d in catalog.iter().filter(|d| d.state == ImplState::Implemented) {
            let mapped = d.flowriter_id.expect("已实现须有映射");
            assert!(
                builtin.iter().any(|b| b.id == mapped),
                "映射目标不存在：{} -> {mapped}",
                d.id
            );
        }
        let reg = full_registry();
        let not_migrated = reg
            .all()
            .iter()
            .filter(|d| d.state == ImplState::NotMigrated)
            .count();
        assert!(not_migrated > 0);
        // 未迁移命令点击明确拒绝，不冒充可用
        let sample = reg
            .all()
            .iter()
            .find(|d| d.state == ImplState::NotMigrated)
            .unwrap();
        let err = reg
            .check(sample.id, CommandContext::default())
            .unwrap_err();
        assert!(err.contains("尚未迁移"), "{err}");
        // 内置命令无快捷键冲突
        assert!(reg.shortcut_conflicts().is_empty(), "{:?}", reg.shortcut_conflicts());
    }
}
