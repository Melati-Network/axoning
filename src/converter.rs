//! Multi-file repository converter (Python, JS/TS, C, Java -> AXON v2.1)
//! with whole-repo capability propagation, automatic C FFI bridge wiring,
//! deterministic `ai-json` auto-repair, and canonical formatting.

use crate::axonc::{axonc_check_fix, axonc_check_json, axonc_fmt_write, json_str, parse_ai_json_fixes};
use crate::ffi_bridge::generate_and_build_bridge;
use crate::planner::MigrationPlan;
use crate::scanner::{FileAudit, RepoAudit, SourceLang};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct ConvertResult {
    pub out_dir: PathBuf,
    pub main_file: PathBuf,
    pub generated_files: Vec<PathBuf>,
    pub bridge_so: Option<PathBuf>,
    pub check_ok: bool,
    pub check_json: String,
    pub repair_rounds: usize,
}

#[derive(Clone, Debug)]
struct FnCtx {
    is_main: bool,
    seen_vars: BTreeSet<String>,
    uses_fs_helper: bool,
    uses_regex_helper: bool,
    uses_parse_int_helper: bool,
    known_structs: BTreeSet<String>,
}

/// Convert an audited repository into a multi-file AXON v2.1 project.
pub fn convert_repo(
    audit: &RepoAudit,
    plan: &MigrationPlan,
    out_dir: &Path,
    allow_ffi: bool,
) -> Result<ConvertResult, String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed to create output dir `{}`: {e}", out_dir.display()))?;

    // Copy non-source data directories (e.g., `data/`, `config/`) so relative runtime reads work.
    copy_data_assets(&audit.root, out_dir)?;

    let bridge_so = if allow_ffi && plan.needs_ffi_bridge {
        Some(generate_and_build_bridge(out_dir)?)
    } else {
        None
    };

    // Map each `rel_path` -> output `.ax` relative path, and `module_name` -> candidate paths.
    let mut rel_to_out: BTreeMap<String, String> = BTreeMap::new();
    let mut mod_to_file: BTreeMap<String, String> = BTreeMap::new();
    for s in &plan.steps {
        rel_to_out.insert(s.rel_path.clone(), s.out_axon_file.clone());
        mod_to_file
            .entry(s.module_name.clone())
            .or_insert_with(|| s.out_axon_file.clone());
    }

    // Also inspect C headers to pick up struct definitions for the matching `.c` file.
    let mut c_header_structs: BTreeMap<String, Vec<(String, Vec<(String, String)>)>> = BTreeMap::new();
    for f in &audit.files {
        if f.lang == SourceLang::C && f.is_header {
            let src = fs::read_to_string(audit.root.join(&f.rel_path)).unwrap_or_default();
            c_header_structs.insert(f.module_name.clone(), parse_c_structs(&src));
        }
    }

    // Collect global fn -> ordered capability list for call-site forwarding.
    // Collect known struct/class names across all files so `ClassName(...)` rewrites to `ClassName.new(...)`.
    let mut known_structs: BTreeSet<String> = BTreeSet::new();
    let mut java_static_classes: BTreeSet<String> = BTreeSet::new();
    for f in &audit.files {
        for t in &f.types_defined {
            known_structs.insert(t.clone());
        }
        if f.lang == SourceLang::Java && !f.is_entrypoint && !f.is_test {
            let jsrc = fs::read_to_string(audit.root.join(&f.rel_path)).unwrap_or_default();
            if jsrc.contains("static ") && !jsrc.contains("this.") {
                java_static_classes.insert(f.module_name.clone());
            }
        }
    }

    let mut global_fn_caps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (fname, cset) in &plan.fn_caps {
        let ordered = order_caps(cset);
        if !ordered.is_empty() {
            global_fn_caps.insert(fname.clone(), ordered);
        }
    }

    let mut generated_files = Vec::new();
    let mut main_file = out_dir.join("main.ax");

    for step in &plan.steps {
        let fa = audit
            .files
            .iter()
            .find(|f| f.rel_path == step.rel_path)
            .unwrap();
        let src_path = if audit.root.is_file() {
            audit.root.clone()
        } else {
            audit.root.join(&fa.rel_path)
        };
        let src = fs::read_to_string(&src_path)
            .map_err(|e| format!("failed to read `{}`: {e}", src_path.display()))?;

        // Build per-file import targets preferring `step.depends_on` (exact rel_path match).
        let mut file_imports: Vec<String> = Vec::new();
        for dep_rel in &step.depends_on {
            if let Some(target_out) = rel_to_out.get(dep_rel) {
                file_imports.push(relative_ax_import(&step.out_axon_file, target_out));
            }
        }
        if file_imports.is_empty() {
            for imp in &fa.internal_imports {
                if let Some(target_out) = mod_to_file.get(imp) {
                    if target_out != &step.out_axon_file {
                        file_imports.push(relative_ax_import(&step.out_axon_file, target_out));
                    }
                }
            }
        }

        let include_bridge = bridge_so.is_some() && !fa.bridges_needed.is_empty();
        let mut ax_code = match fa.lang {
            SourceLang::Python => convert_python_file(fa, &src, &step.out_axon_file, &file_imports, &global_fn_caps, &known_structs, include_bridge),
            SourceLang::JsTs => convert_c_like_file(fa, &src, &step.out_axon_file, &file_imports, &global_fn_caps, &known_structs, &[], include_bridge, SourceLang::JsTs),
            SourceLang::C => {
                let extra_structs = c_header_structs
                    .get(&fa.module_name)
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                convert_c_like_file(fa, &src, &step.out_axon_file, &file_imports, &global_fn_caps, &known_structs, extra_structs, include_bridge, SourceLang::C)
            }
            SourceLang::Java => convert_java_file(fa, &src, &step.out_axon_file, &file_imports, &global_fn_caps, &known_structs, &java_static_classes, include_bridge),
            SourceLang::Go => convert_go_file(fa, &src, &step.out_axon_file, &file_imports, &global_fn_caps, &known_structs, include_bridge),
            SourceLang::Rust => convert_rust_file(fa, &src, &step.out_axon_file, &file_imports, &global_fn_caps, &known_structs, include_bridge),
        };

        // Ensure entrypoint has `pub fn main(sys: SysCaps) -> Int`
        if step.is_entrypoint && !ax_code.contains("pub fn main(") {
            ax_code.push_str("\npub fn main(sys: SysCaps) -> Int {\n    return 0\n}\n");
        }

        let out_path = out_dir.join(&step.out_axon_file);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir `{}`: {e}", parent.display()))?;
        }
        fs::write(&out_path, &ax_code)
            .map_err(|e| format!("failed to write `{}`: {e}", out_path.display()))?;
        if step.is_entrypoint {
            main_file = out_path.clone();
        }
        generated_files.push(out_path);
    }

    // If no file was flagged as entrypoint, synthesize a minimal `main.ax` importing all leaves.
    if !generated_files.iter().any(|p| p.file_name().and_then(|n| n.to_str()) == Some("main.ax")) {
        let mut s = String::from("// Synthesized entrypoint by axoning v2.1\n");
        for g in &generated_files {
            let rel = g
                .strip_prefix(out_dir)
                .unwrap_or(g)
                .to_string_lossy()
                .replace('\\', "/");
            let _ = writeln!(s, "import \"{rel}\"");
        }
        s.push_str("\npub fn main(sys: SysCaps) -> Int {\n    return 0\n}\n");
        main_file = out_dir.join("main.ax");
        fs::write(&main_file, &s).map_err(|e| format!("write main.ax: {e}"))?;
        generated_files.push(main_file.clone());
    }

    // Format all generated AXON files canonically.
    for gf in &generated_files {
        let _ = axonc_fmt_write(gf);
    }

    // Verify with `axonc check --fix --diag=ai-json` and run up to 3 deterministic repair rounds.
    let mut check_ok = false;
    let mut check_json = String::new();
    let mut repair_rounds = 0usize;
    for round in 0..4 {
        let (ok, json) = if round == 0 {
            axonc_check_fix(&main_file)?
        } else {
            axonc_check_json(&main_file)?
        };
        check_ok = ok;
        check_json = json;
        if check_ok || round == 3 {
            break;
        }
        let fixes = parse_ai_json_fixes(&check_json);
        let applied = apply_deterministic_fixes(&main_file, &fixes)?;
        if applied == 0 {
            break;
        }
        repair_rounds += 1;
    }

    write_manifest_and_report(out_dir, audit, plan, &generated_files, bridge_so.as_deref(), check_ok, &check_json)?;

    Ok(ConvertResult {
        out_dir: out_dir.to_path_buf(),
        main_file,
        generated_files,
        bridge_so,
        check_ok,
        check_json,
        repair_rounds,
    })
}

fn copy_data_assets(src_root: &Path, out_dir: &Path) -> Result<(), String> {
    if !src_root.is_dir() {
        return Ok(());
    }
    for dir_name in ["data", "config", "assets"] {
        let candidate = src_root.join(dir_name);
        if candidate.is_dir() {
            copy_dir_recursive(&candidate, &out_dir.join(dir_name))?;
        }
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir `{}`: {e}", dst.display()))?;
    for ent in fs::read_dir(src).map_err(|e| format!("read_dir `{}`: {e}", src.display()))?.flatten() {
        let p = ent.path();
        let target = dst.join(ent.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else {
            fs::copy(&p, &target).map_err(|e| format!("copy `{}`: {e}", p.display()))?;
        }
    }
    Ok(())
}

fn order_caps(cset: &BTreeSet<String>) -> Vec<String> {
    let order = [
        "OutCap", "ErrCap", "InCap", "FsCap", "FsReadCap", "EnvCap", "ClockCap", "NetCap", "FfiCap",
    ];
    let mut out = Vec::new();
    for c in order {
        if cset.contains(c) {
            if c == "FsReadCap" && cset.contains("FsCap") {
                continue;
            }
            out.push(c.to_string());
        }
    }
    out
}

fn cap_param_name(cap: &str) -> &'static str {
    match cap {
        "OutCap" => "out",
        "ErrCap" => "err",
        "InCap" => "stdin",
        "FsCap" | "FsReadCap" => "fs",
        "EnvCap" => "env",
        "ClockCap" => "clock",
        "NetCap" => "net",
        "FfiCap" => "ffi",
        _ => "cap",
    }
}

fn cap_arg_expr(cap: &str, is_main: bool) -> &'static str {
    if is_main {
        match cap {
            "OutCap" => "sys.out",
            "ErrCap" => "sys.err",
            "InCap" => "sys.stdin",
            "FsCap" => "sys.fs",
            "FsReadCap" => "sys.fs.read_only(\".\")",
            "EnvCap" => "sys.env",
            "ClockCap" => "sys.clock",
            "NetCap" => "sys.net",
            "FfiCap" => "sys.ffi",
            _ => "sys",
        }
    } else {
        cap_param_name(cap)
    }
}

fn map_type(raw: &str) -> String {
    let t = raw.trim().trim_end_matches('*').trim();
    match t {
        "int" | "i64" | "i32" | "long" | "number" | "size_t" | "usize" | "short" => "Int".to_string(),
        "float" | "double" | "f64" | "f32" => "f64".to_string(),
        "str" | "string" | "String" | "char" | "const char" => "Str".to_string(),
        "bool" | "boolean" | "Boolean" => "Bool".to_string(),
        "void" | "None" | "Unit" => "Void".to_string(),
        "list[int]" | "List[int]" | "list[Int]" => "List[Int]".to_string(),
        "list[str]" | "List[str]" | "list[Str]" => "List[Str]".to_string(),
        "dict[str, int]" | "dict[str,int]" => "Map[Str, Int]".to_string(),
        other if other.starts_with("list[") && other.ends_with(']') => {
            format!("List[{}]", map_type(&other[5..other.len() - 1]))
        }
        other if other.starts_with("List[") && other.ends_with(']') => {
            format!("List[{}]", map_type(&other[5..other.len() - 1]))
        }
        other if !other.is_empty() && other.chars().next().unwrap().is_ascii_uppercase() => {
            other.to_string()
        }
        _ => "Int".to_string(),
    }
}

fn relative_ax_import(from_rel: &str, to_rel: &str) -> String {
    let from_dir = from_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let from_parts: Vec<&str> = if from_dir.is_empty() {
        Vec::new()
    } else {
        from_dir.split('/').filter(|p| !p.is_empty() && *p != ".").collect()
    };
    let to_parts: Vec<&str> = to_rel
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let mut common = 0usize;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out = Vec::new();
    for _ in common..from_parts.len() {
        out.push("..");
    }
    for &p in &to_parts[common..] {
        out.push(p);
    }
    out.join("/")
}

fn build_imports_header(
    fa: &FileAudit,
    cur_out_file: &str,
    file_imports: &[String],
    include_bridge: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Migrated by axoning v2.1 from {} ({})", fa.rel_path, fa.lang.name());
    if include_bridge {
        let bridge_rel = relative_ax_import(cur_out_file, "shims/bridge.ax");
        let _ = writeln!(out, "import \"{bridge_rel}\"");
    }
    for imp in file_imports {
        let _ = writeln!(out, "import \"{imp}\"");
    }
    out.push('\n');
    out
}

// ---------- Python multi-file converter (indentation-aware) ----------

fn convert_python_file(
    fa: &FileAudit,
    src: &str,
    cur_out_file: &str,
    file_imports: &[String],
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    include_bridge: bool,
) -> String {
    let mut out = build_imports_header(fa, cur_out_file, file_imports, include_bridge);
    let mut helpers = String::new();

    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0usize;
    let mut needs_fs_helper = false;
    let mut needs_parse_int_helper = false;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("import ")
            || trimmed.starts_with("from ")
            || trimmed.starts_with("if __name__")
        {
            i += 1;
            continue;
        }

        // Python class -> AXON struct + methods
        if let Some(rest) = trimmed.strip_prefix("class ") {
            let cname = rest.split(['(', ':']).next().unwrap_or("").trim().to_string();
            i += 1;
            let mut fields: Vec<(String, String)> = Vec::new();
            let mut methods_buf = String::new();
            while i < lines.len() {
                let lr = lines[i];
                let lt = lr.trim();
                if lt.is_empty() || lt.starts_with('#') {
                    i += 1;
                    continue;
                }
                let ind = lr.len() - lr.trim_start().len();
                if ind == 0 {
                    break;
                }
                if lt.starts_with("def ") {
                    let (m_code, next_i, used_fs, used_pi) =
                        emit_py_function(&lines, i, Some(&cname), global_fn_caps, known_structs, &mut fields);
                    if used_fs {
                        needs_fs_helper = true;
                    }
                    if used_pi {
                        needs_parse_int_helper = true;
                    }
                    methods_buf.push_str(&m_code);
                    methods_buf.push('\n');
                    i = next_i;
                } else {
                    i += 1;
                }
            }
            let _ = writeln!(out, "struct {cname} {{");
            for (fn_n, ft) in &fields {
                let _ = writeln!(out, "    {fn_n}: {ft},");
            }
            out.push_str("}\n\n");
            out.push_str(&methods_buf);
            continue;
        }

        // Top-level Python def
        if trimmed.starts_with("def ") {
            let mut dummy_fields = Vec::new();
            let (f_code, next_i, used_fs, used_pi) =
                emit_py_function(&lines, i, None, global_fn_caps, known_structs, &mut dummy_fields);
            if used_fs {
                needs_fs_helper = true;
            }
            if used_pi {
                needs_parse_int_helper = true;
            }
            out.push_str(&f_code);
            out.push('\n');
            i = next_i;
            continue;
        }

        i += 1;
    }

    if needs_fs_helper {
        helpers.push_str(
r#"fn __axoning_read_text(fs: FsReadCap, path: Str) -> Str {
    match fs.read_text(path) {
        Ok(content) => { return content },
        Err(_e) => { return "" },
    }
}

"#
        );
    }
    if needs_parse_int_helper {
        helpers.push_str(
r#"fn __axoning_parse_int(s: Str) -> Int {
    match s.parse_int() {
        Some(n) => { return n },
        None => { return 0 },
    }
}

"#
        );
    }

    if !helpers.is_empty() {
        // Insert helper right after imports.
        if let Some(pos) = out.find("\n\n") {
            out.insert_str(pos + 2, &helpers);
        } else {
            out.insert_str(0, &helpers);
        }
    }

    out
}

fn emit_py_function(
    lines: &[&str],
    start_idx: usize,
    owner: Option<&str>,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    class_fields: &mut Vec<(String, String)>,
) -> (String, usize, bool, bool) {
    let header_raw = lines[start_idx];
    let base_indent = header_raw.len() - header_raw.trim_start().len();
    let header = header_raw.trim();

    let rest = header.strip_prefix("def ").unwrap_or(header);
    let paren = rest.find('(').unwrap_or(rest.len());
    let raw_name = rest[..paren].trim();
    let after_p = &rest[paren + 1..];
    let close_p = after_p.find(')').unwrap_or(after_p.len());
    let param_str = &after_p[..close_p];

    let is_init = owner.is_some() && raw_name == "__init__";
    let is_main = owner.is_none() && raw_name == "main";

    let mut params: Vec<(String, String)> = Vec::new();
    for p in param_str.split(',') {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        if p == "self" {
            if !is_init {
                params.push(("self".to_string(), "self".to_string()));
            }
            continue;
        }
        if let Some((pn, pt)) = p.split_once(':') {
            params.push((pn.trim().to_string(), map_type(pt)));
        } else {
            params.push((p.to_string(), "Int".to_string()));
        }
    }

    let ret_type = if is_init {
        owner.unwrap().to_string()
    } else if is_main {
        "Int".to_string()
    } else if let Some(arrow) = after_p[close_p..].find("->") {
        map_type(after_p[close_p + arrow + 2..].trim().trim_end_matches(':'))
    } else {
        "Int".to_string()
    };

    let cap_key = match owner {
        Some(o) => format!("{o}__{raw_name}"),
        None => raw_name.to_string(),
    };
    let caps = global_fn_caps.get(&cap_key).cloned().unwrap_or_default();

    let mut ctx = FnCtx {
        is_main,
        seen_vars: params.iter().map(|(n, _)| n.clone()).collect(),
        uses_fs_helper: false,
        uses_regex_helper: false,
        uses_parse_int_helper: false,
        known_structs: known_structs.clone(),
    };

    // Emit function signature
    let mut sig = String::new();
    if is_main {
        sig.push_str("pub fn main(sys: SysCaps) -> Int {\n");
    } else {
        let fn_disp = if is_init {
            format!("{}.new", owner.unwrap())
        } else if let Some(o) = owner {
            format!("{o}.{raw_name}")
        } else {
            raw_name.to_string()
        };
        let mut pparts = Vec::new();
        // Put `self` first if instance method, then capabilities, then regular params.
        if params.first().map(|(n, _)| n.as_str()) == Some("self") {
            pparts.push("self".to_string());
        }
        for c in &caps {
            pparts.push(format!("{}: {c}", cap_param_name(c)));
        }
        for (pn, pt) in &params {
            if pn == "self" {
                continue;
            }
            pparts.push(format!("{pn}: {pt}"));
        }
        if ret_type == "Void" {
            let _ = writeln!(sig, "fn {fn_disp}({}) {{", pparts.join(", "));
        } else {
            let _ = writeln!(sig, "fn {fn_disp}({}) -> {ret_type} {{", pparts.join(", "));
        }
    }

    // Collect body lines belonging to this function.
    let mut i = start_idx + 1;
    let mut block_stack: Vec<usize> = Vec::new(); // active inner indents
    let mut body = String::new();
    let mut has_return = false;
    let mut init_assigns: Vec<(String, String)> = Vec::new();
    let mut json_vars: BTreeSet<String> = BTreeSet::new();

    while i < lines.len() {
        let lr = lines[i];
        let lt = lr.trim();
        if lt.is_empty() || lt.starts_with('#') {
            i += 1;
            continue;
        }
        let ind = lr.len() - lr.trim_start().len();
        if ind <= base_indent {
            break;
        }

        // Close blocks whose indent >= current line indent (unless `elif`/`else`).
        let is_elif_or_else = lt.starts_with("elif ") || lt.starts_with("elif(") || lt == "else:";
        while let Some(&top_ind) = block_stack.last() {
            if ind < top_ind {
                block_stack.pop();
                push_indent(&mut body, block_stack.len() + 1);
                body.push_str("}\n");
            } else if ind == top_ind && is_elif_or_else {
                break;
            } else {
                break;
            }
        }
        // If starting `elif`/`else` at the header's indent level, merge with `}`.
        if is_elif_or_else && block_stack.last().copied() == Some(ind) {
            // Look back: we already didn't close the header block — pop it.
            block_stack.pop();
            let translated = if lt == "else:" {
                "} else {".to_string()
            } else {
                let cond = lt
                    .strip_prefix("elif ")
                    .or_else(|| lt.strip_prefix("elif"))
                    .unwrap()
                    .trim_end_matches(':')
                    .trim();
                format!("}} else if {} {{", translate_expr(cond, &mut ctx, global_fn_caps))
            };
            push_indent(&mut body, block_stack.len() + 1);
            body.push_str(&translated);
            body.push('\n');
            block_stack.push(ind);
            i += 1;
            continue;
        }
        // If line is at same indent as block header and NOT elif/else, close previous block.
        if let Some(&top_ind) = block_stack.last() {
            if ind == top_ind {
                block_stack.pop();
                push_indent(&mut body, block_stack.len() + 1);
                body.push_str("}\n");
            }
        }

        if is_init {
            if let Some(rest) = lt.strip_prefix("self.") {
                if let Some((lhs, rhs)) = rest.split_once('=') {
                    let fname = lhs.trim().to_string();
                    let rhs_t = rhs.trim().to_string();
                    let ftype = params
                        .iter()
                        .find(|(pn, _)| pn == &rhs_t)
                        .map(|(_, pt)| pt.clone())
                        .unwrap_or_else(|| infer_literal_type(&rhs_t));
                    if !class_fields.iter().any(|(n, _)| n == &fname) {
                        class_fields.push((fname.clone(), ftype));
                    }
                    init_assigns.push((fname, translate_expr(&rhs_t, &mut ctx, global_fn_caps)));
                    i += 1;
                    continue;
                }
            }
        }

        let depth = block_stack.len() + 1;
        if let Some(rest) = lt.strip_prefix("if ") {
            if rest.ends_with(':') {
                let cond = rest.trim_end_matches(':').trim();
                let cond_ax = rewrite_py_json_subscripts(&translate_expr(cond, &mut ctx, global_fn_caps), &json_vars);
                push_indent(&mut body, depth);
                let _ = writeln!(body, "if {cond_ax} {{");
                block_stack.push(ind);
                i += 1;
                continue;
            }
        }
        if let Some(rest) = lt.strip_prefix("while ") {
            if rest.ends_with(':') {
                let cond = rest.trim_end_matches(':').trim();
                let cond_ax = rewrite_py_json_subscripts(&translate_expr(cond, &mut ctx, global_fn_caps), &json_vars);
                push_indent(&mut body, depth);
                let _ = writeln!(body, "while {cond_ax} {{");
                block_stack.push(ind);
                i += 1;
                continue;
            }
        }
        if let Some(rest) = lt.strip_prefix("for ") {
            if let Some((var, iter)) = rest.trim_end_matches(':').split_once(" in ") {
                let var = var.trim();
                let iter = iter.trim();
                push_indent(&mut body, depth);
                if let Some(inner) = iter.strip_prefix("range(").and_then(|r| r.strip_suffix(')')) {
                    let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
                    if parts.len() == 1 {
                        let _ = writeln!(body, "for {var} in 0..{} {{", translate_expr(parts[0], &mut ctx, global_fn_caps));
                    } else if parts.len() >= 2 {
                        let _ = writeln!(
                            body,
                            "for {var} in {}..{} {{",
                            translate_expr(parts[0], &mut ctx, global_fn_caps),
                            translate_expr(parts[1], &mut ctx, global_fn_caps)
                        );
                    }
                } else {
                    let _ = writeln!(body, "for {var} in {} {{", translate_expr(iter, &mut ctx, global_fn_caps));
                }
                ctx.seen_vars.insert(var.to_string());
                block_stack.push(ind);
                i += 1;
                continue;
            }
        }

        if let Some((lhs, rhs)) = split_top_level_assign(lt) {
            let lhs_id = lhs.trim();
            if rhs.contains("json.loads(")
                && !lhs_id.is_empty()
                && lhs_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                json_vars.insert(lhs_id.to_string());
            }
        }
        let stmt = rewrite_py_json_subscripts(
            &translate_stmt(lt, &mut ctx, global_fn_caps),
            &json_vars,
        );
        if stmt.starts_with("return ") {
            has_return = true;
        }
        if !stmt.is_empty() {
            push_indent(&mut body, depth);
            body.push_str(&stmt);
            body.push('\n');
        }
        i += 1;
    }

    while let Some(_) = block_stack.pop() {
        push_indent(&mut body, block_stack.len() + 1);
        body.push_str("}\n");
    }

    if is_init {
        let fields_str: Vec<String> = init_assigns
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect();
        let _ = writeln!(
            body,
            "    return {} {{ {} }}",
            owner.unwrap(),
            fields_str.join(", ")
        );
    } else if is_main && !has_return {
        body.push_str("    return 0\n");
    }

    sig.push_str(&body);
    sig.push_str("}\n");
    (sig, i, ctx.uses_fs_helper, ctx.uses_parse_int_helper)
}

// ---------- C-like (JS/TS, C, Java) multi-file converter ----------

fn convert_c_like_file(
    fa: &FileAudit,
    src: &str,
    cur_out_file: &str,
    file_imports: &[String],
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    extra_structs: &[(String, Vec<(String, String)>)],
    include_bridge: bool,
    lang: SourceLang,
) -> String {
    let mut out = build_imports_header(fa, cur_out_file, file_imports, include_bridge);
    for (sname, fields) in extra_structs {
        let _ = writeln!(out, "struct {sname} {{");
        for (fn_n, ft) in fields {
            let _ = writeln!(out, "    {fn_n}: {ft},");
        }
        out.push_str("}\n\n");
    }

    let mut cur_fn: Option<(String, bool, FnCtx, String, i32)> = None;
    let mut needs_fs_helper = false;
    let mut needs_parse_int_helper = false;

    let lines: Vec<&str> = src.lines().collect();
    for (line_idx, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        if t.is_empty()
            || t.starts_with("//")
            || t.starts_with("#include")
            || t.starts_with("const {")
            || (t.starts_with("const ") && t.contains("require("))
            || (t.starts_with("import ") && t.contains(" from "))
            || t.starts_with("module.exports")
            || t.starts_with("export default")
        {
            continue;
        }

        if cur_fn.is_none() {
            if let Some((fname, params, ret_ty, is_main)) = parse_c_like_header(t, lang) {
                let caps = global_fn_caps.get(&fname).cloned().unwrap_or_default();
                let ctx = FnCtx {
                    is_main,
                    seen_vars: params.iter().map(|(n, _)| n.clone()).collect(),
                    uses_fs_helper: false,
                    uses_regex_helper: false,
                    uses_parse_int_helper: false,
                    known_structs: known_structs.clone(),
                };
                let mut inferred_params = params.clone();
                let mut inferred_ret = ret_ty.clone();
                if !is_main && lang == SourceLang::JsTs {
                    // Peek ahead into function body lines strictly after `line_idx`.
                    let mut peek = String::new();
                    let mut pd = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                    for raw2 in &lines[line_idx + 1..] {
                        let t2 = raw2.trim();
                        pd += (t2.matches('{').count() as i32) - (t2.matches('}').count() as i32);
                        peek.push_str(t2);
                        peek.push('\n');
                        if pd <= 0 {
                            break;
                        }
                    }
                    for (pn, pt) in &mut inferred_params {
                        if pt == "Int" && (peek.contains(&format!("{pn} + \"")) || peek.contains(&format!("\" + {pn}"))) {
                            *pt = "Str".to_string();
                        }
                    }
                    if !peek.contains("return ") {
                        inferred_ret = "Void".to_string();
                    }
                }
                let mut sig = String::new();
                if is_main {
                    sig.push_str("pub fn main(sys: SysCaps) -> Int {\n");
                } else {
                    let mut pparts = Vec::new();
                    for c in &caps {
                        pparts.push(format!("{}: {c}", cap_param_name(c)));
                    }
                    for (pn, pt) in &inferred_params {
                        pparts.push(format!("{pn}: {pt}"));
                    }
                    if inferred_ret == "Void" {
                        let _ = writeln!(sig, "fn {fname}({}) {{", pparts.join(", "));
                    } else {
                        let _ = writeln!(sig, "fn {fname}({}) -> {inferred_ret} {{", pparts.join(", "));
                    }
                }
                let depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                cur_fn = Some((fname, is_main, ctx, sig, depth.max(1)));
                continue;
            }
            continue;
        }

        if let Some((_, is_main, ref mut ctx, ref mut buf, ref mut depth)) = cur_fn {
            let opens = t.matches('{').count() as i32;
            let closes = t.matches('}').count() as i32;
            let next_depth = *depth + opens - closes;

            if t == "}" && next_depth <= 0 {
                if is_main && !buf.contains("return ") {
                    buf.push_str("    return 0\n");
                }
                buf.push_str("}\n\n");
                if ctx.uses_fs_helper {
                    needs_fs_helper = true;
                }
                if ctx.uses_parse_int_helper {
                    needs_parse_int_helper = true;
                }
                out.push_str(buf);
                cur_fn = None;
                continue;
            }

            let stmt = translate_c_like_line(t, ctx, global_fn_caps);
            if !stmt.is_empty() {
                let indent_lvl = (*depth).max(1) as usize - usize::from(t.starts_with('}'));
                push_indent(buf, indent_lvl);
                buf.push_str(&stmt);
                buf.push('\n');
            }

            *depth = next_depth;
            if *depth <= 0 {
                if is_main && !buf.contains("return ") {
                    buf.push_str("    return 0\n");
                }
                buf.push_str("}\n\n");
                if ctx.uses_fs_helper {
                    needs_fs_helper = true;
                }
                if ctx.uses_parse_int_helper {
                    needs_parse_int_helper = true;
                }
                out.push_str(buf);
                cur_fn = None;
            }
        }
    }

    let mut helpers = String::new();
    if needs_fs_helper {
        helpers.push_str("fn __axoning_read_text(fs: FsReadCap, path: Str) -> Str {\n    match fs.read_text(path) {\n        Ok(content) => { return content },\n        Err(_e) => { return \"\" },\n    }\n}\n\n");
    }
    if needs_parse_int_helper {
        helpers.push_str("fn __axoning_parse_int(s: Str) -> Int {\n    match s.parse_int() {\n        Some(n) => { return n },\n        None => { return 0 },\n    }\n}\n\n");
    }
    if !helpers.is_empty() {
        if let Some(pos) = out.find("\n\n") {
            out.insert_str(pos + 2, &helpers);
        } else {
            out.insert_str(0, &helpers);
        }
    }

    out
}

fn parse_c_structs(src: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out = Vec::new();
    let mut cur: Option<(String, Vec<(String, String)>)> = None;
    for raw in src.lines() {
        let t = raw.trim();
        if cur.is_none() {
            if let Some(rest) = t.strip_prefix("typedef struct").or_else(|| t.strip_prefix("struct ")) {
                let name = rest.split('{').next().unwrap_or("").trim().to_string();
                if t.contains('{') {
                    cur = Some((name, Vec::new()));
                }
            }
        } else if let Some((ref mut name, ref mut fields)) = cur {
            if let Some(rest) = t.strip_prefix('}') {
                let alias = rest.trim().trim_end_matches(';').trim();
                let final_name = if !alias.is_empty() { alias.to_string() } else { name.clone() };
                if !final_name.is_empty() {
                    out.push((final_name, fields.clone()));
                }
                cur = None;
            } else if let Some(clean) = t.strip_suffix(';') {
                let parts: Vec<&str> = clean.split_whitespace().collect();
                if parts.len() >= 2 {
                    let fname = parts[parts.len() - 1].trim_start_matches('*').to_string();
                    let fty = map_type(parts[parts.len() - 2]);
                    fields.push((fname, fty));
                }
            }
        }
    }
    out
}

fn parse_c_like_header(
    line: &str,
    lang: SourceLang,
) -> Option<(String, Vec<(String, String)>, String, bool)> {
    if !line.contains('(') || !line.contains(')') || !line.contains('{') {
        return None;
    }
    if line.starts_with("if")
        || line.starts_with("for")
        || line.starts_with("while")
        || line.starts_with("else")
        || line.starts_with("return")
        || line.starts_with("switch")
    {
        return None;
    }
    let header = line.split('{').next()?.trim();
    let paren = header.find('(')?;
    let close_p = header.find(')')?;
    let param_str = &header[paren + 1..close_p];

    let (name, ret_ty) = if lang == SourceLang::JsTs {
        let rest = header
            .strip_prefix("export function ")
            .or_else(|| header.strip_prefix("function "))?;
        let n = rest.split('(').next()?.trim().to_string();
        let rt = if let Some(ci) = header[close_p..].find(':') {
            map_type(&header[close_p + ci + 1..])
        } else {
            "Int".to_string()
        };
        (n, rt)
    } else {
        let before = header[..paren].trim();
        let words: Vec<&str> = before.split_whitespace().collect();
        if words.len() < 2 {
            return None;
        }
        let n = words.last()?.trim_start_matches('*').to_string();
        let rt = map_type(words[words.len() - 2]);
        (n, rt)
    };

    let is_main = name == "main";
    let mut params = Vec::new();
    for p in param_str.split(',') {
        let p = p.trim();
        if p.is_empty() || p == "void" {
            continue;
        }
        if is_main && (p.contains("argc") || p.contains("argv") || p.contains("String[]")) {
            continue;
        }
        if lang == SourceLang::JsTs {
            if let Some((pn, pt)) = p.split_once(':') {
                params.push((pn.trim().to_string(), map_type(pt)));
            } else {
                params.push((p.to_string(), "Int".to_string()));
            }
        } else {
            let pw: Vec<&str> = p.split_whitespace().collect();
            if pw.len() >= 2 {
                let is_c_str = pw[pw.len() - 1].starts_with('*')
                    && (pw[pw.len() - 2] == "char" || pw.contains(&"char"));
                let ty = if is_c_str {
                    "Str".to_string()
                } else {
                    map_type(pw[pw.len() - 2])
                };
                params.push((pw[pw.len() - 1].trim_start_matches('*').to_string(), ty));
            }
        }
    }

    Some((name, params, if is_main { "Int".to_string() } else { ret_ty }, is_main))
}

fn translate_c_like_line(
    line: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let t = line.trim().trim_end_matches(';').trim();
    if t.is_empty() {
        return String::new();
    }
    if t == "}" || t == "{" {
        return t.to_string();
    }
    if t.starts_with("} else if") || t.starts_with("} else") {
        let mut s = t.replace("else if (", "else if ").replace(") {", " {");
        s = translate_expr(&s, ctx, global_fn_caps);
        return s;
    }
    if let Some(rest) = t.strip_prefix("if (") {
        if let Some((cond, after)) = rest.split_once(") {") {
            let _ = after;
            return format!("if {} {{", translate_expr(cond, ctx, global_fn_caps));
        }
    }
    if let Some(rest) = t.strip_prefix("while (") {
        if let Some((cond, _)) = rest.split_once(") {") {
            return format!("while {} {{", translate_expr(cond, ctx, global_fn_caps));
        }
    }
    if let Some(rest) = t.strip_prefix("for (") {
        if let Some((header, _)) = rest.split_once(") {") {
            let parts: Vec<&str> = header.split(';').map(|p| p.trim()).collect();
            if parts.len() == 3 {
                let init = parts[0]
                    .trim_start_matches("let ")
                    .trim_start_matches("var ")
                    .trim_start_matches("int ");
                if let Some((var, start)) = init.split_once('=') {
                    let var = var.split(':').next().unwrap_or(var).trim();
                    let start = start.trim();
                    let bound = parts[1]
                        .split('<')
                        .nth(1)
                        .map(|s| s.trim())
                        .unwrap_or("0");
                    ctx.seen_vars.insert(var.to_string());
                    return format!(
                        "for {var} in {}..{} {{",
                        translate_expr(start, ctx, global_fn_caps),
                        translate_expr(bound, ctx, global_fn_caps)
                    );
                }
            }
        }
    }

    // Handle C `printf("fmt %d\n", arg)` / `printf("lit\n")`
    if let Some(arg) = extract_call_arg(t, "printf(") {
        let out_e = if ctx.is_main { "sys.out" } else { "out" };
        let args = split_top_level_args(&arg);
        if args.len() == 1 {
            let lit = args[0].trim().replace("\\n\"", "\"");
            return format!("{out_e}.println({lit})");
        } else if args.len() >= 2 {
            let fmt = args[0].trim().trim_matches('"').replace("\\n", "");
            let mut rendered = String::new();
            let mut ai = 1usize;
            let mut rest = fmt.as_str();
            let mut pieces = Vec::new();
            while let Some(pos) = rest.find('%') {
                if pos > 0 {
                    pieces.push(format!("\"{}\"", &rest[..pos]));
                }
                let spec = rest.as_bytes().get(pos + 1).copied().unwrap_or(b'd') as char;
                if ai < args.len() {
                    let expr = translate_expr(args[ai].trim(), ctx, global_fn_caps);
                    if spec == 's' {
                        pieces.push(expr);
                    } else {
                        pieces.push(format!("({expr}).to_str()"));
                    }
                    ai += 1;
                }
                rest = &rest[(pos + 2).min(rest.len())..];
            }
            if !rest.is_empty() {
                pieces.push(format!("\"{rest}\""));
            }
            if !pieces.is_empty() {
                rendered = pieces.join(" + ");
            }
            return format!("{out_e}.println({rendered})");
        }
    }

    // Convert `const`/`let`/`var`/`int`/`long`/`double` declarations
    let mut cleaned = t.to_string();
    let mut is_decl = false;
    let mut is_mut = false;
    for (kw, mut_flag) in [
        ("const ", false),
        ("let ", true),
        ("var ", true),
        ("int ", true),
        ("long ", true),
        ("double ", true),
        ("float ", true),
        ("String ", true),
        ("boolean ", true),
    ] {
        if let Some(r) = cleaned.strip_prefix(kw) {
            cleaned = r.to_string();
            is_decl = true;
            is_mut = mut_flag;
            break;
        }
    }
    if is_decl {
        if let Some((lhs, rhs)) = cleaned.split_once('=') {
            let vname = lhs.split(':').next().unwrap_or(lhs).trim();
            let rhs_t = translate_expr(rhs.trim(), ctx, global_fn_caps);
            ctx.seen_vars.insert(vname.to_string());
            let kw = if is_mut { "var" } else { "let" };
            return format!("{kw} {vname} = {rhs_t}");
        }
    }

    translate_stmt(&cleaned, ctx, global_fn_caps)
}

fn translate_stmt(
    line: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let t = line.trim();
    if t.is_empty() {
        return String::new();
    }

    // `print(...)` / `console.log(...)` / `System.out.println(...)`
    for pfx in ["print(", "console.log(", "System.out.println("] {
        if let Some(arg) = extract_call_arg(t, pfx) {
            let out_e = if ctx.is_main { "sys.out" } else { "out" };
            let args = split_top_level_args(&arg);
            if args.len() > 1 {
                let parts: Vec<String> = args
                    .iter()
                    .map(|a| {
                        let e = translate_expr(a.trim(), ctx, global_fn_caps);
                        if e.starts_with('"') { e } else { format!("({e}).to_str()") }
                    })
                    .collect();
                return format!("{out_e}.println({})", parts.join(" + \" \" + "));
            }
            let inner = translate_expr(&arg, ctx, global_fn_caps);
            return format!("{out_e}.println({inner})");
        }
    }

    if let Some(rest) = t.strip_prefix("return ") {
        let e = translate_expr(rest.trim(), ctx, global_fn_caps);
        return format!("return {e}");
    }
    if t == "return" {
        return "return".to_string();
    }

    // Compound assignment `x += expr`
    for op in ["+=", "-=", "*=", "/="] {
        if let Some((lhs, rhs)) = t.split_once(op) {
            let lt = lhs.trim();
            if lt.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                let rt = translate_expr(rhs.trim(), ctx, global_fn_caps);
                return format!("{lt} {op} {rt}");
            }
        }
    }

    // `x++` / `x--`
    if let Some(v) = t.strip_suffix("++") {
        let vt = v.trim();
        return format!("{vt} += 1");
    }
    if let Some(v) = t.strip_suffix("--") {
        let vt = v.trim();
        return format!("{vt} -= 1");
    }

    // Assignment `name = expr`
    if let Some((lhs, rhs)) = t.split_once('=') {
        let lt = lhs.trim();
        let rt = rhs.trim();
        if !lt.is_empty()
            && !lt.ends_with(['!', '<', '>', '='])
            && !rt.starts_with('=')
            && lt.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            let rhs_t = translate_expr(rt, ctx, global_fn_caps);
            if ctx.seen_vars.insert(lt.to_string()) {
                return format!("var {lt} = {rhs_t}");
            } else {
                return format!("{lt} = {rhs_t}");
            }
        }
    }

    translate_expr(t, ctx, global_fn_caps)
}

// ---------- Go multi-file converter ----------

fn map_go_type(ty: &str) -> String {
    let t = ty.trim();
    if let Some(elem) = t.strip_prefix("[]") {
        return format!("List[{}]", map_go_type(elem));
    }
    if let Some(rest) = t.strip_prefix("map[") {
        if let Some((k, v)) = rest.split_once(']') {
            return format!("Map[{}, {}]", map_go_type(k), map_go_type(v));
        }
    }
    let t = t.trim_start_matches('*');
    match t {
        "int" | "int64" | "int32" | "uint" | "uint64" | "uint32" | "rune" | "byte" => "Int".to_string(),
        "float64" | "float32" => "f64".to_string(),
        "string" => "Str".to_string(),
        "bool" => "Bool".to_string(),
        "" => "Void".to_string(),
        other => other.to_string(),
    }
}

fn parse_go_params(raw: &str) -> Vec<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let groups = split_top_level_args(trimmed);
    let mut parsed: Vec<(Vec<String>, Option<String>)> = Vec::new();
    for g in groups {
        let g = g.trim();
        if g.is_empty() {
            continue;
        }
        // Check if group has both name and type (e.g. `a int`, `vals []int`, `m map[string]int`)
        if let Some(sp) = g.find(|c: char| c.is_ascii_whitespace()) {
            let name = g[..sp].trim().to_string();
            let ty = g[sp..].trim().to_string();
            parsed.push((vec![name], Some(ty)));
        } else {
            // Grouped parameter sharing type with a following param: `a, b int`
            parsed.push((vec![g.to_string()], None));
        }
    }
    // Back-fill types for grouped parameters (`a, b int` -> `a: Int, b: Int`).
    let mut last_ty = "Int".to_string();
    for i in (0..parsed.len()).rev() {
        if let Some(ref ty) = parsed[i].1 {
            last_ty = ty.clone();
        } else {
            parsed[i].1 = Some(last_ty.clone());
        }
    }
    let mut out = Vec::new();
    for (names, ty_opt) in parsed {
        let ax_ty = map_go_type(ty_opt.as_deref().unwrap_or("int"));
        for n in names {
            out.push((n, ax_ty.clone()));
        }
    }
    out
}

fn convert_go_file(
    fa: &FileAudit,
    src: &str,
    cur_out_file: &str,
    file_imports: &[String],
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    include_bridge: bool,
) -> String {
    let mut out = build_imports_header(fa, cur_out_file, file_imports, include_bridge);
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0usize;
    let mut in_import_block = false;
    let mut ctx: Option<FnCtx> = None;
    let mut brace_depth = 0i32;

    while i < lines.len() {
        let raw = lines[i];
        let t = raw.trim();
        i += 1;

        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        if in_import_block {
            if t.contains(')') {
                in_import_block = false;
            }
            continue;
        }
        if ctx.is_none() {
            if t.starts_with("package ") {
                continue;
            }
            if t.starts_with("import (") {
                in_import_block = true;
                continue;
            }
            if t.starts_with("import ") {
                continue;
            }
            // `type Name struct { ... }`
            if let Some(rest) = t.strip_prefix("type ") {
                if let Some((sname, after)) = rest.split_once(" struct") {
                    let sname = sname.trim();
                    if after.trim_start().starts_with('{') {
                        let _ = writeln!(out, "struct {sname} {{");
                        let mut sd = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                        while sd > 0 && i < lines.len() {
                            let ft = lines[i].trim();
                            i += 1;
                            sd += (ft.matches('{').count() as i32) - (ft.matches('}').count() as i32);
                            if ft.is_empty() || ft.starts_with("//") || ft == "}" {
                                continue;
                            }
                            if let Some(sp) = ft.find(|c: char| c.is_ascii_whitespace()) {
                                let fname = ft[..sp].trim();
                                let fty = map_go_type(ft[sp..].trim());
                                let _ = writeln!(out, "    {fname}: {fty},");
                            }
                        }
                        out.push_str("}\n\n");
                        continue;
                    }
                }
            }
            // Function or method: `func (s Series) Adjusted(delta int) int {` or `func SumSlice(vals []int) int {`
            if let Some(rest) = t.strip_prefix("func ") {
                let (owner, recv_name, sig_rest) = if let Some(after_lp) = rest.strip_prefix('(') {
                    if let Some(rp) = after_lp.find(')') {
                        let recv = after_lp[..rp].trim();
                        let parts: Vec<&str> = recv.split_whitespace().collect();
                        let rn = parts.first().copied().unwrap_or("self").to_string();
                        let ot = parts.last().copied().unwrap_or("").trim_start_matches('*').to_string();
                        (Some(ot), Some(rn), after_lp[rp + 1..].trim())
                    } else {
                        (None, None, rest)
                    }
                } else {
                    (None, None, rest)
                };
                if let Some(lp) = sig_rest.find('(') {
                    let fname = sig_rest[..lp].trim();
                    let is_main = fname == "main" && owner.is_none();
                    if let Some(rp_rel) = find_matching_paren(sig_rest, lp) {
                        let params_raw = &sig_rest[lp + 1..rp_rel];
                        let after_params = sig_rest[rp_rel + 1..]
                            .split('{')
                            .next()
                            .unwrap_or("")
                            .trim();
                        let ret_ty = if is_main {
                            "Int".to_string()
                        } else if after_params.is_empty() {
                            "Void".to_string()
                        } else {
                            map_go_type(after_params.trim_matches(['(', ')']))
                        };
                        let mut params: Vec<String> = Vec::new();
                        let mut seen_vars = BTreeSet::new();
                        if is_main {
                            params.push("sys: SysCaps".to_string());
                        } else {
                            if owner.is_some() {
                                params.push("self".to_string());
                                if let Some(ref rn) = recv_name {
                                    seen_vars.insert(rn.clone());
                                }
                            }
                            if let Some(caps) = global_fn_caps.get(fname) {
                                for c in caps {
                                    let pn = cap_param_name(c);
                                    params.push(format!("{pn}: {c}"));
                                }
                            }
                            for (pn, pt) in parse_go_params(params_raw) {
                                seen_vars.insert(pn.clone());
                                params.push(format!("{pn}: {pt}"));
                            }
                        }
                        let pub_pfx = if is_main { "pub " } else { "" };
                        let full_name = if let Some(ref o) = owner {
                            format!("{o}.{fname}")
                        } else {
                            fname.to_string()
                        };
                        let _ = writeln!(out, "{pub_pfx}fn {full_name}({}) -> {ret_ty} {{", params.join(", "));
                        ctx = Some(FnCtx {
                            is_main,
                            seen_vars,
                            uses_fs_helper: false,
                            uses_regex_helper: false,
                            uses_parse_int_helper: false,
                            known_structs: known_structs.clone(),
                        });
                        // Store receiver alias mapping inside recv_name substitution if needed.
                        if let Some(ref rn) = recv_name {
                            if rn != "self" {
                                // Track via a synthetic marker in seen_vars? Handled below via line replacement.
                                let _ = rn;
                            }
                        }
                        brace_depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                        // Remember receiver name for Go method body rewriting.
                        if let Some(ref rn) = recv_name {
                            if rn != "self" {
                                if let Some(ref mut c) = ctx {
                                    c.seen_vars.insert(format!("__go_recv__:{rn}"));
                                }
                            }
                        }
                        continue;
                    }
                }
            }
            continue;
        }

        // Inside Go function body.
        let c = ctx.as_mut().unwrap();
        let recv_alias = c
            .seen_vars
            .iter()
            .find_map(|v| v.strip_prefix("__go_recv__:").map(|s| s.to_string()));
        let mut line = t.to_string();
        if let Some(ref rn) = recv_alias {
            line = replace_word(&line, rn, "self");
        }
        let open_c = line.matches('{').count() as i32;
        let close_c = line.matches('}').count() as i32;
        let new_depth = brace_depth + open_c - close_c;

        if line == "}" {
            brace_depth = new_depth;
            if brace_depth <= 0 {
                if c.is_main {
                    out.push_str("    return 0\n");
                }
                out.push_str("}\n\n");
                ctx = None;
                brace_depth = 0;
            } else {
                push_indent(&mut out, brace_depth as usize);
                out.push_str("}\n");
            }
            continue;
        }

        let stmt_indent = brace_depth.max(1) as usize;
        let translated = translate_go_stmt(&line, c, global_fn_caps);
        push_indent(&mut out, stmt_indent);
        out.push_str(&translated);
        out.push('\n');
        brace_depth = new_depth;
    }

    out
}

fn translate_go_stmt(
    t: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let line = t.trim().trim_end_matches(';');
    if let Some(rest) = line.strip_prefix("return ") {
        return format!("return {}", translate_go_expr(rest, ctx, global_fn_caps));
    }
    if line == "return" {
        return "return".to_string();
    }
    // `for _, v := range xs {`
    if let Some(rest) = line.strip_prefix("for ") {
        if let Some((lhs, rhs)) = rest.split_once(" range ") {
            let var = lhs
                .split(',')
                .last()
                .unwrap_or("item")
                .trim()
                .trim_end_matches(":=")
                .trim();
            let iter = rhs.trim_end_matches('{').trim();
            let iter_t = translate_go_expr(iter, ctx, global_fn_caps);
            return format!("for {var} in {iter_t} {{");
        }
        let cond = rest.trim_end_matches('{').trim();
        let cond_t = translate_go_expr(cond, ctx, global_fn_caps);
        return format!("while {cond_t} {{");
    }
    if let Some(rest) = line.strip_prefix("if ") {
        let cond = rest.trim_end_matches('{').trim();
        let cond_t = translate_go_expr(cond, ctx, global_fn_caps);
        return format!("if {cond_t} {{");
    }
    if line.starts_with("} else") {
        let rest = line.trim_end_matches('{').trim();
        return format!("{rest} {{");
    }
    // Short var declaration: `x := expr`
    if let Some((lhs, rhs)) = line.split_once(":=") {
        let name = lhs.trim();
        let rhs_t = translate_go_expr(rhs.trim(), ctx, global_fn_caps);
        ctx.seen_vars.insert(name.to_string());
        return format!("var {name} = {rhs_t}");
    }
    for op in ["+=", "-=", "*=", "/="] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            return format!(
                "{} {op} {}",
                lhs.trim(),
                translate_go_expr(rhs.trim(), ctx, global_fn_caps)
            );
        }
    }
    if let Some(pos) = find_outside_strings(line, " = ") {
        let lhs = line[..pos].trim();
        let rhs = line[pos + 3..].trim();
        return format!("{lhs} = {}", translate_go_expr(rhs, ctx, global_fn_caps));
    }
    translate_go_expr(line, ctx, global_fn_caps)
}

fn translate_go_expr(
    expr: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let mut s = expr.trim().to_string();
    // Slice literal: `[]int{4, 8, 15}` -> `[4, 8, 15]`
    if let Some(brace) = s.find('{') {
        let prefix = s[..brace].trim();
        if prefix.starts_with("[]") && s.ends_with('}') {
            let inner = s[brace + 1..s.len() - 1].trim();
            return format!("[{inner}]");
        }
    }
    // Go struct literal: `Series{Label: "cpu", Base: 100}` -> `Series { Label: "cpu", Base: 100 }`
    if let Some(brace) = find_outside_strings(&s, "{") {
        let name = s[..brace].trim();
        if ctx.known_structs.contains(name) && s.ends_with('}') {
            let inner = s[brace + 1..s.len() - 1].trim();
            return format!("{name} {{ {inner} }}");
        }
    }
    let out_cap = if ctx.is_main { "sys.out" } else { "out" };
    s = replace_outside_strings(&s, "fmt.Println(", &format!("{out_cap}.println("), false);
    s = replace_outside_strings(&s, "fmt.Print(", &format!("{out_cap}.print("), false);
    s = rewrite_unary_call_to_method(&s, "strings.ToUpper(", ".to_upper()");
    s = rewrite_unary_call_to_method(&s, "strings.ToLower(", ".to_lower()");
    s = rewrite_unary_call_to_method(&s, "strings.TrimSpace(", ".trim()");
    s = rewrite_unary_call_to_method(&s, "len(", ".len()");
    s = inject_cap_args(&s, ctx, global_fn_caps);
    s
}

// ---------- Rust multi-file converter ----------

fn map_rust_type(ty: &str) -> String {
    let t = ty.trim().trim_start_matches('&').trim();
    if let Some(inner) = t.strip_prefix("Vec<").and_then(|x| x.strip_suffix('>')) {
        return format!("List[{}]", map_rust_type(inner));
    }
    if let Some(inner) = t.strip_prefix("Option<").and_then(|x| x.strip_suffix('>')) {
        return format!("Opt[{}]", map_rust_type(inner));
    }
    if let Some(inner) = t.strip_prefix("HashMap<").and_then(|x| x.strip_suffix('>')) {
        let parts = split_top_level_args(inner);
        if parts.len() == 2 {
            return format!("Map[{}, {}]", map_rust_type(&parts[0]), map_rust_type(&parts[1]));
        }
    }
    match t {
        "i64" | "i32" | "isize" | "usize" | "u64" | "u32" | "u8" => "Int".to_string(),
        "f64" | "f32" => "f64".to_string(),
        "String" | "str" => "Str".to_string(),
        "bool" => "Bool".to_string(),
        "()" | "" => "Void".to_string(),
        other => other.to_string(),
    }
}

fn parse_rust_params(raw: &str) -> (bool, Vec<(String, String)>) {
    let mut has_self = false;
    let mut out = Vec::new();
    for part in split_top_level_args(raw) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if matches!(p, "self" | "&self" | "&mut self" | "mut self") {
            has_self = true;
            continue;
        }
        if let Some((name, ty)) = p.split_once(':') {
            let clean_name = name.trim().trim_start_matches("mut ").trim().to_string();
            out.push((clean_name, map_rust_type(ty)));
        }
    }
    (has_self, out)
}

fn convert_rust_file(
    fa: &FileAudit,
    src: &str,
    cur_out_file: &str,
    file_imports: &[String],
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    include_bridge: bool,
) -> String {
    let mut out = build_imports_header(fa, cur_out_file, file_imports, include_bridge);
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0usize;
    let mut cur_owner: Option<String> = None;
    let mut impl_depth = 0i32;

    while i < lines.len() {
        let raw = lines[i];
        let t = raw.trim();
        i += 1;
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        let clean = t.strip_prefix("pub ").unwrap_or(t).trim();
        if clean.starts_with("mod ") || clean.starts_with("use ") {
            continue;
        }
        // `struct Name { ... }`
        if let Some(rest) = clean.strip_prefix("struct ") {
            let sname = rest
                .split(['{', ' ', '<'])
                .next()
                .unwrap_or("")
                .trim();
            if !sname.is_empty() && clean.contains('{') {
                let _ = writeln!(out, "struct {sname} {{");
                let mut sd = (clean.matches('{').count() as i32) - (clean.matches('}').count() as i32);
                while sd > 0 && i < lines.len() {
                    let ft = lines[i].trim();
                    i += 1;
                    sd += (ft.matches('{').count() as i32) - (ft.matches('}').count() as i32);
                    if ft.is_empty() || ft.starts_with("//") || ft == "}" {
                        continue;
                    }
                    let fc = ft.strip_prefix("pub ").unwrap_or(ft).trim().trim_end_matches(',');
                    if let Some((fnm, fty)) = fc.split_once(':') {
                        let _ = writeln!(out, "    {}: {},", fnm.trim(), map_rust_type(fty));
                    }
                }
                out.push_str("}\n\n");
                continue;
            }
        }
        // `impl Name {`
        if let Some(rest) = clean.strip_prefix("impl ") {
            let oname = rest
                .split(['{', ' ', '<'])
                .next()
                .unwrap_or("")
                .trim();
            if !oname.is_empty() {
                cur_owner = Some(oname.to_string());
                impl_depth = (clean.matches('{').count() as i32) - (clean.matches('}').count() as i32);
                continue;
            }
        }
        if cur_owner.is_some() && clean == "}" && impl_depth <= 1 {
            cur_owner = None;
            impl_depth = 0;
            continue;
        }
        // Function or method: `fn name(params) -> Ret {`
        if let Some(rest) = clean.strip_prefix("fn ") {
            if let Some(lp) = rest.find('(') {
                let fname = rest[..lp].trim();
                let is_main = fname == "main" && cur_owner.is_none();
                if let Some(rp_rel) = find_matching_paren(rest, lp) {
                    let params_raw = &rest[lp + 1..rp_rel];
                    let after_params = rest[rp_rel + 1..].split('{').next().unwrap_or("").trim();
                    let ret_ty = if is_main {
                        "Int".to_string()
                    } else if let Some(rt) = after_params.strip_prefix("->") {
                        map_rust_type(rt.trim())
                    } else {
                        "Void".to_string()
                    };
                    let (has_self, typed_params) = parse_rust_params(params_raw);
                    let mut params: Vec<String> = Vec::new();
                    let mut seen_vars = BTreeSet::new();
                    if is_main {
                        params.push("sys: SysCaps".to_string());
                    } else {
                        if has_self {
                            params.push("self".to_string());
                        }
                        if let Some(caps) = global_fn_caps.get(fname) {
                            for c in caps {
                                params.push(format!("{}: {c}", cap_param_name(c)));
                            }
                        }
                        for (pn, pt) in typed_params {
                            seen_vars.insert(pn.clone());
                            params.push(format!("{pn}: {pt}"));
                        }
                    }
                    let mut ctx = FnCtx {
                        is_main,
                        seen_vars,
                        uses_fs_helper: false,
                        uses_regex_helper: false,
                        uses_parse_int_helper: false,
                        known_structs: known_structs.clone(),
                    };
                    // Collect body lines until matching `}`.
                    let mut fdepth = (clean.matches('{').count() as i32) - (clean.matches('}').count() as i32);
                    let mut body_lines: Vec<String> = Vec::new();
                    while fdepth > 0 && i < lines.len() {
                        let bl = lines[i].trim();
                        i += 1;
                        let delta = (bl.matches('{').count() as i32) - (bl.matches('}').count() as i32);
                        if fdepth + delta <= 0 && bl == "}" {
                            break;
                        }
                        fdepth += delta;
                        body_lines.push(bl.to_string());
                    }
                    let pub_pfx = if is_main { "pub " } else { "" };
                    let full_name = if let Some(ref o) = cur_owner {
                        format!("{o}.{fname}")
                    } else {
                        fname.to_string()
                    };
                    let _ = writeln!(out, "{pub_pfx}fn {full_name}({}) -> {ret_ty} {{", params.join(", "));
                    let last_idx = body_lines
                        .iter()
                        .rposition(|l| !l.is_empty() && !l.starts_with("//"));
                    let mut indent = 1usize;
                    for (bi, bl) in body_lines.iter().enumerate() {
                        if bl.is_empty() || bl.starts_with("//") {
                            continue;
                        }
                        if bl == "}" {
                            indent = indent.saturating_sub(1).max(1);
                            push_indent(&mut out, indent);
                            out.push_str("}\n");
                            continue;
                        }
                        let is_tail = !is_main
                            && ret_ty != "Void"
                            && last_idx == Some(bi)
                            && !bl.ends_with(';')
                            && !bl.starts_with("return ")
                            && !bl.starts_with("let ")
                            && !bl.starts_with("for ")
                            && !bl.starts_with("if ")
                            && !bl.starts_with("while ")
                            && !bl.ends_with('{');
                        let stmt = if is_tail {
                            format!("return {}", translate_rust_expr(bl, &mut ctx, global_fn_caps))
                        } else {
                            translate_rust_stmt(bl, &mut ctx, global_fn_caps)
                        };
                        push_indent(&mut out, indent);
                        out.push_str(&stmt);
                        out.push('\n');
                        if bl.ends_with('{') {
                            indent += 1;
                        }
                    }
                    if is_main {
                        out.push_str("    return 0\n");
                    }
                    out.push_str("}\n\n");
                    continue;
                }
            }
        }
        if cur_owner.is_some() {
            impl_depth += (clean.matches('{').count() as i32) - (clean.matches('}').count() as i32);
            if impl_depth <= 0 {
                cur_owner = None;
                impl_depth = 0;
            }
        }
    }

    out
}

fn translate_rust_stmt(
    t: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let line = t.trim().trim_end_matches(';');
    if let Some(rest) = line.strip_prefix("return ") {
        return format!("return {}", translate_rust_expr(rest, ctx, global_fn_caps));
    }
    if line.starts_with("println!(") || line.starts_with("print!(") || line.starts_with("eprintln!(") {
        return translate_rust_macro_print(line, ctx, global_fn_caps);
    }
    if let Some(rest) = line.strip_prefix("let mut ") {
        if let Some((lhs, rhs)) = rest.split_once('=') {
            let lhs = lhs.trim();
            let (name, ty_ann) = if let Some((n, ty)) = lhs.split_once(':') {
                (n.trim(), Some(map_rust_type(ty)))
            } else {
                (lhs, None)
            };
            ctx.seen_vars.insert(name.to_string());
            let rhs_t = translate_rust_expr(rhs.trim(), ctx, global_fn_caps);
            return if let Some(ty) = ty_ann {
                format!("var {name}: {ty} = {rhs_t}")
            } else {
                format!("var {name} = {rhs_t}")
            };
        }
    }
    if let Some(rest) = line.strip_prefix("let ") {
        if let Some((lhs, rhs)) = rest.split_once('=') {
            let lhs = lhs.trim();
            let (name, ty_ann) = if let Some((n, ty)) = lhs.split_once(':') {
                (n.trim(), Some(map_rust_type(ty)))
            } else {
                (lhs, None)
            };
            ctx.seen_vars.insert(name.to_string());
            let rhs_t = translate_rust_expr(rhs.trim(), ctx, global_fn_caps);
            return if let Some(ty) = ty_ann {
                format!("let {name}: {ty} = {rhs_t}")
            } else {
                format!("let {name} = {rhs_t}")
            };
        }
    }
    if let Some(rest) = line.strip_prefix("for ") {
        if let Some((var, after)) = rest.split_once(" in ") {
            let iter = after.trim_end_matches('{').trim().trim_start_matches('&');
            let iter_t = translate_rust_expr(iter, ctx, global_fn_caps);
            return format!("for {} in {iter_t} {{", var.trim());
        }
    }
    if let Some(rest) = line.strip_prefix("if ") {
        let cond = rest.trim_end_matches('{').trim();
        return format!("if {} {{", translate_rust_expr(cond, ctx, global_fn_caps));
    }
    if let Some(rest) = line.strip_prefix("while ") {
        let cond = rest.trim_end_matches('{').trim();
        return format!("while {} {{", translate_rust_expr(cond, ctx, global_fn_caps));
    }
    for op in ["+=", "-=", "*=", "/="] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            return format!(
                "{} {op} {}",
                lhs.trim(),
                translate_rust_expr(rhs.trim(), ctx, global_fn_caps)
            );
        }
    }
    translate_rust_expr(line, ctx, global_fn_caps)
}

fn translate_rust_macro_print(
    line: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let (pfx, cap, method) = if let Some(r) = line.strip_prefix("println!(") {
        (r, if ctx.is_main { "sys.out" } else { "out" }, "println")
    } else if let Some(r) = line.strip_prefix("print!(") {
        (r, if ctx.is_main { "sys.out" } else { "out" }, "print")
    } else if let Some(r) = line.strip_prefix("eprintln!(") {
        (r, if ctx.is_main { "sys.err" } else { "err" }, "println")
    } else {
        return line.to_string();
    };
    let inner = pfx.trim().strip_suffix(')').unwrap_or(pfx).trim();
    let args = split_top_level_args(inner);
    if args.is_empty() {
        return format!("{cap}.{method}(\"\")");
    }
    if args.len() == 1 {
        let a = translate_rust_expr(&args[0], ctx, global_fn_caps);
        return format!("{cap}.{method}({a})");
    }
    let fmt_str = args[0].trim();
    if fmt_str == "\"{}\"" && args.len() == 2 {
        let a = translate_rust_expr(&args[1], ctx, global_fn_caps);
        return format!("{cap}.{method}({a})");
    }
    // Expand `{}` placeholders into AXON f-string!
    if fmt_str.starts_with('"') && fmt_str.ends_with('"') {
        let mut body = fmt_str[1..fmt_str.len() - 1].to_string();
        for arg in &args[1..] {
            if let Some(pos) = body.find("{}") {
                let t_arg = translate_rust_expr(arg, ctx, global_fn_caps);
                body.replace_range(pos..pos + 2, &format!("{{{t_arg}}}"));
            }
        }
        return format!("{cap}.{method}(f\"{body}\")");
    }
    format!("{cap}.{method}({})", translate_rust_expr(&args[0], ctx, global_fn_caps))
}

fn translate_rust_expr(
    expr: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let mut s = expr.trim().to_string();
    s = replace_outside_strings(&s, ".to_uppercase()", ".to_upper()", false);
    s = replace_outside_strings(&s, ".to_lowercase()", ".to_lower()", false);
    s = replace_outside_strings(&s, ".to_string()", ".to_str()", false);
    s = replace_outside_strings(&s, "vec![", "[", false);
    // Replace `Type::method` -> `Type.method` for known structs, else strip `mod::` prefix.
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    let bytes = s.as_bytes();
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'&' {
            if bytes.get(i + 1) == Some(&b'&') {
                out.push_str("&&");
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            // Check preceding identifier
            let mut start = out.len();
            while start > 0 {
                let pb = out.as_bytes()[start - 1];
                if pb.is_ascii_alphanumeric() || pb == b'_' {
                    start -= 1;
                } else {
                    break;
                }
            }
            let ident = &out[start..];
            if ctx.known_structs.contains(ident) {
                out.push('.');
            } else {
                out.truncate(start);
            }
            i += 2;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    inject_cap_args(&out, ctx, global_fn_caps)
}

fn map_java_type(ty: &str) -> String {
    let t = ty.trim();
    if let Some(inner) = t.strip_suffix("[]") {
        return format!("List[{}]", map_java_type(inner));
    }
    match t {
        "int" | "long" | "short" | "byte" | "Integer" | "Long" => "Int".to_string(),
        "double" | "float" | "Double" | "Float" => "f64".to_string(),
        "boolean" | "Boolean" => "Bool".to_string(),
        "String" | "CharSequence" => "Str".to_string(),
        "void" | "Void" => "Void".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "Int".to_string(),
    }
}

fn strip_java_modifiers(line: &str) -> &str {
    let mut s = line.trim();
    loop {
        if let Some(r) = s
            .strip_prefix("public ")
            .or_else(|| s.strip_prefix("private "))
            .or_else(|| s.strip_prefix("protected "))
            .or_else(|| s.strip_prefix("static "))
            .or_else(|| s.strip_prefix("final "))
            .or_else(|| s.strip_prefix("abstract "))
        {
            s = r.trim();
        } else {
            break;
        }
    }
    s
}

fn parse_java_params(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for p in split_top_level_args(raw) {
        let p = strip_java_modifiers(p.trim());
        if p.is_empty() {
            continue;
        }
        let words: Vec<&str> = p.split_whitespace().collect();
        if words.len() >= 2 {
            let pname = words.last().unwrap().trim().to_string();
            let pty = map_java_type(&words[..words.len() - 1].join(" "));
            out.push((pname, pty));
        }
    }
    out
}

fn convert_java_file(
    fa: &FileAudit,
    src: &str,
    cur_out_file: &str,
    file_imports: &[String],
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    java_static_classes: &BTreeSet<String>,
    include_bridge: bool,
) -> String {
    let mut out = build_imports_header(fa, cur_out_file, file_imports, include_bridge);
    let lines: Vec<&str> = src.lines().collect();

    // First pass: detect class name and instance fields.
    let mut class_name = fa.module_name.clone();
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut class_depth = 0i32;
    let mut in_class = false;
    let mut in_member = false;
    let mut member_depth = 0i32;

    for raw in &lines {
        let t = raw.trim();
        if t.is_empty() || t.starts_with("//") || t.starts_with("package ") || t.starts_with("import ") {
            continue;
        }
        if !in_class {
            let s = strip_java_modifiers(t);
            if let Some(rest) = s.strip_prefix("class ") {
                let cn = rest.split(['{', ' ', '<']).next().unwrap_or("").trim();
                if !cn.is_empty() {
                    class_name = cn.to_string();
                }
                in_class = true;
                class_depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
            }
            continue;
        }
        let delta = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
        if in_member {
            member_depth += delta;
            class_depth += delta;
            if member_depth <= 0 {
                in_member = false;
            }
            continue;
        }
        if class_depth == 1 && !t.contains('(') && t.ends_with(';') && !t.contains("static ") {
            let s = strip_java_modifiers(t.trim_end_matches(';'));
            let decl = s.split('=').next().unwrap_or(s).trim();
            let words: Vec<&str> = decl.split_whitespace().collect();
            if words.len() >= 2 {
                let fname = words.last().unwrap().trim().to_string();
                let fty = map_java_type(&words[..words.len() - 1].join(" "));
                fields.push((fname, fty));
            }
        } else if class_depth == 1 && t.contains('(') && t.contains('{') {
            in_member = true;
            member_depth = delta;
        }
        class_depth += delta;
    }

    if !fields.is_empty() {
        let _ = writeln!(out, "struct {class_name} {{");
        for (fn_n, fty) in &fields {
            let _ = writeln!(out, "    {fn_n}: {fty},");
        }
        out.push_str("}\n\n");
    }

    // Second pass: emit constructors, instance methods, static helper methods, and main().
    let mut i = 0usize;
    in_class = false;
    class_depth = 0;

    while i < lines.len() {
        let t = lines[i].trim();
        i += 1;
        if t.is_empty() || t.starts_with("//") || t.starts_with("package ") || t.starts_with("import ") {
            continue;
        }
        if !in_class {
            let s = strip_java_modifiers(t);
            if s.starts_with("class ") {
                in_class = true;
                class_depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
            }
            continue;
        }
        let delta = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
        if class_depth == 1 && t == "}" {
            class_depth += delta;
            continue;
        }
        if class_depth == 1 && !t.contains('(') && t.ends_with(';') {
            class_depth += delta;
            continue;
        }
        if class_depth == 1 && t.contains('(') && t.contains('{') {
            let is_static = t.contains("static ");
            let stripped = strip_java_modifiers(t);
            let header = stripped.split('{').next().unwrap_or(stripped).trim();
            let Some(lp) = header.find('(') else {
                class_depth += delta;
                continue;
            };
            let Some(rp) = find_matching_paren(header, lp) else {
                class_depth += delta;
                continue;
            };
            let before = header[..lp].trim();
            let params_raw = &header[lp + 1..rp];
            let words: Vec<&str> = before.split_whitespace().collect();

            // Collect method body lines.
            let mut body_lines: Vec<&str> = Vec::new();
            let mut md = delta;
            while md > 0 && i < lines.len() {
                let bl = lines[i];
                i += 1;
                let bd = (bl.matches('{').count() as i32) - (bl.matches('}').count() as i32);
                md += bd;
                if md == 0 && bl.trim() == "}" {
                    break;
                }
                body_lines.push(bl);
            }

            let params = parse_java_params(params_raw);
            let is_ctor = words.len() == 1 && words[0] == class_name;
            if is_ctor {
                let p_str: Vec<String> = params.iter().map(|(n, ty)| format!("{n}: {ty}")).collect();
                let _ = writeln!(out, "fn {class_name}.new({}) -> {class_name} {{", p_str.join(", "));
                let mut assigns: Vec<(String, String)> = Vec::new();
                let mut ctx = FnCtx {
                    is_main: false,
                    seen_vars: params.iter().map(|(n, _)| n.clone()).collect(),
                    uses_fs_helper: false,
                    uses_regex_helper: false,
                    uses_parse_int_helper: false,
                    known_structs: known_structs.clone(),
                };
                for bl in body_lines {
                    let bt = bl.trim().trim_end_matches(';');
                    if let Some(rest) = bt.strip_prefix("this.") {
                        if let Some((f, v)) = rest.split_once('=') {
                            let tv = translate_java_expr(v.trim(), &mut ctx, global_fn_caps, java_static_classes);
                            assigns.push((f.trim().to_string(), tv));
                        }
                    }
                }
                let fld_inits: Vec<String> = assigns.iter().map(|(f, v)| format!("{f}: {v}")).collect();
                let _ = writeln!(out, "    return {class_name} {{ {} }}", fld_inits.join(", "));
                out.push_str("}\n\n");
                continue;
            }

            if words.len() >= 2 {
                let fname = words.last().unwrap().trim();
                let ret_raw = words[..words.len() - 1].join(" ");
                let ret_ty = map_java_type(&ret_raw);
                let is_main = is_static && fname == "main";
                let mut ctx = FnCtx {
                    is_main,
                    seen_vars: params.iter().map(|(n, _)| n.clone()).collect(),
                    uses_fs_helper: false,
                    uses_regex_helper: false,
                    uses_parse_int_helper: false,
                    known_structs: known_structs.clone(),
                };
                if is_main {
                    out.push_str("pub fn main(sys: SysCaps) -> Int {\n");
                } else if !is_static && !fields.is_empty() {
                    let mut ps = vec!["self".to_string()];
                    for (n, ty) in &params {
                        ps.push(format!("{n}: {ty}"));
                    }
                    let cap_ps = cap_param_list(global_fn_caps.get(&format!("{class_name}__{fname}")));
                    for cp in cap_ps {
                        ps.push(cp);
                    }
                    let ret_sig = if ret_ty == "Void" { String::new() } else { format!(" -> {ret_ty}") };
                    let _ = writeln!(out, "fn {class_name}.{fname}({}){ret_sig} {{", ps.join(", "));
                } else {
                    let mut ps: Vec<String> = params.iter().map(|(n, ty)| format!("{n}: {ty}")).collect();
                    let cap_ps = cap_param_list(global_fn_caps.get(fname));
                    for cp in cap_ps {
                        ps.push(cp);
                    }
                    let ret_sig = if ret_ty == "Void" { String::new() } else { format!(" -> {ret_ty}") };
                    let _ = writeln!(out, "fn {fname}({}){ret_sig} {{", ps.join(", "));
                }

                let mut indent = 1usize;
                let mut has_explicit_return = false;
                for bl in body_lines {
                    let bt = bl.trim();
                    if bt.is_empty() || bt.starts_with("//") {
                        continue;
                    }
                    if bt == "}" {
                        indent = indent.saturating_sub(1);
                        let _ = writeln!(out, "{}}}", "    ".repeat(indent));
                        continue;
                    }
                    if bt.starts_with("} else ") {
                        indent = indent.saturating_sub(1);
                        let _ = writeln!(out, "{}}} else {{", "    ".repeat(indent));
                        indent += 1;
                        continue;
                    }
                    let stmt = translate_java_stmt(bt, &mut ctx, global_fn_caps, java_static_classes);
                    if stmt.starts_with("return ") {
                        has_explicit_return = true;
                    }
                    let _ = writeln!(out, "{}{stmt}", "    ".repeat(indent));
                    if stmt.ends_with('{') {
                        indent += 1;
                    }
                }
                while indent > 1 {
                    indent -= 1;
                    let _ = writeln!(out, "{}}}", "    ".repeat(indent));
                }
                if is_main && !has_explicit_return {
                    out.push_str("    return 0\n");
                }
                out.push_str("}\n\n");
                continue;
            }
        }
        class_depth += delta;
    }
    out
}

fn cap_param_list(caps: Option<&Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(cs) = caps {
        for c in cs {
            match c.as_str() {
                "OutCap" => out.push("out: OutCap".to_string()),
                "ErrCap" => out.push("err: ErrCap".to_string()),
                "FsReadCap" => out.push("fs: FsReadCap".to_string()),
                "FsCap" => out.push("fs: FsCap".to_string()),
                "EnvCap" => out.push("env: EnvCap".to_string()),
                "ClockCap" => out.push("clock: ClockCap".to_string()),
                "InCap" => out.push("stdin: InCap".to_string()),
                "NetCap" => out.push("net: NetCap".to_string()),
                "FfiCap" => out.push("ffi: FfiCap".to_string()),
                _ => {}
            }
        }
    }
    out
}

fn translate_java_stmt(
    raw: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    java_static_classes: &BTreeSet<String>,
) -> String {
    let t = raw.trim().trim_end_matches(';').trim();
    if let Some(rest) = t.strip_prefix("return ") {
        let e = translate_java_expr(rest.trim(), ctx, global_fn_caps, java_static_classes);
        return format!("return {e}");
    }
    if t == "return" {
        return "return".to_string();
    }
    if t.starts_with("if ") || t.starts_with("if(") {
        let after = t.trim_start_matches("if").trim();
        let body = after.trim_end_matches('{').trim();
        let cond = body
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(body);
        let tc = translate_java_expr(cond, ctx, global_fn_caps, java_static_classes);
        return format!("if {tc} {{");
    }
    if t.starts_with("while ") || t.starts_with("while(") {
        let after = t.trim_start_matches("while").trim();
        let body = after.trim_end_matches('{').trim();
        let cond = body
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(body);
        let tc = translate_java_expr(cond, ctx, global_fn_caps, java_static_classes);
        return format!("while {tc} {{");
    }
    if t.starts_with("for ") || t.starts_with("for(") {
        if let Some(lp) = t.find('(') {
            if let Some(rp) = find_matching_paren(t, lp) {
                let hdr = t[lp + 1..rp].trim();
                // Enhanced for: `Order o : orders`
                if !hdr.contains(';') {
                    if let Some((lhs, rhs)) = hdr.split_once(':') {
                        let var_name = lhs.split_whitespace().last().unwrap_or("item");
                        let it = translate_java_expr(rhs.trim(), ctx, global_fn_caps, java_static_classes);
                        ctx.seen_vars.insert(var_name.to_string());
                        return format!("for {var_name} in {it} {{");
                    }
                }
                // Classic for: `int i = 0; i < n; i++`
                let parts: Vec<&str> = hdr.split(';').collect();
                if parts.len() == 3 {
                    let init = parts[0].trim();
                    let cond = parts[1].trim();
                    if let Some((lhs, start_s)) = init.split_once('=') {
                        let vname = lhs.split_whitespace().last().unwrap_or("i");
                        let start_e = translate_java_expr(start_s.trim(), ctx, global_fn_caps, java_static_classes);
                        let end_e = if let Some((_, rhs)) = cond.split_once('<') {
                            translate_java_expr(rhs.trim(), ctx, global_fn_caps, java_static_classes)
                        } else {
                            "0".to_string()
                        };
                        ctx.seen_vars.insert(vname.to_string());
                        return format!("for {vname} in {start_e}..{end_e} {{");
                    }
                }
            }
        }
    }
    // `System.out.println(...)` / `System.out.print(...)` / `System.err.println(...)`
    if t.starts_with("System.out.println(") || t.starts_with("System.out.print(") || t.starts_with("System.err.println(") {
        return translate_java_expr(t, ctx, global_fn_caps, java_static_classes);
    }
    // Typed variable declaration: `[final] Type name = expr`
    if let Some((lhs, rhs)) = split_top_level_assign(t) {
        let is_final = lhs.trim_start().starts_with("final ");
        let lhs_clean = strip_java_modifiers(lhs.trim());
        let words: Vec<&str> = lhs_clean.split_whitespace().collect();
        if words.len() >= 2 && !lhs_clean.contains('.') {
            let vname = words.last().unwrap().trim().to_string();
            let vty = map_java_type(&words[..words.len() - 1].join(" "));
            let mut val_raw = rhs.trim().to_string();
            if val_raw.starts_with('{') && val_raw.ends_with('}') && vty.starts_with("List[") {
                val_raw = format!("[{}]", &val_raw[1..val_raw.len() - 1]);
            }
            let val = translate_java_expr(&val_raw, ctx, global_fn_caps, java_static_classes);
            let kw = if is_final { "let" } else { "var" };
            ctx.seen_vars.insert(vname.clone());
            return format!("{kw} {vname}: {vty} = {val}");
        }
        let l_expr = translate_java_expr(lhs.trim(), ctx, global_fn_caps, java_static_classes);
        let r_expr = translate_java_expr(rhs.trim(), ctx, global_fn_caps, java_static_classes);
        return format!("{l_expr} = {r_expr}");
    }
    translate_java_expr(t, ctx, global_fn_caps, java_static_classes)
}

fn translate_java_expr(
    raw: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    java_static_classes: &BTreeSet<String>,
) -> String {
    let mut s = raw.trim().to_string();
    // `new Foo(a, b)` -> `Foo.new(a, b)`
    while let Some(pos) = find_outside_strings(&s, "new ") {
        let after = &s[pos + 4..];
        let name_end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let cname = &after[..name_end];
        if cname.is_empty() {
            break;
        }
        let rest = &after[name_end..];
        if rest.trim_start().starts_with('(') {
            s.replace_range(pos..pos + 4 + name_end, &format!("{cname}.new"));
        } else {
            break;
        }
    }
    // `String.valueOf(x)` -> `(x).to_str()`
    while let Some(pos) = find_outside_strings(&s, "String.valueOf(") {
        let lp = pos + "String.valueOf".len();
        if let Some(rp) = find_matching_paren(&s, lp) {
            let inner = s[lp + 1..rp].trim().to_string();
            let t_inner = translate_java_expr(&inner, ctx, global_fn_caps, java_static_classes);
            s.replace_range(pos..rp + 1, &format!("({t_inner}).to_str()"));
        } else {
            break;
        }
    }
    // `Integer.parseInt(x)` -> `str_to_int(x)`
    while let Some(pos) = find_outside_strings(&s, "Integer.parseInt(") {
        let lp = pos + "Integer.parseInt".len();
        if let Some(rp) = find_matching_paren(&s, lp) {
            let inner = s[lp + 1..rp].trim().to_string();
            let t_inner = translate_java_expr(&inner, ctx, global_fn_caps, java_static_classes);
            s.replace_range(pos..rp + 1, &format!("str_to_int({t_inner})"));
        } else {
            break;
        }
    }
    let out_cap = if ctx.is_main { "sys.out" } else { "out" };
    let err_cap = if ctx.is_main { "sys.err" } else { "err" };
    s = replace_outside_strings(&s, "System.out.println(", &format!("{out_cap}.println("), true);
    s = replace_outside_strings(&s, "System.out.print(", &format!("{out_cap}.print("), true);
    s = replace_outside_strings(&s, "System.err.println(", &format!("{err_cap}.println("), true);
    s = replace_word(&s, "this", "self");
    s = replace_outside_strings(&s, ".toUpperCase()", ".to_upper()", false);
    s = replace_outside_strings(&s, ".toLowerCase()", ".to_lower()", false);
    s = replace_outside_strings(&s, ".length()", ".len()", false);
    s = replace_outside_strings(&s, ".length", ".len()", false);
    // Strip static utility class qualifiers: `Pricing.finalTotal(` -> `finalTotal(`
    for sc in java_static_classes {
        let pat = format!("{sc}.");
        s = replace_outside_strings(&s, &pat, "", true);
    }
    inject_cap_args(&s, ctx, global_fn_caps)
}

fn split_top_level_assign(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    let mut in_str = false;
    let mut esc = false;
    let mut depth = 0i32;
    for i in 0..b.len() {
        let ch = b[i];
        if in_str {
            if esc {
                esc = false;
            } else if ch == b'\\' {
                esc = true;
            } else if ch == b'"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' if depth == 0 => {
                let prev = if i > 0 { b[i - 1] } else { 0 };
                let next = b.get(i + 1).copied().unwrap_or(0);
                if matches!(prev, b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/') || next == b'=' {
                    continue;
                }
                return Some((&s[..i], &s[i + 1..]));
            }
            _ => {}
        }
    }
    None
}

fn rewrite_py_prefix_slice(s: &str) -> String {
    let mut out = s.to_string();
    while let Some(pos) = find_outside_strings(&out, "[:") {
        let Some(end_rel) = out[pos + 2..].find(']') else {
            break;
        };
        let end_expr = out[pos + 2..pos + 2 + end_rel].trim().to_string();
        if end_expr.is_empty() || end_expr.contains(':') {
            break;
        }
        // Only rewrite when immediately preceded by an identifier (e.g. `digest[:16]`).
        let mut id_start = pos;
        while id_start > 0 {
            let c = out.as_bytes()[id_start - 1];
            if c.is_ascii_alphanumeric() || c == b'_' {
                id_start -= 1;
            } else {
                break;
            }
        }
        if id_start == pos {
            break;
        }
        out.replace_range(pos..pos + 2 + end_rel + 1, &format!(".slice(0, {end_expr})"));
    }
    out
}

fn rewrite_py_json_subscripts(s: &str, json_vars: &BTreeSet<String>) -> String {
    if json_vars.is_empty() {
        return s.to_string();
    }
    let mut out = s.to_string();
    for var in json_vars {
        let pat = format!("{var}[");
        let mut from = 0usize;
        while let Some(rel) = find_outside_strings(&out[from..], &pat) {
            let pos = from + rel;
            let prev_ok = pos == 0
                || !(out.as_bytes()[pos - 1].is_ascii_alphanumeric()
                    || out.as_bytes()[pos - 1] == b'_'
                    || out.as_bytes()[pos - 1] == b'.');
            if !prev_ok {
                from = pos + pat.len();
                continue;
            }
            let key_start = pos + pat.len();
            let Some(quote) = out.as_bytes().get(key_start).copied().filter(|&b| b == b'"' || b == b'\'') else {
                from = key_start;
                continue;
            };
            let after_q = &out[key_start + 1..];
            let Some(end_q) = after_q.find(quote as char) else {
                break;
            };
            if !after_q[end_q + 1..].starts_with(']') {
                from = key_start;
                continue;
            }
            let key = after_q[..end_q].to_string();
            let end_pos = key_start + 1 + end_q + 2;
            let repl = format!("match json_get({var}, \"{key}\") {{ Some(jv) => jv, None => \"\" }}");
            let repl_len = repl.len();
            out.replace_range(pos..end_pos, &repl);
            from = pos + repl_len;
        }
    }
    out
}

fn inject_cap_args(
    s: &str,
    ctx: &FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let mut out = s.to_string();
    for (fname, caps) in global_fn_caps {
        let pat = format!("{fname}(");
        let mut from = 0usize;
        while let Some(rel) = find_outside_strings(&out[from..], &pat) {
            let pos = from + rel;
            let prev_ok = pos == 0
                || !(out.as_bytes()[pos - 1].is_ascii_alphanumeric()
                    || out.as_bytes()[pos - 1] == b'_'
                    || out.as_bytes()[pos - 1] == b'.');
            if !prev_ok {
                from = pos + pat.len();
                continue;
            }
            let cap_args: Vec<&str> = caps
                .iter()
                .map(|c| {
                    if ctx.is_main {
                        match c.as_str() {
                            "OutCap" => "sys.out",
                            "ErrCap" => "sys.err",
                            "FsCap" | "FsReadCap" => "sys.fs",
                            "EnvCap" => "sys.env",
                            "ClockCap" => "sys.clock",
                            "InCap" => "sys.stdin",
                            "FfiCap" => "sys.ffi",
                            _ => "sys",
                        }
                    } else {
                        cap_param_name(c)
                    }
                })
                .collect();
            let ins_at = pos + pat.len();
            let has_args = out[ins_at..].trim_start().chars().next() != Some(')');
            let prefix = if has_args {
                format!("{}, ", cap_args.join(", "))
            } else {
                cap_args.join(", ")
            };
            out.insert_str(ins_at, &prefix);
            from = ins_at + prefix.len();
        }
    }
    out
}

fn replace_py_not(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_str: Option<u8> = None;
    let mut esc = false;
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == q {
                in_str = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"not") {
            let prev_ok = i == 0 || {
                let pc = s[..i].chars().next_back().unwrap();
                !(pc.is_alphanumeric() || pc == '_')
            };
            if prev_ok {
                let mut j = i + 3;
                if j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    out.push('!');
                    i = j;
                    continue;
                }
                if j < bytes.len() && bytes[j] == b'(' {
                    out.push('!');
                    i = j;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn normalize_py_strings(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // Python raw string `r"..."` or `r'...'` on word boundary
        if (b == b'r' || b == b'R')
            && i + 1 < bytes.len()
            && (bytes[i + 1] == b'"' || bytes[i + 1] == b'\'')
        {
            let prev_ok = i == 0 || {
                let pc = s[..i].chars().next_back().unwrap();
                !(pc.is_alphanumeric() || pc == '_')
            };
            if prev_ok {
                let q = bytes[i + 1];
                let mut j = i + 2;
                let mut closed = false;
                while j < bytes.len() {
                    if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        j += 2;
                        continue;
                    }
                    if bytes[j] == q {
                        closed = true;
                        break;
                    }
                    j += 1;
                }
                if closed {
                    out.push('"');
                    for ch in s[i + 2..j].chars() {
                        if ch == '\\' {
                            out.push_str("\\\\");
                        } else if ch == '"' {
                            out.push_str("\\\"");
                        } else {
                            out.push(ch);
                        }
                    }
                    out.push('"');
                    i = j + 1;
                    continue;
                }
            }
        }
        // Existing double-quoted string: copy verbatim
        if b == b'"' {
            out.push('"');
            i += 1;
            let mut esc = false;
            while i < bytes.len() {
                let ch = s[i..].chars().next().unwrap();
                out.push(ch);
                if esc {
                    esc = false;
                } else if bytes[i] == b'\\' {
                    esc = true;
                } else if bytes[i] == b'"' {
                    i += ch.len_utf8();
                    break;
                }
                i += ch.len_utf8();
            }
            continue;
        }
        // Single-quoted string `'...'` -> `"..."`
        if b == b'\'' {
            let mut j = i + 1;
            let mut closed = false;
            while j < bytes.len() {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'\'' {
                    closed = true;
                    break;
                }
                j += 1;
            }
            if closed {
                out.push('"');
                let inner = &s[i + 1..j];
                let mut k = 0usize;
                let ib = inner.as_bytes();
                while k < ib.len() {
                    if ib[k] == b'\\' && k + 1 < ib.len() && ib[k + 1] == b'\'' {
                        out.push('\'');
                        k += 2;
                    } else if ib[k] == b'"' {
                        out.push_str("\\\"");
                        k += 1;
                    } else {
                        let ch = inner[k..].chars().next().unwrap();
                        out.push(ch);
                        k += ch.len_utf8();
                    }
                }
                out.push('"');
                i = j + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn translate_expr(
    expr: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let mut s = normalize_py_strings(expr.trim());

    // Common literals & boolean ops (Python/JS -> AXON)
    s = replace_word(&s, "True", "true");
    s = replace_word(&s, "False", "false");
    s = replace_word(&s, "and", "&&");
    s = replace_word(&s, "or", "||");
    s = replace_py_not(&s);
    s = replace_outside_strings(&s, "===", "==", false);
    s = replace_outside_strings(&s, "!==", "!=", false);

    // `sys.argv[1:]` / `process.argv.slice(2)` -> `sys.args()`
    s = replace_outside_strings(&s, "sys.argv[1:]", "sys.args()", false);
    s = replace_outside_strings(&s, "process.argv.slice(2)", "sys.args()", false);

    // Stage 4 native stdlib rewrites (zero FFI bridge needed!)
    let stdin_cap = if ctx.is_main { "sys.stdin" } else { "stdin" };
    s = replace_outside_strings(&s, "sys.stdin.read()", &format!("{stdin_cap}.read_all()"), false);
    s = replace_outside_strings(&s, "sys.stdin.readline()", &format!("match {stdin_cap}.read_line() {{ Some(v) => v, None => \"\" }}"), false);

    // `hashlib.sha256(X.encode()).hexdigest()` -> `sha256_hex(X)`
    while let Some(pos) = find_outside_strings(&s, "hashlib.sha256(") {
        let lp = pos + "hashlib.sha256".len();
        if let Some(rp) = find_matching_paren(&s, lp) {
            let mut inner = s[lp + 1..rp].trim().to_string();
            if let Some(stripped) = inner.strip_suffix(".encode()") {
                inner = stripped.trim().to_string();
            }
            if inner.starts_with('(') && inner.ends_with(')') && find_matching_paren(&inner, 0) == Some(inner.len() - 1) {
                inner = inner[1..inner.len() - 1].trim().to_string();
            }
            let after = &s[rp + 1..];
            if let Some(rest_len) = after.strip_prefix(".hexdigest()").map(|_| ".hexdigest()".len()) {
                s.replace_range(pos..rp + 1 + rest_len, &format!("sha256_hex({inner})"));
            } else {
                break;
            }
        } else {
            break;
        }
    }

    // `base64.b64encode(X.encode()).decode()` -> `base64_encode(X)`
    while let Some(pos) = find_outside_strings(&s, "base64.b64encode(") {
        let lp = pos + "base64.b64encode".len();
        if let Some(rp) = find_matching_paren(&s, lp) {
            let mut inner = s[lp + 1..rp].trim().to_string();
            if let Some(stripped) = inner.strip_suffix(".encode()") {
                inner = stripped.trim().to_string();
            }
            if inner.starts_with('(') && inner.ends_with(')') && find_matching_paren(&inner, 0) == Some(inner.len() - 1) {
                inner = inner[1..inner.len() - 1].trim().to_string();
            }
            let after = &s[rp + 1..];
            let extra = if after.starts_with(".decode()") { ".decode()".len() } else { 0 };
            s.replace_range(pos..rp + 1 + extra, &format!("base64_encode({inner})"));
        } else {
            break;
        }
    }

    // `os.environ.get(key, default)` -> `match env.get(key) { Some(v) => v, None => default }`
    while let Some(pos) = find_outside_strings(&s, "os.environ.get(") {
        let lp = pos + "os.environ.get".len();
        if let Some(rp) = find_matching_paren(&s, lp) {
            let inner = s[lp + 1..rp].trim().to_string();
            let args = split_top_level_args(&inner);
            let env_cap = if ctx.is_main { "sys.env" } else { "env" };
            let key = args.first().map(|a| a.trim()).unwrap_or("\"\"");
            let def = args.get(1).map(|a| a.trim()).unwrap_or("\"\"");
            s.replace_range(pos..=rp, &format!("match {env_cap}.get({key}) {{ Some(v) => v, None => {def} }}"));
        } else {
            break;
        }
    }

    // `json.loads(x)` -> `x` (accessed via native `json_get`)
    while let Some(pos) = find_outside_strings(&s, "json.loads(") {
        let lp = pos + "json.loads".len();
        if let Some(rp) = find_matching_paren(&s, lp) {
            let inner = s[lp + 1..rp].trim().to_string();
            s.replace_range(pos..=rp, &inner);
        } else {
            break;
        }
    }

    // Simple Python prefix slice `ident[:n]` -> `ident.slice(0, n)`
    s = rewrite_py_prefix_slice(&s);

    // `open(path).read()` / `fs.readFileSync(path, ...)` -> `__axoning_read_text(fs, path)`
    while let Some(pos) = find_outside_strings(&s, "open(") {
        if let Some(end_read) = s[pos..].find(").read()") {
            let inner = &s[pos + 5..pos + end_read];
            let path = inner.split(',').next().unwrap_or(inner).trim();
            let fs_arg = if ctx.is_main { "sys.fs.read_only(\".\")" } else { "fs" };
            let repl = format!("__axoning_read_text({fs_arg}, {path})");
            s.replace_range(pos..pos + end_read + 8, &repl);
            ctx.uses_fs_helper = true;
        } else {
            break;
        }
    }
    while let Some(pos) = find_outside_strings(&s, "fs.readFileSync(") {
        if let Some(end_p) = find_matching_paren(&s, pos + 15) {
            let inner = &s[pos + 16..end_p];
            let path = inner.split(',').next().unwrap_or(inner).trim();
            let fs_arg = if ctx.is_main { "sys.fs.read_only(\".\")" } else { "fs" };
            let repl = format!("__axoning_read_text({fs_arg}, {path})");
            s.replace_range(pos..=end_p, &repl);
            ctx.uses_fs_helper = true;
        } else {
            break;
        }
    }

    // `re.search(pat, text)` / `re.match(pat, text)` -> `(ax_regex_match(pat, text) != 0)`
    for pat in ["re.search(", "re.match("] {
        while let Some(pos) = find_outside_strings(&s, pat) {
            if let Some(end_p) = find_matching_paren(&s, pos + pat.len() - 1) {
                let inner = &s[pos + pat.len()..end_p];
                let repl = format!("(ax_regex_match({inner}) != 0)");
                s.replace_range(pos..=end_p, &repl);
                ctx.uses_regex_helper = true;
            } else {
                break;
            }
        }
    }

    // Python/JS string & math helpers (skip string literals and comments!)
    s = replace_outside_strings(&s, ".strip()", ".trim()", false);
    s = replace_outside_strings(&s, ".upper()", ".to_upper()", false);
    s = replace_outside_strings(&s, ".lower()", ".to_lower()", false);
    s = replace_outside_strings(&s, ".toUpperCase()", ".to_upper()", false);
    s = replace_outside_strings(&s, ".toLowerCase()", ".to_lower()", false);
    s = replace_outside_strings(&s, ".length", ".len()", false);
    s = replace_outside_strings(&s, "math.sqrt(", "sqrt(", true);
    s = replace_outside_strings(&s, "Math.sqrt(", "sqrt(", true);
    s = replace_outside_strings(&s, "math.floor(", "floor(", true);
    s = replace_outside_strings(&s, "Math.floor(", "floor(", true);
    s = replace_outside_strings(&s, "math.ceil(", "ceil(", true);
    s = replace_outside_strings(&s, "Math.ceil(", "ceil(", true);

    // `len(x)` -> `x.len()`, `str(x)` -> `x.to_str()`, `String(x)` -> `x.to_str()`
    s = rewrite_unary_call_to_method(&s, "len(", ".len()");
    s = rewrite_unary_call_to_method(&s, "str(", ".to_str()");
    s = rewrite_unary_call_to_method(&s, "String(", ".to_str()");
    s = rewrite_int_cast(&s, ctx);

    // Rewrite constructor calls `ClassName(...)` -> `ClassName.new(...)`.
    for sname in &ctx.known_structs {
        let needle = format!("{sname}(");
        let new_needle = format!("{sname}.new(");
        if find_outside_strings(&s, &needle).is_some()
            && !s.contains(&new_needle)
            && !s.contains(&format!("struct {sname}"))
        {
            s = replace_outside_strings(&s, &needle, &new_needle, true);
        }
    }

    // Forward capability arguments to known functions in the whole-repo plan.
    for (fname, caps) in global_fn_caps {
        if fname.contains("__") {
            continue;
        }
        let needle = format!("{fname}(");
        if find_outside_strings(&s, &needle).is_some() && !s.contains(&format!("fn {fname}(")) {
            let cap_args: Vec<&str> = caps.iter().map(|c| cap_arg_expr(c, ctx.is_main)).collect();
            let joined = cap_args.join(", ");
            let empty_call = format!("{fname}()");
            if find_outside_strings(&s, &empty_call).is_some() {
                s = replace_outside_strings(&s, &empty_call, &format!("{fname}({joined})"), true);
            } else {
                // Avoid double-inserting if already forwarded.
                let already = format!("{fname}({}", cap_args[0]);
                if find_outside_strings(&s, &already).is_none() {
                    s = replace_outside_strings(&s, &needle, &format!("{fname}({joined}, "), true);
                }
            }
        }
    }

    s
}

fn find_outside_strings(input: &str, needle: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return Some(0);
    }
    let mut i = 0usize;
    let mut quote: u8 = 0;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if b == b'"' || b == b'\'' {
            quote = b;
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(nb) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn replace_outside_strings(
    input: &str,
    needle: &str,
    repl: &str,
    require_ident_boundary: bool,
) -> String {
    let bytes = input.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut quote: u8 = 0;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == quote {
                quote = 0;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            out.push_str(&input[i..]);
            break;
        }
        if b == b'"' || b == b'\'' {
            quote = b;
            out.push(b as char);
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(nb) {
            let boundary_ok = !require_ident_boundary
                || i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'.');
            if boundary_ok {
                out.push_str(repl);
                i += nb.len();
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn looks_float_expr(inner: &str) -> bool {
    let t = inner.trim();
    if t.starts_with('"') || t.starts_with('\'') {
        return false;
    }
    if t.contains("to_float") || t.contains("sqrt(") || t.contains("floor(") || t.contains("ceil(") {
        return true;
    }
    // Numeric literal with decimal point (outside quotes)
    let bytes = t.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'.'
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            return true;
        }
    }
    false
}

fn rewrite_int_cast(input: &str, ctx: &mut FnCtx) -> String {
    let mut s = input.to_string();
    let mut search_from = 0usize;
    while let Some(rel) = find_outside_strings(&s[search_from..], "int(") {
        let pos = search_from + rel;
        let ok_boundary = pos == 0
            || (!(s.as_bytes()[pos - 1].is_ascii_alphanumeric()
                || s.as_bytes()[pos - 1] == b'_'
                || s.as_bytes()[pos - 1] == b'.'));
        if !ok_boundary {
            search_from = pos + 4;
            continue;
        }
        let open_p = pos + 3;
        if let Some(close_p) = find_matching_paren(&s, open_p) {
            let inner = s[open_p + 1..close_p].trim().to_string();
            let repl = if looks_float_expr(&inner) {
                format!("({inner}).to_int()")
            } else {
                ctx.uses_parse_int_helper = true;
                format!("__axoning_parse_int({inner})")
            };
            s.replace_range(pos..=close_p, &repl);
            search_from = pos + repl.len();
        } else {
            break;
        }
    }
    s
}

fn rewrite_unary_call_to_method(input: &str, call_pfx: &str, method_sfx: &str) -> String {
    let mut s = input.to_string();
    let mut search_from = 0usize;
    while let Some(rel) = find_outside_strings(&s[search_from..], call_pfx) {
        let pos = search_from + rel;
        let ok_boundary = pos == 0
            || (!(s.as_bytes()[pos - 1].is_ascii_alphanumeric()
                || s.as_bytes()[pos - 1] == b'_'
                || s.as_bytes()[pos - 1] == b'.'));
        if !ok_boundary {
            search_from = pos + call_pfx.len();
            continue;
        }
        let open_p = pos + call_pfx.len() - 1;
        if let Some(close_p) = find_matching_paren(&s, open_p) {
            let inner = s[open_p + 1..close_p].trim().to_string();
            let repl = if inner.contains(' ') || inner.contains('+') || inner.contains('-') {
                format!("({inner}){method_sfx}")
            } else {
                format!("{inner}{method_sfx}")
            };
            s.replace_range(pos..=close_p, &repl);
            search_from = pos + repl.len();
        } else {
            break;
        }
    }
    s
}

fn replace_word(s: &str, word: &str, repl: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_str: Option<u8> = None;
    let mut esc = false;
    let bytes = s.as_bytes();
    let wb = word.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == q {
                in_str = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(wb) {
            let prev_ok = i == 0 || {
                let prev_ch = s[..i].chars().next_back().unwrap();
                !(prev_ch.is_alphanumeric() || prev_ch == '_')
            };
            let next_i = i + wb.len();
            let next_ok = next_i >= bytes.len() || {
                let next_ch = s[next_i..].chars().next().unwrap();
                !(next_ch.is_alphanumeric() || next_ch == '_')
            };
            if prev_ok && next_ok {
                out.push_str(repl);
                i = next_i;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for i in open_idx..bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

fn extract_call_arg(line: &str, prefix: &str) -> Option<String> {
    let rest = line.strip_prefix(prefix)?;
    let end = find_matching_paren(line, prefix.len() - 1)?;
    if end == line.len() - 1 {
        Some(rest[..end - prefix.len()].trim().to_string())
    } else {
        None
    }
}

fn split_top_level_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < s.len() {
        out.push(s[start..].trim().to_string());
    }
    out
}

fn infer_literal_type(rhs: &str) -> String {
    if rhs.starts_with('"') {
        "Str".to_string()
    } else if rhs == "true" || rhs == "false" {
        "Bool".to_string()
    } else if rhs.contains('.') && rhs.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-') {
        "f64".to_string()
    } else {
        "Int".to_string()
    }
}

fn push_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("    ");
    }
}

fn build_import_line_map(
    path: &Path,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<Option<(PathBuf, usize)>>,
) -> Result<(), String> {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canon) {
        return Ok(());
    }
    let content = fs::read_to_string(path)
        .map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("import ") {
            let p = rest.trim().trim_matches('"').trim_end_matches(';');
            let imp_path = parent.join(p);
            build_import_line_map(&imp_path, visited, out)?;
            // Matches axon-lang `load_recursive`: `combined.push('\n')` after each import.
            out.push(None);
        } else {
            out.push(Some((path.to_path_buf(), idx + 1)));
        }
    }
    Ok(())
}

fn char_span_to_byte_span(line: &str, col_1based: usize, char_len: usize) -> Option<(usize, usize)> {
    let start_char = col_1based.saturating_sub(1);
    let end_char = start_char.checked_add(char_len)?;
    let mut start_byte = None;
    let mut end_byte = None;
    let mut count = 0usize;
    for (byte_idx, _) in line.char_indices() {
        if count == start_char {
            start_byte = Some(byte_idx);
        }
        if count == end_char {
            end_byte = Some(byte_idx);
            break;
        }
        count += 1;
    }
    if start_byte.is_none() && count == start_char {
        start_byte = Some(line.len());
    }
    if end_byte.is_none() {
        end_byte = Some(line.len());
    }
    let (s, e) = (start_byte?, end_byte?);
    if s < e && e <= line.len() && line.is_char_boundary(s) && line.is_char_boundary(e) {
        Some((s, e))
    } else {
        None
    }
}

fn apply_deterministic_fixes(
    file: &Path,
    fixes: &[crate::axonc::AiJsonFix],
) -> Result<usize, String> {
    let mut visited = BTreeSet::new();
    let mut line_map: Vec<Option<(PathBuf, usize)>> = Vec::new();
    build_import_line_map(file, &mut visited, &mut line_map)?;

    // Group E_TYPE_MISMATCH edits by (target_file, local_1based_line).
    let mut grouped: BTreeMap<(PathBuf, usize), Vec<&crate::axonc::AiJsonFix>> = BTreeMap::new();
    for fx in fixes {
        let Some(ref repl) = fx.replace_with else {
            continue;
        };
        if fx.code == "E_TYPE_MISMATCH" && fx.line > 0 && fx.len > 0 && repl.contains('(') {
            if let Some(ref fx_file) = fx.file {
                let fp = PathBuf::from(fx_file);
                if fp.is_file() {
                    grouped.entry((fp, fx.line)).or_default().push(fx);
                    continue;
                }
            }
            if fx.line <= line_map.len() {
                if let Some(Some((target_file, local_line))) = line_map.get(fx.line - 1) {
                    grouped
                        .entry((target_file.clone(), *local_line))
                        .or_default()
                        .push(fx);
                }
            }
        }
    }

    let mut applied = 0usize;
    let mut file_cache: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    let mut dirty_files: BTreeSet<PathBuf> = BTreeSet::new();

    for ((target_file, local_line), mut line_fixes) in grouped {
        // Apply right-to-left so earlier column offsets remain valid.
        line_fixes.sort_by(|a, b| b.col.cmp(&a.col));
        if !file_cache.contains_key(&target_file) {
            let content = fs::read_to_string(&target_file).map_err(|e| e.to_string())?;
            file_cache.insert(
                target_file.clone(),
                content.lines().map(|l| l.to_string()).collect(),
            );
        }
        let lines = file_cache.get_mut(&target_file).unwrap();
        if local_line == 0 || local_line > lines.len() {
            continue;
        }
        let line = &mut lines[local_line - 1];
        let mut last_start = usize::MAX;
        for fx in line_fixes {
            let Some(ref repl) = fx.replace_with else {
                continue;
            };
            if let Some((start, end)) = char_span_to_byte_span(line, fx.col, fx.len) {
                if end <= last_start {
                    line.replace_range(start..end, repl);
                    last_start = start;
                    applied += 1;
                    dirty_files.insert(target_file.clone());
                }
            }
        }
    }

    for target_file in dirty_files {
        if let Some(lines) = file_cache.get(&target_file) {
            let mut updated = lines.join("\n");
            updated.push('\n');
            fs::write(&target_file, updated).map_err(|e| e.to_string())?;
        }
    }
    Ok(applied)
}

fn write_manifest_and_report(
    out_dir: &Path,
    audit: &RepoAudit,
    plan: &MigrationPlan,
    generated_files: &[PathBuf],
    bridge_so: Option<&Path>,
    check_ok: bool,
    check_json: &str,
) -> Result<(), String> {
    let gfiles: Vec<String> = generated_files
        .iter()
        .map(|p| {
            let rel = p.strip_prefix(out_dir).unwrap_or(p);
            json_str(&rel.to_string_lossy())
        })
        .collect();
    let so_json = bridge_so
        .map(|p| json_str(&p.strip_prefix(out_dir).unwrap_or(p).to_string_lossy()))
        .unwrap_or_else(|| "null".to_string());
    let manifest = format!(
        "{{\n  \"source\": {},\n  \"primary_language\": {},\n  \"readiness_score\": {},\n  \"check_ok\": {},\n  \"bridge_so\": {so_json},\n  \"files\": [{}]\n}}\n",
        json_str(&audit.display_source),
        json_str(audit.primary_lang.map(|l| l.name()).unwrap_or("Unknown")),
        audit.readiness_score,
        if check_ok { "true" } else { "false" },
        gfiles.join(", ")
    );
    fs::write(out_dir.join("axoning.manifest.json"), manifest).map_err(|e| e.to_string())?;

    let raw_name = out_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .or_else(|| Path::new(&audit.display_source).file_name().and_then(|s| s.to_str()))
        .unwrap_or("migrated-app");
    let pkg_name: String = raw_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let pkg_name = if pkg_name.trim_matches('-').is_empty() {
        "migrated-app".to_string()
    } else {
        pkg_name
    };
    let links_toml = match bridge_so {
        Some(p) => {
            let rel = p.strip_prefix(out_dir).unwrap_or(p).to_string_lossy().replace('\\', "/");
            format!("[\"{rel}\"]")
        }
        None => "[]".to_string(),
    };
    let axon_toml = format!(
        "[package]\nname = \"{pkg_name}\"\nversion = \"0.1.0\"\nentry = \"main.ax\"\n\n[build]\nlinks = {links_toml}\ntest_dir = \"tests\"\n"
    );
    fs::write(out_dir.join("axon.toml"), axon_toml).map_err(|e| e.to_string())?;

    let mut report = String::new();
    let _ = writeln!(report, "# AXONING Migration Report\n");
    let _ = writeln!(report, "- **Source:** `{}`", audit.display_source);
    let _ = writeln!(
        report,
        "- **Primary Language:** {}",
        audit.primary_lang.map(|l| l.name()).unwrap_or("Unknown")
    );
    let _ = writeln!(report, "- **Readiness Score:** {}/100", audit.readiness_score);
    let _ = writeln!(
        report,
        "- **`axonc check` Status:** {}",
        if check_ok { "PASS" } else { "NEEDS AGENT REPAIR" }
    );
    if let Some(so) = bridge_so {
        let _ = writeln!(report, "- **Auto C FFI Bridge:** `{}`", so.display());
    }
    let _ = writeln!(report, "\n## Generated Waves\n");
    for s in &plan.steps {
        let _ = writeln!(
            report,
            "- Wave {}: `{}` → `{}` (caps: `[{}]`)",
            s.wave,
            s.rel_path,
            s.out_axon_file,
            s.capabilities.join(", ")
        );
    }
    if !check_ok {
        let _ = writeln!(report, "\n## Remaining `ai-json` Diagnostics\n\n```json\n{check_json}\n```");
    }
    fs::write(out_dir.join("AXONING_REPORT.md"), report).map_err(|e| e.to_string())?;
    Ok(())
}
