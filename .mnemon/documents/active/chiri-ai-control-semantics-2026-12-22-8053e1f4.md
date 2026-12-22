---
id: "8053e1f4-ce0f-4abb-a9c6-b9fef6d2f50e"
title: "ChiRi AI 控制语义加固与影子日志复核（2026-12-22）"
description: "AI EEM 特征改读配置基线防自反馈；EEM 偏置在释放/模式切换/控制门关闭时清零；AI 配置纳入 build.rs 必需清单与 xtask BIN_ONLY；43,226 条影子日志离线核对结果与后续真机/训练边界"
status: "active"
created_at: "2026-12-22T02:13:07.785Z"
updated_at: "2026-12-22T02:13:07.785Z"
content_hash: "5e25bf9f0aedfa3756369a63027448ec9cb66597d7d41590365e1bdb9db32afb"
source_paths:
  - "src/chiri/ai.rs"
  - "src/chiri/affinity.rs"
  - "src/chiri/mod.rs"
  - "build.rs"
  - "xtask/src/main.rs"
  - "module/config/normal/ai.yaml"
  - "module/config/normal/ai_model.yaml"
  - "agentsdocs/02-convention.md"
  - "agentsdocs/03-chiri.md"
  - "agentsdocs/04-hard-lessons.md"
  - "agentsdocs/05-maint.md"
  - "agentsdocs/07-todos.md"
  - ".dsh/docs/2026-12-22-AI控制语义加固.md"
  - ".dsh/docs/2026-12-22-logd_1222-011534-分析.md"
session_ids:
  - "session-01a291d6-f21e-7492-ac95-73f288593217"
memory_body_ids:
  []
---

# ChiRi AI 控制语义加固与影子日志复核（2026-12-22）

## 当前结论

慢速 AI 调度辅助层继续以影子模式运行：`shadow_enabled: true`、`control_enabled: false`，模型仍是人工先验权重 `chiri-ai-v0.2-prior`，不是训练产物。主线 `077142f` 已合入 `feat/ChiRiPluma`；在启用控制前，先修复了两个语义问题并完成配置打包审计。

## 控制语义修复

- **切断 EEM 自反馈**：AI 特征输入改读 `cfg.affinity.eem_hysteresis` 配置基线，不读 `affinity_mgr.effective_eem_hysteresis()`；控制开启后上一拍 AI 偏置不会污染下一拍输入。
- **补齐 EEM 偏置复位**：`AffinityManager` 新增 `clear_ai_eem_hysteresis_delta()`，在 `release_impl()` 清零；调度线程在实际模式切换（含 FAS 延迟退出/回退）、息屏或禁控模式、控制门关闭时清零。EEM 未接管时不下发偏置，`apply()` 关闭 EEM 时也会清除旧偏置。
- **统一控制门判据**：`AiRuntime::control_gate_open_for_mode()` 供 `observe()`、`apply_proposal_if_enabled()` 与调度线程清理共用，避免门控与偏置清理漂移。
- **配置打包**：`normal/ai.yaml`、`normal/ai_model.yaml` 已加入 `build.rs::assert_required_configs()` 与 `xtask` 的 `BIN_ONLY` 列表；源码缺失编译期失败，模块包不保留磁盘副本，运行期解析失败仍 fail-closed。

## 影子日志复核

`logd_1222-011534` 的 5 份 `ai_*.log` 共 43,226 条 JSONL，解析错误 0；全部 schema 2、45 维 `f`、7 维 `y`、`seq` 连续、`ctl=false` 全量，7 个建议值均在 `ai.yaml` 限制内；亮屏间隔 p50 约 1.001s，推理耗时 p99 54µs。限制：旧日志没有真实 FAS 会话，软件温控关闭使 `thermal_cap` 恒为 100，因此不能据此训练或验证全部输出；`klbqm` 的 `reduce -> fas` 滞留与 playback 假告警已由主线 `077142f` 修复，合并后需重新采影子样本。

## 验证与待办

- 本机 `YUMI_SKIP_EBPF=1 cargo test -p chiri --offline`：365 passed / 0 failed / 1 ignored（网络手动项）；`cargo fmt --all`、`git diff --check` 已通过。
- 未部署真机、未训练权重、未启用控制；启用控制须用户明确授权，并先完成同版本影子观察、离线回放/评估与可观测回退定义。
