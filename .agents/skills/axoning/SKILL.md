---
name: axoning
description: >-
  Use this skill whenever migrating, converting, auditing, planning, or
  verifying parity of an existing repository, application, or multi-file
  program (Python, JS/TS, C, Java, Go, Rust) into AXON v1.0 using `axoning`.
---

# AXONING Skill — Repo-to-AXON Migration & Parity Verification

`axoning` migrates whole multi-file repositories and CLI applications into **AXON v1.0** without dropping features by combining:
1. Repository audit & capability graph extraction (`axoning audit`)
2. Bottom-up topological wave planning (`axoning plan`)
3. Multi-file transpilation + automatic C99 FFI bridge (`axoning convert`)
4. Byte-for-byte behavioral parity verification (`axoning verify`)

For the detailed agentic repair workflow and `axoning.verify.json` schema, read [references/workflow.md](./references/workflow.md).

## 1. CLI Check & Doctor

```bash
command -v axoning || curl -fsSL https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install.sh | bash
command -v axonc   || curl -fsSL https://raw.githubusercontent.com/Melati-Network/axon-lang/main/scripts/install.sh | bash
axoning doctor     # verify axonc, gcc, git, python3, node, go, rustc, javac, java
```

## 2. Standard Migration Loop

1. **Audit** the source repo (local path or Git URL):
   `axoning audit <repo> --format=json`
2. **Plan** bottom-up topological waves and propagated capability contracts:
   `axoning plan <repo> --format=json`
3. **Convert** into a multi-file AXON v1.0 project (with native stdlib lowering where available, automatic C FFI bridge only when needed, and runnable `axon.toml`):
   `axoning convert <repo> -o <out-dir>`
   *(Or run steps 1–4 in one shot with `axoning migrate <repo> -o <out-dir>`.)*
4. **Repair any remaining diagnostics** using `axonc check <out-dir>/main.ax --diag=ai-json`:
   - Apply every `deterministic_fixes` entry.
   - Prefer native AXON v1.0 built-ins (`sha256_hex`, `base64_encode`/`base64_decode`, `json_get`/`json_escape`, `NetCap.http_get`/`http_post`, `InCap`, `EnvCap`) with zero FFI bridge (`links = []`).
   - Preserve any remaining external library behavior via `shims/axoning_bridge.c` (`extern "C"` guarded by `FfiCap`/`SysCaps`) — **never delete features**.
5. **Verify 100% behavioral parity** against the original app:
   `axoning verify <orig-dir> <out-dir> [--release-max] --format=json`
   Stop only when `"parity_percent": 100.0` and `"failed": 0`.
6. **Benchmark (optional, parity-gated)** original vs AXON JIT vs `--release-max`:
   `axoning bench <orig-dir> <out-dir> [--iters 5] --format=json`
7. **Format** output canonically:
   `axonc fmt -w <out-dir>`

## 3. Rules to Guarantee Zero Lost Features

- Lower Python `hashlib.sha256(...).hexdigest()`, `base64.b64encode(...).decode()`, `json.loads(...)` / `obj["key"]`, `sys.stdin.read()` / `readline()`, `os.environ.get(...)`, and `s[:n]` slices directly to native AXON stdlib with zero C bridge.
- Never drop regex, hashing, JSON parsing, networking, or database logic — wrap only stdlib features not yet native in `shims/*.c` and call them through `extern "C"` with `FfiCap` or `SysCaps`.
- Keep all capabilities explicit (`OutCap`, `ErrCap`, `InCap`, `FsReadCap`, `FsCap`, `EnvCap`, `ClockCap`, `NetCap`, `FfiCap`).
- Converted projects include `axon.toml` so `axonc check` and `axonc run` work inside `<out-dir>` without extra flags.
- Verified reference samples (`samples/`, see `docs/SHOWCASE.md` and `scripts/run_showcase.sh`): `py_ledger`, `js_inventory`, `ts_budget` (zero FFI bridge), `c_metrics`, `go_stats`, `rs_cipher`, `java_orders`, `py_webhook` (zero FFI bridge), and `py_log_analyzer` (zero FFI bridge).
- Prebuilt binaries are configured for 4 targets (`linux-x86_64`, `linux-arm64`, `macos-arm64`, `win64`) in `.github/workflows/release.yml`, with `scripts/install.sh`, `scripts/install.ps1`, Homebrew, and Scoop manifests.
- For complex dynamic repos, run `axoning prompt <repo>` to generate a wave-by-wave migration brief and finish each wave from Wave 0 (leaves) up to `main.ax`.
