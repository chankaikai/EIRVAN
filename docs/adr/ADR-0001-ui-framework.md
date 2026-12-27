# ADR-0001：原生 UI 框架

## 状态
Proposed

## 背景
手册 33.5 规定主界面不用 WebView，且框架须经同一套 POC 验证后决定。

## 目标
按 33.5.3 选出支持中文输入、复杂编辑、高 DPI、无障碍和多窗口的框架。

## 候选方案
- Win32 + Direct2D / DirectWrite / DirectComposition
- Slint（许可证：GPL-3.0、Royalty-free 或商业许可三选一，选用前须确认）
- egui（MIT 或 Apache-2.0）
- Iced

## 决策
未决定。

## 理由
已有 Slint 与 egui 原型，实机数据未取得。见 `docs/testing/ui-poc.md`。

## 缺点与风险
当前原型使用框架自带的文本框。EIRVAN 的块级编辑器要求可能超出其能力。

## 影响范围
`apps/`、`crates/ui-adapter`。领域层与存储层不受影响。

## 复审条件
33.5.2 的 20 项取得结果后。
