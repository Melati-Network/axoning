# AXONING Workflow & `axoning.verify.json` Reference

## 1. `axoning.verify.json` Schema

Place `axoning.verify.json` in the root of the original repository (or pass `--spec <path>`):

```json
{
  "orig_cmd": ["python3", "main.py"],
  "cases": [
    {
      "name": "default_run",
      "args": ["--mode", "summary"],
      "stdin": "",
      "check_files": ["out/report.txt"]
    }
  ]
}
```

For C projects, set `"orig_cmd": ["gcc", "main.c", "stats.c"]` — `axoning verify` automatically compiles the original binary before running parity checks.

## 2. Automatic C99 FFI Bridge (`shims/axoning_bridge.c`)

When `axoning audit` detects features outside AXON v1.0's core stdlib (`regex`, `hash`, `json`), `axoning convert` automatically emits and builds:
- `shims/axoning_bridge.c` (POSIX `<regex.h>`, FNV-1a 64-bit hash, flat JSON int extractor)
- `shims/bridge.ax` (`extern "C"` declarations)
- `shims/libaxoning_bridge.so` (`gcc -shared -fPIC -O2`)

And `axoning verify` automatically passes `--link shims/libaxoning_bridge.so` to `axonc run` / `axonc build --release-max`.

## 3. Agentic Repair Checklist

1. Run `axonc check <out-dir>/main.ax --diag=ai-json`.
2. Fix `E_CAP_DENIED` by threading explicit capabilities (`out: OutCap`, `fs: FsReadCap`, `ffi: FfiCap`) down from `main(sys: SysCaps)`.
3. Fix `E_TRY_CONTEXT` by matching `Res[T, E]` or extracting a helper returning `Res[T, E]`.
4. Ensure Perceus containers (`Map`, `List`) are reassigned (`m = m.set(k, v)`).
5. Re-run `axoning verify <orig-dir> <out-dir> --format=json` until `"parity_percent": 100.0`.
