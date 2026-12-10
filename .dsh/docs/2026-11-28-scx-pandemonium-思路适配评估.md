# scx_pandemonium 思路适配评估

日期：2026-11-28  
范围：评估概念适配，不照搬上游实现。sched_ext 实现方式仅作机制记录；当前继续采用 ChiRi 自实现的用户态调度/放置策略，以减少对特定内核特性与加载权限的依赖、扩大处理器适配范围。本文不改代码、不建议新增 A/B。

## 结论

**建议借鉴“行为识别 + 拓扑局部性 + 延迟护栏”的分层思路，不引入一套并行的调度控制器。** 当前路线仍是 ChiRi 自实现的用户态调度/放置策略；借鉴点用于改进现有模型，而不是改用 sched_ext。ChiRi 已有按容量/能耗选择簇、按负载选择连续核窗口、迁移滞回/驻留、失败退避和同轮迁移账本。现阶段价值不在重复实现分类后的 DSQ 分流或再加一个自动调参环，而在补齐逐任务可观测性，再用影子分类验证这些信号能否改善当前目标：决策延迟与抖动。

`scx_pandemonium` 是 sched_ext/BPF 调度器思路；ChiRi 是用户态控制器，通过 cpuset 与 `sched_setaffinity` 影响任务可运行 CPU，并另有频率控制。用户态不能直接接管 runnable queue、DSQ、vtime 或执行真正的 work stealing。相关 sched_ext 机制在本文仅作背景记录，不构成当前实现建议；当前继续由 ChiRi 自实现用户态放置策略，以利于适配更多处理器平台。

## 仓内基线

- 放置侧已有能效模型：优先读取 `cpu_capacity`，缺失时回退 SoC 配置；跨簇按满足需求后的成本比较，同簇选负载最低的连续窗口。[energy_model.rs](/home/aibeto/code/ChiRi/src/chiri/energy_model.rs:159) [energy_model::best_placement](/home/aibeto/code/ChiRi/src/chiri/energy_model.rs:401) [placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:8) [placement::decide](/home/aibeto/code/ChiRi/src/chiri/placement.rs:171)
- 放置内核已有甜点门槛、相对收益滞回、最小驻留、反跳冷却、失败退避，以及把本轮已承诺迁移计入后续决策的 ledger。`MIN_DWELL=2s`，失败退避为 4–30s。[placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:17) [placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:24) [placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:33) [placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:35) [placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:83) [placement.rs](/home/aibeto/code/ChiRi/src/chiri/placement.rs:360)
- affinity 侧明确保留 `MIN_MIGRATE_INTERVAL=4s`、`REPIN_DEBOUNCE=8s`、`RETURN_COOLDOWN=16s`，EEM 每轮迁移上限为 4；这些下界不得被新策略缩短或绕过。[affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:150) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:155) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:158) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:206)
- 掩码应用已经考虑 cpuset 可行域与在线核；目标掩码与可行域求交，空交集回滚本步。此前真机日志出现过“写成功但掩码被内核裁剪”的情况，因此必须读回、区分 clipped 与成功，并在失败时退避。[affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:676) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:2734)
- 线程状态已含前台/关键线程、忙闲、迁移、反跳及失败历史，但这是控制状态，不等于行为类别模型。[affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:797)
- eBPF 当前可记每 CPU busy/idle 和线程/进程累计运行时间。`sched_wakeup` 只递增全核累计计数；`sched_switch` 记运行时间，没有逐 TID 唤醒频率、切换次数或 wake-to-run 延迟。[main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:72) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:82) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:86) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:99) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:120) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:135) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:170) [main.rs](/home/aibeto/code/ChiRi/yumi-ebpf/src/main.rs:175)
- `THREAD_RUN_TIME` 线程级利用率是有条件启用的降级路径，按前台 TID 遍历；不是通用的逐任务行为遥测。[cpu_monitor.rs](/home/aibeto/code/ChiRi/src/monitor/cpu_monitor.rs:341) [cpu_monitor.rs](/home/aibeto/code/ChiRi/src/monitor/cpu_monitor.rs:938)
- 频率控制已有独立反馈环：CLG 接受负载事件后决策并写频，事件循环有 1s 超时；FAS/EEM、core_ctl 也会影响负载和可运行域。[cpu_load_governor.rs](/home/aibeto/code/ChiRi/src/chiri/cpu_load_governor.rs:474) [cpu_load_governor.rs](/home/aibeto/code/ChiRi/src/chiri/cpu_load_governor.rs:477) [mod.rs](/home/aibeto/code/ChiRi/src/chiri/mod.rs:2271) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:2639) [mod.rs](/home/aibeto/code/ChiRi/src/chiri/mod.rs:2290)
- 当前性能目标以决策延迟/抖动为主，不是省电。既有 `latency/1` 取证报告规定不减采样、不减字段、不做 A/B，按同 SoC、同 kernel、同 exe 的跨版本同场景分位数与慢样本相关性判断。[决策时延取证埋点.md](/home/aibeto/code/ChiRi/.dsh/docs/2026-11-22-决策时延取证埋点.md:3) [决策时延取证埋点.md](/home/aibeto/code/ChiRi/.dsh/docs/2026-11-22-决策时延取证埋点.md:46)

## 概念适配

| 思路 | 适配判断 | 建议落点 | 主要风险 / 前置条件 |
|---|---|---|---|
| EWMA 行为分类 | 有条件可借鉴 | 先作为 shadow 标签，描述短突发/交互型/持续吞吐等行为；最多做现有规则的输入或 tie-break，不直接决定硬绑核。优先基于逐 TID 的唤醒间隔、切换率、运行时长/方差和可取得时的 wake-to-run 分布。 | 当前缺逐 TID wake/switch/等待时延；聚合到 TGID 会混合 UI、RenderThread、后台工作线程。EWMA 应处理前台换代、线程退出与 map 驱逐，不可把缺样本当低活跃。新增 map 与 tracepoint 工作本身有开销，先以零行为影响方式取证。 |
| R_eff / 拓扑感知 | 原则可借鉴，公式谨慎 | 以设备实际 cache/簇/容量关系构造小型拓扑图；在能效成本与现有负载评分近似相同的候选间，优先局部性更好的核/簇。若简单 cache-domain 邻近度已能表达，应不必引入伪逆。 | R_eff 衡量图上的连接关系，不自然等同于能耗、容量或真实调度延迟。像 SM8550 这种共享 L3 的手机异构簇不能直接套服务器 NUMA 图；拓扑权重来源与 hotplug 更新必须明确。不得压过能效模型、连续窗口及迁移滞回。[06-kernel.md](/home/aibeto/code/ChiRi/agentsdocs/06-kernel.md:7) |
| DSQ 路由 / work stealing | 不可在现有层直接复刻 | 把“让本地工作保持本地、压力时向近邻扩散”当原则，用 affinity 候选排序表达即可。 | ChiRi 不拥有 runnable queue，也不能按 R_eff 从 per-CPU DSQ 窃取任务。用频繁 `sched_setaffinity` 模拟 stealing 会增加 cache/TLB 冷却、写失败和迁移噪声，且绕过现有安全闸。 |
| CoDel / rescue | 思路可转成延迟护栏 | 若目标是交互时延，可从 `sched_wakeup` 到首次 `sched_switch` 形成逐 TID 等待样本，观察 p95/p99、最大等待与慢样本；只有有充分证据时才允许现有决策路径采取有限动作。 | CoDel 管队列 sojourn time；用户态 affinity 不是 DSQ dequeue 控制点。现有 BPF 缺该时延信号，不能把全局 wakeup 数或负载 tick 间隔替代队列等待时间。引入 rescue 若绕过 4s/8s/16s 闸会重现迁移抖动。 |
| Fiedler 特征值倒数 tau | 暂不用于计时器 | 可把谱量作为离线拓扑描述，是否有解释力用现有数据检验。调度时限继续来自测量到的响应分布和显式产品约束。 | `1/λ₂` 是图的谱尺度；除非图边权带有可验证的时间量纲并建立模型校准，不能直接解释为纳秒。将其映射成救援、CoDel、vtime 或 longrun 定时器只是伪精确。CPU 数变化时“自校准”不保证性能目标不变。 |
| 阻尼振荡器调 CoDel target | 目前不采用 | 若未来研究，先只读观测救援压力，不输出在线控制量。 | 已有 CLG/EEM/FAS/core_ctl 多个环分别作用于频率、亲和和核域。振荡器再调延迟 target 形成并行反馈环，会出现相位滞后、互相纠偏和归因困难。[cpu_load_governor.rs](/home/aibeto/code/ChiRi/src/chiri/cpu_load_governor.rs:474) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:2639) [mod.rs](/home/aibeto/code/ChiRi/src/chiri/mod.rs:2271) [mod.rs](/home/aibeto/code/ChiRi/src/chiri/mod.rs:2290) |
| 1Hz MWU / 专家 profile | 目前不在线启用 | 可在历史遥测上做离线策略敏感性分析；保留一个明确的调参所有者和可回退配置。 | 不能用它在线改动 CLG/EEM/FAS 共用的旋钮。所谓“与 BPF oscillator 同步”只解决控制器状态同步，不解决两个控制器的职责重叠。离线分析也不能删改采样、伪装成 A/B。 |
| 持久任务数据库 | 暂缓 | 先让标签由当前窗口特征可解释地产生，并带有限期；确有跨重启稳定收益后，再设计版本、失效时间与清理规则。 | TID/PID 会复用，前台应用和行为会切换；持久化旧分类可能把陈旧画像带入新会话。还需要处理数据量、隐私、模式升级及错误学习回滚。当前 `ThreadState` 有运行期失联清理，不构成跨重启数据库的必要性。[affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:823) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:2482) |
| NUMA / 热插拔 | 以平台公开拓扑为准 | 目标手机优先用运行时 `cpu_capacity`、共享缓存/簇关系和 online mask 描述拓扑；只有设备公开且可验证 NUMA node 时才考虑 NUMA-specific 策略。online 变化时重算候选可行域，所有写入继续与 task cpuset、online 集合求交，写后读回，失败回滚与退避。[energy_model.rs](/home/aibeto/code/ChiRi/src/chiri/energy_model.rs:159) [affinity.rs](/home/aibeto/code/ChiRi/src/chiri/affinity.rs:676) | SoC 描述配置可能不完整或与设备不同；在线核变化期间拓扑图与目标掩码可能过期。不能只从启动时核数推导固定图。 |

## 内核能力背景（仅作机制记录）

仓内源码显示，SM8550 目标树是 Linux 5.15.180，未找到 `kernel/sched/ext.c`，GKI defconfig 有 `CONFIG_BPF_SYSCALL`、`CONFIG_BPF_JIT` 和 `CONFIG_DEBUG_INFO_BTF`，但未见 `CONFIG_SCHED_CLASS_EXT`。[SM8550 Makefile](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8550/Makefile:2) [SM8550 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8550/arch/arm64/configs/gki_defconfig:5) [SM8550 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8550/arch/arm64/configs/gki_defconfig:6) [SM8550 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8550/arch/arm64/configs/gki_defconfig:690)

SM8650 目标树是 Linux 6.1.141，源码有 `kernel/sched/ext.c`，GKI defconfig 有 `CONFIG_SCHED_CLASS_EXT=y`、BPF syscall/JIT 与 `CONFIG_DEBUG_INFO_BTF=y`，说明该内核源码具备 sched_ext 路线条件；这里只记录能力差异，不把它列为当前实施路线。该版本 sched_ext 仅在 BPF scheduler 加载运行时生效；调用 `scx_bpf_switch_all()` 后可接管 NORMAL/BATCH/IDLE/SCHED_EXT，内部错误或 runnable stall 会终止 BPF scheduler 并退回 CFS。[SM8650 Makefile](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/Makefile:2) [SM8650 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/arch/arm64/configs/gki_defconfig:5) [SM8650 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/arch/arm64/configs/gki_defconfig:6) [SM8650 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/arch/arm64/configs/gki_defconfig:11) [SM8650 gki_defconfig](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/arch/arm64/configs/gki_defconfig:742) [SM8650 Kconfig.preempt](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/kernel/Kconfig.preempt:139) [SM8650 Kconfig.preempt](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/kernel/Kconfig.preempt:141) [SM8650 sched-ext.rst](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/Documentation/scheduler/sched-ext.rst:24) [SM8650 sched-ext.rst](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/Documentation/scheduler/sched-ext.rst:27) [SM8650 sched-ext.rst](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/Documentation/scheduler/sched-ext.rst:33) [SM8650 sched-ext.rst](/home/aibeto/code/ChiRi/android_kernel_oneplus_sm8650/Documentation/scheduler/sched-ext.rst:39)

以上仅为源码与 defconfig 事实，不能证明零售镜像配置、设备侧 BTF/struct_ops loader、root/SELinux 权限或 init 生命周期能力。若未来重新评估 sched_ext 路线，再核实 OPLUS/WALT 选核、sched_ext 接管范围与 core_ctl/cpuset 共存；当前不以此作为用户态路线的前置条件。[06-kernel.md](/home/aibeto/code/ChiRi/agentsdocs/06-kernel.md:76) [06-kernel.md](/home/aibeto/code/ChiRi/agentsdocs/06-kernel.md:77) [06-kernel.md](/home/aibeto/code/ChiRi/agentsdocs/06-kernel.md:81)

## 推荐推进顺序

1. **不移植调度器，不改变现有写入策略。** 保留现有 EEM/affinity 的能效模型、同轮 ledger、失败处理、cpuset/online 交集和读回回滚；不缩短迁移闸。
2. **补观察量，不减既有 telemetry。** 评估逐 TID wakeup 次数、switch 次数和 wake-to-first-run 延迟的增量成本、map 驱逐与线程生命周期处理；任何新数据先保持行为无影响，并遵从 `latency/1` 的采样/字段约束。
3. **先做 shadow classifier。** 只记录标签与特征，不参与绑核/频率写入；核对类别稳定性、前台切换重置、缺样本和线程复用边界。按已有 `latency/1` 的 p95/p99 与 `slow_scan/slow_probe` 相关性看它是否解释了目标问题，而非只看 util 或节能估算。
4. **验证局部性是否提供增量信息。** 在现有能效模型之后把简单 cache/簇距离作为平分时的 tie-breaker，与已有连续窗口和实际有效掩码对照；仅在既有日志或模型重放可证明解释力时再考虑 R_eff。不得另开 A/B。
5. **sched_ext 仅作机制记录，不进入当前实现路线。** 当前继续采用 ChiRi 自实现的用户态调度/放置策略，避免依赖 sched_ext、特定内核配置和 BPF 加载权限，以扩大可适配处理器范围；具体机型仍需验证 `cpu_capacity`、cpuset、online mask 与 affinity 写入能力。本节记录的 SM8550/SM8650 内核差异仅供背景参考；若以后重新评估内核路线，再单独核实运行时配置、权限、回退与 vendor scheduler 共存。

## 验收与回退边界

- 观测扩展不得降低已有采样频率、字段数或精度；接受的指标仍是 `latency/1` wake/work 分位数、慢样本归因及跨版本同场景差异，不以 main tick 间隔代替端到端处理时延。
- shadow 阶段不写 affinity/cpuset/sysfs，不改变线程可达 CPU 集合；分类缺失或不稳定时应回到现有规则，而不是推断为 BATCH。
- 后续任何放置试探都不得削弱 `MIN_MIGRATE_INTERVAL=4s`、`REPIN_DEBOUNCE=8s`、`RETURN_COOLDOWN=16s`、每轮迁移预算、cpuset/online 交集、写后读回与失败退避。保留最高频可达性和 Pareto 检查。
- 如某种拓扑信息不存在、掩码被裁剪、热插拔令目标失效或统计 map 不连续，必须可观察、可回滚，不将失败默认为策略收益。

## 上游资料可信度

上游候选：[scx_pandemonium README](https://github.com/sched-ext/scx/blob/main/scheds/rust/scx_pandemonium/README.md)、[docs.rs 5.25.1](https://docs.rs/crate/scx_pandemonium/5.25.1)、[topology.rs 5.25.1](https://docs.rs/crate/scx_pandemonium/5.25.1/source/src/topology.rs)、[v1.1.3 Cargo.toml](https://docs.rs/crate/scx_pandemonium/1.1.3/source/Cargo.toml)、[sched-ext 文档页](https://sched-ext.github.io/scx/src/scx_pandemonium/main.rs.html)、[PR #3516](https://github.com/sched-ext/scx/pull/3516)。本次 GitHub/docs.rs 页面抓取被环境的 SSRF/内网解析保护拒绝；上游细节来自搜索摘要而非页面正文。搜索摘要本身也显示版本口径不一（main README 提到没有 task classifier，v1.1.3 manifest 却描述三档分类；docs.rs 5.25.1 摘要出现 `topology_tau_ns` / `codel_eq_ns`）。因此本文把这些名称视为候选思路，不断言它们在同一版本中如何协作；若后续要逐项复刻，必须以锁定 commit 的源码重新核对。

**最终判断：** 只吸收可迁移的概念，先测清任务等待与行为，再把局部性作为既有能效放置的次级证据。当前继续使用 ChiRi 自实现的用户态调度/放置策略；sched_ext 的实现方式与内核差异仅作记录，不作为实施路线。这样可减少内核依赖并扩大处理器适配范围，但仍须逐平台验证拓扑、cpuset、online mask 与 affinity 能力。Fiedler 派生计时、振荡器、MWU、持久数据库和 per-CPU DSQ 路由目前没有足够证据覆盖其复杂度或与现有控制环的冲突。
