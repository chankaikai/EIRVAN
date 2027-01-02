# EIRVAN 协作经验与项目规则

给所有参与 EIRVAN 的 AI 助手（Muse、Claude Code 等）和开发者。开工前先读本文件，再读 `docs/architecture.md`。

## 铁律：犯错必须留经验

协作中只要犯了错并纠正（例如用错 GPUI 焦点处理、忽略 GPU 渲染性能陷阱、编造不存在的 API），纠正完**必须**在下方「经验记录」追加一条，写清：日期、现象、根源、以后怎么做、怎么验证。不许只改代码不记经验；同类错误第二次出现，说明记录没写清，要补强原条目。

## 项目分类（2026-12-29 用户定）

框架、主题、系统语言（支持 10 国原生语言）、更新、设置、插件、UI，各成一类，不混放：

- **框架**：工作区/Dock、面板注册、布局模型。工作区布局文件必须是带版本号的独立文件，可单独导出/导入，后续用户数据导出直接打包它。
- **主题**：纯数据，不执行代码；下载需校验签名。
- **系统语言**：国际化独立一类，跟随系统语言，设置里可手动切换；界面文案不许写死在 UI 代码里。
- **更新**：`crates/update`（只验签）+ `crates/update-ui` + `crates/pack`（CI 打包）；发布者后台、签发与服务端在私有仓库 `chankaikai/eirvan-admin`，不在本仓。
- **设置**：用户数据（语言、主题、布局等）独立存储，是后续用户数据导出的主体。
- **插件**：先留接口边界；插件不许直接碰文档与文件系统，执行第三方代码前必须单独设计安全模型。
- **UI**：只负责呈现与把操作转成调用，不存业务状态。

## 已知约束

- 仅 Windows；界面无法在 Linux 上实机验证，靠 Windows CI（fmt、clippy `-D warnings`、测试、release 构建）+ 用户实机确认。没实机验过的界面行为不许说「已验证」。
- 依赖锁定：`gpui =0.3.0`、`gpui_platform =0.3.0`、`gpui-component =1.2.0`、`gpui-kit-assets =1.2.0`，版本统一写根 `Cargo.toml`。
- 除 `update-ui` 外，`crates/*` 不依赖 GPUI；禁止 `unsafe`；磁盘格式改动先更新 `docs/van-format.md`。
- **不使用任何 webview**（2026-12-30 用户硬约束）：整个 EIRVAN 全原生 GPUI，骨架及后续（预览、手册翻页、扇形卡片等）都不许引入 webview 或用 HTML 渲染界面；`docs/reference/` 里的 Demo HTML 只是视觉参照。
- **功能开关万无一失**（2026-12-30 用户硬要求）：发布者后台（私有仓库 `chankaikai/eirvan-admin` + 更新清单）能开启/关闭/热更新软件里所有功能；关掉某功能后任何入口都不能触发（菜单栏、快捷键、选项卡功能区、右键、拖拽等）。所有命令走统一命令分发层并在分发处查功能开关，UI 入口只调分发、不直接调 Session；入口显隐/禁用只是表现层，不能作为唯一防线。新功能先登记进 `eirvan_update::FEATURES` 注册表（私有仓后台自动同步），再接分发。
- **指南增量维护**（2026-12-30 用户硬要求）：每写好一个功能，就往指南内容（`crates/guide`）补一个条目（分类/标题/入口位置/具体用法），并在交付报告里告诉用户该功能在哪里。

## 经验记录

### 2026-12-29 gpui-kit skill 与实际依赖对不上

- 现象：`.claude/skills/gpui-kit` 假设应用只依赖 `gpui-kit` 单 crate（`gpui_kit::component` 等），照抄示例会写出本项目不存在的路径和 API。
- 根源：本项目实际是 `gpui` + `gpui-component` 分开的 crate，skill 是通用文档，不是本项目的真相。skill 本身也明确要求：永不编造 API、到当前源码查真实签名、不把 React/CSS/旧版 GPUI 的写法类推过来（skill 的 Non-negotiables 与 Coding Guides「Rules for coding agents」）。
- 以后怎么做：先读 skill 的 Coding Guides / Design Guides 对应章节，再到锁定版本 1.2.0 的源码核对签名；路径先翻译（`gpui_kit::component::dock` → `gpui_component::dock`）。行为归 `gpui-base`、呈现归 `gpui-component`、产品逻辑归应用层，不越界（Coding Guides「Architecture at a glance」「Behavior and presentation boundary」）。
- 验证：编译通过且 clippy 零警告才算 API 用对；改动前能说清行为归谁、呈现归谁。

### 2026-12-29 GPUI 事件与拖拽：cx.listener、订阅生命周期、不要乱停传播

- 现象：直接操作底层事件处理拖拽，容易留下未释放的订阅/引用，造成内存泄漏和重复触发；随手 `stop_propagation` 还会把菜单、选择、拖拽和窗口级命令一起弄坏且难排查。
- 根源：回调与订阅的生命周期没跟实体对齐。按 skill：`cx.listener` 是把回调绑到当前实体 `&mut self` 的方式，用于 `on_click`、`on_action` 等元素事件处理（references/gpui/context.md）；订阅被 drop 就取消，要么存进结构体字段跟实体同生共死，要么明确理由才 `.detach()`（references/gpui/event.md「Subscription Lifetime」）；异步任务捕获弱实体，避免把已关闭的视图强行留住（Coding Guides「Async work and side effects」）。
- 以后怎么做：GPUI 中处理拖拽等元素事件必须使用 `cx.listener`，不直接操作底层事件；Dock 自身的拖拽几何与落点由 `gpui-base` 负责，应用层不重造。指针专属行为用指针回调，可绑键/进菜单的命令用 Action，同一命令只建模一次（Coding Guides「Events, actions, and focus」）。只有嵌套交互必须阻止父级处理时才停传播，不许 blanket 停传播。
- 验证：反复拖拽/开关面板后无重复响应、无残留高亮，关窗无 panic；菜单、选择、快捷键在拖拽改动后仍可用。

### 2026-12-29 面板化时编辑器状态不能重建（预防）

- 现象：把编辑器包进 Dock 面板后，如果面板拖动/关闭导致 `EditorState` 实体被销毁重建，光标、撤销栈、未保存内容会丢。
- 根源：状态归属与保留身份没定清。按 skill：每份状态放在能保证它正确的最窄归属里，领域状态归模型/功能视图，可复用行为状态归组件自己的状态类型（Coding Guides「State ownership」）；`ElementId` 是行为的一部分，重复元素用稳定的领域 ID，不用列表下标或翻译后的文案当身份（「Stable identity」）；不许每帧重建实体、订阅和焦点句柄（「Performance rules」）。
- 以后怎么做：`EditorState` 与 `Session` 由顶层视图持有，面板只持有句柄；关面板只是隐藏，不销毁状态。焦点归属要明确：键盘交互的实体保留 `FocusHandle`，打开浮层转移焦点、关闭恢复，不在 `render` 里无条件抢焦点（「Events, actions, and focus」）。
- 验证：编辑中拖动/合并/关闭再重开编辑面板，内容、光标、未保存标记都在；键盘快捷键在面板切换后仍落到正确区域。

### 2026-12-29 预览全量重渲染的性能陷阱（已知限制）

- 现象：当前每次按键都会重新分段、匹配段落 ID，预览全量重渲染；大文档性能尚未测量（见 `docs/architecture.md` 已知限制）。
- 根源：没有增量分段和防抖，GPU/CPU 成本随文档大小线性涨。按 skill 的性能规则：不在 `render` 里改状态或无条件 notify（会形成永久重绘循环）；状态变更后只 notify 最窄的归属实体；不为迁就闭包克隆大字符串/大集合；长列表虚拟化只渲染可见区；加缓存前先测量，缓存必须有明确的失效归属（Coding Guides「Performance rules」「State ownership」）。
- 以后怎么做：涉及预览/分段的改动先想增量与防抖，面板隐藏时不做无谓渲染；昂贵解析放后台执行器，结果带版本号，过期结果丢弃不应用到新状态（「Async work and side effects」）。声称性能没问题前先测大文档。
- 验证：大文档连续输入无明显卡顿，或明确记录测得的数据；无 notify 重绘循环。

### 2026-12-29 侧栏是工作区区域，功能是面板（理解纠正）

- 现象：Muse 把「右侧栏放时光机+批注」当成固定分工向用户确认，用户纠正：时光机、批注只是功能，点开默认出现在右侧工作区，不是右侧栏的固定内容。
- 根源：把 Adobe 式工作区的「区域」和「面板」混为一谈。
- 以后怎么做：左右侧栏是 Dock 工作区区域，功能以面板形式打开，各有默认落点（时光机/批注默认右侧），可拖走、分离、关闭；讨论布局时说默认落点，不说某栏「放」某功能。规格见 `docs/workspace-framework.md`。
- 验证：关掉时光机面板后右侧工作区为空或显示其他面板；再点开时光机默认回右侧（或上次位置，以框架文档为准）。

### 2026-12-30 源码/预览是两种模式三种功能（理解纠正）

- 现象：Muse 把编辑区模式理解成「源码+预览 → 仅源码 → 仅预览」三模式循环，用户纠正：共两种模式、三种功能。
- 根源：没分清模式层级——状态栏管模式，右下角滑钮管源码模式内的功能。
- 以后怎么做：状态栏只显示源码模式/预览模式两种，点击互切；预览模式整页预览；源码模式内右下角左右滑动按钮切仅源码（左）与源码+预览（右）。规格见 `docs/workspace-framework.md`。
- 验证：状态栏文案永远只有两种；仅源码与源码+预览之间切换不经过预览模式。


### 2026-12-30 搜索互通铁律（用户追加）

- 搜索工具能连的都连上：工具搜索索引全部功能命令；文件搜索
  接全文/标签/收藏并有范围选项联动；所有新功能入口（菜单/
  选项卡/右键/快捷键/工具搜索/设置页）一致走统一分发查开关。
- 以后怎么做：新功能同步清单再加两项——⑤工具搜索条目（标题+
  中英文关键词）；⑥能连的搜索面都连上（文件类功能进文件搜索
  范围/命中原因，命令类进工具搜索）。缺任何一件不算交付。
- 验证：交付报告列明工具搜索条目与搜索面连接情况。

### 2026-12-30 新功能同步更新清单（用户定）

- 现象：用户实机后要求功能区按钮要有图标+文字，并强调后续写新功能时及时更新。
- 以后怎么做：每写好一个功能，同一刀内同步完成四件事——①功能注册表登记（`eirvan_update::FEATURES`，走统一分发查开关）；②入口图标（功能区/菜单等入口图标+文字，文字可隐藏开关在设置里）；③指南条目补一条并写清入口位置；④框架文档同步。缺任何一件不算交付。
- 验证：交付报告逐项列明注册表 id、图标、指南条目、文档更新。

### 2026-12-30 rodio 0.21 API 与旧版不同、图标默认包不含全部 IconName

- 现象：按旧版 rodio 写法 `OutputStream::try_default` / `Sink::try_new`
  编译失败（0.21 改为 `OutputStreamBuilder::open_default_stream` +
  `Sink::connect_new(stream.mixer())`，`SamplesBuffer::new` 参数是
  普通整数别名）；另发现 `gpui-kit-assets` 的 `Assets` 默认包只含
  default-icons.txt 的 108 个图标，`IconName` 枚举却是全目录，
  功能区/文件树用的 FilePlus/FolderTree/Volume2 等不在默认包里会
  加载不到。
- 根源：凭记忆写第三方 API、以为枚举存在等于资产已嵌入。
- 以后怎么做：新依赖先看锁定版本源码签名再写调用；新增图标时确认
  它在默认包内，不在就用 `icon_assets!` 选入并与默认包组合成
  AssetSource（见 apps/eirvan/src/main.rs 的 AppAssets），不整包
  嵌入全目录（7MB+）。
- 验证：cargo check/clippy 过；实机看功能区与喇叭图标是否显示。

### 2026-12-30 notify_all 重入自身实体导致切换语言/主题闪退

- 现象：设置里切换语言或主题程序直接闪退；设置开关同理有风险。
- 根源：`SharedState::notify_all` 遍历所有窗口实体逐个
  `entity.update`，而调用方正处在其中一个窗口实体的 update
  里（按钮 listener / dispatch），对自身实体重入 update，
  GPUI 借用检查 panic。另有两处同类：render 里重建输入框
  并 set_value 触发事件改状态；`follow_moved_all` 末尾误写
  递归调用自己（应为 `follow_moved`），重命名/移动必栈溢出。
- 以后怎么做：跨窗口通知一律 `cx.defer` 到本轮 effect 周期
  结束再逐个 update/notify，永不在实体 update 内 update
  同一实体；render 只读状态不改状态，重建实体/订阅放
  `on_next_frame`；写「对所有窗口做 X + 对自己做 X」的
  辅助函数时检查末尾调用的是单数版不是自己。
- 验证：反复切换语言/主题/设置开关不崩、多窗口一致；
  重命名与拖拽移动文件夹后标签与文件夹标签页跟随新路径。

### 2026-12-30 徽标口径与名字点击判定

- 现象：文件夹卡片右下角数字里面有子文件夹也显示 0；双击名字重命名
  与双击打开容易冲突。
- 根源：大卡徽标只数直接文件，左栏徽标数全部子项，两处口径不一致；
  名字区域没有单独的点击判定。
- 以后怎么做：徽标统一为直接子项总数（文件 + 子文件夹，隐藏
  `.eirvan`），新建/删除/移动后统一 refresh 并让轮询跟踪徽标目录
  mtime；名字区域双击或单击已选中条目的名字进重命名，卡片/格子
  其他区域双击打开/进入，Ctrl/Shift 点击永不触发重命名。
- 验证：只含子文件夹的文件夹徽标非 0（有回归测试）；双击名字
  重命名、双击口袋进入、Ctrl 多选点名字不误入重命名。

### 2026-12-30 右键死区与抽屉按钮重复（实机纠正）

- 现象：文件夹页只有卡片附近能右键，右侧/下方大片空白右键
  没反应；左右抽屉按钮各出现两个（外壳边缘 + Dock 标签栏）。
- 根源：右键处理挂在只包住内容的滚动容器上，容器外的空白
  没有任何处理；Dock 皮肤默认自带标签栏折叠按钮，与外壳
  边缘按钮重复。
- 以后怎么做：工作台类区域的外层元素必须铺满整个区域并在
  外层挂空白右键/框选，条目 stop_propagation 让条目菜单
  优先；用 DockSkin 时关掉皮肤自带折叠按钮
  （`set_toggle_button_visible(false)`），只留外壳边缘按钮。
  「…」面板菜单不是抽屉按钮，不要误删。
- 验证：工作台四角与大片空白右键都出空白菜单，条目上出
  条目菜单；左右各只有一个抽屉按钮且开/关与快捷键一致。

### 2026-12-30 重命名必须原地编辑名字文字（实机纠正）

- 现象：双击名字后在条目上方弹出命名行，用户说不符合习惯。
- 根源：上一刀只做到「在触发模块渲染输入行」，没做到 Windows
  式「名字文字本身变输入框」。
- 以后怎么做：重命名/新建一律原地编辑——输入框占名字文字的
  位置与宽度，不弹框、不在上方另起一行、不跳位；新建用占位
  条目出现在目标目录应有位置再原地命名。回车确认、Esc 取消、
  失焦确认（新建未输入离开则取消）；校验失败保留输入并在
  输入框下方原地提示+重新聚焦。编辑中其它命令先经分发层
  提交、失败吞掉命令，框选/拖拽/切标签不误触；输入框自身
  左右键 stop_propagation。失焦确认不许抢焦点（点哪 focus
  留在哪），只有回车/Esc 后焦点回文件面。
- 验证：左栏格子/列表、扇形卡名字与卡内文件、文件夹页三模式
  双击名字原地变框；空名/重名/非法字符保留输入出提示；点
  别处确认、Esc 还原。

### 2026-12-30 右键死区补强：同行右侧空白（实机纠正，补强上条）

- 现象：左栏文件夹格子及下方大片右键有菜单，但与文件夹同一
  行、文件夹右侧的空白右键没反应，拉大工作台宽度也一样；
  上一刀「外层铺满挂空白右键」没覆盖到这一块。
- 根源：空白处理只挂在滚动区/面板外层，网格行容器没有显式
  铺满宽度也没有自己的 hitbox，同行右侧空白不在任何带处理
  的元素 bounds 内（或面板元素没铺满 Dock 区域）。
- 以后怎么做：每一层都显式铺满（面板 size_full、网格/行容器
  w_full+min_w_0），且网格/行容器自身挂空白右键+框选处理，
  让同行右侧空白、格子间隙、头部空白都在带处理元素的 bounds
  内；条目 stop_propagation 保证条目菜单优先。文件夹页列表/
  小图标/大图标三种模式的行容器同样处理。自查右键覆盖时
  必须逐项点：条目上、同行右侧空白、格子间隙、头部空白、
  内容下方大片、四角。
- 验证：左栏与文件夹页各模式同行右侧空白右键出空白菜单，
  条目上出条目菜单，拉宽工作台后右侧空白仍有菜单。

### 2026-12-30 GPUI 无元素旋转，但 PathBuilder 可自绘旋转形状

- 现象：此前一直说「GPUI 无旋转变换，扇形靠位移模拟」，用户
  对照网页 Demo 质疑效果；查锁定版 gpui 0.3.0 源码发现低层
  paint API 有 `canvas` 元素 + `PathBuilder`（fill/stroke、
  add_polygon、rotate/translate/scale 变换）+ `window.paint_path`，
  自绘真旋转形状完全可行。
- 根源：把「元素/样式层无 transform」误当成「整个 GPUI 不能
  画旋转图形」，没查低层 paint API。
- 以后怎么做：视觉效果先分三层查——样式层、组件层、低层
  paint（canvas/PathBuilder/paint_quad/paint_image）；自绘形状
  的角度可由 with_spring 的 animator delta 驱动（animator 每帧
  重建子元素，canvas 闭包捕获当帧角度）；文字仍不能旋转，
  caption 类叠加文字保持水平并明说。预模糊纹理用 image crate
  构造 RenderImage（帧为 BGRA，记得换通道），按颜色量化缓存、
  设上限，不逐帧重算。
- 验证：扇形卡展开角度与 Demo 几何一致（有 fan_pose 单测）；
  反复悬浮/滚动不卡，纹理同色只生成一张（缓存单测）。

### 2026-12-30 组件库右键菜单是原生 HMENU，玻璃菜单必须自绘

- 现象：编辑器右键弹出组件库默认英文菜单（Go to Definition /
  Cut / Copy…），与文件区自绘半透明菜单完全两样；用户要求
  全软件右键统一毛玻璃、菜单项左对齐（快捷键靠右）。
- 根源：查 gpui-component 1.2.0 源码，Editor/Input/Textarea
  的 context_menu builder 返回 NativeMenu，Windows 上是 Win32
  TrackPopupMenuEx 原生菜单——能换菜单项、不能换表面质感，
  文案还走组件库自己的 locale。PopupMenu（菜单栏下拉）是
  GPUI 自绘并吃主题 popover 玻璃色，但同样不开放自定义表面。
- 以后怎么做：所有文本状态创建时 `.context_menu(false)` 禁用
  原生菜单（新建/重建处都要带，含 admin），外层挂右键打开
  自绘统一玻璃菜单（editor_view/glass_menu.rs：预模糊纹理+
  渐变+高光描边+软阴影，左对齐、子菜单/勾选/禁用/快捷键、
  钳制窗口、键盘上下回车 Esc）；菜单项一律走 Command 分发查
  开关（context_menu / text_edit 已登记注册表），文本操作先
  refocus 目标再 dispatch_action 组件库 Action。根元素挂
  Shell 兜底右键，专用区域 stop_propagation，不留死区。
- 验证：编辑器/输入框/文件区/标签页/设置/指南/空白处右键
  都是同一块玻璃菜单且左对齐；切主题菜单质感跟随；切语言
  菜单文案跟随；密码框剪切/复制禁用。

### 2026-12-30 标签拖拽在自身 update 内跨实体 update 闪退

- 现象：移动文档标签页闪退；文档库里乱点也有概率闪退。
- 根源：接收窗口的 mouse_up 在自身实体 update 中执行，
  resolve_tab_drag 又对来源窗口实体 `source.update(...)`；
  同窗口拖拽时来源就是自己，GPUI 实体已借出再 update 即
  panic（与 notify_all 重入同类）。另外 ActivateTab 对
  「当前标签」提前返回，没考虑 folder_active/settings/guide
  覆盖层，在文档库点当前文档标签毫无反应。
- 以后怎么做：跨窗口/跨实体状态迁移一律 `cx.defer` 到本轮
  update 结束后再执行；激活类命令的提前返回要把所有覆盖
  状态算进去。文档库是独立 Dock 面板（eirvan.library，
  默认中心与文档同组），可拖到左右工作台，不再只是文档
  面板内嵌视图。
- 验证：同窗口拖标签排序、拖出成窗、跨窗口合并都不闪退；
  文档库开着时点文档标签能切回，文档库面板能拖到两侧。

### 2026-12-30 悬浮动效要先点一下、颜色点变药丸

- 现象：文档库大文件夹/左栏悬浮动效必须先点一下才有；
  右键菜单颜色点被挤成药丸形。
- 根源：条目格子被 bounds canvas、图标层、名字层等子元素
  覆盖，GPUI `:hover`/`on_hover` 落在子层上不触发格子
  本身；扇形区同理被口袋/卡片覆盖。颜色点在 flex 行里
  没写 flex_none，行宽不够时被横向压缩。
- 以后怎么做：悬浮状态自己记（mouse_move 命中即置
  hover_entry/fan_hover，手动画背景），不依赖 :hover 穿透
  子层；固定尺寸小元素（圆点/徽标）一律 flex_none。
- 验证：鼠标直接放上去（不点击）左栏条目与大文件夹立刻
  有动效；颜色行再窄圆点也是圆的。

### 2026-12-30 元数据 key 路径拼写不一致时颜色「点了不变」

- 现象：右键第一个文件夹有时没有「文件夹颜色」行、有时
  点了不变色。
- 根源：三处叠加——is_dir 判定只查 tree_cache，文件夹页
  条目不在缓存时被当文件；菜单高度估算一律按普通行算，
  颜色行可能落在可视区外；VaultMeta::key 用 strip_prefix，
  映射盘/符号链接/大小写两种拼写时失败，update 静默 Ok
  不写盘，看起来像没变色。
- 以后怎么做：条目类型判定多源兜底（缓存+文件夹页卡片）；
  菜单高度按行类型估算；元数据 key 先 canonicalize 再
  strip，写失败要报错不能静默。
- 验证：从左栏与文档库两种入口右键同一文件夹，颜色行
  都在、点选立刻变色且重启后还在。

### 2026-12-30 玻璃菜单选完不关 + 底部被遮挡（实机纠正）

- 现象：源码/预览等多个模块右键选了条目菜单还挂着不消失；
  靠底部右键时菜单下半截被窗口边缘遮住；菜单字大行高、
  质感不如第一版。
- 根源：两处叠加——①菜单项点击只 `dispatch(command)`，关菜单
  靠每个 Command 处理器自己写 `context_menu = None`，一半以上
  处理器没写（预览编辑/批注、插入文件、切模式、标签页打开/
  关闭、设置/指南/外壳菜单、复制剪切粘贴、置顶收藏、显示方式
  等），dispatch 提前返回的（已激活标签、功能被远程关）更不会
  关。②菜单高度按 34px/行估算，但 GPUI 默认行高是字号的
  φ≈1.618 倍，14px 字实际行高约 36.7px（含间距），长菜单
  低估几十像素，钳制位置算错、底部溢出窗口；限高滚动也没有
  滚动句柄、键盘光标不会跟随滚动。
- 以后怎么做：菜单选中一律走单一入口 `run_glass_menu_command`
  先关菜单、恢复打开前焦点，再 dispatch，处理器不许再承担
  关菜单职责（子菜单展开、颜色行保留、取色器切换除外）；
  鼠标点击与键盘回车共用此入口。菜单行高固定 24px、字号
  12px，面板高度按行类型精确求和（不再估算，补强上条
  「按行类型估算」），放不下时向上/向左翻开，超窗限高并用
  ScrollHandle 真滚动（滚轮不穿透、方向键 scroll_to_item）。
- 验证：各模块右键任选条目（鼠标与回车）菜单立刻消失且命令
  生效、焦点回原处；窗口底部/右下角右键菜单完整可见；
  菜单比窗口高时滚轮与方向键都能滚到最后一项。

### 2026-12-30 标签拖拽闪退根源是 read 自身 leased 实体（补强上条）

- 现象：上一刀把 resolve_tab_drag 改成 defer 后，拖动标签页仍然
  拖不动、直接闪退（拖出分离窗口尤其明显）。
- 根源：GPUI 实体在 update 期间被 lease 出实体表，不只
  `entity.update` 重入 panic，`entity.read(cx)` 读自身同样
  double-lease panic（查 gpui 0.3.0 entity_map::read）。
  update_tab_drag 在接收窗口自身 update 里遍历 live_windows
  并逐个 read，包含自己，指针一过拖动阈值就崩；同类还有
  detach 异步回调里找目标窗口、promote_primary、编辑器
  Change 订阅找迁移后的标签、dirty_tab_under_any_window、
  close_vault 的脏检查——全是「遍历注册表读所有窗口」时没
  跳过自己。另有两处拖拽稳定性问题：mouse-up 落在所有窗口
  外时旧 drag 永不 resolve、之后拖不动；hover 标记是上一次
  mouse-move 的，快速甩出窗口松手会拿过期 hover 把分离
  误判成调序/合并。
- 以后怎么做：凡在自身 update/订阅回调里遍历 live_windows，
  先用 `entity.entity_id() != cx.entity_id()` 跳过自己，自己的
  状态直接用 self 字段读；新写跨窗口遍历先想「我现在是不是
  leased」。begin_tab_drag 无条件替换旧 drag；resolve 时用
  松手坐标复核 hover 是否仍在该标签行内，过期就当无 hover。
- 验证：同窗口拖调序、拖出成窗、跨窗口合并、合并后源窗口
  关闭、分离后在新窗口打字都不闪退；快速甩出窗口松手是
  分离而不是调序。

### 2026-12-30 hover 样式覆盖选中背景、名字命中区过大

- 现象：选中条目鼠标一悬浮深色选中阴影就消失；点名字右侧
  空白误触发重命名；框选时条目带外方框线。
- 根源：格子/行无条件挂 `.hover(bg muted)`，hover 样式在
  基础样式之后应用，把选中背景盖掉（手动 hover_entry 明明
  已排除 selected，:hover 没有）；entry_name 的 div 在父容器
  里被拉满整列宽，名字右侧空白也算名字；选中格子带
  border_1、扇形卡带 border_2。
- 以后怎么做：选中态只用背景+阴影、永不加外框；悬浮一律走
  手动 hover_entry 分 selected/未选中两档（选中悬浮略加深），
  不再叠无条件 `.hover()` 背景。名字元素 shrink-to-fit
  （父容器 flex 居中/左对齐、名字 min_w_0+max_w_full+截断），
  命中区只有文字本身，只有双击文字重命名。
- 验证：选中后悬浮底色保留并略深；框选全过程无外框；
  双击名字文字重命名、双击名字右侧空白是打开/进入。

### 2026-12-30 标题栏内按钮被 Drag hitbox 吞点击（公告没反应）

- 现象：标题栏右侧公告铃铛点击毫无反应、没公告也不弹；同排两个
  搜索框其实同样点不进去（用户只报了公告）。
- 根源：gpui-component 1.2.0 TitleBar 内层 bar 整条挂
  `window_control_area(Drag)`，其 hitbox 罩住全部子元素；GPUI
  `Frame::hit_test` 收集指针下所有 hitbox、只在 BlockMouse 处截断，
  Button/Input 都不 occlude，于是 Windows WM_NCHITTEST 回调在铃铛/
  搜索框上也返回 HTCAPTION，按下变成拖窗口，click 永不产生。
  `toggle_announcements` 与 `announcement_panel` 本身无条件开关、
  空时显示「暂无公告」，逻辑没坏，坏在点击根本没到。
- 以后怎么做：放进 TitleBar 的任何交互元素必须 `.occlude()`
  （BlockMouse）截断 hit test；自绘窗口按钮用
  `TitleBar::window_controls(false)` 隐藏自带按钮，按钮各自
  occlude + `window_control_area(Min/Max/Close)` 让 Windows 原生
  执行（贴靠布局/关闭提示照常），on_click 只作兜底；按下时
  `window.prevent_default()` 防止标题栏误判拖动。窗口控制不走
  命令分发/功能开关（OS 窗口管理非应用功能），关闭仍经
  `on_window_should_close`。
- 验证：实机点铃铛必弹公告栏（无公告显示暂无公告）、搜索框可点
  可输入、红黄绿三点悬停出符号且功能正常、标题栏空白仍可拖动、
  双击标题栏最大化/还原照常。Linux 上编译/测试验不了 caption
  hit test，必须 Windows 实机确认。

### 2026-12-30 文档库盖住文档面板时切标签/开设置全是隐形状态（补强标签拖拽条）

- 现象：打开文档库后切换不了标签页、点左下角齿轮开不了设置；
  上一刀修了 ActivateTab 对当前标签提前返回与 folder_active，
  实机仍报同样问题。
- 根源：文档标签条、设置/指南/插件整页都渲染在文档 Dock 面板
  （eirvan.document）内部；文档库面板默认与它同在中心标签组，
  库被选中时文档面板整个不渲染。activate_tab/OpenSettings 只
  翻 folder_active/settings_open 标志、不 select 文档面板，
  状态变了但用户看不见，齿轮再点只是把标志翻回去。叠加两处：
  document_content 在库面板已存在时仍按 folder_active 在文档
  面板里重复渲染 folder_view，点「文档」Dock 标签看到的还是
  文件夹（库拖到两侧则两边同显文件夹）；Dock 自带标签点击不
  经 dispatch，folder_active 与 Dock 实际显示面板无人同步，
  两套状态机越走越偏。齿轮本身没被覆盖层挡，dispatch 也没
  提前返回，坏在整页画在被盖住的面板里。
- 以后怎么做：凡是「切到某表面」的命令（激活/新建/打开文档、
  开设置/指南/插件整页、跳批注/大纲）必须同时 select 承载它
  的 Dock 面板（reveal_document_panel），只翻标志不算切换；
  整页覆盖层打开时保留 folder_active，返回时按它恢复库/文档
  （restore_surface_after_overlay）；Dock 标签点击靠 observe
  回调把实际显示面板同步回 folder_active（dock_folder_sync，
  两边同显时不干预，覆盖层期间点库标签视为离开覆盖层并关闭
  它）；同一内容只在一个面板渲染，文档面板内的 folder_view
  只作无库面板（Dock 关/面板已关）时的兜底。激活类提前返回
  还要算上「目标面板是否被盖住」（library_covers_document）。
- 验证：库在中心开着时点任意文档标签（及双击库中文件、Ctrl+Tab）
  能切且文档面板被带出；点齿轮开设置整页、返回恢复库；库拖到
  左右两侧后同样切标签/开设置/返回；点 Dock 的文档/文档库管理
  标签与 folder_active 一致。同步决策有 dock_folder_sync 单测；
  面板显隐是界面行为，Linux 编译/测试验不了，须 Windows 实机确认。

### 2026-12-30 选择/悬浮/搜索点击同类 bug（实机第八刀）

- 现象：先选中后框选不生效要点第二下；点空白不清选择；悬浮扇形
  要先点模块；工具搜索能搜到点不动；滑块只能点不能拖；选中发灰。
- 根源：①框选 entry mouse-move 把旧 `selection` 并回 base，旧选择
  永远清不掉；②悬浮只靠元素 on_hover/mouse-move，子层覆盖或
  dock/滚动祖先吞事件时不触发；③搜索结果用 on_click，mouse-down
  先触发输入框 Blur 关闭面板，click 永不到达；④滑块拖动只靠根
  mouse-move；⑤选中用主题 primary 低透明度叠玻璃底读成灰色；
  ⑥删除逐个起 PowerShell 弹 shell 窗口。
- 以后怎么做：框选集合 = base ∪ 当前相交，禁止并回旧 selection；
  悬浮在根 mouse-move 按记录 bounds 命中判定（fan child 优先、
  最小面积、校验仍可见）；浮层内可点行一律 mouse-down 执行；
  拖动跟随挂控件自身 + 根兜底；选中用固定明显蓝色按明暗调
  alpha；删除用进程内回收站 API（trash crate）不拉起 shell。
- 验证：先选中→点空白清、框选即时变、多选内点击收拢；不点击
  直接悬浮文件夹扇形展开、悬浮文件放大、单击打开跳标签；工具
  搜索点结果执行、× 清空；滑块拖动实时缩放；删除无窗口闪现且
  进回收站。界面行为 Linux 验不了，须 Windows 实机确认。

### 2026-12-30 侧 dock 面板不可拖/每帧全构建/ribbon 焦点冒泡（实机第九刀）

- 现象：文件/大纲工作区拖不出来合并分屏；8 万行移动窗口掉帧；
  功能区一些开关点了不显示工作区；框选松手才显示选中。
- 根源：①gpui-component `TabGroup::draggable = !locked &&
  !is_last_panel`，侧 dock 区域 alone 恒真，侧栏最后一块面板
  永远不可拖（`set_center_emptiable` 只管可关闭，治不了）；
  ②每帧构建所有 present 面板 + 预览快照/大纲全扫描，帧成本
  随文档大小线性增长；③ribbon 用 `window.dispatch_action`
  靠焦点链冒泡到根，焦点在 dock 面板等非根路径时到不了；
  ④框选时条目 mouse-move 把选择覆写为 base+当前条目，与
  矩形集合打架。
- 以后怎么做：面板一律放中心 split 树（每组有兄弟组），抽屉
  开关用面板 visible 标志，旧侧 dock 布局加载迁移；每帧只
  构建 displayed 面板，与文档大小成正比的快照/扫描按 session
  revision 缓存（批注变更也要 bump）；按钮一律直达
  `dispatch(Command)`，不用 dispatch_action 冒泡；框选期间
  条目 mouse-move 只能触发矩形重算，不得覆写选择。
- 验证：文件/大纲拖出合并分屏调大小、设置/插件面板同理；
  8 万行移动窗口；功能区每个开关点击必显示；框选拖动中
  选中实时变蓝。界面 Linux 验不了，须实机确认。

### 2026-12-30 面板内容不更新真根因：GPUI 子视图缓存（实机第十刀，补强悬浮/空白/框选多条）

- 现象：大图标悬停文件夹不显示扇形动画、必须先右键该模块后悬停才显示；
  左栏空白左键单击不清选择（右键新建却正常）；框选松手才显示选中。
  前几刀在事件层反复修（bounds 命中、mouse-move、空白处理铺满）都没根治。
- 根源：面板内容由 EditorView 每帧构建进 slot、DockPanel render 时取走，
  但 GPUI 对每个子视图做 prepaint/paint 缓存（gpui 0.3.0 view.rs
  `prepaint_view`：bounds/content_mask/text_style/opacity 不变且实体不在
  dirty_views 时直接 reuse 缓存，不调用 render）。EditorView 的
  `cx.notify()` 只脏 shell 自己，dock/tab group/panel 三层子视图全命中
  缓存，slot 里的新内容根本没被取走；右键菜单/tab 点击/改大小会脏
  dock 或改 bounds，缓存失效，内容才突然更新——所以像「先点一下才好」。
  事件其实一直到达，状态也一直正确，坏在呈现层没重渲染。
- 以后怎么做：凡是「父视图构建内容、子视图 slot 取走」的模式，填完
  slot 必须 notify 整条子视图链（dock -> tab group -> panel，group 在
  DockPanel::on_added_to 记录）；只 notify 父视图不算更新。shell 主动
  notify dock 时用标志位挡住 dock observe 的回弹 notify，防两边每帧
  互 notify 死循环。排查「状态对但画面不变」先查子视图缓存，再查事件。
- 验证：不点击直接悬停大文件夹立刻扇形展开；点空白立刻清选择；
  框选拖动中实时变蓝。界面 Linux 验不了，须 Windows 实机确认。

### 2026-12-30 列表全量构建 + mouse-move 风暴（列宽/滑块卡）

- 现象：列宽拖动卡、两列文件更卡、大小滑块也卡。
- 根源：每帧构建全部列表行（约 200 文件两组 + 左栏再一份，约 400 行
  ×约 15 元素）且高频鼠标每事件一次 notify 全 shell 重渲染；上一刀
  只做了整像素+变化才 notify，行数没减、事件没合并。
- 以后怎么做：长列表虚拟化（visible_list_range 只建可见+overscan，
  spacer 撑高）；拖动类更新合并到每帧一次 notify（queue_drag_frame），
  值即时更新、notify 等下一帧。
- 验证：visible_list_range 单测；实机两列拖列宽/滑块跟手。

### 2026-12-30 render 内 notify 不调度帧 + 拖拽跟随不能靠 hitbox（实机第十一刀，补强第十刀）

- 现象：第十刀后动画运行一会卡住不动（扇形/翻页/粒子全是）、框选选中
  不实时变蓝；悬浮指南拖不动、右下角缩放极卡且松手后移动鼠标还继续
  缩放；标签 B 拖回 A 标签旁松手不合并、要点一下才回去。
- 根源：三处叠加。①第十刀把 dock 链 notify 放在 shell render 里：
  draw 期间 `App::notify` 只把实体插入 invalidator 的 dirty 集合
  （gpui 0.3.0 `WindowInvalidator::invalidate_view`，draw_phase 非 None
  时不推 Effect、不置 dirty 标志），面板 prepaint 查的是本帧开始时
  排空的 `window.dirty_views`，所以新 slot 内容要到下一帧才被取走，
  而没有任何东西调度那一帧——指针一停，画面冻在上一帧，动画元素
  不再 layout、也就不再 request_animation_frame。②元素 mouse handler
  只在 hitbox 命中且未被 `occlude()`（BlockMouse）截断时触发：悬浮
  指南 occlude，根 move/up 在指针位于指南上方时永不触发，缩放只能
  在指针逃出指南 bounds 时一顿一顿更新，松手在指南上方则 drag 状态
  永不结束。③标签拖回时指针捕获把事件送回源窗口，但松手坐标在源
  窗口 bounds 之外，根 hitbox 不含该点，mouse-up 不派发，下一次点击
  的 mouse-up 才 resolve。
- 以后怎么做：面板链 notify 必须在 draw 之前（shell 自 observe 在
  effect 时 notify dock -> group -> panel，dock observe 用标志位防
  回弹成环），render 里只填 slot；动画在飞时 shell 自己有界
  request_animation_frame（hover 用时间窗，防静止悬停永久渲染）。
  一切拖拽跟随/释放走 window-global 监听（canvas paint 里
  `window.on_mouse_event`，不受 hit test 影响），并用
  `pressed_button` 兜底漏掉的 mouse-up；元素 handler 只做
  hover/落点这类命中语义。拖动类 notify 一律合并帧
  （queue_drag_frame），不逐 mouse-move 全量重建。
- 验证：悬停文件夹后指针静止扇形仍完整展开；框选拖动中实时变蓝；
  悬浮指南拖顶部条移动、拖右下角缩放跟手、松手即停；标签拖到另一
  窗口标签行松手直接合并。界面 Linux 验不了，须 Windows 实机确认。

### 2026-12-30 扇形卡 bounds 盖住口袋 + 玻璃 alpha 透字（实机第十二刀）

- 现象：点文件夹口袋直接打开里面的文件；扇形文字乱、重叠，
  文件夹透明能看到后面；悬停扇形卡争抢中间易误点；属性框
  显示时后面文件还能点；标签拖回位置不对。
- 根源：①扇形卡元素 bounds 延伸到口袋后面，口袋前层没有
  自己的鼠标处理，点口袋穿透到隐藏的扇形卡；根悬浮判定同理
  把口袋区算成扇形子项。②口袋/卡片用半透明 tint 叠加，
  邻卡 caption 透过缩略图显出来读成乱字。③悬停卡滑到扇形
  中间，指针扫过时每张都抢中间，落点与所见不一致。
  ④对话框遮罩没有 occlude，点击穿透到后面条目。
  ⑤标签拖回：幽灵标签偏移在光标后方、落点只认标签行薄带、
  插入标记推移后续标签使指数振荡、目标窗口坐标只在 render
  时刷新（刚移动的窗口偏位）。
- 以后怎么做：覆盖层（口袋/遮罩）必须自有鼠标处理或 occlude，
  不许靠"画在上面"挡点击；玻璃质感用预混合不透明色
  （opaque_mix）+ 渐变/高光/纹理，不用 alpha 透出后面内容；
  悬停放大只在原位，不抢位置；拖拽幽灵按抓取点贴光标，
  落点区给足容差，插入指数防抖，跨窗口坐标实时读平台窗口
  不用 render 缓存。GPUI Windows 无程序移动窗口 API
  （start_window_move 默认空实现），不要承诺源窗口跟随。
- 验证：点口袋只选中文件夹、扇形展开后点卡片才打开；扇形
  文字整齐不透字、悬停不抢中间；属性框 Esc/空格/点外关闭
  且后面点不到；Ctrl+滚轮列表↔小图标↔大图标；标签拖回
  标记处松手落位准确。界面 Linux 验不了，须 Windows 实机确认。

### 2026-12-30 框选跨滚动掉选 + 滑块被框选误触 + 换批连点开文件夹（实机第十三刀）

- 现象：多文件从底部框选向上翻页，已框选的掉选；框选拖到
  大小滑块上按住滑动会改缩略图大小；扇形左右换批快速连点
  会打开文件夹；左栏变窄文件名消失只剩大小；标签拖回掉帧。
- 根源：①框选集合每帧只按当前渲染 bounds 与窗口坐标矩形
  重算，滚动后条目离开矩形/虚拟化窗口就被算掉；②滑块
  mouse-move 在 scale_drag 为空时自行开始拖动，框选按住
  扫过滑块就接管；③换批按钮只 stop click，mouse-down 穿到
  口袋，连点成双击打开；④名称列 min_w_0 可被大小列固定宽
  挤到零；⑤标签拖回逐 mouse-move 全 shell notify + 每窗口
  克隆 bounds + 读实时平台窗口。
- 以后怎么做：框选滚动变化时冻结已选集合并入结果；拖动类
  控件只认自己 mouse-down 开始的拖动，move 只跟随不新建，
  且与框选互斥；口袋/覆盖层内的按钮必须吞 mouse-down；
  名称列保留可读最小宽、次要列先让位；拖拽跟随通知合并帧，
  跨窗口坐标/bounds 只在落点附近取。
- 验证：底部框选向上滚已选不掉；框选扫过滑块大小不变；
  换批连点十次不打开；左栏拉到最窄仍见截断文件名；标签
  拖回跟手。界面 Linux 验不了，须 Windows 实机确认。

### 2026-12-30 分离窗口重复建壳 + 每窗轮询（实机第十四刀）

- 现象：标签分离到新窗口后更卡、内存更大、拖不回去。
- 根源：detach 没用已有的 `WindowSeed`，先开空窗建占位
  Untitled 标签+EditorState 并恢复最近仓库全量加载文件树，
  再搬标签替换占位、二次 set_vault；每窗口还各有一个 3 秒
  仓库 mtime 轮询扫同一目录。重复构建+重复 IO 随窗口数放大。
- 以后怎么做：跨窗口迁移实体先取下再种子建窗，失败原位
  放回，永不建占位再替换；全局性轮询/定时器放 SharedState
  闸门去重，一窗做 IO、结果广播其余窗口（跳过 leased 的
  自己）。新窗口路径先查有没有现成种子/复用入口再写新流程。
- 验证：分离后新窗直接是原标签、源窗少一标签；开窗失败
  标签还在；多窗开着改仓库文件，各窗文件树都刷新。内存与
  跟手程度须 Windows 实机确认。

### 2026-12-30 扇形文字倾斜与背景模糊的 GPUI 边界（实机第十四刀）

- 现象：扇形卡文字正着、卡片斜着；背景要模糊度与区域透明度。
- 根源：GPUI 元素无旋转、glyph 绘制无旋转变换、也无真
  backdrop blur；但 `shape_line` 能拿到逐字位置，
  `paint_glyph` 能逐字落点。
- 以后怎么做：倾斜文字逐字沿倾斜基线 paint_glyph（字形
  本身正、整行斜），报告里明说这一层；模糊用预模糊图+
  主题色面纱 alpha 近似并缓存（键含文件名/裁剪/模糊档），
  不逐帧解码；区域透明度落到各区域底色 alpha。不要声称
  真旋转文字或真毛玻璃。
- 验证：扇形展开名字/大小/缩略随卡倾斜；背景模糊度
  0/50/100% 通透到玻璃白底；四种生效区域只铺对应带。
  界面 Linux 验不了，须 Windows 实机确认。

### 2026-12-30 合并重复功能面板：布局迁移与死代码清理（实机第十五刀）

- 现象：「文件」面板与文档库功能重复，用户要求去除文件面板、
  功能全转文档库、左栏默认文档库。只删面板注册会留下：旧布局
  文件里的 `eirvan.files` 叶变成未知面板、缩小/关闭工作区命令
  与工具搜索条目指向不存在的面板、左栏独立的显示方式/大小
  设置与译表键成死代码、指南仍写左侧文件网格。
- 根源：面板身份散落在布局 JSON、命令注册表、设置字段、i18n
  键、指南条目五处，合并功能时只改渲染层必然漏。
- 以后怎么做：合并/删除面板按清单走完五处——①布局加载时旧
  面板 id 原地迁移到新 id（同组同大小；已有目标面板时剪掉旧
  叶防重复，多余旧叶只留一个），导入旧布局同路径；②命令、
  工具搜索、缩小/关闭入口删干净或改指新面板；③被合并掉的
  独立设置字段删除并给旧设置文件迁移/默认值；④i18n 九表
  同步删键/改键/加键并保持 key 集合一致；⑤指南删旧条目、
  新条目写清入口位置，框架文档追加决定并标注被取代的旧描述。
  死代码用 grep 面板名/旧文案全仓扫一遍确认零残留（历史 dated
  记录除外，但要注明以新决定为准）。
- 验证：旧布局文件启动后左栏是文档库且位置大小不变、已有
  文档库时不出现两个；工具搜索搜不到已删面板命令；九表 key
  一致测试与指南测试通过；界面须 Windows 实机确认。

### 2026-12-30 编辑器不透明底色盖住背景 + 区域透明度不分生效区域（实机第十六刀）

- 现象：自定义背景在主区域不展示、主区域透明度调了没变化；
  裁剪选框手动调不了、滑杆滑不动；工作区缩小按钮找不到；
  扇形文字扭曲看不清；删除瓦片碎裂不如粒子消散。
- 根源：①gpui-component Editor 默认 appearance=true 自带
  不透明背景，画在背景层与 document_area 透明底之上；
  区域 alpha 公式不看 background_scope，覆盖与否都一样。
  ②裁剪滑杆是点左右半步进的假滑杆、设置百分比行是死条
  +加减按钮、选框无拖动处理。③缩小入口只在功能区/工具
  搜索。④扇形文字逐字沿 26° 基线、字形不旋转，阶梯扭曲。
  ⑤删除用大瓦片而非细粒子消散前锋。
- 以后怎么做：背景覆盖主区域时 Editor appearance(false)；
  区域透明/模糊先查 scope 是否覆盖该区；滑杆一律真拖动
  （记录轨道 bounds、按下+跟随、命令工厂走分发）；面板级
  操作按钮放面板头；倾斜文字限角保可读；删除消散用细
  粒子+侵蚀前锋，paint_quad 画粒。
- 验证：四种生效区域分别看背景只铺对应区且透明度可调；
  裁剪拖选框/四角/滑杆；面板头缩小贴侧边；扇形文字可读；
  删除细粒子飘散。界面 Linux 验不了，须 Windows 实机确认。
- 2026-12-30 第十七刀：抽屉开关语义与最小化。现象：一键
  关闭左右栏只是隐藏面板、重开全部恢复，用户要求关栏即
  自动最小化该侧工作区、重开不恢复；且手动缩小后切抽屉/
  窄窗拉宽，面板被 apply_drawer_visibility 无条件设可见
  而图标还在。根源：apply 只按 home 面板+期望开关设
  visible、不看 minimized；left_open/right_open 又被
  sync_dock_state 用面板可见性推导，全缩小的一侧被误判
  窄窗折叠、render 每帧调度 apply_narrow_docks。以后：
  minimized 是独立持久状态（布局文件 minimized 字段），
  apply 必须尊重它（缩小一律隐藏）；left_open 只表示
  有效抽屉状态（期望+宽度），不许用面板可见性推导；
  面板在哪一侧按中心树相对文档的位置判，不按 home 猜
  （拖到对侧就错边）；明确打开入口统一清 minimized，
  只有抽屉开关本身不恢复。验证：关左栏文档库/大纲变
  左侧图标、重开左栏不恢复、点图标恢复、右栏同理、拖到
  对侧的面板按所在侧缩小、与文档同组不被关栏缩小、窄窗
  折叠拉宽恢复不进最小化、重启后最小化保持。界面 Linux
  验不了，须 Windows 实机确认。

### 2026-12-30 侧边栏是 Adobe 式折叠，不是自动最小化（实机第十八刀，纠正第十七刀）

- 现象：第十七刀关抽屉自动最小化该侧工作区、重开不恢复，
  用户纠正原话大意：侧边栏展开/关闭，关闭前检查是否有
  工作区，有就全部折叠到侧边，点侧边某个工作区调出来，
  已存在就正常展开，像 Adobe。
- 根源：把「侧边栏折叠」和「单个工作区手动缩小」混成一个
  状态（都写 minimized），展开自然带不回来；图标也只在
  缩小后出现，不是常驻图标栏。
- 以后怎么做：三状态分开——侧边栏期望展开/折叠（左右各
  一个 flag，折叠只隐藏该侧已有工作区、展开原样恢复）、
  手动缩小（单工作区持久状态，展开侧边栏不带回）、窄窗
  临时折叠（宽度驱动）。侧边图标栏常驻：该侧已存在的
  工作区都有图标，点图标展开该侧并选中已有面板（不重复
  建），点正在显示的那个折回整侧。判侧按面板实际位置
  不按 home。旧布局迁移要处理上一版写坏的状态。
- 验证：折叠左栏只剩图标、展开原样恢复；折叠时点大纲
  图标展开左栏并显示大纲；点正在显示的图标折回；手动
  缩小后展开侧边栏不带回、点图标调出；左右互不影响；
  拖到对侧的工作区图标跟过去。界面 Linux 验不了，须
  Windows 实机确认。

### 2026-12-30 格式功能与预览渲染边界（第十九刀）

- 现象/约束：用户要 Word 式基础 Markdown 功能全套并强调
  不要 webview；Mermaid/公式必须原生绘制。TextView
  （gpui-base）自带 GFM+math 解析，能渲染表格/代码高亮/
  脚注/行内公式/HTML 对齐与上下标/`<mark>`，但不画
  Mermaid、块级公式排版粗糙、任务勾选不可点。
- 以后怎么做：纯文本变换（标记 toggle、标题/列表/对齐、
  表格增删、TOC、字数、Mermaid/公式解析）放
  `crates/document/src/format.rs` 纯函数单测，UI 只做
  命令分发与原生绘制（`markdown_format.rs` /
  `markdown_preview.rs`）；预览块分类拦截 mermaid 围栏、
  `$$` 块、表格（加同步工具栏）、任务列表（勾选可点），
  其余交 TextView，`==高亮==` 先转 `<mark>`。格式命令
  作用面：预览块编辑中作用块编辑器，否则源码选区；
  写回统一 set_value+恢复选区，session 靠 Change 同步。
  选区无变化事件，字数统计靠根 mouse-move 比对选区签名
  notify。快捷键冲突先查 bind_keys：Ctrl+B 改加粗后左栏
  移 Ctrl+Alt+L，Ctrl+K 工具搜索保留、链接 Ctrl+Shift+K，
  指南与框架文档同步改旧说法。
- 验证：document 格式单测、fmt/clippy/test 全过；界面
  Linux 验不了，Windows 实机看选项卡布局、表格选择器、
  Mermaid/公式渲染、勾选同步、字数实时、薄荷主题。

### 2026-12-30 浮层层级与不透明（公告/搜索盖选项卡）

- 现象：公告面板打开后与选项卡文字透叠看不清。根因两层：
  公告/搜索浮层在根元素子顺序里排在菜单栏/选项卡之前，
  GPUI 按子顺序绘制，后面的选项卡反过来盖住浮层；浮层
  背景又是半透明渐变，底下文字透出来。
- 以后怎么做：所有 absolute 浮层（公告、搜索结果等）放
  根元素最后的 overlay 区绘制；浮层背景用不透明 popover
  token（opacity 1）+ occlude()，毛玻璃只靠描边/阴影/圆角
  表达，不靠透底。公告面板顶部偏移要算清标题栏+菜单行+
  选项卡行+展开的选项卡体（96px），不与选项卡重叠。
- 验证：实机打开公告/搜索，面板完整盖在选项卡下方、
  文字不透叠；折叠选项卡时面板上移贴合。

### 2026-12-31 导出解析器字节/字符索引混用 + 译表必须保序

- 现象：`parse_runs` 用字符下标推进、增量却是标记的字节长度，
  中文后跟标记时错位（`**粗** *斜*` 解析出残留 `*`），单测抓到。
- 以后怎么做：文本扫描统一字节下标且只停在字符边界
  （`strip_prefix`/`find`/`len_utf8`），不用 chars 向量下标混算。
  另：i18n 译表用 `binary_search_by` 查找，新 key 插入九表时
  必须保持表内按 key 字节序排序，追加到表尾会查不到且 key
  集合一致测试查不出顺序问题。
- 验证：document/i18n 单测过；新 key 插入后抽查 binary_search
  能命中（i18n 测试 + 排序脚本）。

### 2026-12-31 ureq 默认拒绝非标准 HTTP 方法（WebDAV）

- 现象：用 ureq 发 PROPFIND 直接报
  `protocol: PROPFIND not valid for HTTP version HTTP/1.1`，
  请求根本没出门。
- 根源：ureq 3.x `allow_non_standard_methods` 默认 false，
  PROPFIND/MKCOL 这类 WebDAV 方法被协议层拦下。
- 以后怎么做：WebDAV 客户端 Agent 配置必须
  `.allow_non_standard_methods(true)`，且状态码是数据
  （207/404/405 都要用）时同时
  `.http_status_as_error(false)` 自己判状态。
- 验证：crates/sync 内置内存 WebDAV 服务器端到端单测
  （上传/下载/双向/冲突保留双份）全过。

### 2026-12-31 预览链接拦截与剪贴板捕获边界（知识工具刀）

- 现象/约束：预览双向链接要可点跳转；剪贴板历史要记应用内
  复制，但编辑器 Ctrl+C 是组件内部处理、不走命令分发。
- 以后怎么做：TextView `on_link_click` 一旦设置就接管全部
  链接点击——自有 scheme（`eirvan-wiki:`）走 dispatch 查开关，
  其余必须自己 `cx.open_url` 还原默认行为，漏了普通链接就
  点不动。剪贴板捕获三路互补：右键文本菜单 Copy/Cut 在分发
  前抓选区（密码目标明确排除）、根 key-down 抓 Ctrl+C/X 选区、
  打开历史面板时读一次系统剪贴板兜底；历史只存 SharedState
  内存，指南明说打开面板会收当前系统剪贴板一条。QR 自研
  编码器用格式信息/版本信息已知位串 + 每块 RS 余数为零 +
  满容量版本选择做单测锚点，没有解码器时靠这三件套。
- 验证：document knowledge 单测（导图嵌套/双链解析与解析
  歧义/反链/图谱确定性/剪贴板去重上限/朗读剥标记/QR 位串
  与分片往返）；界面 Linux 验不了，须 Windows 实机确认
  补全弹窗、预览点链、SAPI 出声与扫码。

### 2026-12-31 i18n 译表一处乱序让 binary_search 漏查一片 key

- 现象：新 key 按「第一个比它大的现有 key 之前」插入后，
  二分查找模拟显示 87 个新 key 里 60 个查不到。
- 根源：译表既有一条乱序——「示例（Tesseract…」key（E7 开头）
  排在「−列」（E2 开头）之前、位于 CJK 区入口，插入算法把
  所有比它小的 CJK 新 key 都塞到它前面而非各自的排序位置；
  且该乱序本身就让 binary_search 漏查受影响区间的既有 key
  （回退中文，key 集合一致测试查不出）。
- 以后怎么做：插入新 key 后把九表整体按 key 字节序重排
  （条目均为单行，可安全整表排序），并用二分模拟验证每个
  key 都可达；不只查集合一致。
- 验证：九表 1112 key 全排序、二分可达 0 漏查，i18n 测试过。

### 2026-12-31 译表脚本 unescape 用 unicode_escape 损坏既有条目

- 现象：插入新 key 后 clippy 报 tables.rs 多处 invisible
  character，含转义的既有条目（Tesseract 示例路径等）变成
  mojibake。
- 根源：脚本用 `bytes(s,'utf-8').decode('unicode_escape')`
  还原 Rust 字符串字面量，unicode_escape 按 latin-1 解字节，
  所有非 ASCII 字符被拆坏；key 集合/排序检查查不出值损坏。
- 以后怎么做：译表只有 `\\` 与 `\"` 两种转义，还原只做
  这两项替换；重写后必须逐表断言既有条目 key→value 与
  origin 完全一致，再跑 clippy。
- 验证：九表既有 1273 条逐条不变、新 key 158 条入表，
  clippy -D warnings 与 i18n 测试过。

### 2026-12-31 脚本重组 settings_page 时 head 切错位置

- 现象：用脚本把设置页长滚动拆成分类区块时，按第一个
  `v_flex()` 定位旧外壳，结果切进了 toggle_row 闭包内部，
  编译报 delimiter mismatch。
- 根源：函数内多处 `v_flex()`，定位标记不唯一；脚本没在
  写入前校验 head 完整性。
- 以后怎么做：脚本切分大函数用唯一标记（如
  `.id("settings-page")` 连同前一行），切完先 `cargo check`
  再继续；head 损坏时从 git 原版按唯一标记恢复，不手补。
  另：`overflow_y_scroll` 只在 Stateful div 上有，滚动
  容器必须带 `.id(...)`。
- 验证：恢复 head + 内容区加 id 后 cargo check 全工作区过。

### 2026-12-31 GPUI 运行时改键：KeyBinding::new 只收静态串、Unbind 只抑制更早绑定

- 现象/约束：快捷键自定义要在运行时把用户录制的任意组合绑到
  action 上。查 gpui 0.3.0 源码：`KeyBinding::new` 的 keystrokes
  是 `&'static str`，动态串必须用 `KeyBinding::load(key,
  Box<dyn Action>, context_predicate, false, None, cx)`；
  `clear_key_bindings` 会连组件库绑定一起清掉，不能用。
- 以后怎么做：改键 = 先绑 targeted `Unbind("eirvan::<Action>")`
  到旧组合（context 与原绑定一致），再 `load` 新组合。
  keymap 里 Unbind 只抑制**更早**的绑定（disabled_ix > ix），
  所以解绑后重新绑同一组合有效，可反复改；自己维护
  「当前绑定表」记每个 action 现在绑的键。录制按键用
  `cx.intercept_keystrokes` + `stop_propagation`，在 keymap
  分发前拦下，否则录制 Ctrl+N 会先新建文档；回调里
  `cx.defer` 再 update 实体分发，避免重入。
- 验证：settings 纯逻辑单测（规范化/冲突/覆盖）；实机须确认
  录制改键后旧键失效、新键生效、禁用与恢复默认、重启保留。

### 2026-12-31 GPUI 帧缓冲/毛玻璃：窗口材质有原生接口，场景内无 backdrop blur

- 现象/约束：真毛玻璃排队方案原以为要自写模糊通道甚至 fork。查
  gpui 0.3.0 与 gpui_platform_windows 源码：`WindowOptions.window_background`
  / `Window::set_background_appearance` 已支持 Opaque/Transparent/Blurred
  （亚克力）/MicaBackdrop/MicaAltBackdrop，Windows 侧走 DWM
  `DwmSetWindowAttribute`（Mica）与 `SetWindowCompositionAttribute`
  （亚克力）——窗口层真材质零 fork、零逐帧成本。但 scene 层没有
  backdrop-blur 原语（只有阴影 blur_radius），软件内部玻璃区域无法
  实时模糊其下方内容。
- 根源：把「窗口背景材质」和「元素背景模糊」混为一谈；前者是 OS
  合成器能力，后者 GPUI 未提供。
- 以后怎么做：窗口层用系统材质 + 主题底色半透明面纱（注意
  gpui-component Root 用 `theme.tokens.background` 铺底，colors 改
  alpha 后 Theme::update 会同步 tokens；面纱 alpha 不低于 0.35 保
  对比度）；内部玻璃用半透明色调+高光+自写模糊通道（降采样缓存
  纹理、三遍滑动窗口盒式模糊近高斯、只算一次）。非不透明窗口下
  GPUI 自动停用 ClearType 子像素渲染，文字略变是预期。材质切换
  在 render 里与上次应用值比较、变化才调 OS，避免逐帧调用；远程
  开关翻转时面纱必须跟着重应用主题。
- 验证：settings 面纱/循环单测、模糊等价单测、cargo 全过；实机须
  确认 Mica/亚克力透出、关掉回不透明、Win10 退化、文字可读性。

### 2026-12-30 i18n 译表是二分查找，插入新键必须保持严格排序

- 现象：往九张译表插入 18 个新键后排序被打乱，`translate` 用
  `binary_search_by`，乱序会让一批键查不到、静默回退中文。
- 根源：插入脚本提取已有键时按 `", "` 切分，键里含该子串就提错，
  插入位置算错；且当时没有排序单测兜底。
- 以后怎么做：加键后整表按 key 重排（或用正确解析算位置），并靠
  `tables_stay_sorted_for_binary_search` 单测守住；新键九表同加，
  占位符保持一致（已有单测）。
- 验证：i18n 单测全过；`git diff` 译表应为纯插入行。

### 2026-12-31 设计技能审计：状态/对比度/光标/Esc 是系统性欠账

- 现象：按 frontend-design/theme-factory/ui-ux-pro-max/layout-designer/
  web-designer/gpui-kit-design-guides 六套技能全仓审计，发现同类问题
  成片出现：手型光标 43 处（桌面应箭头、手型只给链接）、约 23 个
  浮层面板 Esc 关不掉（Esc 链只覆盖一半）、选项卡开关按钮无
  selected 态、扇形卡说明字写死深色在深色主题对比度约 1:1、
  状态色白字多主题 <4.5:1、后台 23 个字段只有 placeholder 无标签、
  选项卡 body 窄窗 overflow_hidden 直接裁掉不可达。
- 根源：逐刀加功能时只验功能通路，设计状态（hover/selected/
  disabled/Esc/对比度）没有统一清单逐项过；裸色绕过主题 token 时
  深色/自定义主题必然翻车。
- 以后怎么做：新界面/新面板落地时逐项过——颜色只走 theme token
  （二维码/打印纸等数据色除外并注释）、文字 ≥12px 且对比度 ≥4.5
  （非文本 ≥3，主题 crate 有单测守）、可点元素有 hover+selected/
  disabled 态、浮层进 Esc 链（editor_view.rs CancelNaming 处理）、
  表单字段有可见标签不靠 placeholder、窄窗可达（横滚/折叠/换行）
  不裁切、光标默认箭头。用户已定观感（液态玻璃/Word 选项卡/扇形）
  与技能推荐冲突时以用户规格为准，技能只管状态与可读性底线。
- 验证：theme 对比度单测、cargo fmt/clippy/test 全过；界面观感
  仍须 Windows 实机验（Linux 无界面）。

### 2026-12-31 设计排查第一刀：视觉 token（primary 对比度/阴影/密度/玻璃 alpha）

- 现象：主按钮白字在 6/7 主题 <4.5:1（此前单测特意不 assert、
  留用户定，用户已定全做）；文件夹 pocket 前后两层影、条目选中
  sm+hover md 叠调用、文档标签带影；设置说明长段 text_xs、名称/
  meta clamp 下限 10–11px；自定义背景上三区玻璃 alpha 公式可低
  到 0，忙碌图片直接吃掉文字对比度；选中行 meta 仍 muted 灰。
- 以后怎么做：浅色主题等比加深 primary 保白字、深色主题保留亮
  primary 改深色字（liquid-dark/deep-sea），primary 前景对进
  theme 对比度单测锁 ≥4.5；一个元素一层影（文件夹只留 pocket
  背层、选中/悬停互斥、标签无影），玻璃质感靠高光描边+渐变不靠
  叠影；说明长段 text_sm、名称/meta 下限 12px（徽标短数字可
  10px 并注释）；玻璃 alpha 统一 `glass_alpha` 六档
  （0.35/0.50/0.65/0.80/0.92/1.0），自定义背景上地板 0.65
  （≥0.6），无自定义背景保留低档让系统材质透出；选中行 meta
  改 foreground。改设置说明文案 = 新 i18n key，九表同改保序。
- 验证：theme 对比度单测含 primary 对、glass_alpha 档位/地板
  单测、i18n 排序/占位符单测、fmt/clippy/test 全过；观感
  （加深后的主色、去影、alpha 档位跳变）须 Windows 实机验。

### 2026-12-31 设计排查第二刀：菜单去重/文案去管理/开关勾选态

- 现象：菜单栏视图与工具重复约 25 项（另文件/插入/指南也有
  重复），同一命令两个入口；「文档库管理/字体管理/引用管理」
  拖着管理二字；「xx开关」菜单项看不出当前开还是关；批量
  操作空选时动作全亮、点了才报错；OCR/速记说明写着 unsafe/
  WinRT/RegisterHotKey 等开发内幕；文档库头部大文件夹名与
  面包屑末段重复；标题栏窄窗双搜索框阶梯跳变挤压文档名。
- 以后怎么做：菜单归属定死——视图=显示/布局/面板/主题/字体，
  工具=功能工具，文件=分享/导出/密码，插入=插入文档类，
  指南=手册与插件文档；新命令只进一个菜单，指南 location
  只写那一个（功能区/右键/工具搜索是另外的表面，不算重复）。
  开关类菜单项一律 menu_with_check（玻璃菜单 .checked）显示
  当前态，标签不写「开关」；状态在 menu_bar 渲染时捕获。
  名称去「管理」注意同名键冲突（引用管理→引用库，避开格式
  「引用」；字体管理并入已有「字体」键）；改 key 九表同改
  保序，工具搜索关键词保留旧词方便搜。空选/无目标时动作
  直接 disabled 并分主次（primary vs ghost），不靠点击后
  报错。用户文案不写实现内幕（unsafe/WinRT/GPUI 限制），
  只说用户能做什么、什么情况下不行。
- 验证：menu_bar 内 Box::new 动作零重复（脚本核对 87 项）；
  t()/tf() 键全在九译表；i18n 排序/占位符单测、fmt/clippy/
  test 全过；菜单勾选与窄窗观感须 Windows 实机验。

### 2026-12-31 设计排查第三刀：键盘可达（手写 div 焦点/方向键/aria）

- 现象：文档标签、文档库条目、列表表头、滑杆、红黄绿
  窗口按钮全是手写可点 div，只有鼠标路径——无焦点句柄、
  不进 Tab 序、无键盘激活、aria 只有红黄绿有 label；
  设置左导航 132px 固定窄窗挤内容、多按钮行不换行。
  gpui-component Button 本身键盘齐全（tab_index+Enter/
  空格+focus ring），缺的只是手写件；Tab/Shift+Tab 由
  gpui-base Root 绑键，不用自己绑。
- 以后怎么做：小集合（标签/表头列/窗口按钮/滑杆）逐项
  持久 FocusHandle 按稳定 id 缓存（标签按 tab id 不按
  下标，关标签时修剪），tab_index(0)+focus_visible 环
  （theme ring token、透明边框占位不跳布局）+active
  压态+role/aria，Enter/空格激活、方向键在集内移焦；
  大集合（文档库）容器单停靠点 roving 光标
  （aria_active_descendant+ring overlay），方向键几何
  邻居（entry_bounds 找最近行列），Enter 走与双击同一
  dispatch（开关照查），空格保留既有属性语义不改。
  容器 on_key_down 必须先验自身句柄 is_focused，否则
  子按钮/输入框/菜单的键会冒泡进来误触发；标签关闭钮
  tab_stop(false) 防双停靠（Delete/Ctrl+W 关）。打开
  面板不自动夺焦的规则不变，焦点只随用户 Tab/方向键
  移动。设置自绘行（主题/语言/开关）是 Button，补
  aria_selected/toggled+press_feedback 即可，不重造。
- 验证：keyboard_a11y 纯逻辑单测（roving wrap/clamp、
  滑杆键、设置断点、网格邻居）、i18n 九表保序、fmt/
  clippy/test 全过；Tab 序与焦点环观感须 Windows
  实机验（Linux 无界面）。

### 2026-12-31 设计排查第四刀：后台信息过载（收官）+ 8 项自查

- 现象：eirvan-admin 概览 7 张指标卡平铺、功能行 8 个控件
  （pill+灰度四档+主开关+恢复+定向开/关）挤一行、卡片里
  再套圆角底色行卡三层、透明度十余种随手值、字号标题与
  正文只差一档、长副标题整段塞卡头。自查另发现：新「更多」
  菜单若用手写 div 行则键盘不可达（第三刀同病）；预览可
  编辑块还留着手型光标（审计清了 43 处漏 1 处，文本面应
  I 型）。
- 以后怎么做：概览主指标 ≤4，其余收次级一行不删信息；
  行内只留状态+主动作，次要控件进「更多」菜单且菜单项
  必须是真 Button（ghost+selected 打勾+busy 原生禁用，
  Tab/Enter 可达；Button 在 KeyUp 激活，根元素 on_key_down
  自加 Enter 会与聚焦按钮双触发，不要自造菜单键盘逻辑）；
  菜单锚点用 ClickEvent::position（键盘触发给按钮左下角），
  点外/Esc 关闭，Esc 挂根元素 on_key_down 靠冒泡。列表行
  分隔线单层、不套卡；透明度只用与 glass_alpha 对齐的
  0.50/0.65/0.80/0.92 四档常量（pill 状态 tint 0.16 是
  语义色例外并注释）；字号标题 text_lg/2xl、正文 text_sm、
  次要 text_xs 三档拉开；长说明拆小节标题+次要一行。
  右键文本菜单仍是鼠标开启的 div 行，键盘走 Ctrl+Z/X/C/V
  快捷键本身，属已知取舍。
- 8 项自查（收官逐项核）：1 主色 theme AA 单测含 primary
  对 ≥4.5；2 菜单 menu_bar 87 动作零重复、勾选态 25 处；
  3 阴影一元素一层（无叠调用）；4 密度说明 text_sm、
  名称/meta ≥12px（clamp 11 均为图标字形）；5 文案无
  「管理」拖尾（资源管理器为系统名）、无开发内幕；6 键盘
  手写件已补焦点/roving，后台菜单真 Button；7 后台本刀；
  8 玻璃 alpha 地板单测、光标清零（预览块改 I 型）、
  Esc 链与字段标签在。
- 验证：row_menus 能力全集单测、alpha 档位单测、fmt/
  clippy/test 全过；后台菜单锚点/分隔线观感须 Windows
  实机验（Linux 无界面）。

### 2026-12-31 设置进 dock 导致不能滚/重叠/挤开关（实机纠正）

- 现象：设置被塞进右侧工作区标签组后，鼠标滚轮滚不动、内容与
  搜索框重叠、长描述把开关挤没，用户要求设置单独开侧边栏。
- 根源：三处叠加。①设置是 dock 面板，宽度由标签组决定（截图里
  约 360px），而分类导航断点读的是整个窗口宽度（宽窗判定 132px
  固定导航列），面板窄时导航+内容硬挤；②滚动容器
  （overflow_y_scroll）的子项是几十个 section 直接子元素，flex
  默认 shrink 把它们压缩进视口高度而不是溢出，没有可滚内容，
  滚轮自然不动，长行互相挤压读成重叠；③设置行文字列
  flex_1 无 min_w、控件无 flex_none，长描述直接把开关挤出。
  另加半透明玻璃底让后面文档文字透出来，雪上加霜。
- 以后怎么做：设置是独立左侧抽屉（固定 480px、浮层 occlude、
  近不透明玻璃、Esc/×/齿轮关并回焦），永不进 dock/标签组/缩小
  图标；旧布局 `eirvan.settings` 叶子与缩小记录加载时剪掉。
  滚动区只放一个 flex_none 内层列（内容真实溢出）+ track_scroll，
  头部（标题/搜索/分类）固定流式布局不绝对定位。设置行统一
  setting_row：文字 flex_1+min_w(220) 换行、控件固定右列
  flex_none，行 flex_wrap 窄宽时控件落到下方；新设置行不许
  自创 label+控件排版，按钮组一律 flex_wrap、输入框容器
  flex_1+min_w_0。凡「按窗口宽度定布局」的断点，先确认元素
  实际宽度等于窗口宽度，面板/抽屉内一律按自身宽度定。
- 验证：旧布局（含 eirvan.settings 标签与缩小记录）加载后设置
  面板不出现（dock_panels 单测）；抽屉宽度纯函数单测；fmt/
  clippy/test 全过。滚轮滚动、滑入动画、回焦与 480px 下各行
  控件可见须 Windows 实机确认（Linux 无界面）。

### 2026-12-31 预览块框+完成按钮不符合所见即所得（实机纠正）

- 现象：预览点段落后出现带边框背景的编辑框、块标签头和
  「完成」按钮，用户明确不要：预览写字区不该有框。旧实现
  是「块级编辑」（点块进 Markdown 编辑框、点完成结束），
  指南还如实写了不是真所见即所得——如实不等于合格，用户
  要的是 Typora 式一页文档点哪写哪。
- 根源：把「段落是编辑单位」做成了「段落是表单控件」：
  边框/背景/完成按钮/placeholder/空文档提示/悬停框全是
  表单语言。另有三个同根隐患一直没被发现：段内回车空行
  分段后继续打字会把新段重复写回（apply 只替换原块）；
  删空一段后打字会覆盖下一段；未闭合代码围栏吞并下段后
  下一键会删掉被吞文本。
- 以后怎么做：预览是 Typora Live Preview——单页原地渲染，
  焦点段无框显示源码（标记展开）、邻段渲染（标记折叠），
  字号/行高/边距与渲染对齐不跳版，离开段（点别段/空白/
  Esc/切模式/切标签/阅读/源码获焦）自动渲染，永不出现
  框、块标签、完成按钮或 placeholder。段为展开单位是当前
  层级（焦点段内不逐标记部分渲染），报告里明说与 Typora
  的差距，不许为补差距引入框。apply 写回必须处理分段
  （光标跟进所在段）、删空（插入槽）、合并（采纳合并
  文本）三种段数变化；表格工具栏/任务勾选的 click 必须
  stop_propagation，否则点完就进编辑。Textarea 去框用
  appearance(false)+bordered(false)+xsmall 内边距对齐
  渲染段 px_2/py_1，字号行高用 refine style 覆盖。
- 验证：focus_style/click_offset/segment_for_cursor 单测；
  fmt/clippy/test 全过。点哪写哪的光标落点、标题即时字号、
  回车分段、空白续写、Esc 折叠须 Windows 实机确认
  （Linux 无界面）。

### 2026-12-31 popover=glass 让所有弹窗透字、菜单勾选滚到中间

- 现象：AI 续写/全文搜索等弹窗半透明透出后面文字；工具
  菜单打开不在列表开头而是滚到中间；视图选项卡 WebDAV
  被挤出窗口右边。
- 根源：theme_apply 把 `colors.popover` 设成主题包的
  translucent `glass` token，所有用 popover 的弹窗/菜单
  全透；gpui-component PopupMenu 默认 opens_on_checked_item，
  工具菜单里氛围音/启动恢复的勾选项让它打开即滚到勾选处
  （set_opens_on_checked_item 是 pub(crate)，外部改不了）；
  ribbon_group 单行排布，分组越加越宽。
- 以后怎么做：popover 必须是 不透明磨砂色（surface 向
  primary 轻染），毛玻璃只留工作区侧栏与主界面 token
  （glass/glass_sidebar/title_bar/status_bar）；命令类菜单
  不要放勾选项，状态写进文案（开/关）；选项卡分组一律
  双行（ribbon_group 自动分行），新组不许单行。
- 验证：弹窗压在正文上看不见后面文字；工具菜单打开第一
  项在顶部；视图选项卡拉到最窄 WebDAV 仍在组内可达。
  界面行为 Linux 验不了，须 Windows 实机确认。

### 2026-12-31 引用库卡死与 colorful 远程开关没门控（实机第二刀）

- 现象：点引用库界面卡死；缤纷多彩远程关掉后图标仍彩色。
- 根源：引用库在主线程同步走仓库+读/解析全部 .bib，条目
  去重是 `entries.iter().any(...)` 的 O(n²)，插入一条引用
  还要全量重扫一遍，浮层 render 每帧克隆整篇文档扫已引用
  键——大仓库/大 .bib 必冻。colorful_tint 只读设置并把静态
  旗覆盖成设置值，远程开关从没参与，注释却写着已门控。
- 以后怎么做：凡走仓库/读文件/解析的扫描一律后台线程+
  先开面板显示进度+代次守卫丢过期结果+条目上限明说；
  去重/查找用 HashSet/HashMap 不许线性扫；render 里不许
  克隆全文做扫描，结果在状态变化时算好缓存。远程开关
  门控要在唯一同步点把「设置 AND 远程」一起算，任何
  局部入口不许只读设置覆盖全局旗；注释写了门控就必须
  有对应代码和单测（colorful_enabled）。
- 同刀经验：工作区位置记忆要在每次布局变化时刷新并随
  布局文件持久化（关闭走 dock × 绕过 close_panel，靠
  关闭前已捕获的位置）；重开用 InsertTarget::Tabs 回原组
  同次序、Split 回锚点原尺寸，不要整树 load 恢复（会
  重建全部面板实体）。

### 2026-12-31 AI 设置/剪藏/选中翻译（实机第三刀）

- 现象：AI 设置只有地址/模型/key 三项，上下文、发送范围、
  温度、超时、流式、测试连接全缺；网页剪藏基础文章抓不
  进、需登录站点无兜底；查词装了包选中文字不自动弹。
- 根源：功能首版只做最小闭环，详细项与站点差异没建模；
  剪藏提取器不认站点正文区、懒加载图 data-src、噪音块
  class，登录墙页面会被当正文存下。
- 以后怎么做：AI 字段面板与设置共用同一 builder
  （ai_fields）防两处漂移，数值输入保存时钳制并回写
  输入框（所见即所发）；测试连接必须真发请求并人话报
  结果，错误分类走 ai_error_human 不许只抛原文。剪藏
  先站点规则窄正文区、再 article/main、再通用提取；
  登录/付费/验证码墙且正文短时不存垃圾，切粘贴全文
  兜底（用户自己浏览器复制），永不存账号密码、不绕
  付费墙。选中翻译卡只在装包且包里查得到时弹（不弹
  假结果、没装不 nag），已装包按文件大小缓存解析，
  鼠标松开路径不许每点解析 JSON；卡不与工具弹窗叠加。
- 验证：document 单测覆盖预设/范围/钳制/SSE/人话错误、
  公众号/知乎站点提取与粘贴兜底、弹卡已知/未知/无包；
  界面（弹卡位置、流式逐字、剪藏弹窗）须 Windows 实机。

### 2026-12-31 氛围音音乐页：图标枚举名≠文件名、译表排序脚本损坏转义键

- 现象：新增图标 `Waves` 编译失败（assets 里根本没有
  waves.svg，只有 waves-horizontal 等，凭印象写了枚举名）；
  译表插入脚本用 `unicode_escape` 反转义既有键，把含
  `\"`/`\\` 的 Tesseract 示例键的排序位置算错，九张表
  排序测试全挂。
- 根源：图标名没有先查 assets 目录与 IconName 枚举；
  Python `bytes.decode('unicode_escape')` 会把 UTF-8 中文
  按 latin-1 拆坏，排序键全错（MUSE.md 已有同类记录，
  本次是排序环节重犯）。
- 以后怎么做：新增图标先 `ls assets/icons` 核文件名再写
  枚举名（kebab→Pascal），并同步 main.rs 的 icon_assets
  清单；译表脚本反转义一律用 `ast.literal_eval` 解析
  Rust 字符串字面量，排序按反转义后的真实键，插完跑
  i18n 排序测试，diff 应为纯新增行。
- 验证：cargo check/clippy 零警告、i18n 测试过、
  `git diff --numstat` 译表只有新增没有删除。

### 2026-12-31 拖拽续帧抵消 ghost 优化 + 独立窗口全量第二套（实机第五刀）

- 现象：文档拖出独立窗口内存约 300+MB、拖出掉帧、拖回后切
  该文档掉帧、拖回无明确显示。
- 根源：①render 里只要 tab_drag 存在就 request_animation_frame
  自我续帧，每窗口每帧全量重建 shell，普通点标签（mousedown
  即建 TabDrag）也中招；ghost_frame_only 一次性标志被动画帧
  先消费，鼠标帧照样 fill_panel_slots，shell self-observe 的
  notify_panel_chain 还把面板全标脏。②独立窗口走完整
  EditorView 构造：整套布局面板（文档库/大纲每帧建）、构造期
  同步 set_vault 把仓库走约三遍（list_dir 每个子目录递归
  徽标计数上限 20000，load_folder_tab 再列根+子目录重数）。
  ③图片/缩略图/背景缓存每窗口独立、图片缓存无上限，合并后
  首切重解码。④落点 4px 竖条被 ghost 盖，目标文档面板被盖
  时标记不可见。⑤resolve notify_all、activate_tab 全套
  open_panel、面板注册表全局被每窗口覆盖串扰。
- 以后怎么做：拖拽帧由鼠标事件驱动，永不自我续帧；ghost 帧
  按状态未变判定（标记 index）并同时跳过填槽与面板链通知，
  一次性标志类优化先想谁先消费。独立窗口默认瘦身（侧栏
  折叠、仓库延后加载），重扫描（徽标/列表）共享缓存且一次
  走完写满子结果。缓存默认跨窗口共享+有上限+key 带归属。
  落点指示做在 shell 层整窗可见，不只画在可能被盖的面板里；
  占位槽推移标签时中心点计算要扣除推移。全局注册表类 API
  先查是否每窗口覆盖、按窗口路由。
- 验证：fmt/clippy/test 全过、译表保序；内存/掉帧/落点观感
  Linux 验不了，须 Windows 实机对照拖出前后内存与拖回手感。

### 2026-12-31 span=0 静音、char_byte 平方扫描、inset 钉右边缘（实机修复）

- 现象：氛围音点播放无声且软件卡；引用库点击仍卡死；
  功能弹窗只能垂直移动、横拖不动。
- 根源：①rodio symphonia 解码器首包前
  `current_span_len()==Some(0)`（20 首内置 MP3 实测全是，
  消费 1 个样本后变 Some(576)），而 `repeat_infinite`
  内部的 `Buffered` 把 span 0 当流结束，循环源永远零
  样本：界面显示播放中、sink 已空、永不结束，500ms
  ticker 还无限全 shell notify（卡顿叠加：面板每帧克隆
  整个曲库、音量拖动每事件同步写 JSON+notify、本地曲
  时长在 UI 线程 probe 解码）。原测试只验解码器
  total_duration，没消费样本，所以全绿也无声。
  ②引用库扫描虽已移后台，但结果回 UI 线程后
  `cited_keys` 对每个字符调 `char_byte`（从头
  `char_indices().nth(i)`）查 `\cite{`，整体 O(n²)，
  且 `missing_citations` 把全文再扫一遍；大文档点击
  即冻，库为空也一样。③弹窗包裹层
  `inset_0().left(dx).top(dy)` 保留 `right:0`，右边缘
  钉死在窗口边、只有宽度变，卡片又是 `right:16`
  锚定，横向位置恒定；纵向 top 锚定所以能动。
- 以后怎么做：解码器进 sink 前一律包 NonZeroSpan
  （span 0 报 None=未知长，空拉取仍是真结束），循环与
  非循环同路；音频测试必须真消费样本断言 RMS 与跨
  循环边界，不许只看时长/声道。全文扫描先算复杂度，
  字符索引与字节偏移不许互相逐个换算，已算结果
  （cited 列表）复用不重扫，渲染行查找用 HashSet。
  平移层用同尺寸盒子改 left/top，永不 inset 后只改
  一边；拖动/滑杆 notify 合并帧，持久化防抖，面板
  渲染借用不克隆整库，ticker 只在面板可见或有事件
  时 notify。
- 验证：audio 单测消费 20 首循环源断言有声+首首跨界；
  document 大文档（20 万字+括号汤）cited_keys 线性
  回归；dialog 几何/钳制单测断言右边缘随 dx 平移。
  实际出声、拖动手感、卡顿改善 Linux 验不了，须
  Windows 实机确认。

### 2026-12-31 选项卡过载/渐变表面/设置长列表（实机第二刀）

- 现象：用户截图反馈「视图」选项卡东西太多、双行第二行
  三个图标居中于第一行四个、「更多标题」是个宽药丸；
  全软件渐变太多，右键菜单/设置/弹窗只要磨砂朦胧、
  不透明不透字；设置大项一打开全是小项；窗口按钮组要
  Mac 左/Mac 右/Windows 三种风格可选。
- 根因：①新功能默认往「视图」选项卡加组，12 组 72 钮
  没人做分类拆分，指南位置文案也全写「功能区视图→」；
  ②`ribbon_group_rows` 用 items_center，短行自动居中，
  列对齐全靠运气；「更多标题」单独写了横排宽按钮，
  没走 small_icon_button 的图标格；③accent→popover
  渐变被当成「磨砂」模板复制到每个弹窗/菜单/设置，
  右键菜单的磨砂纹理甚至被不透明渐变层盖住白画；
  ④设置区块只有 section 标题+全量行，没有折叠层级。
- 以后怎么做：新功能进功能区先想分类选项卡，不许再往
  单个选项卡堆组；搬组必须同步指南位置文案与译表键
  （旧键改名+译文里的选项卡名一起改）。分组双行一律
  左对齐、组名居中；下拉入口也用标准图标格，扩展位
  留在行内空位并写注释。界面表面只用平色不透明磨砂
  （popover token），渐变只许文件夹/扇形、封面图、
  书页卷边、颜色指示点这类图面；新弹窗照 writing_shell
  的平色写，不许再复制渐变模板。设置大项（多小项）
  一律 settings_fold 折叠卡：简介先行、点开展开、搜索
  强制展开。窗口按钮样式是设置项，按钮本体永远豁免
  功能开关，三种风格共用 occlude+window_control_area。
- 验证：settings 单测锁窗口风格默认/循环/旧文件兼容；
  i18n 测试锁九表同键保序；fmt/clippy/test 全过。
  选项卡手感、折叠展开、三种按钮组观感 Linux 验不了，
  须 Windows 实机确认。

### 2026-12-31 状态栏每帧全扫 + 落点区比指示大（实机第三刀）

- 现象：10 万行大文件明显卡、全软件动画卡（工作区移动/
  调宽尤其）、拖拽落点指示与光标不一致（光标未到绿框处
  指示已显示）。
- 根源：①状态栏字数在每次 render 里把全文拼接两遍再
  全扫（基准 22ms/帧，超整个帧预算），动画/调宽帧全付，
  逻辑层 set_text 只有 1.4ms 所以查逻辑层查不到。②预览
  每键全量拼接+set_text+set_value 全文（还清源码撤销
  栈）；源码每键拼接比较+写作统计全扫。③大纲/历史面板
  每帧建全部行。④标签落点区=标签行+下方 36px，指示
  先于光标出现；中心点去偏移用源标签宽而非目标占位
  槽宽；dock 落点占位弹簧 280ms/阻尼 0.85 过冲。
- 以后怎么做：render 路径禁止 O(文档) 工作——全文拼接
  （session.text()）、全扫统计一律按 revision 缓存或只
  算变化区（replace_block/replace_ranges/text_eq），新增
  状态栏/面板读数先想缓存键。落点指示的显示区必须与
  松手生效区同区，容差带就是错位；占位几何（宽度/
  推移）以渲染实际值为准记录，不拿源端尺寸推算。指针
  驱动的指示弹簧不许过冲（阻尼 1.0、快响应）。
- 验证：large_doc_bench 新增帧/按键段（状态栏 22.1ms/
  帧->缓存命中~0、扫描 21.5->9.3ms、预览写回
  1.2ms+set_value->0.028ms）；session 单测锁
  replace_block 与全量 set_text 等价、块计数与拼接计数
  一致；tab_drop_zone 单测锁落点区=标签行。帧率/手感
  Linux 验不了，须 Windows 实机验。

### 2026-12-31 Cloudflare 心跳/封禁/基本功能门（第四刀）

- 现象/要求：后台要看用户版本/系统/IP/地区/最近使用/在线/设备
  码；激活码要 JetBrains 式签名证书且无码只用基本功能；封禁
  重装仍封、打开进不了、可手动/定时解除。
- 以后怎么做：①授权心跳与可选上报是两条通道，别合并——上报
  开关默认关只管 `/report`，心跳（封禁/吊销）是授权必需且必须
  在设置与指南明说字段与 IP/地区记录；改心跳字段先改明说文案。
  ②基本/高级边界只认 `BASIC_FEATURES` 一份清单，拦截在命令
  分发层与远程开关同层；新增功能先决定进不进基本清单，关闭/
  取消类命令必须豁免否则激活过期会把已开对话框困死。③封禁有
  服务器（心跳即时）与签名清单（离线）两源，解封要两处都清，
  后台文案已明说；判定持久化防离线重开绕过。④私钥永不上
  服务器：服务器只存激活码元数据供吊销，生成在发布者本机。
  ⑤Worker 与 D1 schema 在私有仓库 `chankaikai/eirvan-admin`，
  改接口先写迁移 SQL 并更新其重新部署清单（先迁移后换
  Worker，顺序反了心跳报错）。
- 验证：worker.js 用 node:sqlite 模拟 D1 跑迁移+心跳/地区/封禁
  到期自动解除/授权登记吊销/统计/鉴权全过；Rust 单测锁基本
  清单子集、定时封禁过期、旧激活码兼容、错产品拒绝、心跳响应
  解析。真 Cloudflare 重新部署与 Windows 实机（封禁页、基本门
  手感）未验，须用户按清单部署后实机确认。
- 激活防改时间：到期判定只认 `license_time_verdict`（服务端
  时间+单调时钟锚点），不许直接拿本地 `now_ms` 比到期；改宽限
  或容差先改单测与指南「激活时长与联网校验」。
- UI 显示框统一（2027-01-01 重设计）：所有自绘框只许用
  `editor_view/design.rs` 令牌——圆角阶梯 8/10/12/14/16
  （控件/行/卡/浮层/对话框）、边框发丝线 0.72/0.55/0.45、
  阴影按层级（常驻 sm、菜单/搜索 md、对话框/toast lg）、
  hover muted 0.55、选中 accent 填充不用左竖条。禁止再写
  rounded_lg/xl/2xl 预设、随手边框透明度、写死颜色/圆角 px
  （公告在 update-ui 同阶梯）。动画按 emil 规则：ease-out
  强曲线无回弹、时长分级（按下 120/菜单 160/浮层 220/
  抽屉 260/toast 240/退场 160ms）、只动 opacity+位移、
  reduced 只淡入、off 直接到位；工具弹层入场统一在
  tool_dialog_wrap 一层，子壳不许再叠自己的入场动画。
  文件夹扇形/指南卷页/音乐封面保留材质渐变，其余零渐变。
- 代码块/预览编辑（2027-01-01 用户实机纠正）：预览编辑段存
  显示文本（围栏隐藏），凡按源码解析（补全/报错/语言）必须读
  `preview_markup.source()`，禁止对 block_editor 的值 parse_fence
  ——那永远不匹配、补全永不触发。插入代码块/流程图/乐谱是空块
  （或包选区），禁止塞「代码」等占位正文，插入后光标直接进块；
  空块回车/删空保留空块。编辑段行内样式用 styled_spans 覆盖层
  实时画（粗体不许点击变细）；图/谱编辑时渲染结果在代码框下方
  实时显示。动画位移/时长要看得见：dock 侧栏靠全宽面板滑入，
  14px 淡幕布等于没动画；公告不许双层入场包装。
- 子进程隐藏窗口（2027-01-01 用户实机）：凡 spawn 控制台程序
  （reg/powershell/OCR 等）必须 CREATE_NO_WINDOW(0x0800_0000)，
  尤其周期路径——心跳查系统代理的 reg_query 漏了旗标，软件
  运行时每隔几分钟闪 cmd 框。新增子进程先查这条。
- 歌单/剪藏分享文案（2027-01-01）：分享是「文案+短链接」，
  不是裸 URL；解析必须先从文本提取 URL、短链跟跳转再认
  平台。QQ 歌单接口用 qzone-music 路径+g_tk 等参数，酷我用
  nplserver，旧路径/缺参只会返回空。剪藏同理：浏览器 UA+
  系统代理+charset 嗅探+站点规则+Readability 式正文评分+
  JSON-LD articleBody，粘贴只有链接时自动抓正文。
- 氛围音默认歌单不可删（builtin 标记，旧库加载时补标）；
  歌单/曲目图标扁平磨砂玻璃、零渐变（封面预设 hue 只作
  淡色底+深色图标）。主题商店是独立居中页，不进设置页。
- Typora/Obsidian 重叠功能原则（2027-01-01 用户定）：与
  Typora/Obsidian 重叠的功能，先搞懂它们的逻辑、复刻其
  逻辑，再加本软件特色，不重复造轮子。已核对：所见即所得
  （Typora 点哪写哪、语法不露、块插入成独立块光标进块、
  无选区格式=空标记光标在内续打字）、代码块/思维导图
  （框内写、下方实时渲染、语言药丸）、双链（Obsidian
  输入 [[ 弹候选、模糊过滤、↑↓/Enter 插入、选区包链接）、
  表格（Word/Typora 拖格选行列、选中增删行列、粘贴表格
  自动转 Markdown）、时光机（Obsidian File Recovery 周期
  快照+任意回滚，本软件加段落级回滚）。新做重叠功能先查
  这条，按对方逻辑实现再叠特色。
- UX 可见性原则（2027-01-01 用户定）：每个功能先问用户能
  不能找到位置、是不是隐形、贴不贴合正常人使用、点了后
  有什么提示。入口必须可视化（代码块插入即见块+语言药丸
  +块内写、表格点选出边框工具栏、双链 [[ 弹候选），无
  选区格式等隐形状态必须有状态栏提示；预览模式一切
  可视化，不露原始 Markdown 味。设置界面按 Muse PC 版：
  左侧分类导航+右侧内容、行式开关/下拉、文字与控件有界
  不越界；AI 模型配置单独分类（连接测试在内），续写/润色
  共用，面板里不再单独设置。

- GPUI `Hsla::opacity(f)` 是乘法（a *= f），不是设 alpha：对半透明玻璃主题色调 `opacity(1.)` 仍然半透明。演示模式背景透字就是这个根因（之前"改过"但改法无效）。要不透明必须构造 `Hsla { a: 1., ..color }`。同类全仓排查 `opacity(1.)`。
- PDF 导出与预览一致：导出解析必须跟预览语法同步（#标题无空格、提醒框 [!note]、双链 [[a|b]]、图片 |50% 宽度后缀、行内 HTML 标签、脚注），主题色带 alpha 时先与页面背景合成再写 PDF，否则颜色发灰/透。提醒框标题颜色从设置 callouts 传进 PdfTheme。
- 图片大小存 Obsidian 式 `![说明|50%](路径)`；设置里能下拉的都下拉（玻璃菜单 SettingsChoice，宽度贴文字）；字体分中文/英文×标题/正文（英文优先、中文 fallback）+正文颜色+字号/行距/段距滑杆，全部可重置；提醒框（callout）设置 DIY 标题/颜色/增删，选项卡「提示卡」下拉插入。字距 GPUI 文本系统不支持 letter-spacing，不要假装有。
- 局域网协作纯点对点无服务器：UDP 广播发现（47821，mDNS 的活）+ TCP 直连同步，主机定序 seq、客人带 base_seq 全文更新、主机三方行合并 merge3（同行冲突两边都保留）；权限主机选只读/可编辑，只读在主机端拒绝客人更新；6 位房间码把关。协议纯逻辑在 crates/sync/src/collab.rs（有 loopback 测试），UI/线程在 editor_view/collab.rs，入口工具搜索「局域网协作」。
- 动画看不见的真根因（2027-01-01 实机「都不好用」复盘）：
  不是没触发，是缓动太陡（pow 3.2/4 半程走完 89%/94% 位移）
  + 位移太小（12~18px）+ 时长太短，合起来像瞬间完成；侧栏
  遮罩盖住已挂载的真实面板、结束时遮罩消失，内容像弹出。
  以后动画数值按「半程还剩多少位移」验收（motion 测试
  motion_amplitude_is_visible_on_a_real_machine），抽屉关闭
  必须成对滑出再卸载，不许直接置 false 瞬间消失。
- 补全弹窗不许固定左下角：双链/代码补全曾写死
  left:24/bottom:56，跟光标无关。光标坐标用编辑器
  `range_to_bounds(caret..caret)`（与 IME 同一几何），
  keyboard_a11y::popup_anchor 负责贴光标下方、近底翻上、
  视口钳制。所有浮层（补全/菜单/表格选择器/翻译/搜索/
  标签溢出）切标签、切文件夹标签、窗口失活必须关
  （close_transient_overlays），块下标类选中状态同理，
  不许把旧文档的弹窗/工具栏带到新文档。
- 预览虚拟列表高度缓存：gpui::list 缓存已测 item 高度，
  表格/图片工具栏出现、行高/字号/行距/段距变化必须
  splice 失效重测，否则与下一段重叠。滚动容器里的行
  必须 flex_none（历史/段落历史/设置），否则被 flex
  压缩而不是滚动；虚拟化偏移要扣掉 header 高度。
- 段落回滚必须 bump session revision（预览快照按
  revision 缓存，不 bump 就显示旧段落），整篇/段落回滚
  后清 preview_editing/preview_markup，否则下一次打字
  把旧段落写回覆盖回滚结果。打开文档先 commit_baseline
  记录原始状态，自动版本只记已编辑状态不够。
- 插入类操作光标落点：提醒框插入不许选中整块（打字
  覆盖全框），光标进正文处；有选区时把选区逐行包进
  提醒框。自定义 id 生成不许 len+1（删后重号），要
  查重递增。图片 >100% 不许被 max_w_full 封顶（滑杆
  后半段无变化）；滑杆必须支持按住拖动，不只点击分段。
- 正文阅读栏：预览与源码都限宽居中（FOCUS_COLUMN_W），
  不许左贴边右侧大片空白；功能区图标 20/18px、分组
  竖线用 foreground 30%（border 45% 在玻璃上看不见）。
- 侧栏幕布不许是白色方框：dock 侧栏动画幕布必须用面板色
  （background→popover 混合、不透明），动画改绝对定位
  left/right 本身（margin 在绝对定位上实机不动，只剩淡出
  白闪）；关闭时内容保持挂载到动画结束再隐藏，幕布滑入
  覆盖；打开幕布滑向边缘揭示。反复开关侧栏会让 dock
  resizable 尺寸漂移（隐藏时比例放大、显示时收缩，右侧
  被挤窄、左侧文档库巨大并被持久化），toggle/加载后用
  clamp_sidebar_sizes 把非文档槽钳回 170..460。
- 滚动容器子项必须 flex_none 内层列：氛围音面板滚轮无
  反应与设置抽屉同根因——滚动 flex 的直接子项被压缩到
  视口高，没有可滚动溢出。新增滚动面板一律内层
  flex_none 列（或行 flex_none）。
- 不跳行定版（2027-01-01 用户定）：任何操作不许引起
  布局跳动，除非文本换行。表格/图片选中工具栏悬浮覆盖
  下文，不长高块；设置开关固定宽；预览点击编辑不露
  原始语法（提醒框自定义标题编辑时显示标题芯片+可编辑
  标题，不露 [!note]）。

- 修复切片C教训（2027-01-02，用户实机「昨晚那批都不好用」）：
  ①剪藏按标记找正文必须校验是真开标签+token 边界，新浪
  head 里 `.article-content{}` CSS 先命中就抓了样式表；
  抓取要用重定向后的最终 URL 认站点/解相对链接。
  ②滚动容器要查高度链：region_menu_wrap 只 w_full 时
  高度随内容长，overflow_y_scroll 永不溢出、滚轮无反应
  （氛围音歌单滚不动）；包裹层 size_full+min_h_0，弹窗
  内列表 flex_1+min_h_0。③搜索框读值渲染必须订阅
  InputEvent::Change 通知父级，否则打字不重绘、过滤像
  死的（主题商店搜索）。④弹窗互斥表必须含每一个浮层
  key（主题商店/协作曾漏，Esc 关不掉、叠开）；悬浮窗不许
  用模态遮罩包裹（挡正文、点外就关）。⑤撤销栈按标签页
  分开，源码打字也要快照（曾只快照格式/预览，Ctrl+Z
  跳到旧状态）；快照只在真改动时打，空操作不许清 redo。
  ⑥行内样式 overlay 画时 textarea 字形必须透明，否则
  粗体叠 regular 双重描边发虚；overlay 与 textarea 同
  文档字体。⑦无选区格式在已样式文字中间=关后续格式
  （拆 span），等价标记（<b>/<mark>）选区也要能 toggle
  关；功能区按钮要有按下态。⑧预览点击不露语法：实体
  &amp;、图片 |50% 后缀、带属性 HTML 标签都要在隐藏
  标记模型里折叠。⑨右键：每个面板/弹窗输入框都要有
  自己的菜单，native 菜单关了又没接管=右键落到壳菜单。
  ⑩注册表查代理 spawn reg.exe 要缓存（60s），周期路径
  反复 spawn 本身就像闪框；ProxyServer 解析要认裸
  host:port 与 http=/socks= 形式。⑪成功提示只在真改动
  后发，目标 id 先校验存在（歌单加入曾报成功其实没加/
  重复加）。⑫番茄钟 set_config 必须保留已过时间，暂停
  续跑曾跳回 25:00；跳过专注不计完成数。⑬热力图格子
  按可用宽算，不许 min 钳死溢出卡片。验证：纯逻辑回归
  测试（剪藏新浪夹具/歌单链接/番茄/热力几何/格式
  toggle/wysiwyg 折叠/undo）+ cargo test；GPUI 焦点/
  命中/滚轮/overlay 对齐仍须 Windows 实机验。

- 三切片合并定版（2027-01-02，A 补全定位/高亮/生命周期 +
  B 动画/设置/表格/双链 + C 剪藏/歌单/撤销/overlay）：
  ①补全锚定只有一条链（caret_popup_anchor）：新鲜
  prepaint 几何 → 打字时捕获的 caret_cache（打开帧渲染
  在 input prepaint 之前，几何必缺，缓存必须在按键打开
  下拉之前捕获，不许写在 early-return 后面）→ 编辑器
  `range_to_bounds` 字形 bounds → 编辑块 bounds → 源码
  编辑器内部。永不回退固定左下角（left:24/bottom:56
  就是用户看到的「弹窗跑左下角」）。几何公式只有一份
  （code_block::popup_position，keyboard_a11y::popup_anchor
  转发），面板宽钳视口、高按真实行高估（估高了乱翻上、
  估矮了溢出底边），代码补全保持小框小字（280px）。
  ②弹窗生命周期两套关闭取并集：close_transient_popups
  （语言/代码/双链补全、表格选择器、右键菜单、乐谱菜单、
  caret_cache）+ close_transient_overlays（翻译、标签
  溢出、搜索、表格/图片选中、wiki_suppressed、caret_cache）。
  切/开/关标签页两个都调；同文档内进出段落只调前者，
  不许顺手清掉选中态。回滚/恢复段落：先快照旧文（可
  撤销）再 finish_preview_edit + 关浮层，顺序反了旧段落
  会写回覆盖。③动画幅度按「半程还剩多少位移」验收
  （见上动画条），合并时两边都改了 motion 只留一套
  数值，抽屉/侧栏关闭成对滑出再卸载。④跳行对齐：
  正文限宽全模式一致（预览/专注同 FOCUS_COLUMN_W，
  切换不重排）；点击进编辑字号用渲染的绝对表（标题
  不随字号设置缩放，setext 标题走 focus_heading_level
  同表）；样式/code overlay 画时 textarea 字形必须
  透明且 overlay 基色 foreground、两者同文档字体
  （focus_font），否则粗体双重描边发虚、未高亮字符
  消失；代码行号 gutter 与 overlay 共存于同一
  h_flex/relative 容器，不许合并出两个 textarea。
  功能区图标取较大者（20/18px token），分组竖线
  foreground 30%。

- 块编辑会话归属（2027-01-02 实机）：preview_markup 与
  block_editor 是窗口级共享，preview_editing 是每标签的；
  只清 outgoing 标签的 index 时，incoming 标签残留的 index
  会把旧标签的代码块渲染进新文档，打字还会写进去（数据
  损坏级）。会话必须带 owner tab id（preview_markup_tab），
  渲染/写入/补全都校验归属；切/开/关标签统一
  end_preview_edit_session（清 markup+owner+所有标签
  index+编辑器文本）。流程图/导图/乐谱共用同一会话，
  同规则。
- 围栏块尾空行（2027-01-02 用户「不用每一行的行末自动
  留一行」）：闭合围栏前的换行是结构不是代码行。写回
  （apply_block_source）、渲染/复制/PNG（parse_fence
  body）都去掉块末空行，中间空行保留；编辑中按回车开
  新行、接着打字不受影响（display 不动，只规范化存储）。
  行号 gutter 用 split('\n') 计数，lines() 会少算尾随
  空行与 textarea 行数对不上。
- 侧栏白闪真根因（2027-01-02 截图）：幕布本身是近不透
  明（0.96）的空白面板宽色块，浅色主题 background/
  popover 混合≈白色，关闭时它滑进文档区就是一大块白
  面板——调色救不了空白不透明色块。幕布只能是低透明
  度（≤0.16）accent 色晕+边缘线，真实内容全程透出；
  所有折叠路径（切换按钮/侧边图标/缩小）统一
  schedule_drawer_hide 延迟到动画结束再隐藏 dock，
  内容保持挂载，中途反向展开靠 seq 取消待隐藏。
- 补全库（2027-01-02 用户抽查）：只有关键字时 Python
  input 等内置函数全缺。每个注册语言必须有
  code_builtins 条目（关键字+内置/标准库/指令），
  spot 抽查表（每语言 4 词）自动化测试全过才算数；
  新增语言不带 builtins+spot 不许合入。
- 剪藏图片（2027-01-02 截图）：GPUI 不抓 http 图片，
  远程引用只会渲染成 alt/破图。剪藏时下载到笔记旁
  assets/ 并改相对路径（懒加载 data-src 优先于占位
  src、srcset 取最大图、嵌套 [![alt](src)](href) 解开）；
  下载失败变干净链接占位，预览远程图给占位框，绝不
  露原始语法。图片/表格工具条占位排版在块下方，
  不许浮盖正文；选中状态进 preview_height_sig。
- 演示模式（2027-01-02 截图）：Slide 保留原始
  markdown，overlay 走预览同一分发（代码高亮+行号+
  卡底、图/谱渲染、乐谱可播），超长滚动不分页切块；
  纯文本 lines 只作兜底。沉浸模式（专注/演示/阅读）
  必须有固定位置明显退出按钮，Esc 不是唯一出口。
- 侧栏图标列（2027-01-02 偶现两列+小框）：图标列
  固定宽 40px+flex_none，每行固定宽居中，番茄钟悬浮
  开关做角标不许撑宽行；布局不随 dock 动画中间宽
  度重排。
- 块下退格（2027-01-02）：空行在 append 槽时
  merge_preview_block_back 对 preview_edit_insert
  直接 return，块下退格是死键。规则：append 槽退格
  回上一块末尾；段首退格上一块是结构块（代码/提示
  卡/图/谱/表格/公式/标题/列表）进其末尾继续删，
  普通段落才合并；块删空后段首退格删整块（
  is_empty_structural_block 覆盖围栏/提示卡/公式/
  分隔线/空标题）。提示卡编辑态保留卡框+颜色，标题
  显示中文名（总结）不露 summary 原始 id。
- 阅读进度条（2027-01-02 设计）：标签栏下 3px 薄荷
  填充+标题刻度（真实位置、当前放大、悬停标题+%，
  点跳、拖 scrub、右端百分比）；刻度按 tab revision
  缓存，滚动路径不重扫。专注/演示同样保留。
- 侧栏空面板卡死（2027-01-02 番茄钟复现）：最小化/
  关闭最后一块可见面板必须同步折叠该侧 desired
  标志（fold_side_if_empty），否则总开关/图标第一击
  只翻陈旧标志看似无反应；absent 面板 visible 必须
  置 false，否则空 tab 组留白面板；schedule_drawer_
  hide 被 seq 取消时若该侧仍 desired 关闭必须照样
  隐藏。图标列固定 40px，番茄钟角标不撑宽。
- 打字基本逻辑（2027-01-02 用户发火+实机证据）：
  普通段落回车=段落分隔（空行），单换行软回车渲染
  成空格就是「回车后回到一行」；已有软换行段落渲染
  按硬换行（soft_breaks_to_hard）与编辑段行行一致，
  点进点出排版不变。source_to_display 块末必须映射
  display 末尾，否则列表回车后光标落在新 bullet 前、
  打字进标记前。打字后 scroll_to_reveal_item 跟随
  光标。IME 组合中不许 apply_block_edit 改写编辑器。
- 打字光标下跳（2027-01-02 用户截图）：每键无条件
  scroll_to_reveal_item 会把编辑块底对齐视口底，页面
  大幅下跳又收回；只能在块确实在视口外时 reveal
  （reveal_block_if_needed）。编辑项高度缓存每键失效
  （splice），否则 auto_grow 新高度与旧测量不一致、
  光标浮在文字下方。空段回车不许被 trim-empty 吃掉，
  空行本身就是 display。提示卡编辑态不露 │ 前缀
  （卡框即结构），空引用/卡体行必须有空文本段承接
  打字，否则续行文字并进上一行。Delete 在段末进
  下一块/合并普通段，不许把结构块拍扁成带前缀文字。
  Ctrl+Z 必须拦截输入框原生 Undo action 与文档撤销
  二选一（原生+文档双触发=撤销重做横跳），且同一按
  压的 action 与 key handler 去重。

### 2027-01-02 预览打字时记号没打完就被当语法吞掉（用户纠正）

- 现象：预览里打 `# 标题`，`#` 一敲就消失、空格被吞，标题打不出来；
  `**粗**` 变成 `*粗***`；```` ```rust ```` 的语言名掉进代码正文；`-` `>`
  没敲空格就变列表/引用；闭合 `**` 后继续打字仍在粗体里；标题/列表行首
  Backspace 没反应。
- 根源：逐键编辑沿用了「打开文档」的解析规则，把半截记号和功能区插入的
  空记号对规则套在手打输入上；测试只测整段替换，没有逐键模拟。
- 以后怎么做：打字走 `HiddenMarkup::parse_typed`，记号完整才生效
  （`#`/`-`/`>` 等空格、围栏等回车、行内等闭合）；焦点段重新解析一律用它。
  改编辑逻辑必须补「一个键一个键打」的测试（`typed()`）。
- 验证：`wysiwyg.rs` 逐键测试通过；Windows 实机逐项打一遍。
