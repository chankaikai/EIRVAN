# EIRVAN 官方 API（v1）

## 插件

插件放在工作空间 `Plugins/<文件夹>/`，含 `eirvan.plugin.json` 与 `plugin.wasm`（或 `plugin.wat`）。

Manifest 字段：`schema_version: 1`、`id`（反向域名，如 `com.example.demo`）、`name`、`version`（语义化）、
`author`、`compatibility.api_versions: ["1"]`、`permissions`（不允许 `*`/`all`）、
`commands`（数组，每项 `id`）。

命令导出：WASM 导出与命令 id 同名的函数，签名 `() -> i32`，返回值显示在状态栏。
插件须导出 `memory`。沙箱限制：燃料 5000 万、内存 16MB、无文件/网络访问。

宿主 API（import 自 `env`）：

- `host_log(ptr, len)`：输出日志（最多 100 条、每条 8KB）
- `doc_len() -> i32`：当前文档字节数，需 `documents.read`，否则 -1
- `doc_read(ptr) -> i32`：把当前文档 UTF-8 写进插件内存，需 `documents.read`
- `doc_append(ptr, len) -> i32`：追加文本到当前文档，需 `documents.write`，单次上限 64KB

市场清单：`Plugins/catalog.json`，数组每项 `id/name/version/description`。

## 公告

`Announcements/*.json`，字段：`id`、`revision`、`title`、`summary`、`body`、`category`、
`severity`（Info/Notice/Important/Critical）、`published_at`、`expires_at`（可选）、
`rollout`（0–100 灰度，默认 100）、`signature`（Ed25519 hex，可选）。

签名载荷：`id|revision|title|summary|body|published_at`。可信公钥放
`.eirvan/settings/announcement-pubkey.txt`（32 字节 hex）；配置后未签名/签名无效的公告不展示。

## 更新

`Updates/latest.json`，字段：`version`、`notes`、`download_url`、`sha256`、`platform`、
`rollout`（灰度）、`signature`（可选）。签名载荷：`version|notes|download_url|sha256`，
可信公钥 `.eirvan/settings/update-pubkey.txt`；配置后签名无效不提示更新。只提示，不自动安装。

## 远程配置

工作空间 `config.json`：`{"features": {"announcements": true, "updates": true, "plugins": true}}`，
false 关停对应系统；文件缺失/格式错误默认全开。

## 代码运行

文档内 ```python / ```js 代码块可由「运行代码块」执行：子进程、5 秒超时、输出上限 64KB。
不是强沙箱，不要运行来路不明文档的代码。
