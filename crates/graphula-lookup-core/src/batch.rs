use std::collections::BTreeMap;

use crate::atlas::{Atlas2D, PartialAxis};
use crate::cond3d::{Cond3DIndex, Cond3DSpec};
use crate::error::LookupError;
use crate::index::RegimeIndex;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, Rat};

pub const FEATURE_BATCH_SCHEMA_V1: &str = "graphula-lookup.batch-eval/v1";

#[derive(Debug, Clone)]
pub struct FeatureRowInput {
    pub id: String,
    pub circumstances: BTreeMap<String, Option<String>>,
    pub params: BTreeMap<String, Option<Rat>>,
    pub uncertainty: BTreeMap<String, Rat>,
}

#[derive(Debug, Clone)]
pub struct BatchEvalItem {
    pub id: String,
    pub mode: String,
    pub status: String,
    pub verdict: Option<String>,
    pub invariant: bool,
    pub escalate: bool,
    pub early_exit: bool,
    pub missing_axes: Vec<String>,
    pub uncertain_axes: Vec<String>,
    pub reachable_verdicts: Vec<String>,
    pub verdict_shares: BTreeMap<String, f64>,
    pub box_entropy_bits: f64,
    pub nearest_cliff_dist: Option<f64>,
}

impl BatchEvalItem {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), JsonValue::Str(self.id.clone()));
        m.insert("mode".to_string(), JsonValue::Str(self.mode.clone()));
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert(
            "verdict".to_string(),
            match &self.verdict {
                Some(v) => JsonValue::Str(v.clone()),
                None => JsonValue::Null,
            },
        );
        m.insert("invariant".to_string(), JsonValue::Bool(self.invariant));
        m.insert("escalate".to_string(), JsonValue::Bool(self.escalate));
        m.insert("early_exit".to_string(), JsonValue::Bool(self.early_exit));
        m.insert(
            "missing_axes".to_string(),
            JsonValue::Array(
                self.missing_axes
                    .iter()
                    .map(|s| JsonValue::Str(s.clone()))
                    .collect(),
            ),
        );
        m.insert(
            "uncertain_axes".to_string(),
            JsonValue::Array(
                self.uncertain_axes
                    .iter()
                    .map(|s| JsonValue::Str(s.clone()))
                    .collect(),
            ),
        );
        m.insert(
            "reachable_verdicts".to_string(),
            JsonValue::Array(
                self.reachable_verdicts
                    .iter()
                    .map(|s| JsonValue::Str(s.clone()))
                    .collect(),
            ),
        );
        let mut shares_obj = BTreeMap::new();
        for (k, v) in &self.verdict_shares {
            shares_obj.insert(k.clone(), JsonValue::RawFloat(format!("{:.6}", v)));
        }
        m.insert("verdict_shares".to_string(), JsonValue::Object(shares_obj));
        m.insert(
            "box_entropy_bits".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.box_entropy_bits)),
        );
        m.insert(
            "nearest_cliff_dist".to_string(),
            match self.nearest_cliff_dist {
                Some(d) => JsonValue::RawFloat(format!("{:.6}", d)),
                None => JsonValue::Null,
            },
        );
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct BatchEvalReport {
    pub graph_id: String,
    pub n_rows: usize,
    pub determined_count: usize,
    pub unresolved_count: usize,
    pub outside_scope_count: usize,
    pub escalated_count: usize,
    pub early_exit_count: usize,
    pub items: Vec<BatchEvalItem>,
}

impl BatchEvalReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(FEATURE_BATCH_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("batch_eval".to_string()));
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("n_rows".to_string(), JsonValue::Int(self.n_rows as i128));
        m.insert(
            "determined_count".to_string(),
            JsonValue::Int(self.determined_count as i128),
        );
        m.insert(
            "unresolved_count".to_string(),
            JsonValue::Int(self.unresolved_count as i128),
        );
        m.insert(
            "outside_scope_count".to_string(),
            JsonValue::Int(self.outside_scope_count as i128),
        );
        m.insert(
            "escalated_count".to_string(),
            JsonValue::Int(self.escalated_count as i128),
        );
        m.insert(
            "early_exit_count".to_string(),
            JsonValue::Int(self.early_exit_count as i128),
        );
        m.insert(
            "items".to_string(),
            JsonValue::Array(self.items.iter().map(BatchEvalItem::to_json).collect()),
        );
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct BatchCompareItem {
    pub id: String,
    pub drifted: bool,
    pub old: BatchEvalItem,
    pub new: BatchEvalItem,
}

impl BatchCompareItem {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), JsonValue::Str(self.id.clone()));
        m.insert("drifted".to_string(), JsonValue::Bool(self.drifted));
        m.insert("old".to_string(), self.old.to_json());
        m.insert("new".to_string(), self.new.to_json());
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct BatchCompareReport {
    pub old_graph_id: String,
    pub new_graph_id: String,
    pub n_rows: usize,
    pub drifted_count: usize,
    pub items: Vec<BatchCompareItem>,
}

impl BatchCompareReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(FEATURE_BATCH_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("batch_eval_compare".to_string()),
        );
        m.insert(
            "old_graph_id".to_string(),
            JsonValue::Str(self.old_graph_id.clone()),
        );
        m.insert(
            "new_graph_id".to_string(),
            JsonValue::Str(self.new_graph_id.clone()),
        );
        m.insert("n_rows".to_string(), JsonValue::Int(self.n_rows as i128));
        m.insert(
            "drifted_count".to_string(),
            JsonValue::Int(self.drifted_count as i128),
        );
        m.insert(
            "items".to_string(),
            JsonValue::Array(self.items.iter().map(BatchCompareItem::to_json).collect()),
        );
        JsonValue::Object(m)
    }
}

/// Parse nested `{id, circumstances?, params, uncertainty?}` JSONL feature rows.
/// Unobserved parameters encoded as JSON `null` stay `None` (never defaulted to zero),
/// and raw IEEE-754 floats or negative uncertainty half-widths fail closed.
pub fn parse_feature_rows_jsonl(raw: &str) -> Result<Vec<FeatureRowInput>, LookupError> {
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
        if id.trim().is_empty() {
            return Err(LookupError(format!("line {}: 'id' must be non-empty", ln)));
        }

        let mut circumstances = BTreeMap::new();
        if let Some(cv) = obj.get("circumstances") {
            if !matches!(cv, JsonValue::Null) {
                let cobj = cv.as_obj().map_err(|e| {
                    LookupError(format!("line {} field 'circumstances': {}", ln, e))
                })?;
                for (k, v) in cobj {
                    match v {
                        JsonValue::Null => {
                            circumstances.insert(k.clone(), None);
                        }
                        JsonValue::Str(s) => {
                            circumstances.insert(k.clone(), Some(s.clone()));
                        }
                        _ => {
                            return Err(LookupError(format!(
                                "line {} circumstance '{}': expected string or null",
                                ln, k
                            )));
                        }
                    }
                }
            }
        }

        let pobj = obj
            .get("params")
            .ok_or_else(|| LookupError(format!("line {}: missing 'params'", ln)))?
            .as_obj()
            .map_err(|e| LookupError(format!("line {} field 'params': {}", ln, e)))?;
        let mut params = BTreeMap::new();
        for (k, v) in pobj {
            if matches!(v, JsonValue::Null) {
                params.insert(k.clone(), None);
            } else {
                let q = v
                    .as_exact_rat()
                    .map_err(|e| LookupError(format!("line {} param '{}': {}", ln, k, e)))?;
                params.insert(k.clone(), Some(q));
            }
        }

        let mut uncertainty = BTreeMap::new();
        if let Some(uv) = obj.get("uncertainty") {
            if !matches!(uv, JsonValue::Null) {
                let uobj = uv
                    .as_obj()
                    .map_err(|e| LookupError(format!("line {} field 'uncertainty': {}", ln, e)))?;
                for (k, v) in uobj {
                    if matches!(v, JsonValue::Null) {
                        continue;
                    }
                    let q = v.as_exact_rat().map_err(|e| {
                        LookupError(format!("line {} uncertainty '{}': {}", ln, k, e))
                    })?;
                    if q < Rat::ZERO {
                        return Err(LookupError(format!(
                            "line {} uncertainty '{}': must be >= 0 (got {})",
                            ln,
                            k,
                            rat_to_string(q)
                        )));
                    }
                    uncertainty.insert(k.clone(), q);
                }
            }
        }

        out.push(FeatureRowInput {
            id,
            circumstances,
            params,
            uncertainty,
        });
    }
    Ok(out)
}

#[inline]
fn lookup_axis_param(
    params: &BTreeMap<String, Option<Rat>>,
    axis_name: &str,
    short_key: &str,
) -> Option<Rat> {
    if let Some(v) = params.get(axis_name) {
        return *v;
    }
    params.get(short_key).copied().flatten()
}

#[inline]
fn lookup_axis_uncertainty(
    uncertainty: &BTreeMap<String, Rat>,
    axis_name: &str,
    short_key: &str,
) -> Rat {
    if let Some(v) = uncertainty.get(axis_name) {
        return *v;
    }
    uncertainty.get(short_key).copied().unwrap_or(Rat::ZERO)
}

fn summarize_items(graph_id: String, items: Vec<BatchEvalItem>) -> BatchEvalReport {
    let mut determined_count = 0usize;
    let mut unresolved_count = 0usize;
    let mut outside_scope_count = 0usize;
    let mut escalated_count = 0usize;
    let mut early_exit_count = 0usize;
    for it in &items {
        match it.status.as_str() {
            "determined" => determined_count += 1,
            "unresolved" => unresolved_count += 1,
            _ => outside_scope_count += 1,
        }
        if it.escalate {
            escalated_count += 1;
        }
        if it.early_exit {
            early_exit_count += 1;
        }
    }
    let n_rows = items.len();
    BatchEvalReport {
        graph_id,
        n_rows,
        determined_count,
        unresolved_count,
        outside_scope_count,
        escalated_count,
        early_exit_count,
        items,
    }
}

fn normalize_status(raw: &str) -> &str {
    match raw {
        "determined" | "invariant" | "inDomain" => "determined",
        "outsideScope" | "outside_scope" => "outside_scope",
        _ => "unresolved",
    }
}

/// Evaluate nested feature rows over a 2D `Atlas2D`, routing each row automatically to
/// exact point classification, missing-axis `partial` early exit, or `box_query`.
pub fn eval_feature_rows_2d(
    atlas: &Atlas2D,
    rows: &[FeatureRowInput],
) -> Result<BatchEvalReport, LookupError> {
    let idx = RegimeIndex::build(atlas.clone(), &[]);
    let mut items = Vec::with_capacity(rows.len());

    for row in rows {
        let x_opt = lookup_axis_param(&row.params, &atlas.axis_x, "x");
        let y_opt = lookup_axis_param(&row.params, &atlas.axis_y, "y");
        let dx = if x_opt.is_some() {
            lookup_axis_uncertainty(&row.uncertainty, &atlas.axis_x, "x")
        } else {
            Rat::ZERO
        };
        let dy = if y_opt.is_some() {
            lookup_axis_uncertainty(&row.uncertainty, &atlas.axis_y, "y")
        } else {
            Rat::ZERO
        };

        let mut missing_axes = Vec::new();
        if x_opt.is_none() {
            missing_axes.push(atlas.axis_x.clone());
        }
        if y_opt.is_none() {
            missing_axes.push(atlas.axis_y.clone());
        }
        let mut uncertain_axes = Vec::new();
        if dx > Rat::ZERO {
            uncertain_axes.push(atlas.axis_x.clone());
        }
        if dy > Rat::ZERO {
            uncertain_axes.push(atlas.axis_y.clone());
        }

        let item = if missing_axes.is_empty() && uncertain_axes.is_empty() {
            let x = x_opt.unwrap();
            let y = y_opt.unwrap();
            let loc = idx.locate(x, y, 0, None);
            let status = normalize_status(&loc.status).to_string();
            let in_dom = status == "determined";
            let mut shares = BTreeMap::new();
            let mut reachable = Vec::new();
            if let Some(ref v) = loc.verdict {
                shares.insert(v.clone(), 1.0);
                reachable.push(v.clone());
            }
            BatchEvalItem {
                id: row.id.clone(),
                mode: "point".to_string(),
                status,
                verdict: loc.verdict,
                invariant: in_dom,
                escalate: !in_dom,
                early_exit: false,
                missing_axes,
                uncertain_axes,
                reachable_verdicts: reachable,
                verdict_shares: shares,
                box_entropy_bits: 0.0,
                nearest_cliff_dist: loc.nearest_cliff_dist,
            }
        } else if uncertain_axes.is_empty() && missing_axes.len() == 1 {
            let (axis, val) = match (x_opt, y_opt) {
                (Some(xv), None) => (PartialAxis::X, xv),
                (None, Some(yv)) => (PartialAxis::Y, yv),
                _ => unreachable!(),
            };
            let part = idx.partial(axis, val)?;
            let status = normalize_status(&part.status).to_string();
            let det = status == "determined";
            let mut shares = BTreeMap::new();
            if det {
                if let Some(ref v) = part.verdict {
                    shares.insert(v.clone(), 1.0);
                }
            }
            BatchEvalItem {
                id: row.id.clone(),
                mode: "partial".to_string(),
                status,
                verdict: if det { part.verdict } else { None },
                invariant: det,
                escalate: !det,
                early_exit: det && part.early_exit,
                missing_axes,
                uncertain_axes,
                reachable_verdicts: part.possible_verdicts,
                verdict_shares: shares,
                box_entropy_bits: part.conditional_entropy_bits,
                nearest_cliff_dist: None,
            }
        } else {
            let (x_lo, x_hi) = match x_opt {
                Some(x) => (x.checked_sub(dx)?, x.checked_add(dx)?),
                None => (atlas.x_min, atlas.x_max),
            };
            let (y_lo, y_hi) = match y_opt {
                Some(y) => (y.checked_sub(dy)?, y.checked_add(dy)?),
                None => (atlas.y_min, atlas.y_max),
            };
            let rep = idx.box_query(x_lo, x_hi, y_lo, y_hi)?;
            let mode = if missing_axes.is_empty() {
                "box"
            } else if uncertain_axes.is_empty() {
                "partial"
            } else {
                "partial_box"
            };
            let (status, verdict, invariant, escalate, early_exit) = if rep.status == "outsideScope"
            {
                ("outside_scope", None, false, true, false)
            } else if rep.invariant && !rep.partially_outside_domain {
                (
                    "determined",
                    rep.verdict,
                    true,
                    false,
                    !missing_axes.is_empty(),
                )
            } else {
                ("unresolved", None, false, true, false)
            };
            BatchEvalItem {
                id: row.id.clone(),
                mode: mode.to_string(),
                status: status.to_string(),
                verdict,
                invariant,
                escalate,
                early_exit,
                missing_axes,
                uncertain_axes,
                reachable_verdicts: rep.reachable_verdicts,
                verdict_shares: rep.verdict_shares,
                box_entropy_bits: rep.box_entropy_bits,
                nearest_cliff_dist: rep.center_cliff_dist,
            }
        };
        items.push(item);
    }

    Ok(summarize_items(atlas.graph_id.clone(), items))
}

/// Evaluate nested feature rows over a conditional 3D `Cond3DSpec`, routing each row
/// automatically to exact point classification, missing-axis `partial3d` early exit,
/// or `box_query3d`.
pub fn eval_feature_rows_3d(
    spec: &Cond3DSpec,
    rows: &[FeatureRowInput],
) -> Result<BatchEvalReport, LookupError> {
    let idx = Cond3DIndex::build(spec.clone(), &[])?;
    let mut items = Vec::with_capacity(rows.len());

    for row in rows {
        let x_opt = lookup_axis_param(&row.params, &spec.axis_x, "x");
        let y_opt = lookup_axis_param(&row.params, &spec.axis_y, "y");
        let z_opt = lookup_axis_param(&row.params, &spec.axis_z, "z");
        let dx = if x_opt.is_some() {
            lookup_axis_uncertainty(&row.uncertainty, &spec.axis_x, "x")
        } else {
            Rat::ZERO
        };
        let dy = if y_opt.is_some() {
            lookup_axis_uncertainty(&row.uncertainty, &spec.axis_y, "y")
        } else {
            Rat::ZERO
        };
        let dz = if z_opt.is_some() {
            lookup_axis_uncertainty(&row.uncertainty, &spec.axis_z, "z")
        } else {
            Rat::ZERO
        };

        let mut missing_axes = Vec::new();
        if x_opt.is_none() {
            missing_axes.push(spec.axis_x.clone());
        }
        if y_opt.is_none() {
            missing_axes.push(spec.axis_y.clone());
        }
        if z_opt.is_none() {
            missing_axes.push(spec.axis_z.clone());
        }
        let mut uncertain_axes = Vec::new();
        if dx > Rat::ZERO {
            uncertain_axes.push(spec.axis_x.clone());
        }
        if dy > Rat::ZERO {
            uncertain_axes.push(spec.axis_y.clone());
        }
        if dz > Rat::ZERO {
            uncertain_axes.push(spec.axis_z.clone());
        }

        let item = if missing_axes.is_empty() && uncertain_axes.is_empty() {
            let loc = idx.locate3d(x_opt.unwrap(), y_opt.unwrap(), z_opt.unwrap(), 0)?;
            let status = normalize_status(&loc.status).to_string();
            let in_dom = status == "determined";
            let mut shares = BTreeMap::new();
            let mut reachable = Vec::new();
            if let Some(ref v) = loc.verdict {
                shares.insert(v.clone(), 1.0);
                reachable.push(v.clone());
            }
            BatchEvalItem {
                id: row.id.clone(),
                mode: "point".to_string(),
                status,
                verdict: loc.verdict,
                invariant: in_dom,
                escalate: !in_dom,
                early_exit: false,
                missing_axes,
                uncertain_axes,
                reachable_verdicts: reachable,
                verdict_shares: shares,
                box_entropy_bits: 0.0,
                nearest_cliff_dist: None,
            }
        } else if uncertain_axes.is_empty() && missing_axes.len() < 3 {
            let part = idx.partial3d(x_opt, y_opt, z_opt)?;
            let status = normalize_status(&part.status).to_string();
            let det = status == "determined";
            let mut shares = BTreeMap::new();
            if det {
                if let Some(ref v) = part.verdict {
                    shares.insert(v.clone(), 1.0);
                }
            }
            BatchEvalItem {
                id: row.id.clone(),
                mode: "partial".to_string(),
                status,
                verdict: if det { part.verdict } else { None },
                invariant: det,
                escalate: !det,
                early_exit: det && part.early_exit,
                missing_axes,
                uncertain_axes,
                reachable_verdicts: part.reachable_verdicts,
                verdict_shares: shares,
                box_entropy_bits: 0.0,
                nearest_cliff_dist: None,
            }
        } else {
            let (x_lo, x_hi) = match x_opt {
                Some(x) => (x.checked_sub(dx)?, x.checked_add(dx)?),
                None => (spec.min_x, spec.max_x),
            };
            let (y_lo, y_hi) = match y_opt {
                Some(y) => (y.checked_sub(dy)?, y.checked_add(dy)?),
                None => (spec.min_y, spec.max_y),
            };
            let (z_lo, z_hi) = match z_opt {
                Some(z) => (z.checked_sub(dz)?, z.checked_add(dz)?),
                None => (spec.min_z, spec.max_z),
            };
            let rep = idx.box_query3d(x_lo, x_hi, y_lo, y_hi, z_lo, z_hi)?;
            let mode = if missing_axes.is_empty() {
                "box"
            } else if uncertain_axes.is_empty() {
                "partial"
            } else {
                "partial_box"
            };
            let (status, verdict, invariant, escalate, early_exit) = if rep.status == "outsideScope"
            {
                ("outside_scope", None, false, true, false)
            } else if rep.invariant && !rep.partially_outside_domain {
                (
                    "determined",
                    rep.verdict,
                    true,
                    false,
                    !missing_axes.is_empty(),
                )
            } else {
                ("unresolved", None, false, true, false)
            };
            BatchEvalItem {
                id: row.id.clone(),
                mode: mode.to_string(),
                status: status.to_string(),
                verdict,
                invariant,
                escalate,
                early_exit,
                missing_axes,
                uncertain_axes,
                reachable_verdicts: rep.reachable_verdicts,
                verdict_shares: rep.verdict_shares,
                box_entropy_bits: rep.box_entropy_bits,
                nearest_cliff_dist: None,
            }
        };
        items.push(item);
    }

    Ok(summarize_items(spec.graph_id.clone(), items))
}

/// Compare two 2D atlases over the same nested feature rows, reporting drift per row.
pub fn compare_feature_rows_2d(
    old_atlas: &Atlas2D,
    new_atlas: &Atlas2D,
    rows: &[FeatureRowInput],
    drifted_only: bool,
) -> Result<BatchCompareReport, LookupError> {
    let old_rep = eval_feature_rows_2d(old_atlas, rows)?;
    let new_rep = eval_feature_rows_2d(new_atlas, rows)?;
    Ok(build_compare_report(old_rep, new_rep, drifted_only))
}

/// Compare two conditional 3D specs over the same nested feature rows, reporting drift per row.
pub fn compare_feature_rows_3d(
    old_spec: &Cond3DSpec,
    new_spec: &Cond3DSpec,
    rows: &[FeatureRowInput],
    drifted_only: bool,
) -> Result<BatchCompareReport, LookupError> {
    let old_rep = eval_feature_rows_3d(old_spec, rows)?;
    let new_rep = eval_feature_rows_3d(new_spec, rows)?;
    Ok(build_compare_report(old_rep, new_rep, drifted_only))
}

fn build_compare_report(
    old_rep: BatchEvalReport,
    new_rep: BatchEvalReport,
    drifted_only: bool,
) -> BatchCompareReport {
    let mut drifted_count = 0usize;
    let mut items = Vec::with_capacity(old_rep.items.len());
    for (o, n) in old_rep.items.into_iter().zip(new_rep.items) {
        let drifted = o.status != n.status || o.verdict != n.verdict || o.escalate != n.escalate;
        if drifted {
            drifted_count += 1;
        }
        if !drifted_only || drifted {
            items.push(BatchCompareItem {
                id: o.id.clone(),
                drifted,
                old: o,
                new: n,
            });
        }
    }
    BatchCompareReport {
        old_graph_id: old_rep.graph_id,
        new_graph_id: new_rep.graph_id,
        n_rows: old_rep.n_rows,
        drifted_count,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_fixture(name: &str) -> String {
        let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        p.pop();
        p.pop();
        p.push("fixtures");
        p.push(name);
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn batch_eval_2d_routes_point_partial_box_and_compare() {
        let a1 = Atlas2D::from_json_str(&load_fixture("tiered-slo-atlas2d.json")).unwrap();
        let a2 = Atlas2D::from_json_str(&load_fixture("tiered-slo-v2-atlas2d.json")).unwrap();
        let raw = "\
{\"id\":\"pt_ok\",\"circumstances\":{\"tier\":\"std\"},\"params\":{\"load_pct\":\"10\",\"error_rate_bps\":\"10\"}}\n\
{\"id\":\"part_exit\",\"params\":{\"load_pct\":null,\"error_rate_bps\":\"80\"}}\n\
{\"id\":\"part_unres\",\"params\":{\"load_pct\":\"50\",\"error_rate_bps\":null}}\n\
{\"id\":\"part_all_null\",\"params\":{\"load_pct\":null,\"error_rate_bps\":null}}\n\
{\"id\":\"box_inv\",\"params\":{\"load_pct\":\"10\",\"error_rate_bps\":\"10\"},\"uncertainty\":{\"load_pct\":\"5\",\"error_rate_bps\":\"5\"}}\n\
{\"id\":\"box_cliff\",\"params\":{\"load_pct\":\"90\",\"error_rate_bps\":\"10\"},\"uncertainty\":{\"load_pct\":\"5\",\"error_rate_bps\":\"5\"}}\n\
{\"id\":\"part_box_exit\",\"params\":{\"load_pct\":null,\"error_rate_bps\":\"90\"},\"uncertainty\":{\"error_rate_bps\":\"5\"}}\n\
{\"id\":\"outside\",\"params\":{\"load_pct\":\"150\",\"error_rate_bps\":\"10\"}}\n\
{\"id\":\"null_no_mask\",\"params\":{\"load_pct\":null,\"x\":\"10\",\"error_rate_bps\":\"80\"}}\n";
        let rows = parse_feature_rows_jsonl(raw).unwrap();
        let rep = eval_feature_rows_2d(&a1, &rows).unwrap();
        assert_eq!(rep.n_rows, 9);

        let by_id = |id: &str| rep.items.iter().find(|it| it.id == id).unwrap();
        assert_eq!(by_id("pt_ok").mode, "point");
        assert_eq!(by_id("pt_ok").status, "determined");
        assert_eq!(by_id("pt_ok").verdict.as_deref(), Some("healthy"));

        assert_eq!(by_id("part_exit").mode, "partial");
        assert_eq!(by_id("part_exit").status, "determined");
        assert!(by_id("part_exit").early_exit);
        assert_eq!(by_id("part_exit").verdict.as_deref(), Some("shed"));

        assert_eq!(by_id("part_unres").mode, "partial");
        assert_eq!(by_id("part_unres").status, "unresolved");
        assert!(by_id("part_unres").escalate);
        assert!(!by_id("part_unres").early_exit);

        assert_eq!(by_id("part_all_null").mode, "partial");
        assert_eq!(by_id("part_all_null").status, "unresolved");

        assert_eq!(by_id("box_inv").mode, "box");
        assert_eq!(by_id("box_inv").status, "determined");
        assert!(by_id("box_inv").invariant);
        assert!(!by_id("box_inv").escalate);

        assert_eq!(by_id("box_cliff").mode, "box");
        assert_eq!(by_id("box_cliff").status, "unresolved");
        assert!(!by_id("box_cliff").invariant);
        assert!(by_id("box_cliff").escalate);
        assert!(by_id("box_cliff").box_entropy_bits > 0.0);

        assert_eq!(by_id("part_box_exit").mode, "partial_box");
        assert_eq!(by_id("part_box_exit").status, "determined");
        assert!(by_id("part_box_exit").early_exit);
        assert_eq!(by_id("part_box_exit").verdict.as_deref(), Some("shed"));

        assert_eq!(by_id("outside").status, "outside_scope");
        assert!(by_id("outside").escalate);

        // Explicit null on declared axis name must NOT fall back to "x"
        assert_eq!(by_id("null_no_mask").mode, "partial");
        assert!(by_id("null_no_mask").early_exit);
        assert_eq!(by_id("null_no_mask").missing_axes, vec!["load_pct"]);

        let cmp = compare_feature_rows_2d(&a1, &a2, &rows, true).unwrap();
        assert_eq!(cmp.n_rows, 9);
        assert_eq!(cmp.items.len(), cmp.drifted_count);
    }

    #[test]
    fn batch_eval_3d_routes_and_rejects_bad_rows() {
        let s1 = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let s2 = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-v2-policy.json")).unwrap();
        let raw = "\
{\"id\":\"p3\",\"params\":{\"error_rate\":\"20\",\"latency\":\"20\",\"queue_depth\":\"10\"}}\n\
{\"id\":\"q_exit\",\"params\":{\"error_rate\":null,\"latency\":null,\"queue_depth\":\"90\"}}\n\
{\"id\":\"b_inv\",\"params\":{\"error_rate\":\"15\",\"latency\":\"15\",\"queue_depth\":\"10\"},\"uncertainty\":{\"error_rate\":\"5\",\"latency\":\"5\",\"queue_depth\":\"5\"}}\n\
{\"id\":\"b_cliff\",\"params\":{\"error_rate\":\"85\",\"latency\":\"15\",\"queue_depth\":\"15\"},\"uncertainty\":{\"error_rate\":\"5\",\"latency\":\"5\",\"queue_depth\":\"5\"}}\n\
{\"id\":\"outside3\",\"params\":{\"error_rate\":\"150\",\"latency\":\"20\",\"queue_depth\":\"10\"}}\n";
        let rows = parse_feature_rows_jsonl(raw).unwrap();
        let rep = eval_feature_rows_3d(&s1, &rows).unwrap();
        assert_eq!(rep.n_rows, 5);
        assert_eq!(rep.determined_count, 3);
        assert_eq!(rep.unresolved_count, 1);
        assert_eq!(rep.outside_scope_count, 1);
        assert_eq!(rep.escalated_count, 2);
        assert_eq!(rep.items[0].mode, "point");
        assert_eq!(rep.items[0].status, "determined");
        assert!(rep.items[0].invariant);
        assert!(!rep.items[0].escalate);
        assert_eq!(rep.items[0].verdict.as_deref(), Some("healthy"));
        assert!(rep.items[1].early_exit);
        assert_eq!(rep.items[1].verdict.as_deref(), Some("shed"));
        assert!(rep.items[2].invariant);
        assert!(rep.items[3].escalate);
        assert!(rep.items[3].box_entropy_bits > 0.0);
        assert_eq!(rep.items[4].status, "outside_scope");
        assert!(!rep.items[4].invariant);
        assert!(rep.items[4].escalate);

        let cmp = compare_feature_rows_3d(&s1, &s2, &rows, false).unwrap();
        assert_eq!(cmp.items.len(), 5);

        // Fail-closed validation checks
        assert!(parse_feature_rows_jsonl("{\"id\":\"f\",\"params\":{\"x\":1.5}}\n").is_err());
        assert!(parse_feature_rows_jsonl(
            "{\"id\":\"n\",\"params\":{\"x\":\"1\"},\"uncertainty\":{\"x\":\"-1\"}}\n"
        )
        .is_err());
        assert!(parse_feature_rows_jsonl("{\"id\":\"\",\"params\":{\"x\":\"1\"}}\n").is_err());
        assert!(parse_feature_rows_jsonl("{\"params\":{\"x\":\"1\"}}\n").is_err());
    }
}
