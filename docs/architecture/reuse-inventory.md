# 现有实现复用清单

依据手册 33.2.1 原则七与 33.18.2。来源为 Flowriter `eb84b89`。
该项目的交接文档记明若干功能尚未在 Windows 实机验证，因此这里的“有实现”不等于“已验收”。

| 功能 | 现有实现 | 能否直接用于原生 UI |
|---|---|---|
| 时光机 | `history.rs` | 能，已接适配层 |
| 时间胶囊、语音便签存储、加密 sidecar | `store.rs` | 能，待接适配层 |
| 备份与恢复 | `backup.rs` | 能，写入方式待改为原子写入 |
| 双链与关系图数据 | `linkgraph.rs` | 能，待接适配层 |
| 文件读写与移动 | `fs.rs`、`fsops.rs` | 部分。保存不是原子写入，待改 |
| 乐谱解析 | `music.rs` 与前端 TS | 仅 Rust 部分 |
| xlsx/csv、SQL、原生代码运行 | `src-tauri/src/{sheet_io,sql_query,native_run}.rs` | 能，待从 Tauri 外壳拆出 |
| 试算表界面与公式 | Univer（JavaScript） | 不能 |
| 书写回放、图表、正文绑定、编辑器 | 前端 TypeScript | 不能 |

## 与手册的冲突

Flowriter 的界面基于 Tauri（WebView），手册 33.22 禁止用 WebView 实现主界面。
所以只复用 Rust 逻辑。标“不能”的部分需要在原生界面上另行实现，或由项目所有者修改这条红线。

## 兼容性

时光机改以对象 ID 为键，Flowriter 的旧快照（按路径为键）不会自动出现，需要迁移工具。
