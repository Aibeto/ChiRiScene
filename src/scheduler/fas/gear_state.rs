//! gear_state.rs: [decision] [gear]

use std::time::{Duration, Instant};

use log::{debug, info, warn};

use crate::fluent_args;
use crate::i18n::t_with_args;

use super::FasController;
use super::pid::scale_frames;

/// 降档退避计数的时间衰减窗口：距上次降档超过该时长即视为新一轮降档，计数归 1
/// 没有时间衰减时 `min(4)` 会让一次抖动期的 16 倍冷却（≈24s）咬住后续孤立降档
const DOWNGRADE_BACKOFF_RESET: Duration = Duration::from_secs(60);

/// 升档后最短驻留帧数（快升慢降的「慢降」半边）：升档后未住满该帧数不允许降档
/// 驻留期给新档位 PID/dampen 收敛时间，短谷被吸收；深谷仍由原生档识别与极端卡顿路径兜底
const DOWNGRADE_MIN_DWELL_FRAMES: u32 = 120;

/// 升档落点 perf 的上限：`(new_fps / 144)` 在高帧率档超出本值即被截断，即升档瞬间的 perf 落点
/// 调低 = 升档后从更低处起步（稳态由 PID decay 收敛），突发卡顿仍由 pid_jank 紧急跳频抬回
const MIN_UPGRADE_PERF_CEIL: f32 = 0.62;
/// 降档触发：长窗均值低于当前目标至少 10fps 才认为掉档；高刷目标再按比例放大死区，
/// 避免 90fps 正常落在 80–85fps 时被 80fps 边界误判成掉到 75fps。
const DOWNGRADE_TRIGGER_GAP_FPS: f32 = 10.0;
const DOWNGRADE_TRIGGER_RATIO: f32 = 0.15;
/// 短窗恢复确认/原生档退出：要求接近当前目标 5fps 内，避免在 -10fps 边界来回翻转。
const RECOVERY_HYSTERESIS_FPS: f32 = 5.0;
/// 降档加速至少要带来可观察的 perf 增量；否则只启动一次不改变写频的 boost 周期。
const MIN_DOWNGRADE_BOOST_GAIN: f32 = 0.005;

// [decision]

pub(super) enum GearDecision {
    Hold,
    Upgrade { target: f32, perf: f32, dampen: u32 },
    Downgrade { target: f32, perf: f32, dampen: u32 },
}

impl FasController {
    fn downgrade_trigger_gap(&self, target_fps: f32) -> f32 {
        DOWNGRADE_TRIGGER_GAP_FPS.max(target_fps * DOWNGRADE_TRIGGER_RATIO)
    }

    /// 刚从该档降下来且仍在退避窗口内：再次升回该档必须拿到更强帧率证据，
    /// 不允许低 perf 启发式在约 50fps 时把 45 档反复抬回 60 档。
    fn recently_downgraded_from(&self, gear: f32) -> bool {
        self.last_downgrade_at
            .is_some_and(|at| at.elapsed() < DOWNGRADE_BACKOFF_RESET)
            && (self.last_downgrade_from_fps - gear).abs() < 1.0
    }

    pub(super) fn detect_native_gear(&self, avg_fps: f32) -> Option<f32> {
        // [silent-return] 两处 None 提前返回与一次空匹配都是静默失效：调用方（evaluate_gear 降档段）
        // 拿到 None 就退回常规确认流，与「帧率正常不需降档」在 status.csv 上同形；每帧调用，故门控 debug
        let count = self.fps_window.count();
        let stddev = self.fps_window.stddev();
        // FAPS 零掉帧：原生档降档需要完整窗口且更严格的稳定性/贴近度，避免把性能不足误认成游戏原生低档
        let min_count = if self.cfg.faps { 120 } else { 20 };
        let jitter_ratio = if self.cfg.faps { 0.08 } else { 0.10 };
        let match_gap = if self.cfg.faps { 4.0 } else { 8.0 };
        if count < min_count {
            if log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-native-gear-skip-samples",
                        &fluent_args!(
                            "count" => count.to_string(),
                            "need" => min_count.to_string(),
                            "avg" => format!("{:.1}", avg_fps)
                        )
                    )
                );
            }
            return None;
        }
        if avg_fps > 5.0 && stddev < avg_fps * jitter_ratio {
            let hit =
                self.fps_gears.iter().rev().copied().find(|&g| {
                    g < self.current_target_fps - 0.5 && (avg_fps - g).abs() < match_gap
                });
            // [silent-return] 样本与抖动都达标却没有档位落在 ±8fps 内：既判不出原生档也无常规降档依据
            // 这种「差一点命中」最易被误判成降档链路失效，故单独落一条
            if hit.is_none() && log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-native-gear-no-match",
                        &fluent_args!(
                            "avg" => format!("{:.1}", avg_fps),
                            "stddev" => format!("{:.1}", stddev),
                            "target" => format!("{:.0}", self.current_target_fps)
                        )
                    )
                );
            }
            hit
        } else {
            if log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-native-gear-skip-jitter",
                        &fluent_args!(
                            "avg" => format!("{:.1}", avg_fps),
                            "stddev" => format!("{:.1}", stddev),
                            "limit" => format!("{:.1}", avg_fps * jitter_ratio)
                        )
                    )
                );
            }
            None
        }
    }

    fn record_downgrade_backoff(&mut self, from_fps: f32, to_fps: f32) {
        let same_gear = (from_fps - self.last_downgrade_from_fps).abs() < 1.0;
        let fresh_round = self
            .last_downgrade_at
            .map(|t| t.elapsed() >= DOWNGRADE_BACKOFF_RESET)
            .unwrap_or(true);
        if same_gear && !fresh_round {
            self.consecutive_downgrade_count += 1;
        } else {
            self.consecutive_downgrade_count = 1;
        }
        self.last_downgrade_from_fps = from_fps;
        self.last_downgrade_at = Some(Instant::now());
        self.stable_gear_frames = 0;
        let backoff = 1u32 << self.consecutive_downgrade_count.min(4);
        // Scale in the destination gear so cooldown wall time stays consistent across FPS targets.
        self.upgrade_cooldown =
            scale_frames(self.cfg.upgrade_cooldown_after_downgrade * backoff, to_fps);
    }

    pub(super) fn do_gear_switch(&mut self, new_fps: f32, perf: f32, dampen: u32) {
        let old = self.current_target_fps;
        // 离开原生档时解除锁定；原生档识别本身先写入锁定值，随后以同一目标调用本函数，因此会保留。
        if self
            .native_gear_lock
            .is_some_and(|locked| (locked - new_fps).abs() >= 0.5)
        {
            self.native_gear_lock = None;
        }
        self.current_target_fps = new_fps;
        self.refresh_cached_values();
        self.upgrade_confirm_frames = 0;
        self.downgrade_confirm_frames = 0;
        self.ema_actual_ms = 0.0;
        self.pid.reset();
        self.fps_window.clear();
        let final_perf = if new_fps > old {
            let min_upgrade_perf = (new_fps / 144.0).clamp(0.45, MIN_UPGRADE_PERF_CEIL);
            perf.max(min_upgrade_perf)
        } else {
            let max_downgrade_perf = (new_fps / 144.0 + 0.30).clamp(0.45, 0.75);
            perf.min(max_downgrade_perf)
        };
        self.perf_index = final_perf;
        self.gear_dampen_frames = dampen;
        // 快升慢降：升档进入降档驻留期（按档位缩放，墙钟约 2s），降档/平切不驻留
        self.downgrade_dwell_frames = if new_fps > old {
            scale_frames(DOWNGRADE_MIN_DWELL_FRAMES, new_fps)
        } else {
            0
        };
        self.downgrade_boost_active = false;
        self.downgrade_boost_remaining = 0;
        self.floor_stuck_frames = 0;
        // 齿轮切换是重大状态变更，重置 util 偏移让 PID 从零适应新档位
        self.target_fps_offset = 0.0;
        self.util_sample_timer = std::time::Instant::now();
        // 齿轮切换后清除 jank 保护，新档位有自己的 perf 基线
        self.post_jank_perf_floor = 0.0;
        self.post_jank_guard_frames = 0;
        info!(
            "{}",
            t_with_args(
                "fas-gear-switch",
                &fluent_args!(
                    "old" => format!("{:.0}", old),
                    "new" => format!("{:.0}", new_fps),
                    "perf" => format!("{:.2}", final_perf)
                )
            )
        );
    }

    // [gear]
    // Phase 3: 齿轮决策

    pub(super) fn evaluate_gear(&mut self, avg_fps: f32, recent30: f32) -> GearDecision {
        let tfps = self.current_target_fps;
        let downgrade_gap = self.downgrade_trigger_gap(tfps);
        let native_locked = self
            .native_gear_lock
            .is_some_and(|locked| (locked - tfps).abs() < 0.5);

        // ── 升档判断 ──
        if let Some(next) = self.next_gear() {
            let overshoot = if tfps > 1.0 { avg_fps / tfps } else { 1.0 };

            if overshoot > 1.35
                && self.fps_window.count() >= 15
                && recent30 > tfps * 1.2
                && (self.cfg.faps || self.perf_index < 0.45)
                && !self.downgrade_boost_active
            {
                let ref_fps = self.fps_window.recent_mean(15).max(avg_fps);
                let best = self
                    .fps_gears
                    .iter()
                    .copied()
                    .filter(|&g| g <= ref_fps + 15.0 && g > tfps + 0.5)
                    .reduce(f32::max)
                    .unwrap_or(next);
                self.stable_gear_frames = 0;
                return GearDecision::Upgrade {
                    target: best,
                    perf: 0.60,
                    dampen: scale_frames(30, best),
                };
            }

            if self.upgrade_cooldown == 0 {
                let confirm = scale_frames(self.cfg.upgrade_confirm_frames, tfps);
                // 低 perf 升档只允许跨一个中间档（60→90、90→120）；禁止 60→120/144 这类
                // 无帧率证据的两档跳跃。游戏锁 60 时曾因这两条路径反复 60↔120（3 秒级），
                // 只提高目标与频率，并不会让游戏多产帧。
                let modest_gap = next - tfps <= 30.0;
                // 原生档已确认时，必须同时看到长/短窗都真正接近下一档才允许退出；
                // 否则 45fps 原生锁会在 50fps 噪声边界上反复 45↔60。
                let recently_downgraded = self.recently_downgraded_from(next);
                let strong_reentry = native_locked || recently_downgraded;
                let normal_upgrade_ready = if strong_reentry {
                    recent30 >= next - RECOVERY_HYSTERESIS_FPS
                        && avg_fps >= next - RECOVERY_HYSTERESIS_FPS
                } else {
                    recent30 >= next - DOWNGRADE_TRIGGER_GAP_FPS && avg_fps >= tfps * 0.9
                };
                if normal_upgrade_ready && self.fps_window.count() >= 60 {
                    self.upgrade_confirm_frames += 1;
                    self.downgrade_confirm_frames = 0;
                    if self.upgrade_confirm_frames >= confirm {
                        self.stable_gear_frames = 0;
                        return GearDecision::Upgrade {
                            target: next,
                            perf: self.perf_index,
                            dampen: scale_frames(self.cfg.gear_dampen_frames, next),
                        };
                    }
                } else if !self.cfg.faps
                    && !strong_reentry
                    && modest_gap
                    && avg_fps >= tfps - 5.0
                    && self.perf_index < 0.50
                    && self.fps_window.count() >= 90
                    && !self.downgrade_boost_active
                {
                    self.upgrade_confirm_frames += 1;
                    if self.upgrade_confirm_frames >= confirm * 2 {
                        return GearDecision::Upgrade {
                            target: next,
                            perf: (self.perf_index + 0.15).min(0.65),
                            dampen: scale_frames(self.cfg.gear_dampen_frames, next),
                        };
                    }
                // 低 perf 稳帧升档路径：打破「频率被压住 → 帧率上不去 → 升不了档」死锁
                // perf 低说明频率有余量，稳帧跑满当前目标即使 recent30 未达 next-10 也给机会；门槛 0.40
                } else if !self.cfg.faps
                    && !strong_reentry
                    && modest_gap
                    && avg_fps >= tfps - 2.0
                    && self.perf_index < 0.40
                    && self.fps_window.count() >= 90
                    && self.fps_window.stddev() < tfps * 0.08
                    && !self.downgrade_boost_active
                {
                    self.upgrade_confirm_frames += 2;
                    self.downgrade_confirm_frames = 0;
                    if self.upgrade_confirm_frames >= confirm {
                        self.stable_gear_frames = 0;
                        info!(
                            "{}",
                            t_with_args(
                                "fas-low-perf-upgrade",
                                &fluent_args!(
                                    "perf" => format!("{:.2}", self.perf_index),
                                    "avg" => format!("{:.1}", avg_fps),
                                    "stddev" => format!("{:.1}", self.fps_window.stddev()),
                                    "fps" => format!("{:.0}", next)
                                )
                            )
                        );
                        return GearDecision::Upgrade {
                            target: next,
                            perf: (self.perf_index + 0.20).min(0.65),
                            dampen: scale_frames(self.cfg.gear_dampen_frames, next),
                        };
                    }
                } else {
                    self.upgrade_confirm_frames = self.upgrade_confirm_frames.saturating_sub(3);
                }
            } else {
                self.upgrade_confirm_frames = 0;
            }
        } else {
            self.upgrade_confirm_frames = 0;
        }

        // ── 降档判断 ──
        if let Some(prev) = self.prev_gear() {
            // 快升慢降契约：驻留检查不得放在原生档识别与极端卡顿两条兜底之前
            // 驻留门只挡「慢降」常规确认流与 boost 抢救，驻留期内四条路径均可达，深谷不会被吞掉
            if self.post_loading_downgrade_guard > 0 {
                self.downgrade_confirm_frames = 0;
                self.cancel_boost();
            } else if avg_fps < self.current_target_fps - downgrade_gap {
                // 原生档位识别优先于极端卡顿判定：游戏自己锁在低档（窗口均值贴住该档、标准差小）直接降目标档
                // 判据须与 `detect_native_gear` 自身要求（`|avg - g| < 8`、stddev < 10%）自洽，否则该支不可达
                if let Some(native) = self.detect_native_gear(avg_fps) {
                    self.native_gear_lock = Some(native);
                    // [silent-rewrite] 原生档识别改写降档落点：不经验证计数直接降到游戏自锁档
                    // 与常规确认降档在 status.csv 上同形，事后无法回溯降档依据
                    warn!(
                        "{}",
                        t_with_args(
                            "fas-native-gear-detected",
                            &fluent_args!(
                                "avg" => format!("{:.1}", avg_fps),
                                "from" => format!("{:.0}", self.current_target_fps),
                                "to" => format!("{:.0}", native),
                                "stddev" => format!("{:.1}", self.fps_window.stddev())
                            )
                        )
                    );
                    self.record_downgrade_backoff(tfps, native);
                    return GearDecision::Downgrade {
                        target: native,
                        perf: 0.55,
                        dampen: scale_frames(30, native),
                    };
                }
                // FAPS：性能不足不降目标档，只保留上面的原生档识别；后续由 PID/Jank 立即抬频保帧
                if self.cfg.faps {
                    self.cancel_boost();
                    self.downgrade_confirm_frames = 0;
                    return GearDecision::Hold;
                }
                let is_extreme = avg_fps < tfps * 0.40
                    && self.fps_window.count() >= 10
                    && self.fps_window.stddev() < avg_fps.max(1.0) * 0.25;

                if is_extreme {
                    self.cancel_boost();
                    self.downgrade_confirm_frames += 1;
                    // [silent-rewrite] 极端卡顿判定改写降档节奏：绕过常规 boost/确认流直接累加计数（快车道）
                    // 只在卡顿段起始帧（计数 0→1）落一行，避免整段每帧刷屏
                    if self.downgrade_confirm_frames == 1 {
                        warn!(
                            "{}",
                            t_with_args(
                                "fas-extreme-jank-fasttrack",
                                &fluent_args!(
                                    "avg" => format!("{:.1}", avg_fps),
                                    "target" => format!("{:.0}", tfps),
                                    "stddev" => format!("{:.1}", self.fps_window.stddev())
                                )
                            )
                        );
                    }
                // 取消阈值与升档判据同源：进入本分支前提是长窗 `avg < tfps - 10.0`，短窗 `recent30` 也回到
                // `tfps - 5.0` 以上才说明短窗恢复，留出 5fps 回滞防边界抖动
                } else if recent30 >= tfps - RECOVERY_HYSTERESIS_FPS {
                    self.cancel_boost();
                    self.downgrade_confirm_frames = 0;
                } else if self.downgrade_dwell_frames > 0 {
                    // [silent-defer] 驻留期暂缓普通降档：升档后给新档位 PID/dampen 收敛时间，短谷被驻留吸收
                    // 外层已保证确实压住降档门槛；dwell>0 时 boost 必为 false，cancel 为幂等防御；每帧路径故门控 debug
                    if log::log_enabled!(log::Level::Debug) {
                        debug!(
                            "{}",
                            t_with_args(
                                "fas-downgrade-deferred-dwell",
                                &fluent_args!(
                                    "dwell" => self.downgrade_dwell_frames.to_string(),
                                    "avg" => format!("{:.1}", avg_fps),
                                    "target" => format!("{:.0}", self.current_target_fps),
                                    "threshold" => format!("{:.1}", self.current_target_fps - downgrade_gap)
                                )
                            )
                        );
                    }
                    self.cancel_boost();
                    self.downgrade_confirm_frames = 0;
                } else if !self.downgrade_boost_active && self.downgrade_confirm_frames == 0 {
                    let boost_inc = self.scaled_boost_inc();
                    let boosted = (self.perf_index + boost_inc).min(0.90);
                    if boosted > self.perf_index + MIN_DOWNGRADE_BOOST_GAIN {
                        self.downgrade_boost_active = true;
                        let scaled_duration = scale_frames(
                            self.cfg.downgrade_boost_duration,
                            self.current_target_fps,
                        );
                        self.downgrade_boost_remaining = scaled_duration;
                        self.downgrade_boost_perf_saved = self.perf_index;
                        self.perf_index = boosted;
                        // [level] 降档加速 = 降级被暂缓：帧率跌破门槛先给一次 perf 抢救，加速期满自动衰减回落
                        // 可自愈可降级，故 warn；每个 boost 周期只落一次
                        warn!(
                            "{}",
                            t_with_args(
                                "fas-downgrade-boost",
                                &fluent_args!(
                                    "avg" => format!("{:.1}", avg_fps),
                                    "old" => format!("{:.3}", self.downgrade_boost_perf_saved),
                                    "new" => format!("{:.3}", self.perf_index),
                                    "inc" => format!("{:.3}", boost_inc)
                                )
                            )
                        );
                    } else {
                        // 已在救援上限之上：不能把“抢救”写成降频，直接进入常规确认降档。
                        self.downgrade_confirm_frames += 1;
                    }
                } else if self.downgrade_boost_active && self.downgrade_boost_remaining > 0 {
                    self.downgrade_boost_remaining -= 1;
                    if self.downgrade_boost_remaining == 0 {
                        // 渐进衰减而非断崖恢复
                        let blended =
                            self.perf_index * 0.70 + self.downgrade_boost_perf_saved * 0.30;
                        self.perf_index = blended.max(self.downgrade_boost_perf_saved);
                        self.downgrade_boost_active = false;
                        self.downgrade_confirm_frames += 10;
                        // [level] 加速期满 = 抢救失败、转入降档快车道（可自愈的降级续段），故 warn
                        warn!(
                            "{}",
                            t_with_args(
                                "fas-boost-expired",
                                &fluent_args!(
                                    "confirm" => self.downgrade_confirm_frames.to_string()
                                )
                            )
                        );
                    }
                } else {
                    self.downgrade_confirm_frames += 1;
                }

                let confirm = scale_frames(self.cfg.downgrade_confirm_frames, tfps);
                if self.downgrade_confirm_frames >= confirm {
                    let old_fps = tfps;
                    // 退避计数只由降档维护，升档不再清零；native 与普通确认降档共享同档退避。
                    self.record_downgrade_backoff(old_fps, prev);
                    return GearDecision::Downgrade {
                        target: prev,
                        perf: self.perf_index,
                        dampen: scale_frames(self.cfg.gear_dampen_frames, prev),
                    };
                }
            } else {
                self.cancel_boost();
                self.downgrade_confirm_frames = 0;
            }
        }

        GearDecision::Hold
    }
}
