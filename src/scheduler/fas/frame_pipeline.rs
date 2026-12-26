//! frame_pipeline.rs: [phase1] [phase2] [ema] [decay] [thermal] [update-frame]

use log::{debug, info};

use crate::fluent_args;
use crate::i18n::t_with_args;

use super::FasController;
use super::gear_state::GearDecision;
use super::pid::scale_frames;

impl FasController {
    // [phase1]
    // Phase 1: 冷启动 & 应用切换

    fn handle_early_exit(&mut self, actual_ms: f32) -> bool {
        if self.init_time.elapsed().as_millis() < self.cfg.cold_boot_ms as u128 {
            if self.perf_index < self.cfg.perf_cold_boot {
                self.perf_index = self.cfg.perf_cold_boot;
                self.apply_freqs();
            }
            return true;
        }

        self.handle_app_switch(actual_ms)
    }

    /// 明确的 app 切换超时（> app_switch_gap_ms）：保持基线 trace，仅重置 runtime，
    /// 不调用 reset_frame_feedback（不额外改写 warmup / last_frame_at）。
    fn handle_app_switch(&mut self, actual_ms: f32) -> bool {
        if actual_ms <= self.cfg.app_switch_gap_ms {
            return false;
        }
        self.reset_runtime();
        self.perf_index = if self.cfg.faps {
            self.cfg
                .app_switch_resume_perf
                .max(self.effective_perf_floor())
        } else {
            self.cfg.app_switch_resume_perf
        };
        self.gear_dampen_frames =
            scale_frames(self.cfg.gear_dampen_frames, self.current_target_fps);
        self.post_loading_downgrade_guard = self.cfg.post_loading_downgrade_guard;
        self.apply_freqs();
        info!(
            "{}",
            t_with_args(
                "fas-app-switch",
                &fluent_args!(
                    "ms" => format!("{:.0}", actual_ms),
                    "perf" => format!("{:.2}", self.perf_index)
                )
            )
        );
        true
    }

    // [phase2]
    // Phase 2: 加载检测

    fn handle_loading(&mut self, actual_ms: f32, is_heavy: bool) -> bool {
        if is_heavy {
            self.loading_frames += 1;
            self.loading_cumulative_ms += actual_ms;
            self.loading_normal_tolerance = 0;
            if !self.is_loading && self.loading_cumulative_ms > self.cfg.loading_cumulative_ms {
                self.is_loading = true;
                let old = self.perf_index;
                self.perf_index = self
                    .perf_index
                    .clamp(self.cfg.loading_perf_floor, self.cfg.loading_perf_ceiling);
                if old != self.perf_index {
                    self.apply_freqs();
                }
                info!(
                    "{}",
                    t_with_args(
                        "fas-loading-start",
                        &fluent_args!(
                            "frames" => self.loading_frames.to_string(),
                            "ms" => format!("{:.0}", self.loading_cumulative_ms),
                            "old_perf" => format!("{:.2}", old),
                            "new_perf" => format!("{:.2}", self.perf_index)
                        )
                    )
                );
            }
            return true;
        }

        if self.loading_frames > 0 {
            self.loading_normal_tolerance += 1;
            if self.loading_normal_tolerance < self.cfg.loading_normal_tolerance {
                return true;
            }
            self.loading_frames = 0;
            self.loading_cumulative_ms = 0.0;
            self.loading_normal_tolerance = 0;
        }

        if self.is_loading {
            self.is_loading = false;
            self.fps_window.clear();
            self.ema_actual_ms = 0.0;
            self.pid.reset();
            self.downgrade_confirm_frames = 0;
            self.downgrade_boost_active = false;
            self.downgrade_boost_remaining = 0;
            let floor = self.effective_perf_floor();
            let ceil = self.effective_perf_ceil();
            self.perf_index = self.cfg.post_loading_perf.clamp(floor.min(ceil), ceil);
            self.post_loading_ignore = self.cfg.post_loading_ignore_frames;
            self.gear_dampen_frames =
                scale_frames(self.cfg.gear_dampen_frames, self.current_target_fps);
            self.post_loading_downgrade_guard = self.cfg.post_loading_downgrade_guard;
            self.apply_freqs();
            info!(
                "{}",
                t_with_args(
                    "fas-loading-exit",
                    &fluent_args!("perf" => format!("{:.2}", self.perf_index))
                )
            );
        }

        false
    }

    // [ema]
    // Phase 4.5: EMA 更新

    fn update_ema(&mut self, actual_ms: f32, avg_fps: f32) {
        // [动态 PID] EMA baseline 用偏移后的 target fps，与 PID 看到的 budget 一致
        let eff_target = self.effective_target_fps();
        let budget_ms = 1000.0 / eff_target.max(1.0);
        let norm = self.cached_norm;
        let ema_input_ms = {
            let base =
                if self.fps_window.count() >= 8 && avg_fps > 5.0 && avg_fps < eff_target * 0.50 {
                    1000.0 / avg_fps
                } else {
                    budget_ms
                };
            let cap = base * 2.0;
            let extreme = base * 4.0;
            if actual_ms > extreme {
                base + 1.0
            } else if actual_ms > cap {
                cap
            } else {
                actual_ms
            }
        };
        if self.ema_actual_ms <= 0.0 {
            self.ema_actual_ms = ema_input_ms;
        } else {
            let fps_factor = (self.current_target_fps / 60.0).clamp(0.5, 2.5);
            let a_up = (0.15 * fps_factor).clamp(0.10, 0.35);
            let a_down = ((0.25 + (1.0 - norm) * 0.25) * fps_factor).clamp(0.15, 0.45);
            let a = if ema_input_ms > self.ema_actual_ms {
                a_up
            } else {
                a_down
            };
            self.ema_actual_ms = self.ema_actual_ms * (1.0 - a) + ema_input_ms * a;
        }
    }

    // [decay]
    // Phase 6: 快速衰减

    pub(super) fn apply_steady_decay(&mut self, avg_fps: f32) {
        // [perf_lock] 锁频档不做稳态衰减：下调的 perf 会被 apply_freqs 覆盖回 perf_ceil，
        // 但内部状态与 fas-tick-log 会显示一条假的下降轨迹，直接跳过
        // [faps] 零掉帧分支也不做稳态衰减，避免正常帧期间主动下探导致下一次卡顿
        if self.cfg.perf_lock || self.cfg.faps {
            return;
        }
        let floor = self.effective_perf_floor();
        let ceil = self.effective_perf_ceil();
        let thresh = scale_frames(
            self.cfg.steady_decay_frame_threshold,
            self.current_target_fps,
        );
        let high_fps_factor = (self.current_target_fps / 60.0).powf(0.70).max(1.0);
        let adjusted_thresh = (thresh as f32 * high_fps_factor) as u32;

        // 阈值随 fps 升高而升高，120fps 时约 0.75，144fps 时约 0.80
        let dynamic_decay_threshold = self.cfg.steady_decay_perf_threshold
            + ((self.current_target_fps - 60.0).max(0.0) * 0.002).min(0.15);

        if self.consecutive_normal_frames >= adjusted_thresh
            && self.perf_index > dynamic_decay_threshold
            && self.jank_cooldown == 0
            && !self.downgrade_boost_active
            && self.init_time.elapsed().as_millis() > self.cfg.cold_boot_ms as u128
        {
            let fps_dampen = (60.0 / self.current_target_fps.max(30.0)).powf(0.40);
            // 衰减步长额外乘 0.6，降低高刷衰减激进度
            let decay_scale = if self.current_target_fps > 90.0 {
                0.6
            } else {
                1.0
            };
            let step = ((self.perf_index - 0.50) / 0.50
                * self.cfg.steady_decay_max_step
                * fps_dampen
                * decay_scale)
                .clamp(
                    self.cfg.steady_decay_min_step * fps_dampen,
                    self.cfg.steady_decay_max_step * fps_dampen * decay_scale,
                );
            self.perf_index -= step;
            self.consecutive_normal_frames = 0;
        }

        if avg_fps > self.current_target_fps + self.fps_margin * 2.5
            && self.perf_index > floor
            && self.jank_cooldown == 0
            && self.fps_window.count() >= 30
        {
            let fps_scale = (60.0 / self.current_target_fps.max(30.0)).clamp(0.4, 1.0);
            let s =
                ((avg_fps - self.current_target_fps) / self.current_target_fps * 0.04 * fps_scale)
                    .clamp(0.0, 0.008 * fps_scale.max(0.5));
            if s > 0.0005 {
                self.perf_index -= s;
            }
        }

        self.perf_index = self.perf_index.clamp(floor.min(ceil), ceil);
    }

    fn update_stability_forgiveness(&mut self, avg_fps: f32) {
        if self.consecutive_downgrade_count > 0 {
            if avg_fps >= self.current_target_fps - 3.0 && self.fps_window.count() >= 60 {
                self.stable_gear_frames += 1;
            } else {
                self.stable_gear_frames = self.stable_gear_frames.saturating_sub(3);
            }
            if self.stable_gear_frames >= 900 {
                self.consecutive_downgrade_count =
                    self.consecutive_downgrade_count.saturating_sub(1);
                self.stable_gear_frames = 0;
            }
        }
    }

    // [thermal]
    // Phase 2.5: 温度护栏（temp_threshold=0 禁用）

    /// 护栏锁存状态机：≥temp_threshold 进入、<temp_threshold-3℃ 退出，迟滞防阈值边缘振荡；温度源 3s 刷新
    pub(super) fn update_thermal_hold(&mut self) {
        let threshold = self.effective_temp_threshold();
        if threshold <= 0.0 || self.current_temperature <= 0.0 {
            self.thermal_hold = false;
            return;
        }
        if self.thermal_hold {
            if self.current_temperature < threshold - 3.0 {
                self.thermal_hold = false;
            }
        } else if self.current_temperature >= threshold {
            self.thermal_hold = true;
        }
    }

    /// 护栏激活期间的 perf 上限（None = 无护栏）
    pub(super) fn thermal_perf_cap(&self) -> Option<f32> {
        if self.effective_temp_threshold() > 0.0 && self.thermal_hold {
            Some(self.cfg.core_temp_throttle_perf)
        } else {
            None
        }
    }

    // [update-frame]
    // update_frame — 主入口

    pub fn update_frame(&mut self, frame_delta_ns: u64) {
        if !self.frame_feedback_enabled || frame_delta_ns == 0 || self.policies.is_empty() {
            // [静默失效排查] 入口即丢弃：稳态不会出现，DEBUG 下区分「未启用 / 时间戳为 0 / 无策略」
            if log::log_enabled!(log::Level::Debug) {
                let reason = if !self.frame_feedback_enabled {
                    "帧反馈未启用"
                } else if frame_delta_ns == 0 {
                    "帧间隔为 0（时间戳异常）"
                } else {
                    "无可用集群策略"
                };
                debug!(
                    "{}",
                    t_with_args(
                        "fas-frame-dropped",
                        &fluent_args!(
                            "ms" => format!("{:.2}", frame_delta_ns as f32 / 1_000_000.0),
                            "reason" => reason
                        )
                    )
                );
            }
            return;
        }

        let actual_ms = frame_delta_ns as f32 / 1_000_000.0;
        let is_heavy = actual_ms > self.cfg.heavy_frame_threshold_ms;
        let max_ns = (self.cfg.fixed_max_frame_ms * 1_000_000.0) as u64;

        if frame_delta_ns < self.min_frame_ns() {
            // [静默失效排查] 短于半帧（>2× 最高档位）视为噪声/重复帧：帧源侧已按 1ms 下限过滤
            // 此处丢弃说明帧源与档位口径不符
            if log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-frame-dropped",
                        &fluent_args!(
                            "ms" => format!("{:.2}", actual_ms),
                            "reason" => "短于半帧间隔（噪声/重复帧）"
                        )
                    )
                );
            }
            return;
        }

        if self
            .last_frame_at
            .is_some_and(|timestamp| timestamp.elapsed() >= std::time::Duration::from_millis(500))
        {
            self.reset_frame_feedback();
        }
        if self.warmup_remaining > 0 {
            if frame_delta_ns > max_ns || actual_ms > self.cfg.app_switch_gap_ms {
                // [静默失效排查] 预热期超长帧：整帧丢弃且不递减预热计数，表现为「预热迟迟不结束」
                if log::log_enabled!(log::Level::Debug) {
                    let reason = if frame_delta_ns > max_ns {
                        "预热期超长帧（>fixed_max_frame_ms）"
                    } else {
                        "预热期超长帧（>app_switch_gap_ms）"
                    };
                    debug!(
                        "{}",
                        t_with_args(
                            "fas-frame-dropped",
                            &fluent_args!(
                                "ms" => format!("{:.2}", actual_ms),
                                "reason" => reason
                            )
                        )
                    );
                }
                return;
            }
            self.last_frame_at = Some(std::time::Instant::now());
            self.fps_window
                .push(1_000_000_000.0 / frame_delta_ns as f32);
            // 阈值到达的这一帧仍按负载控制，下一有效帧才进入 PID
            self.update_load_control();
            self.warmup_remaining -= 1;
            return;
        }
        if frame_delta_ns <= max_ns && actual_ms <= self.cfg.app_switch_gap_ms {
            self.last_frame_at = Some(std::time::Instant::now());
        }

        if self.handle_early_exit(actual_ms) {
            return;
        }

        if self.handle_loading(actual_ms, is_heavy) {
            return;
        }
        if self.is_loading {
            return;
        }
        if self.post_loading_ignore > 0 {
            self.post_loading_ignore -= 1;
            return;
        }
        if frame_delta_ns > max_ns {
            // [静默失效排查] 超长帧既不入窗口也不进 PID：卡顿期整帧被吞，PID/EMA 看不到这次长帧
            if log::log_enabled!(log::Level::Debug) {
                debug!(
                    "{}",
                    t_with_args(
                        "fas-frame-dropped",
                        &fluent_args!(
                            "ms" => format!("{:.2}", actual_ms),
                            "reason" => "超长帧（>fixed_max_frame_ms，不入窗口/PID）"
                        )
                    )
                );
            }
            return;
        }

        // Phase 2.5: 温度护栏状态机
        self.update_thermal_hold();

        let current_fps = 1_000_000_000.0 / frame_delta_ns as f32;
        self.fps_window.push(current_fps);
        let avg_fps = self.fps_window.mean();
        let recent30 = self.fps_window.recent_mean(30);

        // 冷却递减
        self.upgrade_cooldown = self.upgrade_cooldown.saturating_sub(1);
        self.gear_dampen_frames = self.gear_dampen_frames.saturating_sub(1);
        self.downgrade_dwell_frames = self.downgrade_dwell_frames.saturating_sub(1);
        self.post_loading_downgrade_guard = self.post_loading_downgrade_guard.saturating_sub(1);
        self.jank_cooldown = self.jank_cooldown.saturating_sub(1);

        // Phase 3: 齿轮
        match self.evaluate_gear(avg_fps, recent30) {
            GearDecision::Upgrade {
                target,
                perf,
                dampen,
            }
            | GearDecision::Downgrade {
                target,
                perf,
                dampen,
            } => {
                self.do_gear_switch(target, perf, dampen);
                if let Some(cap) = self.thermal_perf_cap() {
                    self.perf_index = self.perf_index.min(cap);
                }
                self.apply_freqs();
                return;
            }
            GearDecision::Hold => {}
        }

        // Phase 4: EMA
        self.update_ema(actual_ms, avg_fps);

        // Phase 4.5: 动态 target_fps 偏移
        self.adjust_target_for_util();

        // Phase 5: PID + Jank
        let act = self.update_pid_and_jank(actual_ms);

        // Phase 6: 衰减
        self.apply_steady_decay(avg_fps);
        self.update_stability_forgiveness(avg_fps);

        // 心跳日志：log_enabled! 与模运算同条件，DEBUG 未开时 format!/t_with_args 全落在门控内，本文件其余 [静默失效排查] 打点同款
        self.log_counter = self.log_counter.wrapping_add(1);
        if self.log_counter % 30 == 0 && log::log_enabled!(log::Level::Debug) {
            let eff_target = self.effective_target_fps();
            let ema_err =
                1000.0 / (eff_target - self.effective_fps_margin()).max(1.0) - self.ema_actual_ms;
            let inst_err = 1000.0 / eff_target.max(1.0) - actual_ms;
            debug!(
                "{}",
                t_with_args(
                    "fas-tick-log",
                    &fluent_args!(
                        "target" => format!("{:.0}", self.current_target_fps),
                        "avg" => format!("{:.1}", avg_fps),
                        "ms" => format!("{:.2}", actual_ms),
                        "ema" => format!("{:.2}", self.ema_actual_ms),
                        "err_ema" => format!("{:+.2}", ema_err),
                        "err_inst" => format!("{:+.2}", inst_err),
                        "act" => act,
                        "perf" => format!("{:.3}", self.perf_index),
                        "util" => format!("{:.2}", self.foreground_max_util),
                        "cd" => if self.upgrade_cooldown > 0 { " cd" } else { "" },
                        "damp" => if self.gear_dampen_frames > 0 { " damp" } else { "" },
                        "temp" => if self.current_temperature > 0.0 { format!(" T:{:.0}℃", self.current_temperature) } else { "".to_string() },
                        "offset" => if self.target_fps_offset.abs() > 0.05 { format!(" off:{:+.1}", self.target_fps_offset) } else { "".to_string() }
                    )
                )
            );
        }

        // Phase 7: 温度护栏终值钳制，放最后覆盖 PID/jank 全部增量：热限频期 PID 见帧时间变长会持续抬频，不钳制会与内核 thermal 正反馈
        if let Some(cap) = self.thermal_perf_cap() {
            self.perf_index = self.perf_index.min(cap);
        }
        self.apply_freqs();
    }
}

#[cfg(test)]
mod tests {
    use crate::scheduler::fas::controller::FRAME_FEEDBACK_WARMUP_FRAMES;
    use crate::scheduler::fas::controller_with_policy;
    use std::time::{Duration, Instant};

    #[test]
    fn cold_boot_liveness_prevents_stale_reset_truncation() {
        let mut controller = controller_with_policy();
        controller.init_time = Instant::now();
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now());

        for _ in 0..3 {
            controller.last_frame_at = controller
                .last_frame_at
                .map(|timestamp| timestamp - Duration::from_millis(300));
            controller.update_frame(16_666_667);
        }

        assert_eq!(controller.warmup_remaining, 0);
        assert!(controller.init_time.elapsed() < Duration::from_millis(3_500));
        assert!(
            controller
                .last_frame_at
                .is_some_and(|timestamp| timestamp.elapsed() < Duration::from_millis(100))
        );
        assert!(controller.perf_index >= controller.cfg.perf_cold_boot);
    }

    #[test]
    fn heavy_loading_exit_keeps_post_loading_state_and_liveness() {
        let mut controller = controller_with_policy();
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now());

        for _ in 0..10 {
            controller.last_frame_at = controller
                .last_frame_at
                .map(|timestamp| timestamp - Duration::from_millis(300));
            controller.update_frame(300_000_000);
        }

        assert!(controller.is_loading);
        assert_eq!(controller.loading_frames, 10);
        assert_eq!(controller.warmup_remaining, 0);
        assert!(
            controller
                .last_frame_at
                .is_some_and(|timestamp| timestamp.elapsed() < Duration::from_millis(100))
        );

        for _ in 0..3 {
            controller.last_frame_at = controller
                .last_frame_at
                .map(|timestamp| timestamp - Duration::from_millis(300));
            controller.update_frame(16_666_667);
        }

        assert!(!controller.is_loading);
        assert_eq!(controller.perf_index, controller.cfg.post_loading_perf);
        assert_eq!(
            controller.post_loading_ignore,
            controller.cfg.post_loading_ignore_frames.saturating_sub(1)
        );
        assert_eq!(controller.fps_window.count(), 0);
    }

    #[test]
    fn warmup_timeout_above_app_switch_gap_is_dropped_without_app_switch() {
        let mut controller = controller_with_policy();
        let initial_perf = controller.perf_index;

        controller.update_frame(3_100_000_000);

        assert_eq!(controller.perf_index, initial_perf);
        assert_eq!(controller.warmup_remaining, FRAME_FEEDBACK_WARMUP_FRAMES);
        assert!(controller.last_frame_at.is_none());
        assert_eq!(controller.gear_dampen_frames, 0);
        assert_eq!(controller.post_loading_downgrade_guard, 0);

        for _ in 0..FRAME_FEEDBACK_WARMUP_FRAMES {
            controller.update_frame(16_666_667);
        }
        assert_eq!(controller.warmup_remaining, 0);
    }

    #[test]
    fn warmup_timeout_frames_do_not_block_recovery() {
        let mut controller = controller_with_policy();
        let initial_perf = controller.perf_index;
        for _ in 0..60 {
            controller.update_frame(600_000_000);
        }
        assert_eq!(controller.perf_index, initial_perf);
        assert_eq!(controller.warmup_remaining, FRAME_FEEDBACK_WARMUP_FRAMES);
        assert!(controller.last_frame_at.is_none());

        for _ in 0..FRAME_FEEDBACK_WARMUP_FRAMES {
            controller.update_frame(16_666_667);
        }
        assert_eq!(controller.warmup_remaining, 0);
        assert!(!controller.uses_load_control());
    }

    #[test]
    fn normal_app_switch_keeps_baseline_reset_trace() {
        let mut controller = controller_with_policy();
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now());
        controller.ema_actual_ms = 33.0;
        controller.jank_streak = 4;
        controller.fps_window.push(120.0);

        controller.update_frame(3_100_000_000);

        assert_eq!(controller.perf_index, controller.cfg.app_switch_resume_perf);
        assert_eq!(controller.warmup_remaining, 0);
        assert!(
            controller
                .last_frame_at
                .is_some_and(|timestamp| timestamp.elapsed() < Duration::from_millis(100))
        );
        assert!(controller.gear_dampen_frames > 0);
        assert_eq!(
            controller.post_loading_downgrade_guard,
            controller.cfg.post_loading_downgrade_guard
        );
        assert_eq!(controller.ema_actual_ms, 0.0);
        assert_eq!(controller.jank_streak, 0);
        assert_eq!(controller.fps_window.count(), 0);
        assert!(controller.policies[0].current_freq >= 100);
    }
}
