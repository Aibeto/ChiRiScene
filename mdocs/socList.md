# 已适配 soc 和适配程度列表

表格列说明：

- **SoC**：SoC 型号，如 `msm8917`、`sm8650` 等
- **常见名称**：SoC 常见名称，如 `Snapdragon 425`、`Snapdragon 8 Gen 3` 等
- **适配情况**：
  - **适配** = 已经进入长期支持阶段
  - **测试** = 正在物理机验证
  - **就绪** = 可以运行，目前暂未收到物理机验证日志
  - **计划** = 计划在后续版本中支持
- **累计推理量**：累计参与推理的日志行数（总量）
- **帕累托前沿**：是否已适配帕累托前沿概念算法
- **不启用**：是否已禁用该 soc
- **测试设备**：测试设备型号，如 `PHB110`、`Pixel 6` 等

## 高通 骁龙（Qualcomm Snapdragon）

### 4xx

| SoC     | 常见名称       | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备 |
| ------- | -------------- | -------- | ---------- | ---------- | ------ | -------- |
| msm8917 | Snapdragon 425 | 就绪     | -          | - [x]      | - [ ]  | -        |
| msm8940 | Snapdragon 435 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm439  | Snapdragon 439 | 就绪     | -          | - [x]      | - [ ]  | -        |

### 6xx

| SoC      | 常见名称       | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备 |
| -------- | -------------- | -------- | ---------- | ---------- | ------ | -------- |
| msm8953  | Snapdragon 625 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm630   | Snapdragon 630 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm632   | Snapdragon 632 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm636   | Snapdragon 636 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm660   | Snapdragon 660 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm6115   | Snapdragon 662 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm6125   | Snapdragon 665 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm670   | Snapdragon 670 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm6150   | Snapdragon 675 | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm6150ac | Snapdragon 678 | 就绪     | -          | - [x]      | - [ ]  | -        |

### 7xx

| SoC      | 常见名称        | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备 |
| -------- | --------------- | -------- | ---------- | ---------- | ------ | -------- |
| sdm710   | Snapdragon 710  | 就绪     | -          | - [x]      | - [ ]  | -        |
| sdm712   | Snapdragon 712  | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm7125   | Snapdragon 720G | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm7150   | Snapdragon 730  | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm7150ab | Snapdragon 730G | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm7150ac | Snapdragon 732G | 就绪     | -          | - [x]      | - [ ]  | -        |
| sm7250ab | Snapdragon 765G | 就绪     | -          | - [x]      | - [ ]  | -        |

### 8xx

| SoC      | 常见名称                 | 适配情况 | 累计推理量  | 帕累托前沿 | 不启用 | 测试设备                              |
| -------- | ------------------------ | -------- | ----------- | ---------- | ------ | ------------------------------------- |
| msm8996  | Snapdragon 820/821       | 就绪     | -           | - [x]      | - [ ]  | -                                     |
| msm8998  | Snapdragon 835           | 就绪     | -           | - [x]      | - [ ]  | -                                     |
| sdm845   | Snapdragon 845           | 就绪     | -           | - [x]      | - [ ]  | -                                     |
| sm8150   | Snapdragon 855           | 就绪     | -           | - [x]      | - [ ]  | -                                     |
| sm8150ac | Snapdragon 855+          | 就绪     | -           | - [x]      | - [ ]  | -                                     |
| sm8250   | Snapdragon 865           | 就绪     | 116,128     | - [x]      | - [ ]  | -                                     |
| sm8350   | Snapdragon 888           | 就绪     | -           | - [x]      | - [ ]  | -                                     |
| sm8475   | Snapdragon 8+ Gen 1      | 测试     | -           | - [ ]      | - [ ]  | -                                     |
| sm8550   | Snapdragon 8 Gen 2       | 适配     | 568,113,527 | - [x]      | - [ ]  | PHB110 / PGEM10 / 2210132C / MEIZU 20 |
| sm8650   | Snapdragon 8 Gen 3       | 测试     | 47,820,937  | - [x]      | - [ ]  | PJX110                                |
| sm8750   | Snapdragon 8 Elite       | 测试     | 16,665,188  | - [x]      | - [ ]  | 2410DPN6CC                            |
| sm8850   | Snapdragon 8 Elite Gen 5 | 测试     | -           | - [x]      | - [ ]  | popsicle                              |

### sm8550 2026-12-10 四包复核（PHB110 / 50302）

输入为 `devimpbin/logd_1127-031151.tar`、`logd_1129-001701.tar`、`logd_1202-203758.tar`、
`logd_1210-164835.tar`；四包同为 Android 16 / kernel 5.15.197 / `ChiRiScene #5 (50302)`。
按 `soc_batches.tsv` 的 main+aff 全文件行数口径，四包共 **55 个字节去重批次**，
累计新增 **163,775,715 行**（main 14,197,729 + aff 149,577,986）。此前表格只加了 main
行数，漏记 aff 及少量 main 行；现已对齐账本。放电样本等效能量 **445.5 Wh**。
探针输出保留在 `devimpbin/_analysis/<tag>/`，
`hotspots.txt` 按 package/mode/cluster 汇总 tick 决策，`activity.txt` 按 Activity 汇总。

这不是跨机型绝对值对照；四包同设备同版本，可用于场景排序。

| 场景               | 四包实测                                                  | 主要位置                                      | 结论                                                                |
| ------------------ | --------------------------------------------------------- | --------------------------------------------- | ------------------------------------------------------------------- |
| 王者 `fas`         | 6.28–6.55 W，GPU 49–56%，占包能量 6–21%                   | FAS `initial_target_gear` / `evaluate_gear`   | 43 次接管记录全部以 185fps 起步；60↔120 配对 182 次，属无帧证据跳档 |
| QQ `boost/default` | boost 3.19–3.69 W，default 2.76–3.72 W，合计占能量 20–33% | `determine_mode` / CLG boost `on_load_update` | 1210 包 boost 段 31.7 Wh；`big util<0.2` 有 72,648 tick，属空转地板 |
| B 站 `playback`    | 3.01–3.18 W，GPU 10–12%，占能量 18–25%                    | tuned `playback` / CLG                        | CPU 动态仅 0.85 W，显示与外围占多数；压频收益有限，不作为首要目标   |
| 通话 `incallui`    | 亮屏 3.3–4.0 W；1210 息屏仅 0.69 W                        | `SceneMode` / `.OplusInCallActivity`          | 整机高功率主要在亮屏/外围；息屏调度可动约 0.2–0.3 W                 |
| 网易云 `default`   | 2.74–3.31 W，GPU 19–32%                                   | CLG default                                   | 与 B 站同量级，稳态播放不是调度异常                                 |
| 蓝牙 `default`     | 1.76–4.72 W，1129 有 57.6% 样本息屏                       | `SceneMode`                                   | 长息屏窗口被 3000s 门槛挡住；属门槛问题而非频率选择                 |

**卡顿/高功耗定位**

1. **FAS 接管起点**：四包 43 次 `设置游戏` 记录（含国际服；含配置重载重放）全部 `目标=185fps`，候选档
   `[60,120,144,165,185]`。实际帧窗口反复落 60/120；185→165→144→120→60 的连降发生在接管后
   数秒到数十秒，期间 `降档加速` 把 P 临时抬到 0.9。对应函数
   `FasController::reset_frame_feedback`、`policy_mgmt::load_policies/set_game_profile`。
2. **60↔120 回摆**：`档位切换 60 -> 120` / `120 -> 60` 的配对计数为 1127 `1/2`、
   1129 `75/75`、1202 `36/35`、1210 `70/68`。四包 `gear_switch` 429 次、`native_detect`
   175 次、`downgrade_boost` 622 次、`frame_silent` 659 次。根因是
   `gear_state.rs::evaluate_gear` 的两条低 perf 升档只要求 `avg_fps >= 当前档-5/-2`，
   可在实际 60fps 时直接升到 120。
3. **boost 空转**：QQ 1210 的 `big` tick 在 util<0.1 有 44,172 个、0.1–0.2 有 28,476 个；
   旧 `perf_floor=0.40 / headroom=1.25 / down_rate=5` 使轻载仍写高档且 5 tick 才确认下降。
   对应 `cpu_load_governor.rs::on_load_update` 的 floor/headroom/rate 与
   `config.rs::CpuLoadGovernorConfig`。
4. **Activity boost 长驻**：1210 `com.tencent.mobileqq/.activity.SplashActivity` 为
   261,931 tick / 29.85 Wh；`SplashActivity` 规则覆盖整段 QQ 会话。对应
   `app_detect.rs::determine_mode` 与 `rules.yaml` 的 activity boost 键。
5. **息屏门槛**：1210 的 328 个亮→灭窗口中，中位 70s、p75 206s；旧 3000s 仅覆盖 2.1%。
   对应 `chiri/mod.rs` 的 `scene_mode_delay_secs` 计时与 `scenemode.yaml` 取点。
6. **放置/迁移不是本批头号因子**：`overload_hold` 主要集中在 QQ（2,942）与 sgame（1,002），
   但没有与掉帧时间对齐的逐帧证据，本轮不据此改 EEM/三道时间闸。

**已落地**：FAS 起始档改为最小 ≥60Hz 候选（`initial_target_gear`）；低 perf 升档只允许跨
一个中间档（`modest_gap<=30`）；SM8550 boost 改为 `.65/.30` 门槛、floor `.25`、headroom
`1.10`、down_rate `2`；`activity_boost_ttl_secs=30`；`scene_mode_delay_secs=120`；
补 `.OplusInCallActivity` 参数。全部路径无天花板（R2 不变），FAS 仍可到硬件最高频。

**boost 离线重放**：对 1210 包 QQ 的 844,786 个 boost tick 采用生产
`CpuLoadGovernor::on_load_update` 同源决策、理想比例 sink（不含帧反馈/PF/thermal/写频回读），
旧配置 → 新配置：p50 `1593.6→1228.8MHz`、p95 `2803.2→2476.8MHz`、p99
`3187.2→2956.8MHz`；little/big/prime 平均 `1284/2013/1998→1151/1652/1500MHz`，
`down` 86,312→157,053、`down_wait` 323,935→142,691。该结果是**频率工作点下移的模型证据**，
不能折算为整机节电 Wh；上机仍需 `batt_power_w` 与帧长尾同轴观察。

### sm8550 第二批 Activity 拟合（2026-12-10）

全 Activity 证据：`devimpbin/_analysis/1210-164835/full_activity.txt`、
`scene_fit.txt`。B 站按 big 簇 `playback_fps` 事件率分层：视频页 `10.4%~12.2%`，
交互页 `1.4%~8.1%`，因此不再把所有 B 站页面锁进 playback。

| 场景                                                  | 证据                                                                                                        | 调整                                                                                  |
| ----------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| B 站浏览/空间/Web                                     | `MainActivityV2` 8.1%、`UserPortrait` 6.3%、`General` 3.8%、`Compose` 4.8%、`MWeb` 1.4%；视频页 10.4%~12.2% | whitelist 增加 `activity-first`；新增 6 个交互页 default + `.45/.95`；59,588 big tick |
| 网易云播放器                                          | 1210 `PlayerActivity` 129,227 tick，big util .51 / under 3.78 / f .51；四包 package 23.43Wh                 | activity 改 `reduce`；`.45/.95/.06/120ms`                                             |
| DeepSeek/Pixez                                        | big util .41/.43，under 3.54/3.77                                                                           | activity 改 `reduce`                                                                  |
| 网易云 Icon/Outlook/aimemory/Moondrop/Haven/PhotoView | under 3.23~3.66，低 f/max                                                                                   | activity 改 `reduce`                                                                  |
| 桌面 Launcher                                         | 267,184 tick，big util .32 / under 3.28 / f .33                                                             | activity 改 `reduce`，触摸兜底                                                        |
| 高德导航                                              | 1202 `com.autonavi.map.activity.SplashActivity` 22,912 big tick，util .58/f .57                             | default，`.45/.95/.06`                                                                |
| Edge 浏览                                             | Ruby Main 38,191 tick；ChromeTabbed 3,978 tick                                                              | `.45/.95`，不改模式                                                                   |
| QQ 空间/图库                                          | QZone/FeedPro/Gallery 长列表                                                                                | `.5/.95`，保留 default/boost                                                          |
| 飞书/千牛聊天                                         | `ChatWindowActivity`、`ChatActivity` 长停留                                                                 | `.5/.95`，保留原模式                                                                  |

本轮不降低任何模式的 `perf_ceil`，交互页触摸后仍可到硬件最高频。第二批的收益仍属
**频率/模式选择模型**，必须用下一包同 Activity 的 `batt_power_w`、触摸后 `up_wait`、
帧长尾和视频页 `playback_fps` 比例复核。

同输入重放（生产 `on_load_update`、理想比例 sink，不代表整机功耗）：

| 场景                  |    tick | p50 记录→重放    | p95 记录→重放     | 全体平均频率     |
| --------------------- | ------: | ---------------- | ----------------- | ---------------- |
| B 站 7 交互页 default | 206,709 | 1228.8→902.4 MHz | 2323.2→1920.0 MHz | 1348.7→968.0 MHz |
| 网易云 Player reduce  | 129,227 | 1286.4→940.8 MHz | 1670.4→1228.8 MHz | 1205.4→811.7 MHz |
| DeepSeek reduce       |  42,226 | 864.0→940.8 MHz  | 1920.0→998.4 MHz  | 1144.4→795.8 MHz |
| Pixez reduce          |  24,485 | 844.8→729.6 MHz  | 1670.4→998.4 MHz  | 1014.6→776.9 MHz |

DeepSeek 的 p50 反向上升来自 `reduce` 的 `perf_init=0.20` 爬坡段，p95/平均和簇均值仍下降；
上机需把「首次进入后的 1~2 秒恢复段」与稳态段分开看。

### sm8550 2026-12-14 日志复核（PHB110 / StarSea #6）

输入 `devimpbin/logd_1214-135900.tar`，13 个字节去重批次均为 sm8550 / PHB110、
Android 16 / kernel 5.15.197；版本为 ChiRiScene #6 StarSea（versionCode 60000）。
main schema 45 列。新增 **35,704,007 行**（main 3,632,288 + aff 32,071,719），累计值按
`scripts/devimp/soc_batches.tsv` 复算。探针与场景整理保留于 `devimpbin/1214-135900/` 及
`devimpbin/_analysis/1214-135900/`。

| 场景                                      | 观测                                                                                                                                     | 判读边界                                                   |
| ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------- |
| 白银之城 `com.happyelements.silverpalace` | 32,352 app tick；default/akmode；放电 1,914 样本，均值 5.68 W，CPU 温度均值 64.2°C；little/big/prime util .57/.70/.45，f/max .69         | 未采到该游戏 FPS 或目标档；功耗不单独证明调度异常          |
| 卡拉彼丘 `com.idreamsky.klbqm`            | 64,643 app tick；default/boost；default 放电 10,679 样本，均值 5.81 W，CPU 温度均值 57.4°C；little/big/prime util .60/.71/.36，f/max .70 | 未采到该游戏 FPS 或目标档；功耗不单独证明调度异常          |
| 全包帧率与热状态                          | status fps 非空 0/152,987；thermal cap 100% 样本为 152,987，电池温度均值 29.3°C；B 站播放活跃窗 >52ms 占 0.1%、>100ms 占 0.0%            | thermal cap 样本数不等于持续时间；帧间隔直方图不是游戏 FPS |

本包支持将两款游戏纳入 FAS 白名单，但不能推出各自支持的最高帧率，也不能据总功耗调低性能。
当前候选档分别为白银之城 30/45/60fps、卡拉彼丘 30/45/60/75/90fps；日志未采到游戏内可选帧率，
这些候选值仍需同版本观察确认。

## 三星 Exynos（Samsung）

| SoC        | 常见名称    | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备 |
| ---------- | ----------- | -------- | ---------- | ---------- | ------ | -------- |
| exynos5250 | Exynos 5250 | 就绪     | -          | - [x]      | - [ ]  | -        |
| exynos7880 | Exynos 7880 | 就绪     | -          | - [x]      | - [ ]  | -        |
| exynos7904 | Exynos 7904 | 就绪     | -          | - [x]      | - [ ]  | -        |
| exynos9611 | Exynos 9611 | 就绪     | -          | - [x]      | - [ ]  | -        |

## 联发科 MediaTek

| SoC     | 常见名称       | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备 |
| ------- | -------------- | -------- | ---------- | ---------- | ------ | -------- |
| mt6768  | Helio G70/G85  | 计划     | -          | - [ ]      | - [x]  | -        |
| mt6853t | Dimensity 800U | 就绪     | -          | - [x]      | - [ ]  | -        |

## 谷歌 Tensor（Google）

| SoC     | 常见名称  | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备    |
| ------- | --------- | -------- | ---------- | ---------- | ------ | ----------- |
| gs201   | Tensor G2 | 就绪     | -          | - [x]      | - [ ]  | -           |
| zuma    | Tensor G3 | 就绪     | -          | - [x]      | - [ ]  | -           |
| zumapro | Tensor G4 | 测试     | 27,773,482 | - [x]      | - [ ]  | Pixel 9 Pro |
| lga     | Tensor G5 | 就绪     | -          | - [x]      | - [ ]  | -           |

## 苹果 Apple

| SoC   | 常见名称 | 适配情况 | 累计推理量 | 帕累托前沿 | 不启用 | 测试设备 |
| ----- | -------- | -------- | ---------- | ---------- | ------ | -------- |
| t8103 | Apple M1 | 计划     | -          | - [ ]      | - [x]  | -        |

## 未纳入的机型

`freqbench_tensor/results/` 里有数据但**功耗列不可用**，折算不出可信的逐档能效，故不生成配置：

- `t8103`（Apple M1）：燃料计读数恒为 0（`housekeeping.power_mean == 0.0`），逐档功耗全零，量不了动态功耗。
- `mt6768`（Helio G70）：满频簇功耗仅 2.6 mW / 0.5 mW 量级，原始读数被单位缩放过。
