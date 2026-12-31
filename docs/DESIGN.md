# Zim 产品与技术设计

> 配套阅读：`PRINCIPLES.md`（核心设计思想与工程原则）、`BUILD_AND_PACKAGING.md`（构建与安装包）、`ROADMAP.md`（里程碑与规划）。

## 1. 产品定位

Zim 是一个“轻巧、跟手、传统拼音优先”的 Windows 桌面输入法：

- **主形态**：常驻的 TSF 系统输入法文本服务，同时保留独立键盘钩子宿主作为备用/便携方案；负责把按键变成文字，提供候选窗、状态栏、符号表、软键盘和语音辅助。
- **副形态**：基于 GPUI 的设置与试打窗口，负责配置、词库统计、语音工作台和真实输入试打。
- **视觉品牌**：大写 `Z` 圆角方形图标；青绿、朱红、银白、墨黑四套主题。

明确不做：

- 不做“问 AI”聊天面板，不把大模型作为打字主链路依赖；
- 不把语音工作台作为主入口；
- 不在选词后追加联想尾巴；
- 不要求用户在设置页学习所有约定俗成的候选按键。

## 2. 模块与数据路径

```
crates/
  zim-core       纯 Rust：词库、拼音引擎、用户模型、配置、主题、标点/符号、人名规则
  zim-win        Win32 共享界面：候选窗、状态栏、符号表、软键盘、语音悬浮条
  zim-tsf        TSF COM DLL：系统输入法（x64 + x86）
  zim-ime        独立低层键盘钩子宿主（备用/便携）
  zim-voice      录音、VAD、SenseVoice、Qwen3-ASR、后处理、摘要、PTT 监听
  zim-desktop    GPUI 设置/试打/语音工作台窗口
assets/          词库、评测集、图标、OpenCC、SenseVoice 运行库；模型权重由下载脚本获取
scripts/         词库/图标构建、模型下载、命令行安装、安装包构建
installer/       Inno Setup 脚本与安装提示
docs/            设计与流程文档
```

数据路径：

- `%APPDATA%\zim\config.yaml`：用户配置
- `%APPDATA%\zim\user_model.json`：本地用户词频/偏好/历史
- `%APPDATA%\zim\voice\`：录音与转写历史
- `%APPDATA%\zim\models\sensevoice\`：本地语音模型
- `%LOCALAPPDATA%\zim\`：桌面端、语音助手、备用宿主、运行库
- `%LOCALAPPDATA%\zim\tsf\`：TSF DLL（按构建内容哈希命名的独立文件名，升级不覆盖运行中的旧 DLL）

## 3. 拼音引擎

### 3.1 词库

- 内置离线词库约 13.7 万条（含多字词约 12.6 万条），来源与许可见 `assets/dict/NOTICE.md`。
- 结构（`crates/zim-core/src/dict.rs`）：词条数组 + 首字母索引 + 音节序列索引 + 连写全拼索引 + 模糊归一化索引 + 合法音节集合。
- 词库解析通过 `Lazy` 延迟初始化；`dict::prewarm()` 由输入法进程在后台线程提前预热，避免首次中文输入的解析等待。

### 3.2 输入解析与匹配质量

`Query::parse` 接受小写字母与 `'`：

- `letters`：纯字母串；
- `fixed_chunks`：显式 `'` 指定的固定音节边界（如 `xi'an`）；
- 自动切分支持完整音节/前缀，非拼音片段可与中文混排。

候选匹配质量：

- `Exact`：完整全拼词条；
- `Completion`：末尾未打完的补全；
- `Abbreviation`：简拼；
- `Combined`：单字/词语动态组合；
- `Fuzzy`：模糊拼音或编辑距离 1 手误容错；
- `Raw`：原样字面回退。

精确候选始终排在模糊/手误候选之前。

### 3.3 排序模型

统一对数打分：

```
log_score = log_prior + match_quality_bonus + word_boost + pinyin_boost + bigram_boost
score = (max(log_score + 50.0, 0.0) * 10000) as u64
```

- 词组基础分来自词频 `ln(weight + 1)`；
- 两音节组合使用单字频率几何平均 × 内聚系数；
- 三音节及以上由 `phrase_candidates` 组合词库词语/单字，beam 剪枝；每个音节分片最多取 8 个词条选项。

### 3.4 长输入候选池（`candidate_pool`）

多音节输入按以下层次组织：

1. **完整候选**：按输入长度限制整句候选上限（8–11 字母 `page_size`；12–15 字母约 3/4 页；16–19 字母 4 个；20+ 字母 3 个）。
2. **前缀词分段候选**（`prefix_word_candidates`）：
   - 在每个完整音节边界 `k = 2 .. chunks.len()-1` 取前缀对应的 `Exact/Completion/Abbreviation` 词；
   - 附加 `remaining = 剩余拼音`，用于分段链继续输入；
   - 每边界最多 8 个，总计最多 16 个；
   - 对三音节且无强完整词匹配的输入（如 `zhujiaofan`），前缀词候选排在通用单字组合之前，使双音节词前缀（如“猪脚”）优先出现；
   - 其他长输入按「完整候选 → 前缀词 → 首字同音字」组织。
3. **首字候选**：第一个完整音节的全部同音字，带剩余拼音；
4. **原样回退**：短输入保留在末尾。

分段链中选中的文本立即上屏，剩余拼音继续组合；退格在分段链仍存在时按整段撤销最近选中片段。

### 3.5 人名模式

- 组合状态下按 `Tab` 在普通候选与人名候选间切换（标签 `人名`/`人名 x/y`）；`i` 主题模式不响应。
- 完全离线规则：常见姓氏/复姓表、名字用字偏好、常见外国人名/阿拉伯人名音译表、轻量音节音译兜底。
- 人名候选同样应用用户词频排序，且作为完整选择提交。

### 3.6 用户模型与局部提权

数据保存在 `%APPDATA%\zim\user_model.json`：

- `counts: HashMap<词, Stat>`：整词统计；
- `pinyin_prefs: HashMap<拼音, HashMap<词, Stat>>`：输入 → 词偏好；
- `bigrams: HashMap<前词, HashMap<后词, Stat>>`：上下文词对；
- `history`（最多 500 条）与 `corrections`（最多 300 条）。

`Stat` 包含 `count`、`last_used` 和最近 16 次使用时间戳 `recent`：

- 长期项：`count * 0.5^(age / 30 天)`；
- 局部项：`recent` 每次使用独立按 12 小时半衰期衰减求和（没有 `recent` 的旧统计不参与局部加权）；
- `word_boost = 0.8*ln(1+long) + 1.8*ln(1+2*local)`；
- `pinyin_boost = 4.0*ln(1+long) + 8.0*ln(1+2*local)`；
- `bigram_boost = 1.2*ln(1+long) + 2.0*ln(1+2*local)`。

`learned_preferences` 返回某拼音下已选的词（按长期+局部强度排序）；候选排序阶段会把尚未出现在候选池中的已学文本注入为 `Exact` 候选并加用户 boost，因此词库外的人名、专有名词或任意字符串也能被记住。

分段学习接口：

- `learn_partial_prefix(chain, ...)`：分段选择链达到两段起立即学习累计前缀；
- `finish_chain(chain, input, text, ...)`：学习最后一段、所有以最后一段结尾的后缀/连续子链，以及完整短语；累计前缀已在分段过程中学习；
- `learn_association` 仅记录局部关联，不改变当前上下文。

清空用户词频：桌面端二次确认后写入空模型并保存配置/广播，使所有输入法进程重新加载空模型。

### 3.7 评测

`assets/eval/pinyin_eval.tsv` 由 `crates/zim-core/tests/eval.rs` 回归校验 Top-1/Top-5；核心单元测试覆盖匹配、组合、模糊/容错、前缀切分、链学习、用户模型、人名模式、配置与热键解析。

## 4. TSF 输入法宿主（`zim-tsf`）

### 4.1 生命周期与注册

- 实现 `ITfTextInputProcessor`、`ITfKeyEventSink`、`ITfCompositionSink`、`ITfEditSession`。
- `Activate` 创建候选窗、状态栏、符号表、软键盘窗口并注册 UI 回调，启动语音 PTT 后台监听；`Deactivate` 隐藏并释放。
- `State::new` 后台预热词库，加载配置与用户模型。

### 4.2 自持 preedit 与候选窗

TSF 路径不在宿主文档中创建 inline composition：

- `UpdateComposition` 仅查询插入点位置（`ITfInsertAtSelection`/`GetSelection` + `ITfGetTextExt`）用于候选窗定位；
- 候选窗顶部显示带单引号分隔的原始拼音与输入法自绘光标；
- 左右键只更新内部光标并重绘候选窗；
- 提交通过 `ITfInsertAtSelection::InsertTextAtSelection` 写入最终文本；
- 分段回退 `UndoPartial` 删除前一段已提交文本并恢复剩余拼音；
- 回车原文提交通过 `raw_commit_text` 去除显示用单引号；
- 完成输入后清空组合、候选、分段历史和人名状态；空闲退格直接交还宿主。

### 4.3 按键与切换

- 组合状态下：`1–9`/空格选词，`Tab` 人名模式，`↑/↓` 候选导航，`-`/`=` 翻页，`←/→` 移动自绘光标（首尾循环），`Esc` 取消，`Enter` 原文提交。
- 轻按 `Shift` 全局切换中英文：显式跟踪左右 Shift 按键事件，切换后保存配置并广播；`Shift+字母` 输出大写英文并放行；带 Ctrl/Alt/Win 的快捷键放行。
- COM 回调外层统一 panic 防护，并避免跨回调持有 `RefCell` 借用。

### 4.4 可配置全局语音快捷键

`Config.hotkeys.voice_input` 由 `HotkeySpec` 解析与规范化：

- 修饰键：`Ctrl / Alt / Shift / Win`；
- 主键：字母、数字、`F1–F24`、Space/Enter/Tab/Esc/Backspace/Delete/Insert/Home/End/PageUp/PageDown/方向键、常见标点；
- 合法组合：至少两个修饰键（如 `Shift+Win`），或至少一个修饰键 + 主键（如 `Ctrl+Alt+Space`）；
- 默认 `Shift+Win`，无效/空配置回退默认；
- TSF/钩子宿主用 `HotkeySpec::matches_down` 作为后台监听未运行时的回退；后台 PTT 监听与按住录音会话读取同一配置。

### 4.5 状态栏与配置热重载

- 状态栏显隐同时要求：**前台窗口属于本宿主进程且正好属于该 TSF 客户端线程**，并且活动键盘 profile 为 Zim；任一不满足即隐藏，切回 Zim 后由 200ms 定时器恢复。只比较进程会令同一宿主（如 Explorer）的多个 UI 线程同时显示各自的状态栏。
- 每个 TSF 激活在 `Deactivate` 时真正 `DestroyWindow` 候选窗、状态栏、符号表与软键盘（此前只隐藏），避免长驻宿主反复激活后累积窗口；状态栏被外部清理后，下次刷新会按需重建。
- Win32 窗口类名按模块地址加后缀（如 `ZimStatusBarWindow_<addr>`），避免宿主动态加载新旧多个 TSF DLL 时类名冲突、新窗口误用旧模块的 WndProc；新实例会关闭同进程中旧版 DLL 遗留的状态栏。
- 语音后台进程周期性清理“可见但不属于当前前台线程”的旧 Zim 状态栏（跳过独立的 `zim-ime` 钩子宿主），并提供 `zim-voice.exe --cleanup-status-bars` 一次性清理入口。
- 配置修改时间变化时重载主题、全半角、模糊/容错、候选数、用户词频开关，并重新加载 `user_model.json`。
- 配置变更通过注册窗口消息广播到所有 Zim 进程窗口。

## 5. 钩子备用宿主（`zim-ime`）

- 使用低层 `WH_KEYBOARD_LL` 键盘钩子；适合便携/调试场景，不注册系统输入法。
- 与 TSF 共用核心语义：候选池、分段链、用户模型、配置热重载、符号表、软键盘、语音热键。
- 通过 Unicode `SendInput` 注入文本，对提权窗口与安全桌面无能力；不要与 TSF 同时启用。
- 启动时同样后台预热词库。

## 6. 桌面端（`zim-desktop`）

页面：

- **输入**：标点自动转换/补全、用户词频、候选数、试打框；试打框为普通可编辑 `TextField`（GPUI `EntityInputHandler`），直接使用系统当前输入法，不包含自定义候选/按键逻辑。
- **语音输入**：录音转写工作台（录音、实时预览、历史、转写结果、可选摘要）与 ASR/LLM 自动保存表单。
- **外观**：四套主题实时切换。
- **快捷键**：只展示全局“语音输入”快捷键；点击后进入录入，支持修饰键+主键或纯修饰键组合，松开自动保存，`Esc` 取消，非法组合提示。
- **词库**：词库/多字词/已学习词统计、输入示例、用户词频清空（页内二次确认）。
- **关于**：版本、许可与产品说明。

配置同步：窗口每 120ms 检查配置修改时间并刷新字段/主题/语言；`persist()` 保存配置并广播。桌面端在窗口前台时通过系统键状态检测 Shift 轻按以配合 GPUI 输入框切换中英文。桌面端启动时后台预热词库。

## 7. 自绘界面（`zim-win`）

### 7.1 候选窗

- 置顶、无激活、工具窗口；位于工作区内并自动避让屏幕边缘。
- 组合时顶部绘制 preedit 行（原始拼音 + 自绘光标 + 分隔线）；用同一字体测量前缀宽度定位光标。
- 候选行带序号和可选标签（页码、`人名`、`人名 x/y`、`主题`）；标签列宽按实际文字宽度计算；行宽超出自动换行。
- 支持鼠标左键点击候选；`candidate_hit_test` 计入 preedit 高度与标签宽度。

### 7.2 状态栏

- 紧凑图标工具栏：拖动把手、`Z` 全局菜单、中/英、全角/半角、符号表、软键盘、语音、设置。
- 悬浮上浮 + 投影反馈；tooltip 与右键全局菜单。
- 左键直接触发操作；200ms 定时器依据可见性回调与实际 `IsWindowVisible` 状态显示/隐藏；限制在工作区内，不进入任务栏；`Deactivate` 时销毁窗口并停止定时器。

### 7.3 符号表

- 6 个分类：常用、数学、箭头、单位、序号、颜文字（唯一性由测试保证）。
- 不抢焦点；点击插入当前 TSF/钩子上下文；插入后保持打开，直到关闭按钮或输入法停用。
- 高度随分类动态计算并在切换 tab 时保持底边位置与工作区约束。

### 7.4 软键盘

- 600×220 自绘紧凑键盘，12 列布局；不抢焦点。
- 顶栏拖动；关闭按钮为客户端点击区域；鼠标捕获在读取按键状态之后释放，保证点击可靠触发。
- 按键进入输入法状态机：字母/数字进入组合或直接插入，空格/退格/回车/中英切换/隐藏。
- `中/英` 键分为左右两段，当前模式一侧用强调色块高亮并随切换更新。

### 7.5 语音悬浮条

- 140×48 分层工具窗口（不抢焦点）。
- GDI+ 抗锯齿绘制圆角胶囊、边框、柔和阴影、矢量麦克风与两侧音量波形；识别中显示“文字整理中…”，失败显示“识别失败”。
- 每次绘制后以不激活方式显示窗口；固定在工作区底部上方。

## 8. 语音输入（`zim-voice`）

### 8.1 引擎

- `SenseVoice`（默认，本地）：sherpa-onnx + SenseVoiceSmall INT8，CPU 推理；模型权重不进入 Git，由 `download-sensevoice.cmd` 下载到 `assets\sensevoice\` 后随安装包/部署脚本分发；
- `QwenApi`（可选，远程）：OpenAI 兼容 `/v1/audio/transcriptions`，默认硅基流动 `https://api.siliconflow.cn/v1`、`Qwen/Qwen3-ASR-0.6B`，仅发送 multipart `file + model`；API Key 来自配置或环境变量；
- 旧 `whisper_cpp` / `openai_compatible` 配置自动迁移为本地引擎。

### 8.2 处理链路

1. `Recorder` 采集 16k WAV 并计算实时音量；
2. 20ms 帧能量 VAD 拒绝过短/静音/稳定底噪录音；
3. 自动增益（最高 12 倍）；
4. 本地 SenseVoice 或远程 Qwen API 转写；
5. 清理模型标签；OpenCC 繁转简 + 确定性规则（字幕残留、口头语、重复、简单自纠、自动分段）；
6. 可选远程 LLM 要点摘要（OpenAI 兼容 chat 接口，桌面端表单配置）。

### 8.3 入口

- 全局按住说话：后台单实例 PTT 监听低层键盘事件，按配置热键触发 `--hold-keys`；松开任一键停止、识别并写入焦点输入框；
- 工具栏/菜单麦克风：点击开始/停止，与后台监听通过命名事件协同；
- 录音转写工作台：桌面端语音页，支持录音/停止、本地实时预览（仅本地 SenseVoice）、历史、结果、摘要；
- 悬浮条展示录音波形与识别状态。

## 9. 配置与分发

### 9.1 配置模型

`Config` 字段：

- `schema`（仅拼音输入）
- `language: chinese | english`
- `theme: green | red | silver | black`
- `symbol_auto_convert` / `symbol_auto_pair`
- `candidate_page_size`（3–9）
- `use_user_model` / `fuzzy_pinyin` / `typo_tolerance` / `full_width`
- `floating_toolbar`
- `voice`: engine/endpoint/model/api_key/language/auto_polish/post_process 等
- `llm`: enabled/endpoint/model/api_key
- `hotkeys`: `voice_input` 字符串

`Config::normalized()` 负责默认值、范围钳制、旧配置迁移与热键规范化。

### 9.2 版本与构建

- 版本由根 `Cargo.toml` 的 `[workspace.package] version` 统一管理；
- 桌面端、语音助手、备用宿主、TSF DLL 通过资源脚本嵌入图标与版本信息；
- 开发安装使用 `install-tsf.cmd`/`uninstall-tsf.cmd`；正式分发先运行 `download-sensevoice.cmd` 获取模型，再使用 `build-installer.cmd` 从源码生成 Inno Setup 安装包；
- 完整构建/打包/安装/注册表流程见 `BUILD_AND_PACKAGING.md`。

## 10. 已知边界

- 钩子备用宿主不能接管提权窗口与安全桌面；TSF 与钩子宿主不要同时启用。
- 32 位应用需要 x86 TSF DLL 及对应注册表项。
- 输入法 DLL 按进程加载，更新后需重开目标程序。
- 语音实时预览为本地 SenseVoice 的定时整段刷新，非逐字流式；远程 Qwen3-ASR 只在停止后提交整段。
- 远程 ASR/LLM 摘要需要用户自己的 API Key 与网络。
- 部分宿主（Office/Electron/终端等）的候选窗定位与焦点行为可能因应用而异。
- 多音字词条个别拼音可能由单字读音推导，存在少量误配可能。
