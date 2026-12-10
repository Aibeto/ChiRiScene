#!/usr/bin/env python3
"""dvpgo.py —— 从 PGO 日志快照去重、校验并汇总函数级 profile。

只读解压后的 devimp 日志目录，不碰设备、不修改原始 perf.data。

用法:
    python3 scripts/devimp/dvpgo.py <解压目录> \
        --manifest <原版本未剥离 chiri> \
        [--simpleperf <linux simpleperf 路径>] [--out <输出目录>]

设计口径:
- 同一个 `perf_*.data` 在多个 logs snapshot 中重复出现时只计一次，以 manifest 的
  `ts`/`file` 为轮次身份；没有 manifest 的文件默认丢弃，`--allow-orphan` 才允许读取，
  且会在报告中单列。
- manifest 与 perf.data 目录必须同一批次；要求 `tier=2`（cpu-cycles 无 ETM）、
  `freq=1000`，否则默认跳过（`--allow-legacy` 才放宽）。
- 只统计 `Simpleperf` 中 `Shared Object` 指向目标 chiri 的样本；
  `--no-inherit` 由采样端保证，历史文件里若仍出现 dumpsys 也按 DSO 过滤。
- 符号表、build-id 都是硬门槛：原版本二进制必须存在且带 `.symtab`；
  该二进制 build-id 与 perf.data 内记录不一致时拒绝生成正式 profile。
- 输出 LLVM 文本 sample profile（`function:count:0`），再交给
  `llvm-profdata merge --sample` 生成 `.profdata`，供 `-Cprofile-sample-use`。
"""

import argparse
import collections
import csv
import hashlib
import io
import os
import re
import shutil
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import dvcommon as dc  # noqa: E402


def _read_manifest(path):
    rows = []
    with open(path, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            fields = {}
            for token in line.split():
                if "=" in token:
                    key, value = token.split("=", 1)
                    fields[key] = value
            if fields.get("file"):
                rows.append(fields)
    return rows


def _snapshot_manifests(root):
    found = []
    for dirpath, _dirs, files in os.walk(root):
        if os.path.basename(dirpath) != "pgo" or "manifest.txt" not in files:
            continue
        p = os.path.join(dirpath, "manifest.txt")
        for row in _read_manifest(p):
            row["_manifest"] = p
            row["_pgo_dir"] = dirpath
            found.append(row)
    return found


def _file_identity(path):
    if not os.path.isfile(path):
        return None
    with open(path, "rb") as fh:
        head = fh.read(8)
    return head


def _is_perf(path):
    return _file_identity(path) == b"PERFILE2"


def _nm_symbols(binary, llvm_nm):
    """返回 [(start, end, name)]（升序）；只取普通函数符号，不猜 stripped 地址。"""
    try:
        raw = subprocess.check_output([llvm_nm, "-S", "-n", binary], text=True, stderr=subprocess.STDOUT)
    except Exception:
        return None
    syms = []
    for line in raw.splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        try:
            addr = int(parts[0], 16)
        except ValueError:
            continue
        # `llvm-nm -S -n` 的标准布局是 `addr size type name`。
        # GNU nm 对零尺寸符号会省略 size，退化布局是 `addr type name`；
        # 没有 size 的符号区间无法做地址归属，必须跳过而不是猜。
        if len(parts) >= 4 and all(c in "0123456789abcdefABCDEF" for c in parts[1]):
            try:
                size = int(parts[1], 16)
            except ValueError:
                continue
            typ, name = parts[2], " ".join(parts[3:])
        else:
            continue
        if typ.lower() not in ("t", "w") or not size or not name:
            continue
        syms.append((addr, addr + size, name))
    syms.sort()
    return syms


def _vaddr_to_symbol(syms, starts, addr):
    # 函数数量 5 万+，二分定位后只核对邻近几项
    import bisect
    i = bisect.bisect_right(starts, addr) - 1
    if i < 0:
        return None
    start, end, name = syms[i]
    return name if start <= addr < end else None


def _report_samples(perf, simpleperf, target_dso, syms, starts):
    cmd = [simpleperf, "report", "-i", perf, "--sort", "dso,symbol,vaddr_in_file", "--csv", "-n",
           "--percent-limit", "0"]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.strip() or f"simpleperf report failed: {perf}")
    counts = collections.Counter()
    rows = 0
    total = 0
    lines = proc.stdout.splitlines()
    # simpleperf CSV 前几行是 Cmdline/Arch/Event/Samples，字段名不一定连续；
    # 找到以 `Overhead,` 开头的表头后，喂给 DictReader 的是表头 + 后续数据。
    header_at = next((i for i, line in enumerate(lines) if line.startswith("Overhead,")), None)
    if header_at is None:
        raise RuntimeError(f"simpleperf CSV has no header: {perf}")
    reader = csv.DictReader(io.StringIO("\n".join(lines[header_at:])))
    for record in reader:
        dso = record.get("Shared Object", "").strip()
        if not _is_target_dso(dso, target_dso):
            continue
        try:
            rows += 1
            n = int(record.get("Sample", "0"))
            vaddr = int(record.get("VaddrInFile", "0"), 0)
        except (ValueError, TypeError):
            continue
        total += n
        symbol = _vaddr_to_symbol(syms, starts, vaddr)
        if symbol:
            counts[symbol] += n
        else:
            # [unsymbolized] 不把 `chiri[+...]` 当作真实函数名；计数保留在报告中
            counts["<unsymbolized>"] += n
    return counts, rows, total, proc


def _build_id(path, llvm_readelf):
    try:
        out = subprocess.check_output([llvm_readelf, "-n", path], text=True,
                                      stderr=subprocess.STDOUT)
    except Exception:
        return None
    m = re.search(r"Build ID:\s*([0-9a-fA-F]+)", out)
    return m.group(1).lower() if m else None


def _perf_build_id(perf, simpleperf, dso_name="chiri"):
    """从 simpleperf dump 的 build_id 段取目标 DSO 的 ID；不能用文件 mtime 代替。"""
    proc = subprocess.run([simpleperf, "dump", "-i", perf], capture_output=True, text=True)
    if proc.returncode != 0:
        return None
    current = None
    for line in proc.stdout.splitlines():
        s = line.strip()
        if s.startswith("build_id "):
            current = s.split("build_id ", 1)[1].lower()
        elif s.startswith("filename ") and os.path.basename(s.split("filename ", 1)[1]) == dso_name:
            return current
    return None


def _perf_cmdline(perf, simpleperf):
    proc = subprocess.run([simpleperf, "report", "-i", perf, "--sort", "dso",
                           "--csv", "-n", "--percent-limit", "0"],
                          capture_output=True, text=True)
    for line in proc.stdout.splitlines():
        if line.startswith("Cmdline:"):
            return line[len("Cmdline:"):].strip()
    return ""


def _sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def _is_target_dso(dso, target_dso):
    """允许设备路径 `/data/adb/modules/.../chiri` 与本地未剥离路径映射到同一 DSO。"""
    if not dso:
        return False
    if dso == target_dso or os.path.normpath(dso) == os.path.normpath(target_dso):
        return True
    name = os.path.basename(dso)
    target = os.path.basename(target_dso)
    return name == target and not dso.startswith("[")


def _dedupe_rows(rows):
    seen = set()
    out = []
    for row in rows:
        key = (row.get("file"), row.get("ts"), row.get("tier"), row.get("freq"),
               row.get("soc"), row.get("kernel"), row.get("exe"), row.get("fg"))
        if key in seen:
            continue
        seen.add(key)
        out.append(row)
    return out


def collect(root, allow_legacy=False, allow_orphan=False):
    rows = _dedupe_rows(_snapshot_manifests(root))
    accepted = []
    skipped = []
    for row in rows:
        p = os.path.join(row["_pgo_dir"], row["file"])
        if not _is_perf(p):
            skipped.append((row, "not_perf"))
            continue
        if row.get("tier") != "2" and not allow_legacy:
            skipped.append((row, "tier_not_cpu_cycles"))
            continue
        if row.get("freq") != "1000" and not allow_legacy:
            skipped.append((row, "freq_not_1000"))
            continue
        accepted.append((row, p))
    if allow_orphan:
        known = {row.get("file") for row in rows}
        for dirpath, _dirs, files in os.walk(root):
            if os.path.basename(dirpath) != "pgo":
                continue
            for fn in files:
                if fn.startswith("perf_") and fn.endswith(".data") and fn not in known:
                    p = os.path.join(dirpath, fn)
                    if _is_perf(p):
                        accepted.append(({"file": fn, "tier": "orphan", "_pgo_dir": dirpath}, p))
    return accepted, skipped


def parse_args(argv=None):
    ap = argparse.ArgumentParser(description="PGO perf.data -> LLVM sample profile")
    ap.add_argument("input", help="已解压日志根目录")
    ap.add_argument("--manifest", required=True, help="原版本未剥离 chiri（必须含 .symtab）")
    ap.add_argument("--simpleperf", default=shutil.which("simpleperf") or
                    "/home/aibeto/.local/ndk/r24/simpleperf/bin/linux/x86_64/simpleperf")
    ap.add_argument("--llvm-nm", default=shutil.which("llvm-nm") or "llvm-nm")
    ap.add_argument("--llvm-readelf", default=shutil.which("llvm-readelf") or "llvm-readelf")
    ap.add_argument("--llvm-profdata", default=shutil.which("llvm-profdata") or "llvm-profdata")
    ap.add_argument("--out", default=None, help="输出目录（默认 devimpbin/_analysis/pgo）")
    ap.add_argument("--allow-legacy", action="store_true", help="允许 tier=2/freq=1000 之外的旧样本")
    ap.add_argument("--allow-orphan", action="store_true", help="允许 manifest 未登记文件（报告单列）")
    ap.add_argument("--allow-binary-mismatch", action="store_true",
                    help="仅在离线验证格式时允许未剥离二进制与样本版本不一致")
    return ap


def _select_snapshot(accepted, allow_binary_mismatch=False):
    """同一文件可能在多个外层快照出现；选择其所在 pgo 目录与 manifest 最早/最新的实际文件。

    这里不复制文件，只按 manifest 的 `_pgo_dir` 查找；若被清理掉，保留该行并在读取时跳过。
    """
    by_file = {}
    # 所有可选样本必须同属一个 binary 指纹；混版本合并会把不同地址布局的
    # 同名函数错误相加。正式路径不允许混版本，格式验证时也强制单一版本。
    exe_values = {row.get("exe") for row, _ in accepted if row.get("exe")}
    if len(exe_values) > 1 and not allow_binary_mismatch:
        print(f"[!] 样本包含多个 exe 指纹，拒绝合并: {sorted(exe_values)}")
        return None
    for row, perf in accepted:
        by_file.setdefault(row.get("file"), []).append(row)
    out = []
    for file, group in by_file.items():
        # 同 file、同 manifest 元数据的多份快照都属于同一轮，选一个仍存在的即可。
        for row in group:
            p = os.path.join(row["_pgo_dir"], file or "")
            if _is_perf(p):
                out.append((row, p))
                break
    return out


def main(argv=None):
    dc.setup_console()
    ap = parse_args(argv)
    a = ap.parse_args(argv)

    if not os.path.isdir(a.input):
        ap.error("input 不是目录")
    if not os.path.isfile(a.manifest):
        ap.error("缺少原版本未剥离 chiri")
    out = os.path.abspath(a.out or os.path.join("devimpbin", "_analysis", "pgo"))
    os.makedirs(out, exist_ok=True)

    syms = _nm_symbols(a.manifest, a.llvm_nm)
    if not syms:
        print("[!] 未剥离二进制没有可用函数符号，拒绝生成 profile")
        return 2
    starts = [entry[0] for entry in syms]
    build_id = _build_id(a.manifest, a.llvm_readelf)
    if not build_id:
        print("[!] 未剥离二进制没有 GNU build-id；正式 profile 必须可验证同源")
        if not a.allow_binary_mismatch:
            return 2
    try:
        target_dso = os.path.abspath(a.manifest)
    except Exception:
        target_dso = a.manifest

    accepted, skipped = collect(a.input, a.allow_legacy, a.allow_orphan)
    accepted = _select_snapshot(accepted, a.allow_binary_mismatch)
    if accepted is None:
        return 2
    report = ["# dvpgo report", f"# input={os.path.abspath(a.input)}",
              f"# binary={target_dso}", f"# symbols={len(syms)}",
              f"# build_id={build_id or 'missing'} sha256={_sha256(a.manifest)[:16]}",
              "", "## accepted"]
    total_counts = collections.Counter()
    sample_total = 0
    used = 0
    for row, perf in accepted:
        try:
            cmdline = _perf_cmdline(perf, a.simpleperf)
            if not cmdline:
                raise RuntimeError("perf.data has no Cmdline")
            if "--no-inherit" not in cmdline and not a.allow_binary_mismatch:
                skipped.append((row, "legacy_inherit:missing --no-inherit"))
                continue
            # 同一个 manifest exe 指纹只能配同一个未剥离 binary；否则地址归属不成立。
            if not a.allow_binary_mismatch:
                stat = os.stat(a.manifest)
                expected = f"{stat.st_size}:{int(stat.st_mtime)}"
                if row.get("exe") and row["exe"] != expected:
                    skipped.append((row, f"binary_fingerprint_mismatch:{row['exe']}!={expected}"))
                    continue
                perf_build_id = _perf_build_id(perf, a.simpleperf)
                if perf_build_id != build_id:
                    skipped.append((row, f"build_id_mismatch:{perf_build_id or 'missing'}!={build_id}"))
                    continue
            counts, rows, n, proc = _report_samples(perf, a.simpleperf, target_dso, syms, starts)
        except Exception as e:
            skipped.append((row, f"report_failed:{e}"))
            continue
        sample_total += n
        used += 1
        total_counts.update(counts)
        report.append(f"{row.get('ts','?')} {row.get('file','?')} tier={row.get('tier','?')} "
                      f"samples={n} rows={rows} fg={row.get('fg','-')}")
        report.append("  " + (proc.stdout.splitlines()[0] if proc.stdout else ""))
    if skipped:
        report += ["", "## skipped"]
        report += [f"{r.get('file','?')} reason={why}" for r, why in skipped]
    report += ["", "## profile"]
    profile = sorted(total_counts.items(), key=lambda kv: (-kv[1], kv[0]))
    for name, count in profile:
        if name != "<unsymbolized>":
            report.append(f"{name}: {count}")
    report.append(f"# unsymbolized={total_counts.get('<unsymbolized>', 0)}")
    report.append(f"# accepted={used} samples={sample_total} functions={len(profile)}")

    raw = os.path.join(out, "chiri.pgo.txt")
    with open(raw, "w", encoding="utf-8", newline="\n") as fh:
        for name, count in profile:
            if name != "<unsymbolized>" and count > 0:
                fh.write(f"{name}:{count}:0\n")
    report.append(f"# raw={raw}")

    profdata = os.path.join(out, "chiri.profdata")
    merge = subprocess.run([a.llvm_profdata, "merge", "--sample", raw, "-o", profdata],
                           capture_output=True, text=True)
    if merge.returncode != 0:
        report.append(f"# merge_failed={merge.stderr.strip()}")
    else:
        report.append(f"# profdata={profdata}")
        show = subprocess.run([a.llvm_profdata, "show", profdata, "--sample", "--all-functions",
                               "--counts"], capture_output=True, text=True)
        report.append(f"# profdata_verify={show.returncode}")
    path = dc.write_report(out, "report.txt", report)
    dc.announce("dvpgo", path, [f"accepted={used} samples={sample_total}", f"functions={len(profile)}"])
    return 0 if merge.returncode == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
