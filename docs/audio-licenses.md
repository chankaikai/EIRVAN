# 音频素材来源与授权

EIRVAN 内置的真实录音素材逐条记录来源、作者与授权。新增采样时
先在本文件登记，再进 `crates/audio/assets/`。

## 指南翻页声 `crates/audio/assets/page-turn.b64`

- **原作**：「Page Turn (1)」— 一次干净的书页翻动录音
- **作者**：OwlStorm（Ashe Kirk / Owlish Media）
- **来源页**：https://freesound.org/people/OwlStorm/sounds/151220/
  （2012-04-10 发布；原始文件为 44.1 kHz 立体声 WAV，0.588 秒）
- **实际下载文件**：Freesound 公开的高质量预览 MP3
  https://cdn.freesound.org/previews/151/151220_140737-hq.mp3
  （原文件下载需登录 Freesound 账号，预览与原录音内容相同）
- **授权**：Creative Commons Zero 1.0 Universal（CC0 1.0，
  公有领域奉献）https://creativecommons.org/publicdomain/zero/1.0/
  可复制、修改、分发、商用，无需许可、无需署名。作者在来源页
  另注：如愿意署名，可写 Ashe Kirk 或 Owlish Media——本文件即
  为该署名记录。
- **本仓库内的加工**（CC0 允许修改）：截取单次翻页主体
  （0.02–0.42 秒）、混为单声道、重采样 22.05 kHz、峰值归一化
  至约 0.55、首尾短淡入淡出，编码为 16-bit PCM WAV
  （17,684 字节，0.40 秒）。因仓库同步只支持 UTF-8 文本，
  WAV 以 base64 文本存为 `crates/audio/assets/page-turn.b64`
  （23,891 字节），运行时由 `eirvan-audio` 解码后交 rodio
  的 WAV 解码器播放；每次翻页按种子微调播放速度
  （0.96–1.04×），避免连续翻页听起来机械重复。
- **登记日期**：2026-12-30

## 氛围音音乐页内置录音（20 首，CC0）

氛围音音乐页的 20 首内置曲目全部是 Freesound 真实录音，
逐条核对过来源页授权，均为 **Creative Commons Zero 1.0
Universal（CC0 1.0，公有领域奉献）**
https://creativecommons.org/publicdomain/zero/1.0/ ，可复制、
修改、分发、商用，无需许可、无需署名；下表即署名记录。
实际下载文件为 Freesound 公开的低质量预览 MP3
（`cdn.freesound.org/previews/...-lq.mp3`，原文件下载需登录
账号，预览与原录音内容相同）。

| 曲目 | 资产文件 | 原作标题 | 作者 | 来源页 |
| --- | --- | --- | --- | --- |
| 雨声 | `rain.b64` | Rain from Indoors - Perfect loop | samesamesame | https://freesound.org/people/samesamesame/sounds/242889/ |
| 雨打屋顶 | `rain-roof.b64` | Rain on Shed Roof | timothyd4y | https://freesound.org/people/timothyd4y/sounds/527499/ |
| 雷雨 | `thunder.b64` | Rain and thunderstorms | skinoku | https://freesound.org/people/skinoku/sounds/635153/ |
| 海浪 | `ocean.b64` | Ocean-waves-binaural.WAV | L.Finck | https://freesound.org/people/L.Finck/sounds/636552/ |
| 溪流 | `stream.b64` | Water Flowing Down Creek Stream | JoelMcDaniel | https://freesound.org/people/JoelMcDaniel/sounds/829672/ |
| 瀑布 | `waterfall.b64` | Wilkies Pools Waterfalls.mp3 | laughatlantic | https://freesound.org/people/laughatlantic/sounds/565737/ |
| 林间鸟鸣 | `forest-birds.b64` | Forest Ambience with Birds | upkey | https://freesound.org/people/upkey/sounds/826326/ |
| 夜虫 | `crickets.b64` | Crickets At Night - Raw sound | Defelozedd94 | https://freesound.org/people/Defelozedd94/sounds/522299/ |
| 篝火 | `fireplace.b64` | Fire crackling in fireplace | Davor | https://freesound.org/people/Davor/sounds/382616/ |
| 风声 | `wind.b64` | Looping Wind & Noise | kkenny101 | https://freesound.org/people/kkenny101/sounds/852845/ |
| 树叶沙沙 | `leaves.b64` | large leaves rustle in the wind sound effect | Garuda1982 | https://freesound.org/people/Garuda1982/sounds/575645/ |
| 咖啡馆 | `cafe.b64` | Ambience-cafe001.wav | samyi | https://freesound.org/people/samyi/sounds/382314/ |
| 城市街道 | `city.b64` | Ciudad de Mexico DF Colonia Roma Busy Street traffic urban city ambience Ed Larez VSNR | visionear | https://freesound.org/people/visionear/sounds/723607/ |
| 列车 | `train.b64` | High Speed Train - 3  int high speed train entering station doors cu.mp3 | Anya_Media | https://freesound.org/people/Anya_Media/sounds/556395/ |
| 机舱 | `airplane.b64` | Airplane cabin ambience / atmosphere Airbus A330-300 | FillSoko | https://freesound.org/people/FillSoko/sounds/456092/ |
| 键盘打字 | `typing.b64` | Mechanical Keyboard Typing (Treble Version) | stu556 | https://freesound.org/people/stu556/sounds/450282/ |
| 猫呼噜 | `cat-purr.b64` | SND_CatPurring_Loop_01.wav | megrez7274 | https://freesound.org/people/megrez7274/sounds/508688/ |
| 白噪音 | `white-noise.b64` | WHITE_NOISE-10s.wav | newagesoup | https://freesound.org/people/newagesoup/sounds/349315/ |
| 棕噪音 | `brown-noise.b64` | BROWN_NOISE-10s.wav | newagesoup | https://freesound.org/people/newagesoup/sounds/349314/ |
| 颂钵 | `singing-bowl.b64` | Singing Bowl, long without reverb | hollandm | https://freesound.org/people/hollandm/sounds/573805/ |

**本仓库内的加工**（CC0 允许修改）：每首截取 18 秒片段，
首尾 2 秒交叉淡化做成无缝循环，混为单声道、重采样
22.05 kHz，响度统一（RMS 约 −21 dBFS、峰值上限 0.85），
编码为 32 kbps MP3（单首约 72 KB，20 首共约 1.45 MB）。
因仓库同步只支持 UTF-8 文本，MP3 以 base64 文本存为
`crates/audio/assets/ambient/<id>.b64`，运行时由
`eirvan-audio` 解码后交 rodio 循环播放。每首封面为程序
生成的渐变+图标，无第三方图片素材。

**登记日期**：2026-12-31

## 打字咔哒声（程序合成，非采样）

跟随按键的打字咔哒声不是录音采样，是 `crates/audio`
（`src/ambient.rs`）运行时程序合成的短促过滤噪声爆发+低频
thock，本项目原创、无第三方素材。旧版程序合成的雨声/
篝火/风声循环已于 2026-12-31 退役，改用上表真实录音；
合成代码保留作打字声与兜底。
