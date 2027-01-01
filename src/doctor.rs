//! Environment health diagnostics (`axoning doctor`).

use std::fmt::Write as _;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct ToolStatus {
    pub name: &'static str,
    pub available: bool,
    pub version: String,
    pub role: &'static str,
}

#[derive(Clone, Debug)]
pub struct DoctorReport {
    pub all_core_ok: bool,
    pub tools: Vec<ToolStatus>,
}

fn probe(bin: &'static str, args: &[&str], role: &'static str) -> ToolStatus {
    match Command::new(bin).args(args).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let line = stdout
                .lines()
                .chain(stderr.lines())
                .map(|l| l.trim())
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_string();
            ToolStatus {
                name: bin,
                available: out.status.success(),
                version: if line.is_empty() { "unknown".to_string() } else { line },
                role,
            }
        }
        Err(_) => ToolStatus {
            name: bin,
            available: false,
            version: "missing".to_string(),
            role,
        },
    }
}

fn probe_axonc() -> ToolStatus {
    match crate::axonc::find_axonc() {
        Ok(path) => {
            match Command::new(&path).arg("version").output() {
                Ok(out) => {
                    let line = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .chain(String::from_utf8_lossy(&out.stderr).lines())
                        .map(|l| l.trim().to_string())
                        .find(|l| !l.is_empty())
                        .unwrap_or_else(|| "unknown".to_string());
                    ToolStatus {
                        name: "axonc",
                        available: out.status.success(),
                        version: format!("{line} ({})", path.display()),
                        role: "core compiler (required)",
                    }
                }
                Err(_) => ToolStatus {
                    name: "axonc",
                    available: false,
                    version: "missing".to_string(),
                    role: "core compiler (required)",
                },
            }
        }
        Err(_) => ToolStatus {
            name: "axonc",
            available: false,
            version: "missing".to_string(),
            role: "core compiler (required)",
        },
    }
}

pub fn run_doctor() -> DoctorReport {
    let tools = vec![
        probe_axonc(),
        probe("gcc", &["--version"], "C99 / FFI bridge (required)"),
        probe("git", &["--version"], "repo cloning & deps"),
        probe("python3", &["--version"], "Python verifier"),
        probe("node", &["--version"], "JS/TS verifier"),
        probe("go", &["version"], "Go verifier"),
        probe("rustc", &["--version"], "Rust verifier"),
        probe("javac", &["-version"], "Java compiler verifier"),
        probe("java", &["-version"], "Java runtime verifier"),
    ];
    let all_core_ok = tools
        .iter()
        .filter(|t| t.name == "axonc" || t.name == "gcc")
        .all(|t| t.available);
    DoctorReport { all_core_ok, tools }
}

pub fn format_doctor_human(rep: &DoctorReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "axoning doctor:");
    for t in &rep.tools {
        let badge = if t.available { "OK" } else { "MISSING" };
        let _ = writeln!(out, "  [{badge:<7}] {:<8} ({}) — {}", t.name, t.role, t.version);
    }
    let _ = writeln!(
        out,
        "\nstatus: {}",
        if rep.all_core_ok { "ready" } else { "missing core toolchain" }
    );
    out
}

pub fn format_doctor_json(rep: &DoctorReport) -> String {
    let items: Vec<String> = rep
        .tools
        .iter()
        .map(|t| {
            format!(
                "    {{\"name\": {}, \"available\": {}, \"role\": {}, \"version\": {}}}",
                crate::axonc::json_str(t.name),
                if t.available { "true" } else { "false" },
                crate::axonc::json_str(t.role),
                crate::axonc::json_str(&t.version)
            )
        })
        .collect();
    format!(
        "{{\n  \"status\": \"{}\",\n  \"all_core_ok\": {},\n  \"tools\": [\n{}\n  ]\n}}\n",
        if rep.all_core_ok { "ok" } else { "error" },
        if rep.all_core_ok { "true" } else { "false" },
        items.join(",\n")
    )
}
