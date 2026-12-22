## [todos] 未竟事项台账（2026-09-26 汇总）

> 历史计划/日志归档后的**唯一 TODO 权威**。开工前先查本文件；完成一项删一项。2026-09-17 审查提出的旧项标注「先核实」——动手前先确认现行代码是否已修。
>
> **口径变更（2026-09-28）**：R3「**永不再新增 A/B 测试**」生效（详见 `04-hard-lessons.md` 的 `[hard]` 首条）。以 A/B 为手段的条目一律作废，改「离线重放 + 同版本观察」。
>
> **2026-10-20 清空**：用户裁决「已完成的全删、其余待办全删」，被删条目若需追溯看 git 历史（`git log -p agentsdocs/07-todos.md`）。
>
> **2026-10-20 二次整理**：本文件只留「还没做 / 等拍板」的条目。已完成项、机制说明、硬件基线、环境限制、定案记录已移到对应子块——FAS 机制与定案见 `03-chiri.md`，禁令与教训见 `04-hard-lessons.md`，历史快照判读口径见 `05-maint.md`，内核 / DT 基线与 dtsi 对账见 `06-kernel.md`，构建与本地验证环境见 `01-overview.md`，`soc.yaml` 与前沿表的生成口径见 `02-convention.md`。

### 2026-12-22 两包日志复核（已落地，待真机复核）

> 输入：`devimpbin/logd_1221-021905.tar`（ChiRiScene #7 / 70000，21 个 daemon 周期、183,395
> status 行、16,517 条 FPS）与 `devimpbin/logd_1222-011534.tar`（#7 / 70002，5 周期、43,788
> status 行、0 条 FPS），均 SM8550 / PHB110。证据与回退见
> `.dsh/docs/2026-12-22-devimp-1221-1222调度复核.md`；其中 1222 包的 5 份 `ai_*` 日志已在下方 AI 小节单独离线核对（见 `.dsh/docs/2026-12-22-logd_1222-011534-分析.md`）。

- [ ] **真机验收**：① 1222 KLBQM 类会话在 AppDetect `reduce -> fas` 后同秒级由 Scheduler 激活，不再
  长时间滞留 `mode=reduce`；② KLBQM 同场景观察有效 FPS 的 `<60` 占比、最长低帧段与 `45↔60/90`
  切档次数，30/45/60 原生档不再因弱帧率噪声回摆、真实高帧证据仍能升档，`降档加速` 无 `new <= old`；
  ③ QQ Splash 约 10s 后 `boost -> default` 且不反复切回，同场景记录
  `batt_power_w` 与帧间隔（不做 A/B）；④ `@S build` / `selfcost-build/2` 报告 p95/max、wall 与
  `tid_stat` 占比，并核验字段数和采样频率不减；⑤ `daemon.log` 的 governor 切换/恢复均来自
  `GovernorGuard`，无 performance 残留或重复告警。任一失败按工作日志的字段级回退处理。

### 2026-12-22 新包 `logd_1222-170710` 调度复核（已落地，待真机复核）

> 输入：`devimpbin/logd_1222-170710.tar`（ChiRiScene #7 / 70004-ai，SM8550 / PHB110，2 个 daemon 会话、
> 20,064 条 status、KLBQM FAS 激活 2 次）。按用户要求忽略全部 `ai_*` 日志；本包 AI 影子层状态见他人文档，
> 不作为本轮调度证据。证据与回退见 `.dsh/docs/2026-12-22-logd_1222-170710-调度复核.md`。

- [x] **原生档锁/降档退避被帧静默误清（已修）**：`update_frame` 在 500ms 无帧后调用
  `reset_frame_feedback()`，经 `reset_runtime()` 清掉 `native_gear_lock`、升档冷却与降档退避。两个 KLBQM
  会话共 25 次 `45→60` 中有 23 次发生在 open-loop 恢复后 15s 内，且多次同秒 `45→60→45`。已将档位记忆
  拆为 `reset_session_gear_state()`，仅在换游戏/重建会话/档位表变更时归零；帧静默、反馈暂停/恢复与
  同游戏长间隔 `reset_runtime()` 均保留。回退 = 把档位字段重新放回 `reset_runtime()`。
- [x] **高刷目标降档零回滞（已修）**：90fps 目标实测 83–85fps，旧 `tfps-10` 在 80fps 边界把目标误降到
  75fps（75 目标实测约 70–74fps），两个 `90→75→90` 回摆分别只隔 16s / 7s。降档触发现为
  `avg_fps < tfps - max(10, tfps*0.15)`（90fps 死区 13.5fps），高刷目标不再因 10fps 级正常波动在
  相邻档间往返；原生档识别与 45fps 回退仍可达。回退 = 恢复固定 `tfps - 10`。
- [x] **无实质增益的降档加速（已修）**：本包 3 条 `降档加速` 显示 `P 0.90 -> 0.90`（`perf_index`
  约 0.897、上限 0.90，增益不足 0.005）。现增益 `<= 0.005` 直接进入降档确认，日志 P 值改三位小数；
  1221 的 `1.00 -> 0.90` 反向降频仍由上一轮上限判断挡住。回退 = 恢复 `boosted > perf_index` 与两位小数。
- [x] **逐线程 stat 路径误读线程组累计值（已修）**：170710 的 `@S` 刷新帧中，B 站 PID 30653 的 337 个
  线程全部显示 `u=69–71`，KLBQM PID 5277 的 443 个线程全部显示 `u=100`，与进程总 CPU 用量同形。
  根因是 `sample_one_tid` 读 `/proc/<tid>/stat`：Linux 对非主线程返回线程组累计 CPU 时间与进程
  starttime，导致 `@S` util、EEM/亲和放置和 TID 复用身份核验全部失真。现改为
  `/proc/<tid>/task/<tid>/stat`，并保留栈上 NUL 路径 + 直接 libc `open/read/close`（`OwnedFd` 保证
  关闭）以去掉每 TID 的 `CString`/`File` 分配；采样频率、线程集与字段不减。回退 = 改回
  `/proc/<tid>/stat`（会重现全体线程同 util 与线程 starttime 错误）。
- [x] **逐线程 stat 热路径减分配（已落地，待真机测收益）**：`sample_one_tid` 由 `std::fs::File::open`
  改为栈上 NUL 路径 + 直接 libc `open/read/close`（`OwnedFd` 保证关闭），去掉每 TID 一次 `CString`
  堆分配与 `File` 包装；采样频率、线程集、comm/util/core/starttime/processor 字段不变。本包
  `selfcost-build/2` 的 `tid_stat` 平均约 14.9ms/帧、占 `@S build` 约 62%，`@S build` 均值 22.99ms /
  p95 37.59ms；真机收益仍以同版本 `selfcost` 与 `@S` 分位验收，禁止降采样/减字段换收益。
- **卡拉彼丘帧率事实（撤回“未发现掉帧”）**：两会话共 1,598 条 FPS 样本，45 档稳定在 45.5–45.7fps
  （游戏原生 45 限帧），90 档 p50 为 83.3 / 85.1fps、p10 为 80.2 / 82.0fps，低于 90 目标约 5–7fps；
  同时存在 90→75 误降档与 45→60→45 同秒回摆。45 档的 `<60` 不能直接等同于 ChiRi 掉帧；90 档未达
  目标也不能仅凭 CPU 频率归因（CPU 频率与 FPS 负相关、GPU busy 66–68%），需逐帧/GPU 证据后再动参数。
- [ ] **KLBQM 90 档 83–85fps 归因**：同设备同步采集逐帧间隔、游戏内帧率显示、GPU busy/频率、CPU
  频率/温度与 `batt_power_w`，先区分 GPU/引擎上限、FPS 探针漏帧与 ChiRi 供给不足。现有数据 CPU
  频率与 FPS 负相关、GPU busy 66–68%、`thermal_cap` 恒 100，不能据此改 `klbqm.yaml` 的
  `fps_margin`/锁频/档位。
- [x] **焦点探针 generation 串扰与预热归零（已修）**：`reconcile_fas_focus` 在 warmup/stale 时抢先
  `set_frame_feedback_enabled(false)`，并让 `WindowRequest.generation` 复用会随反馈切换递增的
  `FrameSource.generation`；一次 Focused 证据刚拿到就被下一次反馈切换作废，导致同一 PID 反复
  detach/attach、预热归零和 open-loop 循环。本包 PID5277 共 9 次 uprobe 挂载、7 个间隔 ≤5s、最小 0s。
  已新增只在新建实例/同包 PID 替换时递增的 `focus_generation` 供窗口探针使用，移除预热期抢先暂停；
  反馈切换不再使窗口证据失效。回退 = 恢复共享 generation 与抢先暂停（会重现重挂循环）。
- [ ] **真机验收**：① KLBQM 两个会话内 `45↔60` 30s 回摆应显著下降，90fps 目标稳定在 80–85fps 时不再
  出现 `90→75→90`，真实 45/90 档切换仍可达；② `降档加速` 不再出现 `new <= old`，`P` 三位小数可读；
  ③ `@S build` / `selfcost-build/2` 的 p95/max、`tid_stat` wall 与 worker CPU 变化，同时核对采样频率、
  候选集与字段数不减；④ 不再出现同一 PID 秒级反复 `已挂载 uprobe` / open-loop 预热归零；⑤ 不删除
  KLBQM 的 60/75 候选档，待用户提供游戏内可选档位清单后再决定参数；⑥ `@S` 中同一多线程进程的线程
  `u` 不再全部相同，B 站/KLBQM 的 EEM `place` 与 `overload_hold` 次数下降，且采样频率/字段不减。

### 2026-12-23 新包 `logd_1222-232612` / `logd_1222-233948` 复核（已落地，待真机复核）

> 输入：`devimpbin/logd_1222-232612.tar`（SM8750 / 2410DPN6CC / sun，70006-ai，1 个 devimp 批次
> `x_devimp_1222-232605`，872,321 行）与 `devimpbin/logd_1222-233948.tar`（SM8550 / PHB110 / kalama，
> 70006-ai，2 个 devimp 批次 `x_devimp_1222-231342` + `x_devimp_1222-233940`，共 1,203,229 行）。
> 忽略全部 `ai_*` 日志。证据与回退见 `.dsh/docs/2026-12-23-logd_1222-232612-233948-调度复核.md`。

- [x] **逐线程 stat 修复已在 70006-ai 生效**：`@S` 刷新帧中 KLBQM PID21167（451 线程）出现 9 个不同
  `u` 值（主线程 3、Thread-18 55、RenderThread_1 31 等），不再是 170710 全体线程同为 69–71/100；
  同 SM8550 的 `@S build` 均值由 170710 的 22.15/23.32ms 降到 20.56ms（max 849ms 长尾仍在），
  SM8750 为 11.56ms / max 144ms；EEM `place dst_empty` 1,027→0、`restore fg_group_reset` 7,383→496、
  `pin normal_busy` 6,840→2（会话时长不同，方向性证据）。回退 = 恢复 `/proc/<tid>/stat`
  （会重现全体线程同 util）。
- [x] **焦点探针异步竞态与重复挂载（已修）**：70006-ai 的 4.4h 会话仍有 34 次 `已挂载 uprobe`，
  KLBQM PID21167 激活同秒 2 次、退出前 4s 内 4 次；PID801 激活同秒 2 次、截图返回后 4s 内 4 次；
  同包 29 次进入 open-loop / 27 次恢复、67 条「帧反馈静默」、2 条持续 10s 通知。现以同会话缓存 +
  一次性 5s 探针启动宽限覆盖异步 `dumpsys`，不再在 `fast_same`/反馈切换/同会话返回 invalidate；
  过滤前台失去 owner 立即清缓存、TTL 过期仍走 `Grace`。回退 = 恢复原 invalidate 与无启动宽限。
- [x] **`45↔60` 普通降档重入回摆（已修）**：70006-ai KLBQM 两会话仍有 12 次 `45↔60`（5 次 `45→60`、
  7 次 `60→45`），部分 `60→45` 未命中 native（stddev 高）导致 `native_gear_lock=None`，随后约
  50fps 被普通/低 perf 启发式抬回 60；`native_locked` 时旧 `avg>=next-10` 也被瞬时 111fps 骗过。
  已加 `strong_reentry = native_locked || recently_downgraded_from(next)`（60s 窗），重入要求
  长/短窗均 ≥ `next-5` 且跳过两条低 perf 启发式，保留 `overshoot>1.35` 快车道。
- [x] **预热被误记成帧静默/开环（已修）**：新增 `frame_feedback_silent()`；`uses_load_control()` 仍含
  12 帧预热（控制不变），但 reset 后 500ms 等待首帧不算静默，`fas-loop-open` 与开环通知只按真实静默
  翻转；不再在激活瞬间打「帧反馈静默，进入开环」或误计 10s 通知。
- [ ] **真机验收（逐项记录）**：① 新版本 KLBQM 激活/退出/截图返回期间同一 PID 不再出现 1–4s 内多次
  `已挂载 uprobe`，open-loop/帧反馈静默错误显著下降；② 45/60 目标在约 50fps 时不再 `45↔60` 往返，
  真实 60/90fps 证据仍能升档；③ 90 档仍低于目标时确认 P 值/频率/功耗变化与 FPS 一致，`thermal_cap`
  仍为 100；④ 采样频率、候选集、字段数不减，`@S build` p95/max 与 worker CPU 不退化。
- [ ] **KLBQM 90 档未满帧归因（70006-ai 复测）**：两段 90 目标（279/315 个有效 FPS 样本）p50 86.1/86.0、
  p10 82.2/82.9，仍有低于目标约 4fps 的持续区间；GPU busy 中位 69/67%，90 档低 10% FPS 样本的 CPU
  三簇中位 1555/2054/2342MHz 与功耗 7.75W 反而高于高 50% FPS 的 1344/1651/1843MHz、6.71W，低帧
  多集中在场景切换/加载边界。需同设备采逐帧间隔、游戏内帧率显示、GPU 频率/温度与
  `batt_power_w`，先区分 GPU/引擎上限、探针漏帧与 ChiRi 供给后再决定是否改 `klbqm.yaml`。
- [ ] **`com.Sunborn.SnqxExilium` 场景归属待补证**：SM8750 包中 14m18s 全在 `mode=default`
  （858 snap、4.90W、CPU 62.3°C、GPU 中位 55%），无 FPS 采集（未进 FAS）。它是 3D 游戏，是否加入
  FAS/特调及候选档位需先在游戏内确认可选帧率并取得同版本 FPS；当前不猜配置、不改白名单。
- [x] **`socList` 只按新增批次累加**：追加 `1222-232605`（sm8750，872,321 行）、`1222-231342`
  （sm8550，1,140,711 行）、`1222-233940`（sm8550，62,518 行）；sm8550 `631,490,980 → 632,694,209`，
  sm8750 `16,665,188 → 17,537,509`。未改其他 SoC 或历史段落，未清理 `devimpbin/` 下解包目录。

### 2026-12-10 四包调度复核（已落地，待真机复核）

> 输入：`logd_1127-031151` / `logd_1129-001701` / `logd_1202-203758` / `logd_1210-164835`。四包均为
> `ChiRiScene #5 (50302) / sm8550 / PHB110 / kernel 5.15.197`，探针输出留在
> `devimpbin/_analysis/<tag>/`（main 行数 3,676,168 / 1,788,074 / 4,039,110 / 4,665,177）。

- **FAS 初始目标错误（已改，待真机）**：4 包共 43 次 `设置游戏` 记录全部 `目标=185fps`（sgame 候选档
  `[60,120,144,165,185]`），而游戏实际长期 60/120。`controllers` 初始化与 `reset_frame_feedback`
  都用“齿轮列表最大值”，导致启动先按 185 跑、再 185→165→144→120→60 连降。已改为
  `initial_target_gear()`（优先最小 ≥60Hz 档），`policy_mgmt` 初始化/热重载/非法目标回退同源。
  回退 = 把四处 `initial_target_gear()` 改回 `max_gear`/`fold(max)`。
- **60↔120 无证据跳档（已改，待真机）**：档位切换配对计数（`105` = 60→120 / 120→60）：
  1127 1/2、1129 **75/75**、1202 **36/35**、1210 **70/68**；四包 `gear_switch` 429 次、
  `native_detect` 175 次、`downgrade_boost` 622 次、`frame_silent` 659 次。根因是
  `gear_state` 的两条“低 perf 升档”只要求 `avg_fps >= 当前档-5/-2`，允许 60→120 两档跳。
  已在 `gear_state.rs:199` 加 `modest_gap = next - tfps <= 30.0`，只允许一个中间档；
  60→120 仍需 overshoot 或 `recent30 >= 110` 的帧率证据。回退 = 删除两处 `modest_gap &&`。
- **boost 空转地板（已改，待真机）**：1210 包 QQ boost 31.72 Wh（3.32W，34,423 样本），
  tick 里 `big util<0.2` 仍有 72,648 个；`perf_floor 0.40 / headroom 1.25 / down_rate 5`
  使轻载也停在高档。SM8550 boost 已改 `up_threshold .65 / down .30 / down_rate 2 /
  headroom 1.10 / floor .25 / init .45 / jump .35 / down_fast .10 / spike .50/.15`；
  `up_rate=1`、`smoothing_up=.95` 保留响应性。离线重放同一 844,786 个 boost tick：
  理想 sink p50 **1593.6→1228.8MHz**、p95 **2803.2→2476.8MHz**、p99 **3187.2→2956.8MHz**；
  little/big/prime 平均 **1284/2013/1998→1151/1652/1500MHz**，`down` 86,312→157,053，
  `down_wait` 323,935→142,691。输入 util/频率反馈/功耗未回灌，**不是整机功耗实测**。
  回退 = 恢复 `feature.yaml` 该段原值。
- **Activity boost 长驻（已改，待真机）**：1210 `com.tencent.mobileqq/.activity.SplashActivity`
  261,931 tick、29.85 Wh，Splash 键覆盖整段会话而非启动页；旧条目的“无法判定是否省电”已不成立。
  新增 `rules.yaml:activity_boost_ttl_secs: 30`，只约束 activity 层 boost，到期回退包名/全局；
  包名级 boost 不受影响。**2026-12-22 已按两包证据收紧到 10s**，见上节；回退 = 改回 30 或 0。
- **息屏门槛（已改，待真机）**：1210 的 328 个亮→灭窗口里，息屏时长中位 70s、p75 206s，
  仅 2.1% 达到旧 `scene_mode_delay_secs=3000`；1202 `com.android.bluetooth` 10% 能量、
  1129 该包 57.6% 样本在息屏。SM8550 改为 120s；scenemode 进入次数/亮屏恢复时延待真机复核。
  回退 = 改回 3000。注意：1210 息屏通话 `batt_power_w` 均值仅 0.69W，`cpu_dyn` 0.25W，
  scenemode 对通话的省电上限约 0.2–0.3W，不能把整机 3–4W 归因到调度。
- **incallui activity 覆盖（已改，待真机）**：1202/1210 实际类名是 `.OplusInCallActivity`
  （big util .43–.48、f/max .43–.49），已补与 `.InCallActivity` 同参数；息屏 activity 为空时
  仍靠 scenemode。

- [ ] **上机验收**：① `设置游戏` 的 `目标=` 应为 60（高刷游戏凭帧证据再升档）；② 60→120
  配对不再出现（允许 60→90→120）；③ QQ Splash 首前台约 10s 后 `boost -> default` 一次且不抖动；
  ④ `dvpower` 的 QQ boost 段 avg W / Wh 下降；⑤ `scheduler-doze` 在 120s 后进入、亮屏恢复时延
  <250ms；⑥ 通话 Oplus activity 的 `reason/decision` 不再靠 `.InCallActivity`。任一项失败按上述
  字段级回退，并保留 `devimpbin/_analysis/*/hotspots.txt` 对照。

### 2026-12-10 第二批场景拟合（已落地，待真机复核）

> 证据 `devimpbin/_analysis/1210-164835/full_activity.txt` 与 `scene_fit.txt`：
> B 站按 big 簇 `playback_fps` 事件率分层，视频页 **10.4%~12.2%**，交互页 **1.4%~8.1%**。

- **B 站 activity-first（已改）**：`src/chiri/special_tuned.yaml` 的 `tv.danmaku.bili` 加
  `activity-first`，否则 `rules.yaml` 的浏览/搜索规则永远被 playback 抢先，长期“写而不生效”。
  新增交互页 default：`UserPortraitVertexActivity`、`LocalAuthorSpaceActivity`、
  `GeneralActivity`、`ComposeActivity`、`MWebActivity`、`GameCenterHomeActivity`，并对
  Main/Search 等 default 页收紧 `util_smoothing .45 + headroom .95`。
  `UnitedBizDetailsActivity` / `UnitedPlaylistActivity` / `StoryVideoActivity` 保持 playback。
  新增覆盖 59,588 个 big tick；`LightBrowserActivityV2` 事件率 10.2%，与视频页同档，**不拉 default**。
  回退 = 删 B 站新增 activity 键；彻底回退 = 去掉 whitelist 的 activity-first 标志。
- **网易云 PlayerActivity（已改）**：1210 单会话 129,227 tick，big util `.51`、under `3.78`、
  f/max `.51`；四包 package 能量 23.43Wh（1129 无放电样本）。已把该 activity 降到 `reduce`，
  并设 `util_smoothing .45 / headroom .95 / hysteresis .06 / down_hold 120ms`。
  回退 = 删 app_modes 的 reduce 行，activity_params 恢复 smoothing .5。
- **文本/图片长稳态（已改）**：`com.deepseek.chat/.MainActivity` 与
  `com.perol.pixez/.MainActivity` 降 `reduce`；前者 big util `.41`/under `3.54`，
  后者 `.43`/`3.77`。回退 = 删两条 activity reduce。
  同批再加网易云 `IconChangeDefaultAlias`（9,390 tick/under 3.23）、Outlook
  `CentralActivity`（28,524/3.54）、`com.oplus.aimemory` 详情（8,419/3.66）、
  `com.moondroplab.../.MainActivity`（5,803/3.65）、`sh.haven.app`（10,182/3.62）、
  `Coolapk PhotoViewV16`（6,373/3.59）；全部为长停留/低 f-max 页面。
- **桌面 Launcher（已改）**：1210 `com.android.launcher/.Launcher` 267,184 tick，
  big util `.32`/under `3.28`/f `.33`，是 all-activity 表里最大的轻载长驻页；
  activity 改 `reduce`，触摸升频仍可瞬间抬频。回退 = 删该 activity reduce 行。
- **导航与浏览器（已改）**：高德 1202 的主容器是长驻 `com.autonavi.map.activity.SplashActivity`
  （22,912 big tick、util `.58`、f/max `.57`）；Edge `com.microsoft.ruby.Main` 与
  `ChromeTabbedActivity` 同样走交互负载。四条只加 `smoothing .45 / headroom .95`，不改模式；
  回退 = 删对应 activity_params。
- **社交/办公长列表（已改）**：QQ `QZoneShellActivity` / `QzoneFriendFeedProActivity` /
  `QQGalleryActivity`、飞书 `ChatWindowActivity` / `MainActivity`、千牛 `ChatActivity` 加
  `smoothing .5 / headroom .95`；保留 default/boost 的响应性，不用 reduce 硬压互动页。
  回退 = 删对应 activity_params。
- [ ] **第二批上机验收**：① B 站交互页 `mode=default`、视频页仍 `playback`；
  ② 交互页 `playback_fps` 事件率仍低于对应视频页，滚动长尾不上升；
  ③ 网易云/DeepSeek/Pixez 的 `reduce` 段 avg W 下降且触摸/滚动无 `up_wait` 长串；
  ④ 高德/Edge 导航/浏览器页面无首帧或重载退化；⑤ 所有命中段 `batt_power_w` 同比不升。

**同输入离线调频重放**（`mode_fit_compare.json`，生产 `on_load_update`，理想比例 sink；
不含触摸/PF/thermal/写频回读，不能当整机功耗）：

- B 站 7 个交互页默认档，206,709 tick：p50 `1228.8→902.4MHz`、p95 `2323.2→1920MHz`，
  全体平均 `1348.7→968.0MHz`（little `1370→665`、big `1323→1096`、prime `1376→1199`）。
- 网易云 `PlayerActivity` 降 reduce，129,227 tick：p50 `1286.4→940.8MHz`、
  p95 `1670.4→1228.8MHz`，平均 `1205.4→811.7MHz`。
- DeepSeek `MainActivity` 降 reduce，42,226 tick：p95 `1920→998.4MHz`，
  平均 `1144.4→795.8MHz`；p50 从 `864→940.8MHz`（reduce 初始 0.20 需爬坡），
  这是响应恢复段，不应只看 p50。
- Pixez `MainActivity` 降 reduce，24,485 tick：p95 `1670.4→998.4MHz`，
  平均 `1014.6→776.9MHz`。

### 慢速 AI 调度辅助层（2026-12-21 收口，影子优先）

> 实现与契约见 `agentsdocs/03-chiri.md`「慢速 AI 调度辅助层」与 `agentsdocs/02-convention.md` 同名小节；代码收口在 `719a480`、`14bf59b`。默认 `normal/ai.yaml`: `shadow_enabled: true` / `control_enabled: false`；模型 `chiri-ai-v0.2-prior` 是人工先验，schema 2（45→8→7 tanh MLP），尚未训练。控制链路 CLG/Tuned/FAS/EEM 已接线并有单测，但当前运行禁止实际接管。

- [ ] **真机影子验收（控制保持关闭）**：2026-12-22 已离线核对 `1222-011534` 的 43,226 条与合并修复后 `1222-170710`（70004-ai）的 19,831 条 schema 2 JSONL，均解析错误 0、`ctl=false` 全量；后者含真实 `mode=fas` 1,704 条（`klbqm` 2 次激活），但软件温控关闭（`thermal_cap` 恒 100、FAS `tth=0`）且无 DOWN/禁控模式样本，控制继续关闭。仍需补采热保护/DOWN/禁控场景后再进入离线回放与训练；真机验收前不得声称运行时收益或控制效果。
- [ ] **离线回放与权重训练**：只用同 SoC/版本/`schema=2` 且 `model` 一致的数据，以 `f`（或 `in`+同版历史重建）做离线回放；训练/校准输出权重，保留 7 个输出的边界与符号语义。若特征顺序/归一化变化，先递增 `SCHEMA_VERSION` 并同步 `ai_model.yaml`、03/05 文档；训练产物落地前不得把 `v0.2-prior` 称为「训练模型」。
- [ ] **启用控制的前置（未授权）**：必须由用户明确要求，先完成离线回放/风险评估并定义可观测触发条件与字段级回退（`control_enabled=false` 重新构建）；不得做同版本并行/交错 A/B，优先离线重放与同版本影子观察，再考虑同场景跨版本观察。启用后验证 500ms 节拍，且仍须拒绝 `vector/frozen/contingency/babel/down/doze/scenemode`、不改 `perf_ceil`。

### 待办（性能与探针）

- [ ] **网易云 USB 独占切换卡音：同机时间对齐取证**：30216 / SM8550 PHB110 的 activity 拟合在 1117 包见 PlayerActivity n=69,138、P_avg=2.84W，在 1119 包 n=7,130、P_avg=3.28W；40000 有 rhine.music.database（454 个 main 记录，多为 default），但对应日志没有可归因到 USB 独占、切 APP/系统动画或音频 underrun 的事件，不能据包名套用 playback。现有活动/功耗聚合不说明切换时延。复现时同步记录 USB 独占状态、前后台包/activity 与 mode/PID、切换/动画时间、音频 underrun/xrun、帧间隔、CPU/GPU 负载与频率、PSI 和 batt_power_w；用同一设备会话定位音频卡顿对应的调度动作后再最小修正。

- [ ] **高负载卡顿 / 低负载功耗高：建立同机负载-响应证据**：当前拟合仅给候选：40000 / SM8550 小米包 1116 的国服 sgame n=79,314、P_avg=5.45W、big util=.50、f/max=.57，但 FPS 全空；30216 / SM8550 PHB110 包 1119 的国际服 sgame n=6,092、big over=2.5、util=.63、f/max=.81、P_avg=4.20W，是单包性能不足候选，未与掉帧对齐。同一 1119 包 launcher n=42,631（big util=.32、f/max=.33、P_avg=2.08W）及 Pixez n=9,378（P_avg=1.11W）只是不同 activity 的低负载参照，不是同一连续会话，不能证明低负载功耗偏高。仍需在同一设备和版本按时间对齐工作负载、前台 mode、逐核 util/freq 与 governor 决策（up_wait/up/down/hold）、迁移计数及统计窗口、PSI、GPU busy、FPS/帧间隔、温度/thermal cap 与 status.csv batt_power_w；分别确认高负载掉帧是否供给不足，以及低负载功耗是否由过高频/迁移/守护开销造成。不得跨设备/ROM/SoC横比，缺字段先补取证，不用 cpu_dyn_w 作为物理下界，不新增 A/B。
### 待办（配置 / 文档 / 杂项）

- **批量适配机型的未验证面**：34 个新机型 + `msm8998` 的 `soc.yaml` 与前沿表由 `devimpbin/{batch_ingest,gen_soc_config}.py` 从 `freqbench_tensor` 实测折算生成，**未做真机调优、参数继承根 `feature.yaml` 默认**；生成口径见 `02-convention.md` 的 `soc.yaml` 条。**待办**：真机确认各机型 `[topology]` 与 `cpu_capacity` 实测值是否与折算一致（尤其 legacy 高通 4+4 与 6+2 两类）、确认无机型被误接管（回退 = 从 `CHIRI_SOC_HINTS` 删掉对应片段：不接管 CPU 仅监控，与 `msm8998` 曾经的「暂时下线」同法）。
- **`sm8475` / `sm8650` 仍缺 `frontier_policy`（`sm8475` 另缺 `[freq_khz]`）**：两机无 freqbench 实测（`freqbench_tensor/results/` 无对应目录），前沿块需要逐档功耗，只频率表不够；`cape.dtsi` 只给 `qcom,freq-domain` 簇编号，频表走 EPSS 硬件 LUT，DT 里没有 `qcom,cpufreq-table`。补齐途径：① 真机 `scaling_available_frequencies` + `cpu_capacity` 采样（`sm8650` 已有 PJX110 little 379 / big 923 / prime 1024）；② 补测 freqbench。已补的硬件基线段（freq/idle/dpc/capacity 与 dtsi 对账）见 `06-kernel.md`「平台基线（sm8475 / msm8998，dtsi 口径，2026-10-20）」。
- **`msm8998` 待真机验证**：capacity 兜底 490/1024 与真机 `cpu_capacity` 的偏差（DT 声明 1024/1536）、PF 落点是否只降不升。基线事实见 `06-kernel.md`「平台基线（sm8475 / msm8998，dtsi 口径，2026-10-20）」节。
- **已知待清理警告（2026-10-01 用户裁决保留，勿顺手改）**：① `xtask/Cargo.toml:8` 的 `chrono` 依赖声明未使用（全仓只在 `xtask/src/main.rs:57` 注释出现，删除会连带改 `Cargo.lock`）；② `src/monitor/telemetry.rs:133/138` 的 `batt_current_ma` / `batt_voltage_v` 已被 `batt_sample` 取代，现为 `dead_code`。两条均不影响功能、不做 A/B；待用户明确批准清理后再删，回退为恢复依赖/函数原声明。
- **文档修订（用户定暂缓，顺手勿改）**：① `README.md:30` 链 `/mdocs/updateWithoutRestart.md` 不存在（`updateWith.md` 已移 `.archive/mdocs/`，恢复链接或删除），同处 FAS 措辞待定；② `src/chiri/mod.rs:173`「fas_manager 提供多实例生命周期管理」与实际单实例（`instance: Option<FasInstance>`）不符；③ `updateInformation/changelog.md` 与 `HotUpdateInfo.md` 仍是空文件、发版时是否填充未定（`update.json` 契约见 01 的目录树）；④ 历史记忆件里的「量产机型只有 8550/8475/8998」「`CHIRI_SOC_HINTS` 只有两条」类表述随 39 条 hints 全面过期（`.codebuddy/` `.trae/` `.cursor/` 的 MEMORY.md 属他环境只读区，只做对账不改写）。

### EEM 相对能效模型（2026-10-22 重构，待真机验证）

- [ ] **真机验证 EEM 迁移收益**：`devimp` 抓 `@A act=place` 帧，用 `scripts/devimp/dvaff.py <dir>`
      看「线程迁移：方向分布 / 决策原因 / 收益分布」三张表。关注点：`clipped=true` 的比例
      （高 = cpuset 没升组成功，迁移没落地）、`cheaper_cluster`/`lighter_cores` 的 gain 分布、
      以及迁移后 CLG 是否真的降档（否则说明甜点封顶没生效）。
- [ ] **`sweet` 位置校准**：当前甜点完全由曲线形状决定（sm8750 big 1786MHz、prime 1958MHz）。
      真机上若发现甜点偏低导致单线程性能不足，先看 `eem_press_streak` 是否频繁触发抗饥饿释放
      （触发 = 封顶确实压住了），再考虑引入 `sweet_bias` 档偏移，**不要直接改判据**。
- [ ] **`single_core_power_w` 的 8750 数值存疑**：sm8750 的参考曲线来自第三方图表折算
      （big 顶档单核 3.819 W、prime 6.196 W），绝对量级未经真机核对。**相对向量使机内决策不受影响**
      （形状正确即可），但**跨簇比较依赖簇间相对比例**，故 prime/big 的比值若失真会改变跨簇落点。
      待有条件时用 PMIC 实测复核（`devimpbin/batch_ingest.py` 链路已就绪）。
- [ ] **8650 甜点真机校准**：当前 little 1843200 / big 2323200 / prime 2246400 kHz，来自**读图**
      （逐点约读 + `α=0.7` 反解频率轴），误差可漂 ±2 档，**按体质误差接受**（用户 2026-10-23 定）。
      真机若发现单线程性能不足，同 8750 口径：先看 `eem_press_streak` 触发率，再考虑 `sweet_bias`，
      **不要直接改判据**。
- [ ] **8650 逐档电压仍缺**（唯一未闭合的口径）：DT `opp-microvolt` 计数 0，电压只在 EPSS 寄存器
      （`reg_volt_lut=0x200`、`LUT_VOLT=GENMASK(11,0)`、×1000）。取证后可反解真实 V(f) 替换本轮的
      曲线折算，并用 `curve_anchor.py --check` 对账。**这是「代际进步是否被正确表达」的唯一硬校验**——
      dpc 绝对值已被归一化抵消，形状只由 V(f) 曲率承载。
- [ ] **8475 维持默认回退 CLG（2026-10-23 用户决定，非待办）**：`module/config/sm8475/` 无
      `frontier_policy`、`feature.yaml` 无 `eem_placement` → `soc_frontier_policy()` 返回 None →
      `energy_model::curve()` 全 None → 日志前缀仍是 `CLG`（非 `CLG-EEM`）。根因：8475 无可信频表
      （DT 无静态 OPP、无真机 devimp 采集、mainline 无 cape）。若日后要适配，**先解决频表**，再按 8650 同一
      链路（实测能效曲线 → `curve_anchor.py`）补功耗。
- [ ] **`devimpbin/batch_ingest.py` 的负净idle 问题**（历史遗留，未修）：616/851 档
      `净idle < 0`，泄漏校正反号、功耗被放大（最差 exynos7880 little 顶档 +0.558 W = 23%）。
      修法 = `idle = max(0.0, idle - base)`，但需连带重跑 batch_ingest → 文档 §3 →
      `frontier_policy.py` → 37 个 soc.yaml。EEM 下影响限于簇内形状（相对量），优先级低于真机验证。
- [ ] **EEM 与既有 pin/promote 的边界**：当前 EEM 只管「未钉核且非关键」的线程，pin/promote/demote
      路径仍在跑。若真机出现两套机制打架（同一线程反复改掩码），考虑在 EEM 开启时把普通放置
      路径的 `pick_core` 也交给 EEM 统一决策。

### 待裁决（2026-10-24 A02-14 真机分析产出；证据与规则见 `devimpbin/a0214/REPORT-A02-14.md`）

- [ ] **「降低一半功耗」的口径未定（用户目标，保留待拍板，不得由 AI 否决）**：A02-14 五台真机实测
      （79565 放电样本 / 57.762 样本等效 Wh）显示 CPU 动态只占整机 15.8%~35.3%（sm8750 游戏机 64.6%
      例外），**整机 -50% 在调度侧不可达**（即使 CPU 动态清零也只有 -16%~-35%）。三个候选口径：
      ① 整机能耗 → 不可达；② **daemon 自耗减半 → 可达**（基线 52.82~134.78 ms CPU/s，
      zumapro 13.48% 单核最差，playback 段 144.79 ms/s 是 default 段 2.2 倍），需改 `src/` 采样链路；
      ③ 规则覆盖段的 CPU 动态减半 → 方向可达，整机折算仅 -0.3%~-3.5%。**请用户指定口径**。
- [ ] **内核 sched 迁移旋钮按设备核验**：30216 / SM8550 的 `devimpbin/1121-001327/x_1120-032533/daemon.log:14-15` 与 2026-12-14 PHB110 日志 `devimpbin/1214-194212/x_1214-194207/daemon.log:13-15,72` 明确报告 `/proc/sys/kernel/sched_nr_migrate` 与 `/proc/sys/kernel/sched_migration_cost_ns` 不存在，因此对应旋钮在这些设备上未生效。该证据不足以从所有共用 FAS 规则中移除 `migration_cost_ns`；40000 / SM8475 包也没有同类告警，不能据此认定节点存在或旋钮生效。旧 A02-14 五机也曾报告同节点缺失；`fas_manager.rs` 已逐分支告警。下次按设备/内核版本采集 `/proc/sys/kernel/` 与 `/sys/kernel/debug/sched/` 的实际节点，并对照 `module/config/normal/fas/{sgame,dfm,silvercity}.yaml`、`tuned.rs` 写入和恢复路径；只适配确实存在的接口，不猜节点名。
- [ ] **i18n 文案与行为不符（顺手可改）**：`governor-residue-cleanup` 写「已恢复 schedutil」，实际恢复目标是
      `common::cpu_governor_for_policy(pid)`（walt / uag / sched_pixel…）。只改文案，不动行为。
- [ ] **EEM 同轮承诺账（已实现，待验证）**：`placement::Ledger` 让同轮后续决策看到已承诺的负载，
      取代原「`EEM_MAX_MOVES_PER_ROUND` 硬截断」的齐涌应付（详见
      `devimpbin/a0214/REPORT-A02-14.md` §8.3）。验证途径只有离线重放
      （`scripts/devimp/replay_clg.py` 同法）或下一包真机观察——按 R3 不做 A/B 对照。
- [ ] **FAS 迁移治理（未完）**：实测 fas 段 9703~10007 次/s（default 2728~4327），但 mig/wake 比
      0.45~0.58 与 default 0.46~0.50 同量 → 主因是唤醒量（17k~22k/s 对比 5.7k~8.7k/s）而非策略。
      ChiRi 自身 @A 动作仅 1.24 次/s（占 0.01%），只调自己的放置动不了总量。已落地三项（见
      `devimpbin/a0214/REPORT-A02-14.md` §8.3）：Ledger 承诺账、boost 期 promote 保持禁（分区
      不变式）、home/bg_overload 重钉改保守参数版（debounce ×3、阈值 0.85，用户定调「允许迁移
      但更少更稳」）。其余待上述 sched 通道取证后再定。
- [ ] **性能不足候选（若写即 boost）未落规则**：`org.mozilla.firefox/.App`、`me.weishu.kernelsu/.ui.webui.WebUIActivity`、
      `com.miui.home/.launcher.Launcher`、`com.eg.android.AlipayGphone/…NebulaActivity$Main`、
      `com.tencent.mm/.plugin.webview.ui.tools.MMWebViewUI`、`com.oplus.camera/.Camera`。
      未采纳理由：加宽松档无法回答 R4「省了哪部分功耗」，「race-to-idle 更快完成所以更省」在本批日志
      无完成时间证据（属模型外推）。

### 亲和写失败治理（2026-10-26 落地，待真机复核）

- [ ] **cpuset 感知放置（根治项，待判别后动）**：写前读一次该线程的 cgroup cpuset 并缓存
      （`affinity_cpuset::check_group_cpuset` 已有实现，当前只服务组绑定、单核/放置路径刻意未用），
      把目标区间夹到允许域内。判据：下轮失败若集中在特定 pid 而非特定核号 → cpuset 侧。
- [ ] **活动核探测（可选）**：`sched_getaffinity(self)` 一轮一次拿「在线且活跃」核集（暂停核会被内核
      从掩码里摘掉），作放置域上界；风险 = 守护进程自身 cpuset 可能更窄，须先取证再启用。
- [ ] **EEM 预算观察**：本批日志「有 place 动作的秒里 **78%** 打满 `EEM_MAX_MOVES_PER_ROUND`=4」，
      预算已是真实限流器；放宽会增加迁移数与「更少更稳」冲突，等失败治理生效后按观测定。
- [ ] **本机离线回归缺口**：`scripts/tests/clg_replay.rs`（`CpuLoadGovernorConfig` 未定义桩）与
      `scripts/tests/rust_regression.rs`（`crate::i18n` 缺失桩）在 HEAD 即编译失败，需补桩或显式标注跳过。

### EEM 模型审计与调频/放置修复（2026-10-30 落地，待真机复核）

报告：`.cursor/docs/2026-10-30-EEM能效模型审计与调度改进.md`；审计明细 `devimpbin/_x1030/model-audit.md`。

- [ ] **下轮核对**：① 同 pid 同簇「写 ok 但整簇被摘」是否不再重复出现；② `settled=true` 占比是否从 19.0% 上升；
      ③ 不均载荷场景（`max_util≈0.85` 且本簇其余核有小负载）下 `cur_freq/sweet` 是否抬升；④ fg 切换后首帧
      `up_wait` 是否不再继承旧方向（`deb_up` 首行应为 1）。
- [ ] **跨簇可比性校准**：8750/8650 的簇级瓦数是单核线性外推（顶档求和 35.31 W vs 实测整机 7.03 W，5×），
      且同一表按单核/整簇口径结论相反（big 便宜 38% vs prime 便宜 85%）。需实测校准或明确标注「不可跨代比较」。
- [ ] **开应用爬坡 15.3 J/次（占屏亮能量 4.0%）**：换模式时 CLG 重建 + `write_value_force` 写 init 频 →
      低 util 桶过频 +7…29%。是否改为「保留 current_perf、只重放上限」需先评估与热切换契约的冲突。
- [ ] **净 idle 符号错误**（`n×active−(n−1)×idle` 的 idle 被重复扣基线）：29/39 SoC 受影响、exynos7880
      little 顶档 +1.700 W（69%），但**三台在役机不走该路径**，改它会移动 11 个簇的甜点 → 等对应机型日志。
- [ ] **`dp ≤ 0 → eff = INF`**（22 簇）会把甜点抬到「功率持平」档，应改为「该档不算收益」。
- [ ] **Ledger 幻影承诺**（commit 在落盘前、abort 不回滚，`placement.rs:513-516`/`:429-437`）：仅影响一轮内
      后续线程排序且方向保守，暂留；要改须先补「同轮撤销」回归。
- [ ] **腾讯视频**：本轮判定「不加特调」（样本 81.1 s、详情页非播放页、playback 会丢 touch boost）。
      待有 ≥10 min 真实播放会话日志再评估。

### 日志 ERROR 取证与负载源兜底（2026-10-31 落地，待真机复核）

报告：`.cursor/docs/2026-10-31-日志ERROR取证与负载源兜底.md`。

- [ ] **sm8250 真机复核**：确认 `monitor-cpu-ebpf-unavailable` 出现、CLG 看门狗不再 release、status.csv CPU 列有值。
- [ ] **sched 迁移参数缺失降级**：`sched_migration_cost_ns`/`sched_nr_migrate` 在零售 GKI 不存在
      （CONFIG_SCHED_DEBUG=n，节点只在 debugfs），每次 boot 刷 38 条 WARN。应探测一次、缺失即静默并标不可用。
- [ ] **3 条 FAS 单测需桩**：`activate_*`/`repeated_activate_*`/`same_package_pid_*` 依赖编译期白名单里的
      `game`（实际不存在）+ 真机 sysfs，宿主机恒红；应注入白名单/policy loader 或 `#[ignore]`。

### 清理与回退（2026-10-31 三条改动后遗留）

- [ ] **删除 core_ctl 的 scenemode 下线机器**：2026-10-31 起 SceneMode 与 reduce 同口径（`apply_affinity_and_corectl`
      不再传 `scenemode=true`，`CoreCtlConfig.scenemode_offline` 标废弃并加 `#[allow(dead_code)]`），
      `src/chiri/core_ctl.rs` 的 `[scenemode]` 段（`scenemode_targets`/`scenemode_keep_cpus`/`max_cpus_applied`/
      `max_cpus_warned`/`restore_online`/`reserved_core`/`self_pinned_tids` 等约 400 行）已成不可达代码。
      下个版本整段删除，同步删 `03-chiri.md` 的 core_ctl 小节留痕与六份 feature.yaml 的 `scenemode_offline`。
      回退路径：恢复 `apply_affinity_and_corectl` 的 scenemode 专用分支（`set_power_state(false, enabled && scenemode_offline)`）。
- [ ] **`max_freq_pin` 真机复核**：看门狗 stale-release 后确认 `[release] max-freq pin` 落盘、各 policy
      `scaling_min_freq=scaling_max_freq=cpuinfo_max_freq`；再确认下一次接管（CLG init/reload、FastLock、Tuned）
      打出 `[release] max-freq unpin` 且频点回到系统快照（防止永久钉最高频）。
- [ ] **`screen_on_value` 真机复核**：`debug.tracing.screen_state=4`（DOZE_SUSPEND）时确认判息屏、
      `=1` 时判亮屏、属性缺失仍按亮屏兜底；顺带核对 `customize.sh` 安装期改写只在实测 1 时发生。

### vWdog 撞线取证与息屏静默档（2026-10-31 落地，待真机复核）

取证包：`devimpbin/SYSTEM_LAST_KMSG@c6cca54b…@16_40_59`、`…@cf831898…@23_40_47`、`…@f6f7b34f…@2026_11_01_08_53_37`；报告 `devimpbin/1031-kmsg/FINDINGS.md`、`devimpbin/1031-2340/FINDINGS_2340.md`、`devimpbin/1101-0853/FINDINGS_1101.md`。

- [ ] **真机复核 wake_lock**：`grep -c scheduler-wake-guard-hold logs/daemon.log` 应≈息屏次数；
      息屏时 `cat /sys/power/wake_lock` 应含 `chiri_screen_off`、亮屏后消失；同时量待机电流（兜底代价）。
      注意这是**唯一**能挡住"干净挂起撞线"的应用侧手段——10-31 23:40 那份只有 2 次 freeze abort、WLAN 故障面≈0，
      照样崩，故 L2 观测与 L3 降噪只能降概率。
- [ ] **真机复核息屏档**：`grep scheduler-screen-latency logs/daemon.log` 抽样确认亮屏时延未被拖慢；
      对比改造前后息屏段 `Freezing user space processes aborted` 次数（两份 dump 实测 39 → 2）。
- [ ] **L2 挂起可观测**：`CLOCK_BOOTTIME - CLOCK_MONOTONIC` 差值 + 亮屏后读 `/sys/power/suspend_stats`
      （success/fail/last_failed_dev）写 `logs/daemon.log`，用于判「这次挂起用了多久、卡在哪个设备」。
- [ ] **L3 临界避让 + 降噪**：连续失败/长挂起后息屏期主动降低事件密度；并确认 eBPF ring buffer
      是阻塞 poll 还是 40/160 ms 定时轮询（决定唤醒源清单）。
- [ ] **6.24 s 不可观测窗口定位（真正的根因，口径已按 ring 深度订正）**：console 已被 `suspend_console()`
      静音且 s2idle debug 打印把 ring 冲刷殆尽（见上方订正条），需 ftrace `power/suspend_resume` +
      `irq_handler_entry` 或 `/sys/power/suspend_stats/*` 落 pstore；只在驱动侧能收敛。
      附：三份 dump 的 `CPU0 next event is …` 均越界（4597 那份 460451274096161、10-31 那份 127872281363636），
      可能是"定时器被编程成过期值 ⇒ 补 pet work 永不触发"的真线索，需 `clockevents` 侧交叉验证。
- [ ] **B2 关掉 s2idle 路径的 debug 打印对**：vendor cpuidle 在每次 `s2idle_enter` 前后打
      `suspend ns / suspend cycles / resume cycles`（~129 B/轮 × 15 万轮/s ≈ **19 MB/s**），2 MB printk ring
      每 ~106 ms 自毁一次 ⇒ 崩溃现场被自己的日志吃掉。应默认关或降为 `pr_debug`；这属于独立缺陷，
      不修 A 系列也应修。
- [ ] **WLAN 半挂死收敛**（第三份 dump 唯一外部推力）：`NETDEV WATCHDOG: transmit queue 0 timed out
      5340 ms`（4582.8）+ `Host TSF sync is not initialized` 88 次 + `vdev is NULL` 84 次 +
      `osif_twt_enable_complete_cb: obsolete request` 33 次 + `wake interrupt received on irq 299` 39 次，
      配合 `adsp_sleepmon … LPI duration 0`（283 s）⇒ 挂起从未成功，41 次重试 / 15 次 freeze abort /
      9 次 device-fail。期望行为：`cnss_pci_suspend` 遇 TX 超时或 vdev NULL 立即 abort + 重载固件，
      `hdd_restart_tsf_sync_post_wlan_resume` 在 resume 前重同步而非只报错。

### 1107 包分析产出（2026-11-07 落地，待真机复核）

> 证据与机制见 `.cursor/docs/2026-11-07-EEM的k口径缺陷与快速切应用延迟治理.md`；数据底盘 = `devimpbin/1107-011543`（sm8550，8 批，20,556,921 行，46.77h）。

- [ ] **复核 C1 `[eem_k_busy]` 真机效果**：`src/chiri/cpu_load_governor.rs:42-43,967-985` 已按 `util > 0.02` 统计忙核数，并以 `k = busy_cores.clamp(1, curve.cores().max(1))` 计算 EEM k；不再把它列为待实现算法。30216/40000 未含 `clg-eem-tick-log`/`eem_khz`，无法核对六核各 50%、双核各 0.7 等负载下 EEM 目标是否落在曲线甜点，也缺同设备 `batt_power_w` 轨迹；保留为真机验证项，不做新 A/B。
- [ ] **复核 C2 `[up_fast]` 与升频确认**：实现见 `src/chiri/cpu_load_governor.rs:691-715`。1107 验收线为 `up_wait <18%`、len3 run <5%、`up` 总次数增幅≤30%；本次 30216 rate=3 固定输入五批 up_wait 21.02%、up +15.6%，单会话王者 up_wait 15.2%、up +9.6%，但 len3 和真实 FPS/功耗未验证。下轮同版本、同场景观察帧间隔与 `batt_power_w`，不得做并行/交错 A/B；实机功耗或帧表现回退时恢复 rate=4。

- [ ] **SM8550 高区门控与单核突发验收**：配置 `high_zone_gate=0.85`、`high_zone_count=2`、`high_zone_util=0.90`（reduce/default/boost）；`devimpbin/1116-003204/x_devimp_1114-010906/main_com.ss.android.ugc.aweme_1113-223222.log:2437` 记录 little `hz_hold`（`over=1, under=1, cur/tgt=.94/.94`），但这是抖音窗口，仅单个门控命中，无逐帧掉帧或 `high_zone_wait` 计数。SM8550 当前 `up_jump_threshold` ≥0.25，而高区内 `target_perf≤1.0` 且 `current_perf≥0.85`，所以高区剩余跃升最多0.15，不能据“挡住显著跳变”判故障。设备验收需同一时间轴记录每核 util、`high_zone_wait/hz_hold`、真实目标/写入频率与逐帧间隔；只有门控等待与长帧重合且确认核数条件错配，才调整高区策略。现有固定输入回放是单核适配，不能作为多核门控验证。
- [ ] **EEM cpuset 可行域真机复核**：验证 `eem_allowed_cache` 的 1s TTL 与 `dst_mask = a.mask ∩ allowed` 在 cpuset 变化时的实际效果；观察换包前后 `aff_action` 的 `clipped`，以及 `result=skip reason=dst_empty`、同一 tid 重试间隔（`FAIL_BACKOFF_BASE` 4s→30s）。确认无无效亲和写、缓存滞后可接受且空集不逐拍重试；旧 1107 比例不作为新版本验收线。
- [ ] **腾讯视频下轮取证（判定线）**：本仓只命中 1030 包的 81.1s **详情页**（触摸 28.1%、无 fps），因此本轮只加 `activity-first` + 三条拉回规则，**未验证播放页**。下轮判据 = 连续 ≥10min、`mode=playback`、touch <1%、big util 不贴顶、`gpu_busy` 10–40%、fps 无长尾；同时确认详情页/启动页落在 `default`。不满足就撤 `special_tuned.yaml` 的 qqlive 条目（回退 = 删一行 + 三条 app_modes）。
- [ ] **接管种子 `perf_init`（未做，P1 流畅度）**：换模式时 `apply_mode_takeover → reload_config/init_policies` 把 `current_perf` 重置为 `perf_init`（default 0.35）并立即写频 ⇒ 切换瞬间上限从 0.35 重新爬坡（旧记录曾报 1107 切换自身 0.9J/次、开应用爬坡 15.3J/次，但本轮未找到原始量测报告，待同机复测确认）。建议种子改为「读 `scaling_max_freq` 或当前 `scaling_cur_freq` ÷ 本簇 hw_max，夹在 `[perf_floor, perf_ceil]`」，无读数才回落 `perf_init`。**注意这是既有契约的取舍点**：`03-chiri.md` 的「热切换配置重放 perf_init」条明确写着「重置并立即写频，避免接管间隙 current_perf 掉到 0 后从地板缓慢爬升」——那条解决的是「掉到 0」，本条要解决的是「从运行值掉到 0.35」。两者不冲突，但**不要直接删掉重放**；改动需与 reduce 档省电口径一起评估（reduce 的 perf_init 0.20 本身就是省电取向）。
- [ ] **@S 全量快照主线程长尾（修复已落地，待设备验收）**：九包 daemon 的 build >50ms 告警 54,706 条、>100ms 4,546 条、最大 7.8008s（1116-003204；每包14–16,219条，仅为阈值日志计数）。devimpbin/1116-003204 的 @S build 2.5350s/4.0228s/7.8008s/3.4191s 是旧包诊断长尾，早于当前快照并行采样与分片优化，不能代表修后设备表现。main tick 仅在决策签名变化或 2s 心跳时落行（src/logger.rs:843,1649-1716），与 build 时间重叠或相邻行间隔都不能作为 scheduler tick 周期或卡顿因果证据。源码确认 build_aff_snapshot 在线程内同步执行（src/chiri/mod.rs:3132-3178），D1 仅异步 render/write（DIAG_WORKER_ENABLED=false，src/chiri/mod.rs:1170）；每16个候选 yield 一次也是该同步路径上的额外调度点（src/chiri/diag_slice.rs）。已改为每256个候选 yield；513候选的让出次数由32降为2，候选、线程/帧语义、1s刷新频率及日志字段均不删减。另将 /proc/<tid>/task/<tid>/stat 读取改为复用4线程池、每批16个TID并行采样，按输入顺序串行应用差分；刷新补采也使用同一批次读取，逐TID读取一次，保留所有候选和anchor。selfcost 的 tid_stat 现以批次统计非重叠wall/caller CPU，worker CPU另列，schema升级至 selfcost-build/2。离线实现与回归不等于真机收益。selfcost Residual 含循环外、锁、差分及让出等未拆分成本，不能单独归因；设备验收需确认候选/字段数与采样频率不变；直接测 scheduler 事件入队到处理的墙钟延迟，并与 @S build wall/caller CPU/worker CPU 对齐，不能用 main tick 行间隔代替。待目标设备单版本高负载与低负载日志验收：完整快照样本/字段数不减，@S build 成本与 scheduler 事件入队到处理延迟分别报告 p95/max；记录 worker_cpu、daemon CPU 和 batt_power_w，确认低负载下没有新增的持续采样开销或功耗上扬，并核对高负载收益。不得用降采样或20ms截断换取表面改善，不做并行/交错A/B。
- [ ] **@S 冷进程名称延迟解析设备验收**：SM8150 旧包同一 68s 窗口 `snapshot_procs` wall 863.5ms，其中名称读取与源码路径共同指向冷 `/proc/<pid>/cmdline`/`comm` 是长尾候选；该包不是修复后版本且无 UI 帧时间轴。目标设备记录 `@S` build p95/max 与 scheduler 事件入队→处理延迟，并核对完整 TGID 行数/util 基线、名称语义/字段及采样频率不变；主机回归只证明全量快照和选中 PID 解析，不证明真机延迟或交互改善。
- [ ] **王者国际服微掉帧：对齐 FAS 帧反馈与逐帧证据**：1107 曾有 sgame 帧源静默（FAS 58 次、FPS Monitor 123 次）；30216 的 `devimpbin/1121-001327/x_devimp_1120-032533/main_com.levelinfinite.sgameGlobal_1120-013050.log:6-45` 为 `mode=default`，相邻 `devimpbin/1121-001327/x_1120-032533/daemon.log:2370` 记 PID 10159 在 01:30:49 `default -> fas`，main 从 01:30:50 起，模式/PID 对齐未证。九包中 30216 的 `status.csv` 有 FPS 每秒样本：1112-020657 n=13,321（p10/p50 121.38/123.25）、1113-165328 n=5,050（67.91/123.08）、1117-215156 n=14,872（119.16/123.60）、1119-230718 n=7,111（121.06/124.26）；这些是约 1s 聚合样本，不是逐帧间隔，不能据低分位判定微掉帧。1119 SM8550 会话 daemon.log:2083-2119 有 native 120→60、约3秒后60→120并同秒再 native降档；原因与 native直降没有upgrade cooldown、低perf升档确认后可回摆相符。src/scheduler/fas/gear_state.rs 已让 native 与普通降档共用同档指数退避，首次冷却按配置90帧×2并按目标FPS缩放，重复同档降档递增；显著超帧快速升档仍不受冷却阻挡。controller 回归覆盖首次/重复native降档、冷却期低perf hold、真实超帧快速升档及冷却后再升档。该修复针对源码可证的回摆机制，不等于证明用户感知微卡顿全部由它造成；设备验收需确认档位不再约3秒反复翻转、真实高刷输出可快速升档且逐帧长尾改善，并与CPU/GPU负载、thermal及batt_power_w对齐；未有上述证据前不得宣称主观体验/功耗已验证。40000 小米包 devimpbin/1116-003204 的国服 sgame 有 36,926 个 FAS snap 但 FPS 全空；daemon 日志计数有帧源静默 160、反馈静默 498、恢复 25、uprobe 挂载 236、PID 切换失败 6、持续开环 21（包级文本计数，不等于掉帧数）。国际服唯一性能不足候选在 devimpbin/1119-230718/activity-fit.txt:333（n=6,092、big over=2.5、util=.63、f/max=.81、P_avg=4.20W），未与掉帧时间关联，不足以增加频率下限/最高频锁或新特调。单会话默认档固定输入回放 25,355 tick（screen_on 全未知）：rate=4/jump=0.55 模拟 up_wait 5,194（记录 5,345）；仅 rate 改 3 后 up_wait 3,851（20.5%→15.2%）、up +9.6%，该会话理想频率 sink P95/P99 不变。五批 rate3 合计 up_wait 占比 27.17%→21.02%，一批 P95 +57.6MHz。输入 util 固定、无频率反馈/FPS/功耗，不代表实机效果；SM8550 default 已改 rate=3，待同版本同场景核验逐帧间隔与 `batt_power_w`；jump 0.45/0.35 未见目标会话收益，维持 0.55。开环仍执行负载调频（`load_only = !locked && self.uses_load_control()`），不能称为频率冻结。下轮按 PID/generation/时间戳对齐 raw_foreground_package、snapshot package/PID/generation/starttime、窗口可见性、FAS enabled/ready、cooldown/halted、fallback 激活结果、probe attach/首帧及真实帧间隔，再核对 CPU/GPU 负载和档位；先判定静默属于无帧、进程/Surface 映射或探针事件路径，这部分帧源/身份问题独立于本次已修复的 native 档位回摆；仅在确认探针或状态链路有缺陷后再修闭环，不删身份 guard、不改阈值/gear，也不凭现有包改 `perf_lock`。
- [ ] **普通交互卡顿与 QQ Activity 模式抖动：同机对齐取证**：40000 / SM8550 会话 devimpbin/1116-003204/x_1114-010906/daemon.log:353-518 在约 222s 内记录 17 次 QQ default/boost 来回，切换伴随 CLG 按 perf_init 重建（default P=0.35、boost P=0.60；如 :359-376）。当前 module/rules.yaml:23-27 给 QQ 两个 Activity 配了 boost，但设备二进制实际嵌入规则、采样时点与前台 Activity 尚未对齐。app_detect.rs:1043-1117 的模式由当轮采到的 Activity 判定；logger.rs:855-857,931-946,1055-1075 的 Activity 列只是最近一次采样值，ModeChange 事件不携带触发 Activity，不能用事件行显示值证明规则误判。九包普通场景没有逐帧长尾或 UI 动作时间轴，故不能认定这 17 次切换造成卡顿，也不盲加 Activity 滞回或改升频参数。下一次单版本同机记录：二进制/内嵌规则版本、前台包/PID/starttime/generation、模式判定所用 Activity 及采样时间、ModeChange 入队到处理时间、CLG worker stop 发出/各 worker join 完成/新 worker 初始化/实际频率变化的时间，以及切换/启动/返回/滚动动画时间、FrameTimeline 或逐帧间隔、CPU/GPU/PSI/thermal。CLG worker stop 路径现已先置 stop 并向各有界通道非阻塞发送空唤醒包；worker 收包后在处理负载前检查 stop，再退出并 restore，scheduler 仍同步 join。主机回归覆盖阻塞接收被唤醒、接收返回后检查 stop、队列满时由已有消息唤醒，以及 stop 先于接收调用的竞态；未构造真实 sysfs Worker，不代表设备上的退出/restore耗时。下次同机记录 stop 发出、各 worker join 完成（含 restore）及新 worker 初始化/实际频率变化的时间，量出完整墙钟；不能把旧的 recv_timeout 上限当作实际卡顿时长，也不能把唤醒修复当作设备卡顿已消除。先确定 QQ 模式反复切换是合法页面变化、样本时序错位还是配置版本不一致，再判断是否存在无效重建或可证的切换阻塞。采集不新增生产高频采样，不做 A/B。

> **1214-135900 补充证据**：`devimpbin/_analysis/1214-135900/qq-transition-facts.md` 核对了本包 13 个会话的 QQ 包级 mode-change 记录与 Activity 聚合。两类数据缺少共同事件时间，mode-change 行也不含 Activity，因此仍无法逐次配对；不能据此判定模式抖动来自 Activity 规则或加入滞回。

### 终末地性能优先档 `[perf_lock]`（2026-11-07 落地，待真机复核）

> 用户 2026-11-07 指令：为终末地提供性能增强，忽略功耗开销，以「绝对流畅、绝对不卡不掉帧、尤其没有小卡顿」为唯一目标。机制与取舍见 `agentsdocs/03-chiri.md` 的 `[perf_lock]` 条；配置 = `module/config/normal/fas/endfield.yaml`；回归 = `scripts/tests/fas_perf_tier_regression.rs`。

- [ ] **真机复核**：① `daemon.log` 出现 `fas-perf-lock`；② `[FAS] ... | P:` 全程 1.00、`snap` 里三簇 `cur/max` 恒 100%；③ `fas-gear-switch` / `fas-downgrade-boost` / `fas-native-gear-detected` 零条；④ `fas-loop-open` 期间频率不掉（这是本档的核心收益）；⑤ 观察 `qos_clamped`——若内核 thermal 把 `scaling_max_freq` 压到目标以下会告警但不重写，持续钳制说明得降温（或回退到保留 `core_temp_threshold`）。
- [ ] **GPU 锁频评估（未做，需证据）**：FAS 现在完全不碰 GPU（`src/chiri/gpu.rs` 的 `GpuGuard` 只给 lab contingency 用）。开锁的判据 = 真机日志 `gpu_busy` 长期 ≥95% 且 CPU 已锁最高频仍有掉帧。**风险**：8550 实测读 GPU 节点会把 GPU 拉起（+47% 功耗），锁最高频显著抬 SoC 温度，可能诱发内核 thermal 压 CPU → 更卡。故无证据不开。
- [ ] **sgame/lolm/speedmobile 是否启用 `perf_lock`（按应用分别裁决）**：本次 1119 sgame 120↔60 原生档回摆已由 native 降档共用既有指数退避修复；不能再称该问题只有 `perf_lock` 能解决。1107 的开环、降档 boost 和长时高热负载仍是不同机制，且用户确认帧源静默时开环属预期；不要为消除合法开环而锁频。是否忽略功耗并锁最高频仍需按应用目标与设备热表现单独决定，不能把 sgame 结论外推到 lolm/speedmobile。若启用，`fps_gears` 是否收成单档须按机型刷新率评估；单档会停用齿轮切换，但 `perf_lock` 仍把频率保持在最高档。
- [ ] **`effective_perf_floor()` 的 0.45 硬顶（未改）**：`controller.rs` 的 `(base + fps_bonus).min(0.45)` 让任何 `perf_floor > 0.45` 失效。`perf_lock` 绕过它（写频只认 `perf_ceil`），本轮不动；将来若要做「半锁」（floor 0.8 保底 + PID 微调），需改成可配字段并同步 `normalize()` 的交叉约束段。

### PGO 采样（2026-11-22 落地，待真机复核）

> 代码 `src/pgo.rs`（事件驱动、零轮询）；配置 `pgo_sampling`（WebUI「PGO 采样」，描述「启用 PGO 采样」；默认开，保存即热插拔，无需重启）；报告 `.dsh/docs/2026-11-22-PGO采样落地与离线换算.md`（设计）与 `.dsh/docs/2026-11-22-PGO采样数据分析.md`（2026-11-22 真机 9 轮实测）。

- [ ] **四包 PGO 采样基线（2026-12-10 已盘）**：四个外层包按 manifest 去重共 424 轮，全部 `tier=2 / freq=1000 / exe=6134696:1795344756`，累计墙钟约 14.2 h、原始样本约 915.0 MiB；各包分别为 1127 107 轮/296.1 MB、1129 56 轮/150.5 MB、1202 120 轮/213.1 MB、1210 141 轮/299.8 MB。快照中另有两条未登记半截样本（1210 的 1207-010040/1207-115102），已由归档前封存修正处理；旧样本没有 `fg=` 且带 `--no-inherit` 缺失，离线汇总会拒绝进入正式路径。
- [ ] **真机验收采样开销（部分已验）**：9 轮 ×61 s 实测 9845 样本 / `lost=0` / 累计 CPU 49.2 s（单核 9.0%）；`logs/pgo` 7.06 MB 经 zstd 后整包日志仅 1.24 MB ⇒ 采样与归档代价可忽略。仍未验：采样时段 `batt_power_w` 与 main tick 间隔长尾；关闭开关（WebUI 保存）后 3 s 内采样进程退出且半截 `perf.data` 被删除。注：上述 9 轮数据是 200 Hz / 60 s 旧参数下的；新参数（1000 Hz / 120 s / 64 MiB）需重新验收一次，尤其是 1210 两处采样中断留下的临时文件。
- [ ] **采样暴露的三个非编译热点（需拍板）**：① `src/monitor/cpu_monitor.rs:62-64,172` 每秒遍历所有进程所有线程的 `/proc/<pid>/task/<tid>/stat`，占 chiri 自身 CPU **10.8%**（`do_task_stat` 428 + `thread_group_cputime` 324 + `next_tid` + `proc_task_readdir`）；② 唤醒/调度占 **25.3%**（`aff_sample_0..3` + `cpu_monitor` + `fps_probe` + `activity-sample` 各自定时唤醒，`finish_task_switch` 767 + `__schedule` 532）；③ `dumpsys` 子进程占 **6.4%**（每次 activity/window 探测 fork+exec 一次）。三项均属改采样/探测语义，与 `04-hard-lessons.md:38`「热路径值缓存」不同，但需先定口径再动。**2026-11-22 更新**：`schema=latency/1` 取证埋点已落地，三项正式转入本文件「调度时延 / 抖动」小节作为下版本待改项（含判据），不再在此重复裁决。

### 构建 / 打包（2026-11-22 审计，遗留验证）

> 体积评估与已落地结论见 `.dsh/docs/2026-11-22-构建打包体积优化.md`；打包约定见 `02-convention.md:179`（XZ preset 6）与 `:186`（只进二进制的配置）。已完成项（XZ 打包 / 权限位 / i18n 剔除）与实测 0 收益项（段级 GC、zstd 裁剪）已移出台账，结论归入 `04-hard-lessons.md` 的「编译侧体积优化已到顶」。

- [ ] **Magisk / APatch 实机装机验证（未验）**：XZ 包（method 95）只核过两家 `unzip` 实现支持 xz，未做真机安装回归；KernelSU 侧已验（解包后 `core/bin/chiri` 的 sha256 与 0755 权限一致）。

### 调度时延 / 抖动（2026-11-22 取证埋点落地，下版本待改）

> 目标口径（用户 2026-11-22 定）：降低**决策时延与抖动**，不是省电——chiri 自身只占单核约 9%（`devimpbin/logd_1122-160240.tar` 9 轮 549s 墙钟 / 49.2 CPU 秒），省电论据弱。带「即将发版」约束，本版**只加零行为影响的计时埋点**，语义改动一律留到下个版本，用新包真机日志定夺；**不做同版本 A/B**，跨版本对比即可（同 SoC + 同 kernel + 同 `exe` 指纹）。

- [ ] **待改 1：`/proc` 逐线程扫描（证据最强）**：`src/monitor/cpu_monitor.rs:189` `fg_thread_max_util` 每次 `read_dir("/proc/<pid>/task")` + 逐 TID `read_to_string("/proc/<pid>/task/<tid>/stat")`，在 9 轮采样里占 chiri 自身 CPU **10.8%**（`do_task_stat` 428 + `thread_group_cputime` 324 + `next_tid` + `proc_task_readdir`）。候选改法：改用 eBPF map 的线程级 util（`compute_thread_level_util` 已走 BPF，不读 stat）；**风险**：线程级语义/新线程识别口径可能与 stat 差分不同。判据 = `latency/1` 的 `scan_fg` count/p95 显著下降，且 `wake`/`work` 的 `slow_scan` 占比同步下降；FAS 选线程结果逐场景不变。
- [ ] **待改 2：`dumpsys` 探测合并**：`activity-sample` 与 `window` 探测各自 fork+exec 一次 `/system/bin/dumpsys`（`window_visibility.rs` 的 `collect_one`，`QUERY_TIMEOUT=800ms`），子进程样本占 6.4%。1214 包 13 个会话记录 149 次 `window query cancelled or timed out`，日志不能区分取消与超时。2026-12-14 先落地保守复用：Activity 采样器仅在窗口探针刚得到同包焦点、观测时间晚于自身上次采样且不超过 1s 时复用；否则仍走原 `dumpsys -t 1 window` 查询。窗口可见性两段查询、800ms 各自超时、采样节奏与未知值回退不变。**尚未完成合并验收**：目标设备 `latency/1` 的 `probe` count/p95 与 `slow_probe` 占比需下降，同时逐条核验 `activity`/`window` 判定一致（含超时、换包、空焦点）；若命中率低，再考虑共享同批完整快照。
- [ ] **待改 3：定时唤醒合并**：`aff_sample_0..3` 四线程 + `fps_probe` + `activity-sample` + `cpu_monitor` 各自定时唤醒（内核 `finish_task_switch` 767 + `__schedule` 532，占 25.3%）。候选改法：合并到单线程的截止时间队列（事件循环的 `until()` 已是该形态）。判据 = `wake` p95/p99 与 `slow_neither` 占比；**前置条件**：合并不得推迟任何一路的采样时点（逐路时点抖动也要出数）。
- **口径约束**：改任何一项都必须保持「决策签名 / 采样频率 / 字段数不减」；禁止并行/交错 A/B；验收只认跨版本同场景的 `latency/1` 分位 + `slow_*` 占比，**不能用 main tick 行间隔代替**事件入队到处理的墙钟。

