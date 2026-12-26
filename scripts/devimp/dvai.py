#!/usr/bin/env python3
"""dvai.py —— ChiRi 慢速 AI 日志回放、门控核对与偏置校准。

Usage:
    python scripts/devimp/dvai.py <log-dir|ai_log>... [--model FILE] [--limits FILE]
        [--calibrate] [--out FILE]

纯标准库。读取 `devimp/ai_*.log` 的 schema 2 JSONL：先按头校验模型、特征/输出维度与
seq 连续性，再核对 `ctl` 门控、limits 和日志里的 `y`；`--calibrate` 只用 `ctl=true`
样本，在 tanh 前空间求一个每输出恒定偏置，使受控样本的原始输出均值归零。该偏置只修正
模型输出的整体偏移，不改变权重、特征、limits、控制门或消费者钳制，也不把它称为训练。
"""

import argparse
import ast
import collections
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_MODEL = ROOT / "module/config/normal/ai_model.yaml"
DEFAULT_LIMITS = ROOT / "module/config/normal/ai.yaml"

OUTPUT_NAMES = [
    "clg_up_threshold_delta",
    "clg_headroom_delta",
    "tuned_headroom_delta",
    "steady_decay_step_delta",
    "fas_perf_floor_delta",
    "fas_temp_threshold_delta_c",
    "eem_hysteresis_delta",
]
OUTPUT_PERF_DIRECTION = (-1.0, 1.0, 1.0, -1.0, 1.0, 1.0, 1.0)
ALLOWED_CONTROL_MODES = {"default", "reduce", "boost", "playback", "akmode", "fas", "faps"}
REQUIRED_KEYS = {"v", "ts", "seq", "model", "in", "f", "y", "p", "ctl", "us"}


def percentile(values, q):
    vals = sorted(values)
    if not vals:
        return None
    return vals[min(len(vals) - 1, int((len(vals) - 1) * q))]


def mean(values):
    return sum(values) / len(values) if values else 0.0


def finite_number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v)


def clamp_y(y):
    return max(-1.0 + 1e-6, min(1.0 - 1e-6, float(y)))


def parse_header(line):
    """解析首行 `# chiri-ai ...` 元数据；不合法返回空字典。"""
    if not line.startswith("# chiri-ai "):
        return {}
    out = {}
    for token in line.split():
        if "=" not in token:
            continue
        key, value = token.split("=", 1)
        if key in ("v", "schema", "input", "hidden", "output"):
            try:
                out[key] = int(value)
            except ValueError:
                return {}
        elif key in ("model",):
            out[key] = value
        elif key in ("features", "outputs"):
            out[key] = [x for x in value.split(",") if x]
    return out


def load_model(path):
    """读取本仓库 ai_model.yaml 的必填字段；保持纯标准库解析。"""
    path = Path(path)
    section = None
    model = {"features": [], "outputs": [], "w1": [], "w2": []}
    for raw in path.read_text(encoding="utf-8").splitlines():
        text = raw.split("#", 1)[0].rstrip()
        stripped = text.strip()
        if not stripped or stripped == "model:":
            if stripped == "model:":
                section = "model"
            continue
        if stripped in ("features:", "outputs:", "w1:", "w2:"):
            section = stripped[:-1]
            continue
        if stripped.startswith("- ") and section in ("features", "outputs"):
            model[section].append(stripped[2:].strip().strip("\"'"))
            continue
        if stripped.startswith("- ") and section in ("w1", "w2"):
            model[section].append(ast.literal_eval(stripped[2:].strip()))
            continue
        if stripped.startswith(("b1:", "b2:")):
            key, value = stripped.split(":", 1)
            model[key] = ast.literal_eval(value.strip())
            continue
        if section == "model" and ":" in stripped:
            key, value = stripped.split(":", 1)
            value = value.strip()
            if key == "id":
                model["id"] = value.strip("\"'")
            elif key in ("schema", "input_dim", "hidden_dim", "output_dim"):
                model[key] = int(value)
            elif key == "activation":
                model["activation"] = value.strip("\"'")
            elif key in ("b1", "b2"):
                model[key] = ast.literal_eval(value)
    required = ("id", "schema", "activation", "input_dim", "hidden_dim", "output_dim",
                "features", "outputs", "w1", "b1", "w2", "b2")
    missing = [key for key in required if key not in model]
    if missing:
        raise ValueError(f"模型缺少字段: {', '.join(missing)}")
    if model["activation"] != "tanh":
        raise ValueError("仅支持 tanh 激活")
    if model["input_dim"] != 45 or model["output_dim"] != 7:
        raise ValueError("模型输入/输出维度不符合 schema 2")
    if len(model["features"]) != model["input_dim"] or len(model["outputs"]) != model["output_dim"]:
        raise ValueError("模型特征/输出名数量不符合维度")
    if model["outputs"] != OUTPUT_NAMES:
        raise ValueError("模型输出顺序与 ai.rs OUTPUT_NAMES 不一致")
    hidden = model["hidden_dim"]
    if not 1 <= hidden <= 64:
        raise ValueError("hidden_dim 超出 1..=64")
    if len(model["w1"]) != hidden or any(len(row) != model["input_dim"] for row in model["w1"]):
        raise ValueError("w1 形状不合法")
    if len(model["b1"]) != hidden:
        raise ValueError("b1 形状不合法")
    if len(model["w2"]) != model["output_dim"] or any(len(row) != hidden for row in model["w2"]):
        raise ValueError("w2 形状不合法")
    if len(model["b2"]) != model["output_dim"]:
        raise ValueError("b2 形状不合法")
    for group in ("w1", "w2"):
        for row in model[group]:
            if any(not finite_number(v) for v in row):
                raise ValueError(f"{group} 含非有限值")
    for group in ("b1", "b2"):
        if any(not finite_number(v) for v in model[group]):
            raise ValueError(f"{group} 含非有限值")
    return model


def forward(model, features):
    """按 ai.rs 的同序前向计算，用于核对日志中的 y。"""
    hidden = []
    for row, bias in zip(model["w1"], model["b1"]):
        acc = float(bias)
        acc += sum(float(w) * float(x) for w, x in zip(row, features))
        hidden.append(math.tanh(acc))
    raw = []
    for row, bias in zip(model["w2"], model["b2"]):
        acc = float(bias)
        acc += sum(float(w) * float(h) for w, h in zip(row, hidden))
        raw.append(math.tanh(acc))
    return raw


def load_limits(path):
    """只解析 ai.yaml 的 limits: 子块，避免引入 PyYAML 依赖。"""
    path = Path(path)
    out = {}
    in_limits = False
    block_indent = 0
    for raw in path.read_text(encoding="utf-8").splitlines():
        text = raw.split("#", 1)[0].rstrip()
        if not text.strip():
            continue
        indent = len(text) - len(text.lstrip())
        stripped = text.strip()
        if stripped == "limits:":
            in_limits = True
            block_indent = indent
            continue
        if not in_limits:
            continue
        if indent <= block_indent:
            break
        if ":" in stripped:
            key, value = stripped.split(":", 1)
            try:
                out[key.strip()] = abs(float(value.strip()))
            except ValueError:
                continue
    if not all(name in out for name in OUTPUT_NAMES):
        missing = [name for name in OUTPUT_NAMES if name not in out]
        raise ValueError(f"limits 缺少输出: {', '.join(missing)}")
    return out


def preference_map(raw, limits, prefs):
    """复现 ai.rs 的 `from_raw_with_preference`，用于校准前后对比。"""
    values = list(raw)
    for i, name in enumerate(OUTPUT_NAMES):
        pref = int(prefs[i])
        alpha = abs(pref) / 4.0
        direction = -1.0 if pref < 0 else 1.0
        y = max(-1.0, min(1.0, values[i]))
        if pref != 0:
            y = y * (1.0 - alpha) + OUTPUT_PERF_DIRECTION[i] * direction * alpha
        values[i] = y * limits[name]
    return values


def solve_zero_bias(pre_values):
    """求常值 delta，使 mean(tanh(pre_i + delta)) == 0；单调二分。"""
    if not pre_values:
        return 0.0
    lo, hi = -8.0, 8.0
    for _ in range(80):
        mid = (lo + hi) / 2.0
        avg = sum(math.tanh(v + mid) for v in pre_values) / len(pre_values)
        if avg > 0.0:
            hi = mid
        else:
            lo = mid
    return (lo + hi) / 2.0


def collect_paths(inputs):
    paths = []
    for item in inputs:
        path = Path(item)
        if path.is_file():
            if path.name.startswith("ai_") and path.suffix == ".log":
                paths.append(path)
        elif path.is_dir():
            paths.extend(path.rglob("ai_*.log"))
    return sorted({path.resolve() for path in paths})


def analyze_file(path, model=None, limits=None):
    """逐行解析一份 AI 日志，返回聚合状态与受控样本（不把整份 JSON 留在内存）。"""
    errors = []
    header = {}
    stats = {
        "rows": 0,
        "ctl": 0,
        "invalid": 0,
        "seq_errors": 0,
        "gating_errors": 0,
        "limit_errors": 0,
        "replay_checked": 0,
        "replay_errors": 0,
        "replay_max_err": 0.0,
        "modes": collections.Counter(),
        "ctl_modes": collections.Counter(),
        "screen_off": 0,
        "ctl_yes": 0,
        "ctl_no": 0,
    }
    ctl_samples = []
    seq = None
    with path.open(encoding="utf-8", errors="replace") as stream:
        for line_no, raw in enumerate(stream, 1):
            if not raw.startswith("#"):
                continue
            header = parse_header(raw.rstrip("\n"))
            if not header:
                errors.append((str(path), line_no, "bad header"))
            break
        if not header:
            return header, stats, ctl_samples, errors
        for line_no, raw in enumerate(stream, 1):
            if not raw.strip():
                continue
            try:
                row = json.loads(raw)
            except json.JSONDecodeError as exc:
                stats["invalid"] += 1
                errors.append((str(path), line_no, f"json: {exc.msg}"))
                continue
            stats["rows"] += 1
            missing = REQUIRED_KEYS - set(row)
            if missing:
                stats["invalid"] += 1
                errors.append((str(path), line_no, f"missing keys: {sorted(missing)}"))
                continue
            try:
                v = int(row["v"])
                seq_now = int(row["seq"])
                fvals = [float(x) for x in row["f"]]
                yvals = [float(x) for x in row["y"]]
                if (v != header.get("v") or row.get("model") != header.get("model")
                        or len(fvals) != header.get("input", 0)
                        or len(yvals) != header.get("output", 0)
                        or any(not math.isfinite(x) for x in fvals + yvals)):
                    raise ValueError("schema/model/dimension/non-finite")
                if not isinstance(row.get("p"), dict) or sorted(row["p"]) != sorted(OUTPUT_NAMES):
                    raise ValueError("p keys")
                pvals = [float(row["p"][name]) for name in OUTPUT_NAMES]
                if any(not math.isfinite(x) for x in pvals):
                    raise ValueError("p non-finite")
                pref = int(row.get("pref", 0))
                if not -4 <= pref <= 4:
                    raise ValueError("pref range")
            except (TypeError, ValueError) as exc:
                stats["invalid"] += 1
                errors.append((str(path), line_no, f"row: {exc}"))
                continue
            if seq is not None and seq_now != seq + 1:
                stats["seq_errors"] += 1
            seq = seq_now
            inp = row["in"]
            mode = inp.get("mode", "-")
            stats["modes"][mode] += 1
            stats["screen_off"] += not bool(inp.get("screen"))
            ctl = bool(row.get("ctl"))
            stats["ctl"] += ctl
            stats["ctl_yes"] += ctl
            stats["ctl_no"] += not ctl
            if ctl:
                stats["ctl_modes"][mode] += 1
            expected_ctl = bool(
                inp.get("screen")
                and not inp.get("halt")
                and inp.get("clg")
                and mode in ALLOWED_CONTROL_MODES
            )
            if ctl != expected_ctl:
                stats["gating_errors"] += 1
                if len(errors) < 20:
                    errors.append((str(path), line_no, "ctl gate mismatch"))
            # 当前 ai.yaml 的 limits 是安全边界；历史日志的 p 也应满足同一配置。
            if limits:
                if any(abs(pvals[i]) > limits[OUTPUT_NAMES[i]] + 1e-5
                       for i in range(len(OUTPUT_NAMES))):
                    stats["limit_errors"] += 1
            # 只有模型身份一致时才做前向核对，避免把不同版权重误报为损坏。
            if (model and model.get("id") == header.get("model")
                    and model.get("schema") == header.get("schema")
                    and model.get("input_dim") == len(fvals)):
                stats["replay_checked"] += 1
                replay = forward(model, fvals)
                err = max(abs(a - b) for a, b in zip(replay, yvals))
                stats["replay_max_err"] = max(stats["replay_max_err"], err)
                if err > 5e-4:
                    stats["replay_errors"] += 1
            if ctl:
                ctl_samples.append((mode, fvals[10], inp.get("ctemp"), pref, yvals))
    return header, stats, ctl_samples, errors


def combine_file_results(file_results, limits):
    headers = {json.dumps(res[0], sort_keys=True, ensure_ascii=False) for res in file_results}
    total = collections.Counter()
    modes = collections.Counter()
    ctl_modes = collections.Counter()
    errors = []
    ctl_samples = []
    replay_max = 0.0
    for header, stats, samples, errs in file_results:
        total.update({k: v for k, v in stats.items()
                      if isinstance(v, (int, float)) and k not in ("replay_max_err",)})
        modes.update(stats["modes"])
        ctl_modes.update(stats["ctl_modes"])
        errors.extend(errs)
        ctl_samples.extend(samples)
        replay_max = max(replay_max, stats.get("replay_max_err", 0.0))
    total["replay_max_err"] = replay_max
    return headers, total, modes, ctl_modes, ctl_samples, errors


def state_buckets(samples):
    out = collections.defaultdict(list)
    for mode, util, temp, pref, y in samples:
        out[f"mode:{mode}"].append((pref, y))
        if finite_number(util):
            if util < 0.4:
                out["util:low<0.40"].append((pref, y))
            elif util >= 0.65:
                out["util:high>=0.65"].append((pref, y))
        if finite_number(temp):
            if temp < 45.0:
                out["cpu_temp:cool<45"].append((pref, y))
            elif temp >= 58.0:
                out["cpu_temp:hot>=58"].append((pref, y))
    return out


def render_report(paths, headers, total, modes, ctl_modes, ctl_samples, errors,
                  model, limits, candidate_b2=None):
    lines = [
        "# dvai.py —— ChiRi 慢速 AI 日志回放与校准",
        f"# 输入文件: {len(paths)}",
        f"# 模块: {ROOT}",
        f"# 模型文件: {model['id']} schema={model['schema']} dims={model['input_dim']}->{model['hidden_dim']}->{model['output_dim']}",
        "",
        "## 1. 完整性与门控",
        f"- 记录数={total['rows']}，解析/字段错误={total['invalid']}，seq 断点={total['seq_errors']}",
        f"- `ctl=true`={total['ctl_yes']}，`ctl=false`={total['ctl_no']}，门控不匹配={total['gating_errors']}",
        f"- limits 越界={total['limit_errors']}；前向回放检查={total['replay_checked']} 条，"
        f"超差(>5e-4)={total['replay_errors']}，最大回放误差={total['replay_max_err']:.2e}",
        f"- 所有模式={dict(sorted(modes.items()))}",
        f"- 受控模式={dict(sorted(ctl_modes.items()))}",
    ]
    if errors:
        lines.append(f"- 前若干错误: {errors[:12]}")
    lines += ["", "## 2. 受控样本输出（`ctl=true`，按日志 `y`）"]
    for i, name in enumerate(OUTPUT_NAMES):
        vals = [s[4][i] for s in ctl_samples]
        if not vals:
            continue
        lines.append(
            f"- `{name}` y mean={mean(vals):+.6f} p10/p50/p90="
            f"{percentile(vals,.1):+.5f}/{percentile(vals,.5):+.5f}/{percentile(vals,.9):+.5f} "
            f"limit={limits[name]:.4g}"
        )
    if candidate_b2 is not None:
        lines += [
            "",
            "## 3. 零偏校准（只改输出层 b2）",
            "- 方法：对 `ctl=true` 的 `y` 反算 `atanh(y)`，二分求每输出常数 shift，使 `tanh(atanh(y)+shift)` 均值≈0。",
            "- 用途：去掉当前先验在受控分布上的整体偏向；不改变特征、隐藏层、limits、控制门或消费者钳制。",
            f"- 原 b2: {model['b2']}",
            f"- 建议 b2: {candidate_b2}",
        ]
        b2_after = candidate_b2
        y_after = [
            [math.tanh(math.atanh(clamp_y(s[4][i])) + (b2_after[i] - model["b2"][i]))
             for i in range(len(OUTPUT_NAMES))]
            for s in ctl_samples
        ]
        lines.append("- 校准后受控样本均值（up/headroom/steady_decay/eem）: " +
                     ", ".join(f"{OUTPUT_NAMES[i]}={mean([v[i] for v in y_after]):+.6f}"
                               for i in (0, 1, 3, 6)))
        buckets = state_buckets(ctl_samples)
        lines += ["", "### 按状态复核（校准后 y 的均值，pref=0 视图）"]
        for key in sorted(buckets):
            items = buckets[key]
            ys = [
                [math.tanh(math.atanh(clamp_y(sample[1][i])) +
                           (b2_after[i] - model["b2"][i])) for i in range(len(OUTPUT_NAMES))]
                for sample in items
            ]
            lines.append(
                f"- `{key}` n={len(ys)} up={mean([v[0] for v in ys]):+.4f} "
                f"head={mean([v[1] for v in ys]):+.4f} "
                f"sd={mean([v[3] for v in ys]):+.4f} eem={mean([v[6] for v in ys]):+.4f}"
            )
    lines += ["", "## 4. 限制",
              "- 这是观测日志上的输出偏置校准，不是因果训练；没有反事实，不声称功耗/FPS 收益。",
              "- 只使用同版本/schema/模型的 `ctl=true` 样本；跨模型日志必须分开处理。",
              "- 校准只改变 b2；`b1/w1/w2/特征顺序/limits/模式门控` 未变。"]
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="+", help="日志目录或 ai_*.log 文件")
    parser.add_argument("--model", type=Path, default=DEFAULT_MODEL)
    parser.add_argument("--limits", type=Path, default=DEFAULT_LIMITS)
    parser.add_argument("--calibrate", action="store_true", help="输出零偏校准候选 b2")
    parser.add_argument("--allow-model-mismatch", action="store_true",
                        help="分析历史 model 版本；跳过前向回放且不生成候选 b2")
    parser.add_argument("--out", type=Path, help="把报告写到项目内文件")
    args = parser.parse_args(argv)

    try:
        model = load_model(args.model)
        limits = load_limits(args.limits)
    except (OSError, ValueError) as exc:
        print(f"[!] 配置读取失败: {exc}", file=sys.stderr)
        return 2
    paths = collect_paths(args.inputs)
    if not paths:
        print("[!] 未找到 ai_*.log", file=sys.stderr)
        return 2
    results = [analyze_file(path, model, limits) for path in paths]
    headers, total, modes, ctl_modes, ctl_samples, errors = combine_file_results(results, limits)
    if len(headers) != 1:
        print(f"[!] 混合了多个版本/model: {len(headers)} 组", file=sys.stderr)
        return 1
    header = results[0][0]
    model_matches = (header.get("model") == model.get("id")
                     and header.get("schema") == model.get("schema"))
    if not model_matches and not args.allow_model_mismatch:
        print(f"[!] 日志模型 {header.get('model')} schema={header.get('schema')} "
              f"与模型文件 {model.get('id')} schema={model.get('schema')} 不一致", file=sys.stderr)
        return 1
    candidate = None
    if args.calibrate and not model_matches:
        print("[!] 历史 model 与当前模型文件不一致，不能把校准量写回当前 b2", file=sys.stderr)
        return 2
    if args.calibrate:
        if not ctl_samples:
            print("[!] 无 ctl=true 样本，无法校准", file=sys.stderr)
            return 1
        shifts = []
        for i in range(len(OUTPUT_NAMES)):
            pre = [math.atanh(clamp_y(sample[4][i])) for sample in ctl_samples]
            shifts.append(solve_zero_bias(pre))
        candidate = [round(model["b2"][i] + shifts[i], 6) for i in range(len(OUTPUT_NAMES))]
    report = render_report(paths, headers, total, modes, ctl_modes, ctl_samples, errors,
                           model, limits, candidate)
    if total["invalid"] or total["seq_errors"] or total["replay_errors"]:
        rc = 1
    else:
        rc = 0
    if args.out:
        out = args.out.resolve()
        if not out.is_relative_to(ROOT):
            print("[!] --out 必须位于项目内", file=sys.stderr)
            return 2
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(report, encoding="utf-8")
        print(f"written: {out} (rows={total['rows']}, ctl={total['ctl_yes']}, invalid={total['invalid']})")
    else:
        print(report, end="")
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
