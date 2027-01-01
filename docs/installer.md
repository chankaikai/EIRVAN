# 安装与系统集成

EIRVAN 只推安装版：用户从官网或 Release 下载
`EIRVAN-Setup-<版本>.exe` 双击安装，装进当前用户目录并注册
Windows 集成，全程不需要管理员权限。不再提供免安装版；Release
里的裸 `eirvan-windows-x64.exe` 与 `*.bsdiff` 只是软件内增量/全量
更新的载荷（签名清单指向它、下一版补丁对它做 diff），不要单独
下载使用，也不要改名。

## 安装方式

| 方式 | 入口 | 说明 |
| --- | --- | --- |
| 安装包（正式路线） | Release / 官网下载 `EIRVAN-Setup-<版本>.exe` | Inno Setup 安装程序，release workflow 打 `v*` tag 时自动编译并附到 GitHub/Gitee Release；官网下载按钮由脚本从最新 Release 资产解析安装包直链。装到 `%LOCALAPPDATA%\Programs\EIRVAN`，向导里可选文件关联/右键菜单/桌面快捷方式/开机启动 |
| 脚本（开发/自用） | `installer/双击安装.cmd` 或 `Install-EIRVAN.ps1`（+ 同目录 `eirvan.exe`） | 复制到同一目录，再由 exe 自己注册集成；`Install-EIRVAN.ps1` 可带 `-AutoStart` / `-NoShortcuts` / `-NoAssociation` / `-NoContextMenu` / `-Quiet` / `-ExePath`。不再作为对外下载提供 |
| Inno 配置 | `installer/eirvan.iss` | 手工编译：`iscc /DAppVersion=<版本> /DSourceExe=<eirvan.exe 路径> eirvan.iss` |
| 软件内开关 | 设置「关于」→「系统集成」 | 四个开关随时改，状态从注册表/快捷方式实读 |

注册表布局的单一来源是 `crates/settings/src/install.rs`（纯计划 +
单测）；安装脚本只复制文件，然后运行
`eirvan.exe --register-integration`（可加 `--autostart` /
`--no-association` / `--no-context-menu` / `--no-shortcuts`）。
`eirvan.iss` 是同一布局的打包版镜像，改 ProgId/键名时两边同步。

## 注册了什么（全部 HKCU，当前用户）

- **文件关联**：ProgId `EIRVAN.Markdown`（.md）/ `EIRVAN.Van`
  （.van），含图标与 `shell\open\command`；扩展名
  `OpenWithProgids` 登记（「打开方式」里出现）；扩展名默认值指向
  ProgId；`Software\EIRVAN\Capabilities` +
  `RegisteredApplications` 登记，Windows 设置「默认应用」列表里
  能选 EIRVAN。注意：用户已选过默认应用时 Windows 用
  `UserChoice` 哈希保护，软件不能擅自抢走——这时去「默认应用」
  里手动选一次即可。
- **右键菜单**：`*\shell\EIRVAN.Open`（所有文件）、
  `Directory\shell\EIRVAN.Open`（文件夹）、
  `Directory\Background\shell\EIRVAN.Open`（文件夹空白处），
  文案「用 EIRVAN 打开」带图标；右键文件夹把该文件夹作为仓库
  打开，空白处用 `%V` 传当前文件夹。
- **开机启动**：`HKCU\...\CurrentVersion\Run` 值 `EIRVAN` =
  `"…\eirvan.exe" --autostart`。默认关，安装时询问或设置里开。
- **快捷方式**：桌面 `EIRVAN.lnk`；开始菜单 `EIRVAN\EIRVAN.lnk`
  与 `卸载 EIRVAN.lnk`（经 PowerShell `WScript.Shell` 创建，
  桌面路径走 `GetFolderPath('Desktop')`，OneDrive 重定向桌面
  也能落对位置）。
- **卸载入口**：`HKCU\...\Uninstall\EIRVAN`（DisplayName/版本/
  图标/InstallLocation/UninstallString/QuietUninstallString/
  NoModify/NoRepair/EstimatedSize），Windows「应用」列表可见。

## 卸载

Windows 设置「应用」→ EIRVAN、开始菜单「卸载 EIRVAN」或
`installer/双击卸载.cmd`，最终都运行已安装 exe 的 `--uninstall`：
清掉关联、右键菜单、开机启动、快捷方式与卸载入口；若 exe 正位于
`%LOCALAPPDATA%\Programs\EIRVAN`，再起一个延迟脚本在进程退出后
删掉安装目录（从别处运行 `--uninstall` 只注销、不删目录）。
用户数据 `%APPDATA%\EIRVAN`（设置、布局）保留，重装后还在。
`--unregister-integration` 只注销集成、不删程序。

关掉单个开关时只删自己写的东西：扩展名默认值与 Run 值都带
「仍是我们的值才删」的保护，不会误删后来别的软件设的默认。

## 更新（增量优先、全量兜底）

已安装的软件在软件内自动更新，不需要重新下载安装包：

1. CI 打包（`crates/pack`）对最近 3 个 Release 的
   `eirvan-windows-x64.exe` 用 qbsdiff 生成
   `editor-v<旧>-to-v<新>.bsdiff` 增量补丁（补丁不比全量小就跳过），
   连同安装包、全量载荷与 `artifacts.json`（大小/blake3 清单，
   含安装包条目）一起发布到 GitHub 并镜像 Gitee。
2. 发布者在私有仓后台把 `artifacts.json` 签进 channel 清单
   （全量 artifact + patches 的 `from_blake3`）。
3. 客户端（`crates/update`）按当前 exe 的 blake3 匹配补丁：
   命中就只下载补丁、qbsdiff 还原并校验大小/blake3；补丁缺失、
   下载失败或还原对不上，一律自动改下全量载荷再校验。校验不过
   的字节永不落地替换；替换后启动失败会自动回滚上一版。

## 代码签名（发布者待办）

CI 里没有代码签名证书，安装包与 exe 目前未签名，首次运行
Windows SmartScreen 会警告。正式分发前由发布者用自己的证书
签名 `EIRVAN-Setup-*.exe`（最好连同 `eirvan.exe`），命令示例见
`installer/eirvan.iss` 头注释；证书与私钥不进仓库、不经 CI
明文传递。

## 已知边界

- 多选多个文件右键打开会起多个进程（暂无单实例转发）。
- Inno 版卸载不会清扩展名默认值（Inno 无条件删除语义），
  ProgId 被删后 Windows 会回退到「打开方式」选择；脚本版与
  软件内开关有上述保护删除。
- 界面与注册表实效无法在 Linux 验证，靠单测（计划/转义/解析）
  + Windows CI + 用户实机确认。
