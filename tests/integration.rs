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

#[test]
fn test_stage1_duplicate_module_stems_no_hang_no_overwrite() {
    let stamp = std::process::id();
    let src = std::env::temp_dir().join(format!("axoning_s1_dupstems_{stamp}"));
    let out = std::env::temp_dir().join(format!("axoning_s1_dupstems_out_{stamp}"));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(src.join("api")).unwrap();
    std::fs::create_dir_all(src.join("db")).unwrap();

    std::fs::write(
        src.join("api/utils.py"),
        "def tag(x: int) -> int:\n    return x + 10\n",
    )
    .unwrap();
    std::fs::write(
        src.join("db/utils.py"),
        "def double_val(x: int) -> int:\n    return x * 2\n",
    )
    .unwrap();
    std::fs::write(
        src.join("main.py"),
        "from api.utils import tag\nfrom db.utils import double_val\n\ndef main() -> None:\n    print(tag(double_val(5)))\n\nif __name__ == \"__main__\":\n    main()\n",
    )
    .unwrap();

    let audit = scan_repo(&src, "dupstems").expect("scan");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, false).expect("convert without hanging");

    assert!(out.join("api/utils.ax").is_file(), "missing api/utils.ax");
    assert!(out.join("db/utils.ax").is_file(), "missing db/utils.ax");
    let manifest = std::fs::read_to_string(out.join("axoning.manifest.json")).unwrap();
    assert!(manifest.contains("api/utils.ax"), "manifest missing relative api/utils.ax: {manifest}");
    assert!(manifest.contains("db/utils.ax"), "manifest missing relative db/utils.ax: {manifest}");
    assert!(cr.generated_files.len() >= 3);

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage1_string_safe_rewrites_and_int_cast() {
    let stamp = std::process::id();
    let src = std::env::temp_dir().join(format!("axoning_s1_strsafe_{stamp}"));
    let out = std::env::temp_dir().join(format!("axoning_s1_strsafe_out_{stamp}"));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&src).unwrap();

    // Python file with literal strings containing patterns that must NOT be rewritten,
    // plus both `int("42")` and `int(3.9)`.
    std::fs::write(
        src.join("main.py"),
        concat!(
            "def main() -> None:\n",
            "    s1 = \"a === b\"\n",
            "    s2 = \"x.length\"\n",
            "    s3 = \".strip()\"\n",
            "    n1 = int(\"42\")\n",
            "    n2 = int(3.9)\n",
            "    print(s1)\n",
            "    print(s2)\n",
            "    print(s3)\n",
            "    print(n1 + n2)\n",
            "\n",
            "if __name__ == \"__main__\":\n",
            "    main()\n",
        ),
    )
    .unwrap();

    let audit = scan_repo(&src, "strsafe").expect("scan");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, false).expect("convert");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let ax_src = std::fs::read_to_string(&cr.main_file).unwrap();
    assert!(ax_src.contains("\"a === b\""), "string literal corrupted: {ax_src}");
    assert!(ax_src.contains("\"x.length\""), "string literal corrupted: {ax_src}");
    assert!(ax_src.contains("\".strip()\""), "string literal corrupted: {ax_src}");

    let spec = load_or_detect_spec(&src, None).expect("spec");
    let vr = verify_parity(&src, &out, &spec, false).expect("verify jit");
    assert_eq!(vr.failed, 0, "parity failed: {vr:?}");
    assert_eq!(vr.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage1_verify_spec_env_and_cached_regex() {
    let stamp = std::process::id();
    let src = std::env::temp_dir().join(format!("axoning_s1_env_{stamp}"));
    let out = std::env::temp_dir().join(format!("axoning_s1_env_out_{stamp}"));
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&src).unwrap();

    // Test env forwarding in axoning.verify.json using a Python script and verify regex bridge caching.
    std::fs::write(
        src.join("main.py"),
        concat!(
            "import os\n",
            "import re\n",
            "\n",
            "def main() -> None:\n",
            "    g = os.environ.get(\"GREETING\", \"MISSING\")\n",
            "    hits = 0\n",
            "    for i in range(5):\n",
            "        if re.search(r\"^[A-Z]+$\", g):\n",
            "            hits += 1\n",
            "    print(g + \":\" + str(hits))\n",
            "\n",
            "if __name__ == \"__main__\":\n",
            "    main()\n",
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("axoning.verify.json"),
        concat!(
            "{\n",
            "  \"orig_cmd\": [\"python3\", \"main.py\"],\n",
            "  \"cases\": [{\"name\": \"env_greeting\", \"args\": [], \"env\": {\"GREETING\": \"AXON\"}}]\n",
            "}\n",
        ),
    )
    .unwrap();

    let spec = load_or_detect_spec(&src, None).expect("spec with env");
    assert!(
        spec.cases[0]
            .env
            .iter()
            .any(|(k, v)| k == "GREETING" && v == "AXON"),
        "expected GREETING=AXON in case.env, got {:?}",
        spec.cases[0].env
    );

    // Verify FFI bridge regex cache compiles and handles repeated regex calls via py_ledger sample.
    let ledger_src = sample("py_ledger");
    let ledger_out = std::env::temp_dir().join(format!("axoning_s1_ledger_{stamp}"));
    let _ = std::fs::remove_dir_all(&ledger_out);
    let l_audit = scan_repo(&ledger_src, "samples/py_ledger").expect("scan ledger");
    let l_plan = build_plan(&l_audit);
    let l_cr = convert_repo(&l_audit, &l_plan, &ledger_out, true).expect("convert ledger");
    assert!(l_cr.check_ok, "ledger check failed: {}", l_cr.check_json);
    let bridge_c = std::fs::read_to_string(ledger_out.join("shims/axoning_bridge.c")).unwrap();
    assert!(bridge_c.contains("g_re_cache"), "expected compiled regex cache in bridge.c");
    let l_spec = load_or_detect_spec(&ledger_src, None).expect("ledger spec");
    let l_vr = verify_parity(&ledger_src, &ledger_out, &l_spec, false).expect("verify ledger");
    assert_eq!(l_vr.failed, 0, "ledger parity failed: {l_vr:?}");

    // Verify env forwarding end-to-end through verify_parity on both JIT and --release-max.
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(
        out.join("main.ax"),
        concat!(
            "pub fn main(sys: SysCaps) -> Int {\n",
            "    let g = match sys.env.get(\"GREETING\") {\n",
            "        Some(v) => v,\n",
            "        None => \"MISSING\",\n",
            "    }\n",
            "    sys.out.println(g + \":5\")\n",
            "    return 0\n",
            "}\n",
        ),
    )
    .unwrap();
    let vr_env_jit = verify_parity(&src, &out, &spec, false).expect("verify env jit");
    assert_eq!(vr_env_jit.failed, 0, "env jit parity failed: {vr_env_jit:?}");
    assert_eq!(vr_env_jit.parity_percent, 100.0);
    let vr_env_rm = verify_parity(&src, &out, &spec, true).expect("verify env release-max");
    assert_eq!(vr_env_rm.failed, 0, "env release-max parity failed: {vr_env_rm:?}");
    assert_eq!(vr_env_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(&ledger_out);
}

#[test]
fn test_stage2_migrate_and_verify_go_stats_jit_and_release_max() {
    let src = sample("go_stats");
    let out = std::env::temp_dir().join(format!("axoning_s2_go_stats_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/go_stats").expect("scan go_stats");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert go_stats");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec go_stats");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify go_stats jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm = verify_parity(&src, &out, &spec, true).expect("verify go_stats release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage2_migrate_and_verify_rs_cipher_jit_and_release_max() {
    let src = sample("rs_cipher");
    let out = std::env::temp_dir().join(format!("axoning_s2_rs_cipher_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/rs_cipher").expect("scan rs_cipher");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert rs_cipher");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec rs_cipher");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify rs_cipher jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm = verify_parity(&src, &out, &spec, true).expect("verify rs_cipher release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage2_ffi_bridge_json_str_and_regex_find() {
    let dir = std::env::temp_dir().join(format!("axoning_s2_ffi_str_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let so_path = axoning::ffi_bridge::generate_and_build_bridge(&dir).expect("build ffi bridge");
    let main_ax = dir.join("main.ax");
    std::fs::write(
        &main_ax,
        concat!(
            "import \"shims/bridge.ax\"\n",
            "\n",
            "pub fn main(sys: SysCaps) -> Int {\n",
            "    let name = ax_json_get_str(\"{\\\"name\\\":\\\"axon\\\\\\\"v2\\\"}\", \"name\")\n",
            "    let id = ax_regex_find(\"[0-9]+\", \"id=4299!\")\n",
            "    sys.out.println(\"name=\" + name)\n",
            "    sys.out.println(\"id=\" + id)\n",
            "    return 0\n",
            "}\n",
        ),
    )
    .unwrap();

    let expected = "name=axon\"v2\nid=4299\n";

    let jit_out = Command::new("axonc")
        .arg("run")
        .arg(&main_ax)
        .arg("--link")
        .arg(&so_path)
        .output()
        .expect("axonc run");
    assert!(
        jit_out.status.success(),
        "axonc run failed: {}",
        String::from_utf8_lossy(&jit_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&jit_out.stdout), expected);

    let bin_path = dir.join("ffi_str_bin");
    let build_out = Command::new("axonc")
        .arg("build")
        .arg(&main_ax)
        .args(["--release-max", "--link"])
        .arg(&so_path)
        .arg("-o")
        .arg(&bin_path)
        .output()
        .expect("axonc build --release-max");
    assert!(
        build_out.status.success(),
        "axonc build failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let bin_run = Command::new(&bin_path)
        .env("LD_LIBRARY_PATH", dir.join("shims"))
        .output()
        .expect("run release-max bin");
    assert!(
        bin_run.status.success(),
        "release-max bin failed: {}",
        String::from_utf8_lossy(&bin_run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&bin_run.stdout), expected);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_stage3_migrate_and_verify_java_orders_jit_and_release_max() {
    let src = sample("java_orders");
    let out = std::env::temp_dir().join(format!("axoning_s3_java_orders_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/java_orders").expect("scan java_orders");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert java_orders");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec java_orders");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify java_orders jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm = verify_parity(&src, &out, &spec, true).expect("verify java_orders release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage3_converted_repo_emits_runnable_axon_toml() {
    let src = sample("py_ledger");
    let out = std::env::temp_dir().join(format!("axoning_s3_toml_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/py_ledger").expect("scan py_ledger");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert py_ledger");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let toml_path = out.join("axon.toml");
    assert!(toml_path.is_file(), "expected axon.toml in converted project");
    let toml_text = std::fs::read_to_string(&toml_path).unwrap();
    assert!(
        toml_text.contains("shims/libaxoning_bridge.so"),
        "expected bridge link in axon.toml: {toml_text}"
    );

    // Zero-flag `axonc check` and `axonc run` inside converted directory.
    let chk = Command::new("axonc")
        .arg("check")
        .current_dir(&out)
        .output()
        .expect("axonc check via axon.toml");
    assert!(
        chk.status.success(),
        "axonc check failed: {}",
        String::from_utf8_lossy(&chk.stderr)
    );

    let run = Command::new("axonc")
        .arg("run")
        .current_dir(&out)
        .output()
        .expect("axonc run via axon.toml");
    assert!(
        run.status.success(),
        "axonc run failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(!run.stdout.is_empty(), "expected non-empty stdout from py_ledger");

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage3_head_to_head_bench_parity_and_timings() {
    let src = sample("py_ledger");
    let out = std::env::temp_dir().join(format!("axoning_s3_bench_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/py_ledger").expect("scan py_ledger");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert py_ledger");
    assert!(cr.check_ok);

    let spec = load_or_detect_spec(&src, None).expect("spec py_ledger");
    let br = axoning::bench::run_bench(&src, &out, &spec, 2).expect("run_bench");
    assert!(br.mode_parity_ok);
    assert!(br.orig_avg_ms > 0.0 && br.orig_avg_ms.is_finite());
    assert!(br.jit_avg_ms > 0.0 && br.jit_avg_ms.is_finite());
    assert!(br.native_avg_ms > 0.0 && br.native_avg_ms.is_finite());

    let j = axoning::bench::format_bench_json(&br);
    assert!(j.contains("\"parity_ok\": true") && j.contains("\"speedup_native_vs_orig\""));

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage4_migrate_and_verify_py_webhook_stdin_env_sha256_b64_no_bridge() {
    let src = sample("py_webhook");
    let out = std::env::temp_dir().join(format!("axoning_s4_webhook_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/py_webhook").expect("scan py_webhook");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert py_webhook");
    assert!(cr.bridge_so.is_none(), "expected zero FFI bridge for py_webhook (uses native sha256/base64/json_get)");
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let spec = load_or_detect_spec(&src, None).expect("spec py_webhook");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify py_webhook jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm = verify_parity(&src, &out, &spec, true).expect("verify py_webhook release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage4_axoning_doctor_human_and_json() {
    let rep = axoning::doctor::run_doctor();
    assert!(rep.all_core_ok, "expected axonc and gcc to be available: {rep:?}");
    let human = axoning::doctor::format_doctor_human(&rep);
    assert!(human.contains("axonc") && human.contains("gcc") && human.contains("status: ready"));
    let json = axoning::doctor::format_doctor_json(&rep);
    assert!(json.contains("\"all_core_ok\": true") && json.contains("\"python3\""));
}

#[test]
fn test_stage4_py_webhook_emits_clean_axon_toml_zero_links() {
    let src = sample("py_webhook");
    let out = std::env::temp_dir().join(format!("axoning_s4_whtoml_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/py_webhook").expect("scan");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert");
    assert!(cr.check_ok, "check failed:\n{}", cr.check_json);

    let toml_text = std::fs::read_to_string(out.join("axon.toml")).expect("axon.toml");
    assert!(toml_text.contains("links = []"), "expected empty links in axon.toml: {toml_text}");

    let chk = Command::new("axonc")
        .arg("check")
        .current_dir(&out)
        .output()
        .expect("zero-flag axonc check");
    assert!(chk.status.success(), "check failed: {}", String::from_utf8_lossy(&chk.stderr));

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage5_migrate_and_verify_py_log_analyzer_jit_and_release_max() {
    let src = sample("py_log_analyzer");
    let out = std::env::temp_dir().join(format!("axoning_s5_log_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/py_log_analyzer").expect("scan py_log_analyzer");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert py_log_analyzer");
    assert!(
        cr.bridge_so.is_none(),
        "expected zero FFI bridge for py_log_analyzer"
    );
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let toml_text = std::fs::read_to_string(out.join("axon.toml")).expect("axon.toml");
    assert!(
        toml_text.contains("links = []"),
        "expected empty links in axon.toml: {toml_text}"
    );

    let spec = load_or_detect_spec(&src, None).expect("spec py_log_analyzer");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify py_log_analyzer jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm =
        verify_parity(&src, &out, &spec, true).expect("verify py_log_analyzer release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_stage6_migrate_and_verify_ts_budget_jit_and_release_max() {
    let src = sample("ts_budget");
    let out = std::env::temp_dir().join(format!("axoning_s6_ts_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let audit = scan_repo(&src, "samples/ts_budget").expect("scan ts_budget");
    let plan = build_plan(&audit);
    let cr = convert_repo(&audit, &plan, &out, true).expect("convert ts_budget");
    assert!(
        cr.bridge_so.is_none(),
        "expected zero FFI bridge for ts_budget"
    );
    assert!(cr.check_ok, "axonc check failed:\n{}", cr.check_json);

    let toml_text = std::fs::read_to_string(out.join("axon.toml")).expect("axon.toml");
    assert!(
        toml_text.contains("links = []"),
        "expected empty links in axon.toml: {toml_text}"
    );

    let spec = load_or_detect_spec(&src, None).expect("spec ts_budget");
    let vr_jit = verify_parity(&src, &out, &spec, false).expect("verify ts_budget jit");
    assert_eq!(vr_jit.failed, 0, "jit parity failed: {vr_jit:?}");
    assert_eq!(vr_jit.parity_percent, 100.0);

    let vr_rm = verify_parity(&src, &out, &spec, true).expect("verify ts_budget release-max");
    assert_eq!(vr_rm.failed, 0, "release-max parity failed: {vr_rm:?}");
    assert_eq!(vr_rm.parity_percent, 100.0);

    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn test_v2_hardening_and_honest_lang_detection() {
    use axoning::axonc::{parse_ai_json_fixes, parse_json_string};
    use axoning::scanner::SourceLang;
    use axoning::verifier::{validate_spec_trust, verify_parity, VerifyCase, VerifySpec};

    // 1. Nested span extraction from ai-json.
    let ai_json = r#"{"status":"error","diagnostics":[{"code":"E_CAP_DENIED","file":"a.ax","span":{"line":6,"col":5,"len":7},"message":"bad","deterministic_fixes":[{"action":"use_capability","replace_with":"out.println(...)"}]}]}"#;
    let fixes = parse_ai_json_fixes(ai_json);
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0].line, 6);
    assert_eq!(fixes[0].col, 5);
    assert_eq!(fixes[0].len, 7);
    assert_eq!(fixes[0].replace_with.as_deref(), Some("out.println(...)"));

    // 2. UTF-16 surrogate pair decoding.
    let (decoded, _) = parse_json_string("\"hi \\uD83D\\uDE00\"").expect("surrogate decode");
    assert_eq!(decoded, "hi 😀");

    // 3. No false Kotlin claim.
    assert!(SourceLang::from_path(std::path::Path::new("Main.kt")).is_none());
    assert_eq!(
        SourceLang::from_path(std::path::Path::new("Main.java")).map(|l| l.name()),
        Some("Java")
    );

    // 4. Spec trust guard rejects untrusted orig_cmd unless explicitly trusted.
    let untrusted = VerifySpec {
        orig_cmd: vec!["/bin/sh".to_string(), "-c".to_string(), "echo hi".to_string()],
        cases: vec![],
    };
    assert!(validate_spec_trust(&untrusted, false).is_err());
    assert!(validate_spec_trust(&untrusted, true).is_ok());

    let safe = VerifySpec {
        orig_cmd: vec!["python3".to_string(), "main.py".to_string()],
        cases: vec![],
    };
    assert!(validate_spec_trust(&safe, false).is_ok());

    // 5. Missing check_files (None, None) must fail, and path traversal must be rejected.
    let stamp = std::process::id();
    let orig = std::env::temp_dir().join(format!("axoning_v2_orig_{stamp}"));
    let axon_d = std::env::temp_dir().join(format!("axoning_v2_axon_{stamp}"));
    let _ = std::fs::remove_dir_all(&orig);
    let _ = std::fs::remove_dir_all(&axon_d);
    std::fs::create_dir_all(&orig).unwrap();
    std::fs::create_dir_all(&axon_d).unwrap();
    std::fs::write(orig.join("main.py"), "print('ok')\n").unwrap();
    std::fs::write(
        axon_d.join("main.ax"),
        "pub fn main(sys: SysCaps) -> Int {\n    sys.out.println(\"ok\")\n    return 0\n}\n",
    )
    .unwrap();
    let spec_missing = VerifySpec {
        orig_cmd: vec!["python3".to_string(), "main.py".to_string()],
        cases: vec![
            VerifyCase {
                name: "missing_file".to_string(),
                args: vec![],
                stdin: None,
                env: vec![],
                check_files: vec!["never_created.txt".to_string()],
            },
            VerifyCase {
                name: "traversal".to_string(),
                args: vec![],
                stdin: None,
                env: vec![],
                check_files: vec!["../escape.txt".to_string()],
            },
        ],
    };
    let rep = verify_parity(&orig, &axon_d, &spec_missing, false).expect("verify runs");
    assert_eq!(rep.failed, 2);
    assert!(rep.results[0].reason.as_deref().unwrap_or("").contains("not produced"));
    assert!(rep.results[1].reason.as_deref().unwrap_or("").contains("unsafe output file path"));
    let _ = std::fs::remove_dir_all(&orig);
    let _ = std::fs::remove_dir_all(&axon_d);
}

#[test]
fn v2_1_converter_and_compact_diag_tests() {
    use axoning::agent_prompt::build_agent_prompt;
    use axoning::axonc::parse_ai_json_fixes;
    use axoning::converter::convert_repo;
    use axoning::planner::build_plan;
    use axoning::scanner::scan_repo;

    // 1. parse_ai_json_fixes accepts both --diag=ai-json and --diag=ai-compact.
    let compact = r#"{"status":"error","file":"m.ax","errors":[{"code":"E_CAP_DENIED","line":2,"col":5,"message":"ambient `println`","fixes":[{"action":"use_capability","replace_with":"out.println(...)"}]}]}"#;
    let fx = parse_ai_json_fixes(compact);
    assert_eq!(fx.len(), 1);
    assert_eq!(fx[0].code, "E_CAP_DENIED");
    assert_eq!(fx[0].line, 2);
    assert_eq!(fx[0].col, 5);
    assert_eq!(fx[0].replace_with.as_deref(), Some("out.println(...)"));

    let stamp = std::process::id();
    let py_dir = std::env::temp_dir().join(format!("axoning_v21_py_{stamp}"));
    let py_out = std::env::temp_dir().join(format!("axoning_v21_py_out_{stamp}"));
    let rs_dir = std::env::temp_dir().join(format!("axoning_v21_rs_{stamp}"));
    let rs_out = std::env::temp_dir().join(format!("axoning_v21_rs_out_{stamp}"));
    for d in [&py_dir, &py_out, &rs_dir, &rs_out] {
        let _ = std::fs::remove_dir_all(d);
    }
    std::fs::create_dir_all(&py_dir).unwrap();
    std::fs::create_dir_all(&rs_dir).unwrap();

    // 2. Python elif, unary `not flag`, single-quoted strings, and raw strings r"..."
    std::fs::write(
        py_dir.join("main.py"),
        "def classify(flag: bool, n: int) -> str:\n    if not flag:\n        return 'off'\n    elif n > 0:\n        return r\"pos\\n\"\n    else:\n        return 'zero'\n\nif __name__ == '__main__':\n    print(classify(False, 1))\n",
    )
    .unwrap();
    let py_audit = scan_repo(&py_dir, "py_v21").expect("py scan");
    let py_plan = build_plan(&py_audit);
    let prompt = build_agent_prompt(&py_audit, &py_plan);
    assert!(prompt.contains("AXON v2.1"), "prompt missing v2.1");
    assert!(prompt.contains("--diag=ai-compact"), "prompt missing ai-compact");
    assert!(prompt.contains("FfiCap"), "prompt missing FfiCap caveat");

    convert_repo(&py_audit, &py_plan, &py_out, false).expect("py convert");
    let py_ax = std::fs::read_to_string(py_out.join("main.ax")).expect("read py main.ax");
    assert!(py_ax.contains("!flag"), "unary `not flag` not converted:\n{py_ax}");
    assert!(py_ax.contains("} else if n > 0 {"), "elif not converted:\n{py_ax}");
    assert!(py_ax.contains("\"off\""), "single quote not converted:\n{py_ax}");
    assert!(py_ax.contains("\"pos\\\\n\""), "raw string not converted:\n{py_ax}");

    // 3. Rust `&&` preserved while `&` borrow stripped
    std::fs::write(
        rs_dir.join("main.rs"),
        "fn check(a: bool, b: bool, s: &str) -> bool {\n    return a && b && !s.is_empty();\n}\nfn main() {\n    let x = check(true, true, \"hi\");\n    println!(\"{}\", x);\n}\n",
    )
    .unwrap();
    let rs_audit = scan_repo(&rs_dir, "rs_v21").expect("rs scan");
    let rs_plan = build_plan(&rs_audit);
    convert_repo(&rs_audit, &rs_plan, &rs_out, false).expect("rs convert");
    let rs_ax = std::fs::read_to_string(rs_out.join("main.ax")).expect("read rs main.ax");
    assert!(rs_ax.contains("a && b &&"), "Rust `&&` was corrupted:\n{rs_ax}");

    for d in [&py_dir, &py_out, &rs_dir, &rs_out] {
        let _ = std::fs::remove_dir_all(d);
    }
}



