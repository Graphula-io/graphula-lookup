use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::process::{self, Command};

use graphula_lookup_core::{
    calibrate_2d, calibrate_3d, compare_feature_rows_2d, compare_feature_rows_3d, diff_atlases,
    diff_cond3d_jsonl, eval_feature_rows_2d, eval_feature_rows_3d, eval_tier_rows_2d,
    eval_tier_rows_3d, export_cond3d_html, export_diff_html, export_explorer_html,
    extract_facets_from_text, mine_boundary, molecule_summary_json, parse_alpha,
    parse_cal_pairs_jsonl, parse_feature_rows_jsonl, parse_json, parse_molecule_query_line,
    parse_multi_records_jsonl, parse_polygon_json, parse_records_3d_jsonl,
    parse_records_jsonl_for_atlas, parse_tier_rows_jsonl, rat_to_string, run_benchmark,
    run_cond3d_benchmark, sha256_hex, Atlas2D, CalShape, CombineMode, Cond3DIndex, Cond3DSpec,
    ExplorerOptions, ExtractSchema, InMemoryTileKv, JsonValue, MoleculeCache, MoleculeEvalContext,
    MoleculeEvalReport, MultiAtlasIndex, PartialAxis, Rat, RegimeIndex, RuleSpec2D, SliceSpec,
    SubprocessCellExtractor, TierCodebook, DEFAULT_MOLECULE_CAPACITY, GRAPHULA_SCHEMA_V1,
    LOOKUP_SCHEMA_V1, MULTI_SCHEMA_V1, VERSION,
};

fn usage() {
    eprintln!(
        "graphula-lookup {} — exact regime, cliff-band, partial-query & counterfactual lookup\n\
         \n\
         Usage:\n\
           graphula-lookup version [--json]\n\
           graphula-lookup compile-atlas --graph <graph.json> --axis-x <name> --min-x <q> --max-x <q> --axis-y <name> --min-y <q> --max-y <q> --output <node> [--param k=v]... [--graphula-bin <bin>] --out <atlas.json>\n\
           graphula-lookup compile-rules --rules <rules.json|rules.csv> [--out <atlas.json>] [--json]\n\
           graphula-lookup cond3d-slice --spec <cond3d.json> (--z <q> | --x <q> | --y <q>) [--out-atlas <atlas.json>] [--json]\n\
           graphula-lookup cond3d-locate --spec <cond3d.json> [--records <records3d.jsonl|->] --x <q> --y <q> --z <q> [--k N] [--tag T] [--json]\n\
           graphula-lookup cond3d-partial --spec <cond3d.json> [--x <q>] [--y <q>] [--z <q>] [--json]\n\
           graphula-lookup cond3d-box --spec <cond3d.json> ((--x-min <q> --x-max <q> --y-min <q> --y-max <q> --z-min <q> --z-max <q>) | (--x <q> --dx <q> --y <q> --dy <q> --z <q> --dz <q>)) [--json]\n\
           graphula-lookup cond3d-diff --old-spec <v1.json> --new-spec <v2.json> --records <records3d.jsonl|-> [--eps <q>] [--limit N] [--json]\n\
           graphula-lookup cond3d-counterfactual --spec <cond3d.json> [--records <records3d.jsonl|->] --x <q> --y <q> --z <q> --target <verdict> [--k N] [--json]\n\
           graphula-lookup cond3d-bench --spec <cond3d.json> [--n-records N] [--n-queries Q] [--json]\n\
           graphula-lookup export-cond3d-html --spec <cond3d.json> [--records <records3d.jsonl|->] [--steps N] --out <cond3d.html>\n\
           graphula-lookup locate --atlas <atlas.json> [--records <records.jsonl|->] --x <q> --y <q> [--k N] [--tag T] [--json]\n\
           graphula-lookup partial --atlas <atlas.json> [--records <records.jsonl|->] (--x <q> | --y <q>) [--json]\n\
           graphula-lookup box-query --atlas <atlas.json> ((--x-min <q> --x-max <q> --y-min <q> --y-max <q>) | (--x <q> --dx <q> --y <q> --dy <q>)) [--json]\n\
           graphula-lookup convex-query --atlas <atlas.json> (--polygon '<json>' | --polygon-file <path|->) [--json]\n\
           graphula-lookup calibrate (--dim 2 --axis-x <x> --axis-y <y> [--shape box|diamond|hull] | --dim 3 --axis-x <x> --axis-y <y> --axis-z <z>) --input <cal.jsonl|-> --alpha <q> [--json]\n\
           graphula-lookup tier-eval (--atlas <atlas.json> | --spec <cond3d.json>) --tiers <tiers.json> --input <rows.jsonl|-> [--json]\n\
           graphula-lookup extract --schema <schema.json> --input <doc.txt|-> [--id <id>] [--atlas <atlas.json> | --spec <cond3d.json>] [--json]\n\
           graphula-lookup batch-eval (--atlas <atlas.json> | --spec <cond3d.json>) [--compare <v2.json>] --input <rows.jsonl|-> [--drifted-only] [--json]\n\
           graphula-lookup cliff-band --atlas <atlas.json> --records <records.jsonl|-> --eps <q> [--limit N] [--json]\n\
           graphula-lookup counterfactual --atlas <atlas.json> [--records <records.jsonl|->] --x <q> --y <q> --target <verdict> [--k N] [--json]\n\
           graphula-lookup diff-atlas --old-atlas <v1.json> --new-atlas <v2.json> --records <records.jsonl|-> [--eps <q>] [--limit N] [--out-html <diff.html>] [--json]\n\
           graphula-lookup multi-locate --manifest <multi.json> [--records <multi.jsonl|->] [--axis k=v]... [--circumstance k=v]... [--k N] [--json]\n\
           graphula-lookup multi-partial --manifest <multi.json> [--axis k=v]... [--circumstance k=v]... [--json]\n\
           graphula-lookup molecule-eval --graph <graph.json> --input <queries.jsonl|-> [--axes p1,p2,...] [--output <node>]... [--param k=v]... [--circumstance k=v]... [--capacity N] [--tile-width <q>] [--no-param-bounds] [--strict-missing] [--graphula-bin <bin>] [--cache-in <cache.json>] [--cache-out <cache.json>] [--jsonl | --stats-only | --json]\n\
           graphula-lookup mine-boundary --atlas <atlas.json> --records <records.jsonl|-> --eps <q> [--limit N] [--target <verdict>] [--k N] [--jsonl | --json] [--out <file>]\n\
           graphula-lookup export-html --atlas <atlas.json> [--records <records.jsonl|->] [--eps <q>] [--query-x <q> --query-y <q>] [--k N] [--partial-x <q> | --partial-y <q>] [--target <verdict>] [--max-points N] --out <explorer.html>\n\
           graphula-lookup stats --atlas <atlas.json> [--records <records.jsonl>] [--json]\n\
           graphula-lookup serve --atlas <atlas.json> [--records <records.jsonl>] --jsonl\n\
           graphula-lookup bench --atlas <atlas.json> --n-records <N> --n-queries <Q> [--eps <q>] [--json]",
        VERSION
    );
}

fn load_atlas(path: &str) -> Result<Atlas2D, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read atlas '{}': {}", path, e))?;
    Atlas2D::from_json_str(&raw).map_err(|e| format!("failed to parse atlas '{}': {}", path, e))
}

fn read_text_or_stdin(path: &str, label: &str) -> Result<String, String> {
    if path == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read {} from stdin: {}", label, e))?;
        Ok(buf)
    } else {
        fs::read_to_string(path).map_err(|e| format!("failed to read {} '{}': {}", label, path, e))
    }
}

fn load_index(atlas_path: &str, records_path: Option<&str>) -> Result<RegimeIndex, String> {
    let atlas = load_atlas(atlas_path)?;
    let records = match records_path {
        Some(p) => {
            let raw = read_text_or_stdin(p, "records")?;
            parse_records_jsonl_for_atlas(&raw, &atlas).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    Ok(RegimeIndex::build(atlas, &records))
}

fn next_arg<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("{} requires a value", flag))
}

fn cmd_version(args: &[String]) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    if as_json {
        let mut m = BTreeMap::new();
        m.insert(
            "name".to_string(),
            JsonValue::Str("graphula-lookup".to_string()),
        );
        m.insert("version".to_string(), JsonValue::Str(VERSION.to_string()));
        m.insert(
            "schemas".to_string(),
            JsonValue::Array(vec![
                JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
                JsonValue::Str(GRAPHULA_SCHEMA_V1.to_string()),
            ]),
        );
        println!("{}", JsonValue::Object(m).to_json_string());
    } else {
        println!(
            "graphula-lookup {} (schemas: {}, {})",
            VERSION, LOOKUP_SCHEMA_V1, GRAPHULA_SCHEMA_V1
        );
    }
    Ok(())
}

fn cmd_compile_atlas(args: &[String]) -> Result<(), String> {
    let mut graph: Option<String> = None;
    let mut axis_x: Option<String> = None;
    let mut min_x: Option<String> = None;
    let mut max_x: Option<String> = None;
    let mut axis_y: Option<String> = None;
    let mut min_y: Option<String> = None;
    let mut max_y: Option<String> = None;
    let mut output: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut graphula_bin = env::var("GRAPHULA_BIN").unwrap_or_else(|_| "graphula".to_string());
    let mut params: Vec<String> = Vec::new();
    let mut max_cells: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--graph" => graph = Some(next_arg(args, &mut i, "--graph")?.to_string()),
            "--axis-x" => axis_x = Some(next_arg(args, &mut i, "--axis-x")?.to_string()),
            "--min-x" => min_x = Some(next_arg(args, &mut i, "--min-x")?.to_string()),
            "--max-x" => max_x = Some(next_arg(args, &mut i, "--max-x")?.to_string()),
            "--axis-y" => axis_y = Some(next_arg(args, &mut i, "--axis-y")?.to_string()),
            "--min-y" => min_y = Some(next_arg(args, &mut i, "--min-y")?.to_string()),
            "--max-y" => max_y = Some(next_arg(args, &mut i, "--max-y")?.to_string()),
            "--output" => output = Some(next_arg(args, &mut i, "--output")?.to_string()),
            "--out" => out_path = Some(next_arg(args, &mut i, "--out")?.to_string()),
            "--graphula-bin" => {
                graphula_bin = next_arg(args, &mut i, "--graphula-bin")?.to_string()
            }
            "--param" => params.push(next_arg(args, &mut i, "--param")?.to_string()),
            "--max-cells" => max_cells = Some(next_arg(args, &mut i, "--max-cells")?.to_string()),
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let g = graph.ok_or("compile-atlas requires --graph")?;
    let ax = axis_x.ok_or("compile-atlas requires --axis-x")?;
    let mx0 = min_x.ok_or("compile-atlas requires --min-x")?;
    let mx1 = max_x.ok_or("compile-atlas requires --max-x")?;
    let ay = axis_y.ok_or("compile-atlas requires --axis-y")?;
    let my0 = min_y.ok_or("compile-atlas requires --min-y")?;
    let my1 = max_y.ok_or("compile-atlas requires --max-y")?;
    let out_node = output.ok_or("compile-atlas requires --output")?;
    let dest = out_path.ok_or("compile-atlas requires --out")?;

    let mut cmd = Command::new(&graphula_bin);
    cmd.args([
        "atlas2d", &g, "--axis-x", &ax, "--min-x", &mx0, "--max-x", &mx1, "--axis-y", &ay,
        "--min-y", &my0, "--max-y", &my1, "--output", &out_node, "--json",
    ]);
    if let Some(mc) = max_cells {
        cmd.args(["--max-cells", &mc]);
    }
    for p in params {
        cmd.args(["--param", &p]);
    }
    let res = cmd
        .output()
        .map_err(|e| format!("failed to invoke '{}': {}", graphula_bin, e))?;
    if !res.status.success() {
        return Err(format!(
            "graphula atlas2d failed ({}): {}",
            res.status,
            String::from_utf8_lossy(&res.stderr).trim()
        ));
    }
    let stdout_str = String::from_utf8(res.stdout)
        .map_err(|_| "graphula atlas2d emitted non-UTF-8 output".to_string())?;
    // Validate parsed atlas before persisting
    let atlas = Atlas2D::from_json_str(&stdout_str).map_err(|e| e.to_string())?;
    if let Some(parent) = Path::new(&dest).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(&dest, stdout_str).map_err(|e| format!("failed writing '{}': {}", dest, e))?;
    println!(
        "compiled {} ({} regimes, {} cliffs) -> {}",
        atlas.graph_id,
        atlas.regimes.len(),
        atlas.cliffs.len(),
        dest
    );
    Ok(())
}

fn write_parent_dir(path: &str) -> Result<(), String> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn cmd_compile_rules(args: &[String]) -> Result<(), String> {
    let mut rules_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--rules" => rules_path = Some(next_arg(args, &mut i, "--rules")?.to_string()),
            "--out" => out_path = Some(next_arg(args, &mut i, "--out")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let rp = rules_path.ok_or("compile-rules requires --rules")?;
    let raw = fs::read_to_string(&rp).map_err(|e| format!("failed reading '{}': {}", rp, e))?;
    let spec = RuleSpec2D::from_auto_str(&raw).map_err(|e| e.to_string())?;
    let atlas = spec.compile_atlas2d().map_err(|e| e.to_string())?;
    let atlas_json = atlas.to_graphula_json().to_json_string();

    if let Some(dest) = out_path {
        write_parent_dir(&dest)?;
        fs::write(&dest, &atlas_json).map_err(|e| format!("failed writing '{}': {}", dest, e))?;
        if as_json {
            let mut m = BTreeMap::new();
            m.insert(
                "schema".to_string(),
                JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
            );
            m.insert(
                "kind".to_string(),
                JsonValue::Str("compile_rules".to_string()),
            );
            m.insert(
                "graph_id".to_string(),
                JsonValue::Str(atlas.graph_id.clone()),
            );
            m.insert(
                "n_regimes".to_string(),
                JsonValue::Int(atlas.regimes.len() as i128),
            );
            m.insert(
                "n_cliffs".to_string(),
                JsonValue::Int(atlas.cliffs.len() as i128),
            );
            m.insert("out".to_string(), JsonValue::Str(dest));
            println!("{}", JsonValue::Object(m).to_json_string());
        } else {
            println!(
                "compiled rules {} ({} regimes, {} cliffs) -> {}",
                atlas.graph_id,
                atlas.regimes.len(),
                atlas.cliffs.len(),
                dest
            );
        }
    } else {
        println!("{}", atlas_json);
    }
    Ok(())
}

fn cmd_locate(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut k: usize = 5;
    let mut tag: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--k" => {
                let raw = next_arg(args, &mut i, "--k")?;
                k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--tag" => tag = Some(next_arg(args, &mut i, "--tag")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("locate requires --atlas")?;
    let x = Rat::parse(&x_str.ok_or("locate requires --x")?).map_err(|e| e.to_string())?;
    let y = Rat::parse(&y_str.ok_or("locate requires --y")?).map_err(|e| e.to_string())?;
    let idx = load_index(&ap, records_path.as_deref())?;
    let rep = idx.locate(x, y, k, tag.as_deref());

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "locate ({}, {}) -> status={} regime={:?} verdict={:?} crowd_k={} cliff_dist={:?}",
            x, y, rep.status, rep.regime_id, rep.verdict, rep.crowd_k, rep.nearest_cliff_dist
        );
        for n in &rep.neighbors {
            println!(
                "  neighbor {} ({}, {}) verdict={} l2={:.4} cliff_dist={:.4}",
                n.id, n.x, n.y, n.verdict, n.dist_l2, n.cliff_dist
            );
        }
    }
    Ok(())
}

fn cmd_partial(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("partial requires --atlas")?;
    let (axis, val) = match (x_str, y_str) {
        (Some(xs), None) => (PartialAxis::X, Rat::parse(&xs).map_err(|e| e.to_string())?),
        (None, Some(ys)) => (PartialAxis::Y, Rat::parse(&ys).map_err(|e| e.to_string())?),
        (Some(_), Some(_)) => return Err("partial accepts exactly one of --x or --y".to_string()),
        (None, None) => return Err("partial requires --x <q> or --y <q>".to_string()),
    };

    let idx = load_index(&ap, records_path.as_deref())?;
    let rep = idx.partial(axis, val).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "partial {}={} -> status={} early_exit={} verdict={:?} possible={:?} entropy={:.3} bits",
            rep.known_axis,
            rep.known_value,
            rep.status,
            rep.early_exit,
            rep.verdict,
            rep.possible_verdicts,
            rep.conditional_entropy_bits
        );
    }
    Ok(())
}

fn cmd_cliff_band(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut eps_str: Option<String> = None;
    let mut limit: usize = 20;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--eps" => eps_str = Some(next_arg(args, &mut i, "--eps")?.to_string()),
            "--limit" => {
                let raw = next_arg(args, &mut i, "--limit")?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit '{}'", raw))?;
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("cliff-band requires --atlas")?;
    let rp = records_path.ok_or("cliff-band requires --records")?;
    let eps =
        Rat::parse(&eps_str.ok_or("cliff-band requires --eps")?).map_err(|e| e.to_string())?;
    let idx = load_index(&ap, Some(&rp))?;
    let rep = idx.cliff_band(eps, limit).map_err(|e| e.to_string())?;

    if as_json {
        println!("{}", rep.to_json_string_direct());
    } else {
        println!(
            "cliff-band eps={} -> {} total hits",
            rep.eps, rep.total_hits
        );
        for h in &rep.hits {
            println!(
                "  {} ({}, {}) {} -> {} dist={:.4}",
                h.id, h.x, h.y, h.verdict, h.target_verdict, h.cliff_dist
            );
        }
    }
    Ok(())
}

fn cmd_counterfactual(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut target: Option<String> = None;
    let mut k: usize = 5;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--target" => target = Some(next_arg(args, &mut i, "--target")?.to_string()),
            "--k" => {
                let raw = next_arg(args, &mut i, "--k")?;
                k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("counterfactual requires --atlas")?;
    let x = Rat::parse(&x_str.ok_or("counterfactual requires --x")?).map_err(|e| e.to_string())?;
    let y = Rat::parse(&y_str.ok_or("counterfactual requires --y")?).map_err(|e| e.to_string())?;
    let tgt = target.ok_or("counterfactual requires --target")?;
    let idx = load_index(&ap, records_path.as_deref())?;
    let rep = idx
        .counterfactual(x, y, &tgt, k)
        .map_err(|e| e.to_string())?;

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "counterfactual ({}, {}) -> {} status={} target_pt={:?} l2={:?} certified={}",
            x,
            y,
            rep.target_verdict,
            rep.status,
            rep.target_point,
            rep.l2_dist,
            rep.certified_target_regime
        );
    }
    Ok(())
}

const MAX_BATCH_QUERIES: usize = 100_000;

fn json_as_usize(v: &JsonValue, field: &str) -> Result<usize, String> {
    let raw = v.as_i128().map_err(|e| format!("{}: {}", field, e))?;
    usize::try_from(raw).map_err(|_| format!("{} integer {} out of valid usize range", field, raw))
}

fn serve_error_json(msg: &str) -> JsonValue {
    let mut m = BTreeMap::new();
    m.insert(
        "schema".to_string(),
        JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
    );
    m.insert("kind".to_string(), JsonValue::Str("error".to_string()));
    m.insert("status".to_string(), JsonValue::Str("error".to_string()));
    m.insert("error".to_string(), JsonValue::Str(msg.to_string()));
    JsonValue::Object(m)
}

fn parse_locate_obj(
    obj: &BTreeMap<String, JsonValue>,
    default_k: usize,
) -> Result<(Rat, Rat, usize, Option<&str>), String> {
    let x = obj
        .get("x")
        .ok_or("locate missing 'x'")?
        .as_exact_rat()
        .map_err(|e| e.to_string())?;
    let y = obj
        .get("y")
        .ok_or("locate missing 'y'")?
        .as_exact_rat()
        .map_err(|e| e.to_string())?;
    let k = obj
        .get("k")
        .and_then(|v| match v {
            JsonValue::Null => None,
            other => Some(other),
        })
        .map(|v| json_as_usize(v, "k"))
        .transpose()?
        .unwrap_or(default_k);
    let tag = obj
        .get("tag")
        .and_then(|v| match v {
            JsonValue::Null => None,
            other => Some(other.as_str()),
        })
        .transpose()
        .map_err(|e| e.to_string())?;
    Ok((x, y, k, tag))
}

fn parse_partial_obj(
    obj: &BTreeMap<String, JsonValue>,
    ctx: &str,
) -> Result<(PartialAxis, Rat), String> {
    let x_opt = obj.get("x").filter(|v| !matches!(v, JsonValue::Null));
    let y_opt = obj.get("y").filter(|v| !matches!(v, JsonValue::Null));
    match (x_opt, y_opt) {
        (Some(xv), None) => Ok((
            PartialAxis::X,
            xv.as_exact_rat().map_err(|e| e.to_string())?,
        )),
        (None, Some(yv)) => Ok((
            PartialAxis::Y,
            yv.as_exact_rat().map_err(|e| e.to_string())?,
        )),
        _ => Err(format!("{}: partial needs exactly one of 'x' or 'y'", ctx)),
    }
}

fn handle_serve_line(
    idx: &mut RegimeIndex,
    atlas_path: &mut String,
    records_path: &mut Option<String>,
    line_no: usize,
    trimmed: &str,
) -> Result<JsonValue, String> {
    let val = parse_json(trimmed).map_err(|e| format!("line {}: {}", line_no + 1, e))?;
    let obj = val
        .as_obj()
        .map_err(|e| format!("line {}: {}", line_no + 1, e))?;
    let op = obj
        .get("op")
        .ok_or_else(|| format!("line {}: missing 'op'", line_no + 1))?
        .as_str()
        .map_err(|e| e.to_string())?;

    match op {
        "locate" => {
            let (x, y, k, tag) = parse_locate_obj(obj, 5)?;
            Ok(idx.locate(x, y, k, tag).to_json())
        }
        "batch_locate" => {
            let default_k = obj
                .get("k")
                .and_then(|v| match v {
                    JsonValue::Null => None,
                    other => Some(other),
                })
                .map(|v| json_as_usize(v, "k"))
                .transpose()?
                .unwrap_or(5);
            let queries = obj
                .get("queries")
                .ok_or("batch_locate missing 'queries'")?
                .as_arr()
                .map_err(|e| format!("batch_locate 'queries': {}", e))?;
            if queries.len() > MAX_BATCH_QUERIES {
                return Err(format!(
                    "batch_locate exceeds MAX_BATCH_QUERIES ({} > {})",
                    queries.len(),
                    MAX_BATCH_QUERIES
                ));
            }
            let mut parsed = Vec::with_capacity(queries.len());
            for (qi, qv) in queries.iter().enumerate() {
                let qobj = qv
                    .as_obj()
                    .map_err(|e| format!("batch_locate queries[{}]: {}", qi, e))?;
                let params = parse_locate_obj(qobj, default_k)
                    .map_err(|e| format!("batch_locate queries[{}]: {}", qi, e))?;
                parsed.push(params);
            }
            let results: Vec<JsonValue> = parsed
                .into_iter()
                .map(|(x, y, k, tag)| idx.locate(x, y, k, tag).to_json())
                .collect();
            let mut m = BTreeMap::new();
            m.insert(
                "schema".to_string(),
                JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
            );
            m.insert(
                "kind".to_string(),
                JsonValue::Str("batch_locate".to_string()),
            );
            m.insert("count".to_string(), JsonValue::Int(results.len() as i128));
            m.insert("results".to_string(), JsonValue::Array(results));
            Ok(JsonValue::Object(m))
        }
        "partial" => {
            let ctx = format!("line {}", line_no + 1);
            let (axis, val) = parse_partial_obj(obj, &ctx)?;
            idx.partial(axis, val)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "batch_partial" => {
            let queries = obj
                .get("queries")
                .ok_or("batch_partial missing 'queries'")?
                .as_arr()
                .map_err(|e| format!("batch_partial 'queries': {}", e))?;
            if queries.len() > MAX_BATCH_QUERIES {
                return Err(format!(
                    "batch_partial exceeds MAX_BATCH_QUERIES ({} > {})",
                    queries.len(),
                    MAX_BATCH_QUERIES
                ));
            }
            let mut parsed = Vec::with_capacity(queries.len());
            for (qi, qv) in queries.iter().enumerate() {
                let qobj = qv
                    .as_obj()
                    .map_err(|e| format!("batch_partial queries[{}]: {}", qi, e))?;
                let ctx = format!("batch_partial queries[{}]", qi);
                parsed.push(parse_partial_obj(qobj, &ctx)?);
            }
            let mut results = Vec::with_capacity(parsed.len());
            for (qi, (axis, val)) in parsed.into_iter().enumerate() {
                let rep = idx
                    .partial(axis, val)
                    .map_err(|e| format!("batch_partial queries[{}]: {}", qi, e))?;
                results.push(rep.to_json());
            }
            let mut m = BTreeMap::new();
            m.insert(
                "schema".to_string(),
                JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
            );
            m.insert(
                "kind".to_string(),
                JsonValue::Str("batch_partial".to_string()),
            );
            m.insert("count".to_string(), JsonValue::Int(results.len() as i128));
            m.insert("results".to_string(), JsonValue::Array(results));
            Ok(JsonValue::Object(m))
        }
        "cliff_band" => {
            let eps = obj
                .get("eps")
                .ok_or("cliff_band missing 'eps'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let limit = obj
                .get("limit")
                .map(|v| json_as_usize(v, "limit"))
                .transpose()?
                .unwrap_or(20);
            idx.cliff_band(eps, limit)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "counterfactual" => {
            let x = obj
                .get("x")
                .ok_or("counterfactual missing 'x'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let y = obj
                .get("y")
                .ok_or("counterfactual missing 'y'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let tgt = obj
                .get("target")
                .ok_or("counterfactual missing 'target'")?
                .as_str()
                .map_err(|e| e.to_string())?;
            let k = obj
                .get("k")
                .map(|v| json_as_usize(v, "k"))
                .transpose()?
                .unwrap_or(5);
            idx.counterfactual(x, y, tgt, k)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "stats" => Ok(idx.stats().to_json()),
        "box_query" => {
            let (x0, x1) = parse_json_axis_interval(obj, "x")?;
            let (y0, y1) = parse_json_axis_interval(obj, "y")?;
            idx.box_query(x0, x1, y0, y1)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "update_atlas" => {
            let next_atlas_path = obj
                .get("atlas")
                .ok_or("update_atlas missing 'atlas'")?
                .as_str()
                .map_err(|e| format!("update_atlas 'atlas': {}", e))?
                .to_string();
            let new_atlas = load_atlas(&next_atlas_path)?;
            let rep = idx.update_atlas(new_atlas).map_err(|e| e.to_string())?;
            *atlas_path = next_atlas_path;
            Ok(rep.to_json())
        }
        "reload" => {
            let next_atlas = match obj.get("atlas") {
                None | Some(JsonValue::Null) => atlas_path.clone(),
                Some(v) => v
                    .as_str()
                    .map_err(|e| format!("reload 'atlas': {}", e))?
                    .to_string(),
            };
            let next_records = match obj.get("records") {
                None => records_path.clone(),
                Some(JsonValue::Null) => None,
                Some(v) => {
                    let s = v.as_str().map_err(|e| format!("reload 'records': {}", e))?;
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.to_string())
                    }
                }
            };
            let new_idx = load_index(&next_atlas, next_records.as_deref())?;
            let stats_json = new_idx.stats().to_json();
            *idx = new_idx;
            *atlas_path = next_atlas;
            *records_path = next_records;
            let mut m = BTreeMap::new();
            m.insert(
                "schema".to_string(),
                JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
            );
            m.insert("kind".to_string(), JsonValue::Str("reload".to_string()));
            m.insert("status".to_string(), JsonValue::Str("ok".to_string()));
            m.insert("stats".to_string(), stats_json);
            Ok(JsonValue::Object(m))
        }
        other => Err(format!("line {}: unknown op '{}'", line_no + 1, other)),
    }
}

fn cmd_diff_atlas(args: &[String]) -> Result<(), String> {
    let mut old_path: Option<String> = None;
    let mut new_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut eps = Rat::from_int(5);
    let mut limit: usize = 25;
    let mut out_html: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--old-atlas" => old_path = Some(next_arg(args, &mut i, "--old-atlas")?.to_string()),
            "--new-atlas" => new_path = Some(next_arg(args, &mut i, "--new-atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--eps" => {
                eps = Rat::parse(next_arg(args, &mut i, "--eps")?).map_err(|e| e.to_string())?;
            }
            "--limit" => {
                let raw = next_arg(args, &mut i, "--limit")?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit '{}'", raw))?;
            }
            "--out-html" => out_html = Some(next_arg(args, &mut i, "--out-html")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let op = old_path.ok_or("diff-atlas requires --old-atlas")?;
    let np = new_path.ok_or("diff-atlas requires --new-atlas")?;
    let rp = records_path.ok_or("diff-atlas requires --records")?;
    let old_atlas = load_atlas(&op)?;
    let new_atlas = load_atlas(&np)?;
    let raw_rec = read_text_or_stdin(&rp, "records")?;
    let records = parse_records_jsonl_for_atlas(&raw_rec, &old_atlas).map_err(|e| e.to_string())?;
    let rep =
        diff_atlases(&old_atlas, &new_atlas, &records, eps, limit).map_err(|e| e.to_string())?;

    if let Some(ref html_dest) = out_html {
        let html = export_diff_html(&old_atlas, &new_atlas, &records, eps, 1500)
            .map_err(|e| e.to_string())?;
        if let Some(parent) = Path::new(html_dest).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(html_dest, html).map_err(|e| format!("failed writing '{}': {}", html_dest, e))?;
    }

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "diff-atlas ({} -> {}) N={} flipped={} ({:.2}%) newly_near_cliff={} left_band={}",
            rep.old_graph_id,
            rep.new_graph_id,
            rep.n_records,
            rep.flipped_count,
            rep.flip_rate * 100.0,
            rep.newly_near_cliff_count,
            rep.left_cliff_band_count
        );
        for (k, v) in &rep.transition_matrix {
            println!("  transition {}: {}", k, v);
        }
    }
    Ok(())
}

fn load_multi_index(
    manifest_path: &str,
    records_path: Option<&str>,
) -> Result<MultiAtlasIndex, String> {
    let raw = fs::read_to_string(manifest_path)
        .map_err(|e| format!("failed to read multi manifest '{}': {}", manifest_path, e))?;
    let val = parse_json(&raw).map_err(|e| e.to_string())?;
    let obj = val.as_obj().map_err(|e| e.to_string())?;
    let schema = obj
        .get("schema")
        .ok_or("manifest missing 'schema'")?
        .as_str()
        .map_err(|e| e.to_string())?;
    if schema != MULTI_SCHEMA_V1 {
        return Err(format!(
            "unsupported multi manifest schema '{}', expected '{}'",
            schema, MULTI_SCHEMA_V1
        ));
    }
    let id = obj
        .get("id")
        .ok_or("manifest missing 'id'")?
        .as_str()
        .map_err(|e| e.to_string())?
        .to_string();
    let comb_obj = obj
        .get("combine")
        .ok_or("manifest missing 'combine'")?
        .as_obj()
        .map_err(|e| e.to_string())?;
    let mode_str = comb_obj
        .get("mode")
        .ok_or("manifest combine missing 'mode'")?
        .as_str()
        .map_err(|e| e.to_string())?;
    let combine = match mode_str {
        "priority" => {
            let arr = comb_obj
                .get("order")
                .ok_or("manifest combine mode=priority missing 'order'")?
                .as_arr()
                .map_err(|e| e.to_string())?;
            let mut order = Vec::with_capacity(arr.len());
            for item in arr {
                order.push(item.as_str().map_err(|e| e.to_string())?.to_string());
            }
            CombineMode::Priority(order)
        }
        "unanimous" => CombineMode::Unanimous,
        "all_slices" => CombineMode::AllSlices,
        other => return Err(format!("unknown manifest combine.mode '{}'", other)),
    };

    let manifest_dir = Path::new(manifest_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let slice_arr = obj
        .get("slices")
        .ok_or("manifest missing 'slices'")?
        .as_arr()
        .map_err(|e| e.to_string())?;
    let mut slice_pairs = Vec::with_capacity(slice_arr.len());
    for (si, sv) in slice_arr.iter().enumerate() {
        let sobj = sv
            .as_obj()
            .map_err(|e| format!("manifest slices[{}]: {}", si, e))?;
        let sid = sobj
            .get("id")
            .ok_or_else(|| format!("manifest slices[{}] missing 'id'", si))?
            .as_str()
            .map_err(|e| e.to_string())?
            .to_string();
        let rel_atlas = sobj
            .get("atlas")
            .ok_or_else(|| format!("manifest slices[{}] missing 'atlas'", si))?
            .as_str()
            .map_err(|e| e.to_string())?;
        let atlas_p = Path::new(rel_atlas);
        let resolved_atlas = if atlas_p.is_absolute() {
            atlas_p.to_path_buf()
        } else {
            manifest_dir.join(atlas_p)
        };
        let resolved_str = resolved_atlas
            .to_str()
            .ok_or_else(|| format!("non-UTF-8 atlas path in slice '{}'", sid))?;
        let atlas = load_atlas(resolved_str)?;
        let axis_x = sobj
            .get("axis_x")
            .and_then(|v| match v {
                JsonValue::Null => None,
                other => Some(other.as_str()),
            })
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or(&atlas.axis_x)
            .to_string();
        let axis_y = sobj
            .get("axis_y")
            .and_then(|v| match v {
                JsonValue::Null => None,
                other => Some(other.as_str()),
            })
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or(&atlas.axis_y)
            .to_string();
        let mut circ = BTreeMap::new();
        if let Some(cv) = sobj.get("circumstances") {
            if !matches!(cv, JsonValue::Null) {
                let cobj = cv.as_obj().map_err(|e| e.to_string())?;
                for (ck, cv_val) in cobj {
                    circ.insert(
                        ck.clone(),
                        cv_val.as_str().map_err(|e| e.to_string())?.to_string(),
                    );
                }
            }
        }
        slice_pairs.push((
            SliceSpec {
                id: sid,
                axis_x,
                axis_y,
                circumstances: circ,
            },
            atlas,
        ));
    }

    let records = match records_path {
        Some(rp) => {
            let rec_raw = read_text_or_stdin(rp, "multi records")?;
            parse_multi_records_jsonl(&rec_raw).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    MultiAtlasIndex::build(id, combine, slice_pairs, &records).map_err(|e| e.to_string())
}

fn cmd_multi_query(args: &[String], is_partial: bool) -> Result<(), String> {
    let mut manifest_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut axes: BTreeMap<String, Rat> = BTreeMap::new();
    let mut circumstances: BTreeMap<String, String> = BTreeMap::new();
    let mut k: usize = if is_partial { 0 } else { 5 };
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--manifest" => manifest_path = Some(next_arg(args, &mut i, "--manifest")?.to_string()),
            "--records" => {
                if is_partial {
                    return Err("multi-partial does not accept --records".to_string());
                }
                records_path = Some(next_arg(args, &mut i, "--records")?.to_string());
            }
            "--axis" => {
                let raw = next_arg(args, &mut i, "--axis")?;
                let (name, val) = raw
                    .split_once('=')
                    .ok_or_else(|| format!("--axis expects name=rational, got '{}'", raw))?;
                let rat = Rat::parse(val).map_err(|e| e.to_string())?;
                axes.insert(name.trim().to_string(), rat);
            }
            "--circumstance" => {
                let raw = next_arg(args, &mut i, "--circumstance")?;
                let (name, val) = raw
                    .split_once('=')
                    .ok_or_else(|| format!("--circumstance expects name=value, got '{}'", raw))?;
                circumstances.insert(name.trim().to_string(), val.trim().to_string());
            }
            "--k" => {
                if is_partial {
                    return Err("multi-partial does not accept --k".to_string());
                }
                let raw = next_arg(args, &mut i, "--k")?;
                k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let mp = manifest_path.ok_or("requires --manifest")?;
    let idx = load_multi_index(&mp, records_path.as_deref())?;
    let rep = idx
        .query(&axes, &circumstances, k)
        .map_err(|e| e.to_string())?;

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "multi ({}) status={} early_exit={} verdict={:?} possible={:?} joint_crowd={} cliff_violations={}",
            rep.multi_id,
            rep.status,
            rep.early_exit,
            rep.verdict,
            rep.possible_verdicts,
            rep.crowd_k_joint,
            rep.cliff_violations
        );
    }
    Ok(())
}

fn cmd_mine_boundary(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut eps_str: Option<String> = None;
    let mut limit: usize = 20;
    let mut target: Option<String> = None;
    let mut k_context: usize = 3;
    let mut as_jsonl = false;
    let mut out_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--eps" => eps_str = Some(next_arg(args, &mut i, "--eps")?.to_string()),
            "--limit" => {
                let raw = next_arg(args, &mut i, "--limit")?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit '{}'", raw))?;
            }
            "--target" => target = Some(next_arg(args, &mut i, "--target")?.to_string()),
            "--k" => {
                let raw = next_arg(args, &mut i, "--k")?;
                k_context = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--jsonl" => as_jsonl = true,
            "--json" => as_jsonl = false,
            "--out" => out_path = Some(next_arg(args, &mut i, "--out")?.to_string()),
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("mine-boundary requires --atlas")?;
    let rp = records_path.ok_or("mine-boundary requires --records")?;
    let eps =
        Rat::parse(&eps_str.ok_or("mine-boundary requires --eps")?).map_err(|e| e.to_string())?;
    let idx = load_index(&ap, Some(&rp))?;
    let rep =
        mine_boundary(&idx, eps, limit, target.as_deref(), k_context).map_err(|e| e.to_string())?;

    let payload = if as_jsonl {
        rep.to_jsonl()
    } else {
        format!("{}\n", rep.to_json().to_json_string())
    };
    if let Some(dest) = out_path {
        write_parent_dir(&dest)?;
        fs::write(&dest, &payload).map_err(|e| format!("failed writing '{}': {}", dest, e))?;
    } else {
        print!("{}", payload);
    }
    Ok(())
}

fn cmd_export_html(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut eps = Rat::from_int(5);
    let mut qx_str: Option<String> = None;
    let mut qy_str: Option<String> = None;
    let mut k: usize = 5;
    let mut px_str: Option<String> = None;
    let mut py_str: Option<String> = None;
    let mut target_verdict: Option<String> = None;
    let mut max_points: usize = 1500;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--out" => out_path = Some(next_arg(args, &mut i, "--out")?.to_string()),
            "--eps" => {
                eps = Rat::parse(next_arg(args, &mut i, "--eps")?).map_err(|e| e.to_string())?;
            }
            "--query-x" => qx_str = Some(next_arg(args, &mut i, "--query-x")?.to_string()),
            "--query-y" => qy_str = Some(next_arg(args, &mut i, "--query-y")?.to_string()),
            "--k" => {
                let raw = next_arg(args, &mut i, "--k")?;
                k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--partial-x" => px_str = Some(next_arg(args, &mut i, "--partial-x")?.to_string()),
            "--partial-y" => py_str = Some(next_arg(args, &mut i, "--partial-y")?.to_string()),
            "--target" => target_verdict = Some(next_arg(args, &mut i, "--target")?.to_string()),
            "--max-points" => {
                let raw = next_arg(args, &mut i, "--max-points")?;
                max_points = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-points '{}'", raw))?;
            }
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("export-html requires --atlas")?;
    let dest = out_path.ok_or("export-html requires --out")?;
    let query = match (qx_str, qy_str) {
        (Some(xs), Some(ys)) => Some((
            Rat::parse(&xs).map_err(|e| e.to_string())?,
            Rat::parse(&ys).map_err(|e| e.to_string())?,
        )),
        (None, None) => None,
        _ => return Err("export-html requires both --query-x and --query-y together".to_string()),
    };
    let partial = match (px_str, py_str) {
        (Some(xs), None) => Some((PartialAxis::X, Rat::parse(&xs).map_err(|e| e.to_string())?)),
        (None, Some(ys)) => Some((PartialAxis::Y, Rat::parse(&ys).map_err(|e| e.to_string())?)),
        (Some(_), Some(_)) => {
            return Err("export-html accepts at most one of --partial-x or --partial-y".to_string())
        }
        (None, None) => None,
    };

    let idx = load_index(&ap, records_path.as_deref())?;
    let opts = ExplorerOptions {
        eps,
        query,
        k,
        partial,
        target_verdict,
        max_points,
    };
    let html = export_explorer_html(&idx, &opts).map_err(|e| e.to_string())?;
    if let Some(parent) = Path::new(&dest).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(&dest, &html).map_err(|e| format!("failed writing '{}': {}", dest, e))?;
    println!(
        "exported offline explorer ({} bytes) -> {}",
        html.len(),
        dest
    );
    Ok(())
}

fn load_cond3d_spec(path: &str) -> Result<Cond3DSpec, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("failed reading '{}': {}", path, e))?;
    Cond3DSpec::from_json_str(&raw).map_err(|e| e.to_string())
}

fn cmd_cond3d_slice(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut z_str: Option<String> = None;
    let mut out_atlas: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--z" => z_str = Some(next_arg(args, &mut i, "--z")?.to_string()),
            "--out-atlas" => out_atlas = Some(next_arg(args, &mut i, "--out-atlas")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("cond3d-slice requires --spec")?;
    let spec = load_cond3d_spec(&sp)?;
    let set_count = x_str.is_some() as usize + y_str.is_some() as usize + z_str.is_some() as usize;
    if set_count != 1 {
        return Err("cond3d-slice requires exactly one of --x, --y, or --z".to_string());
    }

    let atlas = if let Some(zs) = z_str {
        spec.slice_at_z(Rat::parse(&zs).map_err(|e| e.to_string())?)
    } else if let Some(xs) = x_str {
        spec.slice_at_x(Rat::parse(&xs).map_err(|e| e.to_string())?)
    } else {
        spec.slice_at_y(Rat::parse(&y_str.unwrap()).map_err(|e| e.to_string())?)
    }
    .map_err(|e| e.to_string())?;

    let bps = spec.critical_z_breakpoints().map_err(|e| e.to_string())?;
    let atlas_json = atlas.to_graphula_json();
    if let Some(dest) = out_atlas {
        write_parent_dir(&dest)?;
        fs::write(&dest, atlas_json.to_json_string())
            .map_err(|e| format!("failed writing '{}': {}", dest, e))?;
    }

    if as_json {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_slice".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(spec.graph_id.clone()),
        );
        m.insert(
            "critical_z".to_string(),
            JsonValue::Array(
                bps.into_iter()
                    .map(|r| JsonValue::Str(rat_to_string(r)))
                    .collect(),
            ),
        );
        m.insert("atlas".to_string(), atlas_json);
        println!("{}", JsonValue::Object(m).to_json_string());
    } else {
        println!(
            "cond3d-slice {} — {} regimes, {} cliffs, critical_z={}",
            atlas.graph_id,
            atlas.regimes.len(),
            atlas.cliffs.len(),
            bps.len()
        );
    }
    Ok(())
}

fn parse_json_axis_interval(
    obj: &BTreeMap<String, JsonValue>,
    axis: &str,
) -> Result<(Rat, Rat), String> {
    let min_k = format!("{}_min", axis);
    let max_k = format!("{}_max", axis);
    let dk = format!("d{}", axis);
    let lo_v = obj.get(&min_k).filter(|v| !matches!(v, JsonValue::Null));
    let hi_v = obj.get(&max_k).filter(|v| !matches!(v, JsonValue::Null));
    let c_v = obj.get(axis).filter(|v| !matches!(v, JsonValue::Null));
    let d_v = obj.get(&dk).filter(|v| !matches!(v, JsonValue::Null));
    match (lo_v, hi_v, c_v, d_v) {
        (Some(lv), Some(hv), None, None) => {
            let lo = lv.as_exact_rat().map_err(|e| format!("{}: {}", min_k, e))?;
            let hi = hv.as_exact_rat().map_err(|e| format!("{}: {}", max_k, e))?;
            if lo > hi {
                return Err(format!("{} must be <= {}", min_k, max_k));
            }
            Ok((lo, hi))
        }
        (None, None, Some(cv), Some(dv)) => {
            let c = cv.as_exact_rat().map_err(|e| format!("{}: {}", axis, e))?;
            let d = dv.as_exact_rat().map_err(|e| format!("{}: {}", dk, e))?;
            if d < Rat::ZERO {
                return Err(format!("{} must be >= 0", dk));
            }
            let lo = c.checked_sub(d).map_err(|e| e.to_string())?;
            let hi = c.checked_add(d).map_err(|e| e.to_string())?;
            Ok((lo, hi))
        }
        _ => Err(format!(
            "axis '{}' requires either ({}, {}) or ({}, {}) without mixing forms",
            axis, min_k, max_k, axis, dk
        )),
    }
}

fn resolve_cli_axis_interval(
    axis: &str,
    lo_s: Option<String>,
    hi_s: Option<String>,
    c_s: Option<String>,
    d_s: Option<String>,
) -> Result<(Rat, Rat), String> {
    match (lo_s, hi_s, c_s, d_s) {
        (Some(ls), Some(hs), None, None) => {
            let lo = Rat::parse(&ls).map_err(|e| e.to_string())?;
            let hi = Rat::parse(&hs).map_err(|e| e.to_string())?;
            if lo > hi {
                return Err(format!("--{}-min must be <= --{}-max", axis, axis));
            }
            Ok((lo, hi))
        }
        (None, None, Some(cs), Some(ds)) => {
            let c = Rat::parse(&cs).map_err(|e| e.to_string())?;
            let d = Rat::parse(&ds).map_err(|e| e.to_string())?;
            if d < Rat::ZERO {
                return Err(format!("--d{} must be >= 0", axis));
            }
            let lo = c.checked_sub(d).map_err(|e| e.to_string())?;
            let hi = c.checked_add(d).map_err(|e| e.to_string())?;
            Ok((lo, hi))
        }
        _ => Err(format!(
            "axis '{}' requires either (--{}-min, --{}-max) or (--{}, --d{}) without mixing forms",
            axis, axis, axis, axis, axis
        )),
    }
}

fn cmd_box_query(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut x_min: Option<String> = None;
    let mut x_max: Option<String> = None;
    let mut y_min: Option<String> = None;
    let mut y_max: Option<String> = None;
    let mut x_c: Option<String> = None;
    let mut dx: Option<String> = None;
    let mut y_c: Option<String> = None;
    let mut dy: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--x-min" => x_min = Some(next_arg(args, &mut i, "--x-min")?.to_string()),
            "--x-max" => x_max = Some(next_arg(args, &mut i, "--x-max")?.to_string()),
            "--y-min" => y_min = Some(next_arg(args, &mut i, "--y-min")?.to_string()),
            "--y-max" => y_max = Some(next_arg(args, &mut i, "--y-max")?.to_string()),
            "--x" => x_c = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--dx" => dx = Some(next_arg(args, &mut i, "--dx")?.to_string()),
            "--y" => y_c = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--dy" => dy = Some(next_arg(args, &mut i, "--dy")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("box-query requires --atlas")?;
    let (x0, x1) = resolve_cli_axis_interval("x", x_min, x_max, x_c, dx)?;
    let (y0, y1) = resolve_cli_axis_interval("y", y_min, y_max, y_c, dy)?;
    let atlas = load_atlas(&ap)?;
    let rep = atlas.box_query(x0, x1, y0, y1).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "box-query ({}) x=[{},{}] y=[{},{}] -> status={} invariant={} escalate={} entropy={:.4} reachable={:?}",
            rep.graph_id,
            rep.x_min,
            rep.x_max,
            rep.y_min,
            rep.y_max,
            rep.status,
            rep.invariant,
            rep.escalate,
            rep.box_entropy_bits,
            rep.reachable_verdicts
        );
    }
    Ok(())
}

fn cmd_cond3d_box(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut x_min: Option<String> = None;
    let mut x_max: Option<String> = None;
    let mut y_min: Option<String> = None;
    let mut y_max: Option<String> = None;
    let mut z_min: Option<String> = None;
    let mut z_max: Option<String> = None;
    let mut x_c: Option<String> = None;
    let mut dx: Option<String> = None;
    let mut y_c: Option<String> = None;
    let mut dy: Option<String> = None;
    let mut z_c: Option<String> = None;
    let mut dz: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--x-min" => x_min = Some(next_arg(args, &mut i, "--x-min")?.to_string()),
            "--x-max" => x_max = Some(next_arg(args, &mut i, "--x-max")?.to_string()),
            "--y-min" => y_min = Some(next_arg(args, &mut i, "--y-min")?.to_string()),
            "--y-max" => y_max = Some(next_arg(args, &mut i, "--y-max")?.to_string()),
            "--z-min" => z_min = Some(next_arg(args, &mut i, "--z-min")?.to_string()),
            "--z-max" => z_max = Some(next_arg(args, &mut i, "--z-max")?.to_string()),
            "--x" => x_c = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--dx" => dx = Some(next_arg(args, &mut i, "--dx")?.to_string()),
            "--y" => y_c = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--dy" => dy = Some(next_arg(args, &mut i, "--dy")?.to_string()),
            "--z" => z_c = Some(next_arg(args, &mut i, "--z")?.to_string()),
            "--dz" => dz = Some(next_arg(args, &mut i, "--dz")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("cond3d-box requires --spec")?;
    let (x0, x1) = resolve_cli_axis_interval("x", x_min, x_max, x_c, dx)?;
    let (y0, y1) = resolve_cli_axis_interval("y", y_min, y_max, y_c, dy)?;
    let (z0, z1) = resolve_cli_axis_interval("z", z_min, z_max, z_c, dz)?;
    let spec = load_cond3d_spec(&sp)?;
    let rep = spec
        .box_query3d(x0, x1, y0, y1, z0, z1)
        .map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "cond3d-box ({}) x=[{},{}] y=[{},{}] z=[{},{}] -> status={} invariant={} escalate={} entropy={:.4} reachable={:?}",
            rep.graph_id,
            rep.x_min,
            rep.x_max,
            rep.y_min,
            rep.y_max,
            rep.z_min,
            rep.z_max,
            rep.status,
            rep.invariant,
            rep.escalate,
            rep.box_entropy_bits,
            rep.reachable_verdicts
        );
    }
    Ok(())
}

fn cmd_cond3d_locate(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut z_str: Option<String> = None;
    let mut k: usize = 5;
    let mut tag: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--z" => z_str = Some(next_arg(args, &mut i, "--z")?.to_string()),
            "--k" => {
                let raw = next_arg(args, &mut i, "--k")?;
                k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--tag" => tag = Some(next_arg(args, &mut i, "--tag")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("cond3d-locate requires --spec")?;
    let spec = load_cond3d_spec(&sp)?;
    let records = match records_path {
        Some(rp) => {
            let raw = read_text_or_stdin(&rp, "records")?;
            parse_records_3d_jsonl(&raw, &spec).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    let idx = Cond3DIndex::build(spec, &records).map_err(|e| e.to_string())?;
    let x = Rat::parse(&x_str.ok_or("cond3d-locate requires --x")?).map_err(|e| e.to_string())?;
    let y = Rat::parse(&y_str.ok_or("cond3d-locate requires --y")?).map_err(|e| e.to_string())?;
    let z = Rat::parse(&z_str.ok_or("cond3d-locate requires --z")?).map_err(|e| e.to_string())?;
    let rep = idx
        .locate3d_filtered(x, y, z, k, tag.as_deref())
        .map_err(|e| e.to_string())?;

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "cond3d-locate ({}) status={} verdict={:?} slab={:?} cliff_violations={} k={}",
            rep.graph_id,
            rep.status,
            rep.verdict,
            rep.z_slab_index,
            rep.cliff_violations,
            rep.neighbors.len()
        );
    }
    Ok(())
}

fn cmd_cond3d_partial(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut z_str: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--z" => z_str = Some(next_arg(args, &mut i, "--z")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("cond3d-partial requires --spec")?;
    let spec = load_cond3d_spec(&sp)?;
    let idx = Cond3DIndex::build(spec, &[]).map_err(|e| e.to_string())?;
    let x = x_str
        .as_deref()
        .map(Rat::parse)
        .transpose()
        .map_err(|e| e.to_string())?;
    let y = y_str
        .as_deref()
        .map(Rat::parse)
        .transpose()
        .map_err(|e| e.to_string())?;
    let z = z_str
        .as_deref()
        .map(Rat::parse)
        .transpose()
        .map_err(|e| e.to_string())?;

    let rep = idx.partial3d(x, y, z).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "cond3d-partial ({}) status={} early_exit={} verdict={:?} reachable={:?}",
            rep.graph_id, rep.status, rep.early_exit, rep.verdict, rep.reachable_verdicts
        );
    }
    Ok(())
}

fn cmd_export_cond3d_html(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut steps: usize = 21;
    let mut out_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--steps" => {
                let raw = next_arg(args, &mut i, "--steps")?;
                steps = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --steps '{}'", raw))?;
            }
            "--out" => out_path = Some(next_arg(args, &mut i, "--out")?.to_string()),
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("export-cond3d-html requires --spec")?;
    let dest = out_path.ok_or("export-cond3d-html requires --out")?;
    let spec = load_cond3d_spec(&sp)?;
    let records = match records_path {
        Some(rp) => {
            let raw = read_text_or_stdin(&rp, "records")?;
            parse_records_3d_jsonl(&raw, &spec).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    let html = export_cond3d_html(&spec, &records, steps).map_err(|e| e.to_string())?;
    write_parent_dir(&dest)?;
    fs::write(&dest, &html).map_err(|e| format!("failed writing '{}': {}", dest, e))?;
    println!(
        "exported offline cond3d explorer ({} bytes) -> {}",
        html.len(),
        dest
    );
    Ok(())
}

fn load_cond3d_index(spec_path: &str, records_path: Option<&str>) -> Result<Cond3DIndex, String> {
    let spec = load_cond3d_spec(spec_path)?;
    let records = match records_path {
        Some(rp) => {
            let raw = read_text_or_stdin(rp, "records")?;
            parse_records_3d_jsonl(&raw, &spec).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    Cond3DIndex::build(spec, &records).map_err(|e| e.to_string())
}

fn cmd_cond3d_diff(args: &[String]) -> Result<(), String> {
    let mut old_path: Option<String> = None;
    let mut new_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut eps = Rat::from_int(5);
    let mut limit: usize = 25;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--old-spec" => old_path = Some(next_arg(args, &mut i, "--old-spec")?.to_string()),
            "--new-spec" => new_path = Some(next_arg(args, &mut i, "--new-spec")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--eps" => {
                eps = Rat::parse(next_arg(args, &mut i, "--eps")?).map_err(|e| e.to_string())?;
            }
            "--limit" => {
                let raw = next_arg(args, &mut i, "--limit")?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --limit '{}'", raw))?;
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let op = old_path.ok_or("cond3d-diff requires --old-spec")?;
    let np = new_path.ok_or("cond3d-diff requires --new-spec")?;
    let rp = records_path.ok_or("cond3d-diff requires --records")?;
    let old_spec = load_cond3d_spec(&op)?;
    let new_spec = load_cond3d_spec(&np)?;
    let raw_rec = read_text_or_stdin(&rp, "records")?;
    let rep =
        diff_cond3d_jsonl(&old_spec, &new_spec, &raw_rec, eps, limit).map_err(|e| e.to_string())?;

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "cond3d-diff ({} -> {}) N={} flipped={} ({:.2}%) newly_near_cliff={}",
            rep.old_graph_id,
            rep.new_graph_id,
            rep.n_records,
            rep.flipped_count,
            rep.flip_rate * 100.0,
            rep.newly_near_cliff_count
        );
    }
    Ok(())
}

fn cmd_cond3d_counterfactual(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut x_str: Option<String> = None;
    let mut y_str: Option<String> = None;
    let mut z_str: Option<String> = None;
    let mut target: Option<String> = None;
    let mut k: usize = 5;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--x" => x_str = Some(next_arg(args, &mut i, "--x")?.to_string()),
            "--y" => y_str = Some(next_arg(args, &mut i, "--y")?.to_string()),
            "--z" => z_str = Some(next_arg(args, &mut i, "--z")?.to_string()),
            "--target" => target = Some(next_arg(args, &mut i, "--target")?.to_string()),
            "--k" => {
                let raw = next_arg(args, &mut i, "--k")?;
                k = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --k '{}'", raw))?;
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("cond3d-counterfactual requires --spec")?;
    let tgt = target.ok_or("cond3d-counterfactual requires --target")?;
    let x = Rat::parse(&x_str.ok_or("cond3d-counterfactual requires --x")?)
        .map_err(|e| e.to_string())?;
    let y = Rat::parse(&y_str.ok_or("cond3d-counterfactual requires --y")?)
        .map_err(|e| e.to_string())?;
    let z = Rat::parse(&z_str.ok_or("cond3d-counterfactual requires --z")?)
        .map_err(|e| e.to_string())?;
    let idx = load_cond3d_index(&sp, records_path.as_deref())?;
    let rep = idx
        .counterfactual3d(x, y, z, &tgt, k)
        .map_err(|e| e.to_string())?;

    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "cond3d-counterfactual ({}) {} -> {} certified={} l2={:?}",
            rep.graph_id,
            rep.query_verdict,
            rep.target_verdict,
            rep.certified_target_regime,
            rep.l2_dist
        );
    }
    Ok(())
}

fn cmd_cond3d_bench(args: &[String]) -> Result<(), String> {
    let mut spec_path: Option<String> = None;
    let mut n_records: usize = 100_000;
    let mut n_queries: usize = 5_000;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--n-records" => {
                let raw = next_arg(args, &mut i, "--n-records")?;
                n_records = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --n-records '{}'", raw))?;
            }
            "--n-queries" => {
                let raw = next_arg(args, &mut i, "--n-queries")?;
                n_queries = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --n-queries '{}'", raw))?;
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let sp = spec_path.ok_or("cond3d-bench requires --spec")?;
    let spec = load_cond3d_spec(&sp)?;
    let rep = run_cond3d_benchmark(spec, n_records, n_queries).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "cond3d-bench ({}) N={} Q={} crit_z={} build={:.2}ms locate={:.4}us knn5_raw={:.4}us partial={:.2}us (early_exit={:.1}%, cliff_violations={})",
            rep.graph_id,
            rep.n_records,
            rep.n_queries,
            rep.critical_z_count,
            rep.build_ms,
            rep.locate_avg_us,
            rep.knn5_raw_avg_us,
            rep.partial_avg_us,
            rep.partial_early_exit_rate * 100.0,
            rep.cliff_violations
        );
    }
    Ok(())
}

fn handle_cond3d_serve_line(
    idx: &mut Cond3DIndex,
    spec_path: &mut String,
    records_path: &mut Option<String>,
    line_no: usize,
    trimmed: &str,
) -> Result<JsonValue, String> {
    let val = parse_json(trimmed).map_err(|e| format!("line {}: {}", line_no + 1, e))?;
    let obj = val
        .as_obj()
        .map_err(|e| format!("line {}: {}", line_no + 1, e))?;
    let op = obj
        .get("op")
        .ok_or_else(|| format!("line {}: missing 'op'", line_no + 1))?
        .as_str()
        .map_err(|e| e.to_string())?;

    match op {
        "cond3d_locate" => {
            let x = obj
                .get("x")
                .ok_or("cond3d_locate missing 'x'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let y = obj
                .get("y")
                .ok_or("cond3d_locate missing 'y'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let z = obj
                .get("z")
                .ok_or("cond3d_locate missing 'z'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let k = obj
                .get("k")
                .map(|v| json_as_usize(v, "k"))
                .transpose()?
                .unwrap_or(5);
            let tag = obj
                .get("tag")
                .and_then(|v| match v {
                    JsonValue::Null => None,
                    other => Some(other.as_str()),
                })
                .transpose()
                .map_err(|e| e.to_string())?;
            idx.locate3d_filtered(x, y, z, k, tag)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "cond3d_box" => {
            let (x0, x1) = parse_json_axis_interval(obj, "x")?;
            let (y0, y1) = parse_json_axis_interval(obj, "y")?;
            let (z0, z1) = parse_json_axis_interval(obj, "z")?;
            idx.box_query3d(x0, x1, y0, y1, z0, z1)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "update_spec" => {
            let next_spec_path = obj
                .get("cond3d")
                .or_else(|| obj.get("spec"))
                .ok_or("update_spec missing 'cond3d'/'spec'")?
                .as_str()
                .map_err(|e| format!("update_spec 'spec': {}", e))?
                .to_string();
            let new_spec = load_cond3d_spec(&next_spec_path)?;
            let rep = idx.update_spec(new_spec).map_err(|e| e.to_string())?;
            *spec_path = next_spec_path;
            Ok(rep.to_json())
        }
        "cond3d_partial" => {
            let parse_opt = |k: &str| -> Result<Option<Rat>, String> {
                match obj.get(k) {
                    None | Some(JsonValue::Null) => Ok(None),
                    Some(v) => v.as_exact_rat().map(Some).map_err(|e| e.to_string()),
                }
            };
            let x = parse_opt("x")?;
            let y = parse_opt("y")?;
            let z = parse_opt("z")?;
            idx.partial3d(x, y, z)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "cond3d_counterfactual" => {
            let x = obj
                .get("x")
                .ok_or("cond3d_counterfactual missing 'x'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let y = obj
                .get("y")
                .ok_or("cond3d_counterfactual missing 'y'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let z = obj
                .get("z")
                .ok_or("cond3d_counterfactual missing 'z'")?
                .as_exact_rat()
                .map_err(|e| e.to_string())?;
            let tgt = obj
                .get("target")
                .ok_or("cond3d_counterfactual missing 'target'")?
                .as_str()
                .map_err(|e| e.to_string())?;
            let k = obj
                .get("k")
                .map(|v| json_as_usize(v, "k"))
                .transpose()?
                .unwrap_or(5);
            idx.counterfactual3d(x, y, z, tgt, k)
                .map(|r| r.to_json())
                .map_err(|e| e.to_string())
        }
        "reload" => {
            let next_spec = match obj.get("cond3d").or_else(|| obj.get("spec")) {
                None | Some(JsonValue::Null) => spec_path.clone(),
                Some(v) => v
                    .as_str()
                    .map_err(|e| format!("reload 'cond3d': {}", e))?
                    .to_string(),
            };
            let next_records = match obj.get("records") {
                None => records_path.clone(),
                Some(JsonValue::Null) => None,
                Some(v) => {
                    let s = v.as_str().map_err(|e| format!("reload 'records': {}", e))?;
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.to_string())
                    }
                }
            };
            let new_idx = load_cond3d_index(&next_spec, next_records.as_deref())?;
            let in_dom = new_idx.in_domain_count();
            let out_sc = new_idx.outside_scope_count();
            let crit_n = new_idx.critical_z.len();
            *idx = new_idx;
            *spec_path = next_spec;
            *records_path = next_records;
            let mut m = BTreeMap::new();
            m.insert(
                "schema".to_string(),
                JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
            );
            m.insert("kind".to_string(), JsonValue::Str("reload".to_string()));
            m.insert("status".to_string(), JsonValue::Str("ok".to_string()));
            m.insert(
                "in_domain_records".to_string(),
                JsonValue::Int(in_dom as i128),
            );
            m.insert(
                "outside_scope_records".to_string(),
                JsonValue::Int(out_sc as i128),
            );
            m.insert(
                "critical_z_count".to_string(),
                JsonValue::Int(crit_n as i128),
            );
            Ok(JsonValue::Object(m))
        }
        other => Err(format!(
            "line {}: unknown cond3d op '{}'",
            line_no + 1,
            other
        )),
    }
}

fn cmd_stats(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("stats requires --atlas")?;
    let idx = load_index(&ap, records_path.as_deref())?;
    let st = idx.stats();
    if as_json {
        println!("{}", st.to_json().to_json_string());
    } else {
        println!(
            "stats ({}) — records={} in_domain={} outside_scope={} regimes={} cliffs={}",
            st.graph_id,
            st.n_records,
            st.in_domain_records,
            st.outside_scope_records,
            st.n_regimes,
            st.n_cliffs
        );
        for r in &st.regimes {
            println!(
                "  regime {} ({}) crowd_k={} grid={}x{} cliffs={}",
                r.regime_id, r.verdict, r.crowd_k, r.grid_dim, r.grid_dim, r.cliff_edge_count
            );
        }
    }
    Ok(())
}

fn cmd_serve(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut cond3d_path: Option<String> = None;
    let mut records_path: Option<String> = None;
    let mut jsonl = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--cond3d" => cond3d_path = Some(next_arg(args, &mut i, "--cond3d")?.to_string()),
            "--records" => records_path = Some(next_arg(args, &mut i, "--records")?.to_string()),
            "--jsonl" => jsonl = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }
    if !jsonl {
        return Err("serve requires --jsonl".to_string());
    }
    if atlas_path.is_some() && cond3d_path.is_some() {
        return Err("serve cannot combine --atlas and --cond3d".to_string());
    }
    if records_path.as_deref() == Some("-") {
        return Err(
            "serve cannot read --records from stdin because commands use stdin".to_string(),
        );
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    if let Some(mut sp) = cond3d_path {
        let mut rp = records_path;
        let mut idx3d = load_cond3d_index(&sp, rp.as_deref())?;
        for (line_no, line_res) in stdin.lock().lines().enumerate() {
            let line = line_res.map_err(|e| format!("stdin read error: {}", e))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let resp_json =
                match handle_cond3d_serve_line(&mut idx3d, &mut sp, &mut rp, line_no, trimmed) {
                    Ok(resp) => resp,
                    Err(err_msg) => serve_error_json(&err_msg),
                };
            writeln!(out, "{}", resp_json.to_json_string())
                .map_err(|e| format!("stdout write error: {}", e))?;
            out.flush()
                .map_err(|e| format!("stdout flush error: {}", e))?;
        }
        return Ok(());
    }

    let mut ap = atlas_path.ok_or("serve requires --atlas or --cond3d")?;
    let mut rp = records_path;
    let mut idx = load_index(&ap, rp.as_deref())?;
    for (line_no, line_res) in stdin.lock().lines().enumerate() {
        let line = line_res.map_err(|e| format!("stdin read error: {}", e))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp_json = match handle_serve_line(&mut idx, &mut ap, &mut rp, line_no, trimmed) {
            Ok(resp) => resp,
            Err(err_msg) => serve_error_json(&err_msg),
        };
        writeln!(out, "{}", resp_json.to_json_string())
            .map_err(|e| format!("stdout write error: {}", e))?;
        out.flush()
            .map_err(|e| format!("stdout flush error: {}", e))?;
    }
    Ok(())
}

fn cmd_bench(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut n_records: usize = 100_000;
    let mut n_queries: usize = 2_000;
    let mut eps_str = "5".to_string();
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--n-records" => {
                let raw = next_arg(args, &mut i, "--n-records")?;
                n_records = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --n-records '{}'", raw))?;
            }
            "--n-queries" => {
                let raw = next_arg(args, &mut i, "--n-queries")?;
                n_queries = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --n-queries '{}'", raw))?;
            }
            "--eps" => eps_str = next_arg(args, &mut i, "--eps")?.to_string(),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    let ap = atlas_path.ok_or("bench requires --atlas")?;
    let atlas = load_atlas(&ap)?;
    let eps = Rat::parse(&eps_str).map_err(|e| e.to_string())?;
    let rep = run_benchmark(atlas, n_records, n_queries, eps).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "graphula-lookup bench ({}) — N={} Q={} regimes={}",
            rep.graph_id, rep.n_records, rep.n_queries, rep.n_regimes
        );
        println!(
            "  build={:.2} ms  locate={:.2} us (p99={:.2} us)  knn5={:.2} us (raw={:.2} us, cliff_violations={})",
            rep.build_ms,
            rep.locate_avg_us,
            rep.locate_p99_us,
            rep.neighbors_k5_avg_us,
            rep.neighbors_k5_raw_avg_us,
            rep.cliff_violations
        );
        println!(
            "  partial={:.2} us (early_exit={:.1}%, false_certainty={})  cliff_band(eps={})={:.2} us ({} hits)  counterfactual={:.2} us",
            rep.partial_avg_us,
            rep.partial_early_exit_rate * 100.0,
            rep.partial_false_certainty,
            rep.cliff_band_eps,
            rep.cliff_band_avg_us,
            rep.cliff_band_hits,
            rep.counterfactual_avg_us
        );
    }
    Ok(())
}

fn cmd_batch_eval(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut spec_path: Option<String> = None;
    let mut compare_path: Option<String> = None;
    let mut input_path: Option<String> = None;
    let mut drifted_only = false;
    let mut as_json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--compare" => compare_path = Some(next_arg(args, &mut i, "--compare")?.to_string()),
            "--input" => input_path = Some(next_arg(args, &mut i, "--input")?.to_string()),
            "--drifted-only" => drifted_only = true,
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }

    if atlas_path.is_some() && spec_path.is_some() {
        return Err("batch-eval cannot combine --atlas and --spec".to_string());
    }
    if atlas_path.is_none() && spec_path.is_none() {
        return Err("batch-eval requires --atlas or --spec".to_string());
    }
    let ip = input_path.ok_or("batch-eval requires --input <path|->")?;
    let raw = read_text_or_stdin(&ip, "feature rows")?;
    let rows = parse_feature_rows_jsonl(&raw).map_err(|e| e.to_string())?;

    if let Some(ap) = atlas_path {
        let atlas = load_atlas(&ap)?;
        if let Some(cp) = compare_path {
            let cmp = load_atlas(&cp)?;
            let rep = compare_feature_rows_2d(&atlas, &cmp, &rows, drifted_only)
                .map_err(|e| e.to_string())?;
            if as_json {
                println!("{}", rep.to_json().to_json_string());
            } else {
                println!(
                    "batch-eval compare {} -> {}: rows={} drifted={}",
                    rep.old_graph_id, rep.new_graph_id, rep.n_rows, rep.drifted_count
                );
            }
        } else {
            let rep = eval_feature_rows_2d(&atlas, &rows).map_err(|e| e.to_string())?;
            if as_json {
                println!("{}", rep.to_json().to_json_string());
            } else {
                println!(
                    "batch-eval {}: rows={} determined={} unresolved={} outside_scope={} early_exit={}",
                    rep.graph_id,
                    rep.n_rows,
                    rep.determined_count,
                    rep.unresolved_count,
                    rep.outside_scope_count,
                    rep.early_exit_count
                );
            }
        }
        return Ok(());
    }

    let sp = spec_path.unwrap();
    let spec = load_cond3d_spec(&sp)?;
    if let Some(cp) = compare_path {
        let cmp = load_cond3d_spec(&cp)?;
        let rep =
            compare_feature_rows_3d(&spec, &cmp, &rows, drifted_only).map_err(|e| e.to_string())?;
        if as_json {
            println!("{}", rep.to_json().to_json_string());
        } else {
            println!(
                "batch-eval compare {} -> {}: rows={} drifted={}",
                rep.old_graph_id, rep.new_graph_id, rep.n_rows, rep.drifted_count
            );
        }
    } else {
        let rep = eval_feature_rows_3d(&spec, &rows).map_err(|e| e.to_string())?;
        if as_json {
            println!("{}", rep.to_json().to_json_string());
        } else {
            println!(
                "batch-eval {}: rows={} determined={} unresolved={} outside_scope={} early_exit={}",
                rep.graph_id,
                rep.n_rows,
                rep.determined_count,
                rep.unresolved_count,
                rep.outside_scope_count,
                rep.early_exit_count
            );
        }
    }
    Ok(())
}

fn cmd_convex_query(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut polygon_inline: Option<String> = None;
    let mut polygon_file: Option<String> = None;
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--polygon" => polygon_inline = Some(next_arg(args, &mut i, "--polygon")?.to_string()),
            "--polygon-file" => {
                polygon_file = Some(next_arg(args, &mut i, "--polygon-file")?.to_string())
            }
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}' for convex-query", other)),
        }
        i += 1;
    }
    let ap = atlas_path.ok_or("convex-query requires --atlas")?;
    let raw_poly = match (polygon_inline, polygon_file) {
        (Some(p), None) => p,
        (None, Some(pf)) => read_text_or_stdin(&pf, "polygon")?,
        _ => {
            return Err(
                "convex-query requires exactly one of --polygon or --polygon-file".to_string(),
            )
        }
    };
    let atlas = load_atlas(&ap)?;
    let verts = parse_polygon_json(&raw_poly).map_err(|e| e.to_string())?;
    let rep = atlas.convex_query(&verts).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "convex-query {}: status={} invariant={} escalate={} verdict={:?} entropy={:.4}",
            rep.graph_id,
            rep.status,
            rep.invariant,
            rep.escalate,
            rep.verdict,
            rep.convex_entropy_bits
        );
    }
    Ok(())
}

fn cmd_calibrate(args: &[String]) -> Result<(), String> {
    let mut dim: Option<usize> = None;
    let mut axis_x: Option<String> = None;
    let mut axis_y: Option<String> = None;
    let mut axis_z: Option<String> = None;
    let mut shape_s = "hull".to_string();
    let mut input_path: Option<String> = None;
    let mut alpha_s: Option<String> = None;
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dim" => {
                dim = Some(
                    next_arg(args, &mut i, "--dim")?
                        .parse::<usize>()
                        .map_err(|_| "--dim must be 2 or 3".to_string())?,
                )
            }
            "--axis-x" => axis_x = Some(next_arg(args, &mut i, "--axis-x")?.to_string()),
            "--axis-y" => axis_y = Some(next_arg(args, &mut i, "--axis-y")?.to_string()),
            "--axis-z" => axis_z = Some(next_arg(args, &mut i, "--axis-z")?.to_string()),
            "--shape" => shape_s = next_arg(args, &mut i, "--shape")?.to_string(),
            "--input" => input_path = Some(next_arg(args, &mut i, "--input")?.to_string()),
            "--alpha" => alpha_s = Some(next_arg(args, &mut i, "--alpha")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}' for calibrate", other)),
        }
        i += 1;
    }
    let d = dim.ok_or("calibrate requires --dim 2 or --dim 3")?;
    let ax = axis_x.ok_or("calibrate requires --axis-x")?;
    let ay = axis_y.ok_or("calibrate requires --axis-y")?;
    let inp = input_path.ok_or("calibrate requires --input")?;
    let a_str = alpha_s.ok_or("calibrate requires --alpha")?;
    let alpha = parse_alpha(&a_str).map_err(|e| format!("invalid --alpha '{}': {}", a_str, e))?;
    let raw = read_text_or_stdin(&inp, "calibration pairs")?;
    let pairs = parse_cal_pairs_jsonl(&raw).map_err(|e| e.to_string())?;
    match d {
        2 => {
            let shape = CalShape::parse(&shape_s).map_err(|e| e.to_string())?;
            let rep = calibrate_2d(&pairs, &ax, &ay, alpha, shape).map_err(|e| e.to_string())?;
            if as_json {
                println!("{}", rep.to_json().to_json_string());
            } else {
                println!(
                    "calibrate 2d ({}): n_fit={} n_cal={} q_hat={} area={:.4} cal_cov={:.4}",
                    rep.shape.as_str(),
                    rep.n_fit,
                    rep.n_cal,
                    rat_to_string(rep.q_hat),
                    rep.template_area,
                    rep.empirical_cal_coverage
                );
            }
        }
        3 => {
            let az = axis_z.ok_or("calibrate --dim 3 requires --axis-z")?;
            let rep = calibrate_3d(&pairs, &ax, &ay, &az, alpha).map_err(|e| e.to_string())?;
            if as_json {
                println!("{}", rep.to_json().to_json_string());
            } else {
                println!(
                    "calibrate 3d: n_fit={} n_cal={} q_hat={} cal_cov={:.4}",
                    rep.n_fit,
                    rep.n_cal,
                    rat_to_string(rep.q_hat),
                    rep.empirical_cal_coverage
                );
            }
        }
        _ => return Err("calibrate --dim must be 2 or 3".to_string()),
    }
    Ok(())
}

fn cmd_tier_eval(args: &[String]) -> Result<(), String> {
    let mut atlas_path: Option<String> = None;
    let mut spec_path: Option<String> = None;
    let mut tiers_path: Option<String> = None;
    let mut input_path: Option<String> = None;
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--tiers" => tiers_path = Some(next_arg(args, &mut i, "--tiers")?.to_string()),
            "--input" => input_path = Some(next_arg(args, &mut i, "--input")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}' for tier-eval", other)),
        }
        i += 1;
    }
    if atlas_path.is_some() == spec_path.is_some() {
        return Err("tier-eval requires exactly one of --atlas or --spec".to_string());
    }
    let tp = tiers_path.ok_or("tier-eval requires --tiers")?;
    let inp = input_path.ok_or("tier-eval requires --input")?;
    let raw_tiers =
        fs::read_to_string(&tp).map_err(|e| format!("failed to read tiers '{}': {}", tp, e))?;
    let cb = TierCodebook::from_json_str(&raw_tiers).map_err(|e| e.to_string())?;
    let raw_rows = read_text_or_stdin(&inp, "tier rows")?;
    let rows = parse_tier_rows_jsonl(&raw_rows).map_err(|e| e.to_string())?;

    let rep = if let Some(ap) = atlas_path {
        let atlas = load_atlas(&ap)?;
        eval_tier_rows_2d(&atlas, &cb, &rows).map_err(|e| e.to_string())?
    } else {
        let spec = load_cond3d_spec(&spec_path.unwrap())?;
        eval_tier_rows_3d(&spec, &cb, &rows).map_err(|e| e.to_string())?
    };
    if as_json {
        println!("{}", rep.to_json().to_json_string());
    } else {
        println!(
            "tier-eval {}: rows={} resolved={} coarse_early_exit={} needs_refinement={}",
            rep.graph_id,
            rep.n_rows,
            rep.resolved_count,
            rep.coarse_early_exit_count,
            rep.needs_refinement_count
        );
    }
    Ok(())
}

fn cmd_extract(args: &[String]) -> Result<(), String> {
    let mut schema_path: Option<String> = None;
    let mut input_path: Option<String> = None;
    let mut doc_id = "doc_1".to_string();
    let mut atlas_path: Option<String> = None;
    let mut spec_path: Option<String> = None;
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--schema" => schema_path = Some(next_arg(args, &mut i, "--schema")?.to_string()),
            "--input" => input_path = Some(next_arg(args, &mut i, "--input")?.to_string()),
            "--id" => doc_id = next_arg(args, &mut i, "--id")?.to_string(),
            "--atlas" => atlas_path = Some(next_arg(args, &mut i, "--atlas")?.to_string()),
            "--spec" => spec_path = Some(next_arg(args, &mut i, "--spec")?.to_string()),
            "--json" => as_json = true,
            other => return Err(format!("unknown flag '{}' for extract", other)),
        }
        i += 1;
    }
    if atlas_path.is_some() && spec_path.is_some() {
        return Err("extract accepts at most one of --atlas or --spec".to_string());
    }
    let scp = schema_path.ok_or("extract requires --schema")?;
    let inp = input_path.ok_or("extract requires --input")?;
    let raw_schema = fs::read_to_string(&scp)
        .map_err(|e| format!("failed to read extract schema '{}': {}", scp, e))?;
    let schema = ExtractSchema::from_json_str(&raw_schema).map_err(|e| e.to_string())?;
    let text = read_text_or_stdin(&inp, "document")?;
    let rep = extract_facets_from_text(&doc_id, &text, &schema).map_err(|e| e.to_string())?;

    let mut out_json = rep.to_json();
    if let Some(ap) = atlas_path {
        let atlas = load_atlas(&ap)?;
        let ev = eval_feature_rows_2d(&atlas, std::slice::from_ref(&rep.feature_row))
            .map_err(|e| e.to_string())?;
        if let JsonValue::Object(ref mut m) = out_json {
            m.insert("eval".to_string(), ev.to_json());
        }
    } else if let Some(sp) = spec_path {
        let spec = load_cond3d_spec(&sp)?;
        let ev = eval_feature_rows_3d(&spec, std::slice::from_ref(&rep.feature_row))
            .map_err(|e| e.to_string())?;
        if let JsonValue::Object(ref mut m) = out_json {
            m.insert("eval".to_string(), ev.to_json());
        }
    }

    if as_json {
        println!("{}", out_json.to_json_string());
    } else {
        println!(
            "extract {}: extracted={} missing={} conflicts={} spans={}",
            rep.id,
            rep.extracted_count,
            rep.missing_count,
            rep.conflicts.len(),
            rep.provenance.len()
        );
    }
    Ok(())
}

fn cmd_molecule_eval(args: &[String]) -> Result<(), String> {
    let mut graph_path: Option<String> = None;
    let mut input_path: Option<String> = None;
    let mut active_axes: Vec<String> = Vec::new();
    let mut outputs: Vec<String> = Vec::new();
    let mut base_params: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut base_circumstances: BTreeMap<String, JsonValue> = BTreeMap::new();
    let mut capacity: usize = DEFAULT_MOLECULE_CAPACITY;
    let mut tile_width: Option<Rat> = None;
    let mut include_param_bounds = true;
    let mut strict_missing = false;
    let mut graphula_bin = env::var("GRAPHULA_BIN").unwrap_or_else(|_| "graphula".to_string());
    let mut cache_in: Option<String> = None;
    let mut cache_out: Option<String> = None;
    let mut as_json = false;
    let mut as_jsonl = false;
    let mut stats_only = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--graph" => graph_path = Some(next_arg(args, &mut i, "--graph")?.to_string()),
            "--input" => input_path = Some(next_arg(args, &mut i, "--input")?.to_string()),
            "--axes" => {
                let raw = next_arg(args, &mut i, "--axes")?;
                for part in raw.split(',') {
                    let t = part.trim();
                    if !t.is_empty() {
                        active_axes.push(t.to_string());
                    }
                }
            }
            "--axis" => {
                let a = next_arg(args, &mut i, "--axis")?.trim().to_string();
                if a.is_empty() {
                    return Err("--axis expects a non-empty parameter name".to_string());
                }
                active_axes.push(a);
            }
            "--output" => outputs.push(next_arg(args, &mut i, "--output")?.to_string()),
            "--param" => {
                let kv = next_arg(args, &mut i, "--param")?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("--param expects key=value, got '{}'", kv))?;
                let k = k.trim().to_string();
                let v = v.trim();
                if v.eq_ignore_ascii_case("missing")
                    || v.eq_ignore_ascii_case("null")
                    || v.eq_ignore_ascii_case("none")
                {
                    base_params.insert(k, None);
                } else {
                    let r = Rat::parse(v).map_err(|e| e.to_string())?;
                    base_params.insert(k, Some(rat_to_string(r)));
                }
            }
            "--circumstance" => {
                let kv = next_arg(args, &mut i, "--circumstance")?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("--circumstance expects key=value, got '{}'", kv))?;
                let k = k.trim().to_string();
                let v = v.trim();
                if v.eq_ignore_ascii_case("missing") || v.eq_ignore_ascii_case("null") {
                    base_circumstances.insert(k, JsonValue::Null);
                } else {
                    base_circumstances.insert(k, JsonValue::Str(v.to_string()));
                }
            }
            "--circumstance-json" => {
                let kv = next_arg(args, &mut i, "--circumstance-json")?;
                let (k, raw_v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("--circumstance-json expects key=json, got '{}'", kv))?;
                let parsed = parse_json(raw_v).map_err(|e| e.to_string())?;
                base_circumstances.insert(k.trim().to_string(), parsed);
            }
            "--capacity" => {
                let raw = next_arg(args, &mut i, "--capacity")?;
                capacity = raw
                    .parse::<usize>()
                    .map_err(|_| format!("--capacity expects a positive integer, got '{}'", raw))?;
            }
            "--tile-width" => {
                let raw = next_arg(args, &mut i, "--tile-width")?;
                let r = Rat::parse(raw).map_err(|e| e.to_string())?;
                if r.num <= 0 {
                    return Err("--tile-width must be strictly positive".to_string());
                }
                tile_width = Some(r);
            }
            "--no-param-bounds" => include_param_bounds = false,
            "--strict-missing" => strict_missing = true,
            "--graphula-bin" => {
                graphula_bin = next_arg(args, &mut i, "--graphula-bin")?.to_string()
            }
            "--cache-in" => cache_in = Some(next_arg(args, &mut i, "--cache-in")?.to_string()),
            "--cache-out" => cache_out = Some(next_arg(args, &mut i, "--cache-out")?.to_string()),
            "--json" => as_json = true,
            "--jsonl" => as_jsonl = true,
            "--stats-only" => stats_only = true,
            other => return Err(format!("unknown flag '{}' for molecule-eval", other)),
        }
        i += 1;
    }

    let mode_count = (as_json as u8) + (as_jsonl as u8) + (stats_only as u8);
    if mode_count > 1 {
        return Err(
            "molecule-eval accepts at most one of --json, --jsonl, or --stats-only".to_string(),
        );
    }

    let gpath = graph_path.ok_or("molecule-eval requires --graph <graph.json>")?;
    let ipath = input_path.ok_or("molecule-eval requires --input <queries.jsonl|->")?;

    // Read & inspect the graph upfront so graph_id, graph_sha256, default-bearing fields,
    // and omitted --axes / --output selections are canonical before restoring `--cache-in`.
    let graph_bytes =
        fs::read(&gpath).map_err(|e| format!("failed to read graph '{}': {}", gpath, e))?;
    let graph_sha256 = sha256_hex(&graph_bytes);
    let graph_str = String::from_utf8(graph_bytes)
        .map_err(|_| format!("graph '{}' is not valid UTF-8", gpath))?;
    let graph_json =
        parse_json(&graph_str).map_err(|e| format!("failed to parse graph '{}': {}", gpath, e))?;
    let graph_obj = graph_json
        .as_obj()
        .map_err(|e| format!("graph '{}' must be a JSON object: {}", gpath, e))?;
    let graph_id = graph_obj
        .get("id")
        .and_then(|v| v.as_str().ok())
        .ok_or_else(|| format!("graph '{}' missing string 'id'", gpath))?
        .to_string();

    let mut declared_numeric_params: Vec<String> = Vec::new();
    let mut graph_defaulted_params: BTreeSet<String> = BTreeSet::new();
    if let Some(params_val) = graph_obj.get("params") {
        let arr = params_val
            .as_arr()
            .map_err(|e| format!("graph '{}' 'params': {}", gpath, e))?;
        for pv in arr {
            let po = pv
                .as_obj()
                .map_err(|e| format!("graph '{}' param entry: {}", gpath, e))?;
            let name = po
                .get("name")
                .and_then(|v| v.as_str().ok())
                .ok_or_else(|| format!("graph '{}' param missing 'name'", gpath))?;
            declared_numeric_params.push(name.to_string());
            if matches!(po.get("default"), Some(v) if *v != JsonValue::Null) {
                graph_defaulted_params.insert(name.to_string());
            }
        }
    }

    let mut graph_defaulted_circumstances: BTreeSet<String> = BTreeSet::new();
    if let Some(circs_val) = graph_obj.get("circumstances") {
        let arr = circs_val
            .as_arr()
            .map_err(|e| format!("graph '{}' 'circumstances': {}", gpath, e))?;
        for cv in arr {
            let co = cv
                .as_obj()
                .map_err(|e| format!("graph '{}' circumstance entry: {}", gpath, e))?;
            if let Some(name) = co.get("name").and_then(|v| v.as_str().ok()) {
                if matches!(co.get("default"), Some(v) if *v != JsonValue::Null) {
                    graph_defaulted_circumstances.insert(name.to_string());
                }
            }
        }
    }

    if outputs.is_empty() {
        if let Some(nodes_val) = graph_obj.get("nodes") {
            let arr = nodes_val
                .as_arr()
                .map_err(|e| format!("graph '{}' 'nodes': {}", gpath, e))?;
            if let Some(last) = arr.last() {
                if let Some(id) = last
                    .as_obj()
                    .ok()
                    .and_then(|m| m.get("id"))
                    .and_then(|v| v.as_str().ok())
                {
                    outputs.push(id.to_string());
                }
            }
        }
    }
    outputs.sort();
    outputs.dedup();

    if active_axes.is_empty() {
        for name in &declared_numeric_params {
            if !base_params.contains_key(name) {
                active_axes.push(name.clone());
            }
        }
    }
    active_axes.sort();
    active_axes.dedup();
    let retain_raw_json = cache_out.is_some();

    let eval_ctx =
        MoleculeEvalContext::new(&active_axes, &base_params, &base_circumstances, &outputs)
            .with_graph_id(&graph_id)
            .with_graph_sha256(&graph_sha256)
            .with_include_param_bounds(include_param_bounds)
            .with_strict_missing(strict_missing)
            .with_graph_defaults(&graph_defaulted_params, &graph_defaulted_circumstances);

    let mut cache = match cache_in {
        Some(ref cp) => {
            let raw_snap = fs::read_to_string(cp)
                .map_err(|e| format!("failed to read molecule cache '{}': {}", cp, e))?;
            let mut restored = MoleculeCache::from_snapshot_str_with_options(
                &raw_snap,
                capacity,
                tile_width,
                retain_raw_json,
                InMemoryTileKv::default(),
            )
            .map_err(|e| e.to_string())?;
            restored
                .validate_graph_identity(&graph_id, Some(&graph_sha256))
                .map_err(|e| e.to_string())?;
            restored.set_graph_identity(graph_id.clone(), Some(graph_sha256.clone()));
            restored
                .prewarm_tile_kv(&eval_ctx)
                .map_err(|e| e.to_string())?;
            restored
        }
        None => {
            let mut fresh = MoleculeCache::with_kv(capacity, tile_width, InMemoryTileKv::default())
                .map_err(|e| e.to_string())?;
            fresh.set_graph_identity(graph_id.clone(), Some(graph_sha256.clone()));
            fresh
        }
    };

    let mut extractor = SubprocessCellExtractor {
        graphula_bin,
        graph_path: gpath.clone(),
        active_axes: active_axes.clone(),
        outputs: outputs.clone(),
        base_params: base_params.clone(),
        base_circumstances: base_circumstances.clone(),
        include_param_bounds,
        strict_missing,
        retain_raw_json,
    };

    // Stream input line-by-line so arbitrarily large query logs run in O(K) memory!
    let reader: Box<dyn BufRead> = if ipath == "-" {
        Box::new(io::BufReader::new(io::stdin()))
    } else {
        let f = fs::File::open(&ipath)
            .map_err(|e| format!("failed to open molecule queries '{}': {}", ipath, e))?;
        Box::new(io::BufReader::new(f))
    };

    let active_set: BTreeSet<&str> = active_axes.iter().map(String::as_str).collect();
    let streaming_mode = as_jsonl || stats_only;
    let mut items = Vec::new();

    let stdout = io::stdout();
    let mut out_writer = io::BufWriter::new(stdout.lock());

    for (line_idx, line_res) in reader.lines().enumerate() {
        let line = line_res.map_err(|e| format!("failed reading line {}: {}", line_idx + 1, e))?;
        let Some(q) = parse_molecule_query_line(&line, line_idx + 1, &active_set)
            .map_err(|e| e.to_string())?
        else {
            continue;
        };
        let res = cache
            .resolve(&q, &eval_ctx, &mut extractor)
            .map_err(|e| e.to_string())?;
        if as_jsonl {
            writeln!(out_writer, "{}", res.to_json().to_json_string())
                .map_err(|e| format!("failed writing jsonl output: {}", e))?;
        } else if !stats_only {
            items.push(res);
        }
    }

    if let Some(ref dest) = cache_out {
        if let Some(parent) = Path::new(dest).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(dest, cache.snapshot_json().to_json_string())
            .map_err(|e| format!("failed writing molecule cache '{}': {}", dest, e))?;
    }

    let stats = cache.stats();
    let bonds = cache.bonds();

    if streaming_mode {
        let summary = molecule_summary_json(&graph_id, &active_axes, &stats, &bonds);
        writeln!(out_writer, "{}", summary.to_json_string())
            .map_err(|e| format!("failed writing summary output: {}", e))?;
        out_writer
            .flush()
            .map_err(|e| format!("failed flushing stdout: {}", e))?;
    } else if as_json {
        let report = MoleculeEvalReport {
            graph_id,
            active_axes,
            stats,
            bonds,
            items,
        };
        writeln!(out_writer, "{}", report.to_json().to_json_string())
            .map_err(|e| format!("failed writing json output: {}", e))?;
        out_writer
            .flush()
            .map_err(|e| format!("failed flushing stdout: {}", e))?;
    } else {
        writeln!(
            out_writer,
            "molecule-eval {}: queries={} | hits={} (pure_tile_kv={}, solid_core={}, polytope_shell={}) | misses={} | cached_atoms={}/{} | kv_tiles={} | evictions={} | bonds={}",
            graph_id,
            stats.total_queries,
            stats.total_hits(),
            stats.pure_tile_kv_hits,
            stats.solid_core_hits,
            stats.polytope_shell_hits,
            stats.cache_misses,
            stats.cached_atoms,
            stats.capacity,
            stats.tile_kv_entries,
            stats.evictions,
            stats.discovered_bonds,
        )
        .map_err(|e| format!("failed writing text output: {}", e))?;
        for it in &items {
            writeln!(
                out_writer,
                "  {} [{}] cell={} outputs={}",
                it.id,
                it.hit_tier.as_str(),
                it.cell_id,
                it.to_json().to_json_string()
            )
            .map_err(|e| format!("failed writing item output: {}", e))?;
        }
        out_writer
            .flush()
            .map_err(|e| format!("failed flushing stdout: {}", e))?;
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
        process::exit(1);
    }
    let res = match args[1].as_str() {
        "version" => cmd_version(&args[2..]),
        "compile-atlas" => cmd_compile_atlas(&args[2..]),
        "compile-rules" => cmd_compile_rules(&args[2..]),
        "cond3d-slice" => cmd_cond3d_slice(&args[2..]),
        "cond3d-locate" => cmd_cond3d_locate(&args[2..]),
        "cond3d-partial" => cmd_cond3d_partial(&args[2..]),
        "cond3d-box" => cmd_cond3d_box(&args[2..]),
        "cond3d-diff" => cmd_cond3d_diff(&args[2..]),
        "cond3d-counterfactual" => cmd_cond3d_counterfactual(&args[2..]),
        "cond3d-bench" => cmd_cond3d_bench(&args[2..]),
        "locate" => cmd_locate(&args[2..]),
        "partial" => cmd_partial(&args[2..]),
        "box-query" => cmd_box_query(&args[2..]),
        "convex-query" => cmd_convex_query(&args[2..]),
        "calibrate" => cmd_calibrate(&args[2..]),
        "tier-eval" => cmd_tier_eval(&args[2..]),
        "extract" => cmd_extract(&args[2..]),
        "batch-eval" => cmd_batch_eval(&args[2..]),
        "cliff-band" => cmd_cliff_band(&args[2..]),
        "counterfactual" => cmd_counterfactual(&args[2..]),
        "diff-atlas" => cmd_diff_atlas(&args[2..]),
        "multi-locate" => cmd_multi_query(&args[2..], false),
        "multi-partial" => cmd_multi_query(&args[2..], true),
        "molecule-eval" => cmd_molecule_eval(&args[2..]),
        "mine-boundary" => cmd_mine_boundary(&args[2..]),
        "export-html" => cmd_export_html(&args[2..]),
        "export-cond3d-html" => cmd_export_cond3d_html(&args[2..]),
        "stats" => cmd_stats(&args[2..]),
        "serve" => cmd_serve(&args[2..]),
        "bench" => cmd_bench(&args[2..]),
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        other => Err(format!("unknown subcommand '{}'", other)),
    };
    if let Err(err) = res {
        eprintln!("error: {}", err);
        process::exit(1);
    }
}
