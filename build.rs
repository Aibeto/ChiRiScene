//! build.rs: [bpf-linker-install] [lto] [ebpf-build] [webui-embed]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// [bpf-linker-install]

/// bpf-linker 可执行文件名：Windows 下带 .exe，其余平台无扩展名
fn bpf_linker_name() -> &'static str {
    if cfg!(windows) {
        "bpf-linker.exe"
    } else {
        "bpf-linker"
    }
}

/// 检查 bpf-linker 是否已存在于 PATH（CI 预装 / 系统已装则跳过安装）
fn bpf_linker_on_path() -> bool {
    env::var_os("PATH")
        .map(|p| env::split_paths(&p).any(|d| d.join(bpf_linker_name()).is_file()))
        .unwrap_or(false)
}

/// 确保 bpf-linker 可用：已存在则跳过，否则安装并严格校验 exit code（防 install 静默失败拖到链接阶段）
fn ensure_bpf_linker(tools_dir: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let tools_bin = tools_dir.join("bin");
    let linker = tools_bin.join(bpf_linker_name());
    // 1) PATH 中已有 bpf-linker（如 CI 预装的预编译版）直接复用
    if bpf_linker_on_path() {
        println!("cargo:warning=✅ bpf-linker 已在 PATH，跳过安装");
        return Ok(linker);
    }
    // 2) 之前的构建已安装过
    if linker.exists() {
        println!("cargo:warning=✅ bpf-linker 已就绪: {}", linker.display());
        return Ok(linker);
    }

    // 3) Windows 本机：bpf-linker 源码编译依赖 os::unix API 无法构建，本地跳过安装（产物由 CI 生成）
    if cfg!(windows) {
        return Err(
            "Windows 本机无现成 bpf-linker（源码编译依赖 os::unix，无法在 Windows 构建），跳过安装"
                .into(),
        );
    }

    println!("cargo:warning=⏳ 正在安装 bpf-linker（可能需数分钟）...");
    let install = Command::new("cargo")
        .args([
            "install",
            "bpf-linker",
            "--force",
            "--root",
            tools_dir.to_str().ok_or("tools_dir 非 UTF-8")?,
            "--target-dir",
            tools_dir.to_str().ok_or("tools_dir 非 UTF-8")?,
        ])
        .env_remove("RUSTUP_TOOLCHAIN")
        .output();
    match install {
        Ok(out) if !out.status.success() => {
            // 打印完整 stderr，方便 CI 定位（如系统缺少 LLVM 时 llvm-sys 构建失败）
            eprintln!(
                "cargo install bpf-linker 失败 (status: {})\n--- stderr ---\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            return Err("bpf-linker 安装失败，常见原因：缺少系统 LLVM，需安装 llvm/clang".into());
        }
        Err(e) => return Err(format!("无法执行 cargo install bpf-linker: {e}").into()),
        _ => {}
    }
    if !linker.exists() {
        return Err(format!("bpf-linker 安装完成但未找到产物: {}", linker.display()).into());
    }
    println!("cargo:warning=✅ bpf-linker 安装完成: {}", linker.display());
    Ok(linker)
}

// [lto]

/// 模块级 LTO 等级。用户口径是 full / thin / off，Cargo/rustc 侧 full 必须写成 `fat`
///（直接传 `full` 会报 `incorrect value `full` for codegen option `lto``）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LtoLevel {
    Full,
    Thin,
    Off,
}

impl LtoLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Thin => "thin",
            Self::Off => "off",
        }
    }

    fn cargo_value(self) -> &'static str {
        match self {
            Self::Full => "fat",
            Self::Thin => "thin",
            Self::Off => "off",
        }
    }

    /// 按模块的回退阶梯：full → thin → off（None = 已到底）
    fn next(self) -> Option<Self> {
        match self {
            Self::Full => Some(Self::Thin),
            Self::Thin => Some(Self::Off),
            Self::Off => None,
        }
    }
}

/// eBPF 模块的 LTO 策略（由 xtask 通过环境变量下发）
///
/// - `CHIRI_LTO`：full / thin / off；未设置（例如直接 `cargo build --release`）按 full。
/// - `CHIRI_LTO_FALLBACK`：1 = 允许本模块独立回退（CI 的 auto），
///   0 = 固定档位（本地已询问过一次，全部模块共用同一档）。未设置按 1。
fn lto_policy() -> (LtoLevel, bool) {
    // 档位变化必须重跑本构建脚本，否则 eBPF 产物会沿用旧 LTO 设置
    println!("cargo:rerun-if-env-changed=CHIRI_LTO");
    println!("cargo:rerun-if-env-changed=CHIRI_LTO_FALLBACK");

    let level = match env::var("CHIRI_LTO").ok().as_deref().map(str::trim) {
        Some("thin") => LtoLevel::Thin,
        Some("off") => LtoLevel::Off,
        Some("full") | Some("fat") | Some("auto") | Some("") | None => LtoLevel::Full,
        Some(other) => {
            println!("cargo:warning=⚠ 未知 CHIRI_LTO={other}，按 full 处理");
            LtoLevel::Full
        }
    };
    let fallback = env::var("CHIRI_LTO_FALLBACK")
        .map(|value| value.trim() != "0")
        .unwrap_or(true);
    (level, fallback)
}

// [ebpf-build]

/// 写 eBPF 占位产物使 include_bytes! 可解析（内容无效，仅类型检查用），返回 OUT_DIR 下的 ebpf_target 目录
fn write_ebpf_stub() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    for profile in ["debug", "release"] {
        let dir = out_dir
            .join("ebpf_target")
            .join("bpfel-unknown-none")
            .join(profile);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("yumi-ebpf"), [0u8; 64])?;
    }
    Ok(out_dir.join("ebpf_target"))
}

/// 构建 yumi-ebpf BPF 程序
fn build_ebpf() -> Result<PathBuf, Box<dyn std::error::Error>> {
    // 必须声明 rerun-if-env-changed：cargo 只按已打印的 rerun-if-changed 路径判定重跑
    // 取消该变量后占位产物会残留（运行期 Ebpf::load 失败，fps 探针没有帧源）
    println!("cargo:rerun-if-env-changed=YUMI_SKIP_EBPF");
    // YUMI_SKIP_EBPF：跳过 eBPF 编译，仅写占位产物供 include_bytes! 解析（CI/发布不设置该变量）
    if std::env::var_os("YUMI_SKIP_EBPF").is_some() {
        println!("cargo:warning=YUMI_SKIP_EBPF=1: 跳过 eBPF 编译，写占位产物");
        return write_ebpf_stub();
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ebpf_dir = manifest_dir.join("yumi-ebpf");
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let target_dir = out_dir.join("ebpf_target");
    let tools_dir = out_dir.join("ebpf_tools");

    println!(
        "cargo:rerun-if-changed={}",
        ebpf_dir.join("Cargo.toml").display()
    );
    println!("cargo:rerun-if-changed={}", ebpf_dir.join("src").display());

    // 1. 安装 bpf-linker（严格校验）；Windows 本机无 bpf-linker 时回退占位产物，保证本地 rust-analyzer / cargo check 不阻塞
    let linker_bin = match ensure_bpf_linker(&tools_dir) {
        Ok(l) => l,
        Err(e) if cfg!(windows) => {
            println!("cargo:warning=⚠ 跳过 eBPF 编译，写占位产物（仅本地静态检查）: {e}");
            return write_ebpf_stub();
        }
        Err(e) => return Err(e),
    };

    // 2. 编译 BPF 程序（在 yumi-ebpf 目录中，避免 workspace 干扰）
    // 仅 release 分支 push("--release")，debug 构建下无需可变
    #[allow(unused_mut)]
    let mut ebpf_args = vec![
        "--target",
        "bpfel-unknown-none",
        "-Z",
        "build-std=core",
        "--target-dir",
        target_dir.to_str().unwrap(),
    ];

    #[cfg(not(debug_assertions))]
    ebpf_args.push("--release");

    // LTO：eBPF 是独立构建模块，档位由 xtask 下发；debug 构建走 dev profile，LTO 不生效。
    let (mut lto, lto_fallback) = lto_policy();
    if cfg!(debug_assertions) {
        lto = LtoLevel::Off;
    }
    let linker_path = add_path(linker_bin.parent().unwrap())?;

    // 失败时按模块回退（CI 的 auto 模式允许；本地固定档不允许），全部失败才 panic
    loop {
        let status = Command::new("cargo")
            .arg("build")
            .args(&ebpf_args)
            .current_dir(&ebpf_dir)
            .env_remove("RUSTUP_TOOLCHAIN")
            .env("PATH", &linker_path)
            // 新版 bpf-linker 内嵌 LLVM 只支持 -O0~O3：workspace release 的 opt-level="z" 会导致链接失败，eBPF 目标局部覆盖为 -O2
            .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "2")
            // full 必须写成 fat（rustc 拒绝 lto=full）
            .env("CARGO_PROFILE_RELEASE_LTO", lto.cargo_value())
            .status()?;

        if status.success() {
            println!(
                "cargo:warning=✅ yumi-ebpf 编译成功（LTO={}）",
                lto.as_str()
            );
            break;
        }

        match (lto_fallback, lto.next()) {
            (true, Some(next)) => {
                println!(
                    "cargo:warning=⚠ yumi-ebpf 在 LTO={} 下编译失败，按模块回退 {} 重试",
                    lto.as_str(),
                    next.as_str()
                );
                lto = next;
            }
            _ => panic!("yumi-ebpf 编译失败（LTO={}）", lto.as_str()),
        }
    }

    // 3. 产物路径（binary crate 直接输出到 <target>/<profile>/<name>，无 deps/hash）
    #[cfg(debug_assertions)]
    let profile = "debug";
    #[cfg(not(debug_assertions))]
    let profile = "release";

    // binary crate 保留原始包名中的连字符
    let built_obj = target_dir
        .join("bpfel-unknown-none")
        .join(profile)
        .join("yumi-ebpf");

    Ok(built_obj)
}

fn add_path(add: &std::path::Path) -> Result<String, std::env::VarError> {
    let path = env::var("PATH")?;
    // 用平台分隔符（Windows `;` / Unix `:`）把 linker 目录拼到最前，手写 ':' 会在 Windows 上把 PATH 拼坏
    let joined = env::join_paths(std::iter::once(add.to_path_buf()).chain(env::split_paths(&path)))
        .expect("PATH 拼接失败：路径中含非法字符");
    Ok(joined.to_string_lossy().into_owned())
}

fn main() {
    // 给最终二进制加 GNU build-id：PGO 采样产物（simpleperf perf.data）靠 DSO 的 build-id 认二进制，
    // 没有它离线换算只能拿同源重建版按地址近似（真机实测 .text 漂移 1,024 B）。只多一个约 48 B 的 note 段，不影响运行
    println!("cargo:rustc-link-arg-bins=-Wl,--build-id=sha1");

    // module/config 整体 include_dir! 嵌入：目录内新增/删除 yaml 需触发本包重编译
    println!("cargo:rerun-if-changed=module/config");
    assert_required_configs();
    match build_ebpf() {
        Ok(bpf_obj) => {
            println!("cargo:warning=✅ yumi-ebpf 编译成功: {}", bpf_obj.display());
        }
        Err(e) => {
            panic!("yumi-ebpf 编译失败: {e}");
        }
    }

    write_webui_assets();
}

// [webui-embed]

/// 生成 OUT_DIR/webui_assets.rs：webui/dist 全量资产清单，daemon 启动时把内嵌副本还原到模块 webroot/（防篡改，见 src/webui_asset.rs）
/// dist 缺失时 EMBEDDED=false 自动降级，xtask 先 webui 后 core
fn write_webui_assets() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest.join("webui").join("dist");
    // 目录本身（新增/删除文件会改目录 mtime）+ 每个文件的 mtime 都登记，避免漏重编
    println!("cargo:rerun-if-changed={}", dist.display());

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    collect_webui_dist(&dist, &dist, &mut files);
    files.sort();
    for (_, abs) in &files {
        println!("cargo:rerun-if-changed={}", abs.display());
    }

    let mut code = String::from("// 由 build.rs 生成：webui/dist 资产清单（相对路径 -> 内容）\n");
    code.push_str(&format!(
        "pub const EMBEDDED: bool = {};\n",
        !files.is_empty()
    ));
    code.push_str("pub const FILES: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        code.push_str(&format!(
            "    ({:?}, include_bytes!({:?})),\n",
            rel,
            abs.to_string_lossy()
        ));
    }
    code.push_str("];\n");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("webui_assets.rs");
    fs::write(&out, code).expect("写入 webui_assets.rs 失败");
}

/// 递归收集目录下全部文件，rel 用 `/` 分隔，与 webroot 下的相对路径一致
/// backend.chr 必须排除：它是用户自定义背景文件，被 include_bytes! 内嵌后 restore_webroot 会反复覆盖用户图
fn collect_webui_dist(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_webui_dist(root, &path, out);
        } else if let Ok(rel) = path.strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            // 只排除根目录下的 backend.chr（与 index.html 同级），不误伤 assets/ 下的同名文件
            if rel_str == "backend.chr" {
                continue;
            }
            out.push((rel_str, path));
        }
    }
}

/// 必需配置文件缺失直接 panic（include_dir 嵌入内容是运行时唯一来源），并校验处理器子目录 meta.yaml/feature.yaml/soc.yaml 三件套齐全
fn assert_required_configs() {
    let cfg_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("module/config");
    let required = [
        "meta.yaml",
        "feature.yaml",
        // 顶层无 soc.yaml（每 SoC 一份），故不列入必需项
        // "soc.yaml",
        "normal/tuned_profiles.yaml",
        "normal/scenemode.yaml",
        "normal/fas.yaml",
        "normal/ai.yaml",
        "normal/ai_model.yaml",
        "rhine-init.yaml",
        "i18n/zh.ftl",
        "i18n/en.ftl",
    ];
    let missing: Vec<&str> = required
        .iter()
        .filter(|f| !cfg_dir.join(f).is_file())
        .copied()
        .collect();
    let mut unpaired: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&cfg_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                let has_meta = p.join("meta.yaml").is_file();
                let has_feature = p.join("feature.yaml").is_file();
                let has_soc = p.join("soc.yaml").is_file();
                // soc.yaml 每 SoC 一份（顶层那份已取消），handler 目录必须三件套齐全
                if has_meta != has_feature || (has_meta && !has_soc) {
                    unpaired.push(format!(
                        "{}（meta.yaml={} feature.yaml={} soc.yaml={}）",
                        p.file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        has_meta,
                        has_feature,
                        has_soc
                    ));
                }
            }
        }
    }
    if !missing.is_empty() || !unpaired.is_empty() {
        panic!(
            "必需配置文件缺失或 handler 目录 meta/feature/soc 不齐，拒绝编译（嵌入内容是运行时唯一来源）:\n  missing: {:?}\n  unpaired: {:?}",
            missing, unpaired
        );
    }
}
