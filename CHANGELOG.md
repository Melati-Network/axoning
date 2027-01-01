# Changelog

All notable changes to **`axoning`** are documented in this file.

## v2.1.0 — 2027-01-01

### Token-Efficiency, Converter Bug Fixes & AXON v2.1 Alignment
- **AI-Compact Diagnostics (`src/axonc.rs`):** `parse_ai_json_fixes` now accepts both `--diag=ai-json` (`diagnostics`/`deterministic_fixes`) and `--diag=ai-compact` (`errors`/`fixes`).
- **Python & Rust Converter Fixes (`src/converter.rs`):** Fixed Rust `&&` vs `&` corruption in `translate_rust_expr`, fixed Python unary `not` (`replace_py_not` handling `not flag` and `not(x)`), added `elif(` handling, and added `normalize_py_strings` (`'...'`, `r"..."`, `r'...'` -> double-quoted strings).
- **v2.1 Prompts & Headers:** Updated `src/agent_prompt.rs` (`AXON v2.1`, `--fix --diag=ai-compact`, `Buffer.bytes`, capturing closures, `FfiCap` unsandboxed caveat), `src/converter.rs`, `src/ffi_bridge.rs`, `scripts/install-skill.sh`, and `.agents/skills/axoning/SKILL.md`.
- **Verified:** 21/21 `cargo test` (0 warnings).

## v2.0.0 — 2027-01-01

### Hardening, Security & Honest v2.0 Alignment
- **Honest Language Support:** Removed false Kotlin (`.kt`) claims from `scanner.rs`, `README.md`, and docs (`Java` matches `.java` only).
- **Compiler Bridge & JSON (`src/axonc.rs`):** Added `~/.local/bin/axonc` discovery, `axonc_check_fix` (`--fix --diag=ai-json`), nested `"span"` parsing in `parse_ai_json_fixes`, UTF-16 surrogate pair decoding, threaded stdin writer (fixes large-stdin deadlocks), and process timeout support.
- **Scanner, Planner & Converter:** Expanded `InCap`/`NetCap` detection, propagated capabilities across `Owner__method` calls, added `InCap`/`NetCap` to `order_caps`, wired `axonc check --fix` in repair loop, and made `replace_word` UTF-8 safe & single-quote aware.
- **Thread-Safe C99 FFI Bridge (`src/ffi_bridge.rs`):** Mutex-guarded regex caches, `__thread` rotating string buffer ring, and strict `-std=c99 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -pthread` compilation.
- **Verifier Safety (`src/verifier.rs`):** Added `--trust-verify-spec` allowlist guard, 30s per-case execution timeout, RAII cleanup for temp binaries, path traversal rejection on `check_files`, failure on missing `(None, None)` output files, and Node 22 `.ts` auto-detection.
- **Doctor & Distribution:** `axoning doctor` now uses `find_axonc()` and checks exit status strictly; POSIX `/bin/sh` + SHA-256 `install.sh`, SHA-256 `install.ps1` with `--tag` fallback, and CRLF-safe `SHA256SUMS.txt` in `release.yml`.
- **Verified:** 20/20 `cargo test` (0 warnings).

## v1.1.0 — 2027-01-01

### Ecosystem Distribution & Satellite Repos
- Aligned version strings and package manifests to `1.1.0` alongside `axon-lang` v1.1.0.
- Published companion satellite repositories: [`Melati-Network/homebrew-tap`](https://github.com/Melati-Network/homebrew-tap) (`brew install Melati-Network/tap/axoning`), [`Melati-Network/scoop-bucket`](https://github.com/Melati-Network/scoop-bucket) (`scoop install axoning`), and [`Melati-Network/setup-axon`](https://github.com/Melati-Network/setup-axon) (`with-axoning: true`).
- Tagged `v1.1.0` to trigger the 4-target prebuilt binary release workflow (`linux-x86_64`, `linux-arm64`, `macos-arm64`, `win64`).
- **Stage 6 (Added on `main`):** TypeScript typed `for`-loop stripping in `src/converter.rs` and 9th verified multi-file sample `samples/ts_budget/` (Node 22 native TS execution, zero C FFI bridge, `links = []`, 18/18 parity matrix in `docs/SHOWCASE.md`).

## v1.0.0 — 2027-01-01

### Core Migration Engine
- Zero-dependency repo-to-AXON migration engine (`audit`, `plan`, `convert`, `verify`, `migrate`, `prompt`, `version`).
- Kahn topological wave planner with whole-repo fixed-point capability propagation.
- Automatic C99 FFI bridge generation (`shims/axoning_bridge.c` + `shims/bridge.ax` + `libaxoning_bridge.so`).
- Byte-for-byte behavioral parity verification across W^X JIT and `--release-max` native C99 binaries.
- Cross-agent skill pack (AGY, Claude Code, Codex) and one-line installer.

### Stage 1 — Hardening
- Duplicate module stem collision-safe wave planning (`rel_path`-keyed topology).
- String-literal-safe transpiler rewrites and `int("42")` / `int(3.9)` conversion handling.
- 16-entry compiled POSIX regex cache in the C FFI bridge.
- Environment variable forwarding (`env`) in `axoning.verify.json`.

### Stage 2 — Go & Rust Parity + Expanded FFI Bridge
- Multi-file Go (`samples/go_stats/`, `__axoning_go__`) and Rust (`samples/rs_cipher/`, `__axoning_rustc__`) scanning, conversion, and parity verification.
- Rotating 8x4096B string ring in `shims/axoning_bridge.c` exposing `ax_json_get_str` and `ax_regex_find` (`extern "C" fn ... -> Str`).
- Direct file-aware deterministic auto-repair using `AiJsonFix.file`.

### Stage 3 — Java Parity, `axon.toml` Emission & Benchmarking
- Multi-file Java scanning, class/constructor/method/static-helper transpilation, and `__axoning_javac__` verification (`samples/java_orders/`).
- Automatic runnable `axon.toml` emission (with `[build].links`) in every converted project.
- Parity-gated head-to-head benchmark command (`axoning bench`).

### Stage 4 — Native Stdlib Lowering, `axoning doctor` & Release Automation
- Direct lowering of Python `hashlib.sha256`, `base64.b64encode`, `json.loads`, `sys.stdin.read`, `os.environ.get`, and `s[:n]` slices to pure/native AXON v1.0 (zero FFI bridge needed).
- 7th verified multi-file sample `samples/py_webhook/` (stdin + env + JSON + SHA-256 + Base64, `bridge=none`, `links = []`).
- Environment diagnostic command (`axoning doctor [--format=human|json]`).
- Expanded CI (all 7 samples `--release-max`), `CHANGELOG.md`, and tag-triggered GitHub Release workflow.

### Stage 5 — Multi-OS Distribution, Installers & Measured Showcase
- 4-target release matrix in `.github/workflows/release.yml` (`linux-x86_64`, `linux-arm64`, `macos-arm64`, `win64`) with combined `SHA256SUMS.txt`.
- Prebuilt binary installers (`scripts/install.sh`, `scripts/install.ps1`) and package manager manifests (`packaging/homebrew/axoning.rb`, `packaging/scoop/axoning.json`).
- 8th verified multi-file sample `samples/py_log_analyzer/` (stdin JSON + `EnvCap` + native `sha256_hex` + `base64_encode`, zero FFI bridge, `links = []`).
- Live showcase generator (`scripts/run_showcase.sh`) producing measured 8-sample × 2-mode parity matrix and benchmark in `docs/SHOWCASE.md`.

