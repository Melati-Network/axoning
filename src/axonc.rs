//! Bridge to the `axonc` compiler CLI plus minimal zero-dependency JSON helpers.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct CmdOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug)]
pub struct AiJsonFix {
    pub code: String,
    pub file: Option<String>,
    pub line: usize,
    pub col: usize,
    pub len: usize,
    pub message: String,
    pub replace_with: Option<String>,
}

/// Locate the `axonc` compiler binary across env, PATH, sibling repos, and cargo bin.
pub fn find_axonc() -> Result<PathBuf, String> {
    if let Ok(env_bin) = std::env::var("AXONC_BIN") {
        let p = PathBuf::from(&env_bin);
        if p.is_file() {
            return Ok(p);
        }
    }

    if let Ok(out) = Command::new("axonc").arg("version").output() {
        if out.status.success() {
            return Ok(PathBuf::from("axonc"));
        }
    }

    let mut candidates = vec![
        PathBuf::from("../axon-lang/target/release/axonc"),
        PathBuf::from("/opt/cargo/bin/axonc"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        let hp = PathBuf::from(home);
        candidates.push(hp.join(".local/bin/axonc"));
        candidates.push(hp.join(".cargo/bin/axonc"));
    }
    if let Ok(cargo_home) = std::env::var("CARGO_HOME") {
        candidates.push(PathBuf::from(cargo_home).join("bin/axonc"));
    }

    for c in candidates {
        if c.is_file() {
            return Ok(c);
        }
    }
    Err("could not locate `axonc`. Install it with `cargo install --git https://github.com/Melati-Network/axon-lang.git` or set `AXONC_BIN`.".to_string())
}

pub fn axonc_check_json(file: &Path) -> Result<(bool, String), String> {
    let bin = find_axonc()?;
    let out = Command::new(bin)
        .args(["check"])
        .arg(file)
        .arg("--diag=ai-json")
        .output()
        .map_err(|e| format!("failed to run `axonc check`: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    Ok((out.status.success(), stdout))
}

pub fn axonc_check_fix(file: &Path) -> Result<(bool, String), String> {
    let bin = find_axonc()?;
    let out = Command::new(bin)
        .args(["check"])
        .arg(file)
        .args(["--fix", "--diag=ai-json"])
        .output()
        .map_err(|e| format!("failed to run `axonc check --fix`: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    Ok((out.status.success(), stdout))
}

pub fn axonc_fmt_write(file: &Path) -> Result<(), String> {
    let bin = find_axonc()?;
    let out = Command::new(bin)
        .args(["fmt", "-w"])
        .arg(file)
        .output()
        .map_err(|e| format!("failed to run `axonc fmt`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`axonc fmt` failed on {}: {}",
            file.display(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

pub fn axonc_run(
    file: &Path,
    cwd: &Path,
    link_libs: &[PathBuf],
    args: &[String],
    stdin_data: Option<&str>,
    env_vars: &[(String, String)],
) -> Result<CmdOutput, String> {
    let bin = find_axonc()?;
    let mut cmd = Command::new(bin);
    cmd.current_dir(cwd).arg("run").arg(file);
    for lib in link_libs {
        cmd.arg("--link").arg(lib);
    }
    if !args.is_empty() {
        cmd.arg("--");
        for a in args {
            cmd.arg(a);
        }
    }
    for (k, v) in env_vars {
        cmd.env(k, v);
    }
    run_cmd_with_stdin(cmd, stdin_data)
}

pub fn axonc_test(path: &Path, link_libs: &[PathBuf]) -> Result<(bool, String), String> {
    let bin = find_axonc()?;
    let mut cmd = Command::new(bin);
    cmd.arg("test").arg(path).arg("--diag=ai-json");
    for lib in link_libs {
        cmd.arg("--link").arg(lib);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run `axonc test`: {e}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
    ))
}

pub fn axonc_build_release_max(
    file: &Path,
    out_bin: &Path,
    link_libs: &[PathBuf],
) -> Result<(), String> {
    let bin = find_axonc()?;
    let mut cmd = Command::new(bin);
    cmd.arg("build").arg(file).arg("-o").arg(out_bin).arg("--release-max");
    for lib in link_libs {
        cmd.arg("--link").arg(lib);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run `axonc build --release-max`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`axonc build --release-max` failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

pub fn run_cmd_with_stdin(cmd: Command, stdin_data: Option<&str>) -> Result<CmdOutput, String> {
    run_cmd_with_stdin_timeout(cmd, stdin_data, None)
}

pub fn run_cmd_with_stdin_timeout(
    mut cmd: Command,
    stdin_data: Option<&str>,
    timeout: Option<std::time::Duration>,
) -> Result<CmdOutput, String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::Instant;

    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;

    let stdin_handle = if let Some(data) = stdin_data {
        let owned = data.as_bytes().to_vec();
        child.stdin.take().map(|mut si| {
            std::thread::spawn(move || {
                let _ = si.write_all(&owned);
            })
        })
    } else {
        None
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = if let Some(limit) = timeout {
        loop {
            match child.try_wait().map_err(|e| format!("wait failed: {e}"))? {
                Some(st) => break st,
                None => {
                    if start.elapsed() >= limit {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_thread.join();
                        let _ = err_thread.join();
                        if let Some(h) = stdin_handle {
                            let _ = h.join();
                        }
                        return Err(format!("command timed out after {}s", limit.as_secs()));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    } else {
        child.wait().map_err(|e| format!("wait failed: {e}"))?
    };

    if let Some(h) = stdin_handle {
        let _ = h.join();
    }
    let stdout_bytes = out_thread.join().unwrap_or_default();
    let stderr_bytes = err_thread.join().unwrap_or_default();

    Ok(CmdOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout_bytes).to_string(),
        stderr: String::from_utf8_lossy(&stderr_bytes).to_string(),
    })
}

// ---------- Zero-dependency JSON helpers ----------

pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Find the slice immediately after `:` for a top-level key inside a JSON object,
/// skipping string literals and nested objects/arrays so keys inside values never match.
fn find_top_level_key_value<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let trimmed = obj.trim();
    let bytes = trimmed.as_bytes();
    if bytes.first() != Some(&b'{') {
        return None;
    }
    let mut i = 1usize;
    let mut depth = 0i32;
    let mut expect_key = true;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let b = bytes[i];
        if depth == 0 && b == b'}' {
            break;
        }
        if b == b'"' {
            let (s, consumed) = parse_json_string(&trimmed[i..])?;
            i += consumed;
            if depth == 0 && expect_key {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b':' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if s == key {
                        return Some(&trimmed[i..]);
                    }
                    expect_key = false;
                }
            }
            continue;
        }
        match b {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = (depth - 1).max(0),
            b',' if depth == 0 => expect_key = true,
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn json_get_str(obj: &str, key: &str) -> Option<String> {
    let val = find_top_level_key_value(obj, key)?;
    if val.starts_with('"') {
        parse_json_string(val).map(|(s, _)| s)
    } else {
        None
    }
}

pub fn json_get_usize(obj: &str, key: &str) -> Option<usize> {
    let val = find_top_level_key_value(obj, key)?;
    let digits: String = val.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        digits.parse::<usize>().ok()
    } else {
        None
    }
}

pub fn parse_json_string(s: &str) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'/' => out.push('/'),
                b'b' => out.push('\x08'),
                b'f' => out.push('\x0c'),
                b'u' if i + 4 < bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 5]).ok()?;
                    if let Ok(code) = u16::from_str_radix(hex, 16) {
                        i += 4;
                        if (0xD800..=0xDBFF).contains(&code)
                            && i + 6 < bytes.len()
                            && bytes[i + 1] == b'\\'
                            && bytes[i + 2] == b'u'
                        {
                            let lo_hex = std::str::from_utf8(&bytes[i + 3..i + 7]).ok()?;
                            if let Ok(lo) = u16::from_str_radix(lo_hex, 16) {
                                if (0xDC00..=0xDFFF).contains(&lo) {
                                    let cp = 0x10000
                                        + (((code as u32 - 0xD800) << 10)
                                            | (lo as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(cp) {
                                        out.push(ch);
                                    }
                                    i += 6;
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    } else {
                        i += 4;
                    }
                }
                other => out.push(other as char),
            }
            i += 1;
        } else if b == b'"' {
            return Some((out, i + 1));
        } else {
            let ch = s[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

/// Split top-level JSON array items `[ { ... }, { ... } ]` cleanly.
pub fn split_json_array_objects(arr: &str) -> Vec<String> {
    let trimmed = arr.trim();
    let inner = match trimmed.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        Some(s) => s,
        None => return Vec::new(),
    };
    let mut items = Vec::new();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let mut start: Option<usize> = None;
    for (i, ch) in inner.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => {
                if depth == 0 {
                    start = Some(i);
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    if let Some(s) = start.take() {
                        items.push(inner[s..=i].to_string());
                    }
                }
            }
            _ => {}
        }
    }
    items
}

fn extract_balanced<'a>(after: &'a str, open: char, close: char) -> Option<&'a str> {
    if !after.starts_with(open) {
        return None;
    }
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for (i, ch) in after.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(&after[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn json_extract_array<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let after = find_top_level_key_value(obj, key)?;
    extract_balanced(after, '[', ']')
}

pub fn json_extract_object<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let after = find_top_level_key_value(obj, key)?;
    extract_balanced(after, '{', '}')
}

pub fn json_parse_string_map(obj: &str) -> Vec<(String, String)> {
    let trimmed = obj.trim();
    let Some(inner) = trimmed.strip_prefix('{').and_then(|r| r.strip_suffix('}')) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut rest = inner.trim();
    while !rest.is_empty() {
        let Some((k, ck)) = parse_json_string(rest) else {
            break;
        };
        rest = rest[ck..].trim_start();
        let Some(after_colon) = rest.strip_prefix(':') else {
            break;
        };
        rest = after_colon.trim_start();
        let Some((v, cv)) = parse_json_string(rest) else {
            break;
        };
        out.push((k, v));
        rest = rest[cv..].trim_start();
        if let Some(r) = rest.strip_prefix(',') {
            rest = r.trim_start();
        } else {
            break;
        }
    }
    out
}

pub fn json_parse_string_array(arr: &str) -> Vec<String> {
    let trimmed = arr.trim();
    let Some(inner) = trimmed.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut rest = inner.trim();
    while !rest.is_empty() {
        if let Some((s, consumed)) = parse_json_string(rest) {
            out.push(s);
            rest = rest[consumed..].trim_start();
            if let Some(r) = rest.strip_prefix(',') {
                rest = r.trim_start();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    out
}

/// Extract deterministic fixes from `axonc check --diag=ai-json` or `--diag=ai-compact`.
pub fn parse_ai_json_fixes(json: &str) -> Vec<AiJsonFix> {
    let Some(arr) = json_extract_array(json, "diagnostics")
        .or_else(|| json_extract_array(json, "errors"))
    else {
        return Vec::new();
    };
    let mut fixes = Vec::new();
    for obj in split_json_array_objects(arr) {
        let code = json_get_str(&obj, "code").unwrap_or_default();
        let file = json_get_str(&obj, "file");
        let message = json_get_str(&obj, "message").unwrap_or_default();
        let span_obj = json_extract_object(&obj, "span").unwrap_or(obj.as_str());
        let line = json_get_usize(span_obj, "line")
            .or_else(|| json_get_usize(&obj, "line"))
            .unwrap_or(0);
        let col = json_get_usize(span_obj, "col")
            .or_else(|| json_get_usize(&obj, "col"))
            .unwrap_or(0);
        let len = json_get_usize(span_obj, "len")
            .or_else(|| json_get_usize(&obj, "len"))
            .unwrap_or(0);
        let replace_with = json_extract_array(&obj, "deterministic_fixes")
            .or_else(|| json_extract_array(&obj, "fixes"))
            .and_then(|fa| split_json_array_objects(fa).into_iter().next())
            .and_then(|fobj| json_get_str(&fobj, "replace_with"));
        fixes.push(AiJsonFix {
            code,
            file,
            line,
            col,
            len,
            message,
            replace_with,
        });
    }
    fixes
}
