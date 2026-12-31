# Zim 构建与安装包流程

本文说明如何从源码构建、测试并生成 Windows 安装包。仓库不包含预编译产物与模型权重；`target/`、`dist/` 由构建/打包命令生成，SenseVoice 模型由下载脚本放入 `assets\sensevoice\`。

## 1. 环境要求

### 必需

- Windows 10/11 x64
- Rust stable（MSVC 工具链：`stable-x86_64-pc-windows-msvc`）
- Visual Studio C++ 构建工具（Desktop development with C++）
- 32 位 Rust target：

```powershell
rustup target add i686-pc-windows-msvc
```

- 生成安装包需要 [Inno Setup 6](https://jrsoftware.org/isinfo.php)：`ISCC.exe` 需在 PATH 中，或位于默认安装目录，或通过环境变量 `ISCC_EXE` 指定。

### 可选

- Node.js：仅在重新生成离线词库时需要；
- Chrome/Edge：仅在重新生成图标时需要。

## 2. 获取 SenseVoice 模型权重

仓库只跟踪 sherpa-onnx 运行库与许可，不跟踪模型权重（`assets/sensevoice/*.onnx`）和 `tokens.txt`，它们由下载脚本获取并已被 `.gitignore` 忽略。

首次克隆后，在生成安装包或部署本地语音前运行：

```powershell
.\download-sensevoice.cmd
```

等价于：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\download-sensevoice.ps1
```

脚本行为：

- 从 `https://modelscope.cn/models/poloniumrock/SenseVoiceSmallOnnx/resolve/master` 下载以下文件到 `assets\sensevoice\`：
  - `model.int8.onnx`（239,233,841 字节，SHA-256 `c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51`）
  - `tokens.txt`（315,894 字节，SHA-256 `f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc`）
- 先写入 `.part` 临时文件，校验大小与 SHA-256 后再替换目标文件；
- 目标文件已存在且校验通过时跳过；校验失败时重新下载；`-Force` 强制重新下载；
- `-BaseUrl` 或环境变量 `ZIM_SENSEVOICE_BASE_URL` 可指定镜像地址。

只开发/测试拼音输入时不需要模型；生成安装包、运行 `install-tsf.cmd` 使用本地语音识别时必须先执行本步骤。`build-installer.ps1` 在缺模型时会直接报错并提示运行该脚本。

## 3. 模块与产物

| crate | 产物 | 说明 |
| --- | --- | --- |
| `zim-core` | rlib | 纯 Rust 核心：词库、引擎、用户模型、配置、主题、符号表 |
| `zim-win` | rlib | Win32 自绘界面：候选窗、状态栏、符号表、软键盘、语音悬浮条 |
| `zim-tsf` | `zim_tsf.dll` | TSF 文本服务（x64 / x86） |
| `zim-ime` | `zim-ime.exe` | 低层键盘钩子备用宿主 |
| `zim-voice` | `zim-voice.exe` | 录音、识别、PTT 后台监听、悬浮条 |
| `zim-desktop` | `zim-desktop.exe` | GPUI 设置/试打/语音工作台 |

版本由根 `Cargo.toml` 的 `[workspace.package] version` 管理，各 crate 使用 `version.workspace = true`。

## 4. 调试构建与测试

```powershell
cargo test --workspace --locked
cargo build --workspace
cargo build -p zim-tsf --target i686-pc-windows-msvc
```

输出位置：

- `target\debug\zim-desktop.exe`
- `target\debug\zim-voice.exe`
- `target\debug\zim-ime.exe`
- `target\debug\zim_tsf.dll`
- `target\i686-pc-windows-msvc\debug\zim_tsf.dll`

测试包括 `zim-core` 单元测试、日常拼音评测集（`assets/eval/pinyin_eval.tsv`，Top-1/Top-5 阈值）以及 `zim-voice` 的录音处理/转写后处理/Qwen API mock 等测试。

## 5. 发布构建

```powershell
cargo build --workspace --release --locked
cargo build -p zim-tsf --release --target i686-pc-windows-msvc --locked
```

输出：

- `target\release\zim-desktop.exe`
- `target\release\zim-voice.exe`
- `target\release\zim-ime.exe`
- `target\release\zim_tsf.dll`（x64）
- `target\i686-pc-windows-msvc\release\zim_tsf.dll`（x86）

## 6. 版本资源与图标

四个二进制均通过 `build.rs` 与 `embed-resource` 嵌入图标和 `VERSIONINFO` 资源：

- `crates\zim-desktop\assets\zim.rc`
- `crates\zim-tsf\assets\zim.rc`
- `crates\zim-voice\assets\zim.rc`
- `crates\zim-ime\assets\zim.rc`

升级版本号时需要同步更新：

1. 根 `Cargo.toml` 的 `[workspace.package] version`；
2. 上述四个 `.rc` 中的 `FILEVERSION`、`PRODUCTVERSION`、`FileVersion`、`ProductVersion`；
3. `installer\zim.iss` 中 `MyAppVersion` 的默认值（`build-installer.ps1` 会从 `Cargo.toml` 读取并覆盖）；
4. 文档中展示的版本号。

品牌图标源位于 `assets\icons\`，重新生成 PNG/ICO：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\render-icons.ps1
```

需要本机安装 Chrome 或 Edge，以及 .NET `System.Drawing`。

## 7. 生成安装包

### 一键打包

```powershell
cd <仓库目录>
.\download-sensevoice.cmd
.\build-installer.cmd
```

或：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
```

仅复用现有 release 构建、重新压缩安装包时：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1 -SkipBuild
```

### 脚本流程

`scripts\build-installer.ps1`：

1. 从 `Cargo.toml` 读取 `workspace.package.version`；
2. 执行 `cargo build --workspace --release --locked`；
3. 执行 `cargo build -p zim-tsf --release --target i686-pc-windows-msvc --locked`；
4. 检查 `assets\sensevoice\model.int8.onnx` 与 `tokens.txt` 是否存在，缺失时提示先运行 `download-sensevoice.cmd`；
5. 检查 release 产物与运行库文件，组装 `dist\stage`；TSF x64/x86 DLL 按 SHA-256 前 16 位生成独立文件名（`zim_tsf_<hash>.dll` / `zim_tsf32_<hash>.dll`）；
6. 调用 `ISCC.exe` 编译 `installer\zim.iss`，传入 `MyAppVersion`、`ZimTsfName`、`ZimTsf32Name`、`SourceDir`、`OutputDir`；
7. 输出安装包路径、大小与 SHA-256。

最终产物位于：

```
dist\Zim-Setup-<version>.exe
```

`dist\stage` 是打包中间目录，可随时删除；每次打包会重新生成。

### 暂存目录结构

```
dist/stage/
  zim-desktop.exe
  zim-voice.exe
  zim-ime.exe
  sherpa-onnx-c-api.dll
  onnxruntime.dll
  tsf/
    zim_tsf_<hash>.dll         # 64 位 TSF，按内容哈希命名
    zim_tsf32_<hash>.dll       # 32 位 TSF，按内容哈希命名
  setup/
    register-tsf.ps1
    unregister-tsf.ps1
  models/sensevoice/
    model.int8.onnx
    tokens.txt
```

- TSF DLL 是进程内 COM 组件，会随输入法激活加载到各个宿主进程；每个构建使用独立的内容哈希文件名，安装器配合 `onlyifdoesntexist` 不覆盖运行中进程已映射的旧 DLL，只更新注册表指向新文件。旧进程继续使用旧版本直至退出，新激活/新启动的进程加载新版本。
- 运行库来自仓库中的 `assets\sensevoice\sherpa\`；模型来自 `assets\sensevoice\`，由 `download-sensevoice.cmd` 下载。
- 打包脚本要求 `assets\sensevoice\model.int8.onnx`、`tokens.txt`、运行库 DLL 以及上述 release 产物存在。

## 8. Inno Setup 安装包（`installer\zim.iss`）

### 8.1 安装位置

| 内容 | 路径 |
| --- | --- |
| 桌面端/语音助手/备用宿主/运行库 | `{localappdata}\zim` |
| TSF DLL | `{localappdata}\zim\tsf\zim_tsf_<hash>.dll`、`zim_tsf32_<hash>.dll` |
| 安装辅助脚本 | `{localappdata}\zim\setup\` |
| SenseVoice 模型 | `{userappdata}\zim\models\sensevoice\` |
| 用户配置/词频/语音历史 | `%APPDATA%\zim\`（不随安装包覆盖） |

设置项：`DefaultDirName={localappdata}\zim`、`DisableDirPage=yes`、`PrivilegesRequired=admin`（写入 `HKLM` 所需）。安装包向导使用 Inno Setup 可用的默认语言资源。Inno 的 `CloseApplications=no` 关闭 Restart Manager 自动关闭行为，避免安装器枚举并强制关闭所有加载 TSF DLL 的宿主进程（包括 Explorer）。

### 8.2 安装前停止进程

`[Code]` 中的 `PrepareToInstall` 与 `InitializeUninstall` 只通过 `taskkill.exe` 结束 Zim 自己的辅助进程：

- `zim-voice.exe`
- `zim-desktop.exe`
- `zim-ime.exe`

安装器不会关闭 Explorer、浏览器、Office、聊天软件等宿主程序。已加载旧 TSF DLL 的宿主进程保留旧文件映射并继续工作；新版 DLL 使用新的哈希文件名写入 `{app}\tsf`，随后注册表指向新文件，新启动或重新激活输入法的进程自动加载新版。旧进程完全退出后释放旧 DLL。

### 8.3 注册表与输入法注册

安装器写入 x64 与 x86（`WOW6432Node`）配置：

- `HKLM\SOFTWARE\Classes\CLSID\{clsid}\InprocServer32`（默认值为对应 TSF DLL，`ThreadingModel=Apartment`）；
- `HKCU\Software\Classes\CLSID\{clsid}\InprocServer32`（当前用户兜底）；
- `HKLM\SOFTWARE\Microsoft\CTF\TIP\{clsid}`：
  - `LanguageProfile\0x00000804\{profileGuid}`：`Description=Zim 输入法`、`IconFile=<TSF DLL>`、`IconIndex=0`、`Enable=1`；
  - `Category\Category\{GUID_TFCAT_TIP_KEYBOARD}\{clsid}`、`Category\Item\{clsid}` 及键盘分类子键；
- 32 位对应项写入 `HKLM\SOFTWARE\WOW6432Node\...`。

随后执行 `{app}\setup\register-tsf.ps1`，调用 `input.dll!InstallLayoutOrTip` 把「Zim 输入法」加入当前用户输入法列表。卸载时先执行 `unregister-tsf.ps1`（flags=1）移除语言配置，再清理注册表。

### 8.4 安装后与卸载

- 后台启动 `zim-voice.exe --ptt-daemon`（`runasoriginaluser runhidden`）；
- 可选启动 `zim-desktop.exe`；
- 创建开始菜单「Zim 输入法」组，包含设置与卸载快捷方式；
- 卸载时清理安装的 exe/dll、TSF 目录、辅助脚本目录与 SenseVoice 模型目录；用户配置、词频与语音历史保留。

### 8.5 说明

- 安装包以管理员模式写入当前用户的 `HKCU`、`{localappdata}`、`{userappdata}`；ISCC 可能提示 `UsedUserAreasWarning`，这是预期行为；
- 安装包不做代码签名，Windows SmartScreen 可能提示未知发布者。

## 9. 命令行安装脚本（开发/便携）

```powershell
cargo build -p zim-tsf
.\download-sensevoice.cmd
.\install-tsf.cmd
.\uninstall-tsf.cmd
```

`scripts\install-tsf.ps1` 优先使用 `target\release\`，不存在时使用 `target\debug\`；TSF DLL 使用内容哈希命名，并从 `assets\sensevoice\` 复制模型与运行库。它同样写入注册表并调用 `InstallLayoutOrTip`。正式分发请使用安装包。

## 10. 其他脚本

| 脚本 | 用途 |
| --- | --- |
| `download-sensevoice.cmd` / `scripts/download-sensevoice.ps1` | 下载并校验 SenseVoiceSmall 模型权重到 `assets\sensevoice\` |
| `scripts/build-dict.mjs` | 由 `_dict_tmp` 生成 `assets/dict/zim_dict.tsv`（需 Node） |
| `scripts/fetch-dict-sources.ps1` | 下载/转换词库数据源 |
| `scripts/render-icons.ps1` | 由 SVG 渲染 PNG/ICO 图标 |
| `scripts/start-app.ps1` | 启动辅助脚本 |
| `scripts/install-tsf.ps1` / `uninstall-tsf.ps1` | 命令行安装/卸载 TSF |
| `scripts/installer-register-tsf.ps1` / `installer-unregister-tsf.ps1` | 安装包内部调用的 `InstallLayoutOrTip` 脚本 |
| `scripts/build-installer.ps1` | release 构建 + 暂存 + Inno Setup 打包 |
| `build-installer.cmd` | 双击入口，调用 `build-installer.ps1` |

## 11. 发布检查清单

1. 更新 `Cargo.toml` 版本号与四个 `.rc` 版本资源；
2. 更新 `Cargo.lock` 并确保 `--locked` 构建通过；
3. `cargo test --workspace --locked` 全部通过；
4. 运行 `download-sensevoice.cmd`，确认 `assets\sensevoice\` 下模型文件校验通过；
5. x64 workspace 与 x86 TSF 的 release 构建通过；
6. 运行 `build-installer.cmd`，确认生成 `dist\Zim-Setup-<version>.exe`；
7. 在干净用户环境验证安装、TSF 输入法列表出现、中文/语音/符号表/软键盘/卸载；
8. 记录安装包大小与 SHA-256 随发布说明提供；
9. 更新文档中的版本与产物说明。

## 12. 故障排查

| 现象 | 处理 |
| --- | --- |
| 找不到 `cargo.exe` | 将 Rust `bin` 目录加入 PATH，或安装 Rust stable MSVC |
| 找不到 `ISCC.exe` | 安装 Inno Setup 6，或设置环境变量 `ISCC_EXE` |
| x86 TSF 构建失败 | 执行 `rustup target add i686-pc-windows-msvc` |
| 打包提示缺少 SenseVoice 模型 | 运行 `.\download-sensevoice.cmd`，确认 `assets\sensevoice\model.int8.onnx` 与 `tokens.txt` 校验通过 |
| 模型下载失败/校验不匹配 | 检查网络后重试；脚本会自动删除 `.part` 临时文件；可用 `-BaseUrl` 指定镜像 |
| 安装后输入法列表没有 Zim | 检查 `InstallLayoutOrTip` 是否成功；重新运行安装器；必要时切换 `Win+Space` 或重启 |
| 更新后仍是旧行为 | 升级不会强制关闭宿主程序；已运行的程序继续使用旧 DLL，完全退出并重开后才加载新版 |
| 本地语音不可用 | 检查模型目录下 `model.int8.onnx`、`tokens.txt` 是否存在；远程引擎检查 API Key 与网络 |
| 32 位应用无法使用 | 确认安装包包含 `zim_tsf32_<hash>.dll` 且写入了 `WOW6432Node` 注册项 |
| 暂存目录很大 | 正常，包含 SenseVoice 模型；`dist\stage` 可删除，最终安装包自包含 |
