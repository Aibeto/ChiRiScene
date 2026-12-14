# Activity / window 焦点查询复用

## 现象与范围

`devimpbin/logd_1214-135900.tar` 的 13 个 SM8550 / PHB110 会话中，daemon 日志出现 149 次 `Activity 采样失败`，文案为 `window query cancelled or timed out`。现有日志不能区分主动取消与 800ms 超时。源码里全局 `ActivitySampler` 单独执行 `dumpsys -t 1 window`；FAS 窗口探针也执行相同焦点查询，再执行 `dumpsys -t 1 window windows`。

## 改动

窗口探针现在记录第一段焦点输出完成的 `Instant`，并将焦点键与采样时刻一并发布。Activity 采样器准备查询时，只有在焦点键属于请求包、采样时间晚于它自己的上次查询、且观测年龄不超过 1 秒时复用该结果；复用时把节流基准记在实际采样时刻。其余情况仍运行原 `dumpsys -t 1 window`。

窗口可见性仍使用两条原始 dumpsys 命令，各自保留 800ms 超时；换包、空焦点、过期样本和查询失败仍沿用原路径。本改动是机会式复用，实际节省量取决于两路采样时间是否重叠。

## 验证与后续

- `cargo fmt --all --check` 通过。
- Android 目标 `cargo check -p chiri --target aarch64-linux-android --offline` 通过，设置 NDK r24 的 API 26 clang，并以 `YUMI_SKIP_EBPF=1` 跳过本机 eBPF 交叉构建。
- `cargo test -p chiri --bin chiri --offline -- --test-threads=1`：342 passed、0 failed、1 ignored。新增测试覆盖同包、更新鲜、1 秒内样本复用，以及旧样本、其他包拒绝复用。
- 第一次并行运行全量单测时，两个 `diag_latency` 时间边界测试失败；单独重跑该测试组 4 项全通过，串行全量 342 项全通过。
- 五套仓库离线回归全通过：energy 41、affinity 19、app mode/activity 11、CLG tuning 5、diag slice 7。脚本原先仍断言 `up_rate_limit_ticks=4`、`scene_mode_delay_secs=3000`、每 16 个候选让出；这些值与当前配置及 `07-todos.md` 已记录的 3、120 秒、256 个候选不符，已同步测试断言，没有改运行配置。

目标设备仍需用同版本、同场景 `latency/1` 检查 `probe` count / p95 与 `slow_probe`，并确认 Activity 和窗口可见性结果保持一致。白银之城与卡拉彼丘仍等待下一轮测试结果。
