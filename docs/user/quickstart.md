# Quickstart

> Looking for `tier-eval`, `calibrate`, `convex-query`, `extract`, `cond3d-*`, `mine-boundary`, or `molecule-eval`? See the **[Mode Playbook (Problem → Command)](mode-playbook.md)**.

## 1. Build

```sh
cargo build --release -p graphula-lookup-cli
```

## 2. Locate & Cliff-Safe Neighbors (`0%` Cliff Violations)

```sh
./target/release/graphula-lookup locate \
  --atlas fixtures/tiered-slo-atlas2d.json \
  --records fixtures/sample-records.jsonl \
  --x 10 --y 10 --k 5 --json
```

## 3. Partial-Query Early Exit (`determined` vs. `unresolved`)

```sh
# error_rate_bps = 80 (>= 75 ceiling) locks verdict="shed" without knowing load_pct:
./target/release/graphula-lookup partial \
  --atlas fixtures/tiered-slo-atlas2d.json \
  --records fixtures/sample-records.jsonl \
  --y 80 --json

# load_pct = 50 leaves 4 verdicts open and returns exact cliff thresholds:
./target/release/graphula-lookup partial \
  --atlas fixtures/tiered-slo-atlas2d.json \
  --records fixtures/sample-records.jsonl \
  --x 50 --json
```

## 4. Cliff-Band & Certified Counterfactual

```sh
./target/release/graphula-lookup cliff-band \
  --atlas fixtures/tiered-slo-atlas2d.json \
  --records fixtures/sample-records.jsonl \
  --eps 5 --limit 10 --json

./target/release/graphula-lookup counterfactual \
  --atlas fixtures/tiered-slo-atlas2d.json \
  --records fixtures/sample-records.jsonl \
  --x 5 --y 5 --target shed --k 3 --json
```

## 5. Compile Any `graphula/v1` Policy Into an Atlas

```sh
./target/release/graphula-lookup compile-atlas \
  --graph fixtures/tiered-slo-policy.json \
  --axis-x load_pct --min-x 0 --max-x 100 \
  --axis-y error_rate_bps --min-y 0 --max-y 100 \
  --output verdict \
  --graphula-bin ../graphula/target/release/graphula \
  --out /tmp/tiered-slo-atlas2d.json
```
