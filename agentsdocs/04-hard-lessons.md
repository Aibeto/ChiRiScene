## [hard] 硬性约束

- 不修改 CI 构建流程（`.github/workflows/build.yml`），除非明确要求。

- eBPF 程序目标为 `bpfel-unknown-none`，改动需确保 CI 环境交叉编译通过。

- 保持 KernelSU/Magisk 模块规范兼容（`module/` 目录结构、`service.sh` 启动流程）。

- Yumi 调度兜底已删除（2026-09-22，用户指令）：`src/scheduler/` 只剩 FAS 引擎与 policy 探测工具（`config.rs` / `cpu_load_governor.rs` / `scheduler.rs` / mod.rs 的 thread/cfgwatch/ipc 接线均已移除），非 ChiRi SoC 不接管 CPU、只跑监控/WebUI/日志。共享层（`src/monitor/`、`main.rs`）的 `is_chiri_soc()` 分支保留作「仅监控模式」（非 ChiRi 采样 200ms 口径不变）。`yumi-ebpf`、`YUMI_SKIP_EBPF`、设备形态 `'yumi'` 是刻意保留名，勿当残留清理。

- 不允许在未经许可的情况下主动创建git提交

- **越权提交事故（2026-10-07）**：提交 `61f50f6` 一次纳入 52 个文件、规模 `+10766/-751`；随后 CI 修复提交 `a2ce07a` 被用户明确判定为越权，已用 `git reset --soft HEAD~1` 撤销并 unstage，HEAD 回到 `18e181a`，修复仍留在工作区。修完只能汇报，提交/推送等改历史操作必须另获明确授权。本机 git 全局身份未配置，获准提交时须显式传 `git -c user.name=13812773784 -c user.email=tc.aibeto@outlook.com`；fish 不支持 heredoc，长提交信息走 `git commit -F <file>`。

- 所有任务除例外外都需要调用 /token-efficient-coding 这个SKILL，如果找不到这个SKILL则终止任务并提示

- **永不再新增 A/B 测试（2026-09-28 用户定，长期口径）**：判据只有三类——「**逻辑必然 + 模型折算 + 功能回归观察**」。**观察**＝同版本、同场景、不并行对照、不控制变量，只记录现象与指标；**对照实验**＝并行或交错对比两个版本/两个配置、以差值做判据——一律不做（"关/开某配置比功耗"属对照实验）。替代手段：离线重放（把日志帧当输入重跑决策）、模型折算、构造性自检。

- **慢速 AI 当前阶段（2026-12-23 日志零偏校准后仍为 CLG-EEM 受限控制观察）**：测试版 `normal/ai.yaml` 可开启 `control_enabled: true`，但 `control_targets` 只能先启用 `clg_eem: true`（`tuned: false`、`fas: false`）；`clg_eem` 仅在 CLG governor active 时同时下发 CLG/EEM 偏置，Tuned/FAS 不接收偏置。`chiri-ai-v0.3-calibrated` 只是用真机日志校准了 `v0.2-prior` 的输出层 `b2`（消除整体性能偏向、保留状态排序），`b1/w1/w2` 仍是人工先验、**不是训练产物，当前仍不等同于真正意义上的 AI 模型**；不得把日志校准或控制试点表述为「训练模型」「已验证控制效果」或「功耗收益」。偏好偏移 `preference_offset`（`[-4,+4]`）默认 `0`，只作为策略层接口，不改变这一事实。扩展 Tuned/FAS、启用新训练权重或改变目标白名单必须重新获得用户明确要求；开启/修改必须重新构建，不能靠 `meta.yaml` 热重载或运行时注入绕过。回退 = `control_enabled: false` 重新构建。
- **AI 安全边界不得拆掉**：控制总闸必须只由 `AiRuntime` 内部配置/状态推导，禁止外部布尔参数或旁路 setter 绕过；必须继续拒绝 `vector`/`frozen`/`contingency`/`babel`/`down`/`doze`/`scenemode`，保留 DOWN/息屏/热保护/模式锁定语义。AI 只能输出受限偏置，绝不改 `perf_ceil`、不直接写 sysfs、不新增采样线程；消费者第二层钳制（CLG 滞回间隔、Tuned per-cluster、FAS floor/温度开关、EEM 滞回）不得移除。**偏好偏移 `preference_offset` 只是策略层建议映射**：必须钳在 `[-4,+4]`，`0` 与旧映射逐位一致，`±4` 仍在 `limits`/消费者硬钳制内；不得借它绕过控制门、目标白名单或改 `perf_ceil`。**AI 特征不得读取自己的控制输出**：EEM 输入取配置基线而非含偏置的 effective；EEM 偏置在 release、模式切换、息屏/禁控与控制门关闭时清零。特征顺序/归一化变化必须递增 `SCHEMA_VERSION` 并同步模型与文档，不同 schema 的日志禁止混训或混比。

- **能效策略 R1（2026-09-28 起）**：只有 SceneMode（息屏轴）允许不到最高频；其他任何模式（含特调 playback / akmode、reduce、兜底机型）都必须**实质上具备到达硬件最高频的能力**。
- **能效策略 R2**：所有天花板一律拆除，省电改由「门槛 + 严格升频审批 + 稳态下探」承担。`perf_ceil < 1.0`、`headroom < 1.0`、抬高 `scaling_min_freq` 都算天花板；FAS 的 `min = max = 目标档` 是机制本身（`perf_ceil` 默认 1.0），不算天花板。
- **能效策略 R4**：总目标是**降低功耗**；每条改动都必须能回答「它省了哪部分功耗」。
- **能效策略 R5**：**判据 = 帕累托前沿**。建议必须说明把工作点移向前沿的哪一段，成立条件只有「同等总算力下总功耗下移」或「同等功耗下总算力上移」；单核峰值能效排序、整机均值、单场景实测差都不是判据。前沿也是调度内核目标函数：CLG 选点、affinity 放置、FAS 档位与特调下探统一以「等算力下总功耗最小」为准绳。
- **能效策略 R6**：任何新增放置/迁移动作都必须过现有三道时间闸，且不得绕过或改小：`MIN_MIGRATE_INTERVAL` 4s、`REPIN_DEBOUNCE` 8s、`RETURN_COOLDOWN` 16s。任何新增门槛必须成对给出「进入/退出」阈值，阈值跨度至少为一个频档的等效 util 差；现成范例为 `FG_BUSY_UTIL_PCT` 30 / `FG_BUSY_RELEASE_UTIL_PCT` 15、`LITTLE_HIGH_WATER` 0.70 / `KEY_BIND_RELEASE_WATER` 0.50、`DEMOTE_UTIL_PCT` 5 + `DEMOTE_STREAK` 3。
- **能效策略 R7**：reduce/default/boost 是同一条帕累托前沿上的取点策略，不是三组无关参数；模式差异只能靠①取点（目标档/目标簇）②到达速度（升频审批、下探步长、滞回带宽）③降权（uclamp）表达，**不许封顶**。临界点前用交叠带平滑切换：以 default 为基准，reduce ×0.5、default ×1、boost ×2，单位 = 需求百分比；需求下降沿必须对称操作（提前纳入更省的一侧、把待离簇降级为待撤）。流畅度是第一约束，省电是目标函数。
- **改动回退三项（缺一不排期）**：上线前必须同时写清①可观测的触发条件（掉帧、首帧/启动时长、绑定变化率、功耗分位等，不得写「变卡了」「不跟手」）；②配置项/字段级可逆动作；③回退后留档位置。三者缺一即视为未定义回退。
- **生产前阻塞项：uclamp 天花板口径须签字**：建议裁定组级 uclamp 允许——现有 `top_app_uclamp_max_pct 85` / `background_uclamp_max_pct 35` 依赖此条，组级钳制不阻止任何模式或整簇达到最高频，FAS 激活期也会放开 top-app 到 100；线程级从严——per-task `max` 会让该任务永远到不了最高频，只允许明确的后台/批处理线程使用，且退出即还原。若 R1 也覆盖任务级钳制，则计划第 3 节 A1/A2/A9 与 3.3 的线程级 uclamp 全部作废；**未签字前 3.3 的线程级通道不得实现**。

- **暂存（git add）前必须先查格式并格式化（2026-10-16 用户定，长期口径）**：`cargo fmt --all` 后再 `cargo fmt --all --check` 确认干净，才允许暂存。CI 的 `Lint (fmt)` 是**秒级前置门禁**（跑在重下载/编译之前），格式漂移会直接红掉整套构建。独立文件（`scripts/tests/*.rs`）不在 workspace 内、`cargo fmt --all` **覆盖不到**，改到它们要单独 `rustfmt --edition 2024 <file>`。
  - **例外：`scripts/tests/clg_replay.rs` 不要 rustfmt**——它是 `scripts/devimp/replay_clg.py` 的生成物，且 `clg_tuning_regression.rs` 用 `include_str!("clg_replay.rs")` 对它做**子串字面量断言**（`assert_eq!(saturated_freq, hw_max` 等）。rustfmt 会把这些断言拆成多行，断言随即失效（2026-10-16 实测踩到：`saturation_selfcheck_must_not_be_weakened` 由 pass 转 FAILED）。要改它应改生成器 `replay_clg.py`。
  - 判断顺序：格式问题先用 `cargo fmt --all --check` 定位（秒级、无需 NDK）；只有它干净后才值得怀疑编译/clippy。CI 的 clippy 步未加 `-D warnings`，存量**警告**不会让 CI 失败；但 **deny-by-default** 的 lint（如 `clippy::panicking_overflow_checks`）会直接报 error 让该步红掉（2026-10-18 实测：测试里的 `assert!(!(until + 1 < until))` 触发该 lint），别只看「没加 `-D warnings`」就断定 clippy 不会失败。

- **CI 工具链钉版本（2026-10-18 用户定，2026-10-23 补订正）**：`build.yml` 的 Setup Rust Toolchain 用显式 `toolchain: nightly-2026-10-12`（1.101.0-nightly，commit `080cc2714`，与本机验证版本一致）。浮动 nightly 会让 rustfmt/clippy 规则随日期漂移，出现「本地绿、CI 红」；遇到 lint 结论不一致先对齐 pin，再判断代码问题。**`with:` 不可省**：`dtolnay/rust-toolchain` 是 composite action，内部只读 `inputs.toolchain`，**不会**解析仓库根的 `rust-toolchain.toml`（该输入还是 `required: true`，GitHub 不代校验，留空即在首步 `'toolchain' is a required input` 失败——`14ad555` 以「action 缺省读文件」为由删掉 `with:` 后，CI 在第二步就红）。`targets` / `components` 也必须在 action 里显式给：显式工具链名安装时不会套用文件里的这两项，漏写 = 少装 `rust-src`/`clippy`/`rustfmt`/`aarch64-linux-android`。**xtask 一侧已不设 env**：`14ad555` 同批删除了 `Run xtask build` 的 `CHIRI_RUSTUP_TOOLCHAIN`，xtask 不再用 `cargo +<spec>`（`+` 优先级高于 `rust-toolchain.toml`，两者不同会让两编译器共用 `target/` 报 E0514），本机由文件统一决定。升级口径 = 同步改两处（`build.yml` 的 `with.toolchain` + 仓库根 `rust-toolchain.toml` 的 `channel`，两处必须同值）→ 本机同版本跑 `cargo fmt --all --check` + `cargo check --workspace --all-targets --target aarch64-linux-android` + `cargo clippy --workspace --all-targets --target aarch64-linux-android --no-deps` → 再提交。`Lint (fmt)` 与 `Lint (check + clippy)` 两步全部保留（fmt 仅 1s；check 是 CI 里唯一编译测试目标的步骤，别删）。

- **host `cargo test` 只允许临时门控 bionic 符号（2026-10-18）**：host target 会在 `src/monitor/screen_detect.rs:366` 因 bionic 符号无法编译；为跑测试可临时加 `#[cfg(target_os = "android")]`，跑完立即用 `git checkout` 还原。该改动只是本机测试垫片，**不可当作可提交修复**。

- **沙箱新增 Cargo 依赖必须改用临时工作区缓存（2026-10-18）**：`~/.cargo` 在 workspace-write 沙箱内只读；先执行 `CARGO_HOME=$PWD/.cargohome cargo fetch`，后续 cargo 命令沿用同一前缀。`.cargohome/` 用完删除、不得提交；正常可写的用户环境不需要此绕行。

- **编译侧体积优化已到顶（2026-11-22 实测，勿重评）**：`strip=true` / `opt-level="z"` / `lto="fat"` / `codegen-units=1` / `-Z build-std`（std 以 bitcode 参与 fat LTO）全部已在位；**段级 GC 实测 0 B**（加 `-Z function-sections=yes` 与同链对照构建，二进制 6,125,792 B、`.text` 0x264ac8、`.rodata` 0x1fdb68 逐段相同——rustc 本就默认传 `-Wl,--gc-sections`，fat LTO 已在 IR 层删除死代码）；**zstd `default-features = false` 实测 0 B**（`cc` 的 `-ffunction-sections` + `--gc-sections` 早已丢弃 legacy 解码器与 zdict 训练器）。ICF 因函数地址相等性风险、`--no-eh-frame-hdr` 因削弱崩溃栈、panic=abort 因摧毁 `catch_unwind` 自愈，均不做；`-march` 受 28 个 SoC 限制不可抬。**体积杠杆只在打包侧**（本地 zip 走 XZ preset 6，−19.5%），完整数据见 `.dsh/docs/2026-11-22-构建打包体积优化.md`。踩坑：`RUSTFLAGS` 会下发给 build.rs 的 eBPF 子构建，带 `-C link-arg` 会被 bpf-linker 以 `unexpected argument '-W'` 拒收。

- **已定案不做（勿重评，2026-10-01 / 2026-10-20 归档）**：① `app_detect.rs` 刻意不做「内容未变则复用 cmdline」的短路——冷启动期间 pid 先入组、exec 后 cmdline 才可读，缓存会漏检这类前台切换（源码内已注明）；② U3 cpu_monitor 侧、A5b、panic=abort、换 hasher/parking_lot、热路径值缓存、事件化否决四项（cgroup.events poll / PSI / thermal uevent / timerfd 全量合并）、换语言与双进程拆分。以上均在评估后否决，只有新证据推翻理由时才重开，**不要当漏项重复提出**。

## [lessons] 经验教训

- **数字必须分三类标注（2026-10-11）**：①确定性事实（源码行为 / 常量 / 行号 / 日志串）；②可复现统计（必须给出脚本与执行目录，并能从仓库根重跑得到同一数字）；③模型外推（只表达区间与方向，不冒充实测）。事故例：修订区间时只重算上界，仍保留下界 `0.93`，而完整公式结果应为 `1.38`，随后还写了与公式自相矛盾的「修正说明」；改任一边界都要整式重算、交叉核对。

- **用户明确提出的目标不得被 AI 自选评估口径否决（2026-10-11）**：评估结论负面时仍须保留条目、附上意见并把决定权交回用户。曾把用户要求的「取消二段式息屏」当待裁决项自行删掉，后续只能恢复完整方案。

- **取消叠加式参数设计应删叠加，而不是换底层（2026-10-11）**：换底层会连带引入与目标无关的参数差异，使结果不再只回答「是否叠加」。

- **口径澄清只能用既有词并说明关系，不得另造词（2026-10-11）**：曾造出在 `src/`、`module/`、`agentsdocs/` 均零命中的「浅压档 / 深压档」，最终全文撤回；应直接沿用仓库已有的 `doze` / `scenemode` 并解释二者关系。
- 含 `std::ops::Range<usize>` 字段的结构体别 `derive(Copy)`：CI（`-Z build-std` + nightly）编译 `common::CoreGroupRanges` 时报 E0204（字段不实现 Copy），即便标准库中 `Range<usize>` 实现了 Copy。按值 move 或显式 `clone()` 即可，用 `#[derive(Debug, Clone)]` 够了，不要加 Copy。

- 日志文件被删不能崩：`src/logger.rs` 用自实现 `SelfHealingAppender`（替换 log4rs `RollingFileAppender`），每次写入按路径 `create+append` 重新打开，`daemon.log` 被外部删除会自动重建；循环轮转与锁上锁全程 `Result`/剥除 poison，绝不 `unwrap`。别改回 log4rs 滚动追加器。

- FAS 帧投喂必须全量：fps_monitor 的 `latest_frametime()` 单条投喂会把 100ms 窗口内 6 帧（60fps）丢 5 帧，所有「帧数」常数（confirm/cooldown/decay 阈值、freq_hold_frames）的时间尺度被拉长 ~6 倍，PID/防抖/jank 全面钝化（平均帧↓、1%Low 崩塌）；且无新帧时同一条陈旧 delta 被重复投喂，静态 UI 上一条 heavy 帧 ~1s 即可刷出假 loading（perf 钳 0.60~0.70，纯 UI 卡顿）。现按 ProbeState.pending 队列逐帧 try_send 全量投喂，通道满时丢弃（EMA 可容忍，绝不阻塞 fps_probe）。

- FAS governor 快照/恢复只能由 `GovernorGuard` 单写：`activate` 先快照各 policy 原 governor 再切 performance，`deactivate` 先恢复频率再由 `governor.release()` 还原。`PolicyController` / `policy_mgmt` 不得再保存第二份 `orig_governor`、重读或重写 governor——在 Guard 已切档后取快照会拿到假 `performance`，双写者还会互相覆盖并让 performance 泄漏到后续 CLG/akmode/系统调频。否则用户会看到「FAS 用一次之后功耗不降」。

- **raw foreground 是探针输入，不是 FAS 激活资格**：`app_detect` 的 raw 值是未过滤 cgroup 首候选，可被 systemui/IME 等干扰；四个 FAS 激活入口只能校验过滤后的前台快照、FAS ready、owner 身份/starttime 与冷却。1222 包的合法 `reduce -> fas` 曾因 raw 比较在调度器侧全程未激活。raw 只留给窗口焦点核验，不能再拿来做激活前门。

- **原生档锁不能被弱证据绕过，帧静默不能清档位记忆**：原生档识别后必须同时看到长短窗都真正接近下一档才允许普通升档（5fps 回滞）；`native_gear_lock`、降档退避和升档冷却属于游戏会话，500ms 帧静默、open-loop 恢复、反馈暂停/恢复都不得清除，只在换游戏/重建会话/档位表变化时归零。高刷目标的降档阈值按 `max(10, 15% target)` 放大，避免 90fps 实际 80–85fps 时在 80fps 边界与 75fps 零回滞往返。降档加速增益不足 0.005 不启动，日志 P 值保留三位小数；否则低性能启发式会让 30/45/60 档反复翻转，或出现 `P 1.00 -> 0.90` / `0.90 -> 0.90` 的“抢救”噪声。

- **热路径省分配不得改变采样语义**：逐线程 stat 必须读 `/proc/<tid>/task/<tid>/stat`；Linux 的 `/proc/<tid>/stat` 对非主线程返回线程组累计 CPU 时间与进程 starttime，会把整个进程的用量复制到每个线程（170710 中 B 站 337 个线程同为 69–71%、KLBQM 443 个线程同为 100%），污染 `@S` util、EEM/亲和决策和 TID 复用身份核验。`sample_one_tid` 用栈上 NUL 路径走 libc `open/read/close` 时仍须保留 comm 中括号与空格、UTF-8 失败语义和超长回退，不改变采样频率、线程集与字段；`snapshot_procs` 复用 `scratch HashMap` 必须每帧交换并清空，保留全部 TGID 与基线差分。不得用截断、减字段或降采样换性能；收益仍需真机 `selfcost` 与延迟分位验证。

- **未确认游戏内可选档位时不要删 FAS 候选档**：1221/1222 日志里 KLBQM 的 60/75 目标没有稳定命中对应 FPS（60 目标实际约 46–49、75 目标约 70–74），但只能证明这两段不是稳定原生档，不能证明游戏没有 60/75 设置。先修控制回滞、锁存与状态清理语义；确需删档必须由用户提供游戏内可选档位清单，不能按日志中的瞬时目标直接删 `fps_gears` / `target_fps`。

- **FPS 静默告警只属于 FAS 帧反馈探针**：播放态旁路本来在静态页/暂停时无帧，不能报成「FAS 转开环」。`check_frame_silent` 必须检查活跃状态的 `source.frame_feedback`；普通 FAS 探针挂载后零事件仍须告警。

- **帧反馈 generation 与窗口焦点 generation 必须分离**：`FrameSource.generation` 负责拒绝旧帧事件，反馈暂停/恢复会 bump；窗口探针的 `WindowRequest.generation` 必须用只在新建实例/同包 PID 替换时递增的 `focus_generation`。`reconcile_fas_focus` 也不得在 warmup/stale 时抢先暂停反馈，否则每次刚拿到的 Focused 证据都会因 generation 变更失效，同一 PID 反复 detach/attach、预热永远归零并制造 open-loop。只有最终 Focused/LoadOnly/Grace 决策才能切换反馈。

- **异步窗口探针不能把首个 None 当失焦**：即使分离了 generation，反馈切换/同会话返回清掉 `confirmed_focus` 与探针，会让异步 `dumpsys` 尚未返回时的 `evidence=None` 立即判 `Grace`，再在回包后恢复，形成「暂停→摘 uprobe→重挂→预热归零」循环（1222-233948 / 70006-ai：34 次挂载，KLBQM 单 PID 激活同秒两次、退出或截图返回后 4 秒内四次）。会话缓存只绑定 `(package,pid,focus_generation)`，可在过滤前台仍为 owner 时容忍 raw foreground 的瞬态变化；新焦点会话只播种一次 5s 启动宽限（已有同会话确认即使过期也不重播），过滤前台失去 owner 立即清缓存，过期仍走 `Grace`。不要在 `fast_same`、反馈切换或同会话 `ModeChange`/`PackageSwitch` 中 invalidate 窗口证据。

- **降档后的重入必须有独立回滞**：`60→45` 若因帧窗抖动未命中原生识别，`native_gear_lock` 为空，普通升档与两条低 perf 启发式会在约 50fps 时把 45 重新抬回 60；即使命中 native 锁，旧 `avg >= next-10` 也会被瞬时 111fps 骗过。所有刚从 `next` 降下来的档位（60s 退避窗内）都用 `strong_reentry`：长/短窗同时 ≥ `next-5`，并跳过两条低 perf 升档启发式；只保留真实显著超帧 `overshoot > 1.35` 的快车道。不能按瞬时峰值或单窗口均值重入。

- **warmup 是启动预热，不是帧反馈静默**：`uses_load_control()` 含 12 帧预热是控制语义（预热期仍按负载调频），但把它直接用于 `fas-loop-open` 与开环通知，会让每次 FAS 激活瞬间出现「帧反馈静默/进入开环」假告警并污染 10s 持续通知计时。日志与通知只看 `frame_feedback_silent()`：反馈显式关闭，或 reset/最近有效帧超过 500ms 无新帧；预热等待首批帧的前 500ms 不算静默。

- **分析产物不等于 `/tmp` 临时文件（2026-12-22）**：`devimpbin/<tag>/` 是解包与探针结果，必须保留；用户允许清理的是 `/tmp` 或自己明确创建的临时探针文件。曾误删 `devimpbin/1221-021905/`，随后从原始 tar 重建。清理前先确认路径与生成来源，不能按“本轮生成”一刀切删除。

- FasManager 复用路径不显式 reset_runtime（其为 pub(super) 引擎内部方法）：依赖引擎 app_switch_gap 语义——去激活时已 clear_game，复活后首个真实帧的帧间隔跨越失前台时长、必然超过 app_switch_gap_ms，引擎 handle_early_exit 内部自动 reset_runtime 并落 app_switch_resume_perf；手动补 reset 反而破坏该语义。

- 看门狗崩溃自愈 + 进程模型：`service.sh`（开机）/`action.sh`（手动启动）用 `setsid sh -c ... &`（setsid 不可用时回退 `nohup sh -c ... &`）拉起统一定义的看门狗循环，启动时把自己 PID 写入 `logs/watchdog.pid`。**两个分支都必须 `&` 后台化**——setsid 前台执行会阻塞拉起脚本直到 daemon 退出（看门狗 while 循环存活期永不返回，action.sh 卡在 stopped 之后、"daemon restarted." 打不出来的根因），且脚本退出时向作业补 `disown` 防 SIGHUP。循环内 `"$DAEMON"` 在前台运行，进程以任何方式结束（正常退出 / panic 展开退出 / 被信号杀）都会返回并重启；仅当存在卸载标记 `$MODDIR/.uninstalling`（`uninstall.sh` 开头 touch）或主进程二进制被删时才 `break` 退出。**崩溃退避（2026-09-15）**：每轮用 `date +%s` 量 daemon 存活时长，退出用时 <60s 判为异常短命（启动即崩），sleep 按 3→10→30→60s 递增封顶，活过 60s 或 `date` 不可用时回到 3s——此前固定 `sleep 3` 在启动即崩时会形成重启风暴（日志/IO 放大）。**daemon 侧哪些失败能触发看门狗重拉**（2026-09-15 核查）：main 线程 panic、monitor_core panic（main 末尾 `join().unwrap()` 把 panic 带进 main）、chiri 调度线程连续 panic >`SCHEDULER_IPC_RESTART_MAX`(5) 次后的 `exit(1)`、日志门限 `exit(0)` 都终止进程；**监控子线程**（screen/config/pid/fps/cpu/telemetry，经 `monitor/mod.rs::spawn_guarded` 派生）panic 后落盘并 `exit(1)`——此前它们是游离线程，panic 只死线程、进程照活，看门狗永远感知不到（fps 死后 FAS 无帧、CLG 超时退回原生调频）；正常返回（通道关闭等）不受 spawn_guarded 影响。仍未覆盖的是「daemon 硬挂（死锁/死循环）」：看门狗只监控进程存活，无存活超时探测。旧写法 `"$1" || exit 0` 在 yumi 崩溃（返回非 0）时会直接让看门狗退出、无法自愈，禁止复用。`service.sh` 开头的清理必须先按 `logs/watchdog.pid` kill 旧看门狗再 `killall chiri`（脚本被重新执行——模块热更新/管理器重载——时只 killall 会留下旧看门狗，3s 后与新看门狗各拉起一个 daemon，形成双实例并行写两份 devimp/status 日志）；`action.sh` 已有同口径清理。

- **热更新必须先杀看门狗再复制二进制，且复制结果必须显式校验**：`customize.sh` 热更新只 killall chiri 不杀看门狗时，看门狗的 3s 周期复活可落在 killall 与 `cp` 之间的窗口——`cp` 覆盖**运行中的可执行文件**会 `ETXTBSY` 失败，且 `cp -r ... 2>/dev/null` 把它静默吞掉：模块目录残留旧版本，热更新后手动重启调度（action.sh 拉的是 live 目录的二进制）仍跑旧版，直到重启设备被 KSU 的 `modules_update` 覆盖才固化。修复四件套：① 复制前按 `logs/watchdog.pid` 杀旧看门狗；② killall 统一 `-9` 并轮询确认 daemon 退出（pidof，≤5s，D 状态进程对 SIGKILL 也要等 IO 返回）；③ `core/bin/chiri` 单独 `cp` 并校验退出码，失败恢复配置备份、重启旧版服务保持调度连续并明确告知；④ **`MODDIR` 赋值后必须 `export`**——安装器环境可能已把 MODDIR 导出为 staging（modules_update），仅局部赋值子进程看不到，service.sh 的 `[ -z "$MODDIR" ]` 会继承错位路径（看门狗从 staging 拉起 daemon、日志/pidfile/锁写入 staging，KSU 清理后调度静默死亡）。顺带修正 `chmod 755 "$MODDIR/yumi"` 的错误路径（二进制在 `core/bin/chiri`）。**热更新路径（成功与失败）都必须以 `exit 1` 结束**——exit 0 会让 KSU 把模块归为「待更新」，重启前 Action/WebUI 全部禁用（脚本 MSG_HOT_UPDATE_HINT 注明的预期行为）。

- WebUI「关闭调度」而非重启：`contract/daemon.ts::stopScheduler` 先按 `logs/watchdog.pid` kill 掉看门狗（防止其把主进程再拉起），再 `killall -9 yumi`（缺失时回退 pkill），实现彻底停止调度；恢复需点击模块 Action（`action.sh` 手动启动）或重启设备。不要在 ksu.exec 里用 `nohup ... &` 后台拉起——`ksu.exec` 返回会清理执行 shell 的进程组，直接拉起会被一并杀掉；要启动调度一律调用模块自身的 service.sh/action.sh（内含 `nohup`，且 disable_boost 幂等）。

- 模块热更新必须 `exit 1` 收尾：customize.sh 的热更新分支把新文件直接 cp 进已安装模块目录 `/data/adb/modules/chiri` 并重启服务后，必须轮询确认 daemon（`pidof`/`pgrep yumi`，最多 \~6s）存活，然后无条件 `exit 1` 按报错退出。若 `return 0` 让安装器继续"完整安装"，会再覆盖一遍模块目录并写 update 标记，管理器随即识别为"模块更新"提示重启、隐藏 WebUI/Action；`exit 1` 使安装器按失败中止（清理暂存目录、不碰已热替换的目录），管理器不感知更新。管理器显示"安装失败"是预期行为，脚本内已双语提示；服务未启动时同样 exit 1 并提示重启设备走完整安装。

- 没有要求或引用的情况下默认视所有log和csv分析文件都是过时的、错误的、具有误导性的，不能参考或用于分析。但是如果引用或指出了需要参考文件夹则需要查看里面的所有文件，无论你认为有没有必要。

- **暂停功能用 `// [PAUSED]` 注释入口/触发点而非删除**：需求方明确「功能以后大概率还要加回来」时适用（实例：息屏节电 doze + scenemode，2026-09 暂停后同日恢复，恢复 = grep "PAUSED" 解开标记块）。变量声明随触发点一并注释、调用点实参保留恒值以防扩散改动；若需求变为「完全移除」（如 FAS 息屏省电），则删除代码并同步清理 i18n key 与文档，不留注释残骸。

- **shell 命令读文件前必须守卫**：`wc -c < 缺失文件`（或任何 `< file`）的输入重定向错误由 shell 直接打到 stderr——命令上的 `2>/dev/null` 覆盖不到，真机 mksh 会把整条命令判为失败（实例：导出进度轮询把「产物尚未生成」误报成「查询导出进度失败」）。统一写法：`[ -f path ] && …` 守卫再读，变量给初值 0；WebUI 侧对「非零退出但输出可用」宽容处理。

- **写 sysfs 但不属于任何 governor 的调用面必须自己接停摆语义（2026-09-20）**：DOWN 的释放清单只能回收「被某个对象持有快照」的接管（CLG/特调/FAS/fast_lock/affinity/core_ctl/scenemode），而 `CpuScheduler::apply_system_tweaks` 这类「一次性下发后就没人管」的系统调整（cpuidle governor、IO 调度器、`cpu_boost` 输入升频、内核 `Sched` 参数）不在任何快照链里 —— 曾被 `config_watcher` 在停摆期反复重放、启动时也先于 DOWN 判定下发，表现就是「开了 DOWN，调度仍在被改」。判定方式：新增任何 sysfs 写入前先问「它被谁的 release 收拾？」——答不上来就自己接 `crate::down::is_down()` 门控 + 快照/还原。另：跨线程的下发/还原要共用一把互斥闸并在闸内**复查**标志，只在外面判一次会留下竞争窗口。

- **整文件覆盖（Write）前必须确认目标不是已跟踪文件**：本轮为嵌 WebUI 资产直接整文件重写了已有 `build.rs`，丢掉 eBPF 构建与 `assert_required_configs` 断言——cargo check 静默通过（ebpf 占位产物已存在、断言消失不会报错），靠 diff 审查才抓回。写整文件前先 `git status` 该路径 / 读原文件；向既有文件加功能一律局部 Edit。cargo/类型检查通过 ≠ 构建脚本语义完整。

- **「field is never read」当 bug 查，别当冗余直接删（2026-09-22）**：`fast.rs` 的 `LockedPolicy.target` 报 never read，真相是 `tick()` 防篡改重写误用了 `hw_max`——frozen（锁最低频）每 5 秒被拉回最高频，功能等于没有。之前的审查两轮都只看到字段存在就放行了。字段「写了没人读」和「读的地方读错了对象」在警告里长得一样：先找这个字段的赋值语义本该被谁消费、那个消费方实际读的是不是另一个字段，再决定是删字段还是修消费方。

- **口径类改动必须代码表达式与文档双向核对（2026-09-18）**：功耗采样门槛 `sample_ok` 的表达式与文档/记忆口径写反并存续 17 轮——记忆把错误表达式当口径记录。沉淀口径时同一句话拿代码算一遍；发现矛盾以代码为准并同步修文档。「存在 ≠ 有效」这类语义也勿过度解读（用户纠正过）。

- **normalize 会静默抬参数**：headroom clamp 下限曾是 1.0，任何 <1 的收紧值（如 0.95）被 normalize 静默抬回 1.0，省电方向参数等于失效且无告警（2026-09-20 放宽到 (0.5, 2.0)）；同理热压制豁免档 `free_above` 被 normalize 抬到与 soft_perf_cap 相等 → 压制带为空、cap=85 时段零压制（2026-09-23 修复：normalize 对「过低或相等」统一抬到 soft_perf_cap+0.10）。新增 normalize 约束时先想清楚「合法的省电方向值」会不会被它吃掉。

- **is_fast_lock 六入口收敛（2026-09-22）**：`is_fast_lock(mode)` 必须覆盖 vector|frozen 全集，六个接管入口（启动/亮屏/ModeChange/ConfigReload/DOWN 退出/panic 自愈）漏一个就静默失效——曾漏 ConfigReload 分支（`== "vector"` 没算 frozen），配置热重载即 fast_lock.release()。核对手段：`git grep '== "vector"' src` 应为空。

- **锁频写序**：升频先写 max 后写 min、降频先写 min 后写 max——反序出现 min>max 被内核拒绝、写失败后状态静默失效（frozen 接管首拍踩过：它把 min 与 max 一起锁到硬件最低频，必须走降频写序 min 先于 max；同一拍若按升频写序先写 max，min 仍停在原值 → min>max 被拒 → 状态不前移 → 永久静默失效且零报错）。

- **写频滞回三断链（2026-09-24，全部 cargo check 通过仍错）**：① 死区吞写 × hold 用精确比较 → 假 down 循环（hold 改用死区比较，`deadzone_band()` 是唯一换算点，对称假 up 同修）；② CLG up 判定加 1e-6 epsilon（α≤0.5 慢升时 1 ulp 舍入停滞 → 假 up 无限累加）；③ last_failed 悬挂：write_freq 值去重早退路径要补清失败标记。cargo/类型检查通过 ≠ 行为等价，浮点比较与早退路径要单独过一遍。

- **组绑定释放臂必须覆盖压力窗口外（2026-09-24/25）**：新增任何组绑定触发条件时，同步检查「触发条件消失后」的释放侧兜底——Busy 绑定回落曾被 key_pressure 门控在 promote 路径内，压力一落线程带收窄掩码滞留 95 分钟（详见 03 亲和小节）。

- **有副作用的读不能挂高频采样（2026-09-22）**：每秒读 Adreno gpuclk/devfreq cur_freq 会唤醒低功耗态 GPU，playback 实测 +47% 功耗（1.76→2.59W），CPU cpufreq 读取则廉价。定位手法：调参没变而功耗涨 → 涨的只能是新加的东西（控制变量）。

- **Rust 块注释里写 sysfs 通配路径会吃掉注释配对（2026-09-26）**：路径中的 `/*` `*/` 与块注释定界符冲突（screen_detect.rs 实例），注释里的通配路径要改写成不含 `/*` 的形式。

- **meta 新字段漏同步 = 配置死循环（2026-09-22）**：`MetaYamlFile`（deny_unknown_fields）缺新字段时，WebUI 写入该键 → 该键判非法 → sync_meta_snapshot 把它整行删除（其余设置保留，不再被抹）→ 界面每次写入都被改回、循环往复。同步点清单见 02「新增字段要同步」，漏一处即此后果。

- **devimp main_ 的 batt_i 整数化高估仅适用于轻载 / 旧包（2026-09-24，2026-10-01 限定）**：旧包值域仅 0–3 时，「`batt_i==0` 严格排除」会误删过半轻载样本、使 P_avg 系统性高估（aweme 3.35 vs 真值 2.14W），该场景下功耗一律以 status.csv 的 charge+batt_power_w 为准。**此结论在当前 8550/PHB110 已不成立**：`customize.sh` 探测到 `bcc_parms` 后会置 `oplus_chg: true`，把模板 divisor 从 1000000 改为 **1000**（节点报 mV/mA），`dvpower [8]` 与 status.csv 实测几乎相等；引用「系统性高估」前必须先确认仍是旧包 / 轻载整数化口径。

- **PowerShell 管道陷阱（2026-09-17）**：svelte-check 等命令输出经 `2>&1` 变对象数组，直接管道 Select-String 会漏——先存变量再筛（`$o = & node ... 2>&1; $o | Select-String ...`）。

- **js-yaml 5.x 无 default 导出**（只有命名导出 `load`），且须卸载 `@types/js-yaml`（v4 的 `export =` 会掩盖 default 导入类型错误）。

- **CSS 覆盖三坑**：别靠「写在后面」覆盖前文规则（同权重后者胜，要用后代选择器提权重）；类选择器自带 `display` 时会压过 UA 的 `[hidden]` → 显式写 `.xxx[hidden]{display:none}`；原生 `<select>` 自绘弹层不吃继承色，`option` 也要显式背景+文字色（深色页白底白字）。

- **ak-ui 深坑（2026-09-18/19 实测）**：`--ak-progress-signal/value` 默认值声明在 `.ak-progress` 根元素上，裸用 track/fill 取不到 signal 变量 → background invalid → 进度条透明（两次「修宽度」无效的真根因）；独立页面（analyze/）应 import tokens.css 自建样式，别拼组件类。走查用 agent-browser 时 `wait --load networkidle` 因 Vite HMR 长连接永不完成——固定等待 + eval 读 DOM。[**已随 2026-10-15 WebUI 重构失效**：ak-ui 已弃用，旧版留档 `WebUI-old/`；同类教训在新栈的对应物是「原子类被引用但未定义会静默无样式」——重构后实测 `u-mono`/`u-btn--danger`/`u-btn--block`/`u-card--flat` 四个类被 8 个文件引用却无定义，`svelte-check` 不会报错，必须靠 `grep` 交叉核对「引用的 class」与「app.css 定义的 class」。]

- **git 尾注与历史改写（2026-09-26 实录）**：commit message 尾注 `Co-authored-by:` 会被 GitHub 解析计入 Contributors（本地 shortlog/log --author 查不到）；`git filter-branch --msg-filter` 改写后**全部 commit hash 作废**（tree/parent/作者/日期不变），其他克隆需重 clone 或 reset --hard，dependabot 旧链等其自行 rebase。

- **A/B 纪律（2026-09-22/24，历史条目 → 已被 2026-09-28 口径取代）**：原条目预设"要做 A/B"，现**禁止新增 A/B**（见 `[hard]` 首条）。仍有效的是"**采集态自身开销不可忽略**"，但**原始口径必须改**：那是 8745 上 `tgtop` 的**负载占比**（待机 logd 17.44% / launcher 15.82% / 游戏 9%；8550 另有一处 launcher 19.9%），**不是功耗占比**——"视频 ~14%"在仓库里**查无出处**，属转述漂移，**勿再引用**。正确说法：带采集采到的功耗含采集开销，**跨 dev_record 状态不可比**。实测写口量级：devimp 20–28 kB/s（其中 aff 的每秒 `@S` 帧占 88%），logd 侧仅 ~0.13 kB/s；devimp 无 charge 列只能 `batt_i<0` 滤充电，不滤 39W 快充直接进均值；跨批次（不同日/固件/机型）数据不可比。

- **文档里的数字必须从常量定义核对**，不能凭印象写（CLG_STALE_MAX 实为 5s，初稿误写 30s；TUNED_COOLDOWN=300s 已核）。

- **未提交的工作区改动（尤其注释掉的代码）可能是用户重构中间态（2026-09-16）**：报错指向用户正在编辑的文件时只报告、不动手；顺手修之前区分「我改的/工作区已有的」，评估 ≠ 批准开工。

- **子代理派工必须跨供应商混合路由（2026-10-17）**：同供应商 + 同模型不是独立失败，而是共因故障；一次异常会让整批代理一起中断。并行派工一律分散供应商与模型，不能用增加同路由代理数量冒充冗余。

- **子代理中断后的验收不能止于「能编译」（2026-10-17）**：半截改动可能留下未声明字段或声明后未消费、新字段未进构造 / reset / 实际分支、只 push 从不消费、函数定义后从未调用、失败路径反而多写一次 sysfs、以及未用 import 等症状。收口须逐项核对构造与复位、生产与消费、调用点、失败副作用次数和清理路径；编译通过不等于语义完整。

- **子代理会顺手重排无关行（2026-09-28，一次会话内实际发生两次）**：让它改 A，它把整份文件的注释重新缩进/重排 → `core_ctl` / `cpu_load_governor` / `tuned` / `common` / `fps_monitor` 合计约 250 行**只差空白**的假改动，把真实改动的 diff 淹没。派工必须写明「只改必要行、禁止格式化与重排无关行」；收工时用 `git diff` 与 `git diff -w` 的 numstat 对比做验收（两者不一致即有空白噪声）。还原办法：按「只差空白取 HEAD、实质改动取工作区」逐行合并（忽略空白比对），**不要**用 `git checkout` / `git restore` 批量回滚——会误伤用户 WIP，且该做法已被明确拒绝一次（见 `.codebuddy/memory/feedback_fix_scope.md`）。前置条件：动手前先确认这批文件在本次会话开始时与 HEAD 一致（否则 HEAD 内容不可作为还原基线）。
