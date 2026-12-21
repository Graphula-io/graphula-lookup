---
repo: graphula-lookup
schema: phases/v1
current_phase: M10-done
updated: 2026-12-20
updated_by: M10 zero-dep convex-query, split-conformal calibrate (box/diamond/hull 8-gon), coarse-to-fine tier-eval, deterministic text facet extractor with provenance, and showcase NL-bar cleanup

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
  - id: M5
    title: Zero-backend interactive WASM showcase and news/archive triage pack
    status: done
    completed: 2026-12-17
    subphases:
      - id: M5.1
        title: Clean-room news/archive 3D fixtures, static + single-file zero-import WASM playground (news 3D, live CSV 2D compiler, covtype 3D + 581k scorecard), and acceptance gate
        status: done
  - id: M6
    title: Soundness hardening, anisotropic SoA 3D/2D CSR grids, streaming diff, and held-out benchmark gate
    status: done
    completed: 2026-12-18
    subphases:
      - id: M6.1
        title: P0 rational/3D FFI hardening, water-filling anisotropic 3D/2D SoA CSR with exact min-LB box expansion, zero-DOM streaming JSONL & columnar array cond3d-diff, Tab 2/parser/WASM showcase fixes, and M6 held-out benchmark gate
        status: done
  - id: M7
    title: Rare-bucket fast path, live incremental policy updates, and box-through-cliff uncertainty
    status: done
    completed: 2026-12-18
    subphases:
      - id: M7.1
        title: Rare-bucket flat SoA scan with selectivity-aware tag filtering, diff-guided incremental update_atlas/update_spec reusing untouched buckets, exact box_query/box_query3d across CLI/FFI/WASM/Go/Python, and M7 benchmark gate
        status: done
  - id: M8
    title: Feature-row batch-eval, stdin input, and 2D named-axis JSONL parsing
    status: done
    completed: 2026-12-20
    subphases:
      - id: M8.1
        title: Nested {id, circumstances, params, uncertainty} batch-eval routing point/partial/box/partial_box with compare drift filtering, --records - / --input - stdin support, 2D named-axis JSONL parsing, and WASM/C/Go/Python bindings
        status: done
  - id: M9
    title: Upgraded WASM showcase and conformal LLM escalation demo
    status: done
    completed: 2026-12-20
    subphases:
      - id: M9.1
        title: Interactive uncertainty box overlay, live update_spec/update_atlas threshold slider, Tab 4 batch-eval LLM escalation simulator, and stdlib split-conformal demo script
        status: done
  - id: M10
    title: Zero-dep convex-query, conformal calibrate, tiers, and extract
    status: done
    completed: 2026-12-20
    subphases:
      - id: M10.1
        title: Exact convex polygon queries, split-conformal box/diamond/8-gon hull calibration, coarse-to-fine discrete tiers, deterministic text facet extractor with byte-offset provenance, and showcase scenario-bar cleanup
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
| `M5` | Zero-backend interactive WASM showcase and news/archive triage pack | `done` | `hack/acceptance/m5.sh` |
| `M6` | Soundness hardening, anisotropic SoA 3D/2D CSR grids, streaming diff, and held-out benchmark gate | `done` | `hack/acceptance/m6.sh` |
| `M7` | Rare-bucket fast path, live incremental policy updates, and box-through-cliff uncertainty | `done` | `hack/acceptance/m7.sh` |
| `M8` | Feature-row batch-eval, stdin input, and 2D named-axis JSONL parsing | `done` | `hack/acceptance/m8.sh` |
| `M9` | Upgraded WASM showcase and conformal LLM escalation demo | `done` | `hack/acceptance/m9.sh` |
| `M10` | Zero-dep convex-query, conformal calibrate, tiers, and extract | `done` | `hack/acceptance/m10.sh` |
