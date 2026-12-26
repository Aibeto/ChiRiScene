## [overview] 项目概述

**ChiRi** 是 Android CPU 智能调度控制系统（Magisk/KernelSU 模块），核心是 Rust 守护进程（二进制 `chiri`）：eBPF 内核探针采集 CPU 调度事件与渲染帧数据，结合 FAS 帧感知调度和 CLG 负载调速器动态调频。另设慢速 AI 调度辅助层（`src/chiri/ai.rs`）：复用现有遥测/负载/FAS 缓存做受限偏置建议与观测日志，不新增采样线程；当前测试版 `shadow_enabled: true`、`control_enabled: true`、`control_targets` 仅开启 `clg_eem`（Tuned/FAS 关闭），进行 CLG-EEM 受限控制观察，并预留 `preference_offset ∈ [-4,+4]` 偏好偏移接口（默认 `0`，无外部调用方）。当前 `ChiRiPluma` 是在 v0.2 人工先验 MLP（`b1/w1/w2` 未变）上，用 70008（SM8550）188,945 条 `ctl=true` 样本校准输出层 `b2` 的 45→8→7 浅层偏置器，仍不是训练得到的真正 AI 模型。

本仓库为 ChiRi（自 imacte/yumi fork，README "Based on imacte/yumi"），调度代码在 `src/chiri/`。`src/scheduler/` 只剩 FAS 引擎（ChiRi 的 fas 模式在用）与 policy 探测工具，Yumi 调度兜底已删除（2026-09-22）：非 ChiRi SoC 不接管 CPU，只跑监控/WebUI/日志。新功能、调优只落 `src/chiri/` 和处理器配置 `module/config/{soc}/`。

- 目标平台：Android 8.0+ / AArch64 / 需要 Root

- 许可证：GPL-3.0-or-later

- 版本：见 `module/module.prop` 与 `Cargo.toml`（需保持同步）

## [tree] 目录结构

```
src/                  # Rust 守护进程主代码
  monitor/            # 监控层：app_detect / fps_monitor / cpu_monitor / screen_detect / telemetry（两套调度共享）
  scheduler/          # FAS 引擎（ChiRi 复用）+ policy 探测工具（Yumi 调度兜底已删，2026-09-22）
    fas/              # FAS 核心：PID 控制器、帧率档位、frame_pipeline
  chiri/              # ChiRi 调度（发展主线；特定 SoC 触发；含 CLG、akmode 明日方舟特调、fas_manager FAS 帧感知调度、touch_detect 触摸升频、affinity 按核亲和/线程迁移、core_ctl 核心在线接管、scheduler.rs 一次性系统调整（cpuidle/IO/cpu_boost/内核 Sched 参数，含 DOWN 停摆的快照与还原））
  chiri/ai.rs         # 慢速 AI 调度辅助层：45→8→7 tanh 微型 MLP、双层安全钳制、内部门控、JSONL 影子日志（默认只在调度主循环内按节拍推理）
  chiri/affinity_blacklist.yaml  # 线程亲和黑名单（编译期嵌入：系统关键进程默认名单 + re: 正则；含 com.example 示例；用户/WebUI 不可改）
  rhine.rs            # 实验室（ChiRi 专属）：rhine-init.yaml 解析、rhine.chr / rhine-back.chr 读写、启用与还原、运行时监听
  common.rs / fas_types.rs / i18n.rs / logger.rs
yumi-ebpf/            # eBPF 探针（bpfel-unknown-none，build-std 编译；独立 workspace，不在根 members；sched_switch + queueBuffer + 遥测计数探针）
xtask/                # 构建脚本（cargo xtask build 完成编译打包 zip）
module/               # Magisk/KernelSU 模块载体（module.prop、customize.sh、service.sh）
  config/             # meta.yaml（可改抬头）+ feature.yaml（调优段）+ rules.yaml + i18n (en.ftl / zh.ftl)；字段说明书在 mdocs/*-example.yaml（不随构建嵌入）；<soc>/ 处理器子目录（meta/feature/soc 三件套齐全，缺一即编译失败；8475/8998/8650/zumapro 各自一份）+ normal/tuned_profiles.yaml、normal/scenemode.yaml、normal/fas.yaml（FAS 白名单）、normal/ai.yaml + normal/ai_model.yaml（慢速 AI 配置与模型，编译期嵌入）、normal/fas/<配置名>.yaml 每应用 FAS 调优（编译期嵌入）；rhine-init.yaml 实验室模式定义（同样只进二进制）
  rhine.chr           # 实验室状态（对外暴露、可手改；空/只有注释 = 未启用）。rhine-back.chr 由 daemon 生成，不随包
webui/                # Svelte 5(runes) + TypeScript + Vite 管理界面（2026-10-15 起 MIUIX 观感 + Material You 动态配色，弃用 ak-ui）；分层 kernel/shell → contract → data → views，theme.ts 按 seed 注入 --md-*/--sig-*，tests/ 为纯逻辑断言（详见 webui/README.md 与 webui/DESIGN.md）
  scripts/fetch-fonts.mjs  # 构建期拉取字体（predev/prebuild 自动执行）：Poppins 拉丁 + Noto Sans SC 中文子集，产物 src/assets/fonts/ 不入库
WebUI-old/            # 重构前 ak-ui 版本留档（2026-10-15 停更，仅供对照）
analyze/              # PC 端 CSV 分析台（analyze/index.html 单文件零依赖 + analyze/fonts/ 按实际用字裁的子集字体），浏览器打开即可看 status.csv 曲线（file:// 下需 `python -m http.server`）
updateInformation/    # 更新.json 与 changelog（changelog.md / HotUpdateInfo.md 现为空文件，是否填充待定 — 台账条目见 07）
.github/workflows/    # CI：Node 24 + Rust nightly + NDK r29；cargo-ndk/bpf-linker 走官方预编译二进制 + rust-cache；提交信息含 "skip ci"（不分大小写）时跳过该次构建；push 变更全落在 docs/agentsdocs/mdocs/.archive/.trae/.cursor/.codebuddy/.workbuddy 时不触发（tag 发布不受 path 过滤影响）；**加速前基线 run #77 总 220s**（分步见 `05-maint.md` 的 CI 取证条），三项加速落地后热命中预期 110~130s
AppOptR/              # 第三方 submodule（线程调整参考实现，锁 commit；内部文件勿移动/改写，否则污染 submodule 工作区）
LittleYouran_CTS_3/   # 第三方 submodule（CPU Turbo Scheduler 二改；feature.yaml Scheduler 段参数的借鉴来源）
devimpbin/            # devimp 日志工作区（AI 协作用，gitignore）：logd_*.tar.gz 导出包（内层 .tar.zst/.tar.lz4/.tar）→ dvrun.py 解包 → 各日期子目录（daemon.log / status.csv / main_*.log / aff_*.log / selfcost_*.log / ai_*.log + analyze/main/aff/status/report 聚合表）；scratch 用完即删，一次性 probe py 不落地
scripts/devimp/       # devimp 分析管道：dvrun.py（一条命令跑完解包+聚合表）、dvextract.py（内容嗅探+tar 校验）、dvlz4.py（纯标准库 LZ4 解压）、dvmain/dvaff/dvstatus.py（分文件解析）、dvcommon.py；另有 scripts/devimp-run.cmd
scripts/devreview.py  # 代码审查辅助（只读）：codediff（改动 diff 剔注释，--staged 看暂存区、--code-only 滤注释行）+ locate（打行号）
```

## [stack] 技术栈

| 层         | 技术                                                                                                                                                       |
| ---------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 守护进程   | Rust (edition 2024, nightly), tokio, aya (eBPF), serde_yaml, inotify, netlink                                                                              |
| eBPF       | aya 框架，`sched_switch` tracepoint + `queueBuffer` uprobe                                                                                                 |
| WebUI      | Svelte 5 (runes), TypeScript, Vite, @material/material-color-utilities 0.4 (Material You 配色), js-yaml, vitest                     |
| WebUI 字体 | 构建期 `scripts/fetch-fonts.mjs` 从 jsdelivr 拉取并子集化：Poppins（拉丁几何）+ Noto Sans SC（中文人文主义），二进制不入库；`subset-font` 仅 devDependency |
| 构建       | cargo xtask build（Rust aarch64-linux-android 交叉编译 + webui npm build + 打包）                                                                          |

## [cmds] 常用命令

```bash
# 完整构建（编译 eBPF + 守护进程 + WebUI 并打包模块 zip）
cargo xtask build

# 仅组装模块目录、不打包 zip（CI 用；目录名按 module.prop 动态命名，GitHub 下载时自动压缩）
cargo xtask build --no-pack

# LTO 档位：full（缺省，等价 cargo 的 fat）/ thin / off
#   本地直接跑 xtask 会在终端询问一次，答案对全部模块（chiri + yumi-ebpf）共用；
#   auto = CI 策略：各模块先 full，失败按模块回退 thin → off（非交互时自动走这条）
cargo xtask build --lto full
cargo xtask build --lto off --no-pack      # 快速迭代可用 off

# 环境变量等价写法（脚本/CI 用；设置后不再询问）
CHIRI_LTO=thin cargo xtask build

# 本地静态检查（验证 chiri crate 本身；需 nightly + aarch64-linux-android target + bpf-linker）
cargo +nightly check -p chiri --target aarch64-linux-android

# 暂存前必做：格式化 + 复检（秒级、不需要 NDK；与 CI 的 Lint (fmt) 门禁同款）
cargo fmt --all && cargo fmt --all --check

# 独立文件 scripts/tests/*.rs 不在 workspace 内，cargo fmt --all 覆盖不到，需单独跑
# 例外：clg_replay.rs 是生成物且被 include_str! 做字面量断言，禁止 rustfmt
rustfmt --edition 2024 scripts/tests/app_mode_activity_regression.rs

# WebUI 开发（无 ksu 时自动装载 src/dev/mock-shell 设备替身）
cd webui && npm install && npm run dev

# WebUI 类型检查（svelte-check --tsgo；tsgo 依赖 @typescript/native 别名，见 02 依赖现状）
cd webui && npm run type-check

# WebUI 纯逻辑断言（契约层与数据层，可脱离真机运行）
cd webui && npm test
```

- 本地 check 需要 nightly + aarch64-linux-android target + bpf-linker：eBPF 编译用 `-Z build-std`（仅 nightly 支持），build.rs 会构建 yumi-ebpf。yumi 是 Android/Linux 专属 crate，别用 Windows host 目标检查（netlink-sys/aya 无法在 Windows 编译）。Windows 下 bpf-linker 为 `bpf-linker.exe`（build.rs 已按 `cfg!(windows)` 兼容）。

- yumi-ebpf 是 no_std/no_main 探针、独立 workspace（根 `Cargo.toml` 的 members 只有 xtask，勿把 yumi-ebpf 加回）：只可用 bpfel 目标检查（`-Z build-std=core`），禁止在带 std 的目标（aarch64-linux-android、Windows host）下编译/检查。探针无法用 std 编译（`unwinding panics are not supported without std`），test 剖面还会与 `#[panic_handler]` 冲突（`duplicate lang item panic_impl`）。根 build.rs 用 `current_dir=yumi-ebpf` 单独构建，IDE（rust-analyzer）在根 workspace 下不检查它。

- 本地开发只做 `cargo check` / WebUI `type-check`；完整产物由 CI（GitHub Actions）生成。不要随意 `cargo build`（需要 NDK 环境），优先静态检查。

- bpf-linker 获取：`build.rs` 的 `ensure_bpf_linker` 依次尝试 PATH 中已有 bpf-linker → OUT_DIR 缓存 → `cargo install bpf-linker`。CI 通过 GitHub API 下载静态链接 LLVM 的预编译二进制（bpf-linker 0.11 依赖 LLVM 21+，源码编译在 ubuntu runner 上不可行；cargo-binstall 也会回退到源码编译）。eBPF release 编译在 build.rs 内用 `CARGO_PROFILE_RELEASE_OPT_LEVEL=2` 局部覆盖（新版 bpf-linker 已移除 `-Oz`/`-Os`，仅支持 `-O0~O3`，workspace 根的 `opt-level="z"` 会导致链接失败）。Windows 兜底：bpf-linker 源码编译依赖 `os::unix` API，Windows 上无法构建，且本地不承担完整产物构建。`ensure_bpf_linker` 在 Windows 无现成 bpf-linker 时返回跳过错误，`build_ebpf` 捕获后经 `write_ebpf_stub()` 回退占位产物（`ebpf_target/bpfel-unknown-none/{debug,release}/yumi-ebpf`，与 `YUMI_SKIP_EBPF=1` 同路径），保证 rust-analyzer 和本地 `cargo check` 不被阻塞。Windows 上若有 `bpf-linker.exe` 仍正常构建 eBPF，CI 行为不变。

- **本机（无 NDK）的验证边界（2026-10-20 实测）**：`cargo check --workspace` 在本机预失败——`build.rs:157` panic `yumi-ebpf 编译失败`，stderr = `error: the -Z flag is only accepted on the nightly channel of Cargo`；需 nightly 或 `YUMI_SKIP_EBPF=1`。**但 `YUMI_SKIP_EBPF=1` 会产出 stub 占位产物**：日志里「✅ 编译成功」可能是 stub 假象，只有「⚠ 跳过 eBPF 编译」才是真相（见 MEMORY 同一口径）。`--target aarch64-linux-android` 也跑不了：本机无 Android NDK，`zstd-sys` / `ring` 的 vendored C 缺 `aarch64-linux-android-clang`。**故本机可做的回归只有**：`cargo fmt --all --check`、`sh -n module/customize.sh`、`rustc --test scripts/tests/*.rs` 三件套，以及纯 Python 的生成器 / 回放脚本。凡「改动涉 Rust 语义」的结论都不能以本机 check 通过为依据。
