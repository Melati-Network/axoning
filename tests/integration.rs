use axoning::agent_prompt::build_agent_prompt;
use axoning::converter::convert_repo;
use axoning::planner::build_plan;
use axoning::scanner::scan_repo;
use axoning::verifier::{load_or_detect_spec, verify_parity};
use std::path::PathBuf;
use std::process::Command;

fn sample(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("samples")
        .join(name)
}

#[test]
fn test_audit_and_plan_py_ledger() {
    let dir = sample("py_ledger");
    let audit = scan_repo(&dir, "samples/py_ledger").expect("audit failed");
    assert_eq!(audit.files.len(), 3);
    assert!(audit.capabilities.contains("OutCap"));
    assert!(audit.capabilities.contains("FsReadCap"));
    assert!(audit.capabilities.contains("FfiCap"));
    assert!(audit.bridges_needed.contains("regex"));

    let plan = build_plan(&audit);
    assert!(plan.needs_ffi_bridge);
    // Entrypoint `main.ax` must come after its leaf dependencies.
    let main_step = plan.steps.iter().find(|s| s.is_entrypoint).expect("main step");
    assert!(main_step.wave >= 1, "main should be in wave >= 1, got {}", main_step.wave);

    let prompt = build_agent_prompt(&audit, &plan);
    assert!(prompt.contains("AXONING Migration Brief"));
    assert!(prompt.contains("regex"));
}

#[test]
fn test_migrate_and_verify_py_ledger_with_regex_ffi_bridge() {
    let src = sample("py_ledger");
    let out = std::env::temp_dir().join("axoning_it_py_ledger");
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/py_ledger").expect("scan");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert");
    assert!(cr.bridge_so.is_some(), "expected auto-built C FFI regex bridge");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec");
    let vr = verify_parity(&src, &out, &spec, false).expect("verify jit");
    assert_eq!(vr.failed, 0, "parity failed: {vr:?}");
    assert_eq!(vr.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_migrate_and_verify_js_inventory() {
    let src = sample("js_inventory");
    let out = std::env::temp_dir().join("axoning_it_js_inventory");
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/js_inventory").expect("scan");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec");
    let vr = verify_parity(&src, &out, &spec, false).expect("verify jit");
    assert_eq!(vr.failed, 0, "parity failed: {vr:?}");
    assert_eq!(vr.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_migrate_and_verify_c_metrics_jit_and_release_max() {
    let src = sample("c_metrics");
    let out = std::env::temp_dir().join("axoning_it_c_metrics");
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/c_metrics").expect("scan");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm = verify_parity(&src, &out, &spec, true).expect("verify release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_skill_installer_isolated_home() {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/install-skill.sh");
    let fake_home = std::env::temp_dir().join("axoning_skill_home_it");
    let _ = std::fs::remove_dir_all(&fake_home);
    let st = Command::new("bash")
        .arg(&script)
        .env("HOME", &fake_home)
        .status()
        .expect("run install-skill.sh");
    assert!(st.success());
    for rel in [
        ".gemini/config/skills/axoning/SKILL.md",
        ".claude/skills/axoning/SKILL.md",
        ".codex/skills/axoning/SKILL.md",
        ".agents/skills/axoning/SKILL.md",
    ] {
        assert!(fake_home.join(rel).is_file(), "missing {rel}");
    }
    let _ = std::fs::remove_dir_all(&fake_home);
}
