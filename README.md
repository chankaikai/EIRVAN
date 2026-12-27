# EIRVAN

A quieter space to create.

当前处于手册路线图的阶段 0 与阶段 1：UI 框架尚未选定，先建立与界面无关的核心。

```
cargo test --workspace
```

- `crates/`：领域层与存储层
- `modules/`：功能模块（适配层）
- `legacy/`：从 Flowriter 复用的实现，见 `legacy/PROVENANCE.md`
- `apps/`：UI 框架原型
- `docs/`：复用清单、ADR 与 POC 记录
