//! Bottom-up topological migration planner with whole-repo capability propagation.

use crate::axonc::json_str;
use crate::scanner::RepoAudit;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Clone, Debug)]
pub struct PlanStep {
    pub wave: usize,
    pub rel_path: String,
    pub module_name: String,
    pub out_axon_file: String,
    pub depends_on: Vec<String>,
    pub is_entrypoint: bool,
    pub capabilities: Vec<String>,
    pub bridges: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MigrationPlan {
    pub source: String,
    pub steps: Vec<PlanStep>,
    /// Whole-repo propagated capability set per function name (unqualified).
    pub fn_caps: BTreeMap<String, BTreeSet<String>>,
    pub needs_ffi_bridge: bool,
    pub bridges: Vec<String>,
}

/// Build a bottom-up topological wave plan (leaves first -> entrypoint last)
/// and propagate capability requirements across the entire repository call graph.
pub fn build_plan(audit: &RepoAudit) -> MigrationPlan {
    let mut fn_caps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut fn_calls: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for f in &audit.files {
        for func in &f.functions {
            if func.name == "main" {
                continue;
            }
            let key = match &func.owner {
                Some(o) => format!("{o}__{}", func.name),
                None => func.name.clone(),
            };
            fn_caps
                .entry(key.clone())
                .or_default()
                .extend(func.direct_caps.iter().cloned());
            fn_calls
                .entry(key)
                .or_default()
                .extend(func.calls.iter().cloned());
        }
    }

    // Fixed-point bottom-up capability propagation across all modules.
    let all_keys: Vec<String> = fn_caps.keys().cloned().collect();
    let mut changed = true;
    let mut guard = 0usize;
    while changed && guard < 32 {
        changed = false;
        guard += 1;
        for k in &all_keys {
            let calls: Vec<String> = fn_calls
                .get(k)
                .map(|s| s.iter().cloned().collect())
                .unwrap_or_default();
            for callee in calls {
                if callee == "main" {
                    continue;
                }
                let mut propagated: BTreeSet<String> = BTreeSet::new();
                if let Some(cc) = fn_caps.get(&callee) {
                    propagated.extend(cc.iter().cloned());
                } else {
                    let suffix = format!("__{callee}");
                    for (cand, cc) in &fn_caps {
                        if cand.ends_with(&suffix) {
                            propagated.extend(cc.iter().cloned());
                        }
                    }
                }
                if !propagated.is_empty() {
                    let entry = fn_caps.entry(k.clone()).or_default();
                    for cap in propagated {
                        if cap != "SysArgs" && entry.insert(cap) {
                            changed = true;
                        }
                    }
                }
            }
        }
    }

    // Topological wave assignment over non-header, non-test convertible files.
    // Key strictly on unique `rel_path` so duplicate stems (e.g., `api/utils.py`
    // and `db/utils.py`) never collide or cause an infinite loop.
    let active_files: Vec<_> = audit
        .files
        .iter()
        .filter(|f| !f.is_header && !f.is_test)
        .collect();
    let mut mod_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut mod_to_paths: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in &active_files {
        *mod_counts.entry(f.module_name.clone()).or_default() += 1;
        mod_to_paths
            .entry(f.module_name.clone())
            .or_default()
            .push(f.rel_path.clone());
    }

    let mut remaining: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in &active_files {
        let f_dir = f.rel_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let mut deps = BTreeSet::new();
        for imp in &f.internal_imports {
            if let Some(cands) = mod_to_paths.get(imp) {
                // Prefer same directory when multiple files share the same stem.
                let chosen = cands
                    .iter()
                    .find(|p| p.rsplit_once('/').map(|(d, _)| d).unwrap_or("") == f_dir)
                    .or_else(|| cands.first());
                if let Some(target_rel) = chosen {
                    if target_rel != &f.rel_path {
                        deps.insert(target_rel.clone());
                    }
                }
            }
        }
        remaining.insert(f.rel_path.clone(), deps);
    }

    let mut assigned_wave: BTreeMap<String, usize> = BTreeMap::new();
    let mut wave = 0usize;
    while assigned_wave.len() < active_files.len() {
        let mut ready: Vec<String> = remaining
            .iter()
            .filter(|(rel, deps)| {
                !assigned_wave.contains_key(*rel)
                    && deps.iter().all(|d| assigned_wave.contains_key(d))
            })
            .map(|(rel, _)| rel.clone())
            .collect();
        if ready.is_empty() {
            // Cycle fallback: pick lexicographically first unassigned file.
            if let Some(rel) = remaining
                .keys()
                .find(|rel| !assigned_wave.contains_key(*rel))
                .cloned()
            {
                ready.push(rel);
            } else {
                break;
            }
        }
        for rel in ready {
            assigned_wave.insert(rel, wave);
        }
        wave += 1;
    }

    let mut steps = Vec::new();
    for f in active_files {
        let w = *assigned_wave.get(&f.rel_path).unwrap_or(&0);
        let collides = mod_counts.get(&f.module_name).copied().unwrap_or(0) > 1;
        let out_axon_file = if f.is_entrypoint {
            "main.ax".to_string()
        } else if collides {
            match f.rel_path.rsplit_once('.') {
                Some((stem, _)) => format!("{stem}.ax"),
                None => format!("{}.ax", f.rel_path),
            }
        } else {
            format!("{}.ax", f.module_name)
        };
        let depends_on: Vec<String> = remaining
            .get(&f.rel_path)
            .map(|d| d.iter().cloned().collect())
            .unwrap_or_default();
        let capabilities: Vec<String> = f.capabilities.iter().cloned().collect();
        let bridges: Vec<String> = f.bridges_needed.iter().cloned().collect();
        steps.push(PlanStep {
            wave: w,
            rel_path: f.rel_path.clone(),
            module_name: f.module_name.clone(),
            out_axon_file,
            depends_on,
            is_entrypoint: f.is_entrypoint,
            capabilities,
            bridges,
        });
    }
    steps.sort_by_key(|s| (s.wave, s.is_entrypoint, s.rel_path.clone()));

    let bridges: Vec<String> = audit.bridges_needed.iter().cloned().collect();
    let needs_ffi_bridge = bridges
        .iter()
        .any(|b| matches!(b.as_str(), "regex" | "hash" | "json"));

    MigrationPlan {
        source: audit.display_source.clone(),
        steps,
        fn_caps,
        needs_ffi_bridge,
        bridges,
    }
}

pub fn format_plan_human(plan: &MigrationPlan) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "axoning plan: {}", plan.source);
    let _ = writeln!(
        out,
        "  auto C FFI bridge: {}",
        if plan.needs_ffi_bridge {
            format!("yes ({})", plan.bridges.join(", "))
        } else {
            "no".to_string()
        }
    );
    out.push_str("\nMigration Waves (bottom-up):\n");
    for s in &plan.steps {
        let deps = if s.depends_on.is_empty() {
            "leaf".to_string()
        } else {
            format!("depends on [{}]", s.depends_on.join(", "))
        };
        let caps = if s.capabilities.is_empty() {
            "pure".to_string()
        } else {
            s.capabilities.join(", ")
        };
        let _ = writeln!(
            out,
            "  Wave {}: {} -> {} ({}; caps=[{}])",
            s.wave, s.rel_path, s.out_axon_file, deps, caps
        );
    }
    out
}

pub fn format_plan_json(plan: &MigrationPlan) -> String {
    let steps_json: Vec<String> = plan
        .steps
        .iter()
        .map(|s| {
            let deps: Vec<String> = s.depends_on.iter().map(|d| json_str(d)).collect();
            let caps: Vec<String> = s.capabilities.iter().map(|c| json_str(c)).collect();
            let br: Vec<String> = s.bridges.iter().map(|b| json_str(b)).collect();
            format!(
                "    {{\"wave\": {}, \"source\": {}, \"output\": {}, \"entrypoint\": {}, \"depends_on\": [{}], \"capabilities\": [{}], \"bridges\": [{}]}}",
                s.wave,
                json_str(&s.rel_path),
                json_str(&s.out_axon_file),
                if s.is_entrypoint { "true" } else { "false" },
                deps.join(", "),
                caps.join(", "),
                br.join(", ")
            )
        })
        .collect();
    let fn_caps_json: Vec<String> = plan
        .fn_caps
        .iter()
        .filter(|(_, cs)| !cs.is_empty())
        .map(|(k, cs)| {
            let list: Vec<String> = cs.iter().map(|c| json_str(c)).collect();
            format!("{}: [{}]", json_str(k), list.join(", "))
        })
        .collect();
    let bridges: Vec<String> = plan.bridges.iter().map(|b| json_str(b)).collect();
    format!(
        "{{\n  \"source\": {},\n  \"needs_ffi_bridge\": {},\n  \"bridges\": [{}],\n  \"waves\": [\n{}\n  ],\n  \"function_capabilities\": {{{}}}\n}}\n",
        json_str(&plan.source),
        if plan.needs_ffi_bridge { "true" } else { "false" },
        bridges.join(", "),
        steps_json.join(",\n"),
        fn_caps_json.join(", ")
    )
}
