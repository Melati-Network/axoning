//! AI-agent migration packet generator (`axoning prompt`).
//!
//! Produces a concise, high-signal markdown brief for Antigravity (AGY),
//! Claude Code, and OpenAI Codex to finish complex dynamic modules while
//! preserving 100% feature parity.

use crate::planner::MigrationPlan;
use crate::scanner::RepoAudit;
use std::fmt::Write as _;

pub fn build_agent_prompt(audit: &RepoAudit, plan: &MigrationPlan) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# AXONING Migration Brief: `{}`\n", audit.display_source);
    let _ = writeln!(
        out,
        "Migrate this repository to **AXON v2.1** (`.ax`) with **zero lost features**. Activate the `axon` and `axoning` skills.\n"
    );
    let _ = writeln!(out, "## Audit Summary");
    let _ = writeln!(
        out,
        "- Primary language: **{}**",
        audit.primary_lang.map(|l| l.name()).unwrap_or("Unknown")
    );
    let _ = writeln!(
        out,
        "- Source files: **{}** ({} lines)",
        audit.files.len(),
        audit.total_lines
    );
    let _ = writeln!(out, "- Readiness score: **{}/100**", audit.readiness_score);
    let caps: Vec<&str> = audit.capabilities.iter().map(|s| s.as_str()).collect();
    let _ = writeln!(out, "- Capabilities required: `[{}]`", caps.join(", "));
    let bridges: Vec<&str> = audit.bridges_needed.iter().map(|s| s.as_str()).collect();
    let _ = writeln!(
        out,
        "- C FFI bridges needed: `[{}]`\n",
        if bridges.is_empty() { "none".to_string() } else { bridges.join(", ") }
    );

    out.push_str("## Bottom-Up Migration Order (Leaves → Entrypoint)\n");
    for s in &plan.steps {
        let _ = writeln!(
            out,
            "{}. **Wave {}**: `{}` → `{}` (deps: `[{}]`, caps: `[{}]`)",
            s.wave + 1,
            s.wave,
            s.rel_path,
            s.out_axon_file,
            s.depends_on.join(", "),
            s.capabilities.join(", ")
        );
    }

    out.push_str("\n## Propagated Function Capability Contracts\n");
    for (fname, cset) in &plan.fn_caps {
        if !cset.is_empty() {
            let list: Vec<&str> = cset.iter().map(|s| s.as_str()).collect();
            let _ = writeln!(out, "- `{fname}` requires `[{}]`", list.join(", "));
        }
    }

    out.push_str("\n## AXON v2.1 Migration Notes\n");
    out.push_str("- Use packed byte buffers `Buffer.bytes(n)` / `FrameArena.alloc_bytes(n)` for binary data (8x less RAM than `Buffer[Int]`).\n");
    out.push_str("- Capturing closures (`fn(x: Int) -> Int { x + k }`), `trait`/`impl`, and automatic stack promotion for non-escaping scalar structs are supported.\n");
    out.push_str("- **Security caveat:** `extern \"C\"` calls guarded by `FfiCap` exit AXON's compile-time capability and memory-safety sandbox; keep FFI shims minimal and audited.\n");

    out.push_str("\n## Mandatory Verification Loop\n");
    out.push_str("1. Run `axoning convert <repo> -o <out-dir>` to generate the skeleton, imports, and C FFI bridge.\n");
    out.push_str("2. Finish any complex modules wave by wave (Wave 0 first), keeping all `extern \"C\"` shims for features outside AXON stdlib.\n");
    out.push_str("3. Run `axonc check <out-dir>/main.ax --fix --diag=ai-compact` until `\"status\":\"ok\"` (token-optimal single-line JSON).\n");
    out.push_str("4. Run `axoning verify <orig-dir> <out-dir> --format=json` until `parity_percent == 100.0`.\n");
    out.push_str("5. Format with `axonc fmt -w <out-dir>` before finishing.\n");
    out
}
