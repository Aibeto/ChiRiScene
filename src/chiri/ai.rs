//! ai.rs: [schema] [model] [input] [proposal] [runtime] [log] [tests]
//!
//! ChiRi 慢速 AI 调度辅助层（影子优先）：
//! - 模型：纯 Rust 微型 MLP（45 维归一化特征 → 8 个 tanh 隐单元 → 7 个 tanh 输出），权重编译期内嵌于
//!   `module/config/normal/ai_model.yaml`，推理约数微秒级；复用 scheduler_ipc 现有遥测/负载缓存（控制能力 500ms、
//!   影子观察亮屏 1s、息屏 5s），不新增采样线程或 sysfs 采样节点。
//!   当前权重为 `ChiRiPluma`：保留 v0.2 人工先验的 `b1/w1/w2`，仅用 70008（SM8550）
//!   188,945 条 `ctl=true` 样本对输出层 `b2` 做分布零偏校准（`scripts/devimp/dvai.py --calibrate`）；
//!   不是训练产物，不等同于真正意义上的 AI 模型。测试版仅在用户授权的 CLG-EEM 范围内做受限控制观察，
//!   Tuned/FAS 仍关闭。
//! - 输入：模式/前台/屏幕状态、温度/热 cap、PSI、GPU/电池、逐核 util、BPF 统计、FAS 控制器快照、CLG/Tuned 有效参数、
//!   EEM 曲线与亲和配置（EEM 滞回只读配置基线，不读含 AI 偏置的 effective）、activity 覆盖开关、分簇负载、
//!   充放电状态与跨 tick 时间特征。
//! - 输出：7 个受限偏置（区间由 `normal/ai.yaml` 的 limits 与代码硬上限双重钳制），分别适配 CLG / Tuned / FAS / EEM：
//!   CLG 只动 up_threshold / headroom / steady_decay_step；Tuned 只动 headroom / steady_decay_step；
//!   FAS 只动有效 perf floor / 温度保护阈值；EEM 只动跨簇迁移滞回。**绝不改 perf_ceil**（保留随时到最高频的硬约束）。
//! - 偏好偏移预留接口：`preference_offset ∈ [-4,+4]`（0=当前行为，-4=最省电，+4=最佳性能）。模型原始输出 `y` 不变；
//!   映射为受限建议 `p` 时沿性能轴混合，0 时与旧映射逐位一致。`AiRuntime::set_preference_offset()` 预留给后续
//!   外部策略/UI 调用；不绕过控制总闸、模式硬锁、limits 或消费者钳制，不改 `perf_ceil`。
//! - 控制总闸：`AiConfig.control_enabled` 代码缺省 false，`AiControlTargets` 缺省全关（fail-closed）。
//!   关闭时所有建议只落日志，不调用任何消费者 setter；当前测试版 `normal/ai.yaml` 按用户授权仅打开
//!   `clg_eem: true` 做受限控制观察，Tuned/FAS 仍关闭。开关改动必须重新构建，不能热重载绕过。

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::chiri::affinity::AffinityManager;
use crate::chiri::config::Config;
use crate::chiri::cpu_load_governor::CpuLoadGovernor;
use crate::chiri::fas_manager::FasManager;
use crate::chiri::tuned::TunedGovernor;
use crate::monitor::config::ActivityParamOverride;

// [schema]

/// 特征/日志 schema 版本：特征顺序或归一化口径变化时必须递增，并同步 ai_model.yaml 的 schema。
pub const SCHEMA_VERSION: u32 = 2;
pub const FEATURE_DIM: usize = 45;
pub const OUTPUT_DIM: usize = 7;

/// AI 决策节拍：影子观察 1s；控制能力开启后亮屏 500ms（满足 ≤500ms 时延要求），息屏 5s 省电。
pub const AI_SHADOW_INTERVAL: Duration = Duration::from_secs(1);
pub const AI_CONTROL_INTERVAL: Duration = Duration::from_millis(500);
pub const AI_SCREEN_OFF_INTERVAL: Duration = Duration::from_secs(5);

/// 能力预留：AI 偏好偏移可设范围。0 = 当前状态，-4 = 最省电，+4 = 最佳性能。
pub const AI_PREFERENCE_OFFSET_MIN: i8 = -4;
pub const AI_PREFERENCE_OFFSET_MAX: i8 = 4;

/// 钳制偏好偏移到 [-4,+4]；配置、运行时接口与建议映射共用同一口径。
pub fn clamp_preference_offset(offset: i8) -> i8 {
    offset.clamp(AI_PREFERENCE_OFFSET_MIN, AI_PREFERENCE_OFFSET_MAX)
}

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
    "batt_power_n",
    "discharging",
    "max_core_util",
    "mean_core_util",
    "little_max_util",
    "big_max_util",
    "prime_max_util",
    "little_mean_util",
    "big_mean_util",
    "prime_mean_util",
    "clg_active",
    "tuned_active",
    "fas_active",
    "fast_active",
    "affinity_active",
    "fas_perf_index",
    "fas_fps_deficit",
    "fas_load_only",
    "fas_thermal_hold",
    "fas_jank",
    "eem_available",
    "eem_placement",
    "activity_override",
    "migrations_n",
    "clg_up_threshold",
    "headroom_n",
    "steady_decay_step_n",
    "eem_hysteresis_n",
    "temp_delta_short",
    "util_delta_short",
    "util_ema",
    "thermal_pressure_ema",
    "fps_deficit_ema",
    "mode_clg",
    "mode_tuned",
    "mode_fas",
    "mode_fast",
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

/// 控制目标白名单：总闸打开后，只有启用的消费者类别会接收 AI 偏置；缺省全关（fail-closed）。
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
pub struct AiControlTargets {
    /// CLG-EEM：仅在 CLG governor active 时接收 CLG 偏置（EEM 同步接收滞回偏置）
    #[serde(default)]
    pub clg_eem: bool,
    /// Tuned 特调 governor
    #[serde(default)]
    pub tuned: bool,
    /// FAS 帧感知调度
    #[serde(default)]
    pub fas: bool,
}

impl AiControlTargets {
    pub fn any(&self) -> bool {
        self.clg_eem || self.tuned || self.fas
    }
}

/// 运行配置（module/config/normal/ai.yaml）：影子观察默认开，控制总闸与目标缺省关闭。
#[derive(Debug, Clone, Deserialize)]
pub struct AiConfig {
    #[serde(default = "crate::utils::default_true")]
    pub shadow_enabled: bool,
    #[serde(default)]
    pub control_enabled: bool,
    #[serde(default)]
    pub control_targets: AiControlTargets,
    /// 能力预留：偏好偏移（-4 最省电 / 0 当前状态 / +4 最佳性能），只影响后续建议的方向映射。
    #[serde(default)]
    pub preference_offset: i8,
    #[serde(default)]
    pub limits: AiLimits,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            shadow_enabled: true,
            control_enabled: false,
            control_targets: AiControlTargets::default(),
            preference_offset: 0,
            limits: AiLimits::default(),
        }
    }
}

impl AiConfig {
    /// 配置入口统一归一化：偏好偏移钳到 [-4,+4]（越界 warn），limits 套硬上限。
    fn normalize(&mut self) {
        let clamped = clamp_preference_offset(self.preference_offset);
        if clamped != self.preference_offset {
            log::warn!(
                "[ai] preference_offset={} 超出 [{},{}]，钳制为 {}",
                self.preference_offset,
                AI_PREFERENCE_OFFSET_MIN,
                AI_PREFERENCE_OFFSET_MAX,
                clamped
            );
            self.preference_offset = clamped;
        }
        self.limits.normalize();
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

/// 各输出沿“性能释放”方向的符号：+1 = 数值增大更偏性能，-1 = 数值增大更偏省电。
/// - clg_up_threshold_delta：提高升频门槛/稳态下探目标 → 省电，故 -1
/// - clg_headroom_delta / tuned_headroom_delta：余量抬高目标频率 → 性能，故 +1
/// - steady_decay_step_delta：加大稳态下探步长 → 省电，故 -1
/// - fas_perf_floor_delta / fas_temp_threshold_delta_c：抬高保底/延后热保护 → 性能，故 +1
/// - eem_hysteresis_delta：加大迁移滞回=少迁移；减小=更勤迁往低成本簇 → 性能方向为 +1
const OUTPUT_PERF_DIRECTION: [f32; OUTPUT_DIM] = [-1.0, 1.0, 1.0, -1.0, 1.0, 1.0, 1.0];

impl AiProposal {
    /// 模型原始 tanh 输出 → 受限建议；`preference_offset` 是策略层偏好偏移：
    /// 0 时与旧映射逐位一致；负值向省电方向线性靠拢，正值向性能释放方向线性靠拢，
    /// ±4 时该方向达到 `limits` 上界（仍受消费者二次硬钳制，绝不改 `perf_ceil`）。
    fn from_raw_with_preference(
        raw: &[f32; OUTPUT_DIM],
        limits: &AiLimits,
        preference_offset: i8,
    ) -> Self {
        let offset = clamp_preference_offset(preference_offset);
        let alpha = offset.unsigned_abs() as f32 / AI_PREFERENCE_OFFSET_MAX as f32;
        let direction = if offset < 0 { -1.0_f32 } else { 1.0_f32 };
        let scale = |i: usize, limit: f32| {
            let limit = if limit.is_finite() { limit.abs() } else { 0.0 };
            let mut y = if raw[i].is_finite() {
                raw[i].clamp(-1.0, 1.0)
            } else {
                0.0
            };
            if offset != 0 {
                let target = OUTPUT_PERF_DIRECTION[i] * direction;
                y = y * (1.0 - alpha) + target * alpha;
            }
            (y * limit).clamp(-limit, limit)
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
/// 只动 up_threshold / headroom_factor / steady_decay_step；up_threshold 与 down_threshold 保持 ≥0.05 的
/// 滞回间隔（若原配置间隔已经更小，则只禁止继续下压，不反向抬高阈值）。
pub fn apply_clg_bias_to_config(
    cfg: &mut crate::chiri::config::CpuLoadGovernorConfig,
    bias: ClgAiBias,
) {
    const MIN_UP_GAP: f32 = 0.05;
    let up_delta = sanitize_delta(bias.up_threshold_delta, 0.10);
    if up_delta != 0.0 {
        let gap_floor = (cfg.down_threshold + MIN_UP_GAP).min(1.0);
        // 下限不高于当前 up：原配置间隔已小于 MIN_UP_GAP 时禁止继续下压，但绝不因 clamp 反向抬高阈值。
        let lo = gap_floor.min(cfg.up_threshold);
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
    /// 权威充放电状态（status 节点值，如 discharging / charging / full / not charging；电流符号厂商不可靠）
    #[serde(rename = "chg")]
    pub charge_state: String,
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
        let chg: String = self
            .charge_state
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '(' | ')'))
            .take(32)
            .collect();
        self.charge_state = if chg.is_empty() {
            "unknown".to_string()
        } else {
            chg
        };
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

fn cluster_max_mean(core_utils: &[f32], range: &std::ops::Range<usize>) -> (f32, f32) {
    let len = core_utils.len();
    let start = range.start.min(len);
    let end = range.end.min(len);
    if start >= end {
        return (0.0, 0.0);
    }
    let mut max = 0.0_f32;
    let mut sum = 0.0_f32;
    let mut n = 0usize;
    for &u in &core_utils[start..end] {
        if u.is_finite() {
            let u = u.clamp(0.0, 1.0);
            max = max.max(u);
            sum += u;
            n += 1;
        }
    }
    (max, if n > 0 { sum / n as f32 } else { 0.0 })
}

/// 单帧特征基（不含历史量）：供纯特征提取与历史更新共用，避免重复计算。
#[derive(Debug, Clone, Copy)]
struct FeatureBasis {
    discharging: bool,
    batt_power_n: f32,
    max_util: f32,
    mean_util: f32,
    little_max: f32,
    big_max: f32,
    prime_max: f32,
    little_mean: f32,
    big_mean: f32,
    prime_mean: f32,
    fas_active: bool,
    fas_perf_index: f32,
    fas_fps_deficit: f32,
    fas_load_only: bool,
    fas_thermal_hold: bool,
    fas_jank: f32,
    thermal_pressure: f32,
    mode_clg_up: Option<f32>,
    mode_headroom_n: Option<f32>,
    mode_steady_decay_n: Option<f32>,
    eem_hysteresis_n: f32,
    mode_clg: bool,
    mode_tuned: bool,
    mode_fas: bool,
    mode_fast: bool,
}

impl FeatureBasis {
    fn from_input(input: &AiInputSnapshot) -> Self {
        let discharging = input
            .charge_state
            .trim()
            .eq_ignore_ascii_case("discharging");
        let batt_power_n = if discharging {
            (sanitize_opt(input.batt_power_w).unwrap_or(0.0) / 10.0).clamp(0.0, 1.0)
        } else {
            // 电池功率是 |I|×V，充电时同样为正；非放电态不把充电功率当作负载/热压力输入。
            0.0
        };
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
        let ranges = crate::common::chiri_core_ranges();
        let (little_max, little_mean) = cluster_max_mean(&input.core_utils, &ranges.little);
        let (big_max, big_mean) = cluster_max_mean(&input.core_utils, &ranges.big);
        let (prime_max, prime_mean) = cluster_max_mean(&input.core_utils, &ranges.prime);

        let (
            fas_active,
            fas_perf_index,
            fas_fps_deficit,
            fas_load_only,
            fas_thermal_hold,
            fas_jank,
        ) = match input.fas {
            Some(f) => {
                let deficit = match (f.fps, f.target_fps) {
                    (Some(fps), tgt) if fps.is_finite() && tgt.is_finite() && tgt > 1.0 => {
                        ((tgt - fps) / tgt).clamp(-1.0, 1.0)
                    }
                    _ => 0.0,
                };
                (
                    true,
                    sane_unit(f.perf_index, 0.0),
                    deficit,
                    f.load_only,
                    f.thermal_hold,
                    (f.jank_streak as f32 / 5.0).clamp(0.0, 1.0),
                )
            }
            None => (false, 0.0, 0.0, false, false, 0.0),
        };
        let thermal_pressure = (1.0 - sane_unit(input.thermal_cap, 1.0)).clamp(0.0, 1.0);
        let mode_clg_up = input
            .mode_params
            .clg_up_threshold
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0));
        let mode_headroom_n = input
            .mode_params
            .headroom
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 2.0) / 2.0);
        let mode_steady_decay_n = input
            .mode_params
            .steady_decay_step
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 0.1) / 0.1);
        let mode_clg = matches!(input.mode.as_str(), "reduce" | "default" | "boost");
        let mode_tuned = crate::common::is_special_mode(&input.mode);
        let mode_fas = crate::common::is_fas_mode(&input.mode);
        let mode_fast = matches!(input.mode.as_str(), "vector" | "frozen");
        Self {
            discharging,
            batt_power_n,
            max_util,
            mean_util,
            little_max,
            big_max,
            prime_max,
            little_mean,
            big_mean,
            prime_mean,
            fas_active,
            fas_perf_index,
            fas_fps_deficit,
            fas_load_only,
            fas_thermal_hold,
            fas_jank,
            thermal_pressure,
            mode_clg_up,
            mode_headroom_n,
            mode_steady_decay_n,
            eem_hysteresis_n: sane_unit(input.eem_hysteresis, 0.15),
            mode_clg,
            mode_tuned,
            mode_fas,
            mode_fast,
        }
    }
}

/// 跨 tick 历史状态（仅时间特征使用；每台设备/每个 runtime 独立，不跨线程共享）。
#[derive(Debug, Clone, Default)]
struct AiHistory {
    initialized: bool,
    last_batt_temp: Option<f32>,
    last_max_util: Option<f32>,
    util_ema: f32,
    thermal_pressure_ema: f32,
    fps_deficit_ema: f32,
    last_mode: String,
    last_package: String,
}

impl AiHistory {
    /// 应用/模式切换视为负载画像换代（与 CLG `[fg_reset]` 同口径），本轮特征不看上一个 App 的 EMA。
    fn for_input(&self, input: &AiInputSnapshot) -> Self {
        if self.last_mode != input.mode || self.last_package != input.package {
            Self::default()
        } else {
            self.clone()
        }
    }

    fn update(&mut self, input: &AiInputSnapshot, basis: &FeatureBasis) {
        if self.last_mode != input.mode || self.last_package != input.package {
            *self = Self::default();
        }
        self.util_ema = ema_value(self.initialized, self.util_ema, basis.max_util);
        self.thermal_pressure_ema = ema_value(
            self.initialized,
            self.thermal_pressure_ema,
            basis.thermal_pressure,
        );
        self.fps_deficit_ema = ema_value(
            self.initialized,
            self.fps_deficit_ema,
            basis.fas_fps_deficit.max(0.0),
        );
        self.initialized = true;
        if input.batt_temp_c.is_some() {
            self.last_batt_temp = input.batt_temp_c;
        }
        self.last_max_util = Some(basis.max_util);
        self.last_mode.clone_from(&input.mode);
        self.last_package.clone_from(&input.package);
    }
}

/// 时间 EMA：首帧取当前值，之后按 0.25/0.75 平滑。特征提取与历史推进共用同一函数，避免滞后一帧/口径漂移。
fn ema_value(initialized: bool, prev: f32, current: f32) -> f32 {
    if initialized {
        0.25 * current + 0.75 * prev
    } else {
        current
    }
}

fn extract_features_with_history(
    input: &AiInputSnapshot,
    history: &AiHistory,
    basis: &FeatureBasis,
) -> [f32; FEATURE_DIM] {
    let mut x = [0.0_f32; FEATURE_DIM];
    let screen_on = if input.screen_on { 1.0 } else { 0.0 };
    let batt_temp_n = ((input.batt_temp_c.unwrap_or(35.0) - 35.0) / 15.0).clamp(-1.0, 1.0);
    let cpu_temp_n = ((input.cpu_temp_c.unwrap_or(45.0) - 45.0) / 25.0).clamp(-1.0, 1.0);
    let thermal_free_above = sane_unit(input.thermal_free_above, 0.8);
    let psi_cpu_n = (sane_clamp(input.psi_cpu, 0.0, 100.0, 0.0) / 100.0).clamp(0.0, 1.0);
    let psi_io_n = (sane_clamp(input.psi_io, 0.0, 100.0, 0.0) / 100.0).clamp(0.0, 1.0);
    let gpu_busy_n = (sanitize_opt(input.gpu_busy).unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
    let eem_available = if input.eem_available { 1.0 } else { 0.0 };
    let eem_placement = if input.eem_placement { 1.0 } else { 0.0 };
    let activity_override = if input.activity_override { 1.0 } else { 0.0 };
    let migrations_n = (input.migrations as f32 / 50.0).clamp(0.0, 1.0);
    let temp_delta_short = match (input.batt_temp_c, history.last_batt_temp) {
        (Some(cur), Some(prev)) if cur.is_finite() && prev.is_finite() => {
            ((cur - prev) / 5.0).clamp(-1.0, 1.0)
        }
        _ => 0.0,
    };
    let util_delta_short = history
        .last_max_util
        .map_or(0.0, |prev| (basis.max_util - prev).clamp(-1.0, 1.0));
    let util_ema = ema_value(history.initialized, history.util_ema, basis.max_util);
    let thermal_pressure_ema = ema_value(
        history.initialized,
        history.thermal_pressure_ema,
        basis.thermal_pressure,
    );
    let fps_deficit_ema = ema_value(
        history.initialized,
        history.fps_deficit_ema,
        basis.fas_fps_deficit.max(0.0),
    );

    x[0] = screen_on;
    x[1] = batt_temp_n;
    x[2] = cpu_temp_n;
    x[3] = sane_unit(input.thermal_cap, 1.0);
    x[4] = thermal_free_above;
    x[5] = psi_cpu_n;
    x[6] = psi_io_n;
    x[7] = gpu_busy_n;
    x[8] = basis.batt_power_n;
    x[9] = if basis.discharging { 1.0 } else { 0.0 };
    x[10] = basis.max_util;
    x[11] = basis.mean_util;
    x[12] = basis.little_max;
    x[13] = basis.big_max;
    x[14] = basis.prime_max;
    x[15] = basis.little_mean;
    x[16] = basis.big_mean;
    x[17] = basis.prime_mean;
    x[18] = if input.clg_active { 1.0 } else { 0.0 };
    x[19] = if input.tuned_active { 1.0 } else { 0.0 };
    x[20] = if basis.fas_active { 1.0 } else { 0.0 };
    x[21] = if input.fast_active { 1.0 } else { 0.0 };
    x[22] = if input.affinity_active { 1.0 } else { 0.0 };
    x[23] = basis.fas_perf_index;
    x[24] = basis.fas_fps_deficit;
    x[25] = if basis.fas_load_only { 1.0 } else { 0.0 };
    x[26] = if basis.fas_thermal_hold { 1.0 } else { 0.0 };
    x[27] = basis.fas_jank;
    x[28] = eem_available;
    x[29] = eem_placement;
    x[30] = activity_override;
    x[31] = migrations_n;
    x[32] = basis.mode_clg_up.unwrap_or(0.0);
    x[33] = basis.mode_headroom_n.unwrap_or(0.0);
    x[34] = basis.mode_steady_decay_n.unwrap_or(0.0);
    x[35] = basis.eem_hysteresis_n;
    x[36] = temp_delta_short;
    x[37] = util_delta_short;
    x[38] = util_ema;
    x[39] = thermal_pressure_ema;
    x[40] = fps_deficit_ema;
    x[41] = if basis.mode_clg { 1.0 } else { 0.0 };
    x[42] = if basis.mode_tuned { 1.0 } else { 0.0 };
    x[43] = if basis.mode_fas { 1.0 } else { 0.0 };
    x[44] = if basis.mode_fast { 1.0 } else { 0.0 };
    x
}

/// 特征提取（无历史状态）：全部归一化到 [-1,1] / [0,1]，顺序与 FEATURE_NAMES / ai_model.yaml 一致。
#[cfg(test)]
pub fn extract_features(input: &AiInputSnapshot) -> [f32; FEATURE_DIM] {
    let basis = FeatureBasis::from_input(input);
    extract_features_with_history(input, &AiHistory::default(), &basis)
}

fn sanitize_opt(v: Option<f32>) -> Option<f32> {
    v.and_then(|x| x.is_finite().then_some(x))
}

// [runtime]

/// 仅常规/特调/FAS 模式允许 AI 落地控制；硬锁与实验静态模式（vector/frozen/lab）不参与，避免绕过其锁定语义。
pub(crate) fn mode_allows_ai_control(mode: &str) -> bool {
    !matches!(
        mode,
        "vector" | "frozen" | "contingency" | "babel" | "down" | "doze" | "scenemode"
    )
}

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
    history: AiHistory,
    seq: u64,
    preference_offset: i8,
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
            Ok(rt) => {
                log::info!(
                    "[ai] model={} schema={} shadow={} control={} preference_offset={} control_targets=clg_eem:{} tuned:{} fas:{} shadow_interval_ms={} control_interval_ms={}",
                    rt.model_id(),
                    SCHEMA_VERSION,
                    rt.cfg.shadow_enabled,
                    rt.control_enabled(),
                    rt.preference_offset,
                    rt.cfg.control_targets.clg_eem,
                    rt.cfg.control_targets.tuned,
                    rt.cfg.control_targets.fas,
                    AI_SHADOW_INTERVAL.as_millis(),
                    AI_CONTROL_INTERVAL.as_millis()
                );
                rt
            }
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
                control_targets: AiControlTargets::default(),
                preference_offset: 0,
                limits: AiLimits::default(),
            },
            model: None,
            history: AiHistory::default(),
            seq: 0,
            preference_offset: 0,
            log_header: String::new(),
            last_log_fail_warn: None,
        }
    }

    /// 可测试入口：用给定 YAML 文本构造运行时（不读文件、不写日志）。
    pub fn from_sources(ai_yaml: &str, model_yaml: &str) -> Result<Self, String> {
        let cfg_file: AiConfigFile =
            serde_yaml::from_str(ai_yaml).map_err(|e| format!("parse ai.yaml: {e}"))?;
        let mut cfg = cfg_file.ai;
        cfg.normalize();
        let preference_offset = cfg.preference_offset;
        let model_file: ModelFile =
            serde_yaml::from_str(model_yaml).map_err(|e| format!("parse ai_model.yaml: {e}"))?;
        let model = MlpModel::from_spec(model_file.model)?;
        let log_header = format!(
            "# chiri-ai v={SCHEMA_VERSION} model={} schema={} input={FEATURE_DIM} hidden={} output={OUTPUT_DIM} features={} outputs={} log=jsonl keys=ts:unix_ms,seq,in:raw_input,f:features,y:raw_tanh,p:mapped_proposal,pref:preference_offset,ctl:control_gate,us:infer_us",
            model.id,
            model.schema,
            model.hidden_dim,
            FEATURE_NAMES.join(","),
            OUTPUT_NAMES.join(",")
        );
        Ok(Self {
            cfg,
            model: Some(model),
            history: AiHistory::default(),
            seq: 0,
            preference_offset,
            log_header,
            last_log_fail_warn: None,
        })
    }

    #[cfg(test)]
    pub fn shadow_enabled(&self) -> bool {
        self.cfg.shadow_enabled
    }

    /// 控制总闸与调度活跃态（不含 mode 保护；`observe`/`apply_proposal_if_enabled` 会再拒绝 vector/frozen/lab）。
    pub fn control_gate_open(&self, halted: bool, screen_on: bool) -> bool {
        self.control_enabled() && !halted && screen_on
    }

    /// 模式与运行态共同决定的本拍控制门；`observe()`、`apply_proposal_if_enabled()` 与
    /// 调度线程的偏置清理共用同一判据，避免三处漂移。
    pub(crate) fn control_gate_open_for_mode(
        &self,
        halted: bool,
        screen_on: bool,
        mode: &str,
    ) -> bool {
        self.control_gate_open(halted, screen_on) && mode_allows_ai_control(mode)
    }

    /// 当前快照是否有已启用且实际 active 的控制目标；CLG-EEM 目标以 CLG active 为入口，
    /// 避免同一 AI 在 Tuned/FAS 会话中误下发 EEM 偏置。
    pub(crate) fn control_targets_active(&self, input: &AiInputSnapshot) -> bool {
        (self.cfg.control_targets.clg_eem && input.clg_active)
            || (self.cfg.control_targets.tuned && input.tuned_active)
            || (self.cfg.control_targets.fas && input.fas.is_some())
    }

    /// 门控 + active 目标共同命中时才允许控制并写 `ctl=true`；日志中的 `ctl` 因此表示
    /// 本拍确实有已启用目标可接收建议，而不是仅总闸打开。
    pub(crate) fn control_gate_open_for_input(
        &self,
        halted: bool,
        screen_on: bool,
        input: &AiInputSnapshot,
    ) -> bool {
        self.control_gate_open_for_mode(halted, screen_on, &input.mode)
            && self.control_targets_active(input)
    }

    pub(crate) fn control_enabled(&self) -> bool {
        self.cfg.control_enabled && self.cfg.control_targets.any()
    }

    /// AI 是否处于可运行状态（模型加载成功且影子或控制至少一项开启）。
    pub fn active(&self) -> bool {
        self.model.is_some() && (self.cfg.shadow_enabled || self.control_enabled())
    }

    /// 决策节拍：控制能力开启时亮屏 500ms；仅影子观察时亮屏 1s（避免无谓翻倍唤醒）；息屏 5s。
    pub fn decision_interval(&self, screen_on: bool) -> Duration {
        if !screen_on {
            AI_SCREEN_OFF_INTERVAL
        } else if self.control_enabled() {
            AI_CONTROL_INTERVAL
        } else {
            AI_SHADOW_INTERVAL
        }
    }

    pub fn model_id(&self) -> &str {
        self.model.as_ref().map(|m| m.id.as_str()).unwrap_or("-")
    }

    /// 当前生效的 AI 偏好偏移（-4 最省电 / 0 当前状态 / +4 最佳性能）。
    #[allow(dead_code)] // 能力预留接口：待外部策略/UI 接入后读取，当前仅单测与日志使用
    pub fn preference_offset(&self) -> i8 {
        self.preference_offset
    }

    /// 能力预留接口：运行时设置 AI 偏好偏移，返回钳制后的实际生效值（[-4,+4]）。
    /// 0 与未设置偏好时逐位一致；该接口只改变后续建议的映射方向，不改变控制总闸、
    /// 模式硬锁、limits 或消费者钳制。后续外部策略/UI 接入时直接调用本方法。
    #[allow(dead_code)] // 能力预留接口：当前尚无生产调用方
    pub fn set_preference_offset(&mut self, offset: i8) -> i8 {
        let effective = clamp_preference_offset(offset);
        if effective != self.preference_offset {
            self.preference_offset = effective;
            log::info!(
                "[ai] preference_offset={} (-4=max_saving, 0=current, +4=max_performance)",
                effective
            );
        }
        effective
    }

    /// 纯推理（不做日志/控制），便于测试确定性。
    #[cfg(test)]
    pub fn infer(
        &self,
        input: &AiInputSnapshot,
    ) -> Option<([f32; FEATURE_DIM], [f32; OUTPUT_DIM], AiProposal)> {
        let mut sane = input.clone();
        sane.sanitize();
        let basis = FeatureBasis::from_input(&sane);
        let history = self.history.for_input(&sane);
        let features = extract_features_with_history(&sane, &history, &basis);
        let model = self.model.as_ref()?;
        let raw = model.forward(&features);
        let proposal =
            AiProposal::from_raw_with_preference(&raw, &self.cfg.limits, self.preference_offset);
        Some((features, raw, proposal))
    }

    /// 按 `decision_interval` 周期调用一次：推理 + 观测日志。控制门由本运行时根据配置与调度态推导，
    /// 不接受调用方传入的布尔值，避免误调用绕过默认关闭的控制总闸。
    /// 控制总闸打开或影子开启时都会写日志（控制落地也必须有审计记录）。
    pub fn observe(
        &mut self,
        mut input: AiInputSnapshot,
        halted: bool,
        screen_on: bool,
    ) -> Option<AiObservation> {
        input.sanitize();
        let control_gate_open = self.control_gate_open_for_input(halted, screen_on, &input);
        let should_log = self.cfg.shadow_enabled || control_gate_open;
        if !should_log || self.model.is_none() {
            return None;
        }
        let basis = FeatureBasis::from_input(&input);
        let history = self.history.for_input(&input);
        let features = extract_features_with_history(&input, &history, &basis);
        let (raw, latency_us) = {
            let model = self.model.as_ref()?;
            let started = Instant::now();
            let raw = model.forward(&features);
            (
                raw,
                started.elapsed().as_micros().min(u64::MAX as u128) as u64,
            )
        };
        // 历史只在本轮推理完成后推进，确保当前特征看到的是上一轮状态（首轮无历史 → 时间特征为 0/初值）
        self.history.update(&input, &basis);
        let proposal =
            AiProposal::from_raw_with_preference(&raw, &self.cfg.limits, self.preference_offset);
        self.seq = self.seq.saturating_add(1);
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64;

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
        let f: Vec<f32> = features.iter().map(|v| r4(*v)).collect();
        let y: Vec<f32> = raw.iter().map(|v| r5(*v)).collect();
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
            "pref": self.preference_offset,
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
fn apply_proposal(
    proposal: &AiProposal,
    targets: AiControlTargets,
    cpu_governor: &CpuLoadGovernor,
    ak_governor: &mut TunedGovernor,
    fas_mgr: &mut FasManager,
    affinity_mgr: &mut AffinityManager,
) -> bool {
    let mut applied = false;
    if targets.clg_eem && cpu_governor.is_active() {
        cpu_governor.set_ai_bias(proposal.clg_bias());
        if affinity_mgr.is_active() && affinity_mgr.eem_active() {
            affinity_mgr.set_ai_eem_hysteresis_delta(proposal.eem_hysteresis_delta);
        }
        applied = true;
    } else if affinity_mgr.is_active() && affinity_mgr.eem_active() {
        // CLG-EEM 未接管或未启用时不得保留 EEM 旧偏置；Tuned/FAS 目标不触碰 EEM。
        affinity_mgr.clear_ai_eem_hysteresis_delta();
    }
    if targets.tuned && ak_governor.is_active() {
        ak_governor.set_ai_bias(proposal.tuned_bias());
        applied = true;
    }
    if targets.fas && fas_mgr.is_active() {
        fas_mgr.set_ai_bias(proposal.fas_bias());
        applied = true;
    }
    applied
}

/// 强门控入口：控制开关只读 `AiRuntime` 内部配置，调用方不能传入 bool 绕过；关闭时立即返回且不触碰消费者。
#[allow(clippy::too_many_arguments)]
pub fn apply_proposal_if_enabled(
    runtime: &AiRuntime,
    proposal: &AiProposal,
    halted: bool,
    screen_on: bool,
    mode: &str,
    cpu_governor: &CpuLoadGovernor,
    ak_governor: &mut TunedGovernor,
    fas_mgr: &mut FasManager,
    affinity_mgr: &mut AffinityManager,
) -> bool {
    if !runtime.control_gate_open_for_mode(halted, screen_on, mode) || runtime.model.is_none() {
        return false;
    }
    apply_proposal(
        proposal,
        runtime.cfg.control_targets,
        cpu_governor,
        ak_governor,
        fas_mgr,
        affinity_mgr,
    )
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

    fn disabled_runtime() -> AiRuntime {
        let ai_yaml = crate::common::embedded_config_file("normal/ai.yaml")
            .unwrap()
            .replace("control_enabled: true", "control_enabled: false");
        let model_yaml = crate::common::embedded_config_file("normal/ai_model.yaml").unwrap();
        AiRuntime::from_sources(&ai_yaml, model_yaml).expect("disabled runtime")
    }

    fn base_input() -> AiInputSnapshot {
        AiInputSnapshot {
            mode: "default".to_string(),
            package: "com.tencent.mm".to_string(),
            foreground_pid: 1234,
            screen_on: true,
            halted: false,
            charge_state: "discharging".to_string(),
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
    fn embedded_config_enables_only_clg_eem_pilot() {
        let mut rt = runtime();
        assert_eq!(rt.model_id(), "ChiRiPluma");
        assert!(rt.shadow_enabled());
        assert!(rt.control_enabled());
        assert_eq!(rt.preference_offset(), 0);
        assert!(rt.cfg.control_targets.clg_eem);
        assert!(!rt.cfg.control_targets.tuned);
        assert!(!rt.cfg.control_targets.fas);
        assert!(rt.active());
        assert!(rt.control_gate_open(false, true));
        assert!(!rt.control_gate_open(false, false));
        assert_eq!(rt.decision_interval(true), AI_CONTROL_INTERVAL);
        assert_eq!(rt.decision_interval(false), AI_SCREEN_OFF_INTERVAL);
        let input = base_input();
        assert!(rt.control_gate_open_for_input(false, true, &input));
        let obs = rt.observe(input, false, true).expect("CLG-EEM observe");
        assert!(obs.control_gate_open);

        let mut tuned = base_input();
        tuned.mode = "playback".to_string();
        tuned.clg_active = false;
        tuned.tuned_active = true;
        assert!(!rt.control_gate_open_for_input(false, true, &tuned));

        let mut fas = base_input();
        fas.mode = "fas".to_string();
        fas.clg_active = false;
        fas.fas = Some(FasAiSnapshot::default());
        assert!(!rt.control_gate_open_for_input(false, true, &fas));

        let mut protected = base_input();
        protected.mode = "vector".to_string();
        assert!(!rt.control_gate_open_for_input(false, true, &protected));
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
        let mut rt = disabled_runtime();
        rt.set_preference_offset(4);
        assert!(!apply_proposal_if_enabled(
            &rt,
            &proposal,
            false,
            true,
            "default",
            &cpu,
            &mut tuned,
            &mut fas,
            &mut affinity
        ));
    }

    #[test]
    fn log_line_is_valid_json_and_has_short_keys() {
        let mut rt = runtime();
        rt.set_preference_offset(3);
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
        assert_eq!(v["model"], "ChiRiPluma");
        assert_eq!(v["pref"], 3);
        assert!(v["in"].is_object());
        assert!(v["f"].is_array());
        assert!(v["y"].is_array());
        assert!(v["p"].is_object());
        assert!(rt.log_header.contains("pref:preference_offset"));
        assert!(
            line.len() < 2048,
            "1s shadow line should stay compact: {}",
            line.len()
        );
    }

    #[test]
    fn preference_offset_zero_preserves_legacy_mapping() {
        let rt = runtime();
        let limits = &rt.cfg.limits;
        let raw = [0.23, -0.41, 0.37, -0.29, 0.55, -0.17, 0.61];
        let p = AiProposal::from_raw_with_preference(&raw, limits, 0);
        let scale = |i: usize, lim: f32| (raw[i] * lim).clamp(-lim, lim);
        assert_eq!(
            p.clg_up_threshold_delta,
            scale(0, limits.clg_up_threshold_delta)
        );
        assert_eq!(p.clg_headroom_delta, scale(1, limits.clg_headroom_delta));
        assert_eq!(
            p.tuned_headroom_delta,
            scale(2, limits.tuned_headroom_delta)
        );
        assert_eq!(
            p.steady_decay_step_delta,
            scale(3, limits.steady_decay_step_delta)
        );
        assert_eq!(
            p.fas_perf_floor_delta,
            scale(4, limits.fas_perf_floor_delta)
        );
        assert_eq!(
            p.fas_temp_threshold_delta_c,
            scale(5, limits.fas_temp_threshold_delta_c)
        );
        assert_eq!(
            p.eem_hysteresis_delta,
            scale(6, limits.eem_hysteresis_delta)
        );
    }

    #[test]
    fn preference_offset_clamps_and_moves_proposals_monotonically() {
        let limits = runtime().cfg.limits;
        let raw = [0.23, -0.41, 0.37, -0.29, 0.55, -0.17, 0.61];
        let p_min = AiProposal::from_raw_with_preference(&raw, &limits, -4);
        let p_zero = AiProposal::from_raw_with_preference(&raw, &limits, 0);
        let p_max = AiProposal::from_raw_with_preference(&raw, &limits, 4);
        let p_clamped = AiProposal::from_raw_with_preference(&raw, &limits, 99);
        assert_eq!(p_max, p_clamped);

        let saving = [
            p_min.clg_up_threshold_delta,
            p_min.clg_headroom_delta,
            p_min.tuned_headroom_delta,
            p_min.steady_decay_step_delta,
            p_min.fas_perf_floor_delta,
            p_min.fas_temp_threshold_delta_c,
            p_min.eem_hysteresis_delta,
        ];
        let zero = [
            p_zero.clg_up_threshold_delta,
            p_zero.clg_headroom_delta,
            p_zero.tuned_headroom_delta,
            p_zero.steady_decay_step_delta,
            p_zero.fas_perf_floor_delta,
            p_zero.fas_temp_threshold_delta_c,
            p_zero.eem_hysteresis_delta,
        ];
        let performance = [
            p_max.clg_up_threshold_delta,
            p_max.clg_headroom_delta,
            p_max.tuned_headroom_delta,
            p_max.steady_decay_step_delta,
            p_max.fas_perf_floor_delta,
            p_max.fas_temp_threshold_delta_c,
            p_max.eem_hysteresis_delta,
        ];
        let lims = [
            limits.clg_up_threshold_delta,
            limits.clg_headroom_delta,
            limits.tuned_headroom_delta,
            limits.steady_decay_step_delta,
            limits.fas_perf_floor_delta,
            limits.fas_temp_threshold_delta_c,
            limits.eem_hysteresis_delta,
        ];

        for i in 0..OUTPUT_DIM {
            let direction = OUTPUT_PERF_DIRECTION[i];
            let s = direction * saving[i];
            let z = direction * zero[i];
            let p = direction * performance[i];
            assert!(s < z && z < p, "output {i} is not monotonic: {s} {z} {p}");
            assert!(
                (s + lims[i]).abs() < 1e-6,
                "output {i} must reach saving limit {}: {s}",
                lims[i]
            );
            assert!(
                (p - lims[i]).abs() < 1e-6,
                "output {i} must reach performance limit {}: {p}",
                lims[i]
            );
        }

        let mut rt = runtime();
        assert_eq!(rt.preference_offset(), 0);
        assert_eq!(rt.set_preference_offset(9), 4);
        assert_eq!(rt.preference_offset(), 4);
        assert_eq!(rt.set_preference_offset(-9), -4);
        assert_eq!(rt.preference_offset(), -4);
        assert_eq!(rt.set_preference_offset(0), 0);
        assert_eq!(rt.preference_offset(), 0);
    }

    #[test]
    fn preference_offset_config_is_clamped() {
        let model_yaml = crate::common::embedded_config_file("normal/ai_model.yaml").unwrap();
        let base = crate::common::embedded_config_file("normal/ai.yaml").unwrap();
        let high = base.replace("preference_offset: 0", "preference_offset: 9");
        let high_rt = AiRuntime::from_sources(&high, model_yaml).expect("high config");
        assert_eq!(high_rt.preference_offset(), 4);
        let low = base.replace("preference_offset: 0", "preference_offset: -9");
        let low_rt = AiRuntime::from_sources(&low, model_yaml).expect("low config");
        assert_eq!(low_rt.preference_offset(), -4);
    }

    #[test]
    fn runtime_preference_offset_changes_proposals_without_opening_gate() {
        let mut rt = disabled_runtime();
        let input = base_input();
        let (_, _, p_zero) = rt.infer(&input).unwrap();
        rt.set_preference_offset(4);
        let (_, _, p_perf) = rt.infer(&input).unwrap();
        rt.set_preference_offset(-4);
        let (_, _, p_save) = rt.infer(&input).unwrap();
        assert!(p_perf.clg_headroom_delta > p_zero.clg_headroom_delta);
        assert!(p_save.clg_headroom_delta < p_zero.clg_headroom_delta);
        assert!(p_perf.clg_up_threshold_delta < p_zero.clg_up_threshold_delta);
        assert!(p_save.clg_up_threshold_delta > p_zero.clg_up_threshold_delta);
        rt.set_preference_offset(0);
        let (_, _, p_back) = rt.infer(&input).unwrap();
        assert_eq!(p_back, p_zero);
        assert!(!rt.control_gate_open_for_input(false, true, &input));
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
        // 原配置间隔已小于 0.05（down 0.86 / up 0.88）时，负向偏置不能把 up 压到 down 或反向抬高
        assert_eq!(clg.up_threshold, 0.88);

        // 原配置有足够滞回空间时，负向偏置最多压到 down + 0.05
        let mut gap_clg = crate::chiri::config::CpuLoadGovernorConfig {
            up_threshold: 0.80,
            down_threshold: 0.70,
            ..Default::default()
        };
        apply_clg_bias_to_config(
            &mut gap_clg,
            ClgAiBias {
                up_threshold_delta: -10.0,
                ..Default::default()
            },
        );
        assert!((gap_clg.up_threshold - 0.75).abs() < 1e-6);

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

    #[test]
    fn calibrated_model_keeps_load_and_temperature_directions() {
        let rt = runtime();
        let base = base_input();
        let (_, _, cool) = rt.infer(&base).unwrap();

        let mut hot = base.clone();
        hot.cpu_temp_c = Some(80.0);
        hot.batt_temp_c = Some(45.0);
        let (_, _, hot_result) = rt.infer(&hot).unwrap();
        assert!(
            hot_result.clg_up_threshold_delta > cool.clg_up_threshold_delta,
            "hotter input should be less performance-biased on up_threshold"
        );
        assert!(
            hot_result.clg_headroom_delta < cool.clg_headroom_delta,
            "hotter input should be less performance-biased on headroom"
        );

        let mut load = base;
        load.core_utils = vec![0.9; 8];
        load.psi_cpu = 80.0;
        load.gpu_busy = Some(80.0);
        let (_, _, load_result) = rt.infer(&load).unwrap();
        assert!(
            load_result.clg_up_threshold_delta < cool.clg_up_threshold_delta,
            "higher load should be more performance-biased on up_threshold"
        );
        assert!(
            load_result.clg_headroom_delta > cool.clg_headroom_delta,
            "higher load should be more performance-biased on headroom"
        );
    }

    #[test]
    fn charging_power_is_not_treated_as_load() {
        let mut input = base_input();
        input.charge_state = "charging".to_string();
        input.batt_power_w = Some(15.0);
        let charging = extract_features(&input);
        assert_eq!(charging[8], 0.0, "charging power must be masked out");
        assert_eq!(charging[9], 0.0);

        input.charge_state = "discharging".to_string();
        let discharging = extract_features(&input);
        assert_eq!(discharging[9], 1.0);
        assert!(discharging[8] > 0.0);
    }

    #[test]
    fn temporal_features_track_history() {
        let mut history = AiHistory::default();
        let input = base_input();
        let basis = FeatureBasis::from_input(&input);
        let first = extract_features_with_history(&input, &history, &basis);
        history.update(&input, &basis);

        let mut next = input.clone();
        next.batt_temp_c = Some(44.0);
        next.core_utils = vec![0.9; 8];
        let next_basis = FeatureBasis::from_input(&next);
        let second = extract_features_with_history(&next, &history, &next_basis);
        assert!(second[36] > 0.0, "temperature delta should be positive");
        assert!(second[37] > 0.0, "util delta should be positive");
        assert!(second[38] > first[38], "util EMA should rise");
    }

    #[test]
    fn history_resets_on_app_or_mode_switch() {
        let input = base_input();
        let mut history = AiHistory::default();
        let basis = FeatureBasis::from_input(&input);
        history.update(&input, &basis);
        assert!(history.initialized);

        let switched_pkg = history.for_input(&AiInputSnapshot {
            package: "com.example.other".to_string(),
            ..input.clone()
        });
        assert!(!switched_pkg.initialized);

        let switched_mode = history.for_input(&AiInputSnapshot {
            mode: "fas".to_string(),
            ..input.clone()
        });
        assert!(!switched_mode.initialized);
        assert!(history.for_input(&input).initialized);
    }

    #[test]
    fn control_interval_is_500ms_when_enabled() {
        let rt = runtime();
        assert_eq!(rt.decision_interval(true), AI_CONTROL_INTERVAL);
        assert_eq!(rt.decision_interval(false), AI_SCREEN_OFF_INTERVAL);
        assert!(rt.control_gate_open(false, true));
        assert!(!rt.control_gate_open(false, false));
        assert!(rt.control_gate_open_for_mode(false, true, "default"));
        assert!(rt.control_gate_open_for_mode(false, true, "fas"));
        assert!(!rt.control_gate_open_for_mode(false, true, "vector"));
        assert!(!rt.control_gate_open_for_mode(false, true, "scenemode"));

        let disabled = disabled_runtime();
        assert_eq!(disabled.decision_interval(true), AI_SHADOW_INTERVAL);
        assert!(!disabled.control_gate_open(false, true));
        assert!(!disabled.control_gate_open_for_mode(false, true, "default"));
    }

    #[test]
    fn control_mode_observes_even_when_shadow_is_disabled() {
        let ai_yaml = crate::common::embedded_config_file("normal/ai.yaml")
            .unwrap()
            .replace("shadow_enabled: true", "shadow_enabled: false");
        let model_yaml = crate::common::embedded_config_file("normal/ai_model.yaml").unwrap();
        let mut rt = AiRuntime::from_sources(&ai_yaml, model_yaml).expect("control-mode config");
        let obs = rt
            .observe(base_input(), false, true)
            .expect("control gate should still produce observation when shadow is off");
        assert!(obs.control_gate_open);
        let mut protected = base_input();
        protected.mode = "vector".to_string();
        assert!(
            rt.observe(protected, false, true).is_none(),
            "vector/frozen/lab modes must not enter AI control"
        );
        let mut tuned = base_input();
        tuned.mode = "playback".to_string();
        tuned.clg_active = false;
        tuned.tuned_active = true;
        assert!(
            rt.observe(tuned, false, true).is_none(),
            "inactive CLG-EEM target must not enter control"
        );
    }
}
