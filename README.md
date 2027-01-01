# axoning

**A Zero-Dependency Repo-to-AXON Migration Engine with Whole-Repo Capability Propagation, Automatic C FFI Bridges, and 100% Behavioral Parity Verification.**

[![CI](https://github.com/Melati-Network/axoning/actions/workflows/ci.yml/badge.svg)](https://github.com/Melati-Network/axoning/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Dependencies: Zero](https://img.shields.io/badge/dependencies-0%20crates-brightgreen.svg)](./Cargo.toml)

Companion tool to **[`Melati-Network/axon-lang`](https://github.com/Melati-Network/axon-lang)**.

---

## Why `axoning`?

Rewriting an existing repository into a new language usually drops edge cases, third-party features, or subtle CLI behaviors. **`axoning`** keeps the core AXON compiler tiny and dependency-free while giving you a dedicated migration pipeline that refuses to lose features:

1. **Audit (`axoning audit`)** — Scans a local directory or Git URL, detects languages (`.py`, `.js`/`.ts`, `.c`/`.h`, `.java`/`.kt`, `.go`, `.rs`), internal vs. external dependencies, required AXON capabilities (`OutCap`, `ErrCap`, `FsReadCap`, `FsCap`, `EnvCap`, `ClockCap`, `NetCap`, `FfiCap`, `SysArgs`), and missing stdlib features needing C FFI bridges.
2. **Plan (`axoning plan`)** — Builds a **bottom-up topological wave plan** (leaf modules → entrypoint) using Kahn's sort and runs fixed-point call-graph capability propagation across the entire codebase.
3. **Convert + Auto C FFI Bridge (`axoning convert`)** — Transpiles multi-file Python, JS/TS, C, Java/Kotlin, Go, and Rust projects into clean AXON v1.0 (`import "<mod>.ax"`), auto-generates and compiles `shims/axoning_bridge.c` (`libaxoning_bridge.so` for POSIX regex match/find, FNV-1a hash, flat JSON int/str extraction), runs `axonc fmt -w`, and runs `axonc check --diag=ai-json` with direct file-aware deterministic auto-repair.
4. **Verify Parity (`axoning verify`)** — Executes identical scenarios on BOTH the original application and the migrated AXON project (W^X JIT or `--release-max` native binary), comparing `exit_code`, `stdout`, `stderr`, and output files byte-for-byte.
5. **AI Agent Brief (`axoning prompt`)** — Outputs a structured migration packet for **Antigravity (AGY)**, **Claude Code**, and **OpenAI Codex** to finish complex dynamic modules wave-by-wave.

---

## Quick Start

### 1. Install `axonc` and `axoning`

Prebuilt binary installer (Linux/macOS):

```bash
curl -fsSL https://raw.githubusercontent.com/Melati-Network/axon-lang/main/scripts/install.sh | bash
curl -fsSL https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install.sh | bash
```

Windows PowerShell:

```powershell
irm https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install.ps1 | iex
```

Package managers ([`homebrew-tap`](https://github.com/Melati-Network/homebrew-tap) & [`scoop-bucket`](https://github.com/Melati-Network/scoop-bucket)):

```bash
# macOS / Linux (Homebrew)
brew install Melati-Network/tap/axon-lang Melati-Network/tap/axoning

# Windows (Scoop)
scoop bucket add melati https://github.com/Melati-Network/scoop-bucket
scoop install axon-lang axoning
```

Or build from source with Cargo:

```bash
cargo install --git https://github.com/Melati-Network/axon-lang.git
cargo install --git https://github.com/Melati-Network/axoning.git
```

### 2. Migrate & Verify a Real Multi-File Project in One Command

```bash
# Python multi-file app (class/methods, file I/O, regex -> auto C FFI bridge)
axoning migrate samples/py_ledger -o /tmp/migrated_py

# Node.js multi-file app
axoning migrate samples/js_inventory -o /tmp/migrated_js

# C multi-file app (gcc vs AXON JIT + --release-max parity)
axoning migrate samples/c_metrics -o /tmp/migrated_c --release-max

# Go multi-file app (go build vs AXON JIT + --release-max parity)
axoning migrate samples/go_stats -o /tmp/migrated_go --release-max

# Java multi-file app (javac/java vs AXON JIT + --release-max parity)
axoning migrate samples/java_orders -o /tmp/migrated_java --release-max

# Python webhook signer (stdin + env + JSON + SHA-256 + Base64, zero FFI bridge!)
axoning migrate samples/py_webhook -o /tmp/migrated_webhook --release-max

# Python log analyzer (multi-file stdin JSON + env + SHA-256 + Base64, zero FFI bridge!)
axoning migrate samples/py_log_analyzer -o /tmp/migrated_log --release-max

# Head-to-head parity-gated benchmark (original vs AXON JIT vs --release-max)
axoning bench samples/py_ledger /tmp/migrated_py --iters 5

# Check available compiler & source-language verifier toolchains
axoning doctor
```

---

## AI Coding Agents (AGY, Claude Code, Codex) — One-Line Skill Install

```bash
# Install the `axoning` skill pack into AGY, Claude Code, Codex, and ~/.agents/skills
curl -fsSL https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install-skill.sh | bash

# Install skill pack + `axonc` + `axoning` globally
curl -fsSL https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install-skill.sh | bash -s -- --with-cli
```

---

## CLI Reference

| Command | Description |
| --- | --- |
| `axoning audit <path-or-git-url> [--format=human\|json]` | Scan repo, capabilities, deps, and FFI bridges |
| `axoning plan <path-or-git-url> [--format=human\|json]` | Bottom-up topological wave plan + capability contracts |
| `axoning convert <path-or-git-url> -o <out-dir> [--no-ffi]` | Multi-file AXON conversion + auto C FFI bridge + `axon.toml` + `axonc check` |
| `axoning verify <orig-dir> <axon-dir> [--spec <file>] [--release-max]` | Byte-for-byte behavioral parity check |
| `axoning bench <orig-dir> <axon-dir> [--spec <file>] [--iters N]` | Parity-gated head-to-head benchmark (orig vs JIT vs `--release-max`) |
| `axoning migrate <path-or-git-url> -o <out-dir> [--release-max]` | One-shot `audit` → `plan` → `convert` → `verify` |
| `axoning doctor [--format=human\|json]` | Check installed AXON & verifier toolchains |
| `axoning prompt <path-or-git-url>` | Generate AI-agent migration brief |
| `axoning version` | Print version & dependency status |

---

## Included Verified Multi-File Samples

| Sample | Language | Demonstrates |
| --- | --- | --- |
| [`samples/py_ledger/`](./samples/py_ledger/) | Python 3 | Multi-file imports, class → `struct` + methods, `FsReadCap`, POSIX regex via auto C FFI bridge |
| [`samples/py_webhook/`](./samples/py_webhook/) | Python 3 | `InCap` stdin, `EnvCap`, native `json_get` + `sha256_hex` + `base64_encode` (**zero FFI bridge**) |
| [`samples/py_log_analyzer/`](./samples/py_log_analyzer/) | Python 3 | Multi-file JSON log digest & badge encoder with `InCap`, `EnvCap`, native `sha256_hex` + `base64_encode` (**zero FFI bridge**) |
| [`samples/js_inventory/`](./samples/js_inventory/) | Node.js | CommonJS multi-file imports, loops, string/void inference |
| [`samples/ts_budget/`](./samples/ts_budget/) | TypeScript | Multi-file ES module imports (`.ts`), typed params/returns/for-loops (**zero FFI bridge**) |
| [`samples/c_metrics/`](./samples/c_metrics/) | C | Header + multi-file C, `printf`, JIT & `--release-max` parity vs `gcc` |
| [`samples/go_stats/`](./samples/go_stats/) | Go | Multi-file package, struct + method, slice loops, JIT & `--release-max` parity vs `go build` |
| [`samples/rs_cipher/`](./samples/rs_cipher/) | Rust | Multi-file module (`mod`/`use`), struct + `impl`, JIT & `--release-max` parity vs `rustc -O` |
| [`samples/java_orders/`](./samples/java_orders/) | Java | Multi-file classes (data class + static helper + `Main`), JIT & `--release-max` parity vs `javac`/`java` |

---

## Documentation

- **[Migration Showcase](./docs/SHOWCASE.md)** — Live measured 9-sample × 2-mode parity matrix & head-to-head benchmark (`./scripts/run_showcase.sh`).
- **[Migration Guide](./docs/GUIDE.md)** — `axoning.verify.json` spec, hybrid C FFI bridge strategy, and AI agent loop.
- **[Architecture](./docs/ARCHITECTURE.md)** — Scanner, Kahn topological planner, bridge generator, transpiler, and parity verifier internals.
