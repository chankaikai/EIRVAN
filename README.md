# EIRVAN

A quieter space to create.

本地优先的 Markdown 知识库：文档就是普通 `.md` 文件，全部数据在你自己的
工作空间目录里，不依赖云端。技术栈 **Rust + Slint**（原生渲染，
坚决不用 WebView，见 `docs/adr/ADR-0001-ui-framework.md`）。

性能预算：10 万行以内的文件打开可正常运转、负载不大。超过 8000 行或
1MB 的文档自动切换行虚拟化视图（只渲染可见行），点一行在底部逐行
编辑；核心有 10 万行基准回归（打开约 13ms、索引搜索约 11ms）。

## 快速开始（Windows）

需要先装 [Rust](https://rustup.rs)（stable 即可）。然后：

```powershell
git clone https://github.com/chankaikai/EIRVAN.git
cd EIRVAN
git checkout feat/workspace-core
cd apps\eirvan
cargo run --release            # 首次编译几分钟；工作空间默认建在 .\EIRVAN-Workspace
cargo run --release -- D:\我的笔记   # 也可以指定工作空间目录
```

只想用命令行版：

```powershell
cargo run -p eirvan-cli -- init D:\我的笔记
cargo run -p eirvan-cli -- -w D:\我的笔记 list
```

**详细使用说明见 [docs/USAGE.md](docs/USAGE.md)**，每个功能的操作步骤都在里面，随功能更新。

## 功能总览

- 文档/双链/反向链接/层级标签/关系图谱、倒排索引全文搜索、时光机版本历史
- 资源导入（粘贴图片、拖拽文件）、全量备份校验恢复、便携包 zip
- 插件系统：WASM 沙箱执行、宿主 API（读/追加当前文档）、本地市场清单
- 公告与更新：Ed25519 签名校验、灰度 rollout、远程配置开关
- 代码块运行（Python/JS）、命令面板、30+ 快捷键、深/亮主题

## 文档索引

- [docs/USAGE.md](docs/USAGE.md) 使用说明 · [docs/API.md](docs/API.md) 官方 API
- [docs/ADMIN.md](docs/ADMIN.md) 运维手册 · [docs/STAGE-SUMMARY.md](docs/STAGE-SUMMARY.md) 阶段小结
- [docs/adr/](docs/adr/) 架构决策（UI 框架、插件 WASM）

## 界面导览

- **顶栏**：新建文档（Ctrl+N）、今日笔记、保存（Ctrl+S，另有 3 秒
  自动保存）、删除到回收站、深色/亮色主题、导出 HTML、关系图谱、
  收藏星标；最右侧输入框是当前文档标题，改完回车即重命名
  （对象 ID 与双链不变）。
- **左侧栏**：全文搜索（回车确认）、全文替换（先预览再点一次执行）、
  导入笔记文件夹、文档列表（可按名称/最近打开排序，收藏置顶带 ★）、
  标签面板（点标签筛选，父标签含子标签）、资源区（粘贴路径回车导入，
  点资源插入引用）、模板列表（点一下按模板新建）。
- **编辑区**：Markdown 编辑；大文件自动切行虚拟化 + 逐行编辑；
  关系图谱模式下这里显示双链图谱，点节点打开文档。
- **右侧栏**：文档大纲（大文件模式点标题滚动定位）、本文链接与
  反向链接（点跳转，未解析/同名歧义有标注）、历史版本（点恢复，
  恢复本身可撤销）、回收站（点恢复）。
- **状态栏**：操作结果、当前文档字数/段落/预计阅读时长、
  全空间统计按钮。

快捷键：Ctrl+N 新建、Ctrl+S 保存、Ctrl+D 复制文档、Ctrl+G 关系图谱、
Ctrl+T 今日笔记、Ctrl+E 导出 HTML、Ctrl+L 切换主题。

常用写法：`[[双链]]`、`[[目标|别名]]`、`#标签`、`#父/子` 层级标签、
`- [ ] 待办`。模板占位符 `{{title}}` `{{date}}` `{{weekday}}`；
把自己的模板放进工作空间 `Templates/` 目录即可，同名覆盖内置模板。

## 工作空间结构

```text
我的笔记/
├── Documents/        文档（普通 .md）
├── Assets/           图片/音频/视频/乐谱/附件（按类型归档、内容去重）
├── Templates/        用户模板（可选）
├── Exports/          导出的 HTML
└── .eirvan/          管理区：注册表、搜索索引、历史版本、回收站、设置
```

## 命令行一览

`eirvan -w <工作空间> <命令>`，文档参数可用标题或 ID：

| 命令 | 作用 |
|---|---|
| `init <目录>` | 创建/打开工作空间 |
| `new <标题> [正文]` / `list` / `show <文档>` | 新建 / 列出 / 查看 |
| `edit <文档> <正文>` / `rename <文档> <新标题>` | 改内容 / 重命名 |
| `trash <文档>` / `restore <文档>` | 删除到回收站 / 恢复 |
| `search <词>` / `replace <查找> <替换> [--yes]` | 全文搜索 / 全文替换（默认预览） |
| `links` / `backlinks` / `unresolved` / `graph` | 双链 / 反向链接 / 未解析清单 / 图谱关系 |
| `tags` / `tag <标签>` / `rename-tag <旧> <新>` | 标签统计 / 按标签列文档 / 标签改名 |
| `import <文件>` / `assets` / `orphans` | 导入资源 / 资源列表 / 未引用资源 |
| `import-dir <文件夹>` | 批量导入 Markdown 文件夹（去重） |
| `history` / `show-version` / `restore-version` / `milestone` | 时光机：版本列表/查看/恢复/打里程碑 |
| `backup <目录>` / `verify-backup` / `restore-backup` | 全量备份 / 校验 / 恢复 |
| `outline <文档>` / `today [日期]` / `stats` / `export <文档>` | 大纲 / 每日笔记 / 统计 / 导出 HTML |
| `templates` / `new-from <模板> [标题]` | 模板列表 / 按模板新建 |
| `stats` / `week` / `month` / `doctor` | 统计 / 本周 / 本月 / 健康检查 |
| `export-all` / `export-tag <标签>` / `export-favorites` / `export-txt` / `export-tasks` | 批量导出 |
| `dup` / `merge <甲> <乙>` / `split <文档>` / `diff <文档>` | 复制 / 合并 / 拆分 / 版本差异 |
| `tasks` / `graph` / `hot` / `orphan-docs` / `weekly` | 待办 / 图谱 / 最热榜 / 孤立 / 周记 |
| `duplicates` / `broken-refs` / `empty-docs` / `tag-stats` | 重复 / 失效引用 / 空文档 / 标签统计 |
| `plugins` / `plugin-toggle <ID>` / `plugin-sample` | 插件列表与验证 / 启用禁用 / 生成示例插件 |
| `plugin-commands` / `plugin-permissions` / `plugin-uninstall <ID>` | 插件命令注册表 / 权限清单 / 卸载到回收站 |
| `announcements` / `announcements-read` / `announcement-sample` | 公告列表 / 全部标记已读 / 生成示例公告 |
| `check-update` / `about` | 本地更新清单检查 / 关于信息 |
| `code-blocks <文档>` / `code-stats` | 文档代码块清单 / 全空间代码统计 |
| `portable-manifest` | 生成便携包清单（文件路径/大小/哈希） |
| `clean-orphans` / `empty-trash` / `restore-all` | 清理未引用 / 清空回收站 / 全部恢复 |

## 开发

```bash
cargo test --workspace                       # 核心测试（161）
cargo run --release -p eirvan-workspace --example large_file_bench  # 10 万行基准
cd apps/eirvan && cargo run --release        # Slint 正式应用
```

- `crates/`：领域层、存储层、工作空间核心、命令行、UI 适配层
- `modules/`：功能模块（适配层，如时光机）
- `legacy/`：从 Flowriter 复用的实现，见 `legacy/PROVENANCE.md`
- `apps/eirvan/`：Slint 正式应用；`apps/poc-*/`：早期 UI 原型（对照保留）
- `docs/`：复用清单、ADR 与 POC 记录

已知事项：Slint 许可证（GPL-3.0 / 免版税 / 商业）需在正式分发前选定；
界面实机效果（中文输入、滚动手感）以 Windows 实测为准。
