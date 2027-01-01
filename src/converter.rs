//! Multi-file repository converter (Python, JS/TS, C, Java -> AXON v1.0)
//! with whole-repo capability propagation, automatic C FFI bridge wiring,
//! deterministic `ai-json` auto-repair, and canonical formatting.

use crate::axonc::{axonc_check_json, axonc_fmt_write, json_str, parse_ai_json_fixes};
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
    known_structs: BTreeSet<String>,
}

/// Convert an audited repository into a multi-file AXON v1.0 project.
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

    // Map each module_name -> output `.ax` filename.
    let mut mod_to_file: BTreeMap<String, String> = BTreeMap::new();
    for s in &plan.steps {
        mod_to_file.insert(s.module_name.clone(), s.out_axon_file.clone());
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
    for f in &audit.files {
        for t in &f.types_defined {
            known_structs.insert(t.clone());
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

        let include_bridge = bridge_so.is_some() && !fa.bridges_needed.is_empty();
        let mut ax_code = match fa.lang {
            SourceLang::Python => convert_python_file(fa, &src, &mod_to_file, &global_fn_caps, &known_structs, include_bridge),
            SourceLang::JsTs => convert_c_like_file(fa, &src, &mod_to_file, &global_fn_caps, &known_structs, &[], include_bridge, SourceLang::JsTs),
            SourceLang::C => {
                let extra_structs = c_header_structs
                    .get(&fa.module_name)
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                convert_c_like_file(fa, &src, &mod_to_file, &global_fn_caps, &known_structs, extra_structs, include_bridge, SourceLang::C)
            }
            SourceLang::Java => convert_c_like_file(fa, &src, &mod_to_file, &global_fn_caps, &known_structs, &[], include_bridge, SourceLang::Java),
            _ => format!("// Unsupported primary language `{}` for automatic transpilation.\n// Use `axoning prompt` for AI-assisted migration.\n", fa.lang.name()),
        };

        // Ensure entrypoint has `pub fn main(sys: SysCaps) -> Int`
        if step.is_entrypoint && !ax_code.contains("pub fn main(") {
            ax_code.push_str("\npub fn main(sys: SysCaps) -> Int {\n    return 0\n}\n");
        }

        let out_path = out_dir.join(&step.out_axon_file);
        fs::write(&out_path, &ax_code)
            .map_err(|e| format!("failed to write `{}`: {e}", out_path.display()))?;
        if step.is_entrypoint {
            main_file = out_path.clone();
        }
        generated_files.push(out_path);
    }

    // If no file was flagged as entrypoint, synthesize a minimal `main.ax` importing all leaves.
    if !generated_files.iter().any(|p| p.file_name().and_then(|n| n.to_str()) == Some("main.ax")) {
        let mut s = String::from("// Synthesized entrypoint by axoning v1.0\n");
        for g in &generated_files {
            if let Some(name) = g.file_name().and_then(|n| n.to_str()) {
                let _ = writeln!(s, "import \"{name}\"");
            }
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

    // Verify with `axonc check --diag=ai-json` and run up to 3 deterministic repair rounds.
    let mut check_ok = false;
    let mut check_json = String::new();
    let mut repair_rounds = 0usize;
    for round in 0..4 {
        let (ok, json) = axonc_check_json(&main_file)?;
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
    let order = ["OutCap", "ErrCap", "FsCap", "FsReadCap", "EnvCap", "ClockCap", "FfiCap"];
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
        "FsCap" | "FsReadCap" => "fs",
        "EnvCap" => "env",
        "ClockCap" => "clock",
        "FfiCap" => "ffi",
        _ => "cap",
    }
}

fn cap_arg_expr(cap: &str, is_main: bool) -> &'static str {
    if is_main {
        match cap {
            "OutCap" => "sys.out",
            "ErrCap" => "sys.err",
            "FsCap" => "sys.fs",
            "FsReadCap" => "sys.fs.read_only(\".\")",
            "EnvCap" => "sys.env",
            "ClockCap" => "sys.clock",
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

fn build_imports_header(
    fa: &FileAudit,
    mod_to_file: &BTreeMap<String, String>,
    include_bridge: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Migrated by axoning v1.0 from {} ({})", fa.rel_path, fa.lang.name());
    if include_bridge {
        out.push_str("import \"shims/bridge.ax\"\n");
    }
    for imp in &fa.internal_imports {
        if let Some(target) = mod_to_file.get(imp) {
            let _ = writeln!(out, "import \"{target}\"");
        }
    }
    out.push('\n');
    out
}

// ---------- Python multi-file converter (indentation-aware) ----------

fn convert_python_file(
    fa: &FileAudit,
    src: &str,
    mod_to_file: &BTreeMap<String, String>,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    include_bridge: bool,
) -> String {
    let mut out = build_imports_header(fa, mod_to_file, include_bridge);
    let mut helpers = String::new();

    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0usize;
    let mut needs_fs_helper = false;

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
                    let (m_code, next_i, used_fs) =
                        emit_py_function(&lines, i, Some(&cname), global_fn_caps, known_structs, &mut fields);
                    if used_fs {
                        needs_fs_helper = true;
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
            let (f_code, next_i, used_fs) =
                emit_py_function(&lines, i, None, global_fn_caps, known_structs, &mut dummy_fields);
            if used_fs {
                needs_fs_helper = true;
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
) -> (String, usize, bool) {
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
        let is_elif_or_else = lt.starts_with("elif ") || lt == "else:";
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
                push_indent(&mut body, depth);
                let _ = writeln!(body, "if {} {{", translate_expr(cond, &mut ctx, global_fn_caps));
                block_stack.push(ind);
                i += 1;
                continue;
            }
        }
        if let Some(rest) = lt.strip_prefix("while ") {
            if rest.ends_with(':') {
                let cond = rest.trim_end_matches(':').trim();
                push_indent(&mut body, depth);
                let _ = writeln!(body, "while {} {{", translate_expr(cond, &mut ctx, global_fn_caps));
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

        let stmt = translate_stmt(lt, &mut ctx, global_fn_caps);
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
    (sig, i, ctx.uses_fs_helper)
}

// ---------- C-like (JS/TS, C, Java) multi-file converter ----------

fn convert_c_like_file(
    fa: &FileAudit,
    src: &str,
    mod_to_file: &BTreeMap<String, String>,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
    known_structs: &BTreeSet<String>,
    extra_structs: &[(String, Vec<(String, String)>)],
    include_bridge: bool,
    lang: SourceLang,
) -> String {
    let mut out = build_imports_header(fa, mod_to_file, include_bridge);
    for (sname, fields) in extra_structs {
        let _ = writeln!(out, "struct {sname} {{");
        for (fn_n, ft) in fields {
            let _ = writeln!(out, "    {fn_n}: {ft},");
        }
        out.push_str("}\n\n");
    }

    let mut cur_fn: Option<(String, bool, FnCtx, String, i32)> = None;
    let mut needs_fs_helper = false;

    for raw in src.lines() {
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
                    known_structs: known_structs.clone(),
                };
                let mut inferred_params = params.clone();
                let mut inferred_ret = ret_ty.clone();
                if !is_main && lang == SourceLang::JsTs {
                    // Peek ahead into function body lines for lightweight Str/Void inference.
                    let mut peek = String::new();
                    let mut pd = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                    let mut started = false;
                    for raw2 in src.lines() {
                        if !started {
                            if raw2.trim() == t { started = true; }
                            continue;
                        }
                        let t2 = raw2.trim();
                        pd += (t2.matches('{').count() as i32) - (t2.matches('}').count() as i32);
                        peek.push_str(t2);
                        peek.push('\n');
                        if pd <= 0 { break; }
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
                out.push_str(buf);
                cur_fn = None;
            }
        }
    }

    if needs_fs_helper {
        let helper = "fn __axoning_read_text(fs: FsReadCap, path: Str) -> Str {\n    match fs.read_text(path) {\n        Ok(content) => { return content },\n        Err(_e) => { return \"\" },\n    }\n}\n\n";
        if let Some(pos) = out.find("\n\n") {
            out.insert_str(pos + 2, helper);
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
                    let var = var.trim();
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

fn translate_expr(
    expr: &str,
    ctx: &mut FnCtx,
    global_fn_caps: &BTreeMap<String, Vec<String>>,
) -> String {
    let mut s = expr.trim().to_string();

    // Common literals & boolean ops (Python/JS -> AXON)
    s = replace_word(&s, "True", "true");
    s = replace_word(&s, "False", "false");
    s = replace_word(&s, "and", "&&");
    s = replace_word(&s, "or", "||");
    s = replace_word(&s, "not ", "!");
    s = s.replace("===", "==").replace("!==", "!=");

    // `sys.argv[1:]` / `process.argv.slice(2)` -> `sys.args()`
    if s.contains("sys.argv[1:]") {
        s = s.replace("sys.argv[1:]", "sys.args()");
    }
    if s.contains("process.argv.slice(2)") {
        s = s.replace("process.argv.slice(2)", "sys.args()");
    }

    // `open(path).read()` / `fs.readFileSync(path, ...)` -> `__axoning_read_text(fs, path)`
    while let Some(pos) = s.find("open(") {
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
    while let Some(pos) = s.find("fs.readFileSync(") {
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
        while let Some(pos) = s.find(pat) {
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

    // Python/JS string & math helpers
    s = s.replace(".strip()", ".trim()");
    s = s.replace(".upper()", ".to_upper()");
    s = s.replace(".lower()", ".to_lower()");
    s = s.replace(".toUpperCase()", ".to_upper()");
    s = s.replace(".toLowerCase()", ".to_lower()");
    s = s.replace(".length", ".len()");
    s = s.replace("math.sqrt(", "sqrt(").replace("Math.sqrt(", "sqrt(");
    s = s.replace("math.floor(", "floor(").replace("Math.floor(", "floor(");
    s = s.replace("math.ceil(", "ceil(").replace("Math.ceil(", "ceil(");

    // `len(x)` -> `x.len()`, `str(x)` -> `x.to_str()`, `String(x)` -> `x.to_str()`
    s = rewrite_unary_call_to_method(&s, "len(", ".len()");
    s = rewrite_unary_call_to_method(&s, "str(", ".to_str()");
    s = rewrite_unary_call_to_method(&s, "String(", ".to_str()");
    s = rewrite_unary_call_to_method(&s, "int(", ".parse_int()");

    // Rewrite constructor calls `ClassName(...)` -> `ClassName.new(...)`.
    for sname in &ctx.known_structs {
        let needle = format!("{sname}(");
        let new_needle = format!("{sname}.new(");
        if s.contains(&needle) && !s.contains(&new_needle) && !s.contains(&format!("struct {sname}")) {
            s = s.replace(&needle, &new_needle);
        }
    }

    // Forward capability arguments to known functions in the whole-repo plan.
    for (fname, caps) in global_fn_caps {
        if fname.contains("__") {
            continue;
        }
        let needle = format!("{fname}(");
        if s.contains(&needle) && !s.contains(&format!("fn {fname}(")) {
            let cap_args: Vec<&str> = caps.iter().map(|c| cap_arg_expr(c, ctx.is_main)).collect();
            let joined = cap_args.join(", ");
            let empty_call = format!("{fname}()");
            if s.contains(&empty_call) {
                s = s.replace(&empty_call, &format!("{fname}({joined})"));
            } else {
                // Avoid double-inserting if already forwarded.
                let already = format!("{fname}({}", cap_args[0]);
                if !s.contains(&already) {
                    s = s.replace(&needle, &format!("{fname}({joined}, "));
                }
            }
        }
    }

    s
}

fn rewrite_unary_call_to_method(input: &str, call_pfx: &str, method_sfx: &str) -> String {
    let mut s = input.to_string();
    let mut search_from = 0usize;
    while let Some(rel) = s[search_from..].find(call_pfx) {
        let pos = search_from + rel;
        let ok_boundary = pos == 0
            || !s.as_bytes()[pos - 1].is_ascii_alphanumeric() && s.as_bytes()[pos - 1] != b'_';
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
    let mut in_str = false;
    let mut esc = false;
    let bytes = s.as_bytes();
    let wb = word.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(wb) {
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let next_i = i + wb.len();
            let next_ok = next_i >= bytes.len()
                || !(bytes[next_i].is_ascii_alphanumeric() || bytes[next_i] == b'_');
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

fn apply_deterministic_fixes(
    file: &Path,
    fixes: &[crate::axonc::AiJsonFix],
) -> Result<usize, String> {
    let content = fs::read_to_string(file).map_err(|e| e.to_string())?;
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let mut applied = 0usize;
    for fx in fixes {
        let Some(ref repl) = fx.replace_with else {
            continue;
        };
        if fx.code == "E_TYPE_MISMATCH" && fx.line > 0 && fx.line <= lines.len() && fx.len > 0 {
            let line = &mut lines[fx.line - 1];
            let start = fx.col.saturating_sub(1);
            let end = (start + fx.len).min(line.len());
            if start < end && repl.contains('(') {
                line.replace_range(start..end, repl);
                applied += 1;
            }
        }
    }
    if applied > 0 {
        let mut updated = lines.join("\n");
        updated.push('\n');
        fs::write(file, updated).map_err(|e| e.to_string())?;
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
        .map(|p| json_str(&p.file_name().unwrap_or_default().to_string_lossy()))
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
