# EIRVAN

<img src="assets/icon/eirvan-128.png" alt="EIRVAN 图标" width="96" height="96">

仅面向 Windows 的 Markdown 编辑器，Rust + GPUI。

## 现有功能

- 打开和保存 `.md`，保留原编码（UTF-8/BOM、UTF-16、GB18030）与换行符
- 页面骨架：自定义标题栏（公告入口）、菜单栏、选项卡功能区、左右工作区抽屉、单标签页、状态栏；液态玻璃近似质感，全原生 GPUI、无 webview
- 两种模式：源码模式（仅源码 / 源码+预览，右下角滑钮切换）与预览模式（整页预览），状态栏按钮切换
- `.van` 文件：正文、附件、版本历史、批注数据打包在一起
- 时光机：记录版本、回溯整篇版本（回溯前自动保存当前内容）
- 原子写入、外部修改检测、未保存关闭提示
- 在线/增量更新、灰度、公告；远程功能开关覆盖全部命令，统一命令分发层拦截（见 `docs/update-system.md`）
- 发布者后台与服务端在私有仓库 `chankaikai/eirvan-admin`，本仓只有编辑器与官网

## 尚未做

- 多标签页、仓库文件树、Dock 拖拽、指南手册本体、设置界面（规格见 `docs/workspace-framework.md`）
- 段落级回溯、批注与标记的界面（数据层已实现）
- 预览中显示 `.van` 内嵌图片
- 主题商店、氛围音

## 快捷键

| 操作 | 键 |
| --- | --- |
| 新建 / 打开 | Ctrl+N / Ctrl+O |
| 保存 / 另存为 | Ctrl+S / Ctrl+Shift+S |
| 记录版本 / 时光机 | Ctrl+Alt+S / Ctrl+H |
| 插入文件 | Ctrl+Shift+I |
| 左/右侧工作区 | Ctrl+B / Ctrl+Shift+B |
| 关闭标签页 | Ctrl+W |

## 构建

需要 Windows 10/11 x64、Visual Studio C++ 生成工具和 Windows SDK。

```powershell
cargo run --release                  # 编辑器
cargo test --workspace
```

## 安装

从官网或 Release 下载安装包 `EIRVAN-Setup-<版本>.exe` 双击安装
（只推安装版，不再提供免安装版）：装到当前用户目录（免管理员），
注册 `.md`/`.van` 文件关联、资源管理器右键「用 EIRVAN 打开」、
桌面与开始菜单快捷方式和卸载入口；开机启动默认关。以上都可在
设置「关于」→「系统集成」里开关，卸载走 Windows「应用」列表。
之后更新在软件内自动增量完成，不用重新下载安装包；Release 里的
裸 exe 与 `.bsdiff` 是更新载荷，请勿单独下载。细节见
`docs/installer.md`。

文档见 `docs/architecture.md` 与 `docs/van-format.md`。
