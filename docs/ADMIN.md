# EIRVAN 运维手册（管理后台清单）

当前无在线后台，运维通过文件下发；格式见 `docs/API.md`。

## 发公告
1. 写 `Announcements/<id>.json`（字段见 API.md），revision 递增会让已读用户重新看到未读。
2. 灰度：先 `"rollout": 10`，观察后逐步 30/50/100；同一工作空间分桶稳定。
3. 签名（推荐）：Ed25519 私钥种子离线保管，公钥 hex 下发到用户
   `.eirvan/settings/announcement-pubkey.txt`；公告带 `signature`。私钥泄露立即换钥并公告。

## 发更新
1. 写 `Updates/latest.json`：version/notes/download_url/sha256/platform。
2. 灰度同公告 rollout；签名载荷 `version|notes|download_url|sha256`，
   公钥 `.eirvan/settings/update-pubkey.txt`。
3. 客户端只提示不自动安装；回滚 = 把 latest.json 版本改回旧版。

## 远程关停
`config.json` 的 features 置 false 可关停公告/更新/插件命令（应急用）。

## 插件市场
维护 `Plugins/catalog.json` 清单；上架前核 manifest 权限，过宽权限（*）会被客户端拒绝。

## 密钥管理
- 公告与更新用两把独立 Ed25519 密钥，私钥种子绝不进仓库/工作空间。
- 换钥流程：新公钥随版本下发 → 旧钥签名公告通知 → 停用旧钥。

## 待建（在线后台）
公告/更新/配置/市场的在线下发与统计、插件审核流、增量更新与自动回滚、正式安装包签名。
