//! Behavioral / Golden Parity Verifier (`axoning verify`).
//!
//! Runs identical scenarios against the original application AND the converted
//! AXON v1.0 project (W^X JIT or `--release-max` native binary), comparing
//! `exit_code`, `stdout`, `stderr`, and listed output files byte-for-byte.

use crate::axonc::{
    axonc_build_release_max, axonc_run, json_extract_array, json_extract_object, json_get_str,
    json_parse_string_array, json_parse_string_map, json_str, run_cmd_with_stdin_timeout,
    split_json_array_objects, CmdOutput,
};
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
const DEFAULT_CASE_TIMEOUT: Duration = Duration::from_secs(30);

const SAFE_SPEC_RUNNERS: &[&str] = &[
    "python3",
    "python",
    "node",
    "tsx",
    "npx",
    "java",
    "go",
    "gcc",
    "cc",
    "rustc",
    "__axoning_gcc__",
    "__axoning_go__",
    "__axoning_rustc__",
    "__axoning_javac__",
];

/// Require `--trust-verify-spec` when `axoning.verify.json` specifies an executable
/// outside the known safe language-runner allowlist.
pub fn validate_spec_trust(spec: &VerifySpec, trusted: bool) -> Result<(), String> {
    if trusted {
        return Ok(());
    }
    let Some(first) = spec.orig_cmd.first() else {
        return Err("verify spec is missing non-empty `orig_cmd`".to_string());
    };
    if !SAFE_SPEC_RUNNERS.contains(&first.as_str()) {
        return Err(format!(
            "untrusted `orig_cmd` executable `{first}` in verify spec; re-run with `--trust-verify-spec` to allow arbitrary commands"
        ));
    }
    Ok(())
}

fn is_safe_relative_check_file(cf: &str) -> bool {
    let p = Path::new(cf);
    if cf.is_empty() || p.is_absolute() {
        return false;
    }
    p.components()
        .all(|c| !matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
}

#[derive(Clone, Debug)]
pub struct VerifyCase {
    pub name: String,
    pub args: Vec<String>,
    pub stdin: Option<String>,
    pub env: Vec<(String, String)>,
    pub check_files: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct VerifySpec {
    pub orig_cmd: Vec<String>,
    pub cases: Vec<VerifyCase>,
}

#[derive(Clone, Debug)]
pub struct CaseResult {
    pub name: String,
    pub passed: bool,
    pub reason: Option<String>,
    pub orig: CmdOutput,
    pub axon: CmdOutput,
}

#[derive(Clone, Debug)]
pub struct VerifyReport {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub parity_percent: f64,
    pub mode: &'static str,
    pub results: Vec<CaseResult>,
}

pub fn load_or_detect_spec(orig_dir: &Path, spec_override: Option<&Path>) -> Result<VerifySpec, String> {
    let spec_path = match spec_override {
        Some(p) => p.to_path_buf(),
        None => orig_dir.join("axoning.verify.json"),
    };
    if spec_path.is_file() {
        let raw = fs::read_to_string(&spec_path)
            .map_err(|e| format!("failed to read spec `{}`: {e}", spec_path.display()))?;
        return parse_verify_spec(&raw);
    }

    // Auto-detect common entrypoints with a default empty-args smoke test.
    let orig_cmd = if orig_dir.join("main.py").is_file() {
        vec!["python3".to_string(), "main.py".to_string()]
    } else if orig_dir.join("index.js").is_file() {
        vec!["node".to_string(), "index.js".to_string()]
    } else if orig_dir.join("main.js").is_file() {
        vec!["node".to_string(), "main.js".to_string()]
    } else if orig_dir.join("index.ts").is_file() {
        vec!["node".to_string(), "--experimental-strip-types".to_string(), "index.ts".to_string()]
    } else if orig_dir.join("main.ts").is_file() {
        vec!["node".to_string(), "--experimental-strip-types".to_string(), "main.ts".to_string()]
    } else if orig_dir.join("main.c").is_file() {
        let c_files: Vec<String> = fs::read_dir(orig_dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                (p.extension().and_then(|x| x.to_str()) == Some("c"))
                    .then(|| p.file_name().unwrap().to_string_lossy().to_string())
            })
            .collect();
        let mut cmd = vec!["__axoning_gcc__".to_string()];
        cmd.extend(c_files);
        cmd
    } else if orig_dir.join("main.go").is_file() {
        vec!["__axoning_go__".to_string()]
    } else if orig_dir.join("main.rs").is_file() {
        vec!["__axoning_rustc__".to_string(), "main.rs".to_string()]
    } else if orig_dir.join("Main.java").is_file() {
        vec!["__axoning_javac__".to_string(), "Main".to_string()]
    } else {
        return Err(format!(
            "no `axoning.verify.json` found in `{}` and could not auto-detect entrypoint",
            orig_dir.display()
        ));
    };

    Ok(VerifySpec {
        orig_cmd,
        cases: vec![VerifyCase {
            name: "default".to_string(),
            args: Vec::new(),
            stdin: None,
            env: Vec::new(),
            check_files: Vec::new(),
        }],
    })
}

fn parse_verify_spec(json: &str) -> Result<VerifySpec, String> {
    let orig_cmd = json_extract_array(json, "orig_cmd")
        .map(json_parse_string_array)
        .unwrap_or_default();
    if orig_cmd.is_empty() {
        return Err("verify spec is missing non-empty `orig_cmd`".to_string());
    }
    let cases_arr = json_extract_array(json, "cases").unwrap_or("[]");
    let mut cases = Vec::new();
    for obj in split_json_array_objects(cases_arr) {
        let name = json_get_str(&obj, "name").unwrap_or_else(|| format!("case_{}", cases.len() + 1));
        let args = json_extract_array(&obj, "args")
            .map(json_parse_string_array)
            .unwrap_or_default();
        let stdin = json_get_str(&obj, "stdin");
        let env = json_extract_object(&obj, "env")
            .map(json_parse_string_map)
            .unwrap_or_default();
        let check_files = json_extract_array(&obj, "check_files")
            .map(json_parse_string_array)
            .unwrap_or_default();
        cases.push(VerifyCase {
            name,
            args,
            stdin,
            env,
            check_files,
        });
    }
    if cases.is_empty() {
        cases.push(VerifyCase {
            name: "default".to_string(),
            args: Vec::new(),
            stdin: None,
            env: Vec::new(),
            check_files: Vec::new(),
        });
    }
    Ok(VerifySpec { orig_cmd, cases })
}

pub(crate) struct PreparedOrig {
    pub cmd: Vec<String>,
    pub tmp_bin: Option<PathBuf>,
    pub tmp_dir: Option<PathBuf>,
}

impl Drop for PreparedOrig {
    fn drop(&mut self) {
        if let Some(ref p) = self.tmp_bin {
            let _ = fs::remove_file(p);
        }
        if let Some(ref d) = self.tmp_dir {
            let _ = fs::remove_dir_all(d);
        }
    }
}

pub(crate) fn prepare_orig_cmd(orig_dir: &Path, spec: &VerifySpec) -> Result<PreparedOrig, String> {
    let first = spec.orig_cmd.first().map(|s| s.as_str()).unwrap_or("");
    if first == "gcc" || first == "__axoning_gcc__" {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let bin_path = std::env::temp_dir().join(format!(
            "axoning_orig_{}_{}",
            std::process::id(),
            seq
        ));
        let mut c = Command::new("gcc");
        c.current_dir(orig_dir).arg("-O2").arg("-o").arg(&bin_path);
        for arg in &spec.orig_cmd[1..] {
            c.arg(arg);
        }
        let st = c.status().map_err(|e| format!("failed to compile original C app: {e}"))?;
        if !st.success() {
            return Err("failed to compile original C project for parity verification".to_string());
        }
        Ok(PreparedOrig {
            cmd: vec![bin_path.to_string_lossy().to_string()],
            tmp_bin: Some(bin_path),
            tmp_dir: None,
        })
    } else if first == "__axoning_go__" {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let bin_path = std::env::temp_dir().join(format!(
            "axoning_orig_go_{}_{}",
            std::process::id(),
            seq
        ));
        let mut c = Command::new("go");
        c.current_dir(orig_dir).args(["build", "-o"]).arg(&bin_path);
        if orig_dir.join("go.mod").is_file() {
            c.arg(".");
        } else if spec.orig_cmd.len() > 1 {
            for arg in &spec.orig_cmd[1..] {
                c.arg(arg);
            }
        } else {
            let go_files: Vec<String> = fs::read_dir(orig_dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    (p.extension().and_then(|x| x.to_str()) == Some("go"))
                        .then(|| p.file_name().unwrap().to_string_lossy().to_string())
                })
                .collect();
            for gf in go_files {
                c.arg(gf);
            }
        }
        let st = c.status().map_err(|e| format!("failed to compile original Go app: {e}"))?;
        if !st.success() {
            return Err("failed to compile original Go project for parity verification".to_string());
        }
        Ok(PreparedOrig {
            cmd: vec![bin_path.to_string_lossy().to_string()],
            tmp_bin: Some(bin_path),
            tmp_dir: None,
        })
    } else if first == "__axoning_rustc__" {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let bin_path = std::env::temp_dir().join(format!(
            "axoning_orig_rs_{}_{}",
            std::process::id(),
            seq
        ));
        let entry = spec.orig_cmd.get(1).map(|s| s.as_str()).unwrap_or("main.rs");
        let st = Command::new("rustc")
            .current_dir(orig_dir)
            .args(["-O", entry, "-o"])
            .arg(&bin_path)
            .status()
            .map_err(|e| format!("failed to compile original Rust app: {e}"))?;
        if !st.success() {
            return Err("failed to compile original Rust project for parity verification".to_string());
        }
        Ok(PreparedOrig {
            cmd: vec![bin_path.to_string_lossy().to_string()],
            tmp_bin: Some(bin_path),
            tmp_dir: None,
        })
    } else if first == "__axoning_javac__" {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let cls_dir = std::env::temp_dir().join(format!(
            "axoning_orig_java_{}_{}",
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&cls_dir)
            .map_err(|e| format!("failed to create java classes dir: {e}"))?;
        let mut java_files: Vec<String> = fs::read_dir(orig_dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                (p.extension().and_then(|x| x.to_str()) == Some("java"))
                    .then(|| p.file_name().unwrap().to_string_lossy().to_string())
            })
            .collect();
        java_files.sort();
        if java_files.is_empty() {
            let _ = fs::remove_dir_all(&cls_dir);
            return Err("no `.java` source files found for `__axoning_javac__`".to_string());
        }
        let st = Command::new("javac")
            .current_dir(orig_dir)
            .arg("-d")
            .arg(&cls_dir)
            .args(&java_files)
            .status()
            .map_err(|e| format!("failed to invoke javac: {e}"))?;
        if !st.success() {
            let _ = fs::remove_dir_all(&cls_dir);
            return Err("failed to compile original Java project for parity verification".to_string());
        }
        let main_cls = spec.orig_cmd.get(1).cloned().unwrap_or_else(|| "Main".to_string());
        Ok(PreparedOrig {
            cmd: vec![
                "java".to_string(),
                "-cp".to_string(),
                cls_dir.to_string_lossy().to_string(),
                main_cls,
            ],
            tmp_bin: None,
            tmp_dir: Some(cls_dir),
        })
    } else {
        Ok(PreparedOrig {
            cmd: spec.orig_cmd.clone(),
            tmp_bin: None,
            tmp_dir: None,
        })
    }
}

pub fn verify_parity(
    orig_dir: &Path,
    axon_dir: &Path,
    spec: &VerifySpec,
    release_max: bool,
) -> Result<VerifyReport, String> {
    let main_ax = axon_dir.join("main.ax");
    if !main_ax.is_file() {
        return Err(format!("missing converted entrypoint `{}`", main_ax.display()));
    }

    let mut link_libs: Vec<PathBuf> = Vec::new();
    let bridge_so = axon_dir.join("shims/libaxoning_bridge.so");
    if bridge_so.is_file() {
        link_libs.push(bridge_so.canonicalize().unwrap_or(bridge_so));
    }

    let prepared_orig = prepare_orig_cmd(orig_dir, spec)?;
    let resolved_orig_cmd = &prepared_orig.cmd;

    struct TempFileGuard(Option<PathBuf>);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            if let Some(ref p) = self.0 {
                let _ = fs::remove_file(p);
            }
        }
    }

    // Optionally pre-build AXON binary in `--release-max` mode.
    let tmp_axon_guard = TempFileGuard(if release_max {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "axoning_axon_rm_{}_{}",
            std::process::id(),
            seq
        ));
        axonc_build_release_max(&main_ax, &p, &link_libs)?;
        Some(p)
    } else {
        None
    });
    let tmp_axon_bin = &tmp_axon_guard.0;

    let mut results = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;

    for case in &spec.cases {
        let mut ocmd = Command::new(&resolved_orig_cmd[0]);
        ocmd.current_dir(orig_dir);
        for a in &resolved_orig_cmd[1..] {
            ocmd.arg(a);
        }
        for a in &case.args {
            ocmd.arg(a);
        }
        for (k, v) in &case.env {
            ocmd.env(k, v);
        }
        let orig_out = run_cmd_with_stdin_timeout(ocmd, case.stdin.as_deref(), Some(DEFAULT_CASE_TIMEOUT))?;

        let axon_out = if let Some(ref abin) = tmp_axon_bin {
            let mut acmd = Command::new(abin);
            acmd.current_dir(axon_dir);
            if let Some(so) = link_libs.first() {
                if let Some(dir) = so.parent() {
                    let prev = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
                    let next = if prev.is_empty() {
                        dir.to_string_lossy().to_string()
                    } else {
                        format!("{}:{prev}", dir.display())
                    };
                    acmd.env("LD_LIBRARY_PATH", next);
                }
            }
            for a in &case.args {
                acmd.arg(a);
            }
            for (k, v) in &case.env {
                acmd.env(k, v);
            }
            run_cmd_with_stdin_timeout(acmd, case.stdin.as_deref(), Some(DEFAULT_CASE_TIMEOUT))?
        } else {
            axonc_run(
                &main_ax,
                axon_dir,
                &link_libs,
                &case.args,
                case.stdin.as_deref(),
                &case.env,
            )?
        };

        let mut ok = true;
        let mut reason = None;
        if orig_out.exit_code != axon_out.exit_code {
            ok = false;
            reason = Some(format!(
                "exit_code mismatch: orig={} axon={}",
                orig_out.exit_code, axon_out.exit_code
            ));
        } else if orig_out.stdout != axon_out.stdout {
            ok = false;
            reason = Some(format!(
                "stdout mismatch:\n  orig: {:?}\n  axon: {:?}",
                orig_out.stdout, axon_out.stdout
            ));
        } else if orig_out.stderr != axon_out.stderr {
            ok = false;
            reason = Some(format!(
                "stderr mismatch:\n  orig: {:?}\n  axon: {:?}",
                orig_out.stderr, axon_out.stderr
            ));
        } else {
            for cf in &case.check_files {
                if !is_safe_relative_check_file(cf) {
                    ok = false;
                    reason = Some(format!("unsafe output file path `{cf}` rejected"));
                    break;
                }
                let op = orig_dir.join(cf);
                let ap = axon_dir.join(cf);
                let ob = fs::read(&op).ok();
                let ab = fs::read(&ap).ok();
                match (ob, ab) {
                    (None, None) => {
                        ok = false;
                        reason = Some(format!("expected output file `{cf}` was not produced"));
                        break;
                    }
                    (a, b) if a != b => {
                        ok = false;
                        reason = Some(format!("output file `{cf}` differs"));
                        break;
                    }
                    _ => {}
                }
            }
        }

        if ok {
            passed += 1;
        } else {
            failed += 1;
        }
        results.push(CaseResult {
            name: case.name.clone(),
            passed: ok,
            reason,
            orig: orig_out,
            axon: axon_out,
        });
    }

    drop(prepared_orig);
    drop(tmp_axon_guard);

    let total = passed + failed;
    let parity_percent = if total == 0 {
        100.0
    } else {
        (passed as f64 / total as f64) * 100.0
    };

    Ok(VerifyReport {
        total,
        passed,
        failed,
        parity_percent,
        mode: if release_max { "release-max" } else { "jit" },
        results,
    })
}

pub fn format_verify_human(report: &VerifyReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "axoning verify (mode={}):", report.mode);
    for r in &report.results {
        let badge = if r.passed { "PASS" } else { "FAIL" };
        let _ = writeln!(out, "  [{badge}] {}", r.name);
        if let Some(ref reason) = r.reason {
            let _ = writeln!(out, "         {reason}");
        }
    }
    let _ = writeln!(
        out,
        "\nparity: {:.1}% ({}/{} passed, {} failed)",
        report.parity_percent, report.passed, report.total, report.failed
    );
    out
}

pub fn format_verify_json(report: &VerifyReport) -> String {
    let items: Vec<String> = report
        .results
        .iter()
        .map(|r| {
            let reason = r
                .reason
                .as_deref()
                .map(json_str)
                .unwrap_or_else(|| "null".to_string());
            format!(
                "    {{\"name\": {}, \"passed\": {}, \"orig_exit\": {}, \"axon_exit\": {}, \"reason\": {reason}}}",
                json_str(&r.name),
                if r.passed { "true" } else { "false" },
                r.orig.exit_code,
                r.axon.exit_code
            )
        })
        .collect();
    format!(
        "{{\n  \"status\": \"{}\",\n  \"mode\": {},\n  \"parity_percent\": {:.1},\n  \"total\": {},\n  \"passed\": {},\n  \"failed\": {},\n  \"cases\": [\n{}\n  ]\n}}\n",
        if report.failed == 0 { "ok" } else { "error" },
        json_str(report.mode),
        report.parity_percent,
        report.total,
        report.passed,
        report.failed,
        items.join(",\n")
    )
}
