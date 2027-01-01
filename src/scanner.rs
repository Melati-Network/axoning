//! Multi-language repository scanner, capability detector, and FFI bridge analyzer.

use crate::axonc::json_str;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceLang {
    Python,
    JsTs,
    C,
    Java,
    Go,
    Rust,
}

impl SourceLang {
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("py") => Some(Self::Python),
            Some("js") | Some("mjs") | Some("cjs") | Some("ts") | Some("tsx") | Some("jsx") => {
                Some(Self::JsTs)
            }
            Some("c") | Some("h") => Some(Self::C),
            Some("java") => Some(Self::Java),
            Some("go") => Some(Self::Go),
            Some("rs") => Some(Self::Rust),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Python => "Python",
            Self::JsTs => "JavaScript/TypeScript",
            Self::C => "C",
            Self::Java => "Java",
            Self::Go => "Go",
            Self::Rust => "Rust",
        }
    }

    pub fn is_convertible(self) -> bool {
        matches!(
            self,
            Self::Python | Self::JsTs | Self::C | Self::Java | Self::Go | Self::Rust
        )
    }
}

#[derive(Clone, Debug)]
pub struct FnSummary {
    pub name: String,
    pub owner: Option<String>,
    pub direct_caps: BTreeSet<String>,
    pub calls: BTreeSet<String>,
    pub needs_ffi_bridge: bool,
}

#[derive(Clone, Debug)]
pub struct FileAudit {
    pub rel_path: String,
    pub module_name: String,
    pub lang: SourceLang,
    pub lines: usize,
    pub is_header: bool,
    pub is_entrypoint: bool,
    pub is_test: bool,
    pub internal_imports: BTreeSet<String>,
    pub external_imports: BTreeSet<String>,
    pub capabilities: BTreeSet<String>,
    pub bridges_needed: BTreeSet<String>,
    pub types_defined: Vec<String>,
    pub functions: Vec<FnSummary>,
}

#[derive(Clone, Debug)]
pub struct RepoAudit {
    pub root: PathBuf,
    pub display_source: String,
    pub files: Vec<FileAudit>,
    pub primary_lang: Option<SourceLang>,
    pub capabilities: BTreeSet<String>,
    pub bridges_needed: BTreeSet<String>,
    pub external_deps: BTreeSet<String>,
    pub readiness_score: u32,
    pub total_lines: usize,
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    ".venv",
    "venv",
    ".tox",
    "vendor",
    "shims",
    ".agents",
];

/// Resolve a local path or shallow-clone a Git URL into a temp directory.
/// Returns `(resolved_dir, is_temp)`.
pub fn resolve_source(path_or_url: &str) -> Result<(PathBuf, bool), String> {
    if path_or_url.starts_with("https://")
        || path_or_url.starts_with("http://")
        || path_or_url.starts_with("git@")
    {
        let slug: String = path_or_url
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .rev()
            .take(12)
            .collect();
        static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dest = std::env::temp_dir().join(format!(
            "axoning_clone_{slug}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dest);
        let status = Command::new("git")
            .args(["clone", "--depth", "1", path_or_url])
            .arg(&dest)
            .status()
            .map_err(|e| format!("failed to run `git clone`: {e}"))?;
        if !status.success() {
            return Err(format!("`git clone` failed for `{path_or_url}`"));
        }
        return Ok((dest, true));
    }

    let p = PathBuf::from(path_or_url);
    if !p.exists() {
        return Err(format!("path `{path_or_url}` does not exist"));
    }
    Ok((p, false))
}

pub fn scan_repo(root: &Path, display_source: &str) -> Result<RepoAudit, String> {
    let mut raw_paths = Vec::new();
    if root.is_file() {
        raw_paths.push((root.to_path_buf(), root.file_name().unwrap().to_string_lossy().to_string()));
    } else {
        walk_files(root, root, &mut raw_paths)?;
    }
    raw_paths.sort_by(|a, b| a.1.cmp(&b.1));

    // Collect known module stems so we can distinguish internal vs external imports.
    let mut known_modules = BTreeSet::new();
    for (p, _) in &raw_paths {
        if SourceLang::from_path(p).is_some() {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                known_modules.insert(stem.to_string());
            }
        }
    }

    let mut files = Vec::new();
    let mut lang_counts: BTreeMap<SourceLang, usize> = BTreeMap::new();
    let mut all_caps = BTreeSet::new();
    let mut all_bridges = BTreeSet::new();
    let mut all_ext = BTreeSet::new();
    let mut total_lines = 0usize;

    for (abs, rel) in raw_paths {
        let Some(lang) = SourceLang::from_path(&abs) else {
            continue;
        };
        let src = match fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let audit = analyze_file(&rel, &abs, lang, &src, &known_modules);
        *lang_counts.entry(lang).or_default() += audit.lines.max(1);
        total_lines += audit.lines;
        all_caps.extend(audit.capabilities.iter().cloned());
        all_bridges.extend(audit.bridges_needed.iter().cloned());
        all_ext.extend(audit.external_imports.iter().cloned());
        files.push(audit);
    }

    // For Go multi-file packages (`package main` split across sibling `.go` files),
    // link helper modules as dependencies of the entrypoint so they emit in an earlier wave.
    let mut go_dir_helpers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in &files {
        if f.lang == SourceLang::Go && !f.is_entrypoint && !f.is_test {
            let dir = Path::new(&f.rel_path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            go_dir_helpers.entry(dir).or_default().push(f.module_name.clone());
        }
    }
    for f in &mut files {
        if f.lang == SourceLang::Go && f.is_entrypoint {
            let dir = Path::new(&f.rel_path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Some(helpers) = go_dir_helpers.get(&dir) {
                for h in helpers {
                    if h != &f.module_name {
                        f.internal_imports.insert(h.clone());
                    }
                }
            }
        }
    }

    // For Java multi-file packages in the same directory, link sibling class files
    // into entrypoints and into any sibling file referencing another class name.
    let mut java_dir_classes: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for f in &files {
        if f.lang == SourceLang::Java && !f.is_entrypoint && !f.is_test {
            let dir = Path::new(&f.rel_path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            java_dir_classes
                .entry(dir)
                .or_default()
                .push((f.module_name.clone(), f.rel_path.clone()));
        }
    }
    let root_path = root.to_path_buf();
    for f in &mut files {
        if f.lang == SourceLang::Java {
            let dir = Path::new(&f.rel_path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Some(siblings) = java_dir_classes.get(&dir) {
                if f.is_entrypoint {
                    for (mname, _) in siblings {
                        if mname != &f.module_name {
                            f.internal_imports.insert(mname.clone());
                        }
                    }
                } else if !f.is_test {
                    let content = fs::read_to_string(root_path.join(&f.rel_path)).unwrap_or_default();
                    for (mname, _) in siblings {
                        if mname != &f.module_name && content.contains(mname.as_str()) {
                            f.internal_imports.insert(mname.clone());
                        }
                    }
                }
            }
        }
    }

    let primary_lang = lang_counts
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .map(|(l, _)| l);

    let readiness_score = compute_readiness(&files, primary_lang, &all_bridges);

    Ok(RepoAudit {
        root: root.to_path_buf(),
        display_source: display_source.to_string(),
        files,
        primary_lang,
        capabilities: all_caps,
        bridges_needed: all_bridges,
        external_deps: all_ext,
        readiness_score,
        total_lines,
    })
}

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir `{}`: {e}", dir.display()))?;
    for ent in entries.flatten() {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk_files(root, &p, out)?;
        } else {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((p, rel));
        }
    }
    Ok(())
}

fn analyze_file(
    rel: &str,
    abs: &Path,
    lang: SourceLang,
    src: &str,
    known_modules: &BTreeSet<String>,
) -> FileAudit {
    let stem = abs
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("module")
        .to_string();
    let is_header = abs.extension().and_then(|e| e.to_str()) == Some("h");
    let is_test = stem.starts_with("test_") || stem.ends_with("_test") || rel.contains("/tests/");
    let lines = src.lines().count();

    let mut internal_imports = BTreeSet::new();
    let mut external_imports = BTreeSet::new();
    let mut caps = BTreeSet::new();
    let mut bridges = BTreeSet::new();
    let mut types_defined = Vec::new();
    let mut functions: Vec<FnSummary> = Vec::new();
    let mut is_entrypoint = false;

    let mut cur_fn: Option<FnSummary> = None;
    let mut cur_owner: Option<String> = None;
    let mut brace_depth: i32 = 0;

    for raw in src.lines() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with("//") || (lang == SourceLang::Python && t.starts_with('#')) {
            continue;
        }

        // Import detection
        detect_imports(lang, t, known_modules, &stem, &mut internal_imports, &mut external_imports);

        // Capability & bridge detection
        let mut line_caps = BTreeSet::new();
        let mut line_bridges = BTreeSet::new();
        detect_effects_and_bridges(t, &mut line_caps, &mut line_bridges);
        caps.extend(line_caps.iter().cloned());
        bridges.extend(line_bridges.iter().cloned());

        if t.contains("def main(")
            || t.contains("function main(")
            || t.contains("int main(")
            || t.contains("void main(")
            || t.contains("public static void main(")
            || t.contains("func main(")
            || t.contains("fn main(")
            || t.contains("__name__ == \"__main__\"")
            || t.contains("__name__ == '__main__'")
        {
            is_entrypoint = true;
        }

        // Structural extraction
        match lang {
            SourceLang::Python => {
                let indent = raw.len() - raw.trim_start().len();
                if indent == 0 {
                    if let Some(f) = cur_fn.take() {
                        functions.push(f);
                    }
                    if let Some(rest) = t.strip_prefix("class ") {
                        let name = rest.split(['(', ':']).next().unwrap_or("").trim().to_string();
                        if !name.is_empty() {
                            types_defined.push(name.clone());
                            cur_owner = Some(name);
                        }
                        continue;
                    }
                    cur_owner = None;
                    if let Some(fname) = extract_py_def(t) {
                        cur_fn = Some(FnSummary {
                            name: fname,
                            owner: None,
                            direct_caps: BTreeSet::new(),
                            calls: BTreeSet::new(),
                            needs_ffi_bridge: false,
                        });
                        continue;
                    }
                } else if cur_owner.is_some() && indent <= 4 && t.starts_with("def ") {
                    if let Some(f) = cur_fn.take() {
                        functions.push(f);
                    }
                    if let Some(fname) = extract_py_def(t) {
                        cur_fn = Some(FnSummary {
                            name: fname,
                            owner: cur_owner.clone(),
                            direct_caps: BTreeSet::new(),
                            calls: BTreeSet::new(),
                            needs_ffi_bridge: false,
                        });
                        continue;
                    }
                }
                if let Some(ref mut f) = cur_fn {
                    f.direct_caps.extend(line_caps);
                    if !line_bridges.is_empty() {
                        f.needs_ffi_bridge = true;
                        f.direct_caps.insert("FfiCap".to_string());
                    }
                    collect_calls(t, &mut f.calls);
                }
            }
            SourceLang::JsTs | SourceLang::C | SourceLang::Java => {
                let class_line = t
                    .strip_prefix("public ")
                    .or_else(|| t.strip_prefix("final "))
                    .or_else(|| t.strip_prefix("abstract "))
                    .unwrap_or(t);
                if let Some(rest) = class_line
                    .strip_prefix("struct ")
                    .or_else(|| class_line.strip_prefix("class "))
                {
                    let sname = rest
                        .split(['{', ' ', ':', '('])
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !sname.is_empty() && t.contains('{') && cur_fn.is_none() {
                        types_defined.push(sname);
                    }
                }
                if cur_fn.is_none() && !is_header {
                    if let Some(fname) = extract_c_like_fn_name(t, lang) {
                        brace_depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                        let mut f = FnSummary {
                            name: fname,
                            owner: None,
                            direct_caps: BTreeSet::new(),
                            calls: BTreeSet::new(),
                            needs_ffi_bridge: false,
                        };
                        if brace_depth <= 0 && t.contains('}') {
                            f.direct_caps.extend(line_caps);
                            collect_calls(t, &mut f.calls);
                            functions.push(f);
                        } else {
                            cur_fn = Some(f);
                        }
                        continue;
                    }
                } else if let Some(ref mut f) = cur_fn {
                    f.direct_caps.extend(line_caps);
                    if !line_bridges.is_empty() {
                        f.needs_ffi_bridge = true;
                        f.direct_caps.insert("FfiCap".to_string());
                    }
                    collect_calls(t, &mut f.calls);
                    brace_depth += (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                    if brace_depth <= 0 {
                        functions.push(cur_fn.take().unwrap());
                        brace_depth = 0;
                    }
                }
            }
            SourceLang::Go => {
                if cur_fn.is_none() {
                    if let Some(rest) = t.strip_prefix("type ") {
                        if let Some((sname, after)) = rest.split_once(" struct") {
                            let s = sname.trim().to_string();
                            if !s.is_empty() && after.trim_start().starts_with('{') {
                                types_defined.push(s);
                            }
                        }
                    }
                    if let Some((owner, fname)) = extract_go_func(t) {
                        brace_depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                        let mut f = FnSummary {
                            name: fname,
                            owner,
                            direct_caps: BTreeSet::new(),
                            calls: BTreeSet::new(),
                            needs_ffi_bridge: false,
                        };
                        if brace_depth <= 0 && t.contains('}') {
                            f.direct_caps.extend(line_caps);
                            if !line_bridges.is_empty() {
                                f.needs_ffi_bridge = true;
                                f.direct_caps.insert("FfiCap".to_string());
                            }
                            collect_calls(t, &mut f.calls);
                            functions.push(f);
                        } else {
                            cur_fn = Some(f);
                        }
                        continue;
                    }
                } else if let Some(ref mut f) = cur_fn {
                    f.direct_caps.extend(line_caps);
                    if !line_bridges.is_empty() {
                        f.needs_ffi_bridge = true;
                        f.direct_caps.insert("FfiCap".to_string());
                    }
                    collect_calls(t, &mut f.calls);
                    brace_depth += (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                    if brace_depth <= 0 {
                        functions.push(cur_fn.take().unwrap());
                        brace_depth = 0;
                    }
                }
            }
            SourceLang::Rust => {
                if cur_fn.is_none() {
                    let clean = t.strip_prefix("pub ").unwrap_or(t).trim();
                    if let Some(rest) = clean.strip_prefix("struct ") {
                        let sname = rest
                            .split(['{', ' ', '<', '('])
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !sname.is_empty() {
                            types_defined.push(sname);
                        }
                    } else if let Some(rest) = clean.strip_prefix("impl ") {
                        let oname = rest
                            .split(['{', ' ', '<'])
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !oname.is_empty() {
                            cur_owner = Some(oname);
                            brace_depth = (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                            continue;
                        }
                    }
                    if let Some(fname) = extract_rust_fn(clean) {
                        let start_depth = if cur_owner.is_some() { brace_depth } else { 0 };
                        brace_depth += (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                        let mut f = FnSummary {
                            name: fname,
                            owner: cur_owner.clone(),
                            direct_caps: BTreeSet::new(),
                            calls: BTreeSet::new(),
                            needs_ffi_bridge: false,
                        };
                        if brace_depth <= start_depth && t.contains('}') {
                            f.direct_caps.extend(line_caps);
                            if !line_bridges.is_empty() {
                                f.needs_ffi_bridge = true;
                                f.direct_caps.insert("FfiCap".to_string());
                            }
                            collect_calls(t, &mut f.calls);
                            functions.push(f);
                        } else {
                            cur_fn = Some(f);
                        }
                        continue;
                    }
                    if cur_owner.is_some() {
                        brace_depth += (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                        if brace_depth <= 0 {
                            cur_owner = None;
                            brace_depth = 0;
                        }
                    }
                } else if let Some(ref mut f) = cur_fn {
                    f.direct_caps.extend(line_caps);
                    if !line_bridges.is_empty() {
                        f.needs_ffi_bridge = true;
                        f.direct_caps.insert("FfiCap".to_string());
                    }
                    collect_calls(t, &mut f.calls);
                    let end_at = if cur_owner.is_some() { 1 } else { 0 };
                    brace_depth += (t.matches('{').count() as i32) - (t.matches('}').count() as i32);
                    if brace_depth <= end_at {
                        functions.push(cur_fn.take().unwrap());
                        if brace_depth <= 0 {
                            cur_owner = None;
                            brace_depth = 0;
                        }
                    }
                }
            }
        }
    }
    if let Some(f) = cur_fn.take() {
        functions.push(f);
    }

    FileAudit {
        rel_path: rel.to_string(),
        module_name: stem,
        lang,
        lines,
        is_header,
        is_entrypoint,
        is_test,
        internal_imports,
        external_imports,
        capabilities: caps,
        bridges_needed: bridges,
        types_defined,
        functions,
    }
}

fn detect_imports(
    lang: SourceLang,
    line: &str,
    known_modules: &BTreeSet<String>,
    self_mod: &str,
    internal: &mut BTreeSet<String>,
    external: &mut BTreeSet<String>,
) {
    match lang {
        SourceLang::Python => {
            if let Some(rest) = line.strip_prefix("from ") {
                if let Some((mod_part, _)) = rest.split_once(" import ") {
                    let m = mod_part.trim().trim_start_matches('.').split('.').next().unwrap_or("");
                    if !m.is_empty() && m != self_mod {
                        if known_modules.contains(m) {
                            internal.insert(m.to_string());
                        } else {
                            external.insert(m.to_string());
                        }
                    }
                }
            } else if let Some(rest) = line.strip_prefix("import ") {
                for part in rest.split(',') {
                    let m = part.trim().split(" as ").next().unwrap_or("").trim().split('.').next().unwrap_or("");
                    if !m.is_empty() && m != self_mod {
                        if known_modules.contains(m) {
                            internal.insert(m.to_string());
                        } else {
                            external.insert(m.to_string());
                        }
                    }
                }
            }
        }
        SourceLang::JsTs => {
            if line.contains("require(") {
                if let Some(q1) = line.find(['\'', '"']) {
                    let q = line.as_bytes()[q1] as char;
                    if let Some(q2) = line[q1 + 1..].find(q) {
                        let target = &line[q1 + 1..q1 + 1 + q2];
                        let stem = Path::new(target)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or(target);
                        if (target.starts_with("./") || target.starts_with("../"))
                            && known_modules.contains(stem)
                            && stem != self_mod
                        {
                            internal.insert(stem.to_string());
                        } else {
                            external.insert(target.to_string());
                        }
                    }
                }
            } else if line.starts_with("import ") && line.contains(" from ") {
                if let Some((_, after)) = line.split_once(" from ") {
                    let target = after.trim().trim_end_matches(';').trim_matches(['\'', '"']);
                    let stem = Path::new(target)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(target);
                    if (target.starts_with("./") || target.starts_with("../"))
                        && known_modules.contains(stem)
                        && stem != self_mod
                    {
                        internal.insert(stem.to_string());
                    } else {
                        external.insert(target.to_string());
                    }
                }
            }
        }
        SourceLang::C => {
            if let Some(rest) = line.strip_prefix("#include") {
                let r = rest.trim();
                if let Some(inner) = r.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
                    let stem = Path::new(inner)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    if !stem.is_empty() && stem != self_mod && known_modules.contains(stem) {
                        internal.insert(stem.to_string());
                    }
                } else if let Some(inner) = r.strip_prefix('<').and_then(|x| x.strip_suffix('>')) {
                    external.insert(inner.to_string());
                }
            }
        }
        SourceLang::Go => {
            if let Some(rest) = line.strip_prefix("import ") {
                let r = rest.trim().trim_matches('"');
                if !r.is_empty() && r != "(" {
                    let seg = r.split('/').last().unwrap_or(r);
                    if known_modules.contains(seg) && seg != self_mod {
                        internal.insert(seg.to_string());
                    } else {
                        external.insert(r.to_string());
                    }
                }
            }
        }
        SourceLang::Rust => {
            let clean = line.strip_prefix("pub ").unwrap_or(line).trim();
            if let Some(rest) = clean.strip_prefix("mod ") {
                let m = rest.trim_end_matches(';').trim();
                if !m.is_empty() && m != self_mod && known_modules.contains(m) {
                    internal.insert(m.to_string());
                }
            } else if let Some(rest) = clean.strip_prefix("use ") {
                let m = rest
                    .trim_end_matches(';')
                    .split("::")
                    .next()
                    .unwrap_or("")
                    .trim();
                if !m.is_empty() && m != "std" && m != self_mod {
                    if known_modules.contains(m) {
                        internal.insert(m.to_string());
                    } else if m != "crate" && m != "super" && m != "self" {
                        external.insert(m.to_string());
                    }
                }
            }
        }
        _ => {}
    }
}

fn detect_effects_and_bridges(
    line: &str,
    caps: &mut BTreeSet<String>,
    bridges: &mut BTreeSet<String>,
) {
    if line.contains("print(")
        || line.contains("console.log(")
        || line.contains("printf(")
        || line.contains("System.out.println(")
        || line.contains("System.out.print(")
        || line.contains("puts(")
        || line.contains("fmt.Print")
        || line.contains("println!(")
        || line.contains("print!(")
    {
        caps.insert("OutCap".to_string());
    }
    if line.contains("console.error(")
        || line.contains("fprintf(stderr")
        || line.contains("file=sys.stderr")
        || line.contains("eprintln!(")
        || line.contains("os.Stderr")
        || line.contains("System.err.")
    {
        caps.insert("ErrCap".to_string());
    }
    if line.contains("open(")
        || line.contains("readFileSync")
        || line.contains("readFile(")
        || line.contains("fopen(")
        || line.contains("Files.readString")
        || line.contains("os.ReadFile")
        || line.contains("fs::read_to_string")
    {
        caps.insert("FsReadCap".to_string());
    }
    if line.contains("writeFileSync")
        || line.contains("writeFile(")
        || line.contains("remove(")
        || line.contains("unlink(")
        || line.contains("os.WriteFile")
        || line.contains("fs::write")
    {
        caps.insert("FsCap".to_string());
    }
    if line.contains("os.environ")
        || line.contains("process.env")
        || line.contains("getenv(")
        || line.contains("System.getenv")
        || line.contains("os.Getenv")
        || line.contains("env::var")
    {
        caps.insert("EnvCap".to_string());
    }
    if line.contains("os.Stdin")
        || line.contains("io::stdin")
        || line.contains("bufio.NewScanner(os.Stdin)")
        || line.contains("sys.stdin.read(")
        || line.contains("sys.stdin.readline(")
        || line.contains("input(")
        || line.contains("scanf(")
        || line.contains("read_line(")
        || line.contains("Scanner(System.in)")
    {
        caps.insert("InCap".to_string());
    }
    if line.contains("time.time(")
        || line.contains("Date.now(")
        || line.contains("clock_gettime(")
        || line.contains("time.Now(")
        || line.contains("SystemTime::now")
    {
        caps.insert("ClockCap".to_string());
    }
    if line.contains("sys.argv")
        || line.contains("process.argv")
        || line.contains("int argc")
        || line.contains("os.Args")
        || line.contains("env::args")
    {
        caps.insert("SysArgs".to_string());
    }
    if line.contains("fetch(")
        || line.contains("requests.")
        || line.contains("http.")
        || line.contains("urllib")
        || line.contains("net/http")
        || line.contains("TcpStream")
        || line.contains("HttpURLConnection")
        || line.contains("socket(")
        || line.contains("curl")
    {
        caps.insert("NetCap".to_string());
        bridges.insert("http_net".to_string());
    }
    if line.contains("re.search(")
        || line.contains("re.match(")
        || line.contains("new RegExp")
        || line.contains("regcomp(")
        || line.contains(".match(/")
        || line.contains("regexp.")
        || line.contains("Regex::")
    {
        caps.insert("FfiCap".to_string());
        bridges.insert("regex".to_string());
    }
    // `hashlib.sha256` maps to native pure AXON `sha256_hex` (zero FFI bridge!).
    if line.contains("fnv1a") || line.contains("createHash") || line.contains("hashlib.md5") || line.contains("hashlib.sha1") || line.contains("hmac.") {
        caps.insert("FfiCap".to_string());
        bridges.insert("hash".to_string());
    }
    // Python `json.loads` maps to native pure AXON `json_get` (zero FFI bridge!).
    if line.contains("JSON.parse") || line.contains("json_get_int") || line.contains("json_get_str") {
        caps.insert("FfiCap".to_string());
        bridges.insert("json".to_string());
    }
    if line.contains("sqlite3") || line.contains("postgres") || line.contains("mysql") {
        caps.insert("FfiCap".to_string());
        bridges.insert("database".to_string());
    }
    if line.contains("threading") || line.contains("asyncio") || line.contains("pthread") {
        bridges.insert("concurrency".to_string());
    }
}

fn extract_go_func(line: &str) -> Option<(Option<String>, String)> {
    let rest = line.strip_prefix("func ")?;
    // Method: `func (r Type) Name(...)` or `func (r *Type) Name(...)`
    if let Some(after_recv) = rest.strip_prefix('(') {
        let close = after_recv.find(')')?;
        let recv = after_recv[..close].trim();
        let owner = recv
            .split_whitespace()
            .last()?
            .trim_start_matches('*')
            .to_string();
        let after = after_recv[close + 1..].trim();
        let p = after.find('(')?;
        let fname = after[..p].trim().to_string();
        if fname.is_empty() {
            None
        } else {
            Some((Some(owner), fname))
        }
    } else {
        let p = rest.find('(')?;
        let fname = rest[..p].trim().to_string();
        if fname.is_empty() {
            None
        } else {
            Some((None, fname))
        }
    }
}

fn extract_rust_fn(clean_line: &str) -> Option<String> {
    let rest = clean_line.strip_prefix("fn ")?;
    let p = rest.find('(')?;
    let name = rest[..p].split('<').next()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn extract_py_def(line: &str) -> Option<String> {
    let rest = line.strip_prefix("def ")?;
    let p = rest.find('(')?;
    let name = rest[..p].trim();
    if name.is_empty() { None } else { Some(name.to_string()) }
}

fn extract_c_like_fn_name(line: &str, lang: SourceLang) -> Option<String> {
    if line.starts_with("if")
        || line.starts_with("for")
        || line.starts_with("while")
        || line.starts_with("switch")
        || line.starts_with("return")
        || line.starts_with("else")
        || !line.contains('(')
        || !line.contains(')')
        || !line.contains('{')
        || line.starts_with("module.exports")
    {
        return None;
    }
    if lang == SourceLang::JsTs {
        if let Some(rest) = line.strip_prefix("function ") {
            let n = rest.split('(').next()?.trim();
            return (!n.is_empty()).then(|| n.to_string());
        }
        if let Some(rest) = line.strip_prefix("export function ") {
            let n = rest.split('(').next()?.trim();
            return (!n.is_empty()).then(|| n.to_string());
        }
        return None;
    }
    let header = line.split('{').next()?.trim();
    let paren = header.find('(')?;
    let before = header[..paren].trim();
    let name = before.split_whitespace().last()?.trim_start_matches('*');
    if name.is_empty() || name.contains('.') {
        None
    } else {
        Some(name.to_string())
    }
}

fn collect_calls(line: &str, out: &mut BTreeSet<String>) {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'(' {
            let mut s = i;
            while s > 0 && (bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_') {
                s -= 1;
            }
            if s < i {
                let name = &line[s..i];
                if !matches!(name, "if" | "for" | "while" | "return" | "def" | "function" | "class" | "switch") {
                    out.insert(name.to_string());
                }
            }
        }
    }
}

fn compute_readiness(files: &[FileAudit], primary: Option<SourceLang>, bridges: &BTreeSet<String>) -> u32 {
    if files.is_empty() {
        return 0;
    }
    let mut score: i32 = match primary {
        Some(l) if l.is_convertible() => 96,
        Some(_) => 65,
        None => 0,
    };
    for b in bridges {
        match b.as_str() {
            "regex" | "hash" | "json" => score -= 2,
            "http_net" | "database" => score -= 12,
            "concurrency" => score -= 15,
            _ => score -= 5,
        }
    }
    score.clamp(10, 100) as u32
}

pub fn format_audit_human(audit: &RepoAudit) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "axoning audit: {}", audit.display_source);
    let _ = writeln!(
        out,
        "  primary language : {}",
        audit.primary_lang.map(|l| l.name()).unwrap_or("Unknown")
    );
    let _ = writeln!(out, "  source files     : {} ({} lines)", audit.files.len(), audit.total_lines);
    let _ = writeln!(out, "  readiness score  : {}/100", audit.readiness_score);
    let caps: Vec<&str> = audit.capabilities.iter().map(|s| s.as_str()).collect();
    let _ = writeln!(
        out,
        "  capabilities     : [{}]",
        if caps.is_empty() { "pure".to_string() } else { caps.join(", ") }
    );
    let bridges: Vec<&str> = audit.bridges_needed.iter().map(|s| s.as_str()).collect();
    let _ = writeln!(
        out,
        "  FFI bridges      : [{}]",
        if bridges.is_empty() { "none".to_string() } else { bridges.join(", ") }
    );
    out.push_str("\nFiles:\n");
    for f in &audit.files {
        let fc: Vec<&str> = f.capabilities.iter().map(|s| s.as_str()).collect();
        let tag = if f.is_entrypoint {
            " [entry]"
        } else if f.is_test {
            " [test]"
        } else if f.is_header {
            " [header]"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "  - {} ({}, {} lines){} caps=[{}]",
            f.rel_path,
            f.lang.name(),
            f.lines,
            tag,
            fc.join(", ")
        );
    }
    out
}

pub fn format_audit_json(audit: &RepoAudit) -> String {
    let caps: Vec<String> = audit.capabilities.iter().map(|s| json_str(s)).collect();
    let bridges: Vec<String> = audit.bridges_needed.iter().map(|s| json_str(s)).collect();
    let ext: Vec<String> = audit.external_deps.iter().map(|s| json_str(s)).collect();
    let files: Vec<String> = audit
        .files
        .iter()
        .map(|f| {
            let fc: Vec<String> = f.capabilities.iter().map(|s| json_str(s)).collect();
            let ii: Vec<String> = f.internal_imports.iter().map(|s| json_str(s)).collect();
            let br: Vec<String> = f.bridges_needed.iter().map(|s| json_str(s)).collect();
            format!(
                "    {{\"path\": {}, \"module\": {}, \"lang\": {}, \"lines\": {}, \"entrypoint\": {}, \"imports\": [{}], \"capabilities\": [{}], \"bridges\": [{}]}}",
                json_str(&f.rel_path),
                json_str(&f.module_name),
                json_str(f.lang.name()),
                f.lines,
                if f.is_entrypoint { "true" } else { "false" },
                ii.join(", "),
                fc.join(", "),
                br.join(", ")
            )
        })
        .collect();
    format!(
        "{{\n  \"source\": {},\n  \"primary_language\": {},\n  \"file_count\": {},\n  \"total_lines\": {},\n  \"readiness_score\": {},\n  \"capabilities\": [{}],\n  \"bridges_needed\": [{}],\n  \"external_deps\": [{}],\n  \"files\": [\n{}\n  ]\n}}\n",
        json_str(&audit.display_source),
        json_str(audit.primary_lang.map(|l| l.name()).unwrap_or("Unknown")),
        audit.files.len(),
        audit.total_lines,
        audit.readiness_score,
        caps.join(", "),
        bridges.join(", "),
        ext.join(", "),
        files.join(",\n")
    )
}
