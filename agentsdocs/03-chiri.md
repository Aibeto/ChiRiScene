## [chiri] ChiRi 调度子系统

以下子系统仅在命中 `CHIRI_SOC_HINTS` 的 SoC 上生效（未命中不接管 CPU，原 Yumi 兜底已删）。全局统一默认调速器（`{soc}/soc.yaml` 的 `[cpu_governors]` 按从左到右优先级与真机 `scaling_available_governors` 求交选定，无该段或全不可用 → `schedutil`）：CLG 与 akmode 均把内核调速器写为该值（各自 `init_policies` 时写 governor、release 时恢复快照）。选型在 schedule 启动时一次算定（`common.rs [governor]`，日志 key `governor-selected`），特调 / FastLock / 残留清理共用同一结果；启动期离线（之后才上线的簇）与停摆期被跳过的 policy，在写入点按同一口径惰性补算。

### 慢速 AI 调度辅助层（2026-12-21 收口，2026-12-22 CLG-EEM 受限控制观察）

- **定位**：`src/chiri/ai.rs` 是可选慢速决策辅助层，不改现有 CLG/Tuned/FAS/EEM 主算法职责，也不替代快速事件路径。它复用 `scheduler_ipc` 已缓存的遥测、逐核负载、热保护、FAS 控制器状态、EEM/activity 参数与 BPF 统计，在调度线程内按节拍计算受限偏置建议；**不新增采样线程、不读新增 sysfs 节点**。当前测试版嵌入配置为 `shadow_enabled: true`、`control_enabled: true`、`control_targets.clg_eem: true`（`tuned/fas: false`）：只对 active 的 CLG-EEM 栈下发偏置，Tuned/FAS 不接收 AI 偏置。
- **模型与校验**：`module/config/normal/ai_model.yaml` 内嵌 `ChiRiPluma`（v0.4 分布校准）：保留 v0.2 的 45→8→7 浅层人工先验 `b1/w1/w2`，在 70008（SM8550）188,945 条 `ctl=true` 样本上对输出层 `b2` 做分布零偏校准（`scripts/devimp/dvai.py --calibrate`）；**不是训练产物，当前仍不等同于真正意义上的 AI 模型**。schema 2：45 维归一化特征 → 8 个 `tanh` 隐单元 → 7 个 `tanh` 输出。加载时校验 schema、输入/输出维度、特征与输出名顺序、权重形状和有限性；任一配置或权重错误都会关闭模型（shadow/control 均不启用）并打 warn，不影响原调度链。日志模型的 `model` 字段是版本锚点：旧日志使用 `v0.2-prior` / `chiri-ai-v0.3-calibrated`，当前源码为 `ChiRiPluma`；不同 `model` 的日志禁止混用于训练、校准或比较。
- **特征口径（schema 2）**：覆盖屏幕/亮灭、电池与 CPU 温度、热 cap/free-above、PSI CPU/IO、GPU busy、放电功率与充放电态、全局/分簇最大与均值 util、控制器 active 状态、FAS perf/FPS deficit/load-only/thermal hold/jank、EEM 可用与 placement、activity override、迁移量、各模式有效参数（up/headroom/steady decay）与 EEM 滞回配置基线、模式 one-hot，以及温度/负载/FAS 缺口短时历史。温度按中心值归一（电池 35±15℃、CPU 45±25℃），PSI/GPU 除以 100，迁移量除以 50，电池功率仅 `charge_state=="discharging"` 时取 `batt_power_w/10`（充电/满电/未知置 0）。历史 EMA 首帧取当前值，后续 `0.25×当前+0.75×历史`；Package 或模式切换即清空历史，避免跨 App 污染。EEM 输入固定取 `cfg.affinity.eem_hysteresis` 配置基线，**不取 `effective_eem_hysteresis()`**，防止控制开启后自己上一拍的偏置污染下一拍输入。
- **节拍与调度线程接入**：节拍由 `AiRuntime::decision_interval()` 决定——控制总闸与目标开启时亮屏 500ms（`AI_CONTROL_INTERVAL`），仅影子观察时亮屏 1s（`AI_SHADOW_INTERVAL`），息屏 5s（`AI_SCREEN_OFF_INTERVAL`）。推理点在 `scheduler_ipc` 已有事件循环内，AI deadline 参与动态 `recv_timeout` 取 min，推送事件仍即时打断；`dev_record` 关闭时仍可计算但不写日志，进入诊断态才追加 JSONL。启动日志记录 `model/schema/shadow/control/preference_offset/control_targets/shadow_interval_ms/control_interval_ms`。
- **控制门控**：`control_gate_open = control_enabled && targets.any() && !halted && screen_on`；`control_gate_open_for_mode()` 叠加模式硬锁（拒绝 `vector`/`frozen`/`contingency`/`babel`/`down`/`doze`/`scenemode`），`control_gate_open_for_input()` 再要求当前 active 消费者命中已启用目标。`observe()`、`apply_proposal_if_enabled()` 与调度线程的偏置清理共用该判据。当前 `clg_eem` 目标要求 CLG active，此时同步下发 CLG 与 EEM 偏置；CLG 未接管时不触碰 CLG/EEM，Tuned/FAS 目标为 false 时不调用其 setter。DOWN 停摆、息屏与模式锁定语义优先于 AI。
- **7 个输出与消费者**：输出顺序固定为 `clg_up_threshold_delta`、`clg_headroom_delta`、`tuned_headroom_delta`、`steady_decay_step_delta`、`fas_perf_floor_delta`、`fas_temp_threshold_delta_c`、`eem_hysteresis_delta`。`AiProposal::from_raw_with_preference` 先沿性能轴应用偏好偏移，再以 `ai.yaml` 的 `limits` 缩放并钳制，消费者再各自钳制：CLG 的 up/headroom/steady-decay、Tuned 的 headroom（含每簇覆盖）/steady-decay、FAS 的 floor/温度阈值、EEM 迁移滞回。**任何路径都不改 `perf_ceil`**（保留随时可达硬件最高频的硬约束）；FAS `temp_threshold=0`（关闭）时温度偏置强制 0；FAS load-only 与帧反馈用同一 floor 偏置，温度护栏读有效阈值；EEM 只改变重算后的滞回，不直接改迁移动作。
- **偏好偏移预留接口（2026-12-22）**：`AiConfig.preference_offset` 与 `AiRuntime::set_preference_offset(i8)` 预留策略层偏好控制，范围 `[-4,+4]`：`0` = 当前行为，`-4` = 最省电，`+4` = 最佳性能；配置越界与运行时入参统一钳制。它**不改模型 45 维特征/权重，也不改原始输出 `y`**：映射时按 `alpha = |offset| / 4` 沿固定性能方向把各输出线性混合到 `±1`（`clg_up_threshold_delta` / `steady_decay_step_delta` 增大更省电，方向为 `-1`；`clg_headroom_delta` / `tuned_headroom_delta` / `fas_perf_floor_delta` / `fas_temp_threshold_delta_c` / `eem_hysteresis_delta` 增大更偏性能，方向为 `+1`）。`0` 与旧映射逐位一致，`±4` 达到 `limits` 内对应方向的极值；仍受控制总闸、模式硬锁、`limits`、消费者二次钳制约束，不改 `perf_ceil`、不直接写 sysfs。日志每行新增 `pref` 记录当拍偏移；当前默认 `0`，尚无外部 UI/策略调用方。`ChiRiPluma` 是人工先验 MLP 经输出层分布校准的浅层偏置器，不是训练模型。
- **生效范围**：`apply_proposal()` 按 `control_targets` 白名单工作：`clg_eem` 仅在 CLG active 时写 CLG 偏置，并在同一拍给已接管 EEM 写滞回偏置；目标未命中或 CLG 未接管时清理 EEM 旧偏置。CLG/Tuned 在新接管和配置重载时清 AI 偏置，避免跨会话累计；EEM 偏置仅由已接管 EEM 的 `AffinityManager` 接受，并在 `release`、实际模式切换（含 FAS 延迟退出/回退）、息屏/禁控模式、控制门关闭时清零并恢复配置基线。接线能力与消费者钳制已有单元测试覆盖（含目标隔离、`fas_manager` 闸门开关、FAS 两路径 floor 一致性、CLG Worker 刷新与模式禁用、充放电功率过滤、历史换代、EEM 基线/清零、日志 JSONL 结构、500ms 控制节拍）。**当前为 2026-12-22 用户授权的 CLG-EEM 受限控制观察阶段；v0.4 仅是日志偏置校准，仍需新版本真机采样与离线训练。**
- **观测文件**：仅在 `dev_record` 诊断态写 `devimp/ai_<MMDD-HHmmss>.log`（JSONL，schema 2，含完整 `in` 快照、`f` 特征、`y` 原始 tanh、`p` 受限建议、`pref` 当拍偏好偏移、`ctl` 门控目标命中与 `us` 推理耗时）；与 `main_`/`aff_`/`selfcost_` 共用 `devimp/` 轮转与 20 份/256MB 预算清理。字段顺序、归一化或模型结构改动必须递增 `SCHEMA_VERSION` 并同步模型 YAML、02/03/05 文档，否则不得混用不同版本日志训练；`preference_offset` 不改变 45 维特征，但离线回放必须读取 `pref` 才能从 `y` 复现 `p`（缺省按 0）。
- **当前状态与后续**：2026-12-22 已离线核对 `logd_1222-011534` 的 5 份 `ai_*.log` 共 43,226 条 schema 2 JSONL（解析错误 0、`ctl=false` 全量、p99 54µs），以及合入 `077142f` 后 `logd_1222-170710` 的 2 份日志共 19,831 条（解析错误 0、`ctl=false` 全量、p99 43µs；其中真实 `mode=fas` 1,704 条，`klbqm` FAS 激活 2 次）。主线 `077142f` 已修复 `klbqm` 的 raw 前景门与 playback 假告警并合入本分支。用户已明确授权 2026-12-22 起进行 **CLG-EEM 受限控制观察**（测试版 `70006-ai`）：`control_enabled: true`、仅 `control_targets.clg_eem: true`，Tuned/FAS 保持关闭；`preference_offset` 默认 0 且尚无外部调用方。另已核对两包真机 `70006-ai` 日志 `logd_1222-232612`（sm8750）与 `logd_1222-233948`（sm8550，两段）共 44,486 条 AI JSONL：`ctl=true` 只在亮屏且 CLG active 的 default/reduce/boost（19,212 / 15,624 条），playback/akmode/fas 与息屏全 `ctl=false`，Tuned/FAS 无下发，`p` 全在 `limits` 内，p99 ≤80µs、max 15.1ms，无 AI 告警；这两包是**偏好偏移前旧构建**（启动日志无 `preference_offset`、JSONL 无 `pref`），详见 `.dsh/docs/2026-12-22-logd_1222-232612-233948-分析.md`。2026-12-23 按日志诊断对 `v0.2-prior` 做输出层零偏校准（`v0.3-calibrated`，只改 `b2`，保留 `b1/w1/w2` 与全部门控），详见 `.dsh/docs/2026-12-23-AI日志校准优化.md`；2026-12-26 对 70008（SM8550）188,945 条受控样本做 v0.4 分布零偏校准（`ChiRiPluma`，只改 `b2`），详见 `.dsh/docs/2026-12-26-AI分布校准与功耗复核.md`。新构建部署后需核对启动日志 `model=ChiRiPluma schema=2 shadow=true control=true preference_offset=0 control_targets=clg_eem:true tuned:false fas:false`、每行 `pref`，继续验证 500ms 节拍及 `ctl=true` 严格限 CLG active；软件温控关闭使 `thermal_cap` 恒 100、FAS `tth=0`，且尚无 DOWN/禁控样本，需补齐。回退 = 将 `control_enabled` 改回 `false` 重新构建。待办与验收线见 `agentsdocs/07-todos.md` 的「慢速 AI 调度辅助层」。

### 特调（akmode）

白名单数据：

- 白名单数据在独立文件 `src/chiri/special_tuned.yaml`，经 `include_str!` 编译进二进制（common.rs 的 `parse_special_tuned` 解析、OnceLock 缓存），用户/WebUI 不可修改。

- 格式：每行 `匹配器:模式列表(逗号分隔):优先回退模式[:标志位]`。第四段可省略，逗号分隔的布尔标志位，现仅 `activity-first`（语义见「白名单应用」条）；未知标志 warn 忽略、条目不丢弃。匹配器支持精确包名与 `re:` 前缀正则（忽略大小写用 `(?i)`，匹配器内不能含 ':'）；`special_tuned_entry(pkg)` 先精确匹配（文件顺序）、未命中再按正则条目匹配。每项含可用模式列表 `modes` 与优先回退模式 `fallback`（用户未显式配置则采用 `fallback`）。

- 当前条目：明日方舟国服 `com.hypergryph.arknights`、日服 `com.YoStarJP.Arknights`、正则兜底 `re:(?i)arknights`（覆盖台服/Mod 变体），模式均为 `akmode`（fallback 同）；**playback 组**（视频播放，2026-09-17 8550 日志分析新增）：`tv.danmaku.bili` + `re:(?i)(bilibili|danmaku\.bili)`，模式 `playback`；**2026-11-07 增补腾讯视频** `com.tencent.qqlive`（`playback` + `activity-first`）——只让播放页吃 playback，详情页/启动页由 rules.yaml 的 activity 规则拉回 default（1030 包只采到 81.1s 详情页、触摸密度 28.1%、无 fps，整包 playback 会让高频短交互失去触摸升频；证据与验证判据见 `.cursor/docs/2026-11-07-EEM的k口径缺陷与快速切应用延迟治理.md` 第 3 节）。**daily 组已于 2026-09-17 晚上机实测后移除**（桌面/聊天/工具属高频短交互，特调收益低、侵入高——「不是所有程序都需要特调」；移除条目留档在 special_tuned.yaml 注释里，特调只保留长稳态场景）。新增特调模式 = 本表加条目 + `normal/tuned_profiles.yaml` 的 `tuned_profiles` 段加同名参数组，无需改 .rs。

- main.rs 启动时把精确条目导出到运行时文件 `special_tuned.yaml`（每行 `包名:模式列表(逗号分隔):优先回退模式`，带标志位的条目追加第四段 `:activity-first`；正则条目无法按包名精确查找故不导出）并 info 打点。导出仅 `is_chiri_soc()` 下发生，非 ChiRi 机型不生成该文件。

生效范围与门控：

- 特调体系仅限 ChiRi：`determine_mode` 先判 `is_chiri_soc()`，非 ChiRi SoC 上特调映射一律回退全局模式。

- 只在 chiri 的 `Config` 挂载独立特调字段 `akmode`（缺省段：游戏特调兼未注册模式的回退）与 `tuned_profiles: HashMap<模式名, SpecialTunedConfig>`（**特调参数组**，2026-09-17 加：`normal/tuned_profiles.yaml` 的 `tuned_profiles:` 段，`get_tuned_profile(mode)` 按模式名取、缺省回退 `akmode` 段，**全部调用点唯一的取参入口**——不要再加第二个取参方法）；不要注册进 `get_mode`（只认 CLG 常规模式）。

- 白名单应用默认进特调：前台命中 `special_tuned_entry()` 就返回特调模式，不管 app_modes/global_mode 配了什么（`determine_mode` 里特调判定先于 app_modes）。rules.yaml 里给该应用配的普通模式只作为特调起始档（scheduler 侧 `get_ak_initial_tier` 识别）。**唯一例外 = `activity-first` 标志位（2026-11-07）**：条目声明该标志位、且本轮查到了**显式 activity 规则**（rules.yaml `app_modes` 里 `pkg/.Activity` 形式的键）时，特调**让位**——该 activity 按 app_modes 走普通模式（走 CLG，带触摸升频）；查不到 activity 规则时仍走包名回退。判定是纯函数 `special_yields_to_activity(activity_first, has_activity_rule) = activity_first && has_activity_rule`（`app_detect.rs`），未声明标志位的既有条目行为逐位不变。

- 全序（`determine_mode`）= FAS 白名单 > 特调（`activity-first` 且命中 activity 规则时让位）> activity 级 `app_modes` > 包名级 `app_modes` > `global_mode`。非白名单应用的模式优先级仍为用户 `app_modes` > `global_mode`；后端门控：非白名单包名映射到特调模式时 warn 并回退 `global_mode`（`app_detect.rs` 的 `determine_mode`）。

调度行为：

- 特调是完全独立调度：`src/chiri/tuned.rs` 的 `TunedGovernor`（akmode / playback / daily 共用）与 CLG 完全解耦。前台为白名单应用时由 `mod.rs` 的 scheduler_ipc 先 `cpu_governor.release()` 再 `ak_governor.init_policies()` 接管，退出前台反向释放。**全部特调模式共用这一套连续控制**（每 40ms 按组内最大占用 × headroom 直接算上限，升频立即执行），差异只在参数组；**`boost_affinity`**（参数字段，默认 true）= 是否走 boost 类亲和（cpuset 收窄 big+prime + core_ctl 保大核常在线）——游戏保响应 true，省电型特调（playback/daily）必须 false：保大核常在线与「贴负载降频」相反（空转漏电），且会把前台重线程钉到大核组被低上限压住。`is_boost_mode` 命中的特调再经 `tuned_boost_affinity()` 二次过滤。**`util_smoothing`**（参数字段，默认 1.0=不平滑）= 决策负载 EMA 系数：抖动负载下「升频立即执行」会被瞬时尖峰反复推高上限（降频又被 hold 拖住），上限均值反而高于带平滑的 CLG（2026-09-17 日志回放证实），现值 playback 0.25、akmode 0.85（2026-09-22 扫参定值，以 tuned_profiles.yaml 为准），游戏保持 1.0（响应优先）；daily 组已整体移除。**降频计时重置语义（同日修复）**：down_target 只在目标**明显回升**（> down_target + hyst）时重置计时，下探/微调只更新目标——原「档位不等即重置」在抖动下让上限卡高位降不下来（回放中平滑 util 都降不动），连续控制退化成「只升不降」。

- 特调模式下息屏保持 akmode 接管（akmode 已统一 schedutil，息屏随负载自然降频省电）；非特调走 CLG doze → 超时 scenemode（见「息屏省电与屏幕状态」——2026-09 曾短暂暂停后**已恢复**，屏幕状态正常驱动息屏/亮屏切换；旧的「[已暂停] 屏幕状态不驱动调度」描述已删除）。

- **模式家族（2026-09-17 重申）**：CLG = reduce/default/boost（兜底档；2026-09-16 由 powersave/balance/performance/fast 改名，id 与 feature.yaml 段名/rules global_mode/current_mode.chr 同名，显示名走 i18n `mode.*`）；**stardust = scenemode（独立息屏轴，不产生模式值；2026-09-18 起在 UI 家族体系注册 `mode.family.stardust`——不管实际运行中看不看得到都占位，不并入 CLG）**；**down（停摆布尔）是独立家族 `mode.family.down`（kind `'down'`），不属于 stardust**；**rhine = vector/contingency/babel/frozen（仅实验室**，rhine.chr 经 global_mode 覆盖驱动）。CLG 档位语义：reduce 升频门槛最高、上限压低（2026-09-26 8550 现值 up_threshold 0.90、perf_ceil 0.60）；default 为默认兼参考基线（up_threshold 0.88、perf_ceil 1.00，0923 起不封顶）；boost 升频更激进（up_threshold 0.55）。**档位参数随调参迭代，真值只认各 feature.yaml，文档不维护第二份数字**。档位由 rules.yaml 生效模式决定（明日方舟 app_modes > global_mode）；特调期间固定应用；所有档位都能使用硬件最高档位。

- 档位差异仅在升降频策略参数和防抖等待（wait_ms，每档可不同）。核心组区间随命中 SoC 变化，统一在 `common::chiri_core_ranges()`（8550 little 0-2 / big 3-6 / prime 7；8475 0-3/4-6/7；8998 0-3/4-7 无 prime），akmode 与 CLG 触摸升频共用。每组独立 up_core_count/up_util_percent/down_core_count/down_util_percent：核心数为组内绝对个数，yaml 写整数，0 = 组内任一核心命中即触发，写大值如 64 = 关闭该方向判定；占用率写整数百分比，加载时转 0..1。

- 动态限频（schedutil + 负载驱动升降 max）：`TunedGovernor` 激活时写 schedutil、min 压到硬件最低、max 设为硬件最高。`on_load_update`（特调 40ms tick）用当前档位策略参数按核心组判定升降，升频优先：升频 = 任一组内达到 up_core_count 个核心 util > up_util_percent；降频 = 任一组内达到 down_core_count 个核心 util < down_util_percent（达到 = 组内核心数 >= core_count，即配置值就是绝对个数）。统计口径：util 恰为 0.0 的核心（离线与整窗空闲的在线核均为 0.0、不可区分）不计入升频 over、但计入降频 under——空闲即低负载，避免挂机/息屏时永不降频。升频前检查实际频率（scaling_cur_freq）是否已达当前设定的 max（schedutil 余量），达到才在频率表中升一档；降频直接把 max 降为当前实际频率对应档位（`read_cur_freq` 后 `partition_point` 找 <= 实际频率的最高档，实际不可读回退降一档，绝不高于当前 max），max 上下限均为硬件上下限。升降频带 wait_ms 防抖（升降后 `after_change_duration_ms` 内减半）。CLG 与 akmode 同构：min 压硬件最低、只调 max。

- 特调参数独立成文件（仅嵌入 normal/，非处理器绑定）：`module/config/normal/tuned_profiles.yaml` 定义缺省段 `akmode` + 按模式名分派的 `tuned_profiles` 段，经 `common::embedded_tuned_profiles_str()` 编译进二进制，不放在默认 `feature.yaml` 里。原处理器目录 `{soc}/akmode.yaml` 绑定已在 4cb4d97 重构中移除（磁盘已无该文件，勿再加回）。嵌入内容解析失败时 `set_special_tuned_available(false)` → 特调不可用、白名单应用回退 CLG（不再保留旧值用默认参数接管 CPU）。

- 特调接管失败冷却：`TunedGovernor::init_policies(mode, cfg)` 返回 `bool`（无可用 cluster 即 false）。scheduler_ipc 在三个特调接管入口（亮屏恢复/ModeChange/ConfigReload）检查返回值，失败时置 `tuned_cooldown_until = now + 300s` 并 warn 打点 `scheduler-tuned-cooldown`，5 分钟内该特调模式不再触发、改由 CLG 接管（冷却中特调模式名保持，息屏 doze/亮屏恢复均走 CLG 分支），冷却结束后经 ConfigReload 或下次 ModeChange 自然恢复重试。

WebUI 侧：

- 设备形态两态：`contract/sources.ts::deviceKind()` 依据 active_config 是否指向处理器子目录判定 `chiri` / `unknown`（非 ChiRi 与读不到一律 unknown，界面显示「无法判定」）。状态落在 `src/state.svelte.ts`。

- 特调/FAS 在 WebUI 为只读标注：`data/whitelists.ts` 解析白名单，仅 `chiri` 机型显示「特调 / FAS」标签（其余不显示）；不提供专属特调模式选项、不做特调清理/重扫修复。应用性能模式已禁止在 WebUI 指定（rules.yaml 只读），「应用」页为只读规则查询（2026-10-22 起不再拉取安装应用列表）：按包名分组展示特调/FAS/app_modes（含 activity 级覆盖），正标题应用名（内置静态表 `data/app-labels.ts`，不读安装状态）、副标题包名，activity 行不缩进且模式用独立 chip，提供「刷新规则」按钮（读取中禁用防并发）；动态模式/全局模式/Activity 开关/忽略包名归状态页「生效配置」，该块只报当前型号（如 `sm8550`），不展示文件路径。

- 当前模式读取与自愈：`contract/sources.ts::readCurrentModeRaw()` 读 `current_mode.chr`（内容为模式名原样字节、无换行无空格）；守护进程启动时写一次、模式切换时写、并常态每 5 秒**无条件**重写一次（两套 scheduler_ipc 各一份实现），因此**不能用 mtime 判断模式变化**；守护进程停止后文件是陈旧值，界面须结合存活探测呈现。文件为空/缺失时界面显示「未知 · 尚未产生模式记录」，与「模式名不在已注册档位内」区分开。

### FAS 帧感知调度（单实例 + 延迟进出，ChiRi 专属）

- **说明**：下文 2026-09-22「共 5 条目、4 份配置」为首批历史记录；FAS 白名单与配置现状以本条之后的首条 2026-12-23 记录为准。

- **FAPS 零掉帧分支（2026-12-23）**：FAS 家族新增模式 id `faps`（WebUI 显示 `FAPS`，`ModeKind` 仍为 `fas`）。`normal/fas/<应用>.yaml` 设 `faps: true` 时 `determine_mode` 返回 `faps`；`is_fas_mode()` 同时识别 `fas`/`faps`，调度器仍复用同一 `FasManager`/`FasController`/boost 亲和与 uclamp hook。FAPS 策略：有效地板在帧反馈与 load-only 两条路径统一为 `perf_cold_boot`（叠加同一 AI floor 偏置），不做稳态衰减、util 目标偏移和性能不足常规降档，关闭两条低 perf 升档启发式（真实超帧 overshoot 快车道保留）；PID 使用精确 target（margin=0），util 软封顶旁路，任何超目标预算帧持续抬频并进入 jank 保护——轻微缺口按缺口比例 `+0.03..0.10`/帧，严重缺口（>1.35×预算或窗口均值 <85% 目标）直接抬到 `perf_ceil`；每段保护期首次进入记 `fas-faps-boost` / `fas-faps-crit`；应用切场/加载退出同样保持高地板。原生档识别仅在 120 帧满窗、±4fps/8% 标准差内接受（允许游戏自身切换低档），`perf_ceil` 与热限频边界不变。当前 `dfm`（三角洲行动）、`klbqm`（卡拉彼丘）、`snqx`（少女前线2：追放）设 `faps: true`；其余 FAS 保持普通 `fas`。回退 = 对应配置改回 `faps: false`（回普通 FAS）；完整回退另恢复 mode/调度判定。

- **FAS 白名单与配置现状（2026-12-23）**：`normal/fas.yaml` 共 9 条目、8 份配置（在 2026-09-22 首批 5 条基础上新增 `com.tencent.tmgp.dfm: dfm`、`com.happyelements.silverpalace: silvercity`、`com.idreamsky.klbqm: klbqm`、`com.Sunborn.SnqxExilium: snqx`；`sgame` 由国际服/国服共用）。`snqx.yaml` 为少女前线2：追放，`faps: true`，候选 `fps_gears`/`target_fps` = `[30,45,60,120]`、`fps_margin: 3.0`、`perf_init: 0.50`、`migration_cost_ns: 400000`、`core_temp_threshold: 0.0`、不启用 `perf_lock`，待同版本确认游戏内可选档与真实 FPS。新增规则包/白名单包时同步 `webui/src/data/app-labels.ts`（WebUI 覆盖测试检查全部规则包是否有展示名）。

- **当前所有权与叠加契约**：游戏 owner 与检测前台分离。`FrameUpdate` 携带采集时的 PID/generation，旧队列不在出队时重标。反馈暂停/恢复、新实例或进程替换建立新帧会话；探针摘挂时 drain 并用同源 `CLOCK_MONOTONIC` 截止界标过滤迟到事件。帧反馈暂停期间仍是唯一算力 writer，按各 policy 实际 CPU 集合的负载调频，不把 overlay 前台线程 util 或低 FPS 解释成游戏算力不足。恢复清空反馈状态并经过 12 个有效新帧预热；无帧超过 500ms 回退 load-only。**500ms 帧静默/反馈暂停仍按原契约重置帧窗口、PID 与预热，但不清原生档锁、降档退避和升档冷却**；这些档位记忆仅在换游戏、重建会话或档位表变更时经 `reset_session_gear_state()` 归零。温度刷新同时由负载驱动，热安全上限优先于地板/hold。以下历史段中的「频率停在最后状态」不再适用于延迟退出期。
- **混合前台焦点算法（2026-10-16 起，用户定名）**：`src/chiri/fas_focus.rs` 的 `Focused`/`LoadOnly`/`Grace` 三态决策。用户可见行为等价于「这个前台现在该不该拿帧驱动」，`mCurrentFocus` 只是输入之一而非判据本身。**帧率优先规则**：窗口证据判为 `LoadOnly`（即 `VisibleUnfocused`）时，若帧源仍在正常供帧（`FasManager::frame_feedback_active()` = `!uses_load_control()` = 帧反馈使能 + 已过预热 + 最近一帧未超 `FRAME_FEEDBACK_STALE` 500ms），维持帧驱动、不降级为仅调频。动机：游戏上盖帧率悬浮窗/输入法时游戏窗口不再 `Focused`，但帧数据仍可取，降 `LoadOnly` 会关掉帧驱动、被用户感知为「FAS 异常退出」。**边界**：本规则只作用于 `LoadOnly`；`Hidden`/`Unknown` 仍走 `Grace`，「有叠加画面时退出 FAS 是预期行为」语义不变。**两处实现硬约束**（写错即规则静默失效）：① 判据必须在「暂停反馈」**之前**读取，否则 `set_frame_feedback_enabled(false)` 使 `on_frame` 早退、`last_frame_at` 不再更新，判据恒 false 且不自愈；② 帧源仍供帧时不得抢先暂停（暂停会 bump generation 使本次窗口观测失配 → `evidence=None` → `Grace`，即「帧率可用却退出」）。判据不用 `frame_source().frame_feedback` 单字段：load-only 会话该字段也为 true，会把「正在仅调频」误判为「能取到帧率」。
- **焦点会话代际与帧反馈代际分离（2026-12-22 修）**：`FasManager::focus_generation` 只在新建实例或同包 PID 替换时递增，`reconcile_fas_focus` 的 `WindowRequest.generation` 必须用它；`FrameSource.generation` 仍随帧反馈暂停/恢复递增以拒绝旧帧事件，但不得传给窗口探针。且 warmup/stale 时不得抢先 `set_frame_feedback_enabled(false)`（会 bump generation 并 `reset_frame_feedback`），只允许 `Focused`/`LoadOnly`/`Grace` 的最终决策切换反馈。否则一次焦点证据刚拿到就被 feedback generation 变更作废，形成「暂停 → 重新 attach → 预热归零 → open-loop」循环；1222-170710 PID5277 共 9 次 uprobe 挂载，7 个间隔 ≤5s、最小 0s。
- **焦点探针异步宽限与同会话缓存（2026-12-23 修）**：`1222-233948`（70006-ai）仍有 34 次 `已挂载 uprobe`；KLBQM PID21167 在 20:29:43 激活同秒挂两次、退出前 20:36:37–41 四秒内挂四次，PID801 在 21:09:03 同秒两次、截图返回后 21:11:23–26 四秒内挂四次；同包 29 次进入 open-loop / 27 次恢复、67 条「帧反馈静默」错误。根因是异步 `dumpsys` 尚未返回时就直接把 `evidence=None` 判成 `Grace`：同会话 `ModeChange`/`PackageSwitch` 与反馈切换仍会清 `window_probe`/`confirmed_focus`，于是下一拍 `SystemLoadUpdate` 暂停反馈、摘探针，查询回包后再恢复，反复预热。现 `confirmed_focus` 按 `(package,pid,focus_generation)` 匹配并忽略瞬态 raw foreground 变化，但只在过滤前台仍为 owner 且 5s TTL 内有效；新焦点会话首次进入且过滤前台/进程身份匹配时播种一次 5s 探针启动宽限（同会话已有确认即使过期也不重播），`fast_same` 只刷新缓存、反馈切换和同会话返回不再 invalidate；owner 失去过滤前台立即清缓存，过期仍走 `Grace`，不无限保活。回退 = 移除启动宽限并恢复反馈切换/同会话返回时的 invalidate。
- **窗口证据**：cgroup 是低成本候选，不是可见性证明。可疑前台变化按需启用单后台 **两条** `dumpsys` 查询并合并：`-t 1 window`（提供 `mCurrentFocus`/`mFocusedApp`）+ `-t 1 window windows`（提供 `mObscured`/`mViewVisibility`/`mHasSurface`）。两条**互补**，只用后者会让焦点判定恒不可达，只用前者会缺遮挡字段而连 `VisibleUnfocused`/`Hidden` 都判不出。段间以 `== CHIRI-DUMPSYS-SEGMENT ==` 分隔，按段取字段。正常稳定前台不扫描。查询最小间隔 3s；**每段各自** 800ms 超时（不共享预算，否则第一段耗时会挤掉第二段）；单段输出上限 512KiB；错误退避 5s、Unknown/不支持退避 15s，证据从查询开始时计龄且仅 5s 有效。请求绑定 owner PID、generation 和 raw 前台，revision 防止旧/乱序结果回填。可见且 `mObscured=false` 的失焦窗口保持 owner/load-only；隐藏、格式缺失、失败或过期仅使用有界退出宽限，不无限续期。返回确认在模式去重与 deadline 到期前处理，离开请求幂等且 pending 目标随最新前台更新。分屏、小窗、PiP 依靠相同窗口证据，不凭包名分类。**ROM 字段支持已由 2026-10-16 真机验证**（8550/PHB110，ColorOS），详见下条；**真实遮挡仍需更多设备验证**。
- **解析兼容（2026-10-16 真机实测补充）**：`window_visibility::parse_windows` 必须容忍 ROM 差异，三条已实测入测：① `window` 段的 `Window #` 有两种格式 —— `Window #N: WindowStateAnimator{…}`（无组件名）与 `Window #N Window{token u0 pkg/Act}`，各 26 条并存；② `mSession=Session{…}` 是**行内**出现的（`mDisplayId=0 taskId=851 mSession=… mClient=…`），不能按行首匹配；③ AID 形式 `u0aNNNNN` 与同块 `mOwnerUid=NNNNN` **必须归一到同一 uid**（AOSP 文本形式里 appId 已是最终值，`android_uid` 不得再加 10000，否则两者恒不相等 → 所有窗口落 `unknown_owned` → 恒 `Unknown`）。**教训**：合成 fixture 的字段布局会掩盖真实 ROM 形态，两处旧 bug 都因 fixture 恰好写成行首/恰好没触发偏差而长期逃过测试；新增解析逻辑一律用**真机原文**做夹具。

- 白名单与模式判定：`module/config/normal/fas.yaml` 精确包名→配置名；`determine_mode` 优先级 = FAS 白名单 > 特调 > activity 级 app_modes > 包名级 app_modes > global_mode（特调声明 `activity-first` 且命中 activity 规则时让位，见「特调」节）；rules.yaml 中 "fas" 映射视为非法（`app-detect-fas-rejected` / `app-detect-fas-global-rejected` 告警回退）；`fas_available()` = 白名单非空且至少一个应用配置解析成功（fps_monitor/FAS_FG_UTIL 联动门控见「架构与事件流」）。

- **FAS 规则的设备适用范围**：`module/config/normal/fas/<name>.yaml` 按应用映射加载，会作用于所有命中该应用且启用 FAS 的设备；单台 PHB110 的日志不能单独证明某项白银之城参数适用于其他设备。设备相关配置须有跨设备证据，或先增加明确的设备覆盖机制。

- **单实例 + 延迟进出（2026-09-17 重构，原多实例已废弃）**：`src/chiri/fas_manager.rs` 的 `FasManager` 同一时刻至多一个白名单应用被接管（`instance: Option<FasInstance>`）。白名单前台 → `activate`（FasController.load_policies 快照频率 + **GovernorGuard 把各 policy 的 `scaling_governor` 切 performance**，原值快照待恢复）。**governor 的两个写者 2026-09-28 统一走 `utils::write_sysfs`**（写前 `enable_perm`、**不**在收尾 chmod 0444、失败读回校验即算成功）：原引擎侧用 `try_write_file`，写完把节点留在 0444，随后治理层 `GovernorGuard` 的裸 `fs::write` 必然 `EACCES`——全部已收 daemon.log 里它的成功行（`governor-switched`）**0 次**，FAS 期的 performance 实际只由引擎写入、guard 从未拿到快照（退出时也不做恢复）。**凡 sysfs 结点写入一律走 `write_sysfs`**，普通配置文件才用 `write_to_file`/`try_write_file`；失去前台不立即退出 → `request_delayed_exit` 进入 **延迟期**（`FasRulesConfig.deactivate_delay_secs`，**缺省 2026-10-16 由 15s 改 3s**（用户定：非白名单前台接管时 mode 残留 fas 污染归因，3s 足以覆盖白名单应用间快速切换），normalize 夹 1..=600，`mdocs/fas-example.yaml` 可配）：mode 保持 fas、FAS 仍持有接管（频率停在最后状态、governor=performance），期间切回白名单应用由 activate 无缝续期；到期由 1s 遥测块的 `tick()` 完成退出（reset_all_freqs + clear_game + governor 按快照恢复），并按延迟期记住的目标模式（`pending_mode_after_fas`，fas→X 的 ModeChange 被延迟时记录）重新接管——contingency/babel 走 apply 的 lab 分支，其余走 `apply_mode_takeover`。ModeChange 的 fas→非fas 分支因此**不再立即切换**（拦截在 mode_clone 更新之前，避免「文件写 default、FAS 还持着频率」的中间态）。C5 收尾 deactivate_all（DOWN/panic/进程收尾/fas_enabled=false 热重载）立即全退。事件路由：FrameUpdate/SystemLoadUpdate/温度只喂活跃实例。

- **FAS 激活不得用 raw foreground 作前门（2026-12-22 修）**：`app_detect` 的 `raw_foreground_package` 是未过滤的 cgroup 首候选，可被 systemui / IME 等干扰；1222 包 KLBQM 在 14:35:52 已判 `reduce -> fas`，但调度器因 `raw_foreground == package` 未激活，持续 1391s 仍记 `mode=reduce`（6.59W）。ModeChange、PackageSwitch、DOWN 退出重建与 1s 兜底四个激活入口不得再要求 raw 前台等于目标包；它们只接受过滤后的前台快照、FAS 白名单/ready、owner 身份或 PID/starttime、冷却门控，raw foreground 仅留给 `reconcile_fas_focus` 与窗口焦点取证。回退 = 恢复四处 raw 比较（会重现合法 FAS 模式滞留）。

- **governor 单一写者（2026-10-20/12-22 收口）**：`scaling_governor` 的快照、切 `performance` 与恢复只归 `GovernorGuard`；`PolicyController` 不再保存 `orig_governor`，`policy_mgmt` 也不重读或二次写回 governor。`load_policies` 只接管各 policy 的频率边界。这样不会在 Guard 已切档后再取到假的 `performance` 快照，也没有双写者竞争与退出泄漏；`reset_all_freqs` 只恢复频率，随后由 `FasManager::deactivate_active` 统一 `governor.release()`。旧 `orig_governor` 字段、重复写路径及 `fas-governor-write-failed` / `fas-governor-reset-performance` i18n 键均已删除。凡 sysfs 写入仍走 `utils::write_sysfs`（写前 `enable_perm`、不把节点留成 0444、失败读回校验），不得恢复裸 `fs::write`。

- 同模式热切换：新增 `DaemonEvent::PackageSwitch { package_name, pid }`（app_detect 主循环在模式不变且 ChiRi 且前台包变化时发射；非 ChiRi 机型不发射）。fas→fas 切换序列 = deactivate_active → activate → fas_affinity_hook；另有 1s 遥测兜底（事件丢失/启动即 fas 自愈：非活跃且冷却外且白名单命中 → 三 governor release 后 activate；启动残留 fas 模式且前台非白名单且三 governor 均不活跃 → CLG default 自愈）。兜底块仅亮屏时执行——息屏时 FAS 必须保持释放，否则会把息屏前旧包名拉回 FAS、绕过 CLG doze。

- FAS 模式下 CLG/特调/vector 全部暂停（三 governor release 后接管）；激活失败（load_policies 后无可用 policy）→ 300s 冷却（`FAS_COOLDOWN`，镜像 TUNED_COOLDOWN）+ CLG default 回退；进入 fas 的回退分支也先释放三 governor（可能从特调/极速切入）。

- **前台 util 口径（2026-09-23 修正）**：TGID 主路径 `compute_tgid_util` 以 adj = raw + pending 差分算 util（与线程级降级路径 `compute_thread_level_util` 同口径，基线存 adj）；旧写法「raw 差分 + 当前 pending」把上一轮 pending(t0) 重复计入（恒等式 consumed(t)=raw(t)+pending(t)），前台 util 系统性高估、FAS 输入失真，勿改回。

- 移除的调度（FAS 活跃期间豁免）：ChiRi 热保护仅当 `mode=="fas" && fas_mgr.is_active()` 时跳过（fas 模式但实例未活跃——息屏已释放/冷却/初始化失败——照常生效，否则 CLG doze 期间失去热保护；FAS 活跃时温度由 FasManager 每 3s 独立读传感器喂引擎内部限温，endfield 配置 core_temp_threshold=0 即关闭；1s 遥测温度读数保留）；触摸升频不参与（fas 非 boost，`is_boost_mode` 不含 fas）；scenemode 进入判定按 `!fas_mgr.is_active()` 门控（FAS 活跃即不进入——息屏保持接管后 fas 模式天然屏蔽 scenemode，FAS 失效后正常进入）；config_dirty/ConfigReload 的 CLG 分支对 fas 模式守卫（FAS 配置编译期嵌入静态）。

- **2026-10-05 FAS 日志判读**：① FAS 与 CLG 热阶梯脱节——FAS 只有电池 45℃ 单点护栏，CLG 的 41/43/45℃ 三级 cap 完全不作用；lolm 的 FAS 段有 53.6% 时间落在中档温区，却只有 4.6% 触发 45℃ 护栏。② FAS 段 snap 的 `cur/max=100%` 是 `min=max` 双写的构造结果，**不是锁 hw_max**；当时实频仅约 hw_max 的 55%（little 1498 / big 1930 / prime 1979 MHz）。③ 当时 15s 延迟退出期内 mode 仍写 fas，微信 / launcher / TIM 因而被记成 fas 并吃 FAS 频率（8.1W / 7.5W / 6.4W）；该延迟缺省已于 2026-10-16 缩到 3s，15s 是历史日志判读值。

- 息屏释放已完全移除（2026-09，原 C4 doze 更早已废弃删除）：原 `ScreenStateChange(false)` 在非特调分支统一 `ak/vector release` + （fas 活跃时）`fas_mgr.deactivate_active()` → 走 CLG doze → scenemode 全局接管。现 FAS 与屏幕状态完全解耦：**FAS 激活/去激活仅由前台包名驱动**，息屏保持接管（fas 活跃时跳过 doze）、boost 布局全时段生效、1s 兜底与 FrameUpdate 喂帧无 is_screen_on 门控、ModeChange 息屏 fas 特殊分支删除。仅 FAS 失效（初始化冷却/异常）后息屏才走 doze → scenemode：亮屏恢复分支的 fas arm 对失效场景激活 CLG default（唯一恢复路径），1s 兜底在冷却结束后重新激活 FAS（activate 复用保留实例 + apply_freqs，activate 前 release 全部 governor，且若 scenemode 激活先恢复全部在线核）。勿改回「息屏 enter_doze 写低频锁、亮屏 exit_doze 恢复」：锁屏前台无帧事件时 apply_freqs 恢复路径不触发（且被 freq_hold_frames 挡 2 拍），全簇锁死最低频表现为亮屏 0.2fps。

- 线程亲和预留接口：`fas_affinity_hook(affinity_mgr, corectl_mgr, active, fg_pid)` 在 chiri/mod.rs，FAS 激活/去激活时调用；当前职责 = FAS 激活期放开 top-app uclamp.max 为 100（快照还原；boost 进入按机型写入的 85 会钳制 EAS 对重线程的 capacity 视图、抑制 prime 放置，与 FAS 让 prime 承载负载相悖——8475 实测 prime 空转 45%；FAS 激活期 min=max 锁频绕过 schedutil，85 对调频无效仅剩放置负效应；去激活时若 boost 已退出则跳过还原，由 restore 链归位避免把 boost 值泄漏到 normal；8998 内核 4.4 走兜底探测永久跳过），后续 FAS 线程钉核扩展也在此实现，无需再改事件循环接线。**同一「放开 100」机制已与特调（akmode）共用**：方法改名 `set_boost_uclamp_override`，由 `apply_affinity_and_corectl` 按模式同步 uclamp 归属（特调 → `Some(true)` 本函数负责、fas → `None` 让出给本 hook、其余 boost → `Some(false)` 保证不残留 100）；8550 实测 arknights 特调下 big 饱和 47.6% 而 prime 仅 37%，正是 85 抑制 prime 放置的同一现象。

- FAS 白名单与配置（2026-09-20 起，终态 2026-09-22）：`module/config/normal/fas.yaml` 共 5 条目、4 份配置——`com.hypergryph.endfield: endfield`、`com.levelinfinite.sgameGlobal: sgame`、`com.tencent.tmgp.sgame: sgame`（**王者荣耀国服**：国服玩家实际玩 tmgp.sgame，此前白名单只有国际版 → 国服一直 default 裸跑 4.65W；sgame.yaml 已补 per_app_profiles）、`com.tencent.tmgp.speedmobile: speedmobile`、`com.tencent.lolm: lolm`（后两款同日新增，此前 default 裸跑 prime 顶格 0.61-0.67 util、迁移 1.2-2.1 万/s、4.13/3.09W；speedmobile/lolm.yaml 抄 sgame 模板）。sgame.yaml：fps_gears [30,60,120]、target_fps [60,120]、perf_init 0.50、core_temp_threshold 45（电池温度护栏）、migration_cost_ns 400000；perf_ceil 不覆盖保持 1.0，遵守「不限制最高性能释放」硬性约束。**扩容与参数均无真机 fps 验证**（2026-09-22 起未补；同版本观察口径下按 `mdocs/socList.md` 的「配置就绪」对待）。新增 FAS 游戏 = fas.yaml 加一行 + 新建 normal/fas/<配置名>.yaml，无需改 .rs。

- **FAS 快升慢降（2026-10-16 契约，`fas_types.rs` + `gear_state.rs`）**：升档确认 `d_up_confirm` 60→**45 帧**（升要快）；升档后进入 `DOWNGRADE_MIN_DWELL_FRAMES=120`（≈2s 墙钟，过 `scale_frames`）的**降档驻留期**——`downgrade_dwell_frames > 0` 时普通降档确认流被抑制（`downgrade_confirm_frames` 清零、`frame_pipeline` 逐帧递减）。**兜底不受驻留限制**：原生档识别与极端卡顿路径（`detect_native_gear`/`is_extreme`）在驻留期仍可直接降档，驻留只挡「慢降」常规确认流与 boost 抢救（`else if self.downgrade_dwell_frames > 0` 分支在 `recent30` 取消分支之后、boost 抢救分支之前；同时 `cancel_boost()` + `downgrade_confirm_frames = 0`）——不得把驻留检查放到这两条兜底之前。依据：logd_1016-165413 实测 185 次档位切换、15:13 附近 30↔45 秒级连打（confirm=10 帧快车道下仍抖）；包2 同场景待复核。
- **FAS 升档瞬间落点（2026-10-05）**：`MIN_UPGRADE_PERF_CEIL = 0.62`，替换 `do_gear_switch` 中 `min_upgrade_perf` 的 clamp 上限；120fps 档的 `new_fps/144` 会撞上限，因此 0.62 就是升档瞬间落点。降档侧 `max_downgrade_perf` 未改；`pid_jank` 的大帧紧急跳频仍直接抬到 0.70。
- **FAS 档位状态机判据（2026-09-28 修、2026-12-22 补回滞）**：普通升/降判据必须**同源同尺度**——普通升档 = `recent30 >= next - 10 && avg_fps >= tfps*0.9`，降档触发 = `avg_fps < tfps - max(10, tfps*0.15)`（高刷目标按 15% 放大死区，下限仍 10fps；1222 包 90fps 正常落在 80–85fps，旧的 `tfps-10` 会在 80fps 边界把目标误降到 75fps，形成 90↔75 回摆）；降档取消阈值现为 `recent30 >= tfps - 5`（`RECOVERY_HYSTERESIS_FPS=5`，留出 5fps 回滞，避免 2026-12-22 包中 `45.7` 长窗/`52` 短窗在边界反复翻转）。注意 `recent30` = 最近 30 **帧**均值（120fps 下仅 0.25 s）、`avg_fps` = 120 帧窗口均值——窗口按帧不按秒，`WINDOW_SIZE=120` 与各 confirm 计数都是帧预算（`scale_frames(x, tfps) = x × tfps/60`，`upgrade_cooldown` 也必须过它，否则冷却墙钟时长随档位漂移）。`consecutive_downgrade_count` 的指数退避（`cooldown = 90 × 2^n`，n ≤ 4）由普通确认降档与即时 native 降档共同调用 `record_downgrade_backoff()` 维护，升档不清零；两类降档都会清零跨档 `stable_gear_frames`。升档清零会让 backoff 恒为 `1<<1`、防抖失效，宽容度由 `update_stability_forgiveness()` 在「稳定跑满目标 900 帧」后逐档回收（换游戏/重建会话/档位表变更经 `reset_session_gear_state()` 归零；500ms 帧静默、反馈暂停/恢复与同游戏长间隔 `reset_runtime()` 均保留档位记忆），另有**时间衰减**：距上次降档超过 `DOWNGRADE_BACKOFF_RESET`(60s) 即视为新一轮降档、计数归 1——否则一次抖动期把计数推到 `min(4)` 后，16 倍冷却（≈24s 不许升档）会长期咬住后续孤立降档。原生档位识别 `detect_native_gear`（`|avg − g| < 8` 且 stddev < 10%）必须能命中「游戏原生 60fps」：原实现把它关在 `is_extreme`（`avg < tfps*0.40`）里，与自身要求交集为空（tfps=120 时需 `avg < 48` 且 `avg ∈ (52,60)`）、g=60 分支恒不可达，现提到降档分支顶部、与极端卡顿判定并列。

- **原生档锁与降档加速上限（2026-12-22 修，`controller.rs` + `gear_state.rs`）**：`detect_native_gear` 命中后写入 `native_gear_lock = Some(g)`（`set_game` / `clear_game` / `load_policies` / 换档到其他档时清除；**500ms 帧静默、反馈暂停/恢复、同游戏长间隔 `reset_runtime()` 均保留**，避免开环恢复后 45↔60 回摆）。锁存期间，离开原生档的证据必须长窗 `avg_fps >= next - 10` 且短窗 `recent30 >= next - 5`，并跳过两条低性能启发式升档；显著超帧（`overshoot > 1.35`）仍按真实帧证据升档。降档加速只在 `min(perf_index + inc, 0.90) > perf_index + 0.005` 时启动并记 `fas-downgrade-boost`（日志 P 值保留三位小数）；已在 0.90 以上或增益不足 0.005 时直接进入降档确认，不再把“抢救”写成 `P 1.00 -> 0.90` 或 `0.90 -> 0.90`（1221 包 1771 条降档加速里有 873 条这种反向降频；1222-170710 另有 3 条 `0.90 -> 0.90` 的无效 boost）。KLBQM 在 1221 包有 3,730 条有效 FPS，其中 1,755 条 <60（高帧约 85–90、低帧中位约 45.5、最低 21.6），并有 135 条 `P 1.00 -> 0.90` 与大量 `45↔60` 切档；1222-170710 两个会话共 25 次 `45→60`，其中 23 次发生在 open-loop 恢复后 15s 内，且 90→75→90 在 7/16s 内出现 2 次，90fps 目标实测 83–85fps、75 目标约 70–74fps。原生档锁不能退化为弱升档捷径，必须保留高帧恢复通道。
- **普通降档后的重入回滞（2026-12-23 修）**：70006-ai 新包仍有 12 次 `45↔60`（5 次 `45→60` / 7 次 `60→45`）：20:30:11 的 `60→45` 因帧窗抖动未命中原生识别，`native_gear_lock` 未建立，随后低 perf/普通升档在约 50fps 就把目标抬回 60；21:09:10 已 native 锁 45，但旧条件 `avg >= next-10` 仍允许瞬时 111fps 后重回 60。现把 `strong_reentry` 定义为 `native_locked || recently_downgraded_from(next)`（距上次从该档降下 60s 内）：重入必须长/短窗同时 `>= next - 5`，且两条低性能升档启发式在 `strong_reentry` 时一律跳过；显著超帧 `overshoot > 1.35` 快车道保留（45→90 真实切档不受阻）。回退 = 恢复仅 native 强升档与旧 `avg >= next-10` 阈值。

- **FAS 帧源与校验修复（2026-09-25/26 契约）**：① 帧源——`libgui.so` 的 `Surface::queueBuffer` mangled 名随 Android 版本变化，硬编码签名解析失败即 uprobe 挂不上 → FAS 档位永不调整且每 500ms 重试、每秒 2 条 warn（一个会话数千行）。现 `scan_queue_buffer_symbols()` 读 ELF64 dynsym 按 `_ZN7android7Surface11queueBufferE` 前缀取全部变体（候选顺序：短签名→长签名→扫描变体），attach 失败按符号类 60s/其余 1/2/5s 退避（首次与每 10 次 warn、其余 debug），退避窗口内不再解析 ELF。判读：mode=fas 行 fps 列全空 + `error resolving symbol` 即此症。② 校验——`fas-freq-mismatch` 大部分是校验时序自噪声（升频先 max 后 min 后立刻读 scaling_cur_freq，内核调频异步、读到旧档）：verify 计时起点 = 目标值最后一次变化，稳定 ≥ `VERIFY_SETTLE`(200ms) 后抽查；QoS 被钳（内核 thermal/限频）时进 `qos_clamped` 态不重写不告警、`force_reapply` 跳过（300s 长窗口才 warn）——防篡改语义不变（口径见 CLG 节）。③ 接管期写 `/proc/sys/kernel/sched_migration_cost_ns`（`FasRulesConfig.migration_cost_ns`，sgame 400000），deactivate 按快照恢复。④ **帧探针失效的开环退化（2026-10-16 契约）**：帧探针失效时（含 uprobe 挂上但事件链路断，见 06 内核实测档案 ChirunoNeko 条），FAS 经 `uses_load_control()`（`controller.rs:231-236`，帧新鲜度 `FRAME_FEEDBACK_STALE=500ms` :15）转**开环**：`update_load_control`（`controller.rs:253-272`）取 CPU util max clamp 成 perf_index——档位死锁在初始值（`evaluate_gear` 仅帧事件驱动，`frame_pipeline.rs:332` 无帧永不执行，玩家开 90/120 帧永不升档）、jank 升档/原生档识别等降档保护全失效（都在帧流水线里）、频率被动跟随 util；温控不受影响（`thermal_perf_cap` 在 load-only 分支保留）。**唯一可见症状 = status.csv fps 列全 '-'**，不查该列开环完全隐形（修复方向未实施：帧静默 WARN + `frame_src=silent` 标记；用户 2026-10-16 裁决不再深究，重开需新证据）。

- **开环通知门控（2026-10-31，`[open_loop_notify]`）**：`FRAME_FEEDBACK_STALE=500ms` 判开环本身是对的，
  但**每次翻转沿都发用户通知**会把噪声放大成骚扰：A02-15 全量 `daemon.log` 实测 417 次进入开环 /
  178 次恢复 / **207 条通知**，配对时长中位 **1 s**、p90 **7 s**，抽样全是退游、加载、切后台的瞬态。
  现改为「持续时长」触发：`OPEN_LOOP_NOTIFY_AFTER = 10s`，进入只记 INFO；同一段开环满 10 s 才
  `post_notification` 一次并 warn；恢复记 INFO 带 `open-loop {}ms`。PID 替换（`activate` 的
  `!same_identity` 分支）与 `deactivate_active` 都要清 `open_loop_since/open_loop_notified`——
  不清理会让上一会话的计时把新会话的首条通知吞掉。controller 侧 `error!(fas-loop-open)` 保留
  （「开环=功能性失效」的错误标记本身没错），本次只改用户可见层。**2026-12-23 补**：新增
  `frame_feedback_silent()` 区分预热与真正静默——`uses_load_control()` 仍含 12 帧预热（控制上照旧走
  负载调频），但 reset 后 500ms 内等待首帧不算静默；`fas-loop-open` 错误与开环通知只按
  `frame_feedback_silent()` 判定，不再在激活瞬间把正常预热记成开环/帧静默。

- **FAS 帧源门控与播放态旁路（2026-09-27 契约，P2-3）**：`monitor::FasSignal` 在 FAS 激活位（生产方 `FasManager`）之外增一个**播放态旁路采样**位，生产方是 `TunedGovernor`——`init_policies` 接管 `playback` 时 `set_playback(true)`、`release()` 清零（只碰这一位，不碰 FAS 激活位，故「FAS 是否接管」的判定不失真）。fps 探针挂载谓词从「FAS 激活」扩为 `frame_source_active()` = **FAS 激活 或（playback 接管 + `diag_active()`）**，`monitor/mod.rs` 的首激活待机与 `fps_probe` 循环顶部同用它：无限等待（稳态 0 周期唤醒），只有「playback 在接管但诊断总闸关着」这一支用 **1s 有界等待**兜底——诊断开关（`meta.dev_record`）改动不经过本信号、没有唤醒通道，挂上探针就每帧过 eBPF 比每秒醒一次贵两个数量级，故诊断关闭期间宁可摘掉。分流：FAS 会话帧全喂控制路径；FAS 未激活时帧只累**离线直方图**（投喂只白烧通道——调度侧对 FAS 未激活的 `FrameUpdate` 本就 no-op），满 1s 落一行 `event`（`decision=playback_fps`、`reason=n=<帧数>;b<档号>=<计数>`，档宽 4ms、窗口内无帧即整行不落；进入/离开旁路时窗口重起，防两段之间被算成同一秒），判读口径见 `.cursor/commands/devimp-log-analysis.md` 判定要点。**播放态不写 status.csv 的 fps 列、不判 jank**：视频没有应用申报的目标帧率，且同进程多 Surface（视频层 24/30fps + 弹幕层 120Hz）混流。**存续条件（2026-09-28 评估）**：该旁路唯一产物是这份离线直方图，而它的立项理由「热压制是否伤播放」已在 `logd_0928-170828` 上答完（中/硬档窗口长尾率与未压制基线同量级 0.0~0.4% vs 0.0%）→ 之后只有**要复核播放态参数**（`tuned_profiles.yaml` 的 hysteresis/down_hold）时才需要它（`tuned_thermal_floor` 已于 2026-09-28 定案不下探：该地板只在 `cap < floor` 即硬档生效，而硬档窗口里播放态的有效上限本就是 0.55，「无长尾」证明的是 0.55 够用、并未覆盖更低的值）；该条台账关闭后按仓库惯例注释掉旁路入口（`// [PAUSED]`，勿删代码）。汇总已固化在 `dvmain.py [7]`（只统计 `n>=15` 活跃窗口 + 长尾率）；已知瑕疵：同 app 多进程交替占坑（实测同秒 `9913→18144→9913` 反复 detach/attach，伴随 `PID 切换失败: perf_event_open failed`）→ 直方图实际只覆盖当前挂载的那个进程。

- 调度能力范围（相对 CLG 的扩展仅频率维度）：per-policy min=max 锁频（PolicyController，1.5s 回读校验防内核覆写）+ 容量加权分频 + util 软封顶 + PID/Jank 帧级响应；FAS 自身不做 cpuset/uclamp/core_ctl——线程摆放复用 boost 布局（fas 亮屏入 boost，见亲和章节），uclamp.max 放开经 fas_affinity_hook（特调同机制但经 `apply_affinity_and_corectl` 按模式同步，见上条）。

- **性能优先档 `[perf_lock]`（2026-11-07，`src/fas_types.rs` 的 `perf_lock: bool`，缺省 false）**：`normal/fas/<应用>.yaml` 显式开启后，该应用的 FAS 会话把每个 policy 恒定锁在 `perf_ceil`（=1.0 即硬件最高频），**Perf 自适应全部旁路**——PID 衰减、`apply_steady_decay`、util 软封顶（`ema_fg_util` 200ms 滞后的误压）、开环降频（帧反馈静默时 `update_load_control` 原按 `max(core_utils)` 下探，是 FAS 游戏最典型的 P 锯齿源）、`adjust_target_for_util` 的 target 下压。落点唯一：`policy_mgmt.rs::apply_freqs` 里在 util 软封顶之后、`thermal_cap` 之前执行 `self.perf_index = ceiling; effective_perf = ceiling;`，并令 `load_only = !locked && self.uses_load_control()` 与锁频互斥。**顺序是硬约束**：热降频压顶必须写在锁频之后（内核热限频的安全边界不能被锁频档击穿，`scripts/tests/fas_perf_tier_regression.rs` 的 `lock_applies_before_thermal_cap` 守这条）。开启时 `load_policies` 打 i18n `fas-perf-lock` 留痕（日志里 P 恒 1.00 是意图不是 PID 失效），`reload_rules` 支持热重载。**配套约定**：单档 `fps_gears`（如终末地 `[60.0]`）让 `next_gear/prev_gear` 恒 None，齿轮机升/降两段整段不执行，顺手掐掉「降档加速把 P 硬压到 ≤0.90」与「原生档识别 60↔120 翻面」两条已观测掉频来源。首个使用者 = `com.hypergryph.endfield`（用户 2026-11-07 指令：忽略功耗、绝对流畅）。代价是功耗与温升，故**逐应用显式开启、禁止改缺省值**。

- **FAS 起始档与低 perf 升档（2026-12-10 修）**：接管/热重载/非法目标回退一律走
  `initial_target_gear()`——取齿轮表中**最小 ≥60Hz** 的档，而不是 `max_gear`。依据：
  1127/1129/1202/1210 四包同机日志共 43 次 `设置游戏` 记录全部以 185fps 起步，而 sgame
  实际长期 60/120，随后 185→165→144→120→60 连降。`gear_state::evaluate_gear` 的两条
  低 perf 升档新增 `modest_gap = next - tfps <= 30.0`：只允许跨一个中间档（60→90、90→120），
  60→120 必须由 overshoot 或 `recent30 >= 110` 给出真实帧证据。回退 = 起始档改回
  `max_gear`，并删两处 `modest_gap &&`；上机判据见 `07-todos.md` 的 2026-12-10 节。

### CLG 调频语义（动态上限制）

- CLG 不再锁频 min=max，改为 schedutil 动态上限：接管时把 `scaling_min_freq` 一次性压到硬件最低，之后只写 `scaling_max_freq`（CLG 决定性能上限），schedutil 在 \[硬件最低, 上限] 内按瞬时负载自主调频，空闲间隙内核微秒级降频到地板，消除锁频方案"采样间隔（160ms）内频率下不来"的空转发热（8550 实测主要热源）。

- 上限语义下 `perf_floor/perf_ceil/perf_init` 约束的是上限（空闲实际频率由 schedutil 决定），`perf_floor` 允许被热保护击穿。

- **`util_smoothing`（2026-09-22 新增，CLG 决策负载 EMA）**：抖动负载下 max*util 每 tick 大幅摆动 → target_perf 翻摆、决策方向反复翻转、`scaling_max_freq` 高频改写（8550 QQ 实测大核 2048 tick 反转 458 次）。EMA 滤波（语义同 tuned 的 `util_smoothing`，1.0=关闭、缺省即关闭=逐位等价）后反转降约五成、写频降三成。default/reduce 配 0.5，boost 保持 1.0（响应优先）；α 0.35 可再降抖动但上限均值抬升更多。main* `max_util` 列为双语义：CLG 行写**平滑前**原始值（离线回放可自行试验系数）；tuned（akmode）行写平滑后的决策负载（2026-09-17 起语义变化）——离线回放按行来源/decision 区分，tuned 行不可再当原始 util 二次平滑。字段新增须同步：`config.rs` 字段+缺省+normalize+Default、`feature.yaml` 全部 SoC 文件（SoC 文件整份覆盖根，只改根不生效）、`mdocs/config-example.yaml`。

- **换前台即重置负载画像（2026-10-30，`[fg_reset]`）**：`CoreGroupWorker::run` 每轮先调 `refresh_fg_change()`，
  前台包名一变就清空本簇的**记忆类**状态（`ema_util=-1.0`、`steady_decay/steady_streak`、`up_wait/down_wait`、
  `high_zone_wait`、`fast_down`、`eem_press_streak`、`eem_cap_suspended`），**不动** `current_perf/current_freq`
  （频率由下一帧 flush 按新负载重算，这里改反而会让写频漏掉一次 clamp）。原因：EMA 与升降频确认都是
  「上一个 App 的负载记忆」——重载→轻载会拖着高频跑 ~1s（白耗电），轻载→重载要从旧 EMA 慢慢爬到位（点开就卡）。
  `ema_util=-1.0` 是已有的「首帧直接采用原始 util」哨兵，重置后等价于新 App 的第一帧。
  空包名（解锁瞬间 / 进程替换）不当作切换；同一 App 内 activity 切换仍走 `refresh_activity_override`。

- **FAS 防篡改强制重写改时间基准（2026-09-24）**：`freq_force_reapply_interval` 语义由「每 N **帧**」改为「每 N **秒**」（默认 30 秒，`normalize()` 钳制最小 1——旧实现写 0 会 `% 0` panic，看门狗反复重启）。旧行为在 120fps 下等效 0.25s 一次、144fps 更密，每次对 3 个 policy 做两次写频 + 两次 `re_unmount()`（实测游戏期约 24 写 + 24 `umount2`/s 且随刷新率放大）→ 现在降至 0.2 写/s、0 `umount2`；`PolicyController::force_reapply()` 里的两次 `re_unmount()` 已删除（它只 `umount2(MNT_DETACH)`、不重开 fd，对写入路径零贡献；`verify_prev_freq` 里那次保留）。副作用：`freq_hold_frames` 的 hold 不再被高频 force 击穿。**防篡改是异常兜底语义**：ChiRi 是设备上唯一的 userspace sysfs 写频调度程序、无竞争者（口径，2026-09-26 依内核源码分析修正；频率实际决策链 = waltgov + vendor hook（OMRG/frame_boost）+ FREQ_QOS 聚合，详见 `agentsdocs/06-kernel.md`「调频路径与竞争者」，ChiRi 写 scaling_max/min 是 clamp 不是频率决策，内核 thermal QoS 钳制是合法态不算篡改），节点被改写属异常态（残留旧模块、手动调试、内核异常态）。
- 全局省电向（2026-09-23 十三轮调参定稿方向：**不封顶，控高频门槛 + 动态范围**——用户口径：除部分特调外任何在用模式保留随时到最高频的能力；控功耗靠升频门槛/速率/平滑，不靠砍上限）。8550 default 现值：up_threshold 0.88、headroom_ramp 0.08、smoothing_up 0.60、up_rate_limit_ticks 3、up_jump_threshold 0.45、slow_up_scale 0.02、down_threshold 0.62、down_rate_limit_ticks 2、down_fast_threshold 0.30、spike_decay 0.10（离线模拟 QQ −3.7~−5.9%，且新参数下出现 cap≥70% 时刻 = 既压均值又保留冲高频）；per_cluster 仅 little `up_threshold: 0.95`——A510 r1 支持 AArch32、DT 能耗模型（coeff 251）低估其能耗，EAS 会把 64 位线程吸进 little，故抬高其升频门槛而非砍上限；affinity 升核 EINVAL 已按 `pin_incapable` 标记跳过。reduce：up_threshold 0.90 + perf_ceil 1.0；boost：up_threshold 0.55。**2026-09-28 天花板全拆**（R2 硬口径）：8550/8475/8998/根兜底的 `reduce` 与 `default` `perf_ceil` 一律 1.0、特调 akmode 0.95→1.0、playback `headroom` 0.85→1.0 且三簇 `per_cluster` 天花板（little 0.90/0.55、big 0.75、prime 0.80/0.50）整段删除；仅 SceneMode 的 `perf_ceil 0.12` 保留（R1 唯一允许不到最高频的轴）。拆掉的稳态降功耗能力由 T11 稳态下探接棒（见下条），交互响应仍由 touch_boost 兜。`module/config/feature.yaml`（根）是未命中 SoC 目录机型的兜底配置与代码默认值来源；**SoC 文件是覆盖层只改根不生效**。ceil 压低后交互响应全靠 touch_boost——「不跟手」应调 boost 而非抬回 ceil。FAS（sgameGlobal 等）仍是唯一 perf_ceil 豁免。历史演进：0920「禁压 ceiling」→ 0922 日常档 ceiling 0.80+per_cluster → 0923 推翻（不封顶），引用 0920/0922 的 CLG 数字一律过期。

- 多线程按核心组独立调度：每个 cpufreq policy 由一个独立的 `CoreGroupWorker` 线程管理，持有各自的 `ClusterState`（频率档位、`FastWriter`、`current_perf`、防抖计数器等），线程内自主完成决策 + 写频，核心组之间完全并行无锁。`CpuLoadGovernor`（`cpu_load_governor.rs`）是 Worker 线程管理器：`init_policies` 枚举系统 cpufreq policy、为每个 policy spawn Worker 线程（写默认调速器、min 压硬件最低、max 按 perf_init 设初始上限）；`release` 设置 stop 后向各有界负载通道非阻塞发送空唤醒包，再 join 全部 Worker。Worker 在收到包后先检查 stop、不会再处理该包，退出时自行恢复系统原始状态；通道已满时队列中的包也能唤醒接收并触发 stop 检查；`reload_config` 停旧 Worker + 用新配置 spawn 新 Worker（等价轻量 init，current_perf 重置到新 perf_init）。

- scheduler_ipc 通过 `on_load_update(&core_utils)` 将负载数据广播给所有 Worker（非阻塞 `try_send`，通道满则丢弃本 tick），Worker 线程内自主决策 + 写频，无需外部 flush。

- 升频 = 平滑抬高上限：ceiling 提升不强制频率跳变，无需读 `scaling_cur_freq` 做余量检查（旧 `clg-up-skipped` 机制已随锁频语义删除）。降频 = 一步到位降上限：防抖确认（`down_rate_limit_ticks`，极低负载命中 `down_fast_threshold` 免防抖）后直接写目标档（`ratio_of_freq` 同步 current_perf），降 ceiling 只收窄 schedutil 区间、不会把实际频率抬上去。`smoothing_down / slow_down_scale / down_fast_mult` 是 Yumi 参数，已随 Yumi 调度本体删除（2026-09-22），feature.yaml 里的同名键一并移除；README.en.md 里仍有其文档，属上游历史参考。

- 热切换配置重放 perf_init：`reload_config` 重置 current_perf 到新 perf_init 并立即写频，避免接管间隙 current_perf 掉到 0 后频率要从地板缓慢爬升数秒（息屏 doze/scenemode 切换同样经此热切换恢复，见「息屏省电与屏幕状态」）；模式变更 / ConfigReload 热重载同理。

- **写频滞回契约（2026-09-24 起）**：决策值到落盘之间有滞回层——CLG `write_dwell_ms` 缺省 320ms（2×160 tick）+ `write_deadzone` 0.03（决策落点在死区内不写频）；tuned 用 `gated_write` 80ms（2×40 tick）。两者可配（钳 0..5000ms / 0..0.2，0=关闭），feature.yaml 模板刻意不写。**豁免**（直接写、不过滞回）：触摸提频（升向）、fast_down（降向）、模式接管/释放、写失败补写；**热保护 clamp 零豁免**（过热有内核温控兜底，若豁免则温度毛刺绕过滞回直写频率、反致策略频繁调整）。背景：改前 little 决策翻转 2.0-2.3 次/s、prime 2.5 次/s 而实际写频仅 0.15 次/s（up_wait/hold 标签振荡），死区进决策层 + dwell 才压得住。三断链教训见 04。
- **方向稳定：死区 gate 双向对称（2026-09-27 修，P1-2）**：`on_load_update` 的 `[dir_stabilize]`——**上边补齐与下边同源的死区 gate**（落点与当前频差 <= `deadzone_band(write_deadzone)` = 写不进 sysfs 的 no-op up → 记 `hold`、不累计 `up_wait`、**不清 `down_wait`**），下边的 `up_wait = 0` 从死区判定**之前**挪到之后。根因改动前只有下边有这条 gate，上边任意 `+1e-6` 的目标抬升都走 up 分支并清零 `down_wait`，于是「本 tick 根本写不出一次频差」的单 tick 噪声也在翻转方向（实测 big 簇 52~86 次/分：coolapk 4.4 min 379 次、1s 内最多 6 次；QQ 达 7 次/s），两个方向的确认进度被互相抹掉。修后方向只由「真能写出一个死区以上频差」的 intent 决定，翻转至少要跨一个 OPP 档；没有新增参数，保守化的旋钮就是 `write_deadzone`（每档死区 = 该值 × 簇硬件最高频）。

- **CLG 高位升频门槛 `[high_zone]`（2026-10-13 新增）**：高位区（perf ≥ `high_zone_gate`）升频除 util×headroom 外还需「≥`high_zone_count` 个核且每核 util ≥`high_zone_util`」共同确认，防单核毛刺把上限推上去（修前高位只受 util×headroom 驱动、到达路径太松）。四参数（`CpuLoadGovernorConfig`，serde default）：`high_zone_gate` 缺省 0.85（perf ≥ 该值进入高位区）、`high_zone_count` 缺省 0（**0 = 关闭**）、`high_zone_util` 缺省 0.90（单核达标占用）、`high_zone_hold_ticks` 缺省 20（被连续阻塞满 N tick 强制放行一次，防错配永久卡死）；normalize 把 gate/util 钳 [0,1]、count > 0 才生效。`ClusterState` 增 `high_zone_wait` + `high_zone_hits()`（本簇 util ≥ 阈值的核数）；`on_load_update` 在 target 计算后插门槛块：old_perf ≥ gate 且 candidate > old_perf 时查 hits —— 达标即清 wait 放行；未达标则 `high_zone_wait += 1`，未到 `hold_ticks` 就**阻塞本 tick、冻结状态早退**（日志 `dev_tgt_perf = old_perf`、`decision = "hz_hold"`，不进 up/down 分支、不动 `up_wait`/`down_wait`），到 `hold_ticks` 强制放行一次并清零重新计数；**降频方向零影响**。门槛只压「决策意图」：不回写 `current_perf`、不碰写频 / 热钳 / 触摸 / CLG-PF 路径，故与「随时可到最高频」硬口径相容（重放自检断言 2000 tick 内 perf==1.0、freq==hw_max，阻塞下靠 hold 兜底收敛）。**回退 = 删三行 `high_zone_*`（`count` 归 0 即关闭）**。8550 reduce/default/boost 三段全部启用 `gate 0.85 / count 2 / util 0.90`（big 4 核取 2 = 50%；little 3 核取 2 = 67%，宁可略紧防 A510 贴顶；boost `perf_init 0.60` 起步即过 gate）。工具链：改 `on_load_update` 决策函数须同步更新 replay 三件套（`scripts/tests/clg_replay.rs` 模板 `ClusterState` + replay 版 `high_zone_hits` + `scripts/devimp/replay_clg.py` fields 提取），否则 scratch 编译失败。
- **升频速率闸判据前置 `[up_fast]`（2026-11-07）**：`on_load_update` 原先把 `up_wait < up_rate_limit_ticks` 的闸门放在 `is_high_load` / `is_significant_jump` 计算**之前**并秒回早退，注释承诺的「显著跳变立即升频」从未生效。1107 包 default 档实测 **30.6%** 的 tick 落在 `up_wait`、`up_wait`→真 `up` 中位 **478ms（3×160ms）**、36,278 次等满 3 拍、37.9k 段纯白等（playback/boost/reduce 全 1 拍，只有 default 吃 3 拍）。现改为先算两判据，闸门只拦「非显著跳变」：`if !is_significant_jump && up_wait < up_rate_limit_ticks { up_wait; return; }`；显著跳变路径直接 `up_wait = 0; current_perf = target_perf`（**一次给足上限**——CLG 写的是上限、schedutil 自己决定实际频点，抬上限几乎不耗能），高负载非跳变路径仍按 `smoothing_up` 爬坡。稳态无跳变时行为逐位不变；验证列 = decision 里 `up_wait` 占比、`len3` run 占比。
- **首拍不按尖峰衰减 `[spike_first_sample]`（2026-12-26）**：新建 Worker（模式切换 / `reload_config`）或换前台 App（`reset_load_state`）时 `ema_util = -1`、`last_util = 0` 表示负载画像尚未建立；此后的第一拍直接采用原始 `max_util`，不得进入尖峰抑制的 `0→高` 判据。否则首个 0.9x 高负载会按 `spike_decay` 被压到约 0.1、触发一次降频并把上限打到地板，下一拍才重新爬升。仅首拍跳过，后续拍仍按 `spike_jump_threshold` / `spike_decay` 执行；不改 `util_smoothing`、`perf_ceil`、`up_rate_limit_ticks` 或其它模式参数。修复后 70008 SM8550 日志回放：`down` 27.24万→25.83万、`up` 72.65万→73.45万，各批次 P99 理想频率不变、3 批次 P95 抬一档；仍需同版本真机复核功率/切换延迟。

### 稳态下探（T11）与相对能效模型（EEM）

- **稳态下探（T11，2026-09-28 新增）**：`steady_decay_*`（CLG 与特调各一份，缺省 `enabled=true`）。语义 = 对「写侧性能偏移」的**限幅积分控制**，被控量是 util：目标水位 `T = up_threshold × steady_decay_target_ratio`（缺省 0.90），util 高于 `T+band` 就回收（步长 ×2 防过冲）、低于 `T−band` 就加深（步长 `steady_decay_step`，缺省 0.01）、死区内保持；`steady_streak` 需连续 `steady_decay_stable_ticks`（缺省 12，≈2s）稳定才建立，**负载上行（Δutil > band）/ `util ≥ up_threshold` / 极低负载立即清零**。偏移只在 `flush()` 里从 `eff_perf` 减去（再 `.max(perf_floor)`），**绝不回写 `current_perf`**——否则会与升频分支的 `target_perf > old_perf` 比较打架产生振荡；自限性来自「压频 → 真实 util 被 sched_switch 记账反馈抬高 → 触阈值即清零」。为什么不做「稳态就无脑累加」：那会形成 2~4s 的频率锯齿（正是 R6 要防的震荡）。配套特调 `up_confirm_ticks`（缺省 2）= 严格升频审批，目标比当前高时需连续 N tick 才抬升（CLG 侧本就有 `up_rate_limit_ticks`）。全部参数可在 feature.yaml / tuned_profiles.yaml 覆盖。**8550 三模式取点（2026-09-28）**：`reduce` `steady_decay_target_ratio: 0.80`（T = 0.90×0.80 = 0.72，省电档取点更左）、`default` `0.90`（T = 0.79）、`boost` 直接 `steady_decay_enabled: false`——boost 的 `perf_ceil` 拆前拆后都是 1.0，关闭下探后其行为与天花板拆除前逐位一致，且避免 `up_threshold: 0.55` 导致 T = 0.50 把常态负载也下探掉（削响应）。

### 相对能效模型（EEM）= **第二代帕累托前沿概念算法**：调频封顶 + 线程迁移
（2026-10-22 重构，2026-10-23 正式定义；取代第一代帕累托前沿 CLG-PF，FDP 已移除）

> **一句话**：绝对能效曲线不再参与任何决策。单核功耗与单核算力各自归一成**相对向量**，
> 之后全部比较都在无量纲空间里做：**同算力下取更低功耗**，甜点（1 单位功耗换 1 单位算力）
> 是「加核 vs 升频」的判据，线程迁移一律**先扩后缩**。
>
> **代数口径（2026-10-23 用户定）**：CLG-EEM 是**第二代帕累托前沿概念算法**。
> 第一代 = CLG-PF（整簇满载的绝对能效查表 + `FrontierTable`/`demand_buckets` 桶表），已删除；
> 中间的 FDP（绝对瓦数边际成本，只服务后台 promote）作为过渡实现已整体移除。
> `pf` 前缀的**文件名/符号名**（`pf.chr`、`PF_ENABLED_LOGGED`、`pf_group_of`）属命名沿用，
> 语义已全部指向第二代。
> **机型覆盖**：40 个 `soc.yaml` 中 **39** 个具备 `frontier_policy` 逐档数据（EEM 生效；
> sm8650 已于 2026-10-23 由 `7d59585` 补齐 EEM 能效模型，已从缺表名单移除）；
> 仅 **sm8475** 无该段（mdocs 亦无功耗表、无法生成）→ `energy_model::available()`
> 恒 false → 走原比例路径、`pf.chr` 写 `0`、WebUI 显示 `CLG`（非 bug，已由用户拍板接受）。

- **为什么推翻旧 PF（根因，勿再犯）**：旧 `demand_buckets` 桶表的**两个轴都假设整簇满载**——
  功耗轴 `n×active − (n−1)×净idle`、算力轴 `n × cap × f/f_max`。但调度器搬的是**线程**：
  一个线程跑在 6 核簇上是「1 核忙、5 核空闲」，簇频照样拉满。sm8750 big 顶档据此高估 **5.85×**
  （模型 6×3.819=22.91 W vs 实际 0.095+3.819=3.91 W），且首桶 `lo_units`=979 高于单线程满打满算的
  762 → 单线程需求**落在首桶之下**、`bucket_for_demand` 返回 None → 前沿对单线程**从不生效**。
  两轴同比例高估使边际能效恰好不变，所以这个 bug 长期无症状。
- **数据层**：`soc.yaml` 的 `frontier_policy.per_cluster.<簇>` 只保留 `capacity` / `freq_khz` /
  `power_w`（簇级，溯源用）/ **`single_core_power_w`**（单核动态功耗，运行期唯一消费项）。
  `demand_buckets` / `modes` / `anticipate` / `frontier` / `anchors` **已全部移除**（生成器同步）。
  `single_core_power_w` 由 `scripts/frontier_policy.py` 用 `power_w ÷ 簇核数` 生成——**口径显式分列**
  就是为了根绝「单核/整簇混用」（历史事故源）。缺该字段时 `energy_model` 回退到 `power_w ÷ n`。
- **两套向量，用途严格分开**（`src/chiri/energy_model.rs`）：
  - `cap_rel/pow_rel`：**簇内**归一（首档扣 0、末档拉到 1），**只用于求甜点**。纯形状量，任何正常数缩放都不改结论。
  - `cap_glob/pow_glob`：**跨簇**统一标定（功耗 ÷ 全 SoC 最大单核**绝对**功耗、算力 ÷ 最大单核 capacity），
    **用于跨簇比较**。⚠ **绝不能扣首档基线**：首档功耗就是该簇静态开销，扣掉等于让「开一颗核」免费，
    prime 会因动态增量小而永远胜出（回归 `cross_cluster_keeps_static_term` 锁死这条）。
- **甜点判据**：`Δcap_rel/Δpow_rel` 最后一次 ≥ 1.0 的档。**必须用严格 `dp <= 0` 判零增量，不能用
  `f32::EPSILON` 这类绝对阈值**——相对向量整体缩放后增量会同比例变小，绝对阈值会把「不免费」误判成
  「免费」、甜点随缩放漂移（回归 `sweet_point_is_scale_invariant` 已证）。实测甜点：sm8750 big 1786/3533 MHz、
  prime 1958/4320 MHz；sm8550 little 1018/2016、big 1402/2803、prime 1709/3187。
- **成本口径按忙核数**：`cost(gear,k) = pow[gear] × k`、`supply(gear,k) = cap[gear] × k`，
  `k` = 真正承接工作的核数。这是相对旧 PF 的**根本修正**（不再假设整簇满载）。
  **实现口径（2026-11-07 对齐，`[eem_k_busy]`）**：`k` = 本簇 util > `EEM_BUSY_UTIL`(0.02) 的**核数**，
  再 `clamp(1, 本簇核数)`。2026-10-30 曾用 `k = ceil(Σ clamp(util,0,1))`（核当量），错在把「工作量」
  当成了「并发的核数」：6 颗核各 0.5 时 Σ=3 ⇒ k=3、`demand = max(Σ, busiest×k) = 3`（等价 3 颗满核），
  可真实情形是 6 颗半载、每颗只要 0.5；`supply(gear,k) = cap×k ≥ 3` 于是要求 `cap(f) ≥ 1`，
  即**只有最高档才「够用」** ⇒ 甜点封顶永远解不开（模型算例：sm8550 big 两线程各 50%，
  Σ=1.0 ⇒ k=1 ⇒ 需求 1.0 核算力，实际只需每核 0.5，从 g19 4.424W 降到 g8 1.200W）。
  取忙核数后 `cap(f) ≥ busiest` 就是「整簇共享一个频点时每核都够用」的物理条件；
  均匀轻载不再被误判为重载，也消掉 Σ 整数边界上的功耗台阶（0.999→1.001 时 −2.58W）。
  `Σ` 只留给饱和判据 `cluster_busy_gate`。
- **调频侧（CLG，`eem_target_freq`）**——三分支，仍守 `target = min(ratio_freq, eem)` 只降不升：
  1. **甜点档就够用** → 封顶在甜点（零损失：需求本就能满足，再升频纯烧电）；
  2. **本簇占用达 `ceil(n/2)` 核当量** → 允许越过甜点（多核共享同一档位，升频收益覆盖全簇；
     此时迁移也无处可去）。6 核 big 门槛 3.0（单线程最多 1.0 → 单线程永不单独触发）、
     2 核 prime 门槛 1.0（单线程跑满即触发，符合物理：频率域共享、别无他法）；
  3. **别处更便宜** → 仍封顶甜点，把缺口留给 affinity 侧迁移。
     **必须按同样的 k 颗核比价，且候选要真能供上**（2026-10-30 `[k_symmetric]`+`[supply_gate]`）：
     `best_placement` 新增 `cores` 参数（缺省语义 = 单线程 1 核），`cheaper_elsewhere` 传本簇的 k，
     于是「k 核 vs k 核」才是对称口径。原先它内部恒 `cores:1`，k≥2 时本簇成本被放大 2–4 倍，
     把「别处也供不上」误判成「别处更便宜」，封了甜点又迁不过去（实测 sm8550 big 两核各 0.7：
     `here_cost≈1.54` vs prime 单核 1.0，判 35% 更省 → 需求 0.685 只给到 0.5 档）。
     候选 `supply < demand` 时一律不算更便宜；在线核数 < k 的簇直接不参与比价。
  **逐核下限（2026-10-30 `[per_core_floor]`）**：先取本簇 util 最大的核求单核需求 `busiest`，
  令 `demand = max(Σ需求, busiest × k)`（`energy_model::demand_with_core_floor`）。
  原因：4 核 (0.85,0.1,0.1,0.1) → Σ=1.15、k=2，平均口径每核 0.575 就判够，而 0.85 那颗只拿到 68%，
  且 `supply(gear,k) >= Σ` 仍成立 → **抗饥饿判据也看不出欠供 → 封顶永不释放**。均匀载荷下该函数逐位不变
  （回归 `core_floor_is_noop_for_even_load` / `core_floor_lifts_gear_for_uneven_load`）。
  **抗饥饿**：封顶且需求确实超出该档供给时累计 `eem_press_streak`，连续超
  `EEM_CAP_RELEASE_TICKS`（10 tick = **1.6s**，tick 间隔 160ms；早期文档误写成 10s）
  即**挂起**封顶（`eem_cap_suspended`）并回比例路径；挂起后不再按节拍自动重封，
  只有「甜点档供给重新够用」才解挂（真正的滞回）。早先的实现是清 0 后下一 tick 立刻重封，
  实际占空比 10/11≈91%，等价于长期欠供。
- **迁移侧（`src/chiri/placement.rs` + `affinity::eem_place_round`）**——**不分前后台**：
  所有被采样线程（`util_pct ≥ eem_min_util_pct`，缺省 8%）都参与，`is_key` 除外（关键线程由 boost 独占）。
  * **只越过甜点才迁**：甜点以内频率维度还没用尽，迁移只会打断缓存局部性。
  * **目的地必须接得住**：`dst_load + demand/dst_cap ≤ 1.0` 才迁——只看成本不看目的地负载，
    会把所有线程堆到「模型最便宜」的那颗核上，结果该核过载顶频、反而更费电。
  * **「拉核分摊」的正确层级**：**不在线程放置侧做**。单个线程同时只能占一颗核，加宽它的掩码
    只是让内核在核间弹跳、算力不会变多（曾按「加宽窗口 + k 核重算档位」实现，会把所需频率
    凭空砍半，2026-10-22 审查移除）。分摊由两处实现：① CLG 的 `supply(gear,k)=cap[gear]×k`
    随本簇忙核数增长，同一需求摊到更多核上就落在更低档；② `best_window` 把**不同线程**
    摊到不同核。数学依据：sm8750 big 上 d=0.7 时 k=3(1152MHz) 比 k=1(3533MHz) 省 **68%**。
  * **先扩后缩**（`step_range`）：`0-2 → 0-3 → 1-3`。并集掩码先行，线程全程有核可跑，
    绝不出现「旧核已摘、新核未到」；上行与下行共用同一协议。方向日志口径 = **两端同向移动**才算
    up/down，单端移动（纯扩张/收缩）= hold。
  * **三重防震荡**：甜点阈值 + 相对滞回 `SWITCH_HYSTERESIS`(0.15) + 驻留冷却 `MIN_DWELL`(2s，
    反跳回 ×4)。每轮迁移条数上限 `EEM_MAX_MOVES_PER_ROUND`(4)——同轮负载快照不会因迁移而更新，
    无上限会让大批线程同时判「同一簇最便宜」而齐涌（FDP 的 `max_inserts` 教训）。
  * **cpuset 前置**：纯后台线程的组通常只含小核，掩码写到 big/prime 会被内核**静默裁剪**
    （写返回 0 但掩码没生效）。故跨到更高能级簇时先 `move_group → top-app`，升组失败即本轮放弃。
    **2026-11-07 起规划池先剔除不可达簇（`[eem_allowed_cpus]`）**：`eem_place_round` 每轮读
    `GROUP_TOP_APP` / `GROUP_FOREGROUND` 的 `cpuset.cpus` 取交集、再与在线位图求交，簇内一颗允许核
    都没有就整簇不进候选（变化时 INFO `affinity-eem-allowed`）。根因：`normal_fg_exclude_little` 把前台组
    长期收窄到 big∪prime，而 EEM 规划池仍看全部在线簇 ⇒ 每轮对小核发窗口、每轮被静默摘；
    1107 包被摘 4,295 核次里 **86.1% 落在核 0-2**、65 个 (pid,簇) 对 60s 内被摘 ≥3 次（单对最多 37 次）。
     **2026-11-07 自审补两条**：① 该读取带 1s TTL 缓存（`EEM_ALLOWED_TTL`）——写路径 160ms 一拍，不缓存等于 6.25 次/s 的 seq_file 读；② **写前**把意图掩码与可行域求交（`dst_mask = a.mask ∩ allowed`），只剔除整簇挡不住「簇内部分核被排除」；求交后为空则该步回滚、**不发 syscall**，并留 `act=place result=skip reason=dst_empty` 的 `@A` 帧（静默跳过会让这类浪费彻底隐形）。
  * **写后读回校验**：`set_tid_affinity` 成功后回读掩码，发现越界核被裁剪即记 `clipped=true`
    且不发 INFO 迁移日志——不校验就会把「内核没答应」记成成功迁移。
    **2026-10-26 起按回读掩码记账**（`Engine::note_applied`）：此前「clipped 就不更新记账」会让引擎
    留着意图窗口、与内核实际掩码分叉；现在记的是「实际生效的那个」，`@A` 的 `value` 也追加 `eff=<lo>-<hi>`。
     2026-11-07 起 `clipped` 以**实际写下的掩码**（求交后的 `dst_mask`）为基准——被可行域提前剔掉的核不算裁剪，否则 `clipped` 比例里混着「本来就没打算写」的核，读数无法指向 cpuset。
  * **写失败是一等状态，不是重试信号（2026-10-26）**：掩码写被内核拒（EINVAL）后三条路径各自收敛——
    ① `pin_core` 记 `pin_fail_streak` 并按 `REPIN_DEBOUNCE(8s) × 2^(n-1)`（封顶 **60s**）退避，
       退避期内连 `@A` 帧都不产生；成功即清零；
    ② **进程级窄域备忘** `narrow_pid`（同 pid 同簇 **15s** 内不再尝试，前台 pid / boost 状态一变立刻清表）
       ——实测 sm8550 一次 boost 里同 pid 的 **417 个线程**在同一秒全部撞同一颗核、整批 EINVAL（单秒 431 条），
       逐线程各撞一次没有信息增量。**2026-10-30 起两种来源都记账**：EINVAL（内核用返回值说）与
       **「写返回 0 但回读整簇被摘」**（内核用回读说，`note_stripped`）。后者是 A02-15 治理后暴露的
       主要形态：`place` 写 ok 的 34,937 行里 22,159 行 eff 少了目标核、被摘的核 94% 落在核 0-2，
       不记账就会「每轮往同一簇写一次、每次被摘一次」——日志记 ok、线程原地不动。只对**整簇一颗都没拿到**
       记账，簇内还有核可用不压（285 个目标含小核的 pid 里 93 个确实拿到过小核）；
    ③ `placement::Engine` 新增 `applied` 回滚锚点与 `abort()`：写失败退回锚点 + 计入
       `FAIL_BACKOFF_BASE(4s) × 2^(n-1)`（封顶 30s）的冷却——不回滚的话引擎记「已在新核」、
       内核里线程还在老掩码上，下一轮按假窗口重规划 → 每轮再失败一次（`MIN_DWELL`=2s 一次）。
    取证数字：sm8550 14 批 `place` 写失败 **80%**、ok 里 54% 又被裁剪 → 真正生效仅 **≈9.5%**；
    `pin fg_pin` 失败 **90.5%**；sm8750 同一份代码几乎零失败（平台差异）。
    详见 `.cursor/docs/2026-10-26-亲和写失败取证与窄域修复.md`。
- **A02-15 治理效果对账（2026-10-30，29 批 / 52.8M 行，去重后 sm8550 19 + sm8750 7 + sm8250 3）**：
  `pin fg_pin` EINVAL **63,856 → 60**（10,693 次尝试的 0.56%，**1,064×**；同 (pid,tid) 60s 内 ≥3 次重复失败
  的 tid 4,601 → **0**）；`place` EINVAL **62,531 → 6,353**（9.8×，单 (pid,簇) 峰值 19,760 → 485）；
  合计 **126,555 → 6,449（19.6×）**。但 place ok 的 34,937 行里 **28,285（81.0%）settled=false**、
  **22,490（64.4%）clipped=true**、22,159 行 eff 少了目标核 —— **EINVAL 的下降有一部分只是转成了静默裁剪**，
  故补 `note_stripped`（见上）。被摘核 94% 在核 0-2，但 `t` 行统计小核各承担 11-12% 驻留、
  285 个目标含小核的 pid 里 93 个确实拿到过小核 ⇒ **不是 cpuset 收窄、也不是小核整体离线，是「间歇可用」**。
  簇级震荡为 0（≥3 簇/60s 的 tid 两轮皆 0），@A 峰值 656/s 低于基线 734，秒≥400 占比 13/73,083 vs 104/49,936。
- **日志两级**（用户口径）：INFO `affinity-migrate` 只写**线程 + 方向 + 核区间**；
  devimp `@A act=place` 帧写全量（`dst=<lo>-<hi> value=gain=..,settled=..,reason=..,clipped=..,eff=<回读掩码>`
  `reason` 槽写方向 `up/down/hold`）。CLG 侧 tick 日志键 `clg-eem-tick-log`（带 `eem_khz/sweet_khz/cores`）。
- **开关**：`eem_placement` 缺省 **true**（`apply` 里 `&& energy_model::available()` 自动兜底，
  无模型机型静默回退比例路径）；关闭时 `eem_release_all()` 归还迁移掩码。
  sm8550 / zumapro / sm8750 已显式 `eem_placement: true`。**FDP 已于 2026-10-23 整体移除**
  （见下节台账），`fdp_*` 配置键不再存在——若在旧配置里看到它们，属未同步的历史残留。
- **验证能力**：`YUMI_SKIP_EBPF=1 cargo check` 可在开发机做**全仓类型检查**（`screen_detect.rs` 的
  `__system_property_get` 已有 `#[cfg(not(target_os="android"))]` 桩）。离线回归
  `scripts/tests/energy_model_regression.rs`（29 项）覆盖甜点判据、缩放不变性、静态项口径、
  先扩后缩、方向判定、选核、k 核分摊数学关系。

### FDP：前沿主导的放置内核（**已于 2026-10-23 整体移除**；仅作历史留痕，无回退路径）

> **现状**：代码、配置键、日志键全部删除，**不再是可回退路径**。本节只保留「为什么删」与
> 「它踩过的坑」，供日后重写放置内核时避雷。

- **删除范围（2026-10-23 用户授权，随 CLG-EEM 定义为第二代帕累托前沿一并清理）**：
  - `src/chiri/energy_cost.rs`：删 `[supply]` 段（`cluster_real_freqs`、`cluster_now_util`、
    `freq_for_policy_util`、`cluster_now_freq`）、`[cost]` 段（`net_benefit_w`）、`[decision]` 段
    （`FdpMove`、`FdpChoice`、`fdp_available`、`fdp_destination`）。文件由 571 行降到 301 行，
    现只服务**功耗遥测**（`mod.rs` 的 `cpu_dynamic_power_w*`）与 **EEM 的频率读取**
    （`affinity.rs` 的 `read_cluster_freqs`）。文件头索引改为 `[table][interp][power][probe][tests]`。
  - `src/chiri/affinity.rs`：删三个常量（`FDP_COST_HYSTERESIS_W=0.02`、
    `FDP_MAX_INSERTS_PER_ROUND=2`、`FDP_DST_FREQ_CAP_RATIO=0.85`）、五个结构体字段、`new()` 初值、
    `apply` 热重载、`rebalance` 清零、`fdp_ready` 判决块，以及整段 `if fdp_ready {...}`（111 行）。
    A3 准入条件回退为 `if sustained_busy && !big_pressure`。
  - `src/chiri/config.rs`：删 `fdp_enabled` / `fdp_cost_hysteresis_w` / `fdp_max_inserts_per_round` /
    `fdp_dst_freq_cap_ratio` 四字段、三个缺省函数、Default impl 与 clamp 各四行。
  - `module/config/{sm8550,zumapro}/feature.yaml`：删全部 `fdp_*` 键；`sm8650/feature.yaml` 删相关注释。
    `module/config/i18n/{en,zh}.ftl`：删已无调用点的 `affinity-fdp-promoted`。
  - `scripts/frontier_policy.py`：删死代码 `build_buckets` / `build_modes` / `combo_units`、
    `MODE_LEAD_MULT` / `DEFAULT_LEAD_FRAC` / `DEFAULT_RESERVE` 与 `--lead-frac` / `--reserve` 两个 CLI 参数
    （30144 → 26824 字节）；保留 `enumerate_frontier` / `lower_hull` / `efficiency` / `check_anchors` /
    `monotone_compute`（主流程仍用，下凸包仅作对账留痕）。
- **为什么删（而不是继续留着当回退）**：FDP 与 EEM 是**两套成本模型**（FDP 用绝对瓦数、只服务后台
  promote；EEM 用相对向量、不分前后台），同轮同时决策会互相覆盖，原设计靠
  `let fdp_ready = self.fdp_enabled && !self.eem_placement && energy_cost::fdp_available();`
  让 FDP 让位。38/40 机型已切 EEM 后，FDP 分支**永远不可达**，属于「配置写着 true 但运行期被屏蔽」
  的死路径（`sm8550`/`zumapro` 的 `fdp_enabled: true` 即此），留着只会误导排查。
- **它踩过的两个坑（重写放置内核时勿再犯）**：
  ① 频率不能由「簇总算力」过原点反解——那假设簇内均摊，会把单核的 prime 判成「免费」；
  实到「现状取实测 `scaling_cur_freq` + 最忙核 util，之后按单核落位 + schedutil 映射」才对。
  ② prime 候选资格不能交给成本函数——静态表不含漏电/idle-exit，判不出 P-b 的「单核算力需求
  >2600 Mdmips 才用 prime」门槛，仍须由 `bg_promote_exclude_prime` 把关。
  ③ 同轮几十条线程看同一份快照会齐涌同一「最便宜」簇，必须有每轮配额
  （FDP 的 `max_inserts`）——该教训已被 EEM 的 `EEM_MAX_MOVES_PER_ROUND`(4) 继承。


### core_ctl 核心在线接管（ChiRi 专属）

- `src/chiri/core_ctl.rs` 的 `CoreCtlManager`，**三态状态机**（None/Boost/Scenemode，`set_power_state(boost, scenemode)` 统一入口，内部去重可被 2s 周期安全调用；切换时先退出旧状态恢复快照再进入新状态）。**2026-10-31 起 Scenemode 态停用**：SceneMode 与 reduce 档同口径（不下线核心、不独占大核、CPU0 留在正常迁移集），全仓调用方一律传 `scenemode=false`，第三态只剩不可达代码，待下个版本删除（见 `07-todos.md`）。调度线程收尾 `release()` 按当前状态恢复。**NONE 与 BOOST 稳态都重试 `offlined` 残留核**（每 2s）——只重试 NONE 的话，scenemode 退出恢复失败后用户随即进入 boost（fas/performance 全时段 boost），prime 会整场游戏保持离线（超大核异常离线实测根因之一，2026-09 修复）。

- **Boost**：把各 cluster 的 core_ctl `min_cpus` 抬到全组常在线（防内核 core_ctl 热插拔与 ChiRi 调频打架），退出恢复快照；只动 min_cpus 不动 max_cpus/busy 阈值。

- **Scenemode 离线核（息屏深度省电）｜2026-10-31 起整段停用，仅作机制留痕**：SceneMode 不再下线任何核、不再独占大核（与 reduce 同口径，CPU0 回归正常迁移集，见下方「屏幕状态判定与释放兜底」）；`CoreCtl.scenemode_offline` 已标废弃且 daemon 不再消费，下列下线机器（`scenemode_targets` / `scenemode_keep_cpus` / `max_cpus` 钳制 / `reserved_core` 独占）**保留但无调用方**，待下个版本删除。历史语义：`CoreCtl.scenemode_offline` 门控（8550/8475 true，8998 内核 4.4 默认 false）。进入 scenemode 时先解除 boost（min_cpus 抬着会让内核 core_ctl 重新拉起被下线的核——两者互斥由 `apply_affinity_and_corectl` 保证），下线目标由 `scenemode_targets()` 计算：**little 簇除引导核（CPU0 无法热拔出）外的全部核**（2026-09-28 由「只下线 prime」改来，动机见「息屏省电与屏幕状态」），big / prime 常驻低频。**目标簇定位必须按「首核号 + 簇内核数」的区间判据**（`clamp_scenemode_cluster_via_max_cpus`）：该目标列表已 retain 掉引导核，其 `first()` 是 CPU1 而不是 little 簇首核 CPU0，拿它去比 `first_cpu`（恒 0）会**永不命中**（2026-09-28 审查发现的 P0：改「下线 prime→little」时漏改定位，导致 max_cpus 钳制、引导核护栏、min_cpus 压低与两处记账**全是死代码**，scenemode 只剩逐核 offline 与 core_ctl 每 2s 拉锯）（频率上限由 scenemode CLG 配置统一压制）。压制**两步都做**：① 用 core_ctl `max_cpus` 钳住目标簇的在线核数上界（`scenemode_keep_cpus()`：含引导核的簇写 **1**，不含引导核的簇才写 0——0 是 walt_halt_cpus 整簇停摆语义，对含 CPU0 的簇写 0 会把引导核一起停摆），② 逐核写 online=0 落地并回读验证，失败跳过（warn），已在 offlined 中的核防重复登记。两条记账（`max_cpus_applied` / `offlined`）**可并存**、恢复各按快照回写（恢复顺序：先解除 max_cpus 钳制再拉回被下线的核）。**内核约束与护栏（2026-09-28 独立审查后补）**：① 写 `max_cpus=keep` 前先把该簇 `min_cpus` 压到 keep——内核要求 `max_cpus >= min_cpus`，否则写入被拒（本函数只记「未生效」），core_ctl 仍会按 `min_cpus` 把核拉回、与逐核 offline 每 2s 拉锯；退出恢复顺序因此固定为 **max_cpus（解除钳制）→ min_cpus（写回快照）→ 逐核 online**；`min_cpus` 的压低**独立记账**（`min_cpus_lowered`，`restore_scenemode_min_cpus()` 写后读回、失败保留记账由稳态重试兜），不因 `max_cpus` 写不回去而永久停在 1（元审查发现此缺口后补）；进入 BOOST 时清该记账（boost 自己写全组 min_cpus，退出 boost 由 `restore_min_cpus()` 按快照全量恢复）。② 写 keep=1 后回读 `cpu0/online`：万一某内核把保留档也当停摆档，引导核掉线是系统级事故 → 立即回滚 max_cpus、放弃 core_ctl 压制并打 `corectl-reserved-core-halted`（逐核 offline 兜底永远不碰 CPU0）。③ `max_cpus` 节点被厂商锁写时写回恒失败，若把独占死绑在它上面，亮屏后调度服务会长期钉在大核上、业务侧少一颗 big → 核都回来且超 `MAX_CPUS_RELEASE_GRACE`(5s) 即释放独占，钳制残留继续重试。**独占一颗大核给调度服务**（编号最大的 big——little 已整簇下线，没有可独占的小核；代价是业务侧少 1 颗大核——三步实现：① `affinity::exclude_core_from_cpusets` 把该核从全部业务 cpuset 组（top-app/foreground/background/system-background/restricted）的 cpus 移除，其他进程/新进程（继承组掩码）均不可调度到该核；② 自身全部线程移入 cpuset 根组（根组含全部在线核，sched_setaffinity 才不会被原组掩码二次过滤）；③ 全线程自钉到该核）；设备无 /dev/cpuset 时降级为仅自钉。维持期每 2s 纠偏：重新下线被拉回的核 + `exclude_core_from_cpusets` 重写被框架 CpusetManager 加回保留核的组（快照只记首次原始值，防框架中间值覆盖）。**退出恢复 `restore_online` 失败的核必须保留在 offlined 中由 STATE_NONE 分支每 2s 重试**——此前失败即 clear、状态机回 NONE 再无重试路径，写回被内核拒绝的核永久离线；全部恢复后才释放独占（cpuset 快照还原 + 自身线程移回原组 + 解除自钉），重新下线前先把残留核拉回在线（否则 online=0 被跳过记录、核永远失去恢复登记）。

- **scenemode 饱和退出**：常驻核（little 引导核 ∪ 全部 big；判据取每核 util 最大值）max_util 持续 10s ≥ 70%（`SCENEMODE_SAT_UTIL/SECS`，util 是忙时占比与频率无关，饱和即真饱和）→ 视为后台负载压不死常驻核：一次性退回 reduce 的 CLG 配置 + 立即恢复全部在线核 + 释放独占核，并进入 **300s 冷却**（`SCENEMODE_COOLDOWN`，期间 scenemode 入口被门控不得重进，防反复拉锯）；冷却结束后息屏条件仍满足则自然重进。

- **自钉/解钉按成功清单（2026-09-23）**：`pin_self_dedicated` 记录实际钉住的自身 tid 清单（`self_pinned_tids`，只记成功），`unpin_self` 按清单逐个恢复全核（非 ESRCH 失败留清单下次重试）；勿用 `self_pinned` 总开关短路恢复——部分钉定失败时 `self_pinned=false` 会让 unpin 整体跳过，已钉住的线程永久滞留单核掩码。

- 为什么选核排除离线核而不"按需唤醒"：唤醒大核要拉电压轨/重建 L2，为后台线程点亮大核净亏能；直接写 online 会与内核 core_ctl 热插拔打架（对方再下线，ping-pong）。需要更多在线核时的正确姿势是抬 core_ctl min_cpus（Boost 态）。scenemode 是唯一反向使用 online 写入的场景（目标恰恰是让 prime 睡死，小核+大核常驻保住待命响应）。

- cluster 发现：遍历 `get_cpu_policies()` → related_cpus 首个 CPU 的 `/sys/devices/system/cpu/cpuN/core_ctl`（每 policy 一份，天然去重），惰性枚举一次；无节点打点 `corectl-unavailable` 后保持空表（scenemode 直接 sysfs 离线**不依赖** core_ctl 节点，仅受独立配置门控）。

- 配置段 `CoreCtl`（enabled/scenemode_offline）。`scenemode_offline` 在 2026-10-01 前为**死字段**（`mod.rs` 未接线、下线由 `enabled` 无条件驱动），2026-10-01 曾在 `apply_affinity_and_corectl` 接线为 `enabled && scenemode_offline`；**2026-10-31 起再次成为死字段并正式标废弃**（SceneMode 不下线核心，字段仅为兼容六份旧 feature.yaml 保留，源码加 `#[allow(dead_code)]`）。
- **`apply_affinity_and_corectl` 末位形参的命名坑（2026-10-01 已修，勿回退）**：该形参原名 `scenemode_offline`，但它实际收到的是调用方的 `scene_mode_active`（**激活标志**），与新配置字段 `CoreCtl.scenemode_offline` **同名不同义**——读代码极易按名字当成开关，写出**极性反转**的判断（「scenemode 已激活」被当成「要下线核」或反之）。现已重命名为 `scene_mode_active`，并在文档注释里显式区分两者：**`scenemode_offline` = 配置开关（是否允许下线核），`scene_mode_active` = 运行期状态（scenemode 是否正在生效）**。改这条链路时务必按语义而非按名字接线；回退 = 还原 `set_power_state(false, config.core_ctl.enabled && config.core_ctl.scenemode_offline)` 的接线并恢复原形参名（不建议）。

- **enable 感知（2026-09-26）**：`CoreCtlCluster.enable: Option<bool>`——真机快照（Alpha07-02）policy0=1/3/0、policy3=3/4/1、policy7=0/1/0（min/max/enable），**仅 big enable=1**：little/prime 的 core_ctl 不可用，读到 enable=false → warn 一次（复用 `max_cpus_warned` 去重，i18n `corectl-enable-off`）后走逐核 offline 兜底；enable=None（读不到）保持「缺失即降级」。**不做 enable 周期重读**（厂商可能动态改，快照仅作省写优化；纠偏 reassert 兜底保留）。

- core_ctl online 读取走 `FastReader`（keep-open File + seek(0) 复用句柄，core_ctl `online_reader()` 与 affinity uclamp 快照共用）：依赖 seek(0)，**不支持 llseek 的 sysfs 节点读失败**；`state()` 首读前误报 Missing。

### 屏幕状态判定与释放兜底（2026-10-31）

- **判定值语义反转为「亮屏判定值」`screen_on_value`**（原 `screen_off_value`「息屏判定值」废弃）：`debug.tracing.screen_state` **等于该值即亮屏**，其余一切取值（含 3/4 等 doze 子态）一律息屏；属性缺失/为空无法判息屏，按亮屏兜底并 warn 一条（`read_screen_prop_raw()` 的 `PROP_MISSING_LOGGED` 去重）。缺省 **2**（AOSP `Surface.ON`）；**取值不设范围**（任意 u32，判定就是单值相等比较）。
  - 旧行为与缺陷：`screen_off_value` 缺省 1、只有等于它才算息屏，且在 `parse_disk_meta` 被夹到 {0,1} ⇒ 本机 `screen_state=4`（DOZE_SUSPEND）恒判亮屏（2026-10-31 AirPortal 对照取证的实际缺陷，误判窗口 16:18:08–16:38:34）。
  - 代码面：`common.rs` 的 `SCREEN_ON_VALUE` 原子量 + `set_screen_on_value/screen_on_value`；`MetaYamlFile` 加 `screen_on_value: Option<u32>` 并**保留旧键 `screen_off_value`**（`deny_unknown_fields` 下不能直接删声明；旧键按 0→1、其余→2 迁移）；`chiri::config::Meta.screen_on_value`（缺省 2）+ `Config::load` 同步原子量；`screen_detect::read_screen_prop()` 改为 `v.trim() == on_value.to_string()`。41 份 meta.yaml 全部换成 `screen_on_value: 2`；`customize.sh [screen-detect]` 只在安装期实测属性为 `1` 且模板仍是 `2` 时改写为 1（读到 0/3/4 或空值不动，避免把 doze 值写死成亮屏值）。WebUI 契约/视图/状态/测试同步为 `screen_on_value`（非负整数，缺省 2）。
- **释放接管后钉最高频（防止释放即掉档）** `src/chiri/max_freq_pin.rs`：CLG 看门狗判定负载源失效、release 掉 ak/CLG/fast 接管时，把所有 cpufreq policy 钉到硬件最高频（`scaling_min_freq = scaling_max_freq = cpuinfo_max_freq`，`scaling_available_frequencies` 末项兜底），保证「负载源失效 → 释放」不会让设备掉回系统快照的低档（2026-10-31 实测释放后核心一直跑低档直到内核崩溃）。钉频时保留首份系统 min/max 快照；**四个接管入口在拍快照前先 `unpin()` 还原**（`cpu_load_governor::init_policies` / `reload_config`、`FastLock::init`、`TunedGovernor::init_policies`）——否则新快照拍到钉频值，之后每次 release 都会永久钉在最高频。日志前缀 `[release] max-freq pin/unpin`。
- **息屏静默档（2026-10-31，vWdog 撞线取证后落地）**：`scheduler_ipc` 的周期任务按 `is_screen_on` 分两档——亮屏 telemetry 1s / mode file 5s / 兜底 `EVENT_POLL_MS=1s`；**息屏 telemetry `TELEMETRY_LOG_INTERVAL_SCREEN_OFF=5s` / mode file `MODE_FILE_REWRITE_INTERVAL_SCREEN_OFF=30s` / 兜底 `EVENT_POLL_MS_SCREEN_OFF=2s`**（thermal 2s 不动，热保护不降频）。动机不是省电而是**减少息屏期唤醒与落盘**：每次唤醒都可能 `pm_wakeup_pending()` 打断 freeze，使 `dpm_suspend_start` 全序列重跑，抬高挂起路径耗时（两份 minidump：vWdog 客侧 bark 实际窗口仅 ≈6.18 s，挂起路径 6.225553 s 即撞线）。推送事件（负载/模式/触摸/屏幕）仍即时打断 `recv_timeout`，**亮屏响应不受影响**；落地同时在 screen 事件分支加「判定→落地时延」INFO 打点（`screen_detect::detect_latency_ms()` + i18n `scheduler-screen-latency`，三处推送 prop/backlight/leds 发送前 `mark_detect()`）用于实测确认 <250 ms。注意 `CLG_STALE_MAX=5s` 的断投判定挂在超时分支上，息屏档兜底 2s < 5s ⇒ 断投发现时间不变。
- **息屏保活锁（wake_guard，2026-11-01 落地）** `src/chiri/wake_guard.rs` `[probe]``[sysfs]``[hold]``[release]`：息屏期间向 `/sys/power/wake_lock` 写一把 `chiri_screen_off`（`/sys/power/wake_unlock` 释放），PowerManager 的挂起尝试随即因 `pm_wakeup_pending()` 吃 -EBUSY ⇒ 系统根本不进 s2idle，**从原理上绕开 vWdog ≈6.18 s 撞线窗口**（三份 minidump 同型：pet→bark Δ 6.348–6.390 s、栈恒为 `qcom_wdt_bark_handler ← cpuidle_enter_s2idle ← do_idle`）。这是**应用侧唯一的"挡"**手段——息屏静默档只降概率，10-31 23:40 那份仅 2 次 freeze abort、WLAN 故障面≈0 仍崩。
  - **不写内核超时**：`<name> <timeout>` 的超时单位在不同分支上是秒还是毫秒并无保证，写错只会「静默提前释放」，比不写更难查；安全网改为「启动先盲写一次 release 清上一实例 SIGKILL 遗留 → 屏幕事件 / DOWN 停摆 / 配置热重载三处对齐目标态 → 设备重启即彻底清除」。
  - **开关与缺省**：`meta.yaml wake_guard_enabled`（`Meta` + `ExternalMetaOverrides` + `MetaYamlFile` 三处 + `apply_meta_overrides`）；**缺键按机型**（`common::default_wake_guard_enabled()` = `matched_soc_config_name() == Some("sm8750")`）——只靠模板不行，`sync_meta_snapshot` 对合法文件原样不动、不会给老安装补写新键。模板 `config/sm8750/meta.yaml` 写 `true`，根 `config/meta.yaml` 写 `false`，其余 39 个 SoC 模板不写（缺省即 false，用户手改/WebUI 打开后该键合法、不会被自愈删掉）。
  - **DOWN 语义**：停摆/退出停摆都对齐（`enabled && !halted && !is_screen_on`）——DOWN 是"完全不干预"，不能替系统扛着不让睡。
  - **失败面**：节点缺失（内核无 `CONFIG_PM_WAKELOCKS`）⇒ 探测一次后静默停用 + 一条 info `scheduler-wake-guard-unavailable`；写入失败（多为 SELinux）只 warn 一次 `scheduler-wake-guard-failed`；释放遇 EINVAL（该名未被持有）视为正常路径不告警。四个 i18n key：`scheduler-wake-guard-{hold,release,unavailable,failed}`（zh/en 同步）。
  - **代价**：息屏不再进 s2idle，待机功耗上升 ⇒ 非撞线机型默认关；WebUI 开关在 **SceneMode 下方**（`WRITABLE_FIELDS` + `validateFieldValue` 布尔 case + `ConfigView` 的 `value('wake_guard_enabled', app.configRel.startsWith('sm8750/'))` 缺键兜底，与 daemon 同口径）。
- **SceneMode 线程摆放与 reduce 对齐**：`apply_affinity_and_corectl` 删除 scenemode 专用分支（原先 `affinity.release()` + `set_power_state(false, enabled && scenemode_offline)`），scenemode 期间只抑制 boost（`!scene_mode_active`），线程摆放/CoreCtl 走与 reduce 完全相同的普通分支 ⇒ 不下线小核、不独占大核、**CPU0 留在正常 cpuset 与迁移集**；频率压制只由 CLG 的 scenemode 档（`perf_ceil`/uclamp）承担。饱和退出判据因此覆盖全部在线核（sm8750 little 是空区间，即 8 核全量）。`core_ctl.rs` 的下线机器保留但不可达，见本节上一条与 `07-todos.md`。

### 遥测数据源（Telemetry，ChiRi 专属）

- `src/monitor/telemetry.rs` 的 `telemetry_loop` 线程（1s 轮询，仅 `is_chiri_soc()` 时由 monitor/mod.rs 启动）读 PSI（`/proc/pressure/{cpu,io,memory}` 的 some avg10）、GPU busy%（`/sys/class/kgsl/kgsl-3d0/gpu_busy_percentage` → MTK `/sys/kernel/ged/hal/gpu_loading`，缺失为 None）、电池电流/电压。

- **GPU 快照默认关（`GPU_SNAPSHOT_ENABLED=false`，2026-09-22 8550 实测）**：每秒读 Adreno gpuclk / devfreq cur*freq 会把 GPU 从低功耗态唤醒——同场景 playback 1.76→2.59W（**+47%**），而 CPU cpufreq 读取廉价。故 main* snap 的 GPU 4 列恒 `-`（`devfreq_snapshot` 带 allow(dead_code) 保留、`gpu_snapshot_due` 10s 节流留作恢复路径）；曾修三 bug：devfreq/Adreno 单位是 Hz（直写出现 110GHz 荒谬值，>10MHz 按 Hz 处理换算 kHz）、kgsl-3d0 在 devfreq 与 kgsl 两路径同时存在（按设备名去重、devfreq 优先）、governor 只读标准 devfreq（Adreno 私有目录同名节点是纯数字频率值，判无效写 `-`）。telemetry 的 `gpu_busy_percentage` 每秒读**仍在**（采集成本**已评估**：属 logd 侧每秒读，量级远小于 devimp 的 20–28 kB/s；A/B 已按 2026-09-28 R3 口径作废）。

- **msm_performance 参数读数退避（2026-09-26）**：msmp min/max 节点在 PHB110 不可读（即「无锁频盖写通道」），连续 8 次读空进退避、64 tick（≈128s）重试，退避期记 `-`、恢复即清零——勿把恒 `-` 误判为「msm_performance 未启用」。

- 电池读数来源（2026-09-18 重构，用户口径）：**默认走 Android 标准节点**（`/sys/class/power_supply/battery/{current_now,voltage_now}`，ABI = µV/µA）；meta `oplus_chg`（默认 false）打开后**优先读 OPlus 私有节点** `/sys/class/oplus_chg/battery/bcc_parms`（逗号分隔，**0 基下标**：下标 6 = 电芯0电压、8 = 电流、11 = 电芯1电压，即第 7/9/12 个字段；字段按 mV/mA 解读、**原样存不做归一**，两路单位差异全交给校准除数），**节点存在且读到有效值时才只认它**（2026-09-18 用户口径两段：① 同机型的标准通用节点不可信，OPlus 上约 10s 才刷新、单位也不保证——所以私有节点有效时不做回退；② 「存在」本身不等于「有效」，字段缺失/解析失败/全零都算无效，**无效时回退标准节点**，此刻它是唯一还能给数的来源，回退好过整段读数变空，无效原因由 `telemetry-bcc-unusable` warn 打点）：只有节点本身不存在（非 OPlus 机型）或读到无效值时，才走标准节点。**旧的量级启发式（mV/V、mA/A 自动识别）与物理范围门（2–6V / ±30A）已删除**——单位不匹配交给「单位校准」，代码不再猜。OPlus 内核的标准 power_supply 节点约每 10s 才刷新，1s 精度采样必须绕开（私有节点存在的理由）。
- 双电芯与单位校准（同一批 meta 字段）：`oplus_dual_cell`（默认 false，私有节点路径）= **两节并联（2P）口径**：电压取两节**平均**（下标 6 与 11）、电流 **×2**（下标 8 是单节支路电流，整包 = 两节之和；2026-09-18 用户补充）；下标 11 非正视为单电芯布局，电压退回下标 6 且电流不翻倍——**不取电压和**（那是 2S 串压口径，标准节点只报 ~4V 的机器上功率会翻倍）；判据仍是私有节点算出的 P 与「标准节点 V × I」同量级（±20%）；`voltage_double` / `current_double`（默认 false，**仅标准节点路径**）分别把电压 / 电流 ×2（双电芯机型上标准节点常只报单节/单芯值）——**与 `oplus_chg` 互斥**：`chiri::config::Config::load` 推给遥测层时强制 `!oplus_chg && x`，WebUI 打开私有节点时在同一笔写入里清掉这两项并置灰（`state.setBatteryFields` 内联合并，避免「私有开 + 倍压还开着」的中间态被热重载读到）。`voltage_divisor` / `current_divisor`（**各默认 1000000**，须 > 0）：**全链没有内置换算**（2026-09-18 用户要求「去除所有内置校准」），`节点原始值 ÷ 校准值` 直接就是输出——电压得 **V**、电流得**安培**（`batt_current_ma()` 的名字与 status.csv 的 `batt_current_ma` 列名都是历史遗留，值就是安培；该列 3 位小数），`batt_power_w` = 电流值 × 电压 = W。校准值 = 「原始单位 → 输出单位」的除数：**缺省 1000000 正是标准 Android ABI 口径（节点报 µV/µA）；OPlus 私有节点 bcc_parms 报 mV/mA → 实际会算出 1000，由安装脚本装机时按节点电压位数自动写入**（读取层不做任何归一——原先私有节点的 ×1000 与标准节点的 ÷1000 两步都已删除，两张基准靠这两个值区分）——`Telemetry::batt_voltage_v` / `batt_current_ma` 两个访问器执行，`batt_power_w` 仍是 |mA| × V（W = V×A 保持自洽）。**分开的理由**：节点的电压与电流未必同时错单位，共用一个值会让功率按平方变化、也说不清是谁的锅。旧键 `unit_divisor`（曾把两者合一）仍接收，等价于只设电压校准（`MetaYamlFile` 保留该字段 + `parse_disk_meta` 取 `.or(...)`，避免老文件被 `deny_unknown_fields` 判非法整份重置）。六个字段都是「出现即校验、缺省沿用内嵌默认」，经 `telemetry::set_battery_options` 落到进程级原子量（1s 遥测线程与各消费点读它，不每轮解析 YAML）。

- **安装期自动校准（2026-09-20，`customize.sh` 的 `[battery-detect]`）**：包内两个 divisor 默认 **1000000**（标准 Android ABI 的 µV/µA 口径）；安装器按机器把两个值改写成实际口径，否则电压/电流差三个数量级。安装器在「不保留配置」分支里只改 `$MODPATH`（= modules_update 暂存）下**当前机型**那一份 meta.yaml——完整安装由安装器落地、热更新由 `cp -r` 覆盖到 live 目录，**两条路同源**，之后才按分支决定「报安装完成退出」还是「走热更新的复制 + 删暂存 + abort」。**两条路走同一个入口 `apply_divisor_from_raw`**：按**节点电压原始值的位数**推算除数并写入两个 divisor（原始值 n 位 → 除数 = 1 后跟 n-1 个 0，4382→1000、4382000→1000000；电压与电流同值——同一节点两路单位一致），只是原始值来源不同——读到 `bcc_parms` 有内容 → `oplus_chg` 置 true 且取**下标 6（电芯0电压）**；读不到（或读到空）→ 取 `/sys/class/power_supply/battery/voltage_now`。**不做任何硬编码**：私有节点通常报 mV/mA 会算出 1000，万一某机型报 µV/µA 也能自动算成 1000000；缺省 1000000 已是 ABI 标准，这条启发式只在节点单位不是 ABI 标准时才改变它。**首位不是 3/4、读数非数字、字段不足（<7 项）或节点不可用就一律不写**，宁可留默认值让用户在 WebUI 电池读数页改（量级填错会让功率整条曲线失真）。这与上面「daemon 不做量级启发式」不冲突：**daemon 运行期仍然不猜，只有安装器在装机那一刻按节点量级写一次**。另修正两处：① 双电芯判据原来直接 `cut -d',' -f 12` 判非空——**字段不足 12 个时 cut 会把整行原样输出**（无分隔符的行默认透传），单电芯机型被误判为双电芯；现先数逗号确认 ≥12 个字段、且第 12 个字段为正数（与 `read_oplus_bcc` 同口径）；② 热更新末尾「恢复备份」只在**保留配置**那条路执行：选了覆盖却把旧 `config/meta.yaml` / `rules.yaml` 盖回去，会把刚写进去的校准倍数顶掉（回退机型的生效配置就是根上那份 `config/meta.yaml`；ChiRi 机型的生效配置是 `config/<soc>/meta.yaml`，本就不在这条备份链里，行为本就不一致）。

- **启动期一次性单位自检（2026-10-20，`src/monitor/battery_unit.rs`）**：main 在 meta.yaml 自愈（`sync_meta_snapshot`）与首次 `Config::load` 之后异步起 `battery_unit` 线程；只在 `battery/status == discharging` 时按 1s 采样 `batt_power_w()`：连续 15 次 **< 0.1W**（0 视为占位读数不计）→ 两 divisor 修为 **1000**（mV/mA 口径）、连续 15 次 **> 100W** → 修为 **1000000**（µV/µA 口径），命中打 `telemetry-unit-fix-low/high` WARN 后退出；连续 10 次落在 0.1~100W 正常量级也判定除数正确并退出（避免深睡空闲功率 < 0.1W 时误判）；充电/满电/未知态由 power_supply uevent（`screen_detect` 的 netlink 线程 `notify_power_supply`，30s 兜底轮询）唤醒等待，绝不按充电态校准。修正先落 `set_battery_divisors` 原子量，非 nofix 时把 `voltage_divisor`/`current_divisor` 两行一次写回 meta.yaml（触发 Chiri config_watcher 热重载，幂等）。这不是运行期持续启发式：仅在启动后放电态判一次，之后仍按配置值工作。

- 结果写入进程级共享原子量 `telemetry()`（f32 bit pattern 存 `AtomicU32`，与热保护/触摸状态同口径），不占事件通道容量。

- eBPF 扩展探针（`yumi-ebpf/src/main.rs` 的 `handle_sched_wakeup`/`handle_sched_migrate_task`/`handle_cpufreq_transition`，PerCpuArray 计数）由 `cpu_monitor.rs` 仅在 ChiRi 上可选挂载（内核缺 tracepoint 时 warn 一次跳过，不影响主探针），每 2s 读累计值取增量发 `DaemonEvent::BpfStats`（非 ChiRi 机型不发送）。

- **负载源兜底：eBPF 不可用即切 /proc/stat（2026-10-31，`[load_source]`）**：主探针依赖
  `BPF_MAP_TYPE_RINGBUF`，需要内核 **≥ 5.8**；更老的机型（实测 sm8250 / 4.19.157）
  `Ebpf::load` 直接失败，而旧实现只在 `spawn_guarded` 里打一条 `monitor-cpu-crashed` 就结束线程
  —— daemon 活着但**永不发 SystemLoadUpdate**，CLG/tuned 看门狗反复 release，该机型等于没有调度。
  现 `start_cpu_loop` 返回 Err 时先 `warn!(monitor-cpu-ebpf-unavailable)` 再起
  `start_proc_stat_fallback`：逐核读 `/proc/stat` 的 user+nice+system+irq+softirq+steal 差分
  （idle+iowait 记闲，guest 已含在 user 不重计），**节拍与 eBPF 路径一致**（特调 40 ms / 常规
  `sample_ms_normal`），每拍发同一 `SystemLoadUpdate`；前台线程 util 用
  `/proc/<pid>/task/<tid>/stat` 的 utime+stime 差分（`USER_HZ=100`）按 500 ms 节流。
  **两条硬约束**：① `total_delta == 0` 时必须沿用上一拍，不能把重复采样抖成 0（会让 CLG 降频）；
  ② `/proc/stat` 连续失败 > 50 拍（≈8 s）返回 Err 交回看门狗 release —— 宁可不接管，也不发一串
  全 0 把频率压到底。不做 BpfStats 伪造（procfs 无等价来源，留空优于填 0）。

- chiri scheduler_ipc 以 `TELEMETRY_LOG_INTERVAL=1s`（**息屏档 `TELEMETRY_LOG_INTERVAL_SCREEN_OFF=5s`**）消费：写 `logs/status.csv`（logger.rs `status_log_snapshot`，1s 一行，功耗精度 1s）+ 20s 一条 debug 摘要 `telemetry-summary`。BpfStats 不刷新 CLG 看门狗心跳（探针失效不影响负载源判定）。

- BCC 失效可见性（2026-09-11）：`bcc_parms` 下标 6/8（电压/电流）缺失或非整数时此前 `?` 静默回退标准节点，「BCC 从未生效、功耗列一直来自 10s 缓存节点」完全不可见（8550 实测 batt_current_ma 99% 在 ±5、74% 为 0）。现 warn 一次 `telemetry-bcc-unusable`（去重）后回退，便于从 daemon.log 确认功耗列口径。

- **daemon.log 追加失败可见性（2026-10-05）**：`logger.rs` 的 `append_open` `.ok()` 与写失败分支原先全程静默；现用 `APPEND_FAIL_STREAK` + `report_append_failure()` 累计失败，首次与每 100 次各打一条 warn（新 i18n key `logger-append-failed`），成功写入即归零。`APPEND_REPORTING` 防告警自身重入递归，报告必须在锁外发。该机制**只解决可见性，根因未定**。

- **未提交 WIP ①（用户工作区，勿擅改）**：Sched 内核参数微调（2026-09-20，借鉴 LittleYouran CTS 的 Scheduler 段）：feature.yaml 新增 `Sched` 段（enabled + params map），`scheduler.rs::apply_sched_params` 按 `SCHED_ALLOWED_PARAMS` 白名单写 `/proc/sys/kernel/<key>`（越界键 warn 跳过、空值跳过，随 apply_system_tweaks 热重载生效）。8550/8475/8998 默认开启 `sched_migration_cost_ns: 200000` / `sched_nr_migrate: 27`；根兜底 `feature.yaml` 无 `Sched` 段、默认关闭，与三 SoC 不一致（骁龙 855 八核经验值：迁移更及时、单轮迁移量收敛）。i18n：`sched-tuning-applied` / `sched-tuning-key-rejected`。DOWN 停摆期间随其余一次性调整一并不下发（进入时按快照还原已写的节点），退出停摆补发。

- **未提交 WIP ②（用户工作区，勿擅改）·子进程名一律预处理为主包名（2026-09-20，借鉴 CTS 的 AppModeConfig::resolve，用户口径）**：`com.xx:push` 本质上是 `com.xx`（子进程与所属包在调度语义上就是同一个应用；厂商框架把 cmdline 首段写成 `pkg:proc` 同理），所以**归一到主包名再放进整个调度计算，下游走原本的算法与流程**，不做进程级粒度区分。归一在两侧各做一次、口径一致：① 前台名在**唯一入口** `app_detect::set_current_package` 归一（此后 `get_current_package()`、ModeChange/PackageSwitch 事件、main\_ 分组、通知、亲和拿到的都是主包名）；② 规则键在 `deserialize_app_modes` 归一（冲突时保留后者并打 `rule-key-conflict`，不静默丢规则）。因此 `determine_mode` 里就是原本的 `app_modes.get(pkg)` 精确查表，**没有回退链**——回退链会让「规则键粒度」与「运行期粒度」两套语义并存。i18n：`app-detect-pkg-normalized`（debug）/ `rule-key-normalized` / `rule-key-conflict`。

- **未提交 WIP ③（用户工作区，勿擅改）**：`module/system.prop` 的 `persist.sys.horae.enable=1→0`，提交前必须确认。

### 2026-09-28 批量改动回退表（生产测试用）

**三条缺一即视为「未定义回退」**：改动 / **可观测的**回退触发条件 / **字段级可逆**的回退动作。判据一律落到可观测项（掉帧 / 滑动手感 / 首帧与启动时长 / 绑定变化率 / 稳态频率 / 功耗分位）；**本项目禁止 A/B 对照**，只能用长时观察，故触发条件必须是「同场景长时观察可见」的量，不能是差值判据。留档：本表 + 本文件各小节的改动理由与口径（2026-10-20 起台账 07 只记「还没做/等拍板」的条目，已落地改动的回退说明一律留在本文件）。

- **天花板全拆（2026-09-28）**：4 份 feature.yaml + tuned_profiles.yaml 的 `perf_ceil` / `headroom` / `per_cluster` 天花板整段删除。**触发**：视频/游戏同场景稳态功耗明显上抬且 T11 未补回，或热档触发频率变高。**回退**：把对应文件的 `perf_ceil` 改回旧值——8550 reduce 0.60 / 兜底 reduce 0.70、default 0.80；8475 reduce 0.70、default 0.80；8998 reduce 0.60、default 0.80；akmode 0.95；playback `per_cluster` little 0.55 · big 0.75 · prime 0.50 + `headroom` 0.85。
- **T11 稳态下探（2026-09-28）**：CLG 与特调各一组 `steady_decay_*`（缺省 `enabled=true`）。**触发**：省电档/均衡档出现周期性卡顿或频率锯齿，或稳态频率反而比改动前更高。**回退**：`steady_decay_enabled: false`（单档即可，CLG 与特调各一处）；或把 `steady_decay_max` 调小。
- **三模式取点（8550，2026-09-28）**：`reduce.steady_decay_target_ratio: 0.80`。**触发**：省电档明显不跟手。**回退**：删掉该一行 `reduce.steady_decay_target_ratio: 0.80`（回缺省 0.90）。
- **CLG-PF 查表（第一代，2026-09-28；**已失效 2026-10-23**）**：`clg-pf-fallback` 告警与
  `FrontierTable` / `demand_buckets` 桶表**在代码中已零命中**，本条回退路径不复存在。
  等价手段改为第二代：`frontier_policy.enabled: false`（`soc.yaml` 生成块，或重跑
  `scripts/frontier_policy.py --disable`；块内禁手改）让 EEM 整体不生效 → 走原比例路径；
  只想调松不关掉：调 `eem_hysteresis`（相对滞回）或 `eem_min_util_pct`（参与迁移的最低占用）。
- **A1 后台降权 25（2026-09-28）**：`Affinity.background_uclamp_max_pct` 由 50 降到 25。**触发**：后台同步 / 消息推送时延可感知变差。**回退**：`background_uclamp_max_pct: 35`。
- **A3 后台不进 prime（2026-09-28）**：`bg_promote_exclude_prime: true`。**触发**：后台批处理（下载/软解）明显变慢。**回退**：`bg_promote_exclude_prime: false`。
- **big 饱和保护全模式生效（2026-09-28）**：`big_pressure_any_mode: true`。**触发**：default 下后台大量待 promote 不升核、任务堆积。**回退**：`big_pressure_any_mode: false`。
- **A6 位宽感知（2026-09-28）**：`bitwidth_aware` + `aarch32_clusters`。**触发**：32 位应用关键线程被误判为不可上核、反而变卡。**回退**：缺省已不限制落点（`aarch32_clusters: []`）；彻底不判位宽则 `bitwidth_aware: false`；要恢复限制则填白名单（如 `["little"]`，仅确认系统无转译层的机型才填）。
- **A10 写去重（2026-09-28）**：`write_dedup`。**触发**：掩码漂移未被纠正——`@A` 帧里同一线程 home 与内核实测不一致。**回退**：`write_dedup: false`。
- **F1/F2/F6/F3（2026-09-28 小范围定点修改）**：**触发**：F1 = 退出后 `scaling_governor` 仍为 performance；F6 = 日志 `ok` 但 `min_cpus` 未生效。**回退**：按 commit 反向回退单个文件即可（`git revert` 对应改动，**勿 `git checkout`**）。
- **FDP 放置内核（2026-09-28；**已于 2026-10-23 整体移除**）**：`fdp_enabled` 等四个配置键、
  `action=fdp` 日志与对应代码全部删除，**无可回退**。后台/批处理变慢的排查改看 EEM：
  `eem_placement` 是否生效（`pf.chr` = 1 且 `energy_model::available()`）、`eem_min_util_pct`
  是否过高（缺省 8%，抬高会漏掉轻负载线程）、`EEM_MAX_MOVES_PER_ROUND`(4) 是否成为瓶颈。
  日志改看 `affinity-migrate`（INFO）与 `@A act=place` 帧（devimp）。
