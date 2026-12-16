---
repo: graphula-lookup
schema: phases/v1
current_phase: M2-done
updated: 2026-12-16
updated_by: M2 diff-atlas blast-radius audit, multi-atlas N-D slice joins with cross-plane early-exit, and graphula-ml mine-boundary JSONL bridge verified locally

phases:
  - id: M0
    title: Exact 2D regime, cliff-band, partial-query, and counterfactual lookup engine
    status: done
    completed: 2026-12-15
    subphases:
      - id: M0.1
        title: Zero-dep Rust core, CLI, Go SDK, Python wrapper, and falsification benchmark
        status: done
  - id: M1
    title: C ABI, wasm32 target, and offline HTML regime/cliff explorer
    status: done
    completed: 2026-12-16
    subphases:
      - id: M1.1
        title: Batch RPC, session reload, zero-dep C ABI + wasm32 FFI, Python ctypes benchmark, and offline explorer
        status: done
  - id: M2
    title: Multi-atlas N-D slice joins and graphula-ml boundary mining bridge
    status: done
    completed: 2026-12-16
    subphases:
      - id: M2.1
        title: Policy diff-atlas audit, multi-atlas N-D slice joins with cross-plane early-exit, and mine-boundary bridge
        status: done
---

# Graphula-Lookup Delivery Ledger

| Phase | Title | Status | Gate |
|---|---|---|---|
| `M0` | Exact 2D regime, cliff-band, partial-query, and counterfactual lookup engine | `done` | `hack/acceptance/m0.sh` |
| `M1` | C ABI, wasm32 target, and offline HTML regime/cliff explorer | `done` | `hack/acceptance/m1.sh` |
| `M2` | Multi-atlas N-D slice joins and graphula-ml boundary mining bridge | `done` | `hack/acceptance/m2.sh` |
