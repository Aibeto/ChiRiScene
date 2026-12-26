//! pid_jank.rs: [boost] [pid-jank]

use log::{debug, info, warn};

use crate::fluent_args;
use crate::i18n::t_with_args;

use super::FasController;
use super::pid::scale_frames;

// [boost]
// 降档 Boost 辅助
impl FasController {
    pub(super) fn cancel_boost(&mut self) {
        if self.downgrade_boost_active {
            self.downgrade_boost_active = false;
            self.downgrade_boost_remaining = 0;
        }
    }

    pub(super) fn scaled_boost_inc(&self) -> f32 {
        let base = self.cfg.downgrade_boost_perf_inc;
        let fps_ratio = 60.0 / self.current_target_fps.max(30.0);
        (base * fps_ratio.sqrt()).clamp(0.06, 0.20)
    }

    // [pid-jank]
    // Phase 4: PID + Jank

    pub(super) fn update_pid_and_jank(&mut self, actual_ms: f32) -> &'static str {
        let norm = self.cached_norm;
        let damped = self.gear_dampen_frames > 0;
        let floor = self.effective_perf_floor();
        let ceil = self.effective_perf_ceil();

        // [动态 PID] PID 用 util 偏移后的有效 target 算 budget，齿轮判断仍用原始 target
        let eff_target = self.effective_target_fps();
        let budget_ms = 1000.0 / eff_target.max(1.0);
        let margin = self.effective_fps_margin();
        let ema_budget = 1000.0 / (eff_target - margin).max(1.0);

        let ema_err = ema_budget - self.ema_actual_ms;
        let inst_err = budget_ms - actual_ms;
        let old_perf = self.perf_index;

        // FAPS 零容忍掉帧：任何超过目标帧预算的偏移立即抬高 perf，并进入恢复保护期；
        // 不等待常规 heavy/crit 阈值，也不允许降档或稳态衰减吸收掉帧。
        if self.cfg.faps {
            let avg_fps = self.fps_window.mean();
            let over_budget = actual_ms > budget_ms
                || self.ema_actual_ms > budget_ms
                || (self.fps_window.count() >= 8 && avg_fps < self.current_target_fps - 0.5);
            if over_budget {
                let severe = actual_ms > budget_ms * 1.35
                    || (self.fps_window.count() >= 8 && avg_fps < self.current_target_fps * 0.85);
                let new_episode = self.jank_cooldown == 0 && self.post_jank_guard_frames == 0;
                let rescue = if severe {
                    ceil
                } else {
                    let deficit = ((actual_ms - budget_ms) / budget_ms).max(0.0);
                    let boost_step = (0.03 + deficit * 0.25).clamp(0.03, 0.10);
                    (self.perf_index + boost_step)
                        .max(self.cfg.perf_cold_boot)
                        .clamp(floor, ceil)
                };
                self.perf_index = self.perf_index.max(rescue).clamp(floor.min(ceil), ceil);
                self.cancel_boost();
                self.jank_streak = self.jank_streak.saturating_add(1);
                self.consecutive_normal_frames = 0;
                self.jank_cooldown = scale_frames(
                    self.cfg.jank_cooldown_frames.saturating_mul(3),
                    self.current_target_fps,
                );
                self.target_fps_offset = 0.0;
                self.util_sample_timer = std::time::Instant::now();
                self.post_jank_perf_floor = self
                    .post_jank_perf_floor
                    .max(self.cfg.perf_cold_boot.clamp(floor, ceil));
                self.post_jank_guard_frames = self
                    .post_jank_guard_frames
                    .max(scale_frames(60, self.current_target_fps));
                self.floor_stuck_frames = 0;
                if new_episode {
                    let key = if severe {
                        "fas-faps-crit"
                    } else {
                        "fas-faps-boost"
                    };
                    let msg = t_with_args(
                        key,
                        &fluent_args!(
                            "perf" => format!("{:.2}", self.perf_index),
                            "ms" => format!("{:.2}", actual_ms),
                            "budget" => format!("{:.2}", budget_ms),
                            "avg" => format!("{:.1}", avg_fps)
                        ),
                    );
                    if severe {
                        warn!("{}", msg);
                    } else {
                        info!("{}", msg);
                    }
                }
                return if severe { "faps-crit" } else { "faps-boost" };
            }
        }

        let crit_ratio = (0.40 + (1.0 - norm) * 0.60).clamp(0.40, 0.80);
        let crit_ms = budget_ms * crit_ratio;
        let heavy_ms = (ema_budget * (0.15 + (1.0 - norm) * 0.20).clamp(0.15, 0.35)).max(2.0);
        let jank_scale = norm;

        let mut act;

        if inst_err < -crit_ms {
            self.jank_streak += 1;
            let streak_m = (1.0 - (-0.4 * self.jank_streak as f32).exp()).clamp(0.30, 0.85);
            let fps_urgency = (self.current_target_fps / 60.0).sqrt().clamp(1.0, 1.6);
            let inc = if damped {
                0.050 * fps_urgency
            } else {
                0.080 * fps_urgency
            };
            self.perf_index += inc * jank_scale * streak_m;
            act = "crit";
            self.consecutive_normal_frames = 0;
            self.jank_cooldown =
                scale_frames(self.cfg.jank_cooldown_frames * 3, self.current_target_fps);
            // 紧急避险：jank 时重置 util 偏移，恢复严格 target
            self.target_fps_offset = 0.0;
            // 重置采样计时器，防下次 tick 立刻重新降低
            self.util_sample_timer = std::time::Instant::now();
            // [紧急跳频] 超大帧 >50ms（120fps 下掉 6+ 个 vsync）直接跳 perf 0.70，不走渐进爬升
            // 按 max_inc≈0.09/帧从 floor=0.40 爬到 0.70 需 3-4 帧，120fps 下即 25-33ms 额外卡顿窗口
            if actual_ms > 50.0 && self.perf_index < 0.70 {
                self.perf_index = 0.70;
            }

            // [Jank 恢复保护] 设 post-jank perf 地板：crit 后恢复帧（error 变正）立刻走 pid-decay，会断崖衰减导致再 jank
            // 保护期内 perf 不低于此值
            let guard_perf = (self.perf_index * 0.55).max(0.50);
            if guard_perf > self.post_jank_perf_floor {
                self.post_jank_perf_floor = guard_perf;
            }
            self.post_jank_guard_frames = scale_frames(60, self.current_target_fps);
        } else if ema_err < -heavy_ms {
            self.jank_streak += 1;
            let streak_m = (1.0 - (-0.35 * self.jank_streak as f32).exp()).clamp(0.30, 0.70);
            let fps_urgency = (self.current_target_fps / 60.0).sqrt().clamp(1.0, 1.4);
            let inc = if damped {
                0.025 * fps_urgency
            } else {
                0.040 * fps_urgency
            };
            self.perf_index += inc * jank_scale * streak_m;
            act = "heavy";
            self.consecutive_normal_frames = 0;
            let fps_cd_scale = (self.current_target_fps / 60.0).clamp(1.0, 2.5);
            self.jank_cooldown = self.jank_cooldown.max(
                (scale_frames(self.cfg.jank_cooldown_frames, self.current_target_fps) as f32
                    * fps_cd_scale) as u32,
            );
            // heavy jank 也重置偏移，但只在偏移较大时才强制重置
            if self.target_fps_offset < -1.0 {
                self.target_fps_offset = 0.0;
                self.util_sample_timer = std::time::Instant::now();
            }

            // [Jank 恢复保护] heavy 也设保护地板，比 crit 保守
            let guard_perf = (self.perf_index * 0.50).max(0.45);
            if guard_perf > self.post_jank_perf_floor {
                self.post_jank_perf_floor = guard_perf;
            }
            self.post_jank_guard_frames = self
                .post_jank_guard_frames
                .max(scale_frames(30, self.current_target_fps));
        } else {
            self.jank_streak = 0;
            self.consecutive_normal_frames += 1;
            // jank_cooldown 期间传 0.0 使 util_gain=1.0，恢复期 PID 全力拉频、不被旧低 util 拖累
            let pid_util = if self.jank_cooldown > 0 {
                0.0
            } else {
                self.ema_fg_util
            };
            let raw = self.pid.compute(ema_err, inst_err, norm, pid_util);
            if raw > 0.0 {
                let faps_guard =
                    self.cfg.faps && (self.jank_cooldown > 0 || self.post_jank_guard_frames > 0);
                let d = if self.downgrade_boost_active || faps_guard {
                    0.0
                } else {
                    1.0
                };
                let floor_guard = if self.perf_index < floor + 0.15 {
                    0.3
                } else {
                    1.0
                };
                // 目标分裂安全护栏：offset < 0 时 PID 的 effective target 低于齿轮 raw target，若实际 fps 低于 raw target
                // PID 不应视为任务完成而激进衰减（否则齿轮假升档/震荡），衰减力度降到 30%，让 perf 缓降而非断崖
                let avg = self.fps_window.mean();
                let split_guard = if self.target_fps_offset < -0.5
                    && avg < self.current_target_fps - 1.0
                    && avg > self.effective_target_fps() - 1.0
                {
                    0.3
                } else {
                    1.0
                };
                self.perf_index -= raw * d * norm * floor_guard * split_guard;
                act = "pid-decay";
            } else {
                // jank_cooldown 期间增频力度衰减到 0.25，避免 crit 后断崖
                let jd = if self.jank_cooldown > 0 { 0.25 } else { 1.0 };
                let bd = if self.downgrade_boost_active {
                    0.0
                } else {
                    1.0
                };
                let dd = if damped { 0.5 } else { 1.0 };
                self.perf_index += (-raw) * jd * bd * dd * norm;
                act = "pid-inc";
            }
        }

        // 紧急兜底
        let avg = self.fps_window.mean();
        if self.fps_window.count() >= 10
            && avg > 3.0
            && avg < self.current_target_fps * 0.65
            && self.perf_index < 0.50
            && !self.is_loading
            && self.init_time.elapsed().as_millis() > self.cfg.cold_boot_ms as u128
        {
            let deficit_ratio = 1.0 - (avg / self.current_target_fps.max(1.0));
            let emergency_inc = (0.06 * deficit_ratio * norm).clamp(0.02, 0.10);
            self.perf_index += emergency_inc;
            act = "emergency-inc";
        }

        // perf_floor 长期死锁检测
        if self.perf_index <= floor + 0.01 && avg > 3.0 && avg < self.current_target_fps * 0.50 {
            self.floor_stuck_frames += 1;
            let stuck_threshold = (self.current_target_fps * 2.0) as u32;
            if self.floor_stuck_frames >= stuck_threshold {
                let old = self.perf_index;
                self.perf_index = self.cfg.perf_cold_boot;
                self.pid.reset();
                self.floor_stuck_frames = 0;
                act = "floor-rescue";
                // [log] 触底救援 = 死锁后的可自愈兜底（PID 复位 + 强制抬 perf），按 warn 级
                // 稳态不应反复出现，出现即说明 perf 被压在地板上出不来
                warn!(
                    "{}",
                    t_with_args(
                        "fas-floor-rescue",
                        &fluent_args!(
                            "frames" => stuck_threshold.to_string(),
                            "old" => format!("{:.2}", old),
                            "avg" => format!("{:.1}", avg),
                            "new" => format!("{:.2}", self.perf_index)
                        )
                    )
                );
            }
        } else {
            self.floor_stuck_frames = 0;
        }

        // [Jank 恢复保护] 保护期内抬高 perf 下限，防断崖衰减
        let effective_floor = if self.post_jank_guard_frames > 0 {
            self.post_jank_guard_frames -= 1;
            // 保护地板随时间线性衰减到 base floor
            let guard_ratio = self.post_jank_guard_frames as f32
                / scale_frames(60, self.current_target_fps).max(1) as f32;
            let decaying_guard = floor + (self.post_jank_perf_floor - floor) * guard_ratio;
            floor.max(decaying_guard)
        } else {
            floor
        };

        // Clamp：effective floor 上限 0.45 可能超过低 perf_ceil 配置，min 保证边界合法
        let before_clamp = self.perf_index;
        self.perf_index = self.perf_index.clamp(effective_floor.min(ceil), ceil);
        // [静默失效排查] 抬频动作（jank crit/heavy/emergency）算出的 perf 被 perf_ceil 吃掉：
        // 控制器认为已升频，实际停在天花板，卡顿不缓解且无痕迹；每帧路径，debug 级 + log_enabled! 门控
        if (act == "crit" || act == "heavy" || act == "emergency-inc")
            && before_clamp > self.perf_index
            && log::log_enabled!(log::Level::Debug)
        {
            debug!(
                "{}",
                t_with_args(
                    "fas-boost-ceil-clamped",
                    &fluent_args!(
                        "act" => act,
                        "req" => format!("{:.3}", before_clamp),
                        "perf" => format!("{:.3}", self.perf_index),
                        "ceil" => format!("{:.3}", ceil)
                    )
                )
            );
        }
        // base * (fps/60)^0.3，高刷允许更大的单帧增量
        let scale = (self.current_target_fps / 60.0).powf(0.3).clamp(0.8, 1.8);
        // crit/emergency 不受常规 max_inc 限制：max_inc≈0.092 在 120fps 下需 7-8 帧才能从 floor 爬到 1.0
        // 超大帧（139ms，卡 16+ vsync）等不起渐进式爬升
        let max_inc = if act == "crit" || act == "emergency-inc" {
            (self.cfg.max_inc_normal * scale * 2.5).max(0.15)
        } else if damped {
            (self.cfg.max_inc_damped * scale).max(0.040)
        } else {
            (self.cfg.max_inc_normal * scale).max(0.065)
        };
        // floor-rescue 是死锁自救，必须真正跳出 perf_floor，否则被 max_inc 截断成一次无效小抬升
        if act != "floor-rescue" && self.perf_index > old_perf + max_inc {
            // [静默失效排查] 紧急抬频（crit/emergency）本该豁免常规爬升限制，仍被 max_inc 截断说明
            // damped_perf_cap/档位阻尼与紧急路径冲突；每帧路径，debug 级 + log_enabled! 门控
            if (act == "crit" || act == "emergency-inc") && log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-boost-max-inc-clamped",
                        &fluent_args!(
                            "act" => act,
                            "req" => format!("{:.3}", self.perf_index),
                            "perf" => format!("{:.3}", old_perf + max_inc),
                            "max_inc" => format!("{:.3}", max_inc)
                        )
                    )
                );
            }
            self.perf_index = old_perf + max_inc;
        }
        if damped && self.perf_index > self.cfg.damped_perf_cap {
            // [静默失效排查] 档位阻尼期内阻尼帽压掉抬频结果：阻尼是设计内暂态，
            // 但 jank 期间长期停留此处则卡顿不缓解且 perf 曲线与「已升频」同形，故打点
            if (act == "crit" || act == "emergency-inc") && log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-boost-damped-cap-clamped",
                        &fluent_args!(
                            "act" => act,
                            "req" => format!("{:.3}", self.perf_index),
                            "cap" => format!("{:.3}", self.cfg.damped_perf_cap)
                        )
                    )
                );
            }
            self.perf_index = self.cfg.damped_perf_cap;
        }

        act
    }
}
