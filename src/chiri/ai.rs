//! ai.rs: [schema] [model] [input] [proposal] [runtime] [log] [tests]
//!
//! ChiRi 慢速 AI 调度辅助层（影子优先）：
//! - 模型：纯 Rust 微型 MLP（20 维归一化特征 → 8 个 tanh 隐单元 → 7 个 tanh 输出），权重编译期内嵌于
//!   `module/config/normal/ai_model.yaml`，运行一次约数微秒级，复用 scheduler_ipc 现有 1s 遥测快照，不新增线程/定时器。
//! - 输入：模式/前台/屏幕状态、温度/热 cap、PSI、GPU/电池、逐核 util、BPF 统计、FAS 控制器快照、CLG/Tuned 有效参数、
//!   EEM 曲线与亲和配置、activity 覆盖开关。
//! - 输出：7 个受限偏置（区间由 `normal/ai.yaml` 的 limits 与代码硬上限双重钳制），分别适配 CLG / Tuned / FAS / EEM：
//!   CLG 只动 up_threshold / headroom / steady_decay_step；Tuned 只动 headroom / steady_decay_step；
//!   FAS 只动有效 perf floor / 温度保护阈值；EEM 只动跨簇迁移滞回。**绝不改 perf_ceil**（保留随时到最高频的硬约束）。
//! - 控制总闸：`AiConfig.control_enabled` 默认 false。关闭时所有建议只落日志，不调用任何消费者 setter；
//!   控制管线本身已接入各 governor（见 `apply_proposal`），待观察阶段确认后再改开关并重建。

use serde::{Deserialize, Serialize};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::chiri::affinity::AffinityManager;
use crate::chiri::config::Config;
use crate::chiri::cpu_load_governor::CpuLoadGovernor;
use crate::chiri::fas_manager::FasManager;
use crate::chiri::tuned::TunedGovernor;
use crate::monitor::config::ActivityParamOverride;

// [schema]

/// 特征/日志 schema 版本：特征顺序或归一化口径变化时必须递增，并同步 ai_model.yaml 的 schema。
pub const SCHEMA_VERSION: u32 = 1;
pub const FEATURE_DIM: usize = 20;
pub const OUTPUT_DIM: usize = 7;

/// 特征顺序（必须与 ai_model.yaml 的 features 逐项一致，加载时校验）。
pub const FEATURE_NAMES: [&str; FEATURE_DIM] = [
    "screen_on",
    "batt_temp_n",
    "cpu_temp_n",
    "thermal_cap",
    "thermal_free_above",
    "psi_cpu_n",
    "psi_io_n",
    "gpu_busy_n",
    "max_core_util",
    "mean_core_util",
    "fas_active",
    "fas_perf_index",
    "fas_fps_deficit",
    "batt_power_n",
    "eem_available",
    "migrations_n",
    "clg_up_threshold",
    "headroom_n",
    "steady_decay_step_n",
    "eem_hysteresis_n",
];

/// 输出顺序（必须与 ai_model.yaml 的 outputs 逐项一致，加载时校验）。
pub const OUTPUT_NAMES: [&str; OUTPUT_DIM] = [
    "clg_up_threshold_delta",
    "clg_headroom_delta",
    "tuned_headroom_delta",
    "steady_decay_step_delta",
    "fas_perf_floor_delta",
    "fas_temp_threshold_delta_c",
    "eem_hysteresis_delta",
];

// [model]

#[derive(Debug, Clone, Deserialize)]
struct AiConfigFile {
    #[serde(default)]
    ai: AiConfig,
}

/// 运行配置（module/config/normal/ai.yaml）：影子观察默认开，控制总闸默认关。
#[derive(Debug, Clone, Deserialize)]
pub struct AiConfig {
    #[serde(default = "crate::utils::default_true")]
    pub shadow_enabled: bool,
    #[serde(default)]
    pub control_enabled: bool,
    #[serde(default)]
    pub limits: AiLimits,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            shadow_enabled: true,
            control_enabled: false,
            limits: AiLimits::default(),
        }
    }
}

/// 单次建议的允许幅值（先于消费者侧范围钳制）。代码仍会再做一层硬上限，防配置误写放大。
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct AiLimits {
    pub clg_up_threshold_delta: f32,
    pub clg_headroom_delta: f32,
    pub tuned_headroom_delta: f32,
    pub steady_decay_step_delta: f32,
    pub fas_perf_floor_delta: f32,
    pub fas_temp_threshold_delta_c: f32,
    pub eem_hysteresis_delta: f32,
}

impl Default for AiLimits {
    fn default() -> Self {
        Self {
            clg_up_threshold_delta: 0.08,
            clg_headroom_delta: 0.10,
            tuned_headroom_delta: 0.10,
            steady_decay_step_delta: 0.02,
            fas_perf_floor_delta: 0.05,
            fas_temp_threshold_delta_c: 2.0,
            eem_hysteresis_delta: 0.05,
        }
    }
}

impl AiLimits {
    /// 规范化为有限绝对值并套硬上限（比任何合理配置都更紧，避免手改 yaml 产生过大偏置）。
    fn normalize(&mut self) {
        self.clg_up_threshold_delta = norm_abs(self.clg_up_threshold_delta, 0.10);
        self.clg_headroom_delta = norm_abs(self.clg_headroom_delta, 0.15);
        self.tuned_headroom_delta = norm_abs(self.tuned_headroom_delta, 0.15);
        self.steady_decay_step_delta = norm_abs(self.steady_decay_step_delta, 0.03);
        self.fas_perf_floor_delta = norm_abs(self.fas_perf_floor_delta, 0.08);
        self.fas_temp_threshold_delta_c = norm_abs(self.fas_temp_threshold_delta_c, 3.0);
        self.eem_hysteresis_delta = norm_abs(self.eem_hysteresis_delta, 0.10);
    }
}

fn norm_abs(v: f32, hard_cap: f32) -> f32 {
    if !v.is_finite() {
        0.0
    } else {
        v.abs().min(hard_cap)
    }
}

#[derive(Debug, Clone, Deserialize)]
struct ModelFile {
    #[serde(default)]
    model: ModelSpec,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ModelSpec {
    #[serde(default)]
    id: String,
    #[serde(default)]
    schema: u32,
    #[serde(default = "default_activation")]
    activation: String,
    #[serde(default)]
    input_dim: usize,
    #[serde(default)]
    hidden_dim: usize,
    #[serde(default)]
    output_dim: usize,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default)]
    outputs: Vec<String>,
    #[serde(default)]
    w1: Vec<Vec<f32>>,
    #[serde(default)]
    b1: Vec<f32>,
    #[serde(default)]
    w2: Vec<Vec<f32>>,
    #[serde(default)]
    b2: Vec<f32>,
}

fn default_activation() -> String {
    "tanh".to_string()
}

/// 校验后的微型 MLP：所有参数与形状在加载时一次性检查完，运行期热路径只做乘法与 tanh。
#[derive(Debug, Clone)]
struct MlpModel {
    id: String,
    schema: u32,
    input_dim: usize,
    hidden_dim: usize,
    output_dim: usize,
    w1: Vec<f32>,
    b1: Vec<f32>,
    w2: Vec<f32>,
    b2: Vec<f32>,
}

impl MlpModel {
    fn from_spec(spec: ModelSpec) -> Result<Self, String> {
        if spec.schema != SCHEMA_VERSION {
            return Err(format!("model schema {} != {SCHEMA_VERSION}", spec.schema));
        }
        if spec.id.trim().is_empty() {
            return Err("model id is empty".to_string());
        }
        if !spec.activation.eq_ignore_ascii_case("tanh") {
            return Err(format!("unsupported activation '{}'", spec.activation));
        }
        if spec.input_dim != FEATURE_DIM {
            return Err(format!("input_dim {} != {FEATURE_DIM}", spec.input_dim));
        }
        if spec.output_dim != OUTPUT_DIM {
            return Err(format!("output_dim {} != {OUTPUT_DIM}", spec.output_dim));
        }
        if spec.hidden_dim == 0 || spec.hidden_dim > 64 {
            return Err(format!("hidden_dim {} out of 1..=64", spec.hidden_dim));
        }
        if spec.features.as_slice() != FEATURE_NAMES.as_slice() {
            return Err("feature names/order do not match schema".to_string());
        }
        if spec.outputs.as_slice() != OUTPUT_NAMES.as_slice() {
            return Err("output names/order do not match schema".to_string());
        }
        if spec.w1.len() != spec.hidden_dim || spec.w1.iter().any(|row| row.len() != FEATURE_DIM) {
            return Err("w1 shape mismatch".to_string());
        }
        if spec.b1.len() != spec.hidden_dim {
            return Err("b1 shape mismatch".to_string());
        }
        if spec.w2.len() != OUTPUT_DIM || spec.w2.iter().any(|row| row.len() != spec.hidden_dim) {
            return Err("w2 shape mismatch".to_string());
        }
        if spec.b2.len() != OUTPUT_DIM {
            return Err("b2 shape mismatch".to_string());
        }
        let w1: Vec<f32> = spec.w1.into_iter().flatten().collect();
        let w2: Vec<f32> = spec.w2.into_iter().flatten().collect();
        if w1
            .iter()
            .chain(&spec.b1)
            .chain(&w2)
            .chain(&spec.b2)
            .any(|v| !v.is_finite())
        {
            return Err("model weights contain non-finite values".to_string());
        }
        Ok(Self {
            id: spec.id,
            schema: spec.schema,
            input_dim: spec.input_dim,
            hidden_dim: spec.hidden_dim,
            output_dim: spec.output_dim,
            w1,
            b1: spec.b1,
            w2,
            b2: spec.b2,
        })
    }

    /// 前向推理：输入先 sanitize（非有限 → 0），输出 tanh 限制在 [-1,1]。
    fn forward(&self, input: &[f32; FEATURE_DIM]) -> [f32; OUTPUT_DIM] {
        debug_assert_eq!(self.input_dim, FEATURE_DIM);
        debug_assert_eq!(self.output_dim, OUTPUT_DIM);
        let mut hidden = vec![0.0_f32; self.hidden_dim];
        for j in 0..self.hidden_dim {
            let row = &self.w1[j * FEATURE_DIM..(j + 1) * FEATURE_DIM];
            let mut acc = self.b1[j];
            for (w, x) in row.iter().zip(input.iter()) {
                acc += *w * *x;
            }
            hidden[j] = acc.tanh();
        }
        let mut out = [0.0_f32; OUTPUT_DIM];
        for k in 0..OUTPUT_DIM {
            let row = &self.w2[k * self.hidden_dim..(k + 1) * self.hidden_dim];
            let mut acc = self.b2[k];
            for (w, h) in row.iter().zip(hidden.iter()) {
                acc += *w * *h;
            }
            out[k] = acc.tanh();
        }
        out
    }
}

// [features]

/// 建议值（已乘上限、已钳制）；控制管线消费此结构。
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq)]
pub struct AiProposal {
    pub clg_up_threshold_delta: f32,
    pub clg_headroom_delta: f32,
    pub tuned_headroom_delta: f32,
    pub steady_decay_step_delta: f32,
    pub fas_perf_floor_delta: f32,
    pub fas_temp_threshold_delta_c: f32,
    pub eem_hysteresis_delta: f32,
}

impl AiProposal {
    fn from_raw(raw: &[f32; OUTPUT_DIM], limits: &AiLimits) -> Self {
        let scale = |i: usize, limit: f32| {
            let y = if raw[i].is_finite() {
                raw[i].clamp(-1.0, 1.0)
            } else {
                0.0
            };
            (y * limit.abs()).clamp(-limit.abs(), limit.abs())
        };
        Self {
            clg_up_threshold_delta: scale(0, limits.clg_up_threshold_delta),
            clg_headroom_delta: scale(1, limits.clg_headroom_delta),
            tuned_headroom_delta: scale(2, limits.tuned_headroom_delta),
            steady_decay_step_delta: scale(3, limits.steady_decay_step_delta),
            fas_perf_floor_delta: scale(4, limits.fas_perf_floor_delta),
            fas_temp_threshold_delta_c: scale(5, limits.fas_temp_threshold_delta_c),
            eem_hysteresis_delta: scale(6, limits.eem_hysteresis_delta),
        }
    }

    /// CLG 侧偏置（up_threshold / headroom_factor / steady_decay_step）。
    pub fn clg_bias(&self) -> ClgAiBias {
        ClgAiBias {
            up_threshold_delta: self.clg_up_threshold_delta,
            headroom_delta: self.clg_headroom_delta,
            steady_decay_step_delta: self.steady_decay_step_delta,
        }
    }

    /// Tuned 侧偏置（headroom / steady_decay_step）。
    pub fn tuned_bias(&self) -> TunedAiBias {
        TunedAiBias {
            headroom_delta: self.tuned_headroom_delta,
            steady_decay_step_delta: self.steady_decay_step_delta,
        }
    }

    /// FAS 侧偏置（有效 perf floor / 温度保护阈值）。
    pub fn fas_bias(&self) -> FasAiBias {
        FasAiBias {
            perf_floor_delta: self.fas_perf_floor_delta,
            temp_threshold_delta_c: self.fas_temp_threshold_delta_c,
        }
    }
}

/// 消费者侧偏置类型（由各 governor 独立钳制，作为第二层安全边界）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ClgAiBias {
    pub up_threshold_delta: f32,
    pub headroom_delta: f32,
    pub steady_decay_step_delta: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TunedAiBias {
    pub headroom_delta: f32,
    pub steady_decay_step_delta: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FasAiBias {
    pub perf_floor_delta: f32,
    pub temp_threshold_delta_c: f32,
}

/// 把 CLG 偏置叠加到一份 CpuLoadGovernorConfig 上（消费者侧第二层钳制；绝不改 perf_ceil / perf_floor）。
/// 只动 up_threshold / headroom_factor / steady_decay_step；up_threshold 与 down_threshold 保持最小滞回间隔。
pub fn apply_clg_bias_to_config(
    cfg: &mut crate::chiri::config::CpuLoadGovernorConfig,
    bias: ClgAiBias,
) {
    let up_delta = sanitize_delta(bias.up_threshold_delta, 0.10);
    if up_delta != 0.0 {
        // 不允许 AI 反向抬高阈值（极端配置下 down 接近 up 时 clamp 下限不得高于原值），也不得跌破
        // down_threshold，保持升降频滞回顺序；只允许在 [down, 1.0] 内按偏置移动。
        let lo = cfg.down_threshold.min(cfg.up_threshold);
        cfg.up_threshold = (cfg.up_threshold + up_delta).clamp(lo, 1.0);
        if cfg.down_threshold > cfg.up_threshold {
            cfg.down_threshold = cfg.up_threshold;
        }
    }
    let head_delta = sanitize_delta(bias.headroom_delta, 0.15);
    if head_delta != 0.0 {
        cfg.headroom_factor = (cfg.headroom_factor + head_delta).clamp(1.0, 3.0);
    }
    let sd_delta = sanitize_delta(bias.steady_decay_step_delta, 0.03);
    if sd_delta != 0.0 {
        cfg.steady_decay_step = (cfg.steady_decay_step + sd_delta).clamp(0.0, 0.1);
    }
}

/// 把 Tuned 偏置叠加到一份 SpecialTunedConfig 上（消费者侧第二层钳制；绝不改 perf_ceil / perf_floor）。
/// 只动 headroom / steady_decay_step；per_cluster 显式 headroom 同步叠加，避免簇级覆盖绕开偏置。
pub fn apply_tuned_bias_to_config(
    cfg: &mut crate::chiri::config::SpecialTunedConfig,
    bias: TunedAiBias,
) {
    let head_delta = sanitize_delta(bias.headroom_delta, 0.15);
    if head_delta != 0.0 {
        cfg.headroom = (cfg.headroom + head_delta).clamp(0.5, 2.0);
        for ov in cfg.per_cluster.values_mut() {
            if let Some(v) = ov.headroom {
                ov.headroom = Some((v + head_delta).clamp(0.5, 2.0));
            }
        }
    }
    let sd_delta = sanitize_delta(bias.steady_decay_step_delta, 0.03);
    if sd_delta != 0.0 {
        cfg.steady_decay_step = (cfg.steady_decay_step + sd_delta).clamp(0.0, 0.1);
    }
}

fn sanitize_delta(v: f32, hard_cap: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-hard_cap, hard_cap)
    } else {
        0.0
    }
}

/// 当前模式的有效参数快照（日志里用于离线对齐与训练）。
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct AiModeParams {
    #[serde(rename = "up", skip_serializing_if = "Option::is_none")]
    pub clg_up_threshold: Option<f32>,
    #[serde(rename = "down", skip_serializing_if = "Option::is_none")]
    pub clg_down_threshold: Option<f32>,
    #[serde(rename = "head", skip_serializing_if = "Option::is_none")]
    pub headroom: Option<f32>,
    #[serde(rename = "smooth", skip_serializing_if = "Option::is_none")]
    pub util_smoothing: Option<f32>,
    #[serde(rename = "hyst", skip_serializing_if = "Option::is_none")]
    pub hysteresis: Option<f32>,
    #[serde(rename = "sd", skip_serializing_if = "Option::is_none")]
    pub steady_decay_step: Option<f32>,
    #[serde(rename = "tdd", skip_serializing_if = "Option::is_none")]
    pub steady_decay_target_ratio: Option<f32>,
    #[serde(rename = "pfloor", skip_serializing_if = "Option::is_none")]
    pub perf_floor: Option<f32>,
    #[serde(rename = "pceil", skip_serializing_if = "Option::is_none")]
    pub perf_ceil: Option<f32>,
}

impl AiModeParams {
    /// 从当前 Config + activity 覆盖构造“实际生效”的参数快照（activity 覆盖优先，与 CLG/Tuned 热路径一致）。
    pub fn from_config(cfg: &Config, mode: &str, activity: Option<&ActivityParamOverride>) -> Self {
        if let Some(m) = cfg.get_mode(mode) {
            let c = &m.cpu_load_governor;
            let headroom = activity
                .and_then(|o| o.headroom)
                .unwrap_or(c.headroom_factor);
            let smoothing = activity
                .and_then(|o| o.util_smoothing)
                .unwrap_or(c.util_smoothing);
            let hysteresis = activity
                .and_then(|o| o.hysteresis)
                .unwrap_or(c.write_deadzone);
            return Self {
                clg_up_threshold: Some(c.up_threshold),
                clg_down_threshold: Some(c.down_threshold),
                headroom: Some(headroom),
                util_smoothing: Some(smoothing),
                hysteresis: Some(hysteresis),
                steady_decay_step: Some(c.steady_decay_step),
                steady_decay_target_ratio: Some(c.steady_decay_target_ratio),
                perf_floor: Some(c.perf_floor),
                perf_ceil: Some(c.perf_ceil),
            };
        }
        if crate::common::is_special_mode(mode) {
            let p = cfg.get_tuned_profile(mode);
            let headroom = activity.and_then(|o| o.headroom).unwrap_or(p.headroom);
            let smoothing = activity
                .and_then(|o| o.util_smoothing)
                .unwrap_or(p.util_smoothing);
            let hysteresis = activity.and_then(|o| o.hysteresis).unwrap_or(p.hysteresis);
            return Self {
                clg_up_threshold: None,
                clg_down_threshold: None,
                headroom: Some(headroom),
                util_smoothing: Some(smoothing),
                hysteresis: Some(hysteresis),
                steady_decay_step: Some(p.steady_decay_step),
                steady_decay_target_ratio: Some(p.steady_decay_target_ratio),
                perf_floor: Some(p.perf_floor),
                perf_ceil: Some(p.perf_ceil),
            };
        }
        Self::default()
    }
}

/// FAS 控制器只读快照（用于 AI 特征/日志与离线回放）。
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct FasAiSnapshot {
    #[serde(rename = "fps", skip_serializing_if = "Option::is_none")]
    pub fps: Option<f32>,
    #[serde(rename = "tgt")]
    pub target_fps: f32,
    #[serde(rename = "perf")]
    pub perf_index: f32,
    #[serde(rename = "ema")]
    pub ema_actual_ms: f32,
    #[serde(rename = "off")]
    pub target_fps_offset: f32,
    #[serde(rename = "fb")]
    pub frame_feedback: bool,
    #[serde(rename = "load")]
    pub load_only: bool,
    #[serde(rename = "hold")]
    pub thermal_hold: bool,
    #[serde(rename = "loading")]
    pub is_loading: bool,
    #[serde(rename = "jank")]
    pub jank_streak: u32,
    #[serde(rename = "jank_cd")]
    pub jank_cooldown: u32,
    #[serde(rename = "dboost")]
    pub downgrade_boost_active: bool,
    #[serde(rename = "pfloor")]
    pub perf_floor: f32,
    #[serde(rename = "pceil")]
    pub perf_ceil: f32,
    #[serde(rename = "tth")]
    pub temp_threshold_c: f64,
    #[serde(rename = "temp")]
    pub current_temperature_c: f64,
    #[serde(rename = "margin")]
    pub fps_margin: f32,
}

/// 一次 AI 决策的完整输入快照（JSON 短键，skip None 控体积）。
#[derive(Debug, Clone, Serialize)]
pub struct AiInputSnapshot {
    #[serde(rename = "mode")]
    pub mode: String,
    #[serde(rename = "pkg")]
    pub package: String,
    #[serde(rename = "fgpid")]
    pub foreground_pid: i32,
    #[serde(rename = "screen")]
    pub screen_on: bool,
    #[serde(rename = "halt")]
    pub halted: bool,
    #[serde(rename = "btemp", skip_serializing_if = "Option::is_none")]
    pub batt_temp_c: Option<f32>,
    #[serde(rename = "ctemp", skip_serializing_if = "Option::is_none")]
    pub cpu_temp_c: Option<f32>,
    #[serde(rename = "tcap")]
    pub thermal_cap: f32,
    #[serde(rename = "tfree")]
    pub thermal_free_above: f32,
    #[serde(rename = "psi_cpu")]
    pub psi_cpu: f32,
    #[serde(rename = "psi_io")]
    pub psi_io: f32,
    #[serde(rename = "psi_mem")]
    pub psi_mem: f32,
    #[serde(rename = "gpu", skip_serializing_if = "Option::is_none")]
    pub gpu_busy: Option<f32>,
    #[serde(rename = "bv", skip_serializing_if = "Option::is_none")]
    pub batt_voltage_v: Option<f32>,
    #[serde(rename = "bi", skip_serializing_if = "Option::is_none")]
    pub batt_current_a: Option<f32>,
    #[serde(rename = "bp", skip_serializing_if = "Option::is_none")]
    pub batt_power_w: Option<f32>,
    #[serde(rename = "wake")]
    pub wakeups: u32,
    #[serde(rename = "migr")]
    pub migrations: u32,
    #[serde(rename = "freqt")]
    pub freq_transitions: u32,
    #[serde(rename = "cores")]
    pub core_utils: Vec<f32>,
    #[serde(rename = "clg")]
    pub clg_active: bool,
    #[serde(rename = "tuned")]
    pub tuned_active: bool,
    #[serde(rename = "fast")]
    pub fast_active: bool,
    #[serde(rename = "aff")]
    pub affinity_active: bool,
    #[serde(rename = "fas", skip_serializing_if = "Option::is_none")]
    pub fas: Option<FasAiSnapshot>,
    #[serde(rename = "mp")]
    pub mode_params: AiModeParams,
    #[serde(rename = "eem")]
    pub eem_available: bool,
    #[serde(rename = "eem_place")]
    pub eem_placement: bool,
    #[serde(rename = "eem_hyst")]
    pub eem_hysteresis: f32,
    #[serde(rename = "eem_min")]
    pub eem_min_util_pct: f32,
    #[serde(rename = "sweet_l")]
    pub sweet_little_khz: u32,
    #[serde(rename = "sweet_b")]
    pub sweet_big_khz: u32,
    #[serde(rename = "sweet_p")]
    pub sweet_prime_khz: u32,
    #[serde(rename = "act_ov")]
    pub activity_override: bool,
}

impl AiInputSnapshot {
    /// 清洗所有浮点输入：非有限值 → 缺失/0，数值收进合理区间，避免 NaN 进入模型或 JSON 日志。
    pub fn sanitize(&mut self) {
        self.batt_temp_c = self
            .batt_temp_c
            .and_then(|v| v.is_finite().then(|| v.clamp(-40.0, 150.0)));
        self.cpu_temp_c = self
            .cpu_temp_c
            .and_then(|v| v.is_finite().then(|| v.clamp(-40.0, 150.0)));
        self.thermal_cap = sane_unit(self.thermal_cap, 1.0);
        self.thermal_free_above = sane_unit(self.thermal_free_above, 0.8);
        self.psi_cpu = sane_clamp(self.psi_cpu, 0.0, 100.0, 0.0);
        self.psi_io = sane_clamp(self.psi_io, 0.0, 100.0, 0.0);
        self.psi_mem = sane_clamp(self.psi_mem, 0.0, 100.0, 0.0);
        self.gpu_busy = self
            .gpu_busy
            .and_then(|v| v.is_finite().then(|| v.clamp(0.0, 100.0)));
        self.batt_voltage_v = self
            .batt_voltage_v
            .and_then(|v| v.is_finite().then(|| v.clamp(0.0, 30.0)));
        self.batt_current_a = self
            .batt_current_a
            .and_then(|v| v.is_finite().then(|| v.clamp(-100.0, 100.0)));
        self.batt_power_w = self
            .batt_power_w
            .and_then(|v| v.is_finite().then(|| v.clamp(-200.0, 200.0)));
        for v in &mut self.core_utils {
            *v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        if let Some(fas) = self.fas.as_mut() {
            fas.fps = fas
                .fps
                .and_then(|v| v.is_finite().then(|| v.clamp(0.0, 1000.0)));
            fas.target_fps = sane_clamp(fas.target_fps, 0.0, 1000.0, 60.0);
            fas.perf_index = sane_unit(fas.perf_index, 0.0);
            fas.ema_actual_ms = sane_clamp(fas.ema_actual_ms, 0.0, 1000.0, 0.0);
            fas.target_fps_offset = sane_clamp(fas.target_fps_offset, -60.0, 60.0, 0.0);
            fas.perf_floor = sane_unit(fas.perf_floor, 0.0);
            fas.perf_ceil = sane_unit(fas.perf_ceil, 1.0);
            fas.temp_threshold_c = sane_f64(fas.temp_threshold_c, 0.0, 120.0, 0.0);
            fas.current_temperature_c = sane_f64(fas.current_temperature_c, -40.0, 150.0, 0.0);
            fas.fps_margin = sane_clamp(fas.fps_margin, 0.0, 60.0, 3.0);
        }
        self.mode_params = self.mode_params.sanitized();
        self.eem_hysteresis = sane_clamp(self.eem_hysteresis, 0.0, 1.0, 0.15);
        self.eem_min_util_pct = sane_clamp(self.eem_min_util_pct, 0.0, 100.0, 8.0);
    }
}

impl AiModeParams {
    fn sanitized(self) -> Self {
        Self {
            clg_up_threshold: self
                .clg_up_threshold
                .and_then(|v| finite_clamp(v, 0.0, 1.0)),
            clg_down_threshold: self
                .clg_down_threshold
                .and_then(|v| finite_clamp(v, 0.0, 1.0)),
            headroom: self.headroom.and_then(|v| finite_clamp(v, 0.0, 4.0)),
            util_smoothing: self.util_smoothing.and_then(|v| finite_clamp(v, 0.0, 1.0)),
            hysteresis: self.hysteresis.and_then(|v| finite_clamp(v, 0.0, 1.0)),
            steady_decay_step: self
                .steady_decay_step
                .and_then(|v| finite_clamp(v, 0.0, 0.2)),
            steady_decay_target_ratio: self
                .steady_decay_target_ratio
                .and_then(|v| finite_clamp(v, 0.0, 1.0)),
            perf_floor: self.perf_floor.and_then(|v| finite_clamp(v, 0.0, 1.0)),
            perf_ceil: self.perf_ceil.and_then(|v| finite_clamp(v, 0.0, 1.0)),
        }
    }
}

fn finite_clamp(v: f32, lo: f32, hi: f32) -> Option<f32> {
    v.is_finite().then(|| v.clamp(lo, hi))
}

fn sane_clamp(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn sane_unit(v: f32, fallback: f32) -> f32 {
    sane_clamp(v, 0.0, 1.0, fallback)
}

fn sane_f64(v: f64, lo: f64, hi: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

/// 特征提取：全部归一化到 [-1,1] / [0,1]，顺序与 FEATURE_NAMES / ai_model.yaml 一致。
pub fn extract_features(input: &AiInputSnapshot) -> [f32; FEATURE_DIM] {
    let mut x = [0.0_f32; FEATURE_DIM];
    let screen_on = if input.screen_on { 1.0 } else { 0.0 };
    let batt_temp_n = ((input.batt_temp_c.unwrap_or(35.0) - 35.0) / 15.0).clamp(-1.0, 1.0);
    let cpu_temp_n = ((input.cpu_temp_c.unwrap_or(45.0) - 45.0) / 25.0).clamp(-1.0, 1.0);
    let thermal_cap = sane_unit(input.thermal_cap, 1.0);
    let thermal_free_above = sane_unit(input.thermal_free_above, 0.8);
    let psi_cpu_n = (sane_clamp(input.psi_cpu, 0.0, 100.0, 0.0) / 100.0).clamp(0.0, 1.0);
    let psi_io_n = (sane_clamp(input.psi_io, 0.0, 100.0, 0.0) / 100.0).clamp(0.0, 1.0);
    let gpu_busy_n = (sanitize_opt(input.gpu_busy).unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);

    let mut max_util = 0.0_f32;
    let mut sum_util = 0.0_f32;
    let mut n_util = 0usize;
    for &u in &input.core_utils {
        if u.is_finite() {
            let u = u.clamp(0.0, 1.0);
            max_util = max_util.max(u);
            sum_util += u;
            n_util += 1;
        }
    }
    let mean_util = if n_util > 0 {
        sum_util / n_util as f32
    } else {
        0.0
    };

    let fas_active = if input.fas.is_some() { 1.0 } else { 0.0 };
    let (fas_perf_index, fas_fps_deficit) = match input.fas {
        Some(f) => {
            let deficit = match (f.fps, f.target_fps) {
                (Some(fps), tgt) if fps.is_finite() && tgt.is_finite() && tgt > 1.0 => {
                    ((tgt - fps) / tgt).clamp(-1.0, 1.0)
                }
                _ => 0.0,
            };
            (sane_unit(f.perf_index, 0.0), deficit)
        }
        None => (0.0, 0.0),
    };

    let batt_power_n = (sanitize_opt(input.batt_power_w).unwrap_or(0.0) / 10.0).clamp(-1.0, 1.0);
    let eem_available = if input.eem_available { 1.0 } else { 0.0 };
    let migrations_n = (input.migrations as f32 / 50.0).clamp(0.0, 1.0);
    let clg_up_threshold = input
        .mode_params
        .clg_up_threshold
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let headroom_n = input
        .mode_params
        .headroom
        .filter(|v| v.is_finite())
        .unwrap_or(1.25)
        .clamp(0.0, 2.0)
        / 2.0;
    let steady_decay_step_n = input
        .mode_params
        .steady_decay_step
        .filter(|v| v.is_finite())
        .unwrap_or(0.01)
        .clamp(0.0, 0.1)
        / 0.1;
    let eem_hysteresis_n = sane_unit(input.eem_hysteresis, 0.15);

    x[0] = screen_on;
    x[1] = batt_temp_n;
    x[2] = cpu_temp_n;
    x[3] = thermal_cap;
    x[4] = thermal_free_above;
    x[5] = psi_cpu_n;
    x[6] = psi_io_n;
    x[7] = gpu_busy_n;
    x[8] = max_util;
    x[9] = mean_util;
    x[10] = fas_active;
    x[11] = fas_perf_index;
    x[12] = fas_fps_deficit;
    x[13] = batt_power_n;
    x[14] = eem_available;
    x[15] = migrations_n;
    x[16] = clg_up_threshold;
    x[17] = headroom_n;
    x[18] = steady_decay_step_n;
    x[19] = eem_hysteresis_n;
    x
}

fn sanitize_opt(v: Option<f32>) -> Option<f32> {
    v.and_then(|x| x.is_finite().then_some(x))
}

// [runtime]

/// 推理结果（尚未落地控制；由调用方按总闸决定是否 apply）。
#[derive(Debug, Clone)]
pub struct AiObservation {
    pub proposal: AiProposal,
    pub control_gate_open: bool,
}

/// 调度线程独占的 AI 运行时：解析编译期内嵌配置/权重，维护序号与写日志节流状态。
pub struct AiRuntime {
    cfg: AiConfig,
    model: Option<MlpModel>,
    seq: u64,
    log_header: String,
    last_log_fail_warn: Option<Instant>,
}

impl AiRuntime {
    /// 从编译期内嵌的 `normal/ai.yaml` + `normal/ai_model.yaml` 初始化；任一环节失败都 fail-closed（影子/控制均关）。
    pub fn new() -> Self {
        let ai_yaml = crate::common::embedded_config_file("normal/ai.yaml").unwrap_or_default();
        let model_yaml =
            crate::common::embedded_config_file("normal/ai_model.yaml").unwrap_or_default();
        match Self::from_sources(ai_yaml, model_yaml) {
            Ok(rt) => rt,
            Err(e) => {
                log::warn!("[ai] 初始化失败，AI 影子/控制保持关闭: {e}");
                Self::disabled()
            }
        }
    }

    fn disabled() -> Self {
        Self {
            cfg: AiConfig {
                shadow_enabled: false,
                control_enabled: false,
                limits: AiLimits::default(),
            },
            model: None,
            seq: 0,
            log_header: String::new(),
            last_log_fail_warn: None,
        }
    }

    /// 可测试入口：用给定 YAML 文本构造运行时（不读文件、不写日志）。
    pub fn from_sources(ai_yaml: &str, model_yaml: &str) -> Result<Self, String> {
        let cfg_file: AiConfigFile =
            serde_yaml::from_str(ai_yaml).map_err(|e| format!("parse ai.yaml: {e}"))?;
        let mut cfg = cfg_file.ai;
        cfg.limits.normalize();
        let model_file: ModelFile =
            serde_yaml::from_str(model_yaml).map_err(|e| format!("parse ai_model.yaml: {e}"))?;
        let model = MlpModel::from_spec(model_file.model)?;
        let log_header = format!(
            "# chiri-ai v={SCHEMA_VERSION} model={} schema={} input={FEATURE_DIM} hidden={} output={OUTPUT_DIM} features={} outputs={} log=jsonl keys=ts:unix_ms,seq,in:raw_input,f:features,y:raw_tanh,p:mapped_proposal,ctl:control_gate,us:infer_us",
            model.id,
            model.schema,
            model.hidden_dim,
            FEATURE_NAMES.join(","),
            OUTPUT_NAMES.join(",")
        );
        Ok(Self {
            cfg,
            model: Some(model),
            seq: 0,
            log_header,
            last_log_fail_warn: None,
        })
    }

    #[cfg(test)]
    pub fn shadow_enabled(&self) -> bool {
        self.cfg.shadow_enabled
    }

    #[cfg(test)]
    pub fn control_enabled(&self) -> bool {
        self.cfg.control_enabled
    }

    /// 是否允许将本次建议交给控制消费者（总闸 + 调度活跃态）。
    pub fn control_gate_open(&self, halted: bool, screen_on: bool) -> bool {
        self.cfg.control_enabled && !halted && screen_on
    }

    pub fn model_id(&self) -> &str {
        self.model.as_ref().map(|m| m.id.as_str()).unwrap_or("-")
    }

    /// 纯推理（不做日志/控制），便于测试确定性。
    #[cfg(test)]
    pub fn infer(
        &self,
        input: &AiInputSnapshot,
    ) -> Option<([f32; FEATURE_DIM], [f32; OUTPUT_DIM], AiProposal)> {
        let model = self.model.as_ref()?;
        let mut sane = input.clone();
        sane.sanitize();
        let features = extract_features(&sane);
        let raw = model.forward(&features);
        let proposal = AiProposal::from_raw(&raw, &self.cfg.limits);
        Some((features, raw, proposal))
    }

    /// 每次 1s 遥测快照调用一次：推理 + 影子日志。控制是否落地由调用方按 `control_gate_open` 决定。
    pub fn observe(
        &mut self,
        mut input: AiInputSnapshot,
        control_gate_open: bool,
    ) -> Option<AiObservation> {
        if !self.cfg.shadow_enabled && !control_gate_open {
            return None;
        }
        input.sanitize();
        let model = self.model.as_ref()?;
        let started = Instant::now();
        let features = extract_features(&input);
        let raw = model.forward(&features);
        let latency_us = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
        let proposal = AiProposal::from_raw(&raw, &self.cfg.limits);
        self.seq = self.seq.saturating_add(1);
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64;

        if self.cfg.shadow_enabled {
            if crate::logger::diag_active() {
                let line = self.build_log_line(
                    ts_ms,
                    &input,
                    &features,
                    &raw,
                    &proposal,
                    control_gate_open,
                    latency_us,
                );
                if !crate::logger::ai_log_line(&self.log_header, &line) {
                    let now = Instant::now();
                    if self
                        .last_log_fail_warn
                        .is_none_or(|t| now.duration_since(t) >= std::time::Duration::from_secs(60))
                    {
                        self.last_log_fail_warn = Some(now);
                        log::warn!("[ai] 影子日志写入失败（devimp/ai_*.log）");
                    }
                }
            } else {
                // dev_record 关闭（或 frozen 模式）：关闭旧句柄，避免预算清理把遗留句柄当活跃文件保留
                crate::logger::ai_close();
            }
        }

        Some(AiObservation {
            proposal,
            control_gate_open,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_log_line(
        &self,
        ts_ms: u64,
        input: &AiInputSnapshot,
        features: &[f32; FEATURE_DIM],
        raw: &[f32; OUTPUT_DIM],
        proposal: &AiProposal,
        control_gate_open: bool,
        latency_us: u64,
    ) -> String {
        let f = features.map(r4);
        let y = raw.map(r5);
        let p = AiProposal {
            clg_up_threshold_delta: r5(proposal.clg_up_threshold_delta),
            clg_headroom_delta: r5(proposal.clg_headroom_delta),
            tuned_headroom_delta: r5(proposal.tuned_headroom_delta),
            steady_decay_step_delta: r5(proposal.steady_decay_step_delta),
            fas_perf_floor_delta: r5(proposal.fas_perf_floor_delta),
            fas_temp_threshold_delta_c: r5(proposal.fas_temp_threshold_delta_c),
            eem_hysteresis_delta: r5(proposal.eem_hysteresis_delta),
        };
        let line = serde_json::json!({
            "v": SCHEMA_VERSION,
            "ts": ts_ms,
            "seq": self.seq,
            "model": self.model_id(),
            "in": input,
            "f": f,
            "y": y,
            "p": p,
            "ctl": control_gate_open,
            "us": latency_us,
        });
        line.to_string()
    }
}

impl Default for AiRuntime {
    fn default() -> Self {
        Self::new()
    }
}

fn r4(v: f32) -> f32 {
    if v.is_finite() {
        (v * 10_000.0).round() / 10_000.0
    } else {
        0.0
    }
}

fn r5(v: f32) -> f32 {
    if v.is_finite() {
        (v * 100_000.0).round() / 100_000.0
    } else {
        0.0
    }
}

// [control]

/// 把受限建议分发给当前活跃的消费者；仅在控制总闸打开时调用（默认关闭）。
/// 每个消费者自己再做范围钳制；任何一步失败都不 panic。返回是否有消费者接管本次建议。
pub fn apply_proposal(
    proposal: &AiProposal,
    cpu_governor: &CpuLoadGovernor,
    ak_governor: &mut TunedGovernor,
    fas_mgr: &mut FasManager,
    affinity_mgr: &mut AffinityManager,
) -> bool {
    let mut applied = false;
    if cpu_governor.is_active() {
        cpu_governor.set_ai_bias(proposal.clg_bias());
        applied = true;
    }
    if ak_governor.is_active() {
        ak_governor.set_ai_bias(proposal.tuned_bias());
        applied = true;
    }
    if fas_mgr.is_active() {
        fas_mgr.set_ai_bias(proposal.fas_bias());
        applied = true;
    }
    if affinity_mgr.is_active() {
        affinity_mgr.set_ai_eem_hysteresis_delta(proposal.eem_hysteresis_delta);
        applied = true;
    }
    applied
}

/// 硬门控入口：gate=false 时立即返回，保证不触碰任何消费者。调度线程只应通过本入口调用。
pub fn apply_proposal_gated(
    gate: bool,
    proposal: &AiProposal,
    cpu_governor: &CpuLoadGovernor,
    ak_governor: &mut TunedGovernor,
    fas_mgr: &mut FasManager,
    affinity_mgr: &mut AffinityManager,
) -> bool {
    if !gate {
        return false;
    }
    apply_proposal(proposal, cpu_governor, ak_governor, fas_mgr, affinity_mgr)
}

// [tests]

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> AiRuntime {
        let ai_yaml = crate::common::embedded_config_file("normal/ai.yaml").unwrap();
        let model_yaml = crate::common::embedded_config_file("normal/ai_model.yaml").unwrap();
        AiRuntime::from_sources(ai_yaml, model_yaml).expect("embedded ai config/model should parse")
    }

    fn base_input() -> AiInputSnapshot {
        AiInputSnapshot {
            mode: "default".to_string(),
            package: "com.tencent.mm".to_string(),
            foreground_pid: 1234,
            screen_on: true,
            halted: false,
            batt_temp_c: Some(34.0),
            cpu_temp_c: Some(42.0),
            thermal_cap: 1.0,
            thermal_free_above: 0.8,
            psi_cpu: 12.0,
            psi_io: 0.5,
            psi_mem: 3.0,
            gpu_busy: Some(25.0),
            batt_voltage_v: Some(4.1),
            batt_current_a: Some(-0.5),
            batt_power_w: Some(2.05),
            wakeups: 150,
            migrations: 6,
            freq_transitions: 20,
            core_utils: vec![0.12, 0.18, 0.15, 0.30, 0.28, 0.25, 0.20, 0.10],
            clg_active: true,
            tuned_active: false,
            fast_active: false,
            affinity_active: true,
            fas: None,
            mode_params: AiModeParams {
                clg_up_threshold: Some(0.88),
                clg_down_threshold: Some(0.62),
                headroom: Some(1.25),
                util_smoothing: Some(0.5),
                hysteresis: Some(0.03),
                steady_decay_step: Some(0.01),
                steady_decay_target_ratio: Some(0.9),
                perf_floor: Some(0.15),
                perf_ceil: Some(1.0),
            },
            eem_available: true,
            eem_placement: true,
            eem_hysteresis: 0.15,
            eem_min_util_pct: 8.0,
            sweet_little_khz: 1_800_000,
            sweet_big_khz: 2_200_000,
            sweet_prime_khz: 2_800_000,
            activity_override: false,
        }
    }

    #[test]
    fn embedded_config_keeps_control_pipeline_closed() {
        let rt = runtime();
        assert!(rt.shadow_enabled());
        assert!(!rt.control_enabled());
        assert!(!rt.control_gate_open(false, true));
        assert!(!rt.control_gate_open(false, false));
    }

    #[test]
    fn inference_is_deterministic_and_bounded() {
        let rt = runtime();
        let input = base_input();
        let (f1, y1, p1) = rt.infer(&input).unwrap();
        let (f2, y2, p2) = rt.infer(&input).unwrap();
        assert_eq!(f1, f2);
        assert_eq!(y1, y2);
        assert_eq!(p1, p2);
        assert!(y1.iter().all(|v| v.is_finite() && *v >= -1.0 && *v <= 1.0));
        let lim = &rt.cfg.limits;
        assert!(p1.clg_up_threshold_delta.abs() <= lim.clg_up_threshold_delta + 1e-6);
        assert!(p1.clg_headroom_delta.abs() <= lim.clg_headroom_delta + 1e-6);
        assert!(p1.tuned_headroom_delta.abs() <= lim.tuned_headroom_delta + 1e-6);
        assert!(p1.steady_decay_step_delta.abs() <= lim.steady_decay_step_delta + 1e-6);
        assert!(p1.fas_perf_floor_delta.abs() <= lim.fas_perf_floor_delta + 1e-6);
        assert!(p1.fas_temp_threshold_delta_c.abs() <= lim.fas_temp_threshold_delta_c + 1e-6);
        assert!(p1.eem_hysteresis_delta.abs() <= lim.eem_hysteresis_delta + 1e-6);
    }

    #[test]
    fn extreme_and_nan_inputs_are_sanitized() {
        let rt = runtime();
        let mut input = base_input();
        input.batt_temp_c = Some(f32::NAN);
        input.cpu_temp_c = Some(f32::INFINITY);
        input.thermal_cap = f32::NAN;
        input.psi_cpu = -50.0;
        input.core_utils = vec![f32::NAN, 5.0, -1.0];
        input.fas = Some(FasAiSnapshot {
            fps: Some(f32::NAN),
            target_fps: f32::NAN,
            ..Default::default()
        });
        let (f, y, p) = rt.infer(&input).unwrap();
        assert!(f.iter().all(|v| v.is_finite()));
        assert!(y.iter().all(|v| v.is_finite()));
        assert!(p.clg_up_threshold_delta.is_finite());
        let mut sane = input.clone();
        sane.sanitize();
        assert!(sane.psi_cpu >= 0.0 && sane.psi_cpu <= 100.0);
        assert!(sane.thermal_cap >= 0.0 && sane.thermal_cap <= 1.0);
        assert!(sane.core_utils.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn invalid_model_is_rejected() {
        let ai_yaml = crate::common::embedded_config_file("normal/ai.yaml").unwrap();
        let bad = "model:\n  id: bad\n  schema: 99\n";
        assert!(AiRuntime::from_sources(ai_yaml, bad).is_err());
        let bad_shape = r#"
model:
  id: bad
  schema: 1
  activation: tanh
  input_dim: 20
  hidden_dim: 1
  output_dim: 7
  features: []
  outputs: []
  w1: [[0.0]]
  b1: [0.0]
  w2: [[0.0]]
  b2: [0.0]
"#;
        assert!(AiRuntime::from_sources(ai_yaml, bad_shape).is_err());
    }

    #[test]
    fn closed_gate_never_applies_proposal() {
        let proposal = AiProposal {
            clg_up_threshold_delta: 0.08,
            clg_headroom_delta: 0.10,
            tuned_headroom_delta: 0.10,
            steady_decay_step_delta: 0.02,
            fas_perf_floor_delta: 0.05,
            fas_temp_threshold_delta_c: 2.0,
            eem_hysteresis_delta: 0.05,
        };
        let cpu = CpuLoadGovernor::new();
        let mut tuned = TunedGovernor::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(crate::monitor::FasSignal::new(false)),
        );
        let mut fas = FasManager::new(
            None,
            std::sync::Arc::new(crate::monitor::FasSignal::new(false)),
        );
        let mut affinity =
            AffinityManager::new(std::sync::Arc::new(crate::utils::SysPathExist::new()));
        assert!(!apply_proposal_gated(
            false,
            &proposal,
            &cpu,
            &mut tuned,
            &mut fas,
            &mut affinity
        ));
    }

    #[test]
    fn log_line_is_valid_json_and_has_short_keys() {
        let rt = runtime();
        let mut input = base_input();
        input.sanitize();
        let (features, raw, proposal) = rt.infer(&input).unwrap();
        let line = rt.build_log_line(
            1_700_000_000_000,
            &input,
            &features,
            &raw,
            &proposal,
            false,
            12,
        );
        let v: serde_json::Value = serde_json::from_str(&line).expect("valid json");
        assert_eq!(v["v"], SCHEMA_VERSION);
        assert_eq!(v["ctl"], false);
        assert_eq!(v["model"], "chiri-ai-v0-prior");
        assert!(v["in"].is_object());
        assert!(v["f"].is_array());
        assert!(v["y"].is_array());
        assert!(v["p"].is_object());
        assert!(
            line.len() < 2048,
            "1s shadow line should stay compact: {}",
            line.len()
        );
    }

    #[test]
    fn bias_helpers_are_bounded_and_preserve_hard_caps() {
        let mut clg = crate::chiri::config::CpuLoadGovernorConfig {
            up_threshold: 0.88,
            down_threshold: 0.86,
            headroom_factor: 1.25,
            steady_decay_step: 0.01,
            perf_floor: 0.15,
            perf_ceil: 1.0,
            ..Default::default()
        };
        let original_ceil = clg.perf_ceil;
        let original_floor = clg.perf_floor;
        apply_clg_bias_to_config(&mut clg, ClgAiBias::default());
        assert_eq!(clg.up_threshold, 0.88);
        assert_eq!(clg.headroom_factor, 1.25);
        // 负向大偏置不得把 up_threshold 顶到 down_threshold 之上
        apply_clg_bias_to_config(
            &mut clg,
            ClgAiBias {
                up_threshold_delta: -10.0,
                headroom_delta: 10.0,
                steady_decay_step_delta: 10.0,
            },
        );
        assert!(clg.up_threshold >= clg.down_threshold);
        assert!(clg.up_threshold <= 0.88);
        assert!(clg.headroom_factor > 1.25 && clg.headroom_factor <= 3.0);
        assert!(clg.steady_decay_step > 0.01 && clg.steady_decay_step <= 0.1);
        assert_eq!(clg.perf_ceil, original_ceil);
        assert_eq!(clg.perf_floor, original_floor);

        let mut tuned = crate::chiri::config::SpecialTunedConfig {
            headroom: 1.25,
            steady_decay_step: 0.01,
            perf_floor: 0.1,
            perf_ceil: 1.0,
            ..Default::default()
        };
        tuned.per_cluster.insert(
            "big".to_string(),
            crate::chiri::config::ClusterTunedOverride {
                headroom: Some(1.1),
                ..Default::default()
            },
        );
        let tuned_ceil = tuned.perf_ceil;
        apply_tuned_bias_to_config(&mut tuned, TunedAiBias::default());
        assert_eq!(tuned.headroom, 1.25);
        apply_tuned_bias_to_config(
            &mut tuned,
            TunedAiBias {
                headroom_delta: 10.0,
                steady_decay_step_delta: 10.0,
            },
        );
        assert!(tuned.headroom <= 2.0);
        assert!(tuned.per_cluster["big"].headroom.unwrap() <= 2.0);
        assert!(tuned.steady_decay_step <= 0.1);
        assert_eq!(tuned.perf_ceil, tuned_ceil);
    }

    #[test]
    fn fas_and_affinity_bias_paths_clamp() {
        let mut controller = crate::scheduler::fas::FasController::new();
        let base = controller.ai_snapshot();
        controller.set_ai_bias(1.0, 99.0);
        let biased = controller.ai_snapshot();
        assert!((biased.perf_floor - base.perf_floor - 0.08).abs() < 1e-5);
        // 原温度保护关闭（threshold=0）时 AI 不能把它打开
        assert_eq!(biased.temp_threshold_c, 0.0);
        controller.set_temp_threshold(45.0);
        controller.set_ai_bias(0.0, 99.0);
        assert_eq!(controller.ai_snapshot().temp_threshold_c, 48.0);
        controller.set_ai_bias(0.0, f64::NAN);
        assert_eq!(controller.ai_snapshot().temp_threshold_c, 45.0);

        let mut affinity =
            AffinityManager::new(std::sync::Arc::new(crate::utils::SysPathExist::new()));
        let base_hyst = affinity.effective_eem_hysteresis();
        affinity.set_ai_eem_hysteresis_delta(0.05);
        assert!((affinity.effective_eem_hysteresis() - base_hyst - 0.05).abs() < 1e-6);
        affinity.set_ai_eem_hysteresis_delta(10.0);
        assert!((affinity.effective_eem_hysteresis() - base_hyst - 0.10).abs() < 1e-6);
        affinity.set_ai_eem_hysteresis_delta(f32::NAN);
        assert!((affinity.effective_eem_hysteresis() - base_hyst).abs() < 1e-6);
    }

    #[test]
    fn different_regimes_produce_different_outputs() {
        let rt = runtime();
        let idle = base_input();
        let mut load = base_input();
        load.core_utils = vec![0.9; 8];
        load.psi_cpu = 70.0;
        load.batt_power_w = Some(7.0);
        let mut game = load.clone();
        game.fas = Some(FasAiSnapshot {
            fps: Some(45.0),
            target_fps: 60.0,
            perf_index: 0.7,
            frame_feedback: true,
            perf_floor: 0.22,
            perf_ceil: 1.0,
            temp_threshold_c: 45.0,
            current_temperature_c: 40.0,
            fps_margin: 3.0,
            ..Default::default()
        });
        let (_, y_idle, _) = rt.infer(&idle).unwrap();
        let (_, y_load, _) = rt.infer(&load).unwrap();
        let (_, y_game, _) = rt.infer(&game).unwrap();
        assert_ne!(y_idle, y_load);
        assert_ne!(y_load, y_game);
    }
}
