# Zim 输入法

轻巧、跟手、传统拼音优先的 Windows 桌面输入法，使用 Rust 编写。主形态为 Windows TSF 系统输入法，同时保留独立的低层键盘钩子宿主作为备用/便携方案。

## 核心特性

- **传统拼音输入**
  - 全拼、简拼、分音节、未完成补全、模糊拼音与编辑距离 1 手误容错
  - 任意长度拼音动态组句，长输入按「完整候选 → 前缀词分段 → 首字同音字」分层
  - 分段选择链：选完一个词后保留剩余拼音继续选择，退格可按整段撤销已选片段
  - 前缀切分与后缀预测：长词可按完整音节边界拆成「前缀词 + 剩余拼音」，完成分段后自动学习前缀、后缀与完整短语
  - 本地用户词频：长期衰减 + 局部短期加权，已学词直接进入候选池；词库外的人名、专有名词和任意字符串也能被记住
  - `Tab` 离线人名模式：常见中文姓名/复姓与常见外国人名、阿拉伯人名音译
  - 中文标点自动全角转换、括号/引号自动配对；非拼音内容原样保留并可与中文混排
- **自持输入界面**
  - 候选窗顶部显示带音节分隔符的原始拼音（如 `zhe'shi`）和自绘光标
  - 宿主文档在最终提交前不写入任何组合文本；单引号只用于显示，不会进入正文
  - `←/→` 在输入法自己的拼音行内移动（首尾循环），`↑/↓` 控制候选高亮
- **自绘 Windows 界面**
  - 候选窗、悬浮工具栏、符号表、紧凑软键盘、抗锯齿语音悬浮条
  - 状态栏只当前台 Zim 宿主且 Zim 为活动输入法时显示；切到其他输入法自动隐藏
  - 四套主题：青绿、朱红、银白、墨黑；品牌符号为大写 `Z`
- **语音辅助**
  - 默认本地 SenseVoiceSmall（sherpa-onnx，CPU，离线）；
  - 可选远程 Qwen3-ASR API（OpenAI 兼容接口，硅基流动默认配置）；
  - 全局快捷键按住说话（默认 `Shift+Win`，可在桌面端重新录入）；工具栏麦克风支持点击开始/停止；
  - 录音转写工作台：本地保存 WAV、定时预览、历史记录、规则化后处理与可选大模型要点摘要。
- **正式 Windows 安装包流程**
  - 通过 Inno Setup 脚本从源码生成 EXE 安装包，注册 TSF 输入法、语言配置、开始菜单快捷方式与卸载程序。

## 文档

- [docs/PRINCIPLES.md](docs/PRINCIPLES.md) — 核心设计思想与工程原则
- [docs/DESIGN.md](docs/DESIGN.md) — 产品与技术设计
- [docs/BUILD_AND_PACKAGING.md](docs/BUILD_AND_PACKAGING.md) — 从源码构建、测试与生成 Windows 安装包
- [docs/ROADMAP.md](docs/ROADMAP.md) — 里程碑与后续规划

## 仓库结构

```
crates/
  zim-core       纯 Rust：词库、拼音引擎、用户模型、标点/符号、配置、主题、人名规则
  zim-win        Win32 自绘界面：候选窗、状态栏、符号表、软键盘、语音悬浮条
  zim-tsf        Windows TSF 文本服务 DLL（x64 + x86）
  zim-ime        独立低层键盘钩子输入法宿主（备用/便携）
  zim-voice      录音、VAD、SenseVoice/Qwen3-ASR、后处理、摘要、PTT 监听
  zim-desktop    GPUI 设置/试打/语音工作台窗口
assets/
  dict/          离线词库与常用搭配数据
  eval/          日常拼音回归评测集
  icons/         四套主题 SVG/PNG/ICO 与品牌图标
  opencc/        OpenCC 繁转简字表与许可
  sensevoice/    sherpa-onnx 运行库与许可；SenseVoiceSmall 模型权重由下载脚本获取（不进 Git）
scripts/         词库/图标构建、模型下载、命令行安装脚本、安装包构建脚本
installer/       Inno Setup 脚本与安装提示
docs/            设计、原则、路线图、构建与打包文档
build-installer.cmd
download-sensevoice.cmd
```

## 从源码开始

### 环境要求

- Windows 10/11 x64
- Rust stable（MSVC 工具链：`stable-x86_64-pc-windows-msvc`）
- Visual Studio C++ 构建工具
- 32 位 TSF 目标：

```powershell
rustup target add i686-pc-windows-msvc
```

- 生成安装包需要 Inno Setup 6（`ISCC.exe` 在 PATH 或在默认安装目录；也可通过 `ISCC_EXE` 指定）
- 可选：Node.js（仅重新生成词库时使用）；Chrome/Edge（仅重新生成图标时使用）

### 下载本地语音模型权重

仓库不提交 SenseVoiceSmall 模型权重。首次克隆后，在打包安装包或部署本地语音前运行：

```powershell
.\download-sensevoice.cmd
```

脚本从 ModelScope 下载 `model.int8.onnx`（约 239 MB）和 `tokens.txt` 到 `assets\sensevoice\`，并校验文件大小与 SHA-256；已存在且校验通过时自动跳过。也可以指定其他下载源：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\download-sensevoice.ps1 -BaseUrl "https://your-mirror/path"
```

### 构建与测试

```powershell
cargo test --workspace --locked
cargo build --workspace
cargo build -p zim-tsf --target i686-pc-windows-msvc
```

桌面端（GPUI）首次编译耗时较长。仅开发/测试拼音输入时不需要下载语音模型；生成安装包或使用本地语音识别前需要先完成上一步。

### 生成 Windows 安装包

在已安装 Inno Setup 6 的环境中执行：

```powershell
.\download-sensevoice.cmd
.\build-installer.cmd
```

脚本会自动完成 release 构建（x64 workspace + x86 TSF）、准备打包暂存目录并调用 Inno Setup，输出：

```
dist\Zim-Setup-<version>.exe
```

安装包会安装到当前用户目录、写入 64/32 位 TSF 注册项并把「Zim 输入法」加入系统输入法列表。详细流程、安装/卸载行为与注册表说明见 [docs/BUILD_AND_PACKAGING.md](docs/BUILD_AND_PACKAGING.md)。

### 开发/命令行安装（TSF）

如果只需要在当前机器上快速部署调试构建：

```powershell
cargo build -p zim-tsf
cargo build -p zim-tsf --target i686-pc-windows-msvc
.\download-sensevoice.cmd   # 仅首次需要，供本地语音识别使用
.\install-tsf.cmd
.\uninstall-tsf.cmd
```

输入法 DLL 按进程加载，且每个构建使用独立文件名的 TSF DLL：安装不会覆盖运行中程序已加载的旧 DLL，也不需要关闭浏览器、Office 或资源管理器。已经运行的程序会继续使用旧版本直到完全退出重开，之后启动或重新激活的程序自动使用新版本。更推荐日常开发与正式安装都使用 `build-installer.cmd` 生成安装包；命令行脚本仅用于快速迭代。

## 使用说明

安装或部署后按 `Win+Space` 切换到「Zim 输入法」。

### 拼音输入

| 操作 | 按键 |
| --- | --- |
| 选词 | `1`–`9` / `空格` |
| 切换人名模式 | `Tab`（组合状态下） |
| 候选导航 | `↑` / `↓` |
| 翻页 | `-` / `=` |
| 拼音光标移动 | `←` / `→`（首尾循环） |
| 取消组合 | `Esc` |
| 提交当前剩余原文 | `Enter`（自动去除显示用单引号） |
| 中英文切换 | 轻按 `Shift`；全局有效 |

中文模式下中文标点自动全角化，括号/引号自动补全。

### 状态栏与工具

- 状态栏按钮：拖动把手、`Z` 全局菜单、中/英、全角/半角、符号表、软键盘、语音输入、设置；
- 鼠标悬浮按钮有上浮与投影反馈；
- 右键任意位置打开全局菜单（设置、符号表、软键盘、语音输入、录音转写工作台、全角/半角、主题、关于）；
- 符号表不抢焦点，插入后保持打开，可连续插入与切换分类；
- 软键盘不抢焦点，中/英键实时高亮当前模式。

### 语音输入与录音转写

- 快速语音输入：按住全局语音快捷键说话，松开后自动识别并写入当前焦点输入框；默认快捷键 `Shift+Win`，可在桌面端「快捷键」页点击后录入新组合键；
- 桌面端「语音输入」页提供录音转写工作台：录音、实时音量/时长、定时预览、历史记录、转写结果与可选要点摘要；
- 语音与 LLM 设置在桌面端页面中通过表单配置并自动保存，无需手动编辑配置文件。

### 桌面端设置

```powershell
cargo build -p zim-desktop
.\start-desktop.cmd
```

页面包括：输入（标点、词频、候选数、试打框）、语音输入、外观（四套主题）、快捷键（全局语音快捷键录入）、词库（统计与用户词频清空）、关于。试打框是普通可编辑文本框，使用系统当前输入法。

## 词库与本地学习

- 内置约 13.7 万条离线词库（其中多字词约 12.6 万条），词频与拼音来源见 `assets/dict/NOTICE.md`；
- 排序使用统一对数模型：词频/组合得分 + 匹配质量 + 本地用户适应；
- 用户模型保存在 `%APPDATA%\zim\user_model.json`：
  - 长期词频衰减与局部短期加权；
  - 拼音 → 词偏好、非首位选择隐式纠错、词库外文本注入；
  - 分段链累计前缀、后缀、连续片段与完整短语学习；
  - 上下文 bigram、输入历史与纠错记录；
- 回归评测集：`assets/eval/pinyin_eval.tsv`，随 `cargo test --workspace --locked` 运行。

### 重新生成词库与图标（可选）

```powershell
# 词库（需要 Node.js 与网络下载源数据）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-dict-sources.ps1
node scripts/build-dict.mjs _dict_tmp assets/dict/zim_dict.tsv

# 图标（需要 Chrome/Edge 与 .NET System.Drawing）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\render-icons.ps1
```

## 第三方组件与许可

- 词库来源与许可：`assets/dict/NOTICE.md`
- OpenCC 繁转简字表：`assets/opencc/LICENSE-OpenCC.txt`
- SenseVoiceSmall / sherpa-onnx：`assets/sensevoice/README.md`
- 项目自身许可：见仓库许可说明；第三方资源商用前请核对各自原始许可。

## 已知边界

- TSF 与独立钩子宿主不要同时启用，避免按键冲突；
- 独立钩子宿主无法接管管理员权限窗口与安全桌面；
- 32 位应用使用 TSF 需要安装 32 位 `zim_tsf.dll` 与 `WOW6432Node` 注册项；
- 输入法更新后，已打开的目标程序需要完全退出重开才能加载新版 DLL；
- 语音实时预览目前是本地 SenseVoice 的定时整段刷新，不是逐字流式；远程 Qwen3-ASR 只在停止后提交整段；
- 远程 ASR / LLM 摘要依赖用户自己的 API Key 与网络；
- 部分宿主（Office、Electron、终端等）上的候选窗定位和焦点行为可能因应用而异。
