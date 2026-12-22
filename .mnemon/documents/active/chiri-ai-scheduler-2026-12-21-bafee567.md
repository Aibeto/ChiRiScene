---
id: "bafee567-bb7f-42a9-8d55-22f6820f01bd"
title: "ChiRi 慢速 AI 调度辅助层（2026-12-21 收口）"
description: "schema 2 45→8→7 人工先验 MLP、500ms/1s/5s 节拍、内部总闸与 CLG/Tuned/FAS/EEM 接线；默认影子控制关闭，真机与训练待办"
status: "active"
created_at: "2026-12-20T18:24:04.028Z"
updated_at: "2026-12-20T18:24:04.028Z"
content_hash: "46d91936b1af2bb2b28128ac07aedd16f1c82577aba90e00c743eedba1ee16a5"
source_paths:
  - "src/chiri/ai.rs"
  - "module/config/normal/ai.yaml"
  - "module/config/normal/ai_model.yaml"
  - "src/chiri/mod.rs"
  - "src/chiri/cpu_load_governor.rs"
  - "src/chiri/tuned.rs"
  - "src/chiri/fas_manager.rs"
  - "src/scheduler/fas/controller.rs"
  - "src/scheduler/fas/frame_pipeline.rs"
  - "src/chiri/affinity.rs"
  - "src/logger.rs"
  - "agentsdocs/02-convention.md"
  - "agentsdocs/03-chiri.md"
  - "agentsdocs/04-hard-lessons.md"
  - "agentsdocs/05-maint.md"
  - "agentsdocs/07-todos.md"
  - ".dsh/docs/2026-12-21-AI慢速调度辅助层.md"
session_ids:
  - "session-01a291d6-f21e-7492-ac95-73f288593217"
memory_body_ids:
  []
---

# ChiRi 慢速 AI 调度辅助层（2026-12-21 收口）

## 当前结论
慢速 AI 调度辅助层已完成模型加载、影子观测、受限建议与 CLG/Tuned/FAS/EEM 的接线能力，代码提交为 `719a480` 与 `14bf59b`。当前仍是**影子优先**：`module/config/normal/ai.yaml` 保持 `shadow_enabled: true`、`control_enabled: false`，不实际接管、不写 sysfs；开关只能重新构建，不走 `meta.yaml` 热重载。

## 运行契约
- 模型：`module/config/normal/ai_model.yaml` 的 `chiri-ai-v0.2-prior`，schema 2，45 维归一化特征 → 8 个 tanh 隐单元 → 7 个 tanh 输出；当前是人工先验，不是训练产物。schema/维度/特征名/输出名/形状/有限性任一不符即 fail-closed。
- 节拍：控制能力开启亮屏 500ms；仅影子亮屏 1s；息屏 5s。复用 `scheduler_ipc` 现有遥测/逐核负载/热/FAS/EEM 缓存，不新增采样线程；AI deadline 纳入 `recv_timeout`。
- 特征与历史：覆盖屏幕/温度/热 cap/PSI/GPU/放电功率、分簇 util、控制器状态、FAS 指标、EEM/activity、迁移量、有效模式参数、模式 one-hot、EMA 历史；Package/模式切换清历史；仅 `charge_state=="discharging"` 使用电池功率。
- 输出与接线：7 个受限偏置分别落到 CLG（up/headroom/steady-decay）、Tuned（headroom 含 per-cluster/steady-decay）、FAS（有效 floor/温度阈值）、EEM（迁移滞回）。各消费者二次钳制；**不改 `perf_ceil`**；CLG 保持 ≥0.05 up/down 间隔；FAS `temp_threshold=0` 强制温度偏置 0，load-only 与帧反馈 floor 同源；EEM 滞回只做基线 ±0.10 偏移；CLG/Tuned 新接管与重载清零偏置。
- 总闸与锁定：只由 `AiRuntime` 内部 + `halted` + `screen_on` + 模式推导，外部不能传 bool 绕过；`apply_proposal_if_enabled()` 再校验；`vector/frozen/contingency/babel/down/doze/scenemode` 一律拒绝，保留 DOWN、息屏、热保护与模式锁定。
- 观测：仅 `diag_active()` 写 `devimp/ai_<MMDD-HHmmss>.log`（JSONL schema 2，键 `v/ts/seq/model/in/f/y/p/ctl/us`）；`f` 为实际特征，`y` 为原始 tanh，`p` 为受限建议，`ctl` 默认 false 不代表落地。与 `devimp/` 共用 20 份/256MB 清理。特征顺序或归一化改动必须递增 `SCHEMA_VERSION` 并同步模型、02/03/05 文档。

## 验证与待办
- 2026-12-21 本机 `YUMI_SKIP_EBPF=1 cargo test -p chiri --offline`：359 passed / 1 ignored（网络手动项）；覆盖模型校验、钳制、充放电过滤、历史换代、总闸、禁控模式、CLG Worker、FAS 双路径 floor、JSONL 和 500ms 节拍。
- 真机未验：需核对启动日志、`ai_*.log` schema 2、亮屏 1s/息屏 5s、`ctl=false`、消费者偏置为 0 且无 AI 引发 sysfs 写；覆盖热/FAS/充电/息屏/DOWN。
- 控制启用前必须先有同版本影子数据、离线回放/训练、可观测触发条件与字段级回退，并取得用户明确授权；禁止同版本并行/交错 A/B。
- 打包审计待办：`ai.yaml`/`ai_model.yaml` 已编译期嵌入且运行时不读磁盘，但未加入 `xtask` 的 `BIN_ONLY` 删除列表或 `build.rs` 必需清单。
