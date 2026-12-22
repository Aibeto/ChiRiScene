//! controller.rs: [struct] [load] [helpers] [game]

use crate::fas_types::{FasRulesConfig, PerAppProfile};
use log::{error, info, warn};
use std::time::Instant;

use crate::fluent_args;
use crate::i18n::t_with_args;

use super::fps_window::FpsWindow;
use super::pid::{PidController, fps_norm};
use super::policy_controller::PolicyController;

pub(super) const FRAME_FEEDBACK_WARMUP_FRAMES: u32 = 12;
const FRAME_FEEDBACK_STALE: std::time::Duration = std::time::Duration::from_millis(500);

// [struct] FasController — 主控制器：帧率档位匹配 + PID 控制
// CPU 负载数据（core_utils/fg_util）由 SystemLoadUpdate 事件喂入

pub struct FasController {
    pub(super) frame_feedback_enabled: bool,
    pub(super) warmup_remaining: u32,
    pub(super) last_frame_at: Option<Instant>,
    /// 最近一次 `reset_frame_feedback()` 时刻：warmup 等待首批帧时用 500ms 有界窗口区分
    /// “刚开始预热”与“真的没有帧”，避免激活瞬间被误报为帧反馈静默/开环。
    pub(super) feedback_started_at: Instant,
    pub(super) cfg: FasRulesConfig,
    pub(super) fps_margin: f32,
    /// [ai] 慢速 AI 偏置（默认 0；仅控制总闸打开时由 FasManager 写入）。
    /// 只影响有效 perf floor 与温度保护阈值，不改 perf_ceil / PID / 齿轮目标。
    pub(super) ai_perf_floor_delta: f32,
    pub(super) ai_temp_threshold_delta_c: f64,

    pub(super) pid: PidController,

    pub(super) fps_gears: Vec<f32>,
    pub(super) current_target_fps: f32,
    pub(super) perf_index: f32,
    pub(super) ema_actual_ms: f32,

    pub policies: Vec<PolicyController>,

    pub(super) fps_window: FpsWindow,
    pub(super) log_counter: u32,
    pub(super) consecutive_normal_frames: u32,

    // 加载
    pub(super) is_loading: bool,
    pub(super) loading_frames: u32,
    pub(super) loading_cumulative_ms: f32,
    pub(super) loading_normal_tolerance: u32,
    pub(super) post_loading_ignore: u32,
    pub(super) post_loading_downgrade_guard: u32,

    // 齿轮
    pub(super) upgrade_confirm_frames: u32,
    pub(super) downgrade_confirm_frames: u32,
    pub(super) upgrade_cooldown: u32,
    pub(super) gear_dampen_frames: u32,
    /// 快升慢降：升档后降档驻留剩余帧数，>0 时普通降档被抑制
    pub(super) downgrade_dwell_frames: u32,
    pub(super) consecutive_downgrade_count: u32,
    pub(super) last_downgrade_from_fps: f32,
    /// 上次降档时刻：距上次超过 `DOWNGRADE_BACKOFF_RESET` 视为新一轮降档，退避计数归 1
    pub(super) last_downgrade_at: Option<Instant>,
    pub(super) stable_gear_frames: u32,
    /// 最近一次经原生档识别确认的目标档；只有真实接近更高档的帧率证据才允许离开它。
    /// None = 未锁定（普通 PID/齿轮切换状态）；Some(g) = 当前 g 档由游戏原生自锁确认。
    pub(super) native_gear_lock: Option<f32>,
    /// 开环（load-only）告警现行态：true = 已在开环，翻转沿只打一次
    pub(super) load_only_warned: bool,

    // 降档 Boost
    pub(super) downgrade_boost_active: bool,
    pub(super) downgrade_boost_remaining: u32,
    pub(super) downgrade_boost_perf_saved: f32,

    // Jank
    pub(super) jank_cooldown: u32,
    pub(super) jank_streak: u32,

    // 时间
    pub(super) init_time: Instant,
    /// 上一次防篡改强制重写时刻，间隔 = FasRulesConfig::freq_force_reapply_interval 秒
    pub(super) freq_force_timer: Instant,

    // 缓存
    pub(super) cached_norm: f32,
    pub(super) cached_budget_ms: f32,
    pub(super) cached_ema_budget: f32,

    // 温度感知
    pub(super) current_temperature: f64,
    pub(super) temp_threshold: f64,
    /// 温度护栏锁存：≥temp_threshold 进入、<temp_threshold-3℃ 退出，迟滞防振荡
    /// PID 只看帧时间，感知不到 thermal 压频，热限频时继续抬频会与 thermal 形成正反馈
    pub(super) thermal_hold: bool,

    // [新] CPU 负载数据，由 SystemLoadUpdate 事件更新
    pub(super) foreground_max_util: f32,
    pub(super) core_utils: Vec<f32>,

    // 当前游戏包名
    pub(super) current_package: String,
    // 当前游戏的 per-app 配置
    pub(super) active_profile: Option<PerAppProfile>,

    // perf 地板死锁连续帧计数
    pub(super) floor_stuck_frames: u32,

    // util_cap EMA 平滑值，抑制 200ms 采样周期滞后造成的断崖
    pub(super) ema_fg_util: f32,

    // [Jank 恢复保护] crit/heavy 后的 perf 地板：防恢复帧后 PID 2-3 帧内衰减到 floor 再引发连锁 jank
    pub(super) post_jank_perf_floor: f32,
    pub(super) post_jank_guard_frames: u32,

    // [动态 PID] CPU 利用率驱动的 target_fps 偏移，范围 [-3.0, 0.0]
    // 利用率持续偏低时逐步降低有效 target 让 PID 少给频率省电，回升时逐步恢复
    pub(super) target_fps_offset: f32,
    pub(super) util_sample_timer: Instant,
}

impl FasController {
    pub fn new() -> Self {
        let cfg = FasRulesConfig::default();
        let pid_ctrl = PidController::new(cfg.pid.kp, cfg.pid.ki, cfg.pid.kd);
        Self {
            frame_feedback_enabled: true,
            warmup_remaining: FRAME_FEEDBACK_WARMUP_FRAMES,
            last_frame_at: None,
            feedback_started_at: Instant::now(),
            fps_margin: 3.0,
            perf_index: cfg.perf_init,
            pid: pid_ctrl,
            fps_gears: cfg.fps_gears.clone(),
            current_target_fps: 60.0,
            ema_actual_ms: 0.0,
            policies: Vec::new(),
            fps_window: FpsWindow::new(),
            log_counter: 0,
            consecutive_normal_frames: 0,
            is_loading: false,
            loading_frames: 0,
            loading_cumulative_ms: 0.0,
            loading_normal_tolerance: 0,
            post_loading_ignore: 0,
            post_loading_downgrade_guard: 0,
            upgrade_confirm_frames: 0,
            downgrade_confirm_frames: 0,
            upgrade_cooldown: 0,
            gear_dampen_frames: 0,
            downgrade_dwell_frames: 0,
            consecutive_downgrade_count: 0,
            last_downgrade_from_fps: 0.0,
            last_downgrade_at: None,
            stable_gear_frames: 0,
            native_gear_lock: None,
            load_only_warned: false,
            downgrade_boost_active: false,
            downgrade_boost_remaining: 0,
            downgrade_boost_perf_saved: 0.0,
            jank_cooldown: 0,
            jank_streak: 0,
            init_time: Instant::now(),
            freq_force_timer: Instant::now(),
            cached_norm: 1.0,
            cached_budget_ms: 16.67,
            cached_ema_budget: 17.54,
            current_temperature: 0.0,
            temp_threshold: 0.0,
            thermal_hold: false,
            foreground_max_util: 0.0,
            core_utils: Vec::new(),
            current_package: String::new(),
            active_profile: None,
            floor_stuck_frames: 0,
            ema_fg_util: 0.0,
            post_jank_perf_floor: 0.0,
            post_jank_guard_frames: 0,
            target_fps_offset: 0.0,
            util_sample_timer: Instant::now(),
            cfg,
            ai_perf_floor_delta: 0.0,
            ai_temp_threshold_delta_c: 0.0,
        }
    }

    /// [ai] 设置受限偏置：perf floor delta 钳 [-0.08, 0.08]，温度保护阈值 delta 钳 [-3, 3]℃；
    /// 原 temp_threshold=0（关闭）时温度偏置强制 0，不能用 AI 意外打开保护。
    pub fn set_ai_bias(&mut self, perf_floor_delta: f32, temp_threshold_delta_c: f64) {
        self.ai_perf_floor_delta = if perf_floor_delta.is_finite() {
            perf_floor_delta.clamp(-0.08, 0.08)
        } else {
            0.0
        };
        self.ai_temp_threshold_delta_c =
            if self.temp_threshold > 0.0 && temp_threshold_delta_c.is_finite() {
                temp_threshold_delta_c.clamp(-3.0, 3.0)
            } else {
                0.0
            };
    }

    /// [ai] 只读快照：供 AI 特征/影子日志与离线回放使用，不推进任何状态。
    pub fn ai_snapshot(&self) -> crate::chiri::ai::FasAiSnapshot {
        let load_only = self.uses_load_control();
        crate::chiri::ai::FasAiSnapshot {
            fps: self.current_fps(),
            target_fps: self.current_target_fps,
            perf_index: self.perf_index,
            ema_actual_ms: self.ema_actual_ms,
            target_fps_offset: self.target_fps_offset,
            frame_feedback: !load_only,
            load_only,
            thermal_hold: self.thermal_hold,
            is_loading: self.is_loading,
            jank_streak: self.jank_streak,
            jank_cooldown: self.jank_cooldown,
            downgrade_boost_active: self.downgrade_boost_active,
            perf_floor: if load_only {
                self.load_control_floor()
            } else {
                self.effective_perf_floor()
            },
            perf_ceil: self.effective_perf_ceil(),
            temp_threshold_c: self.effective_temp_threshold(),
            current_temperature_c: self.current_temperature,
            fps_margin: self.fps_margin,
        }
    }

    // [load] CPU 负载接口，数据来自 SystemLoadUpdate 事件

    /// 更新前台最重线程的 CPU 利用率
    pub fn update_cpu_util(&mut self, fg_util: f32) {
        self.foreground_max_util = fg_util;
        if self.ema_fg_util <= 0.001 {
            self.ema_fg_util = fg_util;
        } else {
            // 升快降慢 alpha 0.4/0.15，防止瞬时低 util 误杀频率
            let alpha = if fg_util > self.ema_fg_util {
                0.40
            } else {
                0.15
            };
            self.ema_fg_util = self.ema_fg_util * (1.0 - alpha) + fg_util * alpha;
        }
    }

    /// 更新各核心利用率快照
    pub fn update_core_utils(&mut self, utils: &[f32]) {
        self.core_utils.clear();
        self.core_utils.extend_from_slice(utils);
    }

    pub fn set_frame_feedback_enabled(&mut self, enabled: bool) {
        if self.frame_feedback_enabled == enabled {
            return;
        }
        self.frame_feedback_enabled = enabled;
        self.reset_frame_feedback();
    }

    /// 新会话清空帧控制状态，12 个有效新帧完成预热，期间只按簇负载调频
    pub fn reset_frame_feedback(&mut self) {
        // set_game 已按 per-app 齿轮集合选定目标；非法目标回到最低可用刷新档，
        // 不能回到 max_gear：高刷档列表常包含 144/185，而游戏实际可能锁 60/120，
        // 从最高档起步会把实际 60fps 误判为严重掉帧并连续降档/抢救。
        if !self
            .fps_gears
            .iter()
            .any(|gear| (gear - self.current_target_fps).abs() < 0.5)
        {
            self.current_target_fps = self.initial_target_gear();
        }
        self.reset_runtime();
        self.refresh_cached_values();
        self.foreground_max_util = 0.0;
        self.downgrade_boost_perf_saved = 0.0;
        self.last_frame_at = None;
        self.feedback_started_at = Instant::now();
        self.warmup_remaining = FRAME_FEEDBACK_WARMUP_FRAMES;
        self.init_time = Instant::now()
            .checked_sub(std::time::Duration::from_millis(
                self.cfg.cold_boot_ms as u64,
            ))
            .unwrap_or_else(Instant::now);
        for policy in &mut self.policies {
            policy.freq_hold_frames = 0;
        }
    }

    pub(crate) fn uses_load_control(&self) -> bool {
        !self.frame_feedback_enabled
            || self.warmup_remaining > 0
            || self
                .last_frame_at
                .is_none_or(|timestamp| timestamp.elapsed() >= FRAME_FEEDBACK_STALE)
    }

    /// 用于错误日志与开环通知的“真正静默”判据：反馈被显式关闭，或最近有效帧超过 500ms；
    /// warmup 刚开始且尚无首帧时只给 500ms 启动窗口，不把正常预热算成静默/开环。
    /// 注意 `uses_load_control()` 仍包含 warmup（那段时间频率仍按负载控制）。
    pub(crate) fn frame_feedback_silent(&self) -> bool {
        if !self.frame_feedback_enabled {
            return true;
        }
        match self.last_frame_at {
            Some(timestamp) => timestamp.elapsed() >= FRAME_FEEDBACK_STALE,
            None => self.feedback_started_at.elapsed() >= FRAME_FEEDBACK_STALE,
        }
    }

    /// 帧反馈是否**当前可用**（= `uses_load_control()` 取反）：已启用、已过预热且最近一帧未过期（`FRAME_FEEDBACK_STALE=500ms`）
    /// 供上层判断现在真的能取到窗口帧率，帧率可用时不因叠加窗口降级为仅调频
    pub fn frame_feedback_active(&self) -> bool {
        !self.uses_load_control()
    }

    /// load-only 的地板：普通 FAS 沿用配置 base（叠加同一 AI 偏置），不叠加 current_target_fps bonus。
    /// FAPS 零掉帧分支与帧反馈路径共用 `perf_cold_boot` 高地板，避免预热/开环或稳态下调。
    pub(super) fn load_control_floor(&self) -> f32 {
        if self.cfg.faps {
            return self.effective_perf_floor();
        }
        (self.cfg.perf_floor + self.ai_perf_floor_delta)
            .clamp(0.0, 0.45)
            .min(self.cfg.perf_ceil)
    }

    /// 负载事件推进热护栏，仅 load-only、热护栏进入或 perf 实际变化时才 apply_freqs
    /// 正常 FPS 反馈且热态未变时不得改写 freq_hold_frames/强写节奏
    pub fn update_load_control(&mut self) {
        let previous_perf = self.perf_index;
        let was_holding = self.thermal_hold;
        self.update_thermal_hold();
        let load_only = self.uses_load_control();
        let frame_silent = self.frame_feedback_silent();
        if frame_silent && !self.load_only_warned {
            self.load_only_warned = true;
            // [log] 开环 = FAS 功能性失效（档位/卡顿/保护全停摆），按 error 级落盘；用户通知与 [fas] warn 由 src/chiri/fas_manager.rs 的 on_load_update 翻转沿发，本处只做 error 级留痕
            // 本 flag 使 error/info 仅在翻转沿各打一行防逐帧重复，两条记录链勿删任一条；fas-loop-open 文案（zh/en）不含 $secs，勿再传无用实参
            error!(
                "{}",
                t_with_args(
                    "fas-loop-open",
                    &fluent_args!("pkg" => self.current_package.as_str())
                )
            );
        } else if !frame_silent && self.load_only_warned {
            self.load_only_warned = false;
            info!(
                "{}",
                t_with_args(
                    "fas-loop-close",
                    &fluent_args!("pkg" => self.current_package.as_str())
                )
            );
        }
        let entering_hold = !was_holding && self.thermal_hold;
        if load_only {
            let demand = self
                .core_utils
                .iter()
                .copied()
                .filter(|util| util.is_finite())
                .fold(0.0_f32, f32::max);
            let ceiling = self.effective_perf_ceil();
            self.perf_index = demand.clamp(self.load_control_floor().min(ceiling), ceiling);
        }
        if load_only || entering_hold {
            if let Some(cap) = self.thermal_perf_cap() {
                self.perf_index = self.perf_index.min(cap);
            }
        }
        if load_only || entering_hold || self.perf_index != previous_perf {
            self.apply_freqs();
        }
    }

    // [helpers] 辅助方法

    /// 有效 perf_floor：普通 FAS 高刷 budget 仅 6.9~8.3ms，perf 过低时突发负载立刻卡顿，故随 target_fps 抬高
    /// floor = base + (target_fps-60)*0.004，上限 0.45（60fps→0.22、90fps→0.34、120fps→0.40、144fps→0.45）。
    /// FAPS 零掉帧分支直接使用 `perf_cold_boot`（叠加同一 AI 偏置），不允许稳态衰减回普通低地板。
    pub(super) fn effective_perf_floor(&self) -> f32 {
        if self.cfg.faps {
            return (self.cfg.perf_cold_boot + self.ai_perf_floor_delta)
                .clamp(0.0, 1.0)
                .min(self.cfg.perf_ceil);
        }
        let base = self.cfg.perf_floor;
        let fps_bonus = ((self.current_target_fps - 60.0).max(0.0) * 0.004).min(0.25);
        (base + fps_bonus + self.ai_perf_floor_delta).clamp(0.0, 0.45)
    }

    /// 有效帧预算余量：FAPS 使用精确目标帧预算，普通 FAS 沿用配置 margin。
    #[inline]
    pub(super) fn effective_fps_margin(&self) -> f32 {
        if self.cfg.faps { 0.0 } else { self.fps_margin }
    }

    /// 有效温度保护阈值：原始 temp_threshold=0 表示关闭；AI 温度偏置只在原保护开启时生效。
    pub(super) fn effective_temp_threshold(&self) -> f64 {
        if self.temp_threshold <= 0.0 || self.ai_temp_threshold_delta_c == 0.0 {
            self.temp_threshold
        } else {
            (self.temp_threshold + self.ai_temp_threshold_delta_c).clamp(30.0, 90.0)
        }
    }

    /// 有效 perf_ceil
    pub(super) fn effective_perf_ceil(&self) -> f32 {
        self.cfg.perf_ceil
    }

    pub(super) fn next_gear(&self) -> Option<f32> {
        self.fps_gears
            .iter()
            .copied()
            .filter(|&g| g > self.current_target_fps + 0.5)
            .reduce(f32::min)
    }

    pub(super) fn prev_gear(&self) -> Option<f32> {
        self.fps_gears
            .iter()
            .copied()
            .filter(|&g| g < self.current_target_fps - 0.5)
            .reduce(f32::max)
    }

    pub(super) fn max_gear(&self) -> f32 {
        self.fps_gears.iter().copied().fold(60.0_f32, f32::max)
    }

    /// 首次接管/非法目标回退档：优先 60Hz，再取最小合法游戏档。
    /// 高刷列表（60/120/144/165/185）只是候选，不能把“列表最大值”当成游戏当前档位。
    pub(super) fn initial_target_gear(&self) -> f32 {
        self.fps_gears
            .iter()
            .copied()
            .filter(|gear| *gear >= 60.0)
            .reduce(f32::min)
            .or_else(|| self.fps_gears.iter().copied().reduce(f32::min))
            .unwrap_or(60.0)
    }

    pub(super) fn min_frame_ns(&self) -> u64 {
        (1_000_000_000.0 / self.max_gear()) as u64 / 2
    }

    /// 当前帧率：fps_window 窗口均值（120 帧窗口，60fps 下约 2s），与齿轮决策 avg_fps 同口径，供 status.csv 的 fps 列读取
    /// 窗口无样本（未收到帧/加载退出/切换后已 clear）时返回 None
    pub fn current_fps(&self) -> Option<f32> {
        // 预热期或帧源过期（stale fallback）不算有效帧率，避免把旧统计当当前 fps
        if self.warmup_remaining > 0
            || self
                .last_frame_at
                .is_none_or(|timestamp| timestamp.elapsed() >= FRAME_FEEDBACK_STALE)
            || self.fps_window.count() == 0
        {
            None
        } else {
            Some(self.fps_window.mean())
        }
    }

    pub(super) fn refresh_cached_values(&mut self) {
        self.cached_norm = fps_norm(self.current_target_fps);
        self.cached_budget_ms = 1000.0 / self.current_target_fps.max(1.0);
        self.cached_ema_budget =
            1000.0 / (self.current_target_fps - self.effective_fps_margin()).max(1.0);
        // 动态适配 PID 系数到当前 target_fps
        self.pid.adapt_to_target_fps(self.current_target_fps);
    }

    /// 基于 CPU 利用率动态偏移 target_fps（每秒采样一次）：util ≤ 0.10 重置；util ≤ 0.55 逐步降低 -0.1/s、最多 -3fps；util ≥ 0.65 逐步恢复 +0.1/s 至 0
    /// GPU bound 场景自动放宽帧率目标，减少无效拉频
    pub(super) fn adjust_target_for_util(&mut self) {
        // [perf_lock] 锁频档下 target 偏移只影响 budget/判据、不影响实际频率（恒 perf_ceil），
        // 留着只会把日志里的目标帧率拖到 57fps，误导后续判读，直接不调
        // FAPS 零掉帧分支同样固定有效 target，不允许按 util 下调目标帧率。
        if self.cfg.perf_lock || self.cfg.faps {
            return;
        }
        if self.util_sample_timer.elapsed().as_millis() < 1000 {
            return;
        }
        self.util_sample_timer = Instant::now();

        // jank_cooldown 期间禁止降低 target，只允许恢复，防止刚从卡顿恢复、util 未爬满就又降目标
        let allow_decrease = self.jank_cooldown == 0 && self.jank_streak == 0;

        let util = self.ema_fg_util;
        if util <= 0.10 {
            self.target_fps_offset = 0.0;
        } else if util <= 0.55 && allow_decrease {
            self.target_fps_offset = (self.target_fps_offset - 0.1).max(-3.0);
        } else if util >= 0.65 {
            self.target_fps_offset = (self.target_fps_offset + 0.1).min(0.0);
        }
    }

    /// 经过 util 偏移后的有效 target_fps
    #[inline]
    pub(super) fn effective_target_fps(&self) -> f32 {
        (self.current_target_fps + self.target_fps_offset).max(10.0)
    }

    // [game] 公共接口：游戏生命周期

    /// 通知 FAS 当前前台游戏变化，按 per-app profile 切换齿轮与 margin
    pub fn set_game(&mut self, _pid: i32, package: &str) {
        self.current_package = package.to_string();
        self.reset_session_gear_state();
        let profile = self.cfg.per_app_profiles.get(package).cloned();
        if let Some(ref p) = profile {
            if let Some(m) = p.fps_margin {
                self.fps_margin = m;
            }
            if let Some(ref gears) = p.target_fps {
                if !gears.is_empty() {
                    self.fps_gears = gears.clone();
                    if !self
                        .fps_gears
                        .iter()
                        .any(|&g| (g - self.current_target_fps).abs() < 0.5)
                    {
                        self.current_target_fps = self.initial_target_gear();
                    }
                    self.refresh_cached_values();
                }
            }
            info!(
                "{}",
                t_with_args(
                    "fas-set-game",
                    &fluent_args!(
                        "pkg" => package,
                        "gears" => format!("{:?}", self.fps_gears),
                        "target" => format!("{:.0}", self.current_target_fps)
                    )
                )
            );
        } else {
            warn!(
                "{}",
                t_with_args(
                    "fas-no-profile",
                    &fluent_args!(
                        "pkg" => package,
                        "gears" => format!("{:?}", self.fps_gears)
                    )
                )
            );
        }
        self.active_profile = profile;
    }

    /// 通知 FAS 退出游戏，恢复全局 margin 与齿轮
    pub fn clear_game(&mut self) {
        self.current_package.clear();
        self.active_profile = None;
        self.foreground_max_util = 0.0;
        self.ema_fg_util = 0.0;
        self.core_utils.clear();
        self.target_fps_offset = 0.0;
        self.reset_session_gear_state();
        // 恢复全局 margin 与齿轮
        self.fps_margin = self.cfg.fps_margin;
        self.fps_gears = self.cfg.fps_gears.clone();
    }

    pub fn set_temperature(&mut self, temp: f64) {
        self.current_temperature = temp;
    }
    pub fn set_temp_threshold(&mut self, thresh: f64) {
        self.temp_threshold = thresh;
    }

    /// 跨帧会话保留的档位记忆：原生档锁、降档退避与升档冷却属于游戏会话，
    /// 不能被 500ms 帧静默或帧反馈开关误清；仅换游戏、换档位表或重建会话时归零。
    pub(super) fn reset_session_gear_state(&mut self) {
        self.upgrade_cooldown = 0;
        self.gear_dampen_frames = 0;
        self.downgrade_dwell_frames = 0;
        self.consecutive_downgrade_count = 0;
        self.last_downgrade_from_fps = 0.0;
        self.last_downgrade_at = None;
        self.stable_gear_frames = 0;
        self.native_gear_lock = None;
    }

    pub(super) fn reset_runtime(&mut self) {
        let floor = self.effective_perf_floor();
        let ceil = self.effective_perf_ceil();
        // effective floor 上限 0.45 可能超过低 perf_ceil 配置，min 保证 clamp 边界合法
        self.perf_index = self.cfg.perf_init.clamp(floor.min(ceil), ceil);
        self.ema_actual_ms = 0.0;
        self.pid.reset();
        self.fps_window.clear();
        self.log_counter = 0;
        self.consecutive_normal_frames = 0;
        self.is_loading = false;
        self.loading_frames = 0;
        self.loading_cumulative_ms = 0.0;
        self.loading_normal_tolerance = 0;
        self.post_loading_ignore = 0;
        self.post_loading_downgrade_guard = 0;
        self.upgrade_confirm_frames = 0;
        self.downgrade_confirm_frames = 0;
        self.load_only_warned = false;
        self.downgrade_boost_active = false;
        self.downgrade_boost_remaining = 0;
        self.jank_cooldown = 0;
        self.jank_streak = 0;
        self.freq_force_timer = Instant::now();
        self.floor_stuck_frames = 0;
        self.ema_fg_util = 0.0;
        self.post_jank_perf_floor = 0.0;
        self.post_jank_guard_frames = 0;
        self.target_fps_offset = 0.0;
        self.util_sample_timer = Instant::now();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fas_types::ClusterProfile;
    use crate::scheduler::fas::gear_state::GearDecision;
    use crate::utils::FastWriter;

    /// /dev/null：写入成功且不产生临时文件；测试只关心写入结果/状态推进。
    /// /nonexistent 的写失败语义由 policy_controller 单测显式注入，避免沿用假成功。
    fn writable_test_path(_tag: &str) -> String {
        "/dev/null".to_string()
    }

    pub(crate) fn controller_with_policy() -> FasController {
        let mut controller = FasController::new();
        controller.policies.push(PolicyController::new(
            FastWriter::new(writable_test_path("max")),
            FastWriter::new(writable_test_path("min")),
            vec![100, 200, 300, 400, 500],
            0,
            ClusterProfile::default(),
            500,
            1,
        ));
        controller.policies[0].cpu_ids = vec![0];
        controller.reset_frame_feedback();
        controller
    }

    #[test]
    fn native_downgrade_cooldown_blocks_stable_low_perf_reupgrade() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![60.0, 120.0];
        controller.current_target_fps = 120.0;
        controller.perf_index = 0.55;
        controller.stable_gear_frames = 899;
        for _ in 0..20 {
            controller.fps_window.push(60.0);
        }

        let GearDecision::Downgrade {
            target,
            perf,
            dampen,
        } = controller.evaluate_gear(60.0, 60.0)
        else {
            panic!("stable 60 fps should trigger native-gear downgrade");
        };
        controller.do_gear_switch(target, perf, dampen);
        assert_eq!(controller.stable_gear_frames, 0);

        let expected_cooldown = crate::scheduler::fas::pid::scale_frames(
            controller.cfg.upgrade_cooldown_after_downgrade * 2,
            60.0,
        );
        assert_eq!(controller.upgrade_cooldown, expected_cooldown);

        let mut fast = controller_with_policy();
        fast.fps_gears = vec![60.0, 120.0];
        fast.current_target_fps = 60.0;
        fast.perf_index = 0.40;
        fast.upgrade_cooldown = expected_cooldown;
        for _ in 0..20 {
            fast.fps_window.push(100.0);
        }
        assert!(matches!(
            fast.evaluate_gear(100.0, 100.0),
            GearDecision::Upgrade { target: 120.0, .. }
        ));

        controller.perf_index = 0.45;
        for _ in 0..90 {
            controller.upgrade_cooldown = controller.upgrade_cooldown.saturating_sub(1);
            controller.fps_window.push(60.0);
        }
        assert_eq!(controller.upgrade_cooldown, expected_cooldown - 90);
        assert!(matches!(
            controller.evaluate_gear(60.0, 60.0),
            GearDecision::Hold
        ));

        controller.upgrade_cooldown = 0;
        for _ in 0..180 {
            assert!(
                !matches!(
                    controller.evaluate_gear(60.0, 60.0),
                    GearDecision::Upgrade { target: 120.0, .. }
                ),
                "a 60Hz-locked game must not be re-upgraded to 120fps without frame-rate evidence"
            );
        }

        controller.current_target_fps = 120.0;
        controller.perf_index = 0.55;
        controller.fps_window.clear();
        controller.upgrade_confirm_frames = 0;
        controller.downgrade_confirm_frames = 0;
        for _ in 0..20 {
            controller.fps_window.push(60.0);
        }
        let GearDecision::Downgrade {
            target,
            perf,
            dampen,
        } = controller.evaluate_gear(60.0, 60.0)
        else {
            panic!("a repeated stable native gear should downgrade again");
        };
        controller.do_gear_switch(target, perf, dampen);
        assert_eq!(controller.upgrade_cooldown, expected_cooldown * 2);
    }

    #[test]
    fn initial_gear_prefers_60hz_over_max_candidate() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![60.0, 120.0, 144.0, 165.0, 185.0];
        assert_eq!(controller.initial_target_gear(), 60.0);
        controller.current_target_fps = 999.0;
        controller.reset_frame_feedback();
        assert_eq!(controller.current_target_fps, 60.0);
    }

    #[test]
    fn low_perf_upgrade_does_not_skip_two_gears() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![60.0, 90.0, 120.0, 144.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.30;
        for _ in 0..90 {
            controller.fps_window.push(60.0);
        }
        let mut upgraded = false;
        for _ in 0..180 {
            if matches!(
                controller.evaluate_gear(60.0, 60.0),
                GearDecision::Upgrade { target: 90.0, .. }
            ) {
                upgraded = true;
                break;
            }
        }
        assert!(
            upgraded,
            "a 30fps gap is allowed; only multi-gear low-perf jumps are blocked"
        );

        controller.current_target_fps = 60.0;
        controller.perf_index = 0.30;
        controller.upgrade_confirm_frames = 0;
        for _ in 0..180 {
            assert!(
                !matches!(
                    controller.evaluate_gear(60.0, 60.0),
                    GearDecision::Upgrade { target: 120.0, .. }
                ),
                "60→120 without >=110fps evidence must remain blocked"
            );
        }
    }

    #[test]
    fn native_gear_lock_blocks_weak_reupgrade_until_strong_frames() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![30.0, 45.0, 60.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.45;
        for _ in 0..20 {
            controller.fps_window.push(45.5);
        }
        let GearDecision::Downgrade {
            target,
            perf,
            dampen,
        } = controller.evaluate_gear(45.5, 45.5)
        else {
            panic!("stable 45fps must be identified as a native gear");
        };
        assert_eq!(target, 45.0);
        controller.do_gear_switch(target, perf, dampen);
        assert_eq!(controller.native_gear_lock, Some(45.0));

        // 复现 1221 日志：长窗仍 45.7fps、短窗仅回到 ~52fps 时，旧低性能启发式会升回 60；
        // 原生档已封定后必须拒绝，直到真实接近下一档。
        controller.upgrade_cooldown = 0;
        controller.upgrade_confirm_frames = 0;
        controller.downgrade_confirm_frames = 0;
        controller.fps_window.clear();
        for _ in 0..90 {
            controller.fps_window.push(45.7);
        }
        for _ in 0..200 {
            assert!(matches!(
                controller.evaluate_gear(45.7, 52.0),
                GearDecision::Hold
            ));
        }
        assert_eq!(controller.current_target_fps, 45.0);

        controller.fps_window.clear();
        for _ in 0..90 {
            controller.fps_window.push(60.0);
        }
        let mut upgraded = None;
        for _ in 0..40 {
            if let GearDecision::Upgrade {
                target,
                perf,
                dampen,
            } = controller.evaluate_gear(60.0, 60.0)
            {
                upgraded = Some((target, perf, dampen));
                break;
            }
        }
        let (target, perf, dampen) =
            upgraded.expect("real 60fps evidence must leave the 45fps lock");
        assert_eq!(target, 60.0);
        controller.do_gear_switch(target, perf, dampen);
        assert_eq!(controller.native_gear_lock, None);
    }

    #[test]
    fn downgraded_gear_reentry_ignores_weak_frames_and_low_perf_heuristics() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![30.0, 45.0, 60.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.45;
        for _ in 0..20 {
            controller.fps_window.push(45.5);
        }
        let GearDecision::Downgrade {
            target,
            perf,
            dampen,
        } = controller.evaluate_gear(45.5, 45.5)
        else {
            panic!("stable 45fps should downgrade 60 to 45");
        };
        controller.do_gear_switch(target, perf, dampen);
        // 模拟真实 1222-233948：普通降档未命中 native（窗口抖动），退避冷却过期后
        // 45 档在约 50fps 上停留；弱升档路径不得把它反复抬回 60。
        controller.upgrade_cooldown = 0;
        controller.perf_index = 0.30;
        controller.fps_window.clear();
        for _ in 0..90 {
            controller.fps_window.push(50.0);
        }
        for _ in 0..240 {
            assert!(
                matches!(controller.evaluate_gear(50.0, 50.0), GearDecision::Hold),
                "45→60 needs >=55fps evidence after a 60→45 downgrade"
            );
        }
        assert_eq!(controller.current_target_fps, 45.0);

        // 真正达到下一档附近（55+）后才允许重新进去，并保留真实超帧快车道。
        controller.upgrade_confirm_frames = 0;
        controller.fps_window.clear();
        for _ in 0..90 {
            controller.fps_window.push(56.0);
        }
        let mut upgraded = None;
        for _ in 0..80 {
            if let GearDecision::Upgrade { target, .. } = controller.evaluate_gear(56.0, 56.0) {
                upgraded = Some(target);
                break;
            }
        }
        assert_eq!(upgraded, Some(60.0));
    }

    #[test]
    fn stale_frame_reset_preserves_native_lock_and_downgrade_backoff() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![30.0, 45.0, 60.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.45;
        for _ in 0..20 {
            controller.fps_window.push(45.5);
        }
        let GearDecision::Downgrade {
            target,
            perf,
            dampen,
        } = controller.evaluate_gear(45.5, 45.5)
        else {
            panic!("stable 45fps must lock the native gear");
        };
        controller.do_gear_switch(target, perf, dampen);
        let cooldown = controller.upgrade_cooldown;
        let downgrade_count = controller.consecutive_downgrade_count;
        assert!(cooldown > 0);
        assert_eq!(controller.native_gear_lock, Some(45.0));

        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now() - std::time::Duration::from_secs(1));
        controller.update_frame(22_222_222);
        assert_eq!(controller.native_gear_lock, Some(45.0));
        assert_eq!(controller.current_target_fps, 45.0);
        assert_eq!(controller.upgrade_cooldown, cooldown);
        assert_eq!(controller.consecutive_downgrade_count, downgrade_count);

        controller.set_frame_feedback_enabled(false);
        controller.set_frame_feedback_enabled(true);
        assert_eq!(controller.native_gear_lock, Some(45.0));
        assert_eq!(controller.upgrade_cooldown, cooldown);
    }

    #[test]
    fn high_refresh_downgrade_gap_avoids_90_to_75_chatter() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![45.0, 75.0, 90.0];
        controller.current_target_fps = 90.0;
        controller.perf_index = 0.80;
        for _ in 0..20 {
            controller.fps_window.push(79.0);
        }
        assert!(matches!(
            controller.evaluate_gear(79.0, 79.0),
            GearDecision::Hold
        ));
        assert!(!controller.downgrade_boost_active);
        assert_eq!(controller.downgrade_confirm_frames, 0);

        controller.fps_window.clear();
        for i in 0..20 {
            controller
                .fps_window
                .push(if i % 2 == 0 { 65.0 } else { 85.0 });
        }
        assert!(matches!(
            controller.evaluate_gear(75.0, 75.0),
            GearDecision::Hold
        ));
        assert!(controller.downgrade_boost_active);
    }

    #[test]
    fn sub_threshold_downgrade_boost_is_skipped() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![45.0, 75.0, 90.0];
        controller.current_target_fps = 90.0;
        controller.perf_index = 0.898;
        for i in 0..20 {
            controller
                .fps_window
                .push(if i % 2 == 0 { 65.0 } else { 85.0 });
        }
        assert!(matches!(
            controller.evaluate_gear(75.0, 75.0),
            GearDecision::Hold
        ));
        assert_eq!(controller.perf_index, 0.898);
        assert!(!controller.downgrade_boost_active);
        assert_eq!(controller.downgrade_confirm_frames, 1);
    }

    #[test]
    fn downgrade_rescue_never_lowers_existing_perf() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![30.0, 45.0, 60.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.97;
        for i in 0..20 {
            controller
                .fps_window
                .push(if i % 2 == 0 { 40.0 } else { 58.0 });
        }

        assert!(matches!(
            controller.evaluate_gear(49.0, 49.0),
            GearDecision::Hold
        ));
        assert_eq!(controller.perf_index, 0.97);
        assert!(!controller.downgrade_boost_active);
        assert_eq!(controller.downgrade_confirm_frames, 1);

        controller.downgrade_confirm_frames = 0;
        controller.perf_index = 0.80;
        assert!(matches!(
            controller.evaluate_gear(49.0, 49.0),
            GearDecision::Hold
        ));
        assert_eq!(controller.perf_index, 0.90);
        assert!(controller.downgrade_boost_active);
    }

    #[test]
    fn klbqm_like_90fps_drop_does_not_lower_full_perf() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![45.0, 60.0, 75.0, 90.0];
        controller.current_target_fps = 90.0;
        controller.perf_index = 1.0;
        // 1221/1222 卡拉彼丘：90fps 目标正常落在 80–85fps，79.9fps 落在 15% 死区内，
        // 不应再触发 90→75 降档或 P 1.00→0.90 的“加速”。
        for i in 0..20 {
            controller
                .fps_window
                .push(if i % 2 == 0 { 61.0 } else { 98.8 });
        }

        assert!(matches!(
            controller.evaluate_gear(79.9, 79.9),
            GearDecision::Hold
        ));
        assert_eq!(controller.perf_index, 1.0);
        assert!(!controller.downgrade_boost_active);
        assert_eq!(controller.downgrade_confirm_frames, 0);

        // 真正跌破死区时，P=1.00 也只能进入降档确认，不能被 boost 压成 0.90。
        controller.fps_window.clear();
        for i in 0..20 {
            controller
                .fps_window
                .push(if i % 2 == 0 { 61.0 } else { 89.0 });
        }
        assert!(matches!(
            controller.evaluate_gear(75.0, 75.0),
            GearDecision::Hold
        ));
        assert_eq!(controller.perf_index, 1.0);
        assert!(!controller.downgrade_boost_active);
        assert_eq!(controller.downgrade_confirm_frames, 1);
    }

    #[test]
    fn warmup_counts_only_valid_frames_and_defers_pid() {
        let mut controller = controller_with_policy();
        controller.update_frame(0);
        controller.update_frame(1);
        controller.update_frame(u64::MAX);
        assert_eq!(controller.warmup_remaining, FRAME_FEEDBACK_WARMUP_FRAMES);
        for _ in 0..FRAME_FEEDBACK_WARMUP_FRAMES {
            controller.update_frame(16_666_667);
        }
        assert_eq!(controller.warmup_remaining, 0);
        assert_eq!(controller.ema_actual_ms, 0.0);
        assert_eq!(
            controller.fps_window.count(),
            FRAME_FEEDBACK_WARMUP_FRAMES as usize
        );
    }

    #[test]
    fn suspended_feedback_does_not_consume_frames() {
        let mut controller = controller_with_policy();
        controller.set_frame_feedback_enabled(false);
        controller.update_frame(16_666_667);
        assert_eq!(controller.warmup_remaining, FRAME_FEEDBACK_WARMUP_FRAMES);
        assert_eq!(controller.current_fps(), None);
    }

    #[test]
    fn load_only_applies_lower_frequency_without_foreground_util() {
        let mut controller = controller_with_policy();
        controller.set_frame_feedback_enabled(false);
        controller.update_cpu_util(1.0);
        controller.update_core_utils(&[0.1]);
        controller.update_load_control();
        assert!(controller.policies[0].current_freq < 500);
        assert!(controller.perf_index <= controller.effective_perf_floor());
    }

    #[test]
    fn load_only_temperature_enforces_cap_below_floor() {
        let mut controller = controller_with_policy();
        controller.set_frame_feedback_enabled(false);
        controller.cfg.core_temp_throttle_perf = 0.1;
        controller.set_temp_threshold(40.0);
        controller.set_temperature(41.0);
        controller.update_core_utils(&[1.0]);
        controller.update_load_control();
        assert!(controller.thermal_hold);
        assert!(controller.perf_index <= 0.1);
        assert_eq!(controller.policies[0].current_freq, 100);
    }

    #[test]
    fn stale_frame_stream_returns_to_load_control() {
        let mut controller = controller_with_policy();
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now() - std::time::Duration::from_secs(1));
        controller.perf_index = 1.0;
        controller.update_core_utils(&[0.1]);
        controller.update_load_control();
        assert!(controller.policies[0].current_freq < 500);
    }

    #[test]
    fn normal_feedback_load_event_does_not_touch_frequency_path() {
        let mut controller = controller_with_policy();
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now());
        controller.perf_index = 0.7;
        controller.policies[0].freq_hold_frames = 2;
        controller.update_core_utils(&[0.9]);
        controller.update_load_control();
        // 正常帧反馈路径不得 apply_freqs：freq_hold_frames 不递减、perf 不被负载改写
        assert_eq!(controller.policies[0].freq_hold_frames, 2);
        assert_eq!(controller.perf_index, 0.7);
    }

    #[test]
    fn load_only_floor_uses_config_base_without_target_bonus() {
        let mut controller = controller_with_policy();
        controller.set_frame_feedback_enabled(false);
        controller.fps_gears = vec![60.0, 144.0];
        controller.current_target_fps = 144.0;
        controller.cfg.perf_floor = 0.10;
        controller.cfg.perf_ceil = 0.90;
        controller.update_core_utils(&[0.0]);
        controller.update_load_control();
        // 地板用配置 base 0.10，不叠加 144fps 的 target_fps bonus（否则为 0.35）
        assert!(controller.effective_perf_floor() > controller.cfg.perf_floor);
        assert!((controller.perf_index - 0.10).abs() < 1e-6);
    }

    #[test]
    fn ai_floor_bias_is_consistent_between_frame_and_load_only_paths() {
        let mut controller = controller_with_policy();
        controller.cfg.perf_floor = 0.10;
        controller.cfg.perf_ceil = 0.60;
        controller.current_target_fps = 120.0;
        controller.set_ai_bias(0.05, 0.0);
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now());

        // 帧反馈路径：base 0.10 + 120fps bonus 0.24 + AI 偏置 0.05 = 0.39
        assert!((controller.effective_perf_floor() - 0.39).abs() < 1e-6);
        let frame_snapshot = controller.ai_snapshot();
        assert!(!frame_snapshot.load_only);
        assert!((frame_snapshot.perf_floor - 0.39).abs() < 1e-6);

        // load-only 路径：base 0.10 + AI 偏置 0.05，不带 target_fps bonus；快照与实际 floor 必须一致
        controller.set_frame_feedback_enabled(false);
        assert!((controller.load_control_floor() - 0.15).abs() < 1e-6);
        let load_snapshot = controller.ai_snapshot();
        assert!(load_snapshot.load_only);
        assert!((load_snapshot.perf_floor - 0.15).abs() < 1e-6);
    }

    #[test]
    fn current_fps_hidden_during_warmup_and_stale() {
        let mut controller = controller_with_policy();
        controller.fps_window.push(120.0);
        assert_eq!(controller.current_fps(), None);
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now());
        assert!(controller.current_fps().is_some());
        controller.last_frame_at = Some(Instant::now() - std::time::Duration::from_secs(1));
        assert_eq!(controller.current_fps(), None);
    }

    #[test]
    fn stale_fallback_discards_old_stats_and_restarts_warmup() {
        let mut controller = controller_with_policy();
        controller.warmup_remaining = 0;
        controller.jank_streak = 4;
        controller.ema_actual_ms = 33.0;
        controller.fps_window.push(999.0);
        controller.last_frame_at = Some(Instant::now() - std::time::Duration::from_secs(1));
        controller.update_frame(16_666_667);
        // stale 后首个有效帧重置为预热，且不把旧 999 fps 并进新窗口
        assert_eq!(
            controller.warmup_remaining,
            FRAME_FEEDBACK_WARMUP_FRAMES - 1
        );
        assert_eq!(controller.fps_window.count(), 1);
        assert_eq!(controller.jank_streak, 0);
        assert_eq!(controller.ema_actual_ms, 0.0);
    }

    #[test]
    fn warmup_has_short_startup_grace_before_open_loop_warning() {
        let mut controller = controller_with_policy();
        assert!(controller.uses_load_control());
        assert!(!controller.frame_feedback_silent());
        controller.update_core_utils(&[0.2]);
        controller.update_load_control();
        assert!(!controller.load_only_warned);

        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now() - FRAME_FEEDBACK_STALE);
        assert!(controller.frame_feedback_silent());
        controller.update_load_control();
        assert!(controller.load_only_warned);

        controller.set_frame_feedback_enabled(false);
        assert!(controller.frame_feedback_silent());
    }

    #[test]
    fn consecutive_valid_frames_advance_warmup_without_restart() {
        let mut controller = controller_with_policy();
        controller.warmup_remaining = 0;
        controller.last_frame_at = Some(Instant::now() - std::time::Duration::from_secs(1));
        controller.update_frame(16_666_667);
        controller.update_frame(16_666_667);
        assert_eq!(
            controller.warmup_remaining,
            FRAME_FEEDBACK_WARMUP_FRAMES - 2
        );
    }

    #[test]
    fn resume_clears_gear_jank_and_frame_history() {
        let mut controller = controller_with_policy();
        controller.current_target_fps = 30.0;
        controller.fps_gears = vec![60.0, 120.0];
        controller.jank_streak = 5;
        controller.ema_actual_ms = 40.0;
        controller.fps_window.push(30.0);
        controller.set_frame_feedback_enabled(false);
        controller.set_frame_feedback_enabled(true);
        assert_eq!(controller.current_fps(), None);
        assert_eq!(controller.jank_streak, 0);
        assert_eq!(controller.ema_actual_ms, 0.0);
        assert_eq!(
            controller.current_target_fps,
            controller.initial_target_gear()
        );
        assert_eq!(controller.current_target_fps, 60.0);
        assert_eq!(controller.warmup_remaining, FRAME_FEEDBACK_WARMUP_FRAMES);
    }

    #[test]
    fn resume_keeps_configured_gear_within_gear_set() {
        let mut controller = controller_with_policy();
        controller.fps_gears = vec![30.0, 60.0, 120.0];
        controller.current_target_fps = 30.0;
        controller.set_frame_feedback_enabled(false);
        controller.set_frame_feedback_enabled(true);
        assert_eq!(controller.current_target_fps, 30.0);
        assert_eq!(controller.warmup_remaining, FRAME_FEEDBACK_WARMUP_FRAMES);
    }

    #[test]
    fn unchanged_feedback_does_not_restart_warmup() {
        let mut controller = controller_with_policy();
        controller.update_frame(16_666_667);
        controller.set_frame_feedback_enabled(true);
        assert_eq!(
            controller.warmup_remaining,
            FRAME_FEEDBACK_WARMUP_FRAMES - 1
        );
        assert_eq!(controller.fps_window.count(), 1);
    }

    #[test]
    fn load_only_uses_each_clusters_demand() {
        let mut controller = controller_with_policy();
        controller.policies.push(PolicyController::new(
            FastWriter::new(writable_test_path("max")),
            FastWriter::new(writable_test_path("min")),
            vec![100, 200, 300, 400, 500],
            1,
            ClusterProfile::default(),
            500,
            1,
        ));
        controller.policies[1].cpu_ids = vec![1];
        controller.set_frame_feedback_enabled(false);
        controller.update_core_utils(&[0.1, 1.0]);
        controller.update_load_control();
        assert!(controller.policies[0].current_freq < controller.policies[1].current_freq);
        assert_eq!(controller.policies[1].current_freq, 500);
    }

    // [perf_lock] 性能优先档：util 软封顶 / PID 衰减 / 卡顿冷却三条下调路径全部失效，写频恒为最高档
    #[test]
    fn perf_lock_keeps_max_freq_under_util_cap_and_jank() {
        let mut controller = controller_with_policy();
        controller.cfg.perf_lock = true;
        controller.perf_index = 0.30;
        controller.jank_cooldown = 30;
        controller.update_cpu_util(0.10);
        controller.apply_freqs();
        assert_eq!(controller.perf_index, 1.0);
        assert_eq!(controller.policies[0].current_freq, 500);
    }

    // [perf_lock] 帧源静默转开环（load_only）时也不再按 max(core_utils) 下探频率
    #[test]
    fn perf_lock_bypasses_load_only_demand() {
        let mut controller = controller_with_policy();
        controller.cfg.perf_lock = true;
        controller.set_frame_feedback_enabled(false);
        controller.update_core_utils(&[0.05]);
        controller.update_load_control();
        assert_eq!(controller.policies[0].current_freq, 500);
    }

    // [perf_lock] target_fps 偏移关闭：避免日志里的目标帧率被 util 拖到 57fps
    #[test]
    fn perf_lock_freezes_target_fps_offset() {
        let mut controller = controller_with_policy();
        controller.cfg.perf_lock = true;
        controller.ema_fg_util = 0.30;
        controller.util_sample_timer =
            std::time::Instant::now() - std::time::Duration::from_secs(2);
        for _ in 0..20 {
            controller.adjust_target_for_util();
        }
        assert_eq!(controller.target_fps_offset, 0.0);
    }

    // [perf_lock] 稳态衰减整段跳过：perf 不再随「连续正常帧」下探
    #[test]
    fn perf_lock_skips_steady_decay() {
        let mut controller = controller_with_policy();
        controller.cfg.perf_lock = true;
        controller.perf_index = 0.95;
        controller.consecutive_normal_frames = 100_000;
        controller.apply_steady_decay(60.0);
        assert_eq!(controller.perf_index, 0.95);
    }

    #[test]
    fn faps_skips_steady_decay_and_target_fps_offset() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.perf_index = 0.95;
        controller.consecutive_normal_frames = 100_000;
        controller.apply_steady_decay(90.0);
        assert_eq!(controller.perf_index, 0.95);

        controller.ema_fg_util = 0.30;
        controller.util_sample_timer =
            std::time::Instant::now() - std::time::Duration::from_secs(2);
        for _ in 0..30 {
            controller.adjust_target_for_util();
        }
        assert_eq!(controller.target_fps_offset, 0.0);
    }

    #[test]
    fn faps_keeps_high_floor_when_frame_feedback_unavailable() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.cfg.perf_cold_boot = 0.85;
        controller.set_frame_feedback_enabled(false);
        controller.update_cpu_util(0.05);
        controller.update_core_utils(&[0.05]);
        controller.update_load_control();
        assert!(controller.perf_index >= 0.85 - 1e-6);
        assert!(controller.policies[0].current_freq >= 400);
    }

    #[test]
    fn faps_bypasses_util_soft_cap() {
        let mut normal = controller_with_policy();
        normal.perf_index = 0.90;
        normal.ema_fg_util = 0.30;
        normal.apply_freqs();

        let mut faps = controller_with_policy();
        faps.cfg.faps = true;
        faps.perf_index = 0.90;
        faps.ema_fg_util = 0.30;
        faps.apply_freqs();

        assert!(
            faps.policies[0].current_freq > normal.policies[0].current_freq,
            "FAPS must not let util soft cap pull down its target frequency"
        );
    }

    #[test]
    fn faps_boosts_immediately_on_frame_drop() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.current_target_fps = 60.0;
        controller.refresh_cached_values();
        controller.perf_index = 0.30;
        for _ in 0..10 {
            controller.fps_window.push(56.0);
        }
        controller.ema_actual_ms = 18.0;
        let act = controller.update_pid_and_jank(18.0);
        assert_eq!(act, "faps-boost");
        assert!(controller.perf_index >= controller.cfg.perf_cold_boot - 1e-6);
        assert!(controller.jank_cooldown > 0);
        assert!(controller.post_jank_guard_frames > 0);
    }

    #[test]
    fn faps_pid_decay_stops_at_high_floor() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.cfg.perf_cold_boot = 0.85;
        controller.fps_gears = vec![60.0];
        controller.current_target_fps = 60.0;
        controller.reset_frame_feedback();
        controller.warmup_remaining = 0;
        controller.init_time = std::time::Instant::now() - std::time::Duration::from_secs(10);
        controller.perf_index = 1.0;
        controller.ema_actual_ms = 15.5;

        for _ in 0..240 {
            controller.last_frame_at = Some(std::time::Instant::now());
            controller.update_frame(15_500_000);
        }

        assert!(
            controller.perf_index < 0.90,
            "normal frames should still let PID decay"
        );
        assert!(
            controller.perf_index >= controller.cfg.perf_cold_boot - 1e-6,
            "FAPS PID decay must stop at perf_cold_boot"
        );
    }

    #[test]
    fn faps_mild_drop_keeps_raising_perf_above_floor() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.cfg.perf_cold_boot = 0.85;
        controller.fps_gears = vec![60.0];
        controller.current_target_fps = 60.0;
        controller.reset_frame_feedback();
        controller.warmup_remaining = 0;
        controller.init_time = std::time::Instant::now() - std::time::Duration::from_secs(10);
        controller.last_frame_at = Some(std::time::Instant::now());
        controller.perf_index = controller.cfg.perf_cold_boot;
        controller.ema_actual_ms = 16.0;
        for _ in 0..120 {
            controller.fps_window.push(60.0);
        }

        controller.update_frame(18_000_000);

        assert!(
            controller.perf_index > controller.cfg.perf_cold_boot + 0.01,
            "mild over-budget frame must continue boosting above the FAPS floor"
        );
        assert!(controller.jank_cooldown > 0);
        assert!(controller.post_jank_guard_frames > 0);
    }

    #[test]
    fn faps_does_not_accept_performance_drop_as_gear_downgrade() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.fps_gears = vec![30.0, 60.0];
        controller.current_target_fps = 60.0;
        for _ in 0..120 {
            controller.fps_window.push(48.0);
        }
        assert!(matches!(
            controller.evaluate_gear(48.0, 48.0),
            GearDecision::Hold
        ));
        assert_eq!(controller.current_target_fps, 60.0);
    }

    #[test]
    fn faps_still_accepts_stable_native_gear_downgrade() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.fps_gears = vec![30.0, 45.0, 60.0];
        controller.current_target_fps = 60.0;
        for _ in 0..119 {
            controller.fps_window.push(45.5);
        }
        assert!(matches!(
            controller.evaluate_gear(45.5, 45.5),
            GearDecision::Hold
        ));
        controller.fps_window.push(45.5);
        assert!(matches!(
            controller.evaluate_gear(45.5, 45.5),
            GearDecision::Downgrade { target, .. } if target == 45.0
        ));
    }

    #[test]
    fn faps_upgrades_on_real_overshoot_even_with_high_perf() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.fps_gears = vec![60.0, 120.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.90;
        for _ in 0..20 {
            controller.fps_window.push(120.0);
        }
        assert!(matches!(
            controller.evaluate_gear(120.0, 120.0),
            GearDecision::Upgrade { target, .. } if target == 120.0
        ));
    }

    #[test]
    fn faps_does_not_use_low_perf_upgrade_without_fps_evidence() {
        let mut controller = controller_with_policy();
        controller.cfg.faps = true;
        controller.fps_gears = vec![60.0, 90.0];
        controller.current_target_fps = 60.0;
        controller.perf_index = 0.30;
        for _ in 0..90 {
            controller.fps_window.push(60.0);
        }
        for _ in 0..200 {
            assert!(matches!(
                controller.evaluate_gear(60.0, 60.0),
                GearDecision::Hold
            ));
        }
    }
}
