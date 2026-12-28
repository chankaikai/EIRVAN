# ADR-0001：原生 UI 框架

## 状态
Accepted（2026-12-28，项目所有者决定）

## 背景
手册 33.5 规定主界面不用 WebView。四个候选（Slint、egui、Iced、Win32）
均已做原型，见 `docs/testing/ui-poc.md`。

## 决策
- 核心与界面统一使用 **Rust + Slint**。
- **坚决不用 WebView**（不用 Electron/Tauri 承载主界面）。
- 性能预算：**10 万行以内的文件打开后可正常运转，负载不大**。
  为此大文档不走整篇文本框排版，改走行虚拟化视图（只渲染可见行）；
  核心层以 `crates/workspace/examples/large_file_bench.rs` 做基准回归。

## 理由
Slint 是原生渲染（无浏览器内核）、声明式 UI 与设计 Token 体系契合、
与 Rust 核心同语言无 FFI 桥接成本。所有者在四原型并存阶段直接拍板，
不再等 POC 实机数据齐全；中文输入、高 DPI 等项在正式应用上持续验证。

## 缺点与风险
- Slint 许可证为 GPL-3.0、Royalty-free 或商业许可三选一，
  正式分发前须确认选用哪一种并遵守其条款。
- Slint 自带 TextEdit 对超大文档排版负担重，故大文件走虚拟化只读视图，
  块级编辑器后续自研渲染时再评估。
- egui/Iced/Win32 原型保留作对照，不再投入。

## 影响范围
`apps/eirvan`（正式应用）、`crates/ui-adapter`。领域层与存储层不受影响。

## 复审条件
Slint 在中文输入法、10 万行大文件或无障碍上出现不可接受的问题时复审。
