# 插件开发说明（声明式插件）

应用内版本（设置「插件」→「插件开发文档」，可复制示例清单、
导出 Markdown）在 `crates/plugin/src/docs.rs`，是本文的用户版；
插件模型变化时两处同步改。

EIRVAN 插件是**纯数据**：一个 `plugin.json` 清单声明它贡献的命令、
面板和导出格式，宿主用内置动作执行。插件不执行任何代码——没有
脚本运行时、没有原生库加载。执行第三方代码（脚本/原生）必须先单独
设计安全模型（沙箱、签名、资源限额），本轮不放开。

## 安装位置与包格式

- 插件目录：用户数据目录 `plugins/`（Windows 为
  `%APPDATA%\EIRVAN\plugins\`），每个插件一个子目录，内含
  `plugin.json`。
- 导入：设置页「插件」一节「导入插件包」，接受 `.zip`（根目录含
  `plugin.json`，可带数据文件，永不执行）或裸 `plugin.json`。
  导入先校验清单，坏包拒绝且不写任何文件；解压防路径穿越，
  包大小/文件数有上限。同 id 已存在时拒绝，先删旧的。
- 导入后插件默认**禁用**、权限**全部未授予**，用户在设置里启用
  并逐项授权。启用/授权状态存 `plugins/state.json`，与插件包分离，
  更新插件包不会悄悄扩大授权。

## 清单格式（schema 1）

```json
{
  "schema": 1,
  "id": "your.name.plugin",
  "name": "显示名称",
  "version": "1.0.0",
  "author": "作者",
  "description": "一句话说明",
  "permissions": ["read_document", "commands"],
  "contributes": {
    "commands": [
      {
        "id": "word-count",
        "title": "字数统计",
        "keywords": "word count 字数",
        "action": { "kind": "word_count" }
      }
    ],
    "panels": [
      { "id": "main", "title": "我的面板", "lines": ["静态说明文字"] }
    ]
  }
}
```

- `id`：小写字母、数字、`-`、`_`、`.`，最长 64。
- 命令/面板 id 在插件内唯一，规则同上。

## 权限模型（默认最小权限，逐项授权）

| 权限 | 含义 |
| --- | --- |
| `read_document` | 读取当前文档文本/标题（统计、导出） |
| `modify_document` | 修改当前文档（插入模板、全文替换） |
| `commands` | 注册命令（工具搜索 + 功能区「视图」插件组） |
| `panels` | 注册面板（设置页打开的声明式面板页） |
| `export_file` | 导出文件——只能经宿主保存对话框写用户选定的路径 |

清单必须**预先声明**全部要用的权限；命令用到未声明权限的清单在
校验阶段直接拒绝。用户只授予子集时，需要未授予权限的命令不执行。

## 贡献点与受限动作

命令动作是封闭集合，全部由宿主实现：

| `action.kind` | 作用 | 需要权限 |
| --- | --- | --- |
| `word_count` | 显示当前文档字符/词/行数 | read_document |
| `insert_template` | 文末插入模板（`{{title}}`、`{{date}}` 宿主替换） | modify_document |
| `replace_all` | 全文替换 `find` → `replace` | modify_document |
| `export_text` | 模板（`{{title}}`、`{{content}}`）导出为指定扩展名，经保存对话框 | read_document + export_file |

面板是声明式静态行 + 该插件命令按钮，不支持标记语言或脚本。

## 安全边界

- 所有插件入口（设置、功能区、工具搜索、面板按钮）走统一命令
  分发，先查远程功能开关 `plugin`：后台关掉后插件全停。
- 执行时再查：插件已启用 + 命令所需权限已逐项授予。
- 加密文件夹里的文档不向插件开放（即使已解锁），防明文泄露。
- 插件不能直接碰文档对象或文件系统；导出只能写用户在对话框里
  选的路径。
- 示例插件（字数统计/导出纯文本/插入落款）可在设置页一键安装，
  清单见 `crates/plugin` 的 `example_manifest`。

## 插件商店目录（在线预留）

商店目录是一个 JSON 文档（schema 1，`plugins` 数组），条目含
id/名称/作者/描述/版本/权限清单，以及内嵌 `manifest` 或
`download_url`（裸 `plugin.json`）+ `blake3` 哈希和/或
`signature`（Ed25519 发布者签名，hex）。客户端拉取
`release/plugin-store.json`（Gitee 优先、GitHub 镜像，签名清单
`plugin_store_url` 可覆盖），校验目录与条目（权限清单必须与
插件清单一致，少报即整目录拒绝），下载后先验哈希/签名再解析
清单，两者皆无拒绝安装。装好默认禁用、零授权。主题商店目录
同理（`release/theme-store.json`，`theme_store_url` 可覆盖，
条目为主题包内嵌或 download_url + 哈希/签名）。
