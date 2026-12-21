use std::collections::{BTreeMap, BTreeSet};

use crate::atlas::Atlas2D;
use crate::cond3d::{Cond3DIndex, Cond3DSpec};
use crate::error::LookupError;
use crate::index::RegimeIndex;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, Rat};

pub const TIERS_SCHEMA_V1: &str = "graphula-lookup.tiers/v1";

#[derive(Debug, Clone)]
pub struct TierInterval {
    pub name: String,
    pub min: Rat,
    pub max: Rat,
}

#[derive(Debug, Clone)]
pub struct TierCodebook {
    pub axes: BTreeMap<String, Vec<TierInterval>>,
}

impl TierCodebook {
    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        let obj = val.as_obj()?;
        if let Some(s) = obj.get("schema") {
            let s_str = s.as_str()?;
            if s_str != TIERS_SCHEMA_V1 {
                return Err(LookupError(format!(
                    "unsupported tiers schema '{}' (expected '{}')",
                    s_str, TIERS_SCHEMA_V1
                )));
            }
        }
        let axes_obj = obj
            .get("axes")
            .ok_or_else(|| LookupError("tier codebook missing 'axes'".to_string()))?
            .as_obj()?;
        let mut axes = BTreeMap::new();
        for (axis_name, v) in axes_obj {
            let arr = v
                .as_arr()
                .map_err(|e| LookupError(format!("tier codebook axis '{}': {}", axis_name, e)))?;
            let mut seen = BTreeSet::new();
            let mut intervals = Vec::with_capacity(arr.len());
            for (i, item) in arr.iter().enumerate() {
                let tobj = item
                    .as_obj()
                    .map_err(|e| LookupError(format!("axis '{}' tier[{}]: {}", axis_name, i, e)))?;
                let name = tobj
                    .get("name")
                    .ok_or_else(|| {
                        LookupError(format!("axis '{}' tier[{}] missing 'name'", axis_name, i))
                    })?
                    .as_str()
                    .map_err(|e| {
                        LookupError(format!("axis '{}' tier[{}].name: {}", axis_name, i, e))
                    })?
                    .trim()
                    .to_string();
                if name.is_empty() {
                    return Err(LookupError(format!(
                        "axis '{}' tier[{}] name must be non-empty",
                        axis_name, i
                    )));
                }
                if !seen.insert(name.clone()) {
                    return Err(LookupError(format!(
                        "axis '{}' has duplicate tier name '{}'",
                        axis_name, name
                    )));
                }
                let min = tobj
                    .get("min")
                    .ok_or_else(|| {
                        LookupError(format!(
                            "axis '{}' tier '{}' missing 'min'",
                            axis_name, name
                        ))
                    })?
                    .as_exact_rat()
                    .map_err(|e| {
                        LookupError(format!("axis '{}' tier '{}'.min: {}", axis_name, name, e))
                    })?;
                let max = tobj
                    .get("max")
                    .ok_or_else(|| {
                        LookupError(format!(
                            "axis '{}' tier '{}' missing 'max'",
                            axis_name, name
                        ))
                    })?
                    .as_exact_rat()
                    .map_err(|e| {
                        LookupError(format!("axis '{}' tier '{}'.max: {}", axis_name, name, e))
                    })?;
                if min > max {
                    return Err(LookupError(format!(
                        "axis '{}' tier '{}' has min > max ({} > {})",
                        axis_name,
                        name,
                        rat_to_string(min),
                        rat_to_string(max)
                    )));
                }
                intervals.push(TierInterval { name, min, max });
            }
            axes.insert(axis_name.clone(), intervals);
        }
        Ok(Self { axes })
    }

    pub fn lookup(&self, axis: &str, tier_name: &str) -> Option<(Rat, Rat)> {
        self.axes
            .get(axis)?
            .iter()
            .find(|t| t.name == tier_name)
            .map(|t| (t.min, t.max))
    }
}

#[derive(Debug, Clone)]
pub enum TierCellInput {
    Null,
    Token(String),
}

#[derive(Debug, Clone)]
pub struct TierRowInput {
    pub id: String,
    pub tiers: BTreeMap<String, TierCellInput>,
}

/// Parses JSONL tier rows `{"id": "...", "tiers": {"axis": "tier_name" | "exact_q" | null}}`.
/// Rejects raw IEEE-754 floats fail-closed.
pub fn parse_tier_rows_jsonl(raw: &str) -> Result<Vec<TierRowInput>, LookupError> {
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ln = idx + 1;
        let val = parse_json(trimmed).map_err(|e| LookupError(format!("line {}: {}", ln, e)))?;
        let obj = val
            .as_obj()
            .map_err(|e| LookupError(format!("line {}: {}", ln, e)))?;
        let id = obj
            .get("id")
            .ok_or_else(|| LookupError(format!("line {}: missing 'id'", ln)))?
            .as_str()
            .map_err(|e| LookupError(format!("line {} field 'id': {}", ln, e)))?
            .to_string();
        let tobj = obj
            .get("tiers")
            .ok_or_else(|| LookupError(format!("line {}: missing 'tiers'", ln)))?
            .as_obj()
            .map_err(|e| LookupError(format!("line {} field 'tiers': {}", ln, e)))?;
        let mut tiers = BTreeMap::new();
        for (k, v) in tobj {
            let cell = match v {
                JsonValue::Null => TierCellInput::Null,
                JsonValue::Str(s) => TierCellInput::Token(s.trim().to_string()),
                JsonValue::Int(i) => TierCellInput::Token(i.to_string()),
                JsonValue::RawFloat(raw_f) => {
                    return Err(LookupError(format!(
                        "line {} tier '{}': raw IEEE-754 float '{}' rejected fail-closed",
                        ln, k, raw_f
                    )));
                }
                _ => {
                    return Err(LookupError(format!(
                        "line {} tier '{}': expected tier string, exact int, or null",
                        ln, k
                    )));
                }
            };
            tiers.insert(k.clone(), cell);
        }
        out.push(TierRowInput { id, tiers });
    }
    Ok(out)
}

fn resolve_axis_interval(
    row: &TierRowInput,
    codebook: &TierCodebook,
    axis: &str,
    short_key: &str,
    dom_min: Rat,
    dom_max: Rat,
) -> Result<(Rat, Rat, bool), LookupError> {
    let cell = row.tiers.get(axis).or_else(|| row.tiers.get(short_key));
    match cell {
        None | Some(TierCellInput::Null) => Ok((dom_min, dom_max, true)),
        Some(TierCellInput::Token(tok)) => {
            if let Some((lo, hi)) = codebook.lookup(axis, tok) {
                return Ok((lo, hi, true));
            }
            match Rat::parse(tok) {
                Ok(val) => Ok((val, val, false)),
                Err(_) => Err(LookupError(format!(
                    "row '{}' axis '{}': unknown tier name or malformed rational '{}'",
                    row.id, axis, tok
                ))),
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct TierEvalItem {
    pub id: String,
    pub status: String,
    pub resolved: bool,
    pub coarse_early_exit: bool,
    pub verdict: Option<String>,
    pub resolved_at_level: Option<u8>,
    pub escalate: bool,
    pub reachable_verdicts: Vec<String>,
    pub verdict_shares: BTreeMap<String, f64>,
    pub box_entropy_bits: f64,
    pub refine_axes: Vec<String>,
}

impl TierEvalItem {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), JsonValue::Str(self.id.clone()));
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("resolved".to_string(), JsonValue::Bool(self.resolved));
        m.insert(
            "coarse_early_exit".to_string(),
            JsonValue::Bool(self.coarse_early_exit),
        );
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "resolved_at_level".to_string(),
            match self.resolved_at_level {
                Some(lv) => JsonValue::Int(lv as i128),
                None => JsonValue::Null,
            },
        );
        m.insert("escalate".to_string(), JsonValue::Bool(self.escalate));
        m.insert(
            "reachable_verdicts".to_string(),
            JsonValue::Array(
                self.reachable_verdicts
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        let shares = self
            .verdict_shares
            .iter()
            .map(|(k, &v)| (k.clone(), JsonValue::RawFloat(format!("{:.6}", v))))
            .collect();
        m.insert("verdict_shares".to_string(), JsonValue::Object(shares));
        m.insert(
            "box_entropy_bits".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.box_entropy_bits)),
        );
        m.insert(
            "refine_axes".to_string(),
            JsonValue::Array(
                self.refine_axes
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct TierEvalReport {
    pub graph_id: String,
    pub n_rows: usize,
    pub resolved_count: usize,
    pub coarse_early_exit_count: usize,
    pub needs_refinement_count: usize,
    pub items: Vec<TierEvalItem>,
}

impl TierEvalReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(TIERS_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("tier_eval".to_string()));
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("n_rows".to_string(), JsonValue::Int(self.n_rows as i128));
        m.insert(
            "resolved_count".to_string(),
            JsonValue::Int(self.resolved_count as i128),
        );
        m.insert(
            "coarse_early_exit_count".to_string(),
            JsonValue::Int(self.coarse_early_exit_count as i128),
        );
        m.insert(
            "needs_refinement_count".to_string(),
            JsonValue::Int(self.needs_refinement_count as i128),
        );
        m.insert(
            "items".to_string(),
            JsonValue::Array(self.items.iter().map(TierEvalItem::to_json).collect()),
        );
        JsonValue::Object(m)
    }
}

fn summarize_tier_items(graph_id: String, items: Vec<TierEvalItem>) -> TierEvalReport {
    let mut resolved_count = 0usize;
    let mut coarse_early_exit_count = 0usize;
    let mut needs_refinement_count = 0usize;
    for it in &items {
        if it.resolved {
            resolved_count += 1;
        }
        if it.coarse_early_exit {
            coarse_early_exit_count += 1;
        }
        if it.escalate {
            needs_refinement_count += 1;
        }
    }
    let n_rows = items.len();
    TierEvalReport {
        graph_id,
        n_rows,
        resolved_count,
        coarse_early_exit_count,
        needs_refinement_count,
        items,
    }
}

/// Coarse-to-fine discrete tier evaluation over a 2D `Atlas2D`.
pub fn eval_tier_rows_2d(
    atlas: &Atlas2D,
    codebook: &TierCodebook,
    rows: &[TierRowInput],
) -> Result<TierEvalReport, LookupError> {
    let idx = RegimeIndex::build(atlas.clone(), &[]);
    let two = Rat::from_int(2);
    let mut items = Vec::with_capacity(rows.len());

    for row in rows {
        let (x0, x1, x_coarse) =
            resolve_axis_interval(row, codebook, &atlas.axis_x, "x", atlas.x_min, atlas.x_max)?;
        let (y0, y1, y_coarse) =
            resolve_axis_interval(row, codebook, &atlas.axis_y, "y", atlas.y_min, atlas.y_max)?;
        let all_coarse = x_coarse && y_coarse;
        let rep = idx.box_query(x0, x1, y0, y1)?;
        let resolved = rep.invariant && !rep.partially_outside_domain;
        let mut refine_axes = Vec::new();
        if !resolved && rep.status != "outsideScope" {
            let wide: Vec<(&str, bool)> = vec![(&atlas.axis_x, x0 < x1), (&atlas.axis_y, y0 < y1)];
            if x0 < x1 {
                let mx = x0.checked_add(x1)?.checked_div(two)?;
                let sub = idx.box_query(mx, mx, y0, y1)?;
                if sub.reachable_verdicts.len() < rep.reachable_verdicts.len() {
                    refine_axes.push(atlas.axis_x.clone());
                }
            }
            if y0 < y1 {
                let my = y0.checked_add(y1)?.checked_div(two)?;
                let sub = idx.box_query(x0, x1, my, my)?;
                if sub.reachable_verdicts.len() < rep.reachable_verdicts.len() {
                    refine_axes.push(atlas.axis_y.clone());
                }
            }
            if refine_axes.is_empty() {
                for (name, is_wide) in wide {
                    if is_wide {
                        refine_axes.push(name.to_string());
                    }
                }
            }
        }
        items.push(TierEvalItem {
            id: row.id.clone(),
            status: rep.status,
            resolved,
            coarse_early_exit: resolved && all_coarse,
            verdict: if resolved { rep.verdict } else { None },
            resolved_at_level: if resolved {
                Some(if all_coarse { 0 } else { 1 })
            } else {
                None
            },
            escalate: !resolved,
            reachable_verdicts: rep.reachable_verdicts,
            verdict_shares: rep.verdict_shares,
            box_entropy_bits: rep.box_entropy_bits,
            refine_axes,
        });
    }

    Ok(summarize_tier_items(atlas.graph_id.clone(), items))
}

/// Coarse-to-fine discrete tier evaluation over a conditional 3D `Cond3DSpec`.
pub fn eval_tier_rows_3d(
    spec: &Cond3DSpec,
    codebook: &TierCodebook,
    rows: &[TierRowInput],
) -> Result<TierEvalReport, LookupError> {
    let idx = Cond3DIndex::build(spec.clone(), &[])?;
    let two = Rat::from_int(2);
    let mut items = Vec::with_capacity(rows.len());

    for row in rows {
        let (x0, x1, x_coarse) =
            resolve_axis_interval(row, codebook, &spec.axis_x, "x", spec.min_x, spec.max_x)?;
        let (y0, y1, y_coarse) =
            resolve_axis_interval(row, codebook, &spec.axis_y, "y", spec.min_y, spec.max_y)?;
        let (z0, z1, z_coarse) =
            resolve_axis_interval(row, codebook, &spec.axis_z, "z", spec.min_z, spec.max_z)?;
        let all_coarse = x_coarse && y_coarse && z_coarse;
        let rep = idx.box_query3d(x0, x1, y0, y1, z0, z1)?;
        let resolved = rep.invariant && !rep.partially_outside_domain;
        let mut refine_axes = Vec::new();
        if !resolved && rep.status != "outsideScope" {
            if x0 < x1 {
                let mx = x0.checked_add(x1)?.checked_div(two)?;
                let sub = idx.box_query3d(mx, mx, y0, y1, z0, z1)?;
                if sub.reachable_verdicts.len() < rep.reachable_verdicts.len() {
                    refine_axes.push(spec.axis_x.clone());
                }
            }
            if y0 < y1 {
                let my = y0.checked_add(y1)?.checked_div(two)?;
                let sub = idx.box_query3d(x0, x1, my, my, z0, z1)?;
                if sub.reachable_verdicts.len() < rep.reachable_verdicts.len() {
                    refine_axes.push(spec.axis_y.clone());
                }
            }
            if z0 < z1 {
                let mz = z0.checked_add(z1)?.checked_div(two)?;
                let sub = idx.box_query3d(x0, x1, y0, y1, mz, mz)?;
                if sub.reachable_verdicts.len() < rep.reachable_verdicts.len() {
                    refine_axes.push(spec.axis_z.clone());
                }
            }
            if refine_axes.is_empty() {
                if x0 < x1 {
                    refine_axes.push(spec.axis_x.clone());
                }
                if y0 < y1 {
                    refine_axes.push(spec.axis_y.clone());
                }
                if z0 < z1 {
                    refine_axes.push(spec.axis_z.clone());
                }
            }
        }
        items.push(TierEvalItem {
            id: row.id.clone(),
            status: rep.status,
            resolved,
            coarse_early_exit: resolved && all_coarse,
            verdict: if resolved { rep.verdict } else { None },
            resolved_at_level: if resolved {
                Some(if all_coarse { 0 } else { 1 })
            } else {
                None
            },
            escalate: !resolved,
            reachable_verdicts: rep.reachable_verdicts,
            verdict_shares: rep.verdict_shares,
            box_entropy_bits: rep.box_entropy_bits,
            refine_axes,
        });
    }

    Ok(summarize_tier_items(spec.graph_id.clone(), items))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_eval_3d_coarse_early_exit_and_mixed_refinement() {
        let spec_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/news-triage-3d-v1.json"
        );
        let spec = Cond3DSpec::from_json_str(&std::fs::read_to_string(spec_path).unwrap()).unwrap();
        let cb = TierCodebook::from_json_str(
            r#"{
  "schema": "graphula-lookup.tiers/v1",
  "axes": {
    "source_trust": [
      {"name": "untrusted", "min": "0", "max": "20"},
      {"name": "standard", "min": "20", "max": "70"},
      {"name": "authoritative", "min": "70", "max": "100"}
    ],
    "velocity": [
      {"name": "quiet", "min": "0", "max": "30"},
      {"name": "steady", "min": "30", "max": "70"},
      {"name": "viral", "min": "70", "max": "100"}
    ],
    "age_hours": [
      {"name": "breaking", "min": "0", "max": "12"},
      {"name": "recent", "min": "12", "max": "60"},
      {"name": "stale", "min": "60", "max": "72"}
    ]
  }
}"#,
        )
        .unwrap();
        let rows = parse_tier_rows_jsonl(
            r#"{"id":"early_sup","tiers":{"source_trust":"untrusted","velocity":null,"age_hours":null}}
{"id":"early_arch","tiers":{"source_trust":"authoritative","velocity":null,"age_hours":"stale"}}
{"id":"mixed_pub","tiers":{"source_trust":"90","velocity":"viral","age_hours":"breaking"}}
{"id":"ambig","tiers":{"source_trust":"standard","velocity":"steady","age_hours":"breaking"}}"#,
        )
        .unwrap();
        let rep = eval_tier_rows_3d(&spec, &cb, &rows).unwrap();
        assert_eq!(rep.n_rows, 4);
        let by_id: BTreeMap<_, _> = rep.items.iter().map(|i| (i.id.as_str(), i)).collect();
        assert!(by_id["early_sup"].coarse_early_exit);
        assert_eq!(by_id["early_sup"].verdict.as_deref(), Some("suppress"));
        assert_eq!(by_id["early_sup"].resolved_at_level, Some(0));
        assert!(by_id["early_arch"].coarse_early_exit);
        assert_eq!(by_id["early_arch"].verdict.as_deref(), Some("archive_only"));
        assert!(by_id["mixed_pub"].resolved && !by_id["mixed_pub"].coarse_early_exit);
        assert_eq!(by_id["mixed_pub"].resolved_at_level, Some(1));
        assert!(by_id["ambig"].escalate && !by_id["ambig"].refine_axes.is_empty());
    }
}
