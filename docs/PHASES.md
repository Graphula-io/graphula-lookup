---
repo: graphula-lookup
schema: phases/v1
current_phase: M0-done
updated: 2026-12-15
updated_by: M0 exact 2D regime index, CLI, CGO_ENABLED=0 Go SDK, Python wrapper, and 100k/1M falsification benchmark verified locally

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
    status: planned
  - id: M2
    title: Multi-atlas N-D slice joins and graphula-ml boundary mining bridge
    status: planned
---

# Graphula-Lookup Delivery Ledger

| Phase | Title | Status | Gate |
|---|---|---|---|
| `M0` | Exact 2D regime, cliff-band, partial-query, and counterfactual lookup engine | `done` | `hack/acceptance/m0.sh` |
| `M1` | C ABI, wasm32 target, and offline HTML regime/cliff explorer | `planned` | `hack/acceptance/m1.sh` |
| `M2` | Multi-atlas N-D slice joins and graphula-ml boundary mining bridge | `planned` | `hack/acceptance/m2.sh` |
