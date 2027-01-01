//! Head-to-head parity-gated benchmark runner (`axoning bench`).
//!
//! Verifies 100% behavioral parity in both W^X JIT and `--release-max` modes,
//! then benchmarks original vs AXON JIT vs AXON native C99 (`-O3`).

use crate::axonc::{axonc_build_release_max, axonc_run, run_cmd_with_stdin};
use crate::verifier::{prepare_orig_cmd, verify_parity, VerifySpec};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static BENCH_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct BenchReport {
    pub mode_parity_ok: bool,
    pub iters: usize,
    pub orig_avg_ms: f64,
    pub orig_min_ms: f64,
    pub jit_avg_ms: f64,
    pub jit_min_ms: f64,
    pub native_avg_ms: f64,
    pub native_min_ms: f64,
    pub speedup_native_vs_orig: f64,
    pub speedup_jit_vs_orig: f64,
}

fn stats(samples: &[f64]) -> (f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let sum: f64 = samples.iter().sum();
    let avg = sum / (samples.len() as f64);
    let min = samples
        .iter()
        .copied()
        .fold(f64::INFINITY, |a, b| if b < a { b } else { a });
    (avg, min)
}

pub fn run_bench(
    orig_dir: &Path,
    axon_dir: &Path,
    spec: &VerifySpec,
    iters: usize,
) -> Result<BenchReport, String> {
    let iters = iters.max(1);

    // Gate benchmarks behind 100% behavioral parity in both modes.
    let v_jit = verify_parity(orig_dir, axon_dir, spec, false)?;
    if v_jit.failed > 0 {
        return Err(format!(
            "JIT parity check failed ({}/{} failed); refusing to benchmark",
            v_jit.failed, v_jit.total
        ));
    }
    let v_rm = verify_parity(orig_dir, axon_dir, spec, true)?;
    if v_rm.failed > 0 {
        return Err(format!(
            "release-max parity check failed ({}/{} failed); refusing to benchmark",
            v_rm.failed, v_rm.total
        ));
    }

    let main_ax = axon_dir.join("main.ax");
    let mut link_libs: Vec<PathBuf> = Vec::new();
    let bridge_so = axon_dir.join("shims/libaxoning_bridge.so");
    if bridge_so.is_file() {
        link_libs.push(bridge_so.canonicalize().unwrap_or(bridge_so));
    }

    let prepared_orig = prepare_orig_cmd(orig_dir, spec)?;
    let seq = BENCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let native_bin = std::env::temp_dir().join(format!(
        "axoning_bench_rm_{}_{}",
        std::process::id(),
        seq
    ));
    axonc_build_release_max(&main_ax, &native_bin, &link_libs)?;

    let mut orig_ms = Vec::with_capacity(iters);
    let mut jit_ms = Vec::with_capacity(iters);
    let mut native_ms = Vec::with_capacity(iters);

    let ld_path = link_libs.first().and_then(|so| so.parent()).map(|dir| {
        let prev = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
        if prev.is_empty() {
            dir.to_string_lossy().to_string()
        } else {
            format!("{}:{prev}", dir.display())
        }
    });

    for _ in 0..iters {
        let t0 = Instant::now();
        for case in &spec.cases {
            let mut ocmd = Command::new(&prepared_orig.cmd[0]);
            ocmd.current_dir(orig_dir);
            for a in &prepared_orig.cmd[1..] {
                ocmd.arg(a);
            }
            for a in &case.args {
                ocmd.arg(a);
            }
            for (k, v) in &case.env {
                ocmd.env(k, v);
            }
            let _ = run_cmd_with_stdin(ocmd, case.stdin.as_deref())?;
        }
        orig_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

        let t1 = Instant::now();
        for case in &spec.cases {
            let _ = axonc_run(
                &main_ax,
                axon_dir,
                &link_libs,
                &case.args,
                case.stdin.as_deref(),
                &case.env,
            )?;
        }
        jit_ms.push(t1.elapsed().as_secs_f64() * 1000.0);

        let t2 = Instant::now();
        for case in &spec.cases {
            let mut acmd = Command::new(&native_bin);
            acmd.current_dir(axon_dir);
            if let Some(ref lp) = ld_path {
                acmd.env("LD_LIBRARY_PATH", lp);
            }
            for a in &case.args {
                acmd.arg(a);
            }
            for (k, v) in &case.env {
                acmd.env(k, v);
            }
            let _ = run_cmd_with_stdin(acmd, case.stdin.as_deref())?;
        }
        native_ms.push(t2.elapsed().as_secs_f64() * 1000.0);
    }

    let _ = fs::remove_file(&native_bin);
    let (orig_avg_ms, orig_min_ms) = stats(&orig_ms);
    let (jit_avg_ms, jit_min_ms) = stats(&jit_ms);
    let (native_avg_ms, native_min_ms) = stats(&native_ms);

    let speedup_native_vs_orig = if native_avg_ms > 0.0 { orig_avg_ms / native_avg_ms } else { 0.0 };
    let speedup_jit_vs_orig = if jit_avg_ms > 0.0 { orig_avg_ms / jit_avg_ms } else { 0.0 };

    Ok(BenchReport {
        mode_parity_ok: true,
        iters,
        orig_avg_ms,
        orig_min_ms,
        jit_avg_ms,
        jit_min_ms,
        native_avg_ms,
        native_min_ms,
        speedup_native_vs_orig,
        speedup_jit_vs_orig,
    })
}

pub fn format_bench_human(r: &BenchReport) -> String {
    format!(
        "axoning bench ({} iterations, parity={}):\n  original:         avg={:.2} ms  min={:.2} ms\n  axon jit:         avg={:.2} ms  min={:.2} ms  ({:.2}x vs orig)\n  axon release-max: avg={:.2} ms  min={:.2} ms  ({:.2}x vs orig)\n",
        r.iters,
        if r.mode_parity_ok { "100.0%" } else { "FAIL" },
        r.orig_avg_ms,
        r.orig_min_ms,
        r.jit_avg_ms,
        r.jit_min_ms,
        r.speedup_jit_vs_orig,
        r.native_avg_ms,
        r.native_min_ms,
        r.speedup_native_vs_orig
    )
}

pub fn format_bench_json(r: &BenchReport) -> String {
    format!(
        "{{\n  \"status\": \"ok\",\n  \"parity_ok\": {},\n  \"iters\": {},\n  \"orig_avg_ms\": {:.3},\n  \"orig_min_ms\": {:.3},\n  \"jit_avg_ms\": {:.3},\n  \"jit_min_ms\": {:.3},\n  \"native_avg_ms\": {:.3},\n  \"native_min_ms\": {:.3},\n  \"speedup_native_vs_orig\": {:.3},\n  \"speedup_jit_vs_orig\": {:.3}\n}}\n",
        if r.mode_parity_ok { "true" } else { "false" },
        r.iters,
        r.orig_avg_ms,
        r.orig_min_ms,
        r.jit_avg_ms,
        r.jit_min_ms,
        r.native_avg_ms,
        r.native_min_ms,
        r.speedup_native_vs_orig,
        r.speedup_jit_vs_orig
    )
}
