use std::fs;
use std::path::PathBuf;
use std::process::Command;

use graphula_lookup_core::{parse_json, JsonValue, MOLECULE_SCHEMA_V1};

fn lookup_bin() -> &'static str {
    env!("CARGO_BIN_EXE_graphula-lookup")
}

fn sibling_graphula_bin_and_fixture() -> Option<(PathBuf, PathBuf)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let graphula_root = root.join("../graphula");
    let bin = if let Some(env_bin) = std::env::var_os("GRAPHULA_BIN") {
        PathBuf::from(env_bin)
    } else {
        let rel = graphula_root.join("target/release/graphula");
        if rel.is_file() {
            rel
        } else {
            graphula_root.join("target/debug/graphula")
        }
    };
    let fixture = graphula_root.join("fixtures/multi-signal-scoring.json");
    if bin.is_file() && fixture.is_file() {
        Some((bin, fixture))
    } else {
        None
    }
}

fn json_field<'a>(v: &'a JsonValue, key: &str) -> &'a JsonValue {
    match v {
        JsonValue::Object(m) => m
            .get(key)
            .unwrap_or_else(|| panic!("missing key '{}' in {:?}", key, v)),
        other => panic!("expected object for key '{}', got {:?}", key, other),
    }
}

#[test]
fn molecule_eval_rejects_raw_float_queries_and_invalid_flags_fail_closed() {
    let tmp = std::env::temp_dir().join(format!(
        "graphula-lookup-molecule-float-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let graph_path = tmp.join("tiny-graph.json");
    fs::write(
        &graph_path,
        r#"{"schema":"graphula/v1","id":"tiny-g","params":[{"name":"x","unit":"u","min":"0","max":"100"}],"circumstances":[],"nodes":[{"id":"out","expr":{"op":"sym","value":"ok"}}]}"#,
    )
    .unwrap();
    let queries_path = tmp.join("bad.jsonl");
    fs::write(&queries_path, "{\"id\":\"q1\",\"point\":{\"x\":1.5}}\n").unwrap();

    // Raw float query fails closed.
    let out = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            graph_path.to_str().unwrap(),
            "--axes",
            "x",
            "--input",
            queries_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run molecule-eval");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("raw IEEE-754 float"),
        "expected raw float rejection, got: {}",
        stderr
    );

    // Non-positive --tile-width 0 fails closed.
    let tw_err = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            graph_path.to_str().unwrap(),
            "--input",
            queries_path.to_str().unwrap(),
            "--tile-width",
            "0",
        ])
        .output()
        .expect("run tile-width 0");
    assert!(!tw_err.status.success());
    assert!(String::from_utf8_lossy(&tw_err.stderr).contains("strictly positive"));

    // Zero --capacity 0 fails closed.
    let cap_err = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            graph_path.to_str().unwrap(),
            "--input",
            queries_path.to_str().unwrap(),
            "--capacity",
            "0",
        ])
        .output()
        .expect("run capacity 0");
    assert!(!cap_err.status.success());
    assert!(String::from_utf8_lossy(&cap_err.stderr).contains("capacity"));

    // Conflicting output modes --json + --jsonl fail closed.
    let mode_err = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            graph_path.to_str().unwrap(),
            "--input",
            queries_path.to_str().unwrap(),
            "--json",
            "--jsonl",
        ])
        .output()
        .expect("run conflicting modes");
    assert!(!mode_err.status.success());
    assert!(String::from_utf8_lossy(&mode_err.stderr).contains("at most one"));

    // Wrong snapshot kind passed to --cache-in fails closed.
    let bad_snap = tmp.join("wrong_kind.json");
    fs::write(
        &bad_snap,
        format!(
            r#"{{"schema":"{}","kind":"molecule_eval","atoms":[],"bonds":[]}}"#,
            MOLECULE_SCHEMA_V1
        ),
    )
    .unwrap();
    let snap_err = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            graph_path.to_str().unwrap(),
            "--input",
            queries_path.to_str().unwrap(),
            "--cache-in",
            bad_snap.to_str().unwrap(),
            "--stats-only",
        ])
        .output()
        .expect("run wrong snapshot kind");
    assert!(!snap_err.status.success());
    assert!(String::from_utf8_lossy(&snap_err.stderr).contains("molecule_cache"));

    // Cross-graph --cache-in snapshot fails closed.
    let other_snap = tmp.join("other_graph_cache.json");
    fs::write(
        &other_snap,
        format!(
            r#"{{"schema":"{}","kind":"molecule_cache","graph_id":"different-graph","atoms":[],"bonds":[]}}"#,
            MOLECULE_SCHEMA_V1
        ),
    )
    .unwrap();
    let cross_err = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            graph_path.to_str().unwrap(),
            "--input",
            queries_path.to_str().unwrap(),
            "--cache-in",
            other_snap.to_str().unwrap(),
            "--stats-only",
        ])
        .output()
        .expect("run cross-graph cache-in");
    assert!(!cross_err.status.success());
    assert!(String::from_utf8_lossy(&cross_err.stderr).contains("does not match"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn molecule_eval_end_to_end_4d_process_boundary_and_warm_cache_parity() {
    let Some((graphula_bin, fixture)) = sibling_graphula_bin_and_fixture() else {
        // Sibling `graphula` binary is optional in standalone builds; core unit tests still
        // cover the full two-tier LRU molecule cache offline.
        return;
    };

    let tmp = std::env::temp_dir().join(format!(
        "graphula-lookup-molecule-e2e-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    // 7 queries across 4D space (alert_threshold, weight_a, weight_b, weight_c):
    // q1: cold miss -> review cell (50, 30, 25, 15), solid core r=4
    // q2: inside review solid core (53, 27, 22, 12) -> SolidCore hit!
    // q3: inside review solid core corner (54, 26, 21, 11) -> SolidCore hit!
    // q4: outside solid core (|wc-15|=10 > 4) yet inside review polytope (50, 30, 25, 25) -> PolytopeShell hit!
    // q5: cross wall #3 into clear cell (55, 25, 20, 10) -> Miss + discovers 1-hop bond!
    // q6: inside clear cell -> cached hit!
    // q7: return to review cell solid core (48, 32, 26, 16) -> SolidCore hit!
    let queries_path = tmp.join("queries.jsonl");
    let cache_path = tmp.join("cache.json");
    fs::write(
        &queries_path,
        concat!(
            "{\"id\":\"q1\",\"point\":{\"alert_threshold\":\"50\",\"weight_a\":\"30\",\"weight_b\":\"25\",\"weight_c\":\"15\"}}\n",
            "{\"id\":\"q2\",\"point\":{\"alert_threshold\":\"53\",\"weight_a\":\"27\",\"weight_b\":\"22\",\"weight_c\":\"12\"}}\n",
            "{\"id\":\"q3\",\"point\":{\"alert_threshold\":\"54\",\"weight_a\":\"26\",\"weight_b\":\"21\",\"weight_c\":\"11\"}}\n",
            "{\"id\":\"q4\",\"point\":{\"alert_threshold\":\"50\",\"weight_a\":\"30\",\"weight_b\":\"25\",\"weight_c\":\"25\"}}\n",
            "{\"id\":\"q5\",\"point\":{\"alert_threshold\":\"55\",\"weight_a\":\"25\",\"weight_b\":\"20\",\"weight_c\":\"10\"}}\n",
            "{\"id\":\"q6\",\"point\":{\"alert_threshold\":\"55\",\"weight_a\":\"25\",\"weight_b\":\"20\",\"weight_c\":\"10\"}}\n",
            "{\"id\":\"q7\",\"point\":{\"alert_threshold\":\"48\",\"weight_a\":\"32\",\"weight_b\":\"26\",\"weight_c\":\"16\"}}\n"
        ),
    )
    .unwrap();

    let out = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            fixture.to_str().unwrap(),
            "--axes",
            "weight_a,weight_b,weight_c,alert_threshold",
            "--param",
            "signal_a=80",
            "--param",
            "signal_b=40",
            "--param",
            "signal_c=20",
            "--param",
            "signal_d=10",
            "--output",
            "weighted_score",
            "--output",
            "verdict",
            "--input",
            queries_path.to_str().unwrap(),
            "--capacity",
            "16",
            "--graphula-bin",
            graphula_bin.to_str().unwrap(),
            "--cache-out",
            cache_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run molecule-eval e2e");

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed = parse_json(&String::from_utf8(out.stdout).unwrap()).expect("valid JSON");
    assert_eq!(
        json_field(&parsed, "schema"),
        &JsonValue::Str(MOLECULE_SCHEMA_V1.to_string())
    );
    let stats = json_field(&parsed, "stats");
    assert_eq!(json_field(stats, "total_queries"), &JsonValue::Int(7));
    assert_eq!(json_field(stats, "cache_misses"), &JsonValue::Int(2));
    assert_eq!(json_field(stats, "total_hits"), &JsonValue::Int(5));
    assert_eq!(json_field(stats, "solid_core_hits"), &JsonValue::Int(4));
    assert_eq!(json_field(stats, "polytope_shell_hits"), &JsonValue::Int(1));
    // Bidirectional 1-hop molecule bonds: review -> clear (q4->q5) and clear -> review (q6->q7).
    assert_eq!(json_field(stats, "discovered_bonds"), &JsonValue::Int(2));

    // Differential check: every single cached item's verdict and weighted_score must match
    // direct `graphula eval` bit-for-bit!
    let JsonValue::Array(items) = json_field(&parsed, "items") else {
        panic!("expected items array");
    };
    assert_eq!(items.len(), 7);
    for item in items {
        let pt = json_field(item, "point").as_obj().unwrap();
        let ev = Command::new(&graphula_bin)
            .args([
                "eval",
                fixture.to_str().unwrap(),
                "--param",
                "signal_a=80",
                "--param",
                "signal_b=40",
                "--param",
                "signal_c=20",
                "--param",
                "signal_d=10",
                "--param",
                &format!(
                    "alert_threshold={}",
                    pt["alert_threshold"].as_str().unwrap()
                ),
                "--param",
                &format!("weight_a={}", pt["weight_a"].as_str().unwrap()),
                "--param",
                &format!("weight_b={}", pt["weight_b"].as_str().unwrap()),
                "--param",
                &format!("weight_c={}", pt["weight_c"].as_str().unwrap()),
                "--output",
                "weighted_score",
                "--output",
                "verdict",
                "--json",
            ])
            .output()
            .expect("run direct graphula eval");
        assert!(ev.status.success());
        let direct = parse_json(&String::from_utf8(ev.stdout).unwrap()).unwrap();
        let direct_outs = json_field(&direct, "outputs");
        let cached_outs = json_field(item, "outputs");
        assert_eq!(
            json_field(json_field(cached_outs, "verdict"), "value"),
            json_field(json_field(direct_outs, "verdict"), "sym"),
            "verdict mismatch on {:?}",
            item
        );
        let cached_score = json_field(json_field(cached_outs, "weighted_score"), "value")
            .as_exact_rat()
            .unwrap();
        let direct_score = json_field(json_field(direct_outs, "weighted_score"), "value")
            .as_exact_rat()
            .unwrap();
        assert_eq!(
            cached_score, direct_score,
            "weighted_score mismatch on {:?}",
            item
        );
    }

    // Re-run with `--cache-in`: ZERO subprocess calls (7/7 hits, 0 misses), even with a
    // bogus --graphula-bin proving no subprocess was spawned!
    let warm_out = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            fixture.to_str().unwrap(),
            "--axes",
            "weight_a,weight_b,weight_c,alert_threshold",
            "--param",
            "signal_a=80",
            "--param",
            "signal_b=40",
            "--param",
            "signal_c=20",
            "--param",
            "signal_d=10",
            "--output",
            "weighted_score",
            "--output",
            "verdict",
            "--input",
            queries_path.to_str().unwrap(),
            "--cache-in",
            cache_path.to_str().unwrap(),
            "--graphula-bin",
            "nonexistent-graphula-binary-must-not-be-invoked",
            "--json",
        ])
        .output()
        .expect("run warm molecule-eval");
    assert!(
        warm_out.status.success(),
        "warm cache should not invoke subprocess; stderr: {}",
        String::from_utf8_lossy(&warm_out.stderr)
    );
    let warm_parsed = parse_json(&String::from_utf8(warm_out.stdout).unwrap()).unwrap();
    let warm_stats = json_field(&warm_parsed, "stats");
    assert_eq!(json_field(warm_stats, "cache_misses"), &JsonValue::Int(0));
    assert_eq!(json_field(warm_stats, "total_hits"), &JsonValue::Int(7));

    // Warm restart WITH `--tile-width 2`: pre-warms center tiles into KV so pure tiles hit
    // `pure_tile_kv` directly without spawning `graphula` on cached atoms.
    let warm_kv_queries = tmp.join("warm_kv_queries.jsonl");
    fs::write(
        &warm_kv_queries,
        "{\"id\":\"q1\",\"point\":{\"alert_threshold\":\"50\",\"weight_a\":\"30\",\"weight_b\":\"25\",\"weight_c\":\"15\"}}\n\
         {\"id\":\"q1_near\",\"point\":{\"alert_threshold\":\"51\",\"weight_a\":\"31\",\"weight_b\":\"24\",\"weight_c\":\"14\"}}\n",
    )
    .unwrap();
    let warm_kv_out = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            fixture.to_str().unwrap(),
            "--axes",
            "weight_a,weight_b,weight_c,alert_threshold",
            "--param",
            "signal_a=80",
            "--param",
            "signal_b=40",
            "--param",
            "signal_c=20",
            "--param",
            "signal_d=10",
            "--output",
            "weighted_score",
            "--output",
            "verdict",
            "--input",
            warm_kv_queries.to_str().unwrap(),
            "--cache-in",
            cache_path.to_str().unwrap(),
            "--tile-width",
            "2",
            "--graphula-bin",
            "nonexistent-graphula-binary-must-not-be-invoked",
            "--json",
        ])
        .output()
        .expect("run warm kv molecule-eval");
    assert!(
        warm_kv_out.status.success(),
        "warm kv cache should not invoke subprocess; stderr: {}",
        String::from_utf8_lossy(&warm_kv_out.stderr)
    );
    let warm_kv_parsed = parse_json(&String::from_utf8(warm_kv_out.stdout).unwrap()).unwrap();
    let warm_kv_stats = json_field(&warm_kv_parsed, "stats");
    assert_eq!(
        json_field(warm_kv_stats, "cache_misses"),
        &JsonValue::Int(0)
    );
    assert_eq!(
        json_field(warm_kv_stats, "pure_tile_kv_hits"),
        &JsonValue::Int(2)
    );

    // Streaming `--jsonl --tile-width 2`:
    // Include q8=(51,31,24,14) inside q1=(50,30,25,15)'s pure tile [50,52)x[30,32)x[24,26)x[14,16),
    // while q5/q6=(55,25,20,10) sits in a cliff-straddling tile (must NOT falsely certify pure!).
    let stream_queries = tmp.join("stream_queries.jsonl");
    let mut stream_body = fs::read_to_string(&queries_path).unwrap();
    stream_body.push_str(
        "{\"id\":\"q8\",\"point\":{\"alert_threshold\":\"51\",\"weight_a\":\"31\",\"weight_b\":\"24\",\"weight_c\":\"14\"}}\n",
    );
    fs::write(&stream_queries, stream_body).unwrap();
    let stream_out = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            fixture.to_str().unwrap(),
            "--axes",
            "weight_a,weight_b,weight_c,alert_threshold",
            "--param",
            "signal_a=80",
            "--param",
            "signal_b=40",
            "--param",
            "signal_c=20",
            "--param",
            "signal_d=10",
            "--output",
            "weighted_score",
            "--output",
            "verdict",
            "--input",
            stream_queries.to_str().unwrap(),
            "--tile-width",
            "2",
            "--graphula-bin",
            graphula_bin.to_str().unwrap(),
            "--jsonl",
        ])
        .output()
        .expect("run streaming jsonl molecule-eval");
    assert!(
        stream_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&stream_out.stderr)
    );
    let stream_text = String::from_utf8(stream_out.stdout).unwrap();
    let lines: Vec<&str> = stream_text.lines().collect();
    assert_eq!(lines.len(), 9, "expected 8 item lines + 1 summary line");
    let q6_line = parse_json(lines[5]).expect("valid q6 line");
    assert_ne!(
        json_field(&q6_line, "hit_tier"),
        &JsonValue::Str("pure_tile_kv".to_string()),
        "cliff-straddling tile must never falsely certify pure_tile_kv"
    );
    let q8_line = parse_json(lines[7]).expect("valid q8 line");
    assert_eq!(
        json_field(&q8_line, "hit_tier"),
        &JsonValue::Str("pure_tile_kv".to_string()),
        "q8 in q1's pure tile must hit pure_tile_kv in O(1)"
    );
    let summary = parse_json(lines[8]).expect("valid summary line");
    assert_eq!(
        json_field(&summary, "kind"),
        &JsonValue::Str("molecule_eval_summary".to_string())
    );
    let sstats = json_field(&summary, "stats");
    assert_eq!(json_field(sstats, "total_queries"), &JsonValue::Int(8));
    assert_eq!(
        json_field(sstats, "tile_width"),
        &JsonValue::Str("2".to_string())
    );
    let pure_hits = match json_field(sstats, "pure_tile_kv_hits") {
        JsonValue::Int(n) => *n,
        other => panic!("expected int pure_tile_kv_hits, got {:?}", other),
    };
    assert!(
        pure_hits >= 1,
        "expected >=1 pure_tile_kv hit, got {}",
        pure_hits
    );

    // `--stats-only` with warm cache emits exactly 1 summary line with zero subprocess calls,
    // including an off-center tile inside cached atoms.
    let stats_out = Command::new(lookup_bin())
        .args([
            "molecule-eval",
            "--graph",
            fixture.to_str().unwrap(),
            "--axes",
            "weight_a,weight_b,weight_c,alert_threshold",
            "--param",
            "signal_a=80",
            "--param",
            "signal_b=40",
            "--param",
            "signal_c=20",
            "--param",
            "signal_d=10",
            "--output",
            "weighted_score",
            "--output",
            "verdict",
            "--input",
            stream_queries.to_str().unwrap(),
            "--cache-in",
            cache_path.to_str().unwrap(),
            "--tile-width",
            "2",
            "--graphula-bin",
            "nonexistent-graphula-binary-must-not-be-invoked",
            "--stats-only",
        ])
        .output()
        .expect("run stats-only warm molecule-eval");
    assert!(
        stats_out.status.success(),
        "stats-only warm cache with off-center tiles must not spawn subprocess; stderr: {}",
        String::from_utf8_lossy(&stats_out.stderr)
    );
    let stats_text = String::from_utf8(stats_out.stdout).unwrap();
    let stats_lines: Vec<&str> = stats_text.lines().collect();
    assert_eq!(stats_lines.len(), 1, "stats-only must emit exactly 1 line");
    let stats_summary = parse_json(stats_lines[0]).expect("valid stats-only summary JSON");
    assert_eq!(
        json_field(&stats_summary, "kind"),
        &JsonValue::Str("molecule_eval_summary".to_string())
    );
    assert_eq!(
        json_field(json_field(&stats_summary, "stats"), "cache_misses"),
        &JsonValue::Int(0)
    );

    let _ = fs::remove_dir_all(&tmp);
}
