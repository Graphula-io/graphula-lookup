---
repo: graphula-lookup
schema: phases/v1
current_phase: M4-done
updated: 2026-12-17
updated_by: M4 production checked-i128 3D CSR grid k-NN, 3D rollout diff, certified 3D counterfactual, serve --cond3d, stateful FFI/SDKs, and 581k UCI Forest Covertype real-world benchmark verified locally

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
  - id: M3
    title: Conditional 3D slabs, zero-friction rule-table compiler, and offline z-slider explorer
    status: done
    completed: 2026-12-16
    subphases:
      - id: M3.1
        title: Linear CSV/JSON rule-table compiler, conditional 3D (x, y) | z slabs with partial early-exit, z-slider HTML workbench, and FFI/WASM/Go/Python wrappers
        status: done
  - id: M4
    title: Production Conditional 3D engine and real-world 581k UCI Forest Covertype benchmark
    status: done
    completed: 2026-12-17
    subphases:
      - id: M4.1
        title: Fast i128 3D classifier + CSR spatial k-NN, cond3d-diff/counterfactual/bench/serve, stateful FFI/WASM/Go/Python SDKs, and 581k covtype benchmark vs DuckDB, SQLite, and cKDTree
        status: done
---

# Graphula-Lookup Delivery Ledger

| Phase | Title | Status | Gate |
|---|---|---|---|
| `M0` | Exact 2D regime, cliff-band, partial-query, and counterfactual lookup engine | `done` | `hack/acceptance/m0.sh` |
| `M1` | C ABI, wasm32 target, and offline HTML regime/cliff explorer | `done` | `hack/acceptance/m1.sh` |
| `M2` | Multi-atlas N-D slice joins and graphula-ml boundary mining bridge | `done` | `hack/acceptance/m2.sh` |
| `M3` | Conditional 3D slabs, zero-friction rule-table compiler, and offline z-slider explorer | `done` | `hack/acceptance/m3.sh` |
| `M4` | Production Conditional 3D engine and real-world 581k UCI Forest Covertype benchmark | `done` | `hack/acceptance/m4.sh` |
