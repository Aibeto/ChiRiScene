# 白银之城 FAS 日志复核与调优

日期：2026-12-14  
日志包：`devimpbin/logd_1214-194212.tar`  
设备与版本：PHB110 / sm8550 / Android 16 / ChiRiScene #6（versionCode 60000）

## 取证

- `dvrun.py` 全阶段成功；单批次、45 列日志，覆盖约 4.93 小时。
- 白银之城有 9,919 条 FAS app tick，`status.csv` 中 FAS 共 17,514 行，FPS 非空 16,892 行。
- 白银之城放电样本 9,641，均值 5.61 W；电池温度均值 36.5°C，CPU 温度均值 68.9°C；整段 `thermal_cap_pct=100`。这些功耗与温度读数不能单独证明调度异常。
- `daemon.log` 中记录到 964 次档位切换，包含 30↔45、45↔60 与 30↔60；“原生档识别生效”156 次。多段在识别稳定 30/45 FPS 后又回升，随后再次降档，说明低性能启发式升档可能造成不必要的 gear 往返。
- 帧源静默有短时记录，后续可恢复；现有材料没有逐帧 UI 卡顿时间轴，不能把静默或 gear 次数直接等同用户可感知卡顿。
- `/proc/sys/kernel/sched_migration_cost_ns` 与 `sched_nr_migrate` 均不存在，FAS 的 `migration_cost_ns: 400000` 下发无效。

## 改动

- 新增 per-app `allow_low_perf_upgrade`。未设置时保持旧行为；设为 `false` 时只屏蔽依赖低性能值和当前稳定帧率的两条启发式升档捷径，保留基于更高帧率证据的正常升档。
- 白银之城保留 30/45/60 FPS 候选档，并关闭该启发式升档，避免用有限日志把游戏档位硬锁为单一帧率。
- 从白银之城规则移除在这台设备不存在的 `migration_cost_ns`。

## 验证与边界

- 新增单测确认：稳定 30 FPS 不触发低性能启发式升档；检测到 45 FPS 时仍可升至下一档。
- `YUMI_SKIP_EBPF=1 cargo check -p chiri` 通过。
- 五个离线回归套件通过：energy_model 41、affinity_cpuset 19、app_mode_activity 11、clg_tuning 5、diag_slice 7。
- 当前日志来自改动前的 versionCode 60000，只能支持本次诊断，不能证明新配置已在设备运行或减少了切档。需后续单版本设备日志观察切档分布与 FPS；不做并行/交错 A/B。

## 订正（2026-12-14）

`silvercity.yaml` 是按应用加载、由所有匹配设备共用的规则，不是 PHB110 专属配置。单台设备的 964 次档位切换与 sysfs 节点缺失，不能支持将升档策略和 `migration_cost_ns` 改动推广到所有白银之城用户。因此已撤回上述两项规则改动及其专用代码；保留为 PHB110 侧诊断线索，待跨设备证据或设备级覆盖机制后再处理。
