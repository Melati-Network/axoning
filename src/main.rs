//! `axoning` CLI v2.0.0 — Convert entire repositories/apps to AXON v2.0 with parity verification.

use axoning::agent_prompt::build_agent_prompt;
use axoning::bench::{format_bench_human, format_bench_json, run_bench};
use axoning::converter::convert_repo;
use axoning::doctor::{format_doctor_human, format_doctor_json, run_doctor};
use axoning::planner::{build_plan, format_plan_human, format_plan_json};
use axoning::scanner::{format_audit_human, format_audit_json, resolve_source, scan_repo};
use axoning::verifier::{
    format_verify_human, format_verify_json, load_or_detect_spec, validate_spec_trust,
    verify_parity,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const VERSION: &str = "2.0.0";

fn print_help() {
    println!(
        "axoning {VERSION} — Repo-to-AXON v2.0 Migration & Parity Verification Engine

USAGE:
    axoning <COMMAND> [OPTIONS]

COMMANDS:
    audit <path-or-git-url> [--format=human|json]
        Scan a repository, detect capabilities, external deps, and FFI bridges.

    plan <path-or-git-url> [--format=human|json]
        Compute a bottom-up topological migration plan with capability propagation.

    convert <path-or-git-url> -o <out-dir> [--no-ffi] [--format=human|json]
        Convert a multi-file repo to AXON v2.0 (+ auto C FFI bridge + axon.toml + axonc check --fix).

    verify <orig-dir> <axon-dir> [--spec <verify.json>] [--release-max] [--trust-verify-spec] [--format=human|json]
        Run behavioral parity tests comparing original app vs AXON output.

    bench <orig-dir> <axon-dir> [--spec <verify.json>] [--iters N] [--trust-verify-spec] [--format=human|json]
        Run parity-gated head-to-head benchmark (original vs AXON JIT vs --release-max).

    migrate <path-or-git-url> -o <out-dir> [--spec <verify.json>] [--release-max] [--trust-verify-spec] [--format=human|json]
        One-shot pipeline: audit -> plan -> convert -> verify.

    doctor [--format=human|json]
        Check available AXON and source-language verifier toolchains.

    prompt <path-or-git-url>
        Emit an AI-agent migration brief for AGY, Claude Code, and Codex.

    version
        Print version information."
    );
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn get_opt<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    let eq = format!("{key}=");
    for i in 0..args.len() {
        if args[i] == key {
            return args.get(i + 1).map(|s| s.as_str());
        }
        if let Some(v) = args[i].strip_prefix(&eq) {
            return Some(v);
        }
    }
    None
}

fn positional(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if a == "-o" || a == "--spec" || a == "--format" || a == "--iters" {
            skip_next = true;
            continue;
        }
        if a.starts_with('-') {
            continue;
        }
        out.push(a.as_str());
    }
    out
}

fn is_json(args: &[String]) -> bool {
    get_opt(args, "--format") == Some("json")
}

fn cleanup_temp(path: &Path, is_temp: bool) {
    if is_temp {
        let _ = fs::remove_dir_all(path);
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || has_flag(&args, "-h") || has_flag(&args, "--help") {
        print_help();
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];
    let pos = positional(rest);
    let json_mode = is_json(rest);

    match cmd {
        "version" | "--version" | "-V" => {
            println!("axoning {VERSION} (zero external crates)");
            ExitCode::SUCCESS
        }
        "audit" => {
            let Some(&src) = pos.first() else {
                eprintln!("error: `audit` requires a path or git URL");
                return ExitCode::FAILURE;
            };
            let (root, is_tmp) = match resolve_source(src) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let res = scan_repo(&root, src);
            cleanup_temp(&root, is_tmp);
            match res {
                Ok(audit) => {
                    if json_mode {
                        print!("{}", format_audit_json(&audit));
                    } else {
                        print!("{}", format_audit_human(&audit));
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("audit error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "plan" => {
            let Some(&src) = pos.first() else {
                eprintln!("error: `plan` requires a path or git URL");
                return ExitCode::FAILURE;
            };
            let (root, is_tmp) = match resolve_source(src) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let res = scan_repo(&root, src).map(|a| build_plan(&a));
            cleanup_temp(&root, is_tmp);
            match res {
                Ok(plan) => {
                    if json_mode {
                        print!("{}", format_plan_json(&plan));
                    } else {
                        print!("{}", format_plan_human(&plan));
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("plan error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "prompt" => {
            let Some(&src) = pos.first() else {
                eprintln!("error: `prompt` requires a path or git URL");
                return ExitCode::FAILURE;
            };
            let (root, is_tmp) = match resolve_source(src) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let res = scan_repo(&root, src).map(|a| {
                let p = build_plan(&a);
                build_agent_prompt(&a, &p)
            });
            cleanup_temp(&root, is_tmp);
            match res {
                Ok(brief) => {
                    print!("{brief}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("prompt error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "convert" => {
            let Some(&src) = pos.first() else {
                eprintln!("error: `convert` requires a path or git URL");
                return ExitCode::FAILURE;
            };
            let Some(out_dir_str) = get_opt(rest, "-o") else {
                eprintln!("error: `convert` requires `-o <out-dir>`");
                return ExitCode::FAILURE;
            };
            let allow_ffi = !has_flag(rest, "--no-ffi");
            let (root, is_tmp) = match resolve_source(src) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let res = (|| {
                let audit = scan_repo(&root, src)?;
                let plan = build_plan(&audit);
                convert_repo(&audit, &plan, Path::new(out_dir_str), allow_ffi)
            })();
            cleanup_temp(&root, is_tmp);
            match res {
                Ok(cr) => {
                    if json_mode {
                        println!(
                            "{{\"status\":\"{}\",\"out_dir\":{},\"check_ok\":{},\"repair_rounds\":{},\"files\":{}}}",
                            if cr.check_ok { "ok" } else { "needs_repair" },
                            axoning::axonc::json_str(&cr.out_dir.display().to_string()),
                            if cr.check_ok { "true" } else { "false" },
                            cr.repair_rounds,
                            cr.generated_files.len()
                        );
                    } else {
                        println!(
                            "converted {} -> {} ({} .ax files, bridge={}, axonc_check={}, repairs={})",
                            src,
                            cr.out_dir.display(),
                            cr.generated_files.len(),
                            if cr.bridge_so.is_some() { "built" } else { "none" },
                            if cr.check_ok { "PASS" } else { "FAIL" },
                            cr.repair_rounds
                        );
                        if !cr.check_ok {
                            eprintln!("{}", cr.check_json);
                        }
                    }
                    if cr.check_ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
                }
                Err(e) => {
                    eprintln!("convert error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "verify" => {
            if pos.len() < 2 {
                eprintln!("error: `verify` requires `<orig-dir> <axon-dir>`");
                return ExitCode::FAILURE;
            }
            let orig_dir = PathBuf::from(pos[0]);
            let axon_dir = PathBuf::from(pos[1]);
            let spec_override = get_opt(rest, "--spec").map(Path::new);
            let release_max = has_flag(rest, "--release-max");
            let trust_spec = has_flag(rest, "--trust-verify-spec");
            let res = (|| {
                let spec = load_or_detect_spec(&orig_dir, spec_override)?;
                validate_spec_trust(&spec, trust_spec)?;
                verify_parity(&orig_dir, &axon_dir, &spec, release_max)
            })();
            match res {
                Ok(rep) => {
                    if json_mode {
                        print!("{}", format_verify_json(&rep));
                    } else {
                        print!("{}", format_verify_human(&rep));
                    }
                    if rep.failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
                }
                Err(e) => {
                    eprintln!("verify error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "bench" => {
            if pos.len() < 2 {
                eprintln!("error: `bench` requires `<orig-dir> <axon-dir>`");
                return ExitCode::FAILURE;
            }
            let orig_dir = PathBuf::from(pos[0]);
            let axon_dir = PathBuf::from(pos[1]);
            let spec_override = get_opt(rest, "--spec").map(Path::new);
            let trust_spec = has_flag(rest, "--trust-verify-spec");
            let iters: usize = get_opt(rest, "--iters")
                .and_then(|s| s.parse().ok())
                .unwrap_or(5)
                .max(1);
            let res = (|| {
                let spec = load_or_detect_spec(&orig_dir, spec_override)?;
                validate_spec_trust(&spec, trust_spec)?;
                run_bench(&orig_dir, &axon_dir, &spec, iters)
            })();
            match res {
                Ok(rep) => {
                    if json_mode {
                        print!("{}", format_bench_json(&rep));
                    } else {
                        print!("{}", format_bench_human(&rep));
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("bench error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "migrate" => {
            let Some(&src) = pos.first() else {
                eprintln!("error: `migrate` requires a path or git URL");
                return ExitCode::FAILURE;
            };
            let Some(out_dir_str) = get_opt(rest, "-o") else {
                eprintln!("error: `migrate` requires `-o <out-dir>`");
                return ExitCode::FAILURE;
            };
            let out_dir = PathBuf::from(out_dir_str);
            let allow_ffi = !has_flag(rest, "--no-ffi");
            let release_max = has_flag(rest, "--release-max");
            let trust_spec = has_flag(rest, "--trust-verify-spec");
            let spec_override = get_opt(rest, "--spec").map(Path::new);

            let (root, is_tmp) = match resolve_source(src) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let res = (|| {
                let audit = scan_repo(&root, src)?;
                let plan = build_plan(&audit);
                let cr = convert_repo(&audit, &plan, &out_dir, allow_ffi)?;
                if !cr.check_ok {
                    return Ok((audit, plan, cr, None));
                }
                let spec = load_or_detect_spec(&root, spec_override)?;
                validate_spec_trust(&spec, trust_spec)?;
                let vr = verify_parity(&root, &out_dir, &spec, release_max)?;
                Ok::<_, String>((audit, plan, cr, Some(vr)))
            })();
            cleanup_temp(&root, is_tmp);

            match res {
                Ok((audit, plan, cr, vr_opt)) => {
                    if let Some(vr) = vr_opt {
                        if json_mode {
                            print!("{}", format_verify_json(&vr));
                        } else {
                            println!(
                                "migrated {} ({}, readiness={}/100, {} waves, bridge={})",
                                src,
                                audit.primary_lang.map(|l| l.name()).unwrap_or("Unknown"),
                                audit.readiness_score,
                                plan.steps.len(),
                                if cr.bridge_so.is_some() { "built" } else { "none" }
                            );
                            print!("{}", format_verify_human(&vr));
                        }
                        if vr.failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
                    } else {
                        if json_mode {
                            println!("{}", cr.check_json);
                        } else {
                            eprintln!("conversion finished with diagnostics (see AXONING_REPORT.md):\n{}", cr.check_json);
                        }
                        ExitCode::FAILURE
                    }
                }
                Err(e) => {
                    eprintln!("migrate error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "doctor" => {
            let rep = run_doctor();
            if json_mode {
                print!("{}", format_doctor_json(&rep));
            } else {
                print!("{}", format_doctor_human(&rep));
            }
            if rep.all_core_ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        other => {
            eprintln!("error: unknown command `{other}`. Run `axoning --help`.");
            ExitCode::FAILURE
        }
    }
}
