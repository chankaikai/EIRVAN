# EIRVAN

A quieter space to create.

技术栈：**Rust + Slint**（原生渲染，坚决不用 WebView，见
`docs/adr/ADR-0001-ui-framework.md`）。性能预算：10 万行以内的文件
打开可正常运转、负载不大——大文档走行虚拟化视图，核心有基准回归。

核心已可用：工作空间与文档仓库、双链与反向链接、标签、资源导入去重、
保存进时光机（版本历史/恢复/里程碑）、全文搜索。文档是普通 Markdown
文件，数据全在用户自己的工作空间目录里（本地优先）。

```bash
cargo test --workspace                       # 核心测试
cargo run -p eirvan-cli -- --help            # 命令行版
cargo run --release -p eirvan-workspace --example large_file_bench  # 10 万行基准
cd apps/eirvan && cargo run --release        # Slint 正式应用（参数为工作空间目录）
```

- `crates/`：领域层、存储层、工作空间核心、命令行、UI 适配层
- `modules/`：功能模块（适配层，如时光机）
- `legacy/`：从 Flowriter 复用的实现，见 `legacy/PROVENANCE.md`
- `apps/eirvan/`：Slint 正式应用；`apps/poc-*/`：早期 UI 原型（对照保留）
- `docs/`：复用清单、ADR 与 POC 记录
