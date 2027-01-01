# 架构

依赖只能自上而下：

```
apps/eirvan          GPUI 界面，只把用户操作转成 Session 调用
crates/update-ui     更新与公告界面
crates/pack          CI 发版打包：命名、增量补丁、artifacts.json（不含签名）
crates/update        签名清单验签、下载、安装、回滚（只验签，不签发）
crates/session       单文档的应用逻辑（打开、保存、回溯、附件）
crates/settings      用户设置（模式默认值、保留上次状态、翻书声等），独立存储
crates/guide         指南（用户手册）内容数据，每做一个功能登记一条
crates/theme         主题包纯数据（颜色 token/圆角/字号），校验与内置主题
crates/format        .van 容器与原子写入
crates/annotations   高亮、批注、书签
crates/history       时光机
crates/document      编码、分段、段落 ID
```

发布者后台（`eirvan-admin`）、私钥签发与 Cloudflare 服务端在私有仓库
`chankaikai/eirvan-admin`，不在本仓；本仓只保留验签与打包。

规则：

1. 除 `update-ui` 外，`crates/*` 不依赖 GPUI，必须能脱离界面测试。
2. 第三方版本统一写在根 `Cargo.toml`。
3. 禁止 `unsafe`；CI 要求 fmt、clippy 零警告、测试通过。
4. 磁盘格式的改动先更新 `van-format.md`。

## 后续模块的落点

需要时再建 crate，不预先放空壳。

| 模块 | 位置 | 约束 |
| --- | --- | --- |
| 主题商店（在线下载） | `crates/theme` + 更新系统 | 主题是纯数据，不执行代码；下载需校验签名（商店未做，本地导入/导出已通） |
| 氛围音 | `crates/ambient` | 独立线程播放，故障不影响编辑 |
| 安装与系统集成 | `crates/settings/src/install.rs` + `installer/` | 文件关联/右键菜单/开机启动/快捷方式/卸载入口，全部 HKCU 当前用户；注册表布局单一来源在 install.rs，脚本与 Inno 配置是镜像，见 `docs/installer.md` |

## 细节打磨（2026-12-30 最后一刀）

纯逻辑在 `crates/document/src/polish.rs`（无 UI/文件系统，单测覆盖）：
拼音首字母搜索（GB2312 一级字按拼音排序，区位边界取首字母；接工具/
文件/设置三处搜索面）、Excel/WPS 剪贴板 TSV/CSV 转 Markdown 表格
（显式命令「把剪贴板表格粘贴为 Markdown 表格」，不劫持 Ctrl+V 以免
弄坏普通粘贴）、超大文件分级（>8 MiB 大文件、>128 MiB 纯文本拒绝
打开，`.van` 不受限）、拖入文件分类（文档开标签、图片/其他插入）。
Mermaid 报错定位在 `format::mermaid_diagnostics`（行号+问题种类，
预览在图下红字提示）；公式矩阵环境 `pmatrix/bmatrix/cases/...`
解析为 `MathToken::Matrix` 原生绘制，分式可嵌套。GBK 文件保存前
`encode_checked` 检查不可表示字符（如 emoji 需 GB18030 四字节），
报错列出字符而不是静默改写。功能开关新增 `paste_table` /
`drop_files` / `pinyin_search` 三项注册表 id，入口全走统一分发。

## 已知限制

每次按键会重新分段并匹配段落 ID，大文档性能尚未测量。
若出现卡顿，应改为增量分段或做防抖。
