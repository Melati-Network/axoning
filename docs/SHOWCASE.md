# axoning v1.0 Migration Showcase (Real Measured Results)

Generated live by `./scripts/run_showcase.sh` on Linux x86-64.

## 1. Full 9-Sample Parity Matrix (18/18 Runs)

| Sample | Language | JIT Parity | `--release-max` Parity | Native Binary Size |
| :--- | :--- | :--- | :--- | ---: |
| `samples/py_ledger` | `py` | `100.0%` | `100.0%` | 21648 B |
| `samples/js_inventory` | `js` | `100.0%` | `100.0%` | 16680 B |
| `samples/ts_budget` | `ts` | `100.0%` | `100.0%` | 16672 B |
| `samples/c_metrics` | `c` | `100.0%` | `100.0%` | 16664 B |
| `samples/go_stats` | `go` | `100.0%` | `100.0%` | 16712 B |
| `samples/rs_cipher` | `rs` | `100.0%` | `100.0%` | 16584 B |
| `samples/java_orders` | `java` | `100.0%` | `100.0%` | 16800 B |
| `samples/py_webhook` | `py` | `100.0%` | `100.0%` | 25184 B |
| `samples/py_log_analyzer` | `py` | `100.0%` | `100.0%` | 25184 B |

## 2. Head-to-Head Benchmark (`samples/py_ledger`, `--iters 3`)

```text
axoning bench (3 iterations, parity=100.0%):
  original:         avg=164.13 ms  min=162.92 ms
  axon jit:         avg=3.59 ms  min=3.32 ms  (45.75x vs orig)
  axon release-max: avg=1.46 ms  min=1.41 ms  (112.22x vs orig)
```

## 3. Zero-Bridge Native Lowering Highlights

- `samples/py_webhook` and `samples/py_log_analyzer` migrate Python `sys.stdin.read()`, `os.environ.get()`, `json.loads()`, `hashlib.sha256().hexdigest()`, `base64.b64encode().decode()`, and `[:n]` slices directly to native AXON v1.0 built-ins with **zero C FFI bridge** (`links = []`).
