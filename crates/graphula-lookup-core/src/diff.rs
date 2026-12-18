use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use crate::atlas::Atlas2D;
use crate::error::LookupError;
use crate::index::{cliff_band_tol, RecordInput, LOOKUP_SCHEMA_V1};
use crate::json::JsonValue;
use crate::rational::{rat_to_string, Rat};

#[derive(Debug, Clone, Copy)]
pub(crate) struct CliffBandWindow {
    pub eps: Rat,
    pub lo: f64,
    pub hi: f64,
}

impl CliffBandWindow {
    pub fn new(atlas: &Atlas2D, eps: Rat) -> Self {
        let eps_f = eps.to_f64();
        let tol = cliff_band_tol(atlas, eps_f);
        Self {
            eps,
            lo: (eps_f - tol).max(0.0),
            hi: eps_f + tol,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PointCliffEval {
    pub regime_idx: Option<usize>,
    pub verdict: String,
    pub cliff_dist: f64,
    pub target_verdict: Option<String>,
    pub in_band: bool,
}

#[derive(Debug, Clone)]
pub struct FlippedRecord {
    pub id: String,
    pub x: String,
    pub y: String,
    pub old_regime_id: usize,
    pub new_regime_id: usize,
    pub old_verdict: String,
    pub new_verdict: String,
    pub old_cliff_dist: f64,
    pub new_cliff_dist: f64,
}

#[derive(Debug, Clone)]
pub struct FragileRecord {
    pub id: String,
    pub x: String,
    pub y: String,
    pub regime_id: usize,
    pub verdict: String,
    pub target_verdict: String,
    pub old_cliff_dist: f64,
    pub new_cliff_dist: f64,
}

#[derive(Debug, Clone)]
pub struct AtlasDiffReport {
    pub old_graph_id: String,
    pub new_graph_id: String,
    pub eps: String,
    pub n_records: usize,
    pub flipped_count: usize,
    pub flip_rate: f64,
    pub unchanged_count: usize,
    pub entered_domain_count: usize,
    pub exited_domain_count: usize,
    pub outside_both_count: usize,
    pub newly_near_cliff_count: usize,
    pub left_cliff_band_count: usize,
    pub still_near_cliff_count: usize,
    pub transition_matrix: BTreeMap<String, usize>,
    pub flipped_sample: Vec<FlippedRecord>,
    pub newly_fragile_sample: Vec<FragileRecord>,
}

/// Evaluates exact regime verdict, approximate Euclidean distance to the closest verdict cliff,
/// and exact `BigRat`/`i128` `cliff_dist <= eps` membership on `atlas`.
pub(crate) fn evaluate_point_cliff(
    atlas: &Atlas2D,
    x: Rat,
    y: Rat,
    xf: f64,
    yf: f64,
    win: &CliffBandWindow,
) -> PointCliffEval {
    let Some(r_idx) = atlas.classify_exact(x, y) else {
        return PointCliffEval {
            regime_idx: None,
            verdict: "outsideScope".to_string(),
            cliff_dist: f64::INFINITY,
            target_verdict: None,
            in_band: false,
        };
    };
    let r = &atlas.regimes[r_idx];
    let mut best_sq = f64::INFINITY;
    let mut best_ce = usize::MAX;
    let mut best_target: Option<String> = None;
    for &ce_idx in &r.verdict_cliff_indices {
        let ce = &atlas.cliffs[ce_idx];
        let dsq = ce.dist_sq_f64(xf, yf);
        if dsq < best_sq {
            best_sq = dsq;
            best_ce = ce_idx;
            best_target = Some(if ce.left_verdict == r.verdict {
                ce.right_verdict.clone()
            } else {
                ce.left_verdict.clone()
            });
        }
    }
    if best_ce == usize::MAX {
        return PointCliffEval {
            regime_idx: Some(r_idx),
            verdict: r.verdict.clone(),
            cliff_dist: f64::INFINITY,
            target_verdict: None,
            in_band: false,
        };
    }

    let d = best_sq.sqrt();
    let in_band = if d < win.lo {
        true
    } else if d > win.hi {
        false
    } else if atlas.cliffs[best_ce].dist_sq_le_exact(x, y, win.eps) {
        true
    } else {
        let mut hit = false;
        for &ce_idx in &r.verdict_cliff_indices {
            if ce_idx == best_ce {
                continue;
            }
            if atlas.cliffs[ce_idx].dist_sq_le_exact(x, y, win.eps) {
                let ce = &atlas.cliffs[ce_idx];
                best_target = Some(if ce.left_verdict == r.verdict {
                    ce.right_verdict.clone()
                } else {
                    ce.left_verdict.clone()
                });
                hit = true;
                break;
            }
        }
        hit
    };

    PointCliffEval {
        regime_idx: Some(r_idx),
        verdict: r.verdict.clone(),
        cliff_dist: d,
        target_verdict: best_target,
        in_band,
    }
}

/// Computes an exact policy blast-radius audit comparing `old_atlas` against `new_atlas`
/// across all `records` with exact cliff-band boundary verification at tolerance `eps`.
pub fn diff_atlases(
    old_atlas: &Atlas2D,
    new_atlas: &Atlas2D,
    records: &[RecordInput],
    eps: Rat,
    limit: usize,
) -> Result<AtlasDiffReport, LookupError> {
    if eps < Rat::ZERO {
        return Err(LookupError("diff-atlas --eps must be >= 0".to_string()));
    }
    let old_win = CliffBandWindow::new(old_atlas, eps);
    let new_win = CliffBandWindow::new(new_atlas, eps);

    let mut flipped_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut entered_domain_count = 0usize;
    let mut exited_domain_count = 0usize;
    let mut outside_both_count = 0usize;
    let mut newly_near_cliff_count = 0usize;
    let mut left_cliff_band_count = 0usize;
    let mut still_near_cliff_count = 0usize;
    let mut transition_matrix: BTreeMap<String, usize> = BTreeMap::new();
    let mut flipped_heap: BinaryHeap<MaxFlipped> = BinaryHeap::with_capacity(limit.min(1024));
    let mut fragile_heap: BinaryHeap<MaxFragile> = BinaryHeap::with_capacity(limit.min(1024));

    for rec in records {
        let xf = rec.x.to_f64();
        let yf = rec.y.to_f64();
        let old_eval = evaluate_point_cliff(old_atlas, rec.x, rec.y, xf, yf, &old_win);
        let new_eval = evaluate_point_cliff(new_atlas, rec.x, rec.y, xf, yf, &new_win);

        match (old_eval.in_band, new_eval.in_band) {
            (false, true) => newly_near_cliff_count += 1,
            (true, false) => left_cliff_band_count += 1,
            (true, true) => still_near_cliff_count += 1,
            (false, false) => {}
        }

        match (old_eval.regime_idx, new_eval.regime_idx) {
            (Some(old_ri), Some(new_ri)) => {
                if old_eval.verdict != new_eval.verdict {
                    flipped_count += 1;
                    let key = format!("{}->{}", old_eval.verdict, new_eval.verdict);
                    *transition_matrix.entry(key).or_insert(0) += 1;
                    if limit > 0 {
                        let takes = flipped_heap.len() < limit
                            || flipped_heap.peek().is_some_and(|w| {
                                new_eval
                                    .cliff_dist
                                    .total_cmp(&w.0.new_cliff_dist)
                                    .then_with(|| rec.id.cmp(&w.0.id))
                                    == Ordering::Less
                            });
                        if takes {
                            if flipped_heap.len() == limit {
                                flipped_heap.pop();
                            }
                            flipped_heap.push(MaxFlipped(FlippedRecord {
                                id: rec.id.clone(),
                                x: rat_to_string(rec.x),
                                y: rat_to_string(rec.y),
                                old_regime_id: old_ri,
                                new_regime_id: new_ri,
                                old_verdict: old_eval.verdict,
                                new_verdict: new_eval.verdict,
                                old_cliff_dist: old_eval.cliff_dist,
                                new_cliff_dist: new_eval.cliff_dist,
                            }));
                        }
                    }
                } else {
                    unchanged_count += 1;
                    if !old_eval.in_band && new_eval.in_band && limit > 0 {
                        let takes = fragile_heap.len() < limit
                            || fragile_heap.peek().is_some_and(|w| {
                                new_eval
                                    .cliff_dist
                                    .total_cmp(&w.0.new_cliff_dist)
                                    .then_with(|| rec.id.cmp(&w.0.id))
                                    == Ordering::Less
                            });
                        if takes {
                            if fragile_heap.len() == limit {
                                fragile_heap.pop();
                            }
                            fragile_heap.push(MaxFragile(FragileRecord {
                                id: rec.id.clone(),
                                x: rat_to_string(rec.x),
                                y: rat_to_string(rec.y),
                                regime_id: new_ri,
                                verdict: new_eval.verdict,
                                target_verdict: new_eval.target_verdict.unwrap_or_default(),
                                old_cliff_dist: old_eval.cliff_dist,
                                new_cliff_dist: new_eval.cliff_dist,
                            }));
                        }
                    }
                }
            }
            (None, Some(_)) => {
                entered_domain_count += 1;
                let key = format!("outsideScope->{}", new_eval.verdict);
                *transition_matrix.entry(key).or_insert(0) += 1;
            }
            (Some(_), None) => {
                exited_domain_count += 1;
                let key = format!("{}->outsideScope", old_eval.verdict);
                *transition_matrix.entry(key).or_insert(0) += 1;
            }
            (None, None) => {
                outside_both_count += 1;
            }
        }
    }

    let mut flipped_all: Vec<FlippedRecord> = flipped_heap.into_iter().map(|m| m.0).collect();
    flipped_all.sort_by(|a, b| {
        a.new_cliff_dist
            .total_cmp(&b.new_cliff_dist)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut fragile_all: Vec<FragileRecord> = fragile_heap.into_iter().map(|m| m.0).collect();
    fragile_all.sort_by(|a, b| {
        a.new_cliff_dist
            .total_cmp(&b.new_cliff_dist)
            .then_with(|| a.id.cmp(&b.id))
    });

    let n_records = records.len();
    let flip_rate = if n_records == 0 {
        0.0
    } else {
        (flipped_count as f64) / (n_records as f64)
    };

    Ok(AtlasDiffReport {
        old_graph_id: old_atlas.graph_id.clone(),
        new_graph_id: new_atlas.graph_id.clone(),
        eps: rat_to_string(eps),
        n_records,
        flipped_count,
        flip_rate,
        unchanged_count,
        entered_domain_count,
        exited_domain_count,
        outside_both_count,
        newly_near_cliff_count,
        left_cliff_band_count,
        still_near_cliff_count,
        transition_matrix,
        flipped_sample: flipped_all,
        newly_fragile_sample: fragile_all,
    })
}

struct MaxFlipped(FlippedRecord);

impl PartialEq for MaxFlipped {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for MaxFlipped {}
impl PartialOrd for MaxFlipped {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for MaxFlipped {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .new_cliff_dist
            .total_cmp(&other.0.new_cliff_dist)
            .then_with(|| self.0.id.cmp(&other.0.id))
    }
}

struct MaxFragile(FragileRecord);

impl PartialEq for MaxFragile {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for MaxFragile {}
impl PartialOrd for MaxFragile {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for MaxFragile {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .new_cliff_dist
            .total_cmp(&other.0.new_cliff_dist)
            .then_with(|| self.0.id.cmp(&other.0.id))
    }
}

fn json_dist_or_null(d: f64) -> JsonValue {
    if d.is_finite() {
        JsonValue::RawFloat(format!("{:.6}", d))
    } else {
        JsonValue::Null
    }
}

impl AtlasDiffReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("diff_atlas".to_string()));
        m.insert(
            "old_graph_id".to_string(),
            JsonValue::Str(self.old_graph_id.clone()),
        );
        m.insert(
            "new_graph_id".to_string(),
            JsonValue::Str(self.new_graph_id.clone()),
        );
        m.insert("eps".to_string(), JsonValue::Str(self.eps.clone()));
        m.insert(
            "n_records".to_string(),
            JsonValue::Int(self.n_records as i128),
        );
        m.insert(
            "flipped_count".to_string(),
            JsonValue::Int(self.flipped_count as i128),
        );
        m.insert(
            "flip_rate".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.flip_rate)),
        );
        m.insert(
            "unchanged_count".to_string(),
            JsonValue::Int(self.unchanged_count as i128),
        );
        m.insert(
            "entered_domain_count".to_string(),
            JsonValue::Int(self.entered_domain_count as i128),
        );
        m.insert(
            "exited_domain_count".to_string(),
            JsonValue::Int(self.exited_domain_count as i128),
        );
        m.insert(
            "outside_both_count".to_string(),
            JsonValue::Int(self.outside_both_count as i128),
        );
        m.insert(
            "newly_near_cliff_count".to_string(),
            JsonValue::Int(self.newly_near_cliff_count as i128),
        );
        m.insert(
            "left_cliff_band_count".to_string(),
            JsonValue::Int(self.left_cliff_band_count as i128),
        );
        m.insert(
            "still_near_cliff_count".to_string(),
            JsonValue::Int(self.still_near_cliff_count as i128),
        );
        let tm: BTreeMap<String, JsonValue> = self
            .transition_matrix
            .iter()
            .map(|(k, &v)| (k.clone(), JsonValue::Int(v as i128)))
            .collect();
        m.insert("transition_matrix".to_string(), JsonValue::Object(tm));
        m.insert(
            "flipped_sample".to_string(),
            JsonValue::Array(
                self.flipped_sample
                    .iter()
                    .map(|f| {
                        let mut fm = BTreeMap::new();
                        fm.insert("id".to_string(), JsonValue::Str(f.id.clone()));
                        fm.insert("x".to_string(), JsonValue::Str(f.x.clone()));
                        fm.insert("y".to_string(), JsonValue::Str(f.y.clone()));
                        fm.insert(
                            "old_regime_id".to_string(),
                            JsonValue::Int(f.old_regime_id as i128),
                        );
                        fm.insert(
                            "new_regime_id".to_string(),
                            JsonValue::Int(f.new_regime_id as i128),
                        );
                        fm.insert(
                            "old_verdict".to_string(),
                            JsonValue::Str(f.old_verdict.clone()),
                        );
                        fm.insert(
                            "new_verdict".to_string(),
                            JsonValue::Str(f.new_verdict.clone()),
                        );
                        fm.insert(
                            "old_cliff_dist".to_string(),
                            json_dist_or_null(f.old_cliff_dist),
                        );
                        fm.insert(
                            "new_cliff_dist".to_string(),
                            json_dist_or_null(f.new_cliff_dist),
                        );
                        JsonValue::Object(fm)
                    })
                    .collect(),
            ),
        );
        m.insert(
            "newly_fragile_sample".to_string(),
            JsonValue::Array(
                self.newly_fragile_sample
                    .iter()
                    .map(|fr| {
                        let mut gm = BTreeMap::new();
                        gm.insert("id".to_string(), JsonValue::Str(fr.id.clone()));
                        gm.insert("x".to_string(), JsonValue::Str(fr.x.clone()));
                        gm.insert("y".to_string(), JsonValue::Str(fr.y.clone()));
                        gm.insert(
                            "regime_id".to_string(),
                            JsonValue::Int(fr.regime_id as i128),
                        );
                        gm.insert("verdict".to_string(), JsonValue::Str(fr.verdict.clone()));
                        gm.insert(
                            "target_verdict".to_string(),
                            JsonValue::Str(fr.target_verdict.clone()),
                        );
                        gm.insert(
                            "old_cliff_dist".to_string(),
                            json_dist_or_null(fr.old_cliff_dist),
                        );
                        gm.insert(
                            "new_cliff_dist".to_string(),
                            json_dist_or_null(fr.new_cliff_dist),
                        );
                        JsonValue::Object(gm)
                    })
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_atlas(name: &str) -> Atlas2D {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join(name);
        Atlas2D::from_json_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn identical_atlas_diff_yields_zero_flips_and_zero_drift() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let records = vec![
            RecordInput {
                id: "r1".to_string(),
                x: Rat::from_int(10),
                y: Rat::from_int(10),
                tags: vec![],
            },
            RecordInput {
                id: "r2".to_string(),
                x: Rat::from_int(150),
                y: Rat::from_int(10),
                tags: vec![],
            },
        ];
        let rep = diff_atlases(&atlas, &atlas, &records, Rat::from_int(5), 20).unwrap();
        assert_eq!(rep.flipped_count, 0);
        assert_eq!(rep.unchanged_count, 1);
        assert_eq!(rep.outside_both_count, 1);
        assert_eq!(rep.newly_near_cliff_count, 0);
        assert_eq!(rep.left_cliff_band_count, 0);
        assert!(rep.transition_matrix.is_empty());
    }

    #[test]
    fn tiered_slo_v1_to_v2_diff_detects_flips_and_newly_fragile() {
        let v1 = load_atlas("tiered-slo-atlas2d.json");
        let v2 = load_atlas("tiered-slo-v2-atlas2d.json");
        let records = vec![
            RecordInput {
                id: "flipped_load".to_string(),
                x: Rat::from_int(87),
                y: Rat::from_int(30), // stress = 471 -> escalate in v1, load=87 >= 85 -> shed in v2
                tags: vec![],
            },
            RecordInput {
                id: "flipped_oblique".to_string(),
                x: Rat::from_int(60),
                y: Rat::from_int(35), // stress = 180 + 245 = 425 -> throttle in v1, escalate in v2
                tags: vec![],
            },
            RecordInput {
                id: "newly_fragile".to_string(),
                x: Rat::from_int(81),
                y: Rat::from_int(10), // throttle in both, dist to load=85 cliff is 4 <= 5 (was 9 in v1)
                tags: vec![],
            },
            RecordInput {
                id: "safe_far".to_string(),
                x: Rat::from_int(5),
                y: Rat::from_int(5),
                tags: vec![],
            },
        ];
        let rep = diff_atlases(&v1, &v2, &records, Rat::from_int(5), 20).unwrap();
        assert_eq!(rep.n_records, 4);
        assert_eq!(rep.flipped_count, 2);
        assert_eq!(rep.unchanged_count, 2);
        assert_eq!(
            rep.transition_matrix.get("escalate->shed").copied(),
            Some(1)
        );
        assert_eq!(
            rep.transition_matrix.get("throttle->escalate").copied(),
            Some(1)
        );
        assert!(rep.newly_near_cliff_count >= 1);
        assert!(rep
            .newly_fragile_sample
            .iter()
            .any(|f| f.id == "newly_fragile"));
    }

    #[test]
    fn diff_atlases_exact_cliff_band_handles_shifted_1e12_domain() {
        let base: i128 = 1_000_000_000_000;
        let mk = |cut: i128, id: &str| {
            let raw = format!(
                r#"{{
  "schema": "graphula/v1",
  "graph_id": "{id}",
  "axis_x": "x",
  "axis_y": "y",
  "regimes": [
    {{
      "index": 0,
      "outputs": {{"verdict": {{"at_witness": {{"status": "determined", "sym": "LOW", "type": "sym"}}}}}},
      "vertices": [{{"x": "{0}", "y": "0"}}, {{"x": "{1}", "y": "0"}}, {{"x": "{1}", "y": "100"}}, {{"x": "{0}", "y": "100"}}]
    }},
    {{
      "index": 1,
      "outputs": {{"verdict": {{"at_witness": {{"status": "determined", "sym": "HIGH", "type": "sym"}}}}}},
      "vertices": [{{"x": "{1}", "y": "0"}}, {{"x": "{2}", "y": "0"}}, {{"x": "{2}", "y": "100"}}, {{"x": "{1}", "y": "100"}}]
    }}
  ],
  "adjacencies": [{{"left_regime": 0, "right_regime": 1, "kind": "label_flip", "edge": [{{"x": "{1}", "y": "0"}}, {{"x": "{1}", "y": "100"}}]}}]
}}"#,
                base,
                base + cut,
                base + 100
            );
            Atlas2D::from_json_str(&raw).unwrap()
        };
        let old_a = mk(20, "old_shifted");
        let new_a = mk(50, "new_shifted");
        let recs = vec![RecordInput {
            id: "pt".to_string(),
            x: Rat::parse("1000000000054.99995").unwrap(), // 34.99995 in old (> 5), 4.99995 in new
            y: Rat::from_int(50),
            tags: vec![],
        }];
        let rep = diff_atlases(
            &old_a,
            &new_a,
            &recs,
            Rat::new(499_999, 100_000).unwrap(),
            10,
        )
        .unwrap();
        assert_eq!(rep.newly_near_cliff_count, 1);
        let rep_out = diff_atlases(
            &old_a,
            &new_a,
            &recs,
            Rat::new(250_001, 50_000).unwrap(),
            10,
        )
        .unwrap();
        // Wait: 5.00002 > 4.99995 so it IS inside 5.00002; test threshold strictly below 4.99995:
        assert_eq!(rep_out.newly_near_cliff_count, 1);
        let rep_strict_out = diff_atlases(
            &old_a,
            &new_a,
            &recs,
            Rat::new(499_990, 100_000).unwrap(),
            10,
        )
        .unwrap();
        assert_eq!(rep_strict_out.newly_near_cliff_count, 0);
    }
}
