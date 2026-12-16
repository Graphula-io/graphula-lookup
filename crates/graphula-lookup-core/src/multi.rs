use std::collections::{BTreeMap, BTreeSet};

use crate::atlas::{Atlas2D, PartialAxis};
use crate::error::LookupError;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, Rat};

pub const MULTI_SCHEMA_V1: &str = "graphula-lookup.multi/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CombineMode {
    /// Lower index in `order` wins (strict dominance lattice for cross-plane early exit).
    Priority(Vec<String>),
    /// All active slices must agree on one verdict (`conflict` otherwise).
    Unanimous,
    /// Reports each slice's verdict side by side without collapsing into one verdict.
    AllSlices,
}

#[derive(Debug, Clone)]
pub struct SliceSpec {
    pub id: String,
    pub axis_x: String,
    pub axis_y: String,
    pub circumstances: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct MultiRecordInput {
    pub id: String,
    pub axes: BTreeMap<String, Rat>,
    pub circumstances: BTreeMap<String, String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MultiSliceResult {
    pub slice_id: String,
    pub axis_x: String,
    pub axis_y: String,
    pub status: String,
    pub early_exit: bool,
    pub regime_id: Option<usize>,
    pub verdict: Option<String>,
    pub possible_verdicts: Vec<String>,
    pub missing_axes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MultiNeighborMatch {
    pub id: String,
    pub axes: BTreeMap<String, String>,
    pub verdict: Option<String>,
    pub regime_tuple: Vec<(String, usize)>,
    pub dist_l2: f64,
}

#[derive(Debug, Clone)]
pub struct MultiLocateReport {
    pub multi_id: String,
    pub combine_mode: String,
    pub status: String,
    pub early_exit: bool,
    pub verdict: Option<String>,
    pub possible_verdicts: Vec<String>,
    pub active_slices: usize,
    pub missing_axes: Vec<String>,
    pub missing_circumstances: Vec<String>,
    pub crowd_k_joint: usize,
    pub cliff_violations: usize,
    pub slices: Vec<MultiSliceResult>,
    pub neighbors: Vec<MultiNeighborMatch>,
}

struct CompiledSlice {
    spec: SliceSpec,
    atlas: Atlas2D,
    all_verdicts: Vec<String>,
}

struct StoredMultiRecord {
    id: String,
    axes_rat: BTreeMap<String, Rat>,
    axes_f64: BTreeMap<String, f64>,
    verdict: Option<String>,
    regime_tuple: Vec<(String, usize)>,
}

type JointKey = Vec<(usize, usize)>;

/// Exact multi-atlas `N`-D slice join index with cross-plane early-exit and joint-regime `k`-NN.
pub struct MultiAtlasIndex {
    pub id: String,
    pub combine: CombineMode,
    slices: Vec<CompiledSlice>,
    priority_ranks: BTreeMap<String, usize>,
    declared_circumstance_keys: Vec<String>,
    records: Vec<StoredMultiRecord>,
    joint_buckets: BTreeMap<JointKey, Vec<usize>>,
    outside_or_incomplete_records: usize,
}

pub fn parse_multi_records_jsonl(raw: &str) -> Result<Vec<MultiRecordInput>, LookupError> {
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val = parse_json(trimmed)
            .map_err(|e| LookupError(format!("multi JSONL line {}: {}", idx + 1, e)))?;
        let obj = val
            .as_obj()
            .map_err(|e| LookupError(format!("multi JSONL line {}: {}", idx + 1, e)))?;
        let id = obj
            .get("id")
            .ok_or_else(|| LookupError(format!("multi JSONL line {}: missing 'id'", idx + 1)))?
            .as_str()
            .map_err(|e| LookupError(format!("multi JSONL line {}: 'id' {}", idx + 1, e)))?
            .to_string();

        let axes_obj = obj
            .get("axes")
            .ok_or_else(|| LookupError(format!("multi JSONL line {}: missing 'axes'", idx + 1)))?
            .as_obj()
            .map_err(|e| LookupError(format!("multi JSONL line {}: 'axes' {}", idx + 1, e)))?;
        let mut axes = BTreeMap::new();
        for (ax_name, ax_val) in axes_obj {
            if matches!(ax_val, JsonValue::Null) {
                continue;
            }
            let r = ax_val.as_exact_rat().map_err(|e| {
                LookupError(format!(
                    "multi JSONL line {} axis '{}': {}",
                    idx + 1,
                    ax_name,
                    e
                ))
            })?;
            axes.insert(ax_name.clone(), r);
        }

        let mut circumstances = BTreeMap::new();
        if let Some(cv) = obj.get("circumstances") {
            if !matches!(cv, JsonValue::Null) {
                let cobj = cv.as_obj().map_err(|e| {
                    LookupError(format!(
                        "multi JSONL line {} 'circumstances': {}",
                        idx + 1,
                        e
                    ))
                })?;
                for (ck, cv_val) in cobj {
                    if matches!(cv_val, JsonValue::Null) {
                        continue;
                    }
                    let cs = cv_val.as_str().map_err(|e| {
                        LookupError(format!(
                            "multi JSONL line {} circumstance '{}': {}",
                            idx + 1,
                            ck,
                            e
                        ))
                    })?;
                    circumstances.insert(ck.clone(), cs.to_string());
                }
            }
        }

        let mut tags = Vec::new();
        if let Some(tv) = obj.get("tags") {
            if !matches!(tv, JsonValue::Null) {
                let tarr = tv.as_arr().map_err(|e| {
                    LookupError(format!("multi JSONL line {} 'tags': {}", idx + 1, e))
                })?;
                for t in tarr {
                    tags.push(
                        t.as_str()
                            .map_err(|e| {
                                LookupError(format!("multi JSONL line {} tag: {}", idx + 1, e))
                            })?
                            .to_string(),
                    );
                }
            }
        }

        out.push(MultiRecordInput {
            id,
            axes,
            circumstances,
            tags,
        });
    }
    Ok(out)
}

fn slice_matches_circumstances(spec: &SliceSpec, circumstances: &BTreeMap<String, String>) -> bool {
    spec.circumstances
        .iter()
        .all(|(k, v)| circumstances.get(k) == Some(v))
}

impl MultiAtlasIndex {
    pub fn build(
        id: String,
        combine: CombineMode,
        slice_pairs: Vec<(SliceSpec, Atlas2D)>,
        inputs: &[MultiRecordInput],
    ) -> Result<Self, LookupError> {
        if slice_pairs.is_empty() {
            return Err(LookupError(
                "multi-atlas requires at least one 2D slice".to_string(),
            ));
        }

        let mut seen_ids = BTreeSet::new();
        let mut circ_keys = BTreeSet::new();
        let mut slices = Vec::with_capacity(slice_pairs.len());
        let mut priority_ranks = BTreeMap::new();

        if let CombineMode::Priority(ref order) = combine {
            if order.is_empty() {
                return Err(LookupError(
                    "combine.mode=priority requires a non-empty 'order' list".to_string(),
                ));
            }
            for (rank, v) in order.iter().enumerate() {
                if priority_ranks.insert(v.clone(), rank).is_some() {
                    return Err(LookupError(format!(
                        "duplicate verdict '{}' in combine priority order",
                        v
                    )));
                }
            }
        }

        for (spec, atlas) in slice_pairs {
            if spec.id.trim().is_empty() {
                return Err(LookupError("slice id cannot be empty".to_string()));
            }
            if !seen_ids.insert(spec.id.clone()) {
                return Err(LookupError(format!("duplicate slice id '{}'", spec.id)));
            }
            for ck in spec.circumstances.keys() {
                circ_keys.insert(ck.clone());
            }
            let mut vset = BTreeSet::new();
            for r in &atlas.regimes {
                vset.insert(r.verdict.clone());
                if let CombineMode::Priority(_) = combine {
                    if !priority_ranks.contains_key(&r.verdict) {
                        return Err(LookupError(format!(
                            "slice '{}' verdict '{}' missing from combine.order",
                            spec.id, r.verdict
                        )));
                    }
                }
            }
            slices.push(CompiledSlice {
                spec,
                atlas,
                all_verdicts: vset.into_iter().collect(),
            });
        }

        let declared_circumstance_keys: Vec<String> = circ_keys.into_iter().collect();
        let mut stored = Vec::new();
        let mut joint_buckets: BTreeMap<JointKey, Vec<usize>> = BTreeMap::new();
        let mut outside_or_incomplete_records = 0usize;

        for rec in inputs {
            let active_indices: Vec<usize> = slices
                .iter()
                .enumerate()
                .filter_map(|(si, cs)| {
                    if slice_matches_circumstances(&cs.spec, &rec.circumstances) {
                        Some(si)
                    } else {
                        None
                    }
                })
                .collect();
            if active_indices.is_empty() {
                outside_or_incomplete_records += 1;
                continue;
            }

            let mut joint_key: JointKey = Vec::with_capacity(active_indices.len());
            let mut regime_tuple: Vec<(String, usize)> = Vec::with_capacity(active_indices.len());
            let mut slice_verdicts: Vec<String> = Vec::with_capacity(active_indices.len());
            let mut complete_in_domain = true;

            for &si in &active_indices {
                let cs = &slices[si];
                let (Some(&rx), Some(&ry)) =
                    (rec.axes.get(&cs.spec.axis_x), rec.axes.get(&cs.spec.axis_y))
                else {
                    complete_in_domain = false;
                    break;
                };
                let Some(ri) = cs.atlas.classify_exact(rx, ry) else {
                    complete_in_domain = false;
                    break;
                };
                joint_key.push((si, ri));
                regime_tuple.push((cs.spec.id.clone(), ri));
                slice_verdicts.push(cs.atlas.regimes[ri].verdict.clone());
            }

            if !complete_in_domain {
                outside_or_incomplete_records += 1;
                continue;
            }

            let combined_verdict = match &combine {
                CombineMode::Priority(order) => slice_verdicts
                    .iter()
                    .filter_map(|v| priority_ranks.get(v).copied())
                    .min()
                    .map(|r| order[r].clone()),
                CombineMode::Unanimous => {
                    let first = &slice_verdicts[0];
                    if slice_verdicts.iter().all(|v| v == first) {
                        Some(first.clone())
                    } else {
                        None
                    }
                }
                CombineMode::AllSlices => None,
            };

            let axes_f64: BTreeMap<String, f64> = rec
                .axes
                .iter()
                .map(|(k, v)| (k.clone(), v.to_f64()))
                .collect();
            let rec_pos = stored.len();
            stored.push(StoredMultiRecord {
                id: rec.id.clone(),
                axes_rat: rec.axes.clone(),
                axes_f64,
                verdict: combined_verdict,
                regime_tuple,
            });
            joint_buckets.entry(joint_key).or_default().push(rec_pos);
        }

        Ok(Self {
            id,
            combine,
            slices,
            priority_ranks,
            declared_circumstance_keys,
            records: stored,
            joint_buckets,
            outside_or_incomplete_records,
        })
    }

    pub fn indexed_record_count(&self) -> usize {
        self.records.len()
    }

    pub fn outside_or_incomplete_count(&self) -> usize {
        self.outside_or_incomplete_records
    }

    pub fn query(
        &self,
        axes: &BTreeMap<String, Rat>,
        circumstances: &BTreeMap<String, String>,
        k: usize,
    ) -> Result<MultiLocateReport, LookupError> {
        let combine_mode_name = match self.combine {
            CombineMode::Priority(_) => "priority",
            CombineMode::Unanimous => "unanimous",
            CombineMode::AllSlices => "all_slices",
        }
        .to_string();

        let missing_circumstances: Vec<String> = self
            .declared_circumstance_keys
            .iter()
            .filter(|ck| !circumstances.contains_key(*ck))
            .cloned()
            .collect();
        if !missing_circumstances.is_empty() {
            return Ok(MultiLocateReport {
                multi_id: self.id.clone(),
                combine_mode: combine_mode_name,
                status: "unresolved".to_string(),
                early_exit: false,
                verdict: None,
                possible_verdicts: Vec::new(),
                active_slices: 0,
                missing_axes: Vec::new(),
                missing_circumstances,
                crowd_k_joint: 0,
                cliff_violations: 0,
                slices: Vec::new(),
                neighbors: Vec::new(),
            });
        }

        let active_indices: Vec<usize> = self
            .slices
            .iter()
            .enumerate()
            .filter_map(|(si, cs)| {
                if slice_matches_circumstances(&cs.spec, circumstances) {
                    Some(si)
                } else {
                    None
                }
            })
            .collect();
        if active_indices.is_empty() {
            return Ok(MultiLocateReport {
                multi_id: self.id.clone(),
                combine_mode: combine_mode_name,
                status: "outsideScope".to_string(),
                early_exit: false,
                verdict: None,
                possible_verdicts: Vec::new(),
                active_slices: 0,
                missing_axes: Vec::new(),
                missing_circumstances: Vec::new(),
                crowd_k_joint: 0,
                cliff_violations: 0,
                slices: Vec::new(),
                neighbors: Vec::new(),
            });
        }

        let mut slice_results = Vec::with_capacity(active_indices.len());
        let mut possible_sets: Vec<BTreeSet<String>> = Vec::with_capacity(active_indices.len());
        let mut joint_key: JointKey = Vec::with_capacity(active_indices.len());
        let mut active_axis_union = BTreeSet::new();
        let mut missing_axes_set = BTreeSet::new();
        let mut any_oos = false;
        let mut any_missing_or_partial = false;
        let mut all_exact_regimes = true;

        for &si in &active_indices {
            let cs = &self.slices[si];
            active_axis_union.insert(cs.spec.axis_x.clone());
            active_axis_union.insert(cs.spec.axis_y.clone());
            let x_opt = axes.get(&cs.spec.axis_x).copied();
            let y_opt = axes.get(&cs.spec.axis_y).copied();

            match (x_opt, y_opt) {
                (Some(qx), Some(qy)) => match cs.atlas.classify_exact(qx, qy) {
                    Some(ri) => {
                        let v = cs.atlas.regimes[ri].verdict.clone();
                        let mut ps = BTreeSet::new();
                        ps.insert(v.clone());
                        possible_sets.push(ps);
                        joint_key.push((si, ri));
                        slice_results.push(MultiSliceResult {
                            slice_id: cs.spec.id.clone(),
                            axis_x: cs.spec.axis_x.clone(),
                            axis_y: cs.spec.axis_y.clone(),
                            status: "determined".to_string(),
                            early_exit: false,
                            regime_id: Some(ri),
                            verdict: Some(v.clone()),
                            possible_verdicts: vec![v],
                            missing_axes: Vec::new(),
                        });
                    }
                    None => {
                        any_oos = true;
                        all_exact_regimes = false;
                        possible_sets.push(BTreeSet::new());
                        slice_results.push(MultiSliceResult {
                            slice_id: cs.spec.id.clone(),
                            axis_x: cs.spec.axis_x.clone(),
                            axis_y: cs.spec.axis_y.clone(),
                            status: "outsideScope".to_string(),
                            early_exit: false,
                            regime_id: None,
                            verdict: None,
                            possible_verdicts: Vec::new(),
                            missing_axes: Vec::new(),
                        });
                    }
                },
                (Some(val), None) | (None, Some(val)) => {
                    any_missing_or_partial = true;
                    all_exact_regimes = false;
                    let (p_axis, miss_name) = if x_opt.is_some() {
                        (PartialAxis::X, cs.spec.axis_y.clone())
                    } else {
                        (PartialAxis::Y, cs.spec.axis_x.clone())
                    };
                    missing_axes_set.insert(miss_name.clone());
                    match cs.atlas.partial_slice(p_axis, val)? {
                        None => {
                            any_oos = true;
                            possible_sets.push(BTreeSet::new());
                            slice_results.push(MultiSliceResult {
                                slice_id: cs.spec.id.clone(),
                                axis_x: cs.spec.axis_x.clone(),
                                axis_y: cs.spec.axis_y.clone(),
                                status: "outsideScope".to_string(),
                                early_exit: false,
                                regime_id: None,
                                verdict: None,
                                possible_verdicts: Vec::new(),
                                missing_axes: vec![miss_name],
                            });
                        }
                        Some(intervals) if intervals.is_empty() => {
                            any_oos = true;
                            possible_sets.push(BTreeSet::new());
                            slice_results.push(MultiSliceResult {
                                slice_id: cs.spec.id.clone(),
                                axis_x: cs.spec.axis_x.clone(),
                                axis_y: cs.spec.axis_y.clone(),
                                status: "outsideScope".to_string(),
                                early_exit: false,
                                regime_id: None,
                                verdict: None,
                                possible_verdicts: Vec::new(),
                                missing_axes: vec![miss_name],
                            });
                        }
                        Some(intervals) => {
                            let ps: BTreeSet<String> =
                                intervals.iter().map(|iv| iv.verdict.clone()).collect();
                            let pv: Vec<String> = ps.iter().cloned().collect();
                            possible_sets.push(ps);
                            if pv.len() == 1 {
                                slice_results.push(MultiSliceResult {
                                    slice_id: cs.spec.id.clone(),
                                    axis_x: cs.spec.axis_x.clone(),
                                    axis_y: cs.spec.axis_y.clone(),
                                    status: "determined".to_string(),
                                    early_exit: true,
                                    regime_id: None,
                                    verdict: Some(pv[0].clone()),
                                    possible_verdicts: pv,
                                    missing_axes: vec![miss_name],
                                });
                            } else {
                                slice_results.push(MultiSliceResult {
                                    slice_id: cs.spec.id.clone(),
                                    axis_x: cs.spec.axis_x.clone(),
                                    axis_y: cs.spec.axis_y.clone(),
                                    status: "unresolved".to_string(),
                                    early_exit: false,
                                    regime_id: None,
                                    verdict: None,
                                    possible_verdicts: pv,
                                    missing_axes: vec![miss_name],
                                });
                            }
                        }
                    }
                }
                (None, None) => {
                    any_missing_or_partial = true;
                    all_exact_regimes = false;
                    missing_axes_set.insert(cs.spec.axis_x.clone());
                    missing_axes_set.insert(cs.spec.axis_y.clone());
                    let ps: BTreeSet<String> = cs.all_verdicts.iter().cloned().collect();
                    possible_sets.push(ps);
                    slice_results.push(MultiSliceResult {
                        slice_id: cs.spec.id.clone(),
                        axis_x: cs.spec.axis_x.clone(),
                        axis_y: cs.spec.axis_y.clone(),
                        status: "unresolved".to_string(),
                        early_exit: false,
                        regime_id: None,
                        verdict: None,
                        possible_verdicts: cs.all_verdicts.clone(),
                        missing_axes: vec![cs.spec.axis_x.clone(), cs.spec.axis_y.clone()],
                    });
                }
            }
        }

        let missing_axes: Vec<String> = missing_axes_set.into_iter().collect();
        let (status, early_exit, verdict, possible_verdicts) = if any_oos {
            ("outsideScope".to_string(), false, None, Vec::new())
        } else {
            match &self.combine {
                CombineMode::Priority(order) => {
                    // Exact lattice theorem: lower rank index = stronger priority.
                    let mut best_possible = usize::MAX;
                    let mut worst_guaranteed = usize::MAX;
                    let mut present_ranks = vec![false; order.len()];
                    for ps in &possible_sets {
                        let mut s_min = usize::MAX;
                        let mut s_max = 0usize;
                        for v in ps {
                            let r = self.priority_ranks[v];
                            present_ranks[r] = true;
                            s_min = s_min.min(r);
                            s_max = s_max.max(r);
                        }
                        best_possible = best_possible.min(s_min);
                        worst_guaranteed = worst_guaranteed.min(s_max);
                    }
                    if best_possible == worst_guaranteed {
                        let v = order[best_possible].clone();
                        (
                            "determined".to_string(),
                            any_missing_or_partial,
                            Some(v.clone()),
                            vec![v],
                        )
                    } else {
                        let pruned: Vec<String> = (best_possible..=worst_guaranteed)
                            .filter(|&r| present_ranks[r])
                            .map(|r| order[r].clone())
                            .collect();
                        ("unresolved".to_string(), false, None, pruned)
                    }
                }
                CombineMode::Unanimous => {
                    let mut common = possible_sets[0].clone();
                    for ps in &possible_sets[1..] {
                        common.retain(|v| ps.contains(v));
                    }
                    let all_singleton = possible_sets.iter().all(|ps| ps.len() == 1);
                    if common.is_empty() {
                        ("conflict".to_string(), false, None, Vec::new())
                    } else if all_singleton && common.len() == 1 {
                        let v = common.iter().next().unwrap().clone();
                        (
                            "determined".to_string(),
                            any_missing_or_partial,
                            Some(v.clone()),
                            vec![v],
                        )
                    } else {
                        let pv: Vec<String> = common.into_iter().collect();
                        ("unresolved".to_string(), false, None, pv)
                    }
                }
                CombineMode::AllSlices => {
                    let all_det = slice_results.iter().all(|sr| sr.status == "determined");
                    if all_det {
                        (
                            "determined".to_string(),
                            any_missing_or_partial,
                            None,
                            Vec::new(),
                        )
                    } else {
                        ("unresolved".to_string(), false, None, Vec::new())
                    }
                }
            }
        };

        let mut crowd_k_joint = 0usize;
        let mut neighbors = Vec::new();
        if all_exact_regimes && status == "determined" {
            if let Some(rec_indices) = self.joint_buckets.get(&joint_key) {
                crowd_k_joint = rec_indices.len();
                if k > 0 {
                    let active_axes: Vec<&str> =
                        active_axis_union.iter().map(String::as_str).collect();
                    let q_coords: Vec<f64> =
                        active_axes.iter().map(|ax| axes[*ax].to_f64()).collect();
                    let mut scored: Vec<(f64, usize)> = Vec::with_capacity(rec_indices.len());
                    for &ri_rec in rec_indices {
                        let rec = &self.records[ri_rec];
                        let mut dsq = 0.0f64;
                        for (ai, ax_name) in active_axes.iter().enumerate() {
                            let d = rec.axes_f64[*ax_name] - q_coords[ai];
                            dsq += d * d;
                        }
                        scored.push((dsq, ri_rec));
                    }
                    scored.sort_by(|a, b| {
                        a.0.total_cmp(&b.0)
                            .then_with(|| self.records[a.1].id.cmp(&self.records[b.1].id))
                    });
                    scored.truncate(k);
                    neighbors.reserve(scored.len());
                    for (dsq, ri_rec) in scored {
                        let rec = &self.records[ri_rec];
                        let ax_strs = active_axes
                            .iter()
                            .map(|&ax| (ax.to_string(), rat_to_string(rec.axes_rat[ax])))
                            .collect();
                        neighbors.push(MultiNeighborMatch {
                            id: rec.id.clone(),
                            axes: ax_strs,
                            verdict: rec.verdict.clone(),
                            regime_tuple: rec.regime_tuple.clone(),
                            dist_l2: dsq.sqrt(),
                        });
                    }
                }
            }
        }

        Ok(MultiLocateReport {
            multi_id: self.id.clone(),
            combine_mode: combine_mode_name,
            status,
            early_exit,
            verdict,
            possible_verdicts,
            active_slices: active_indices.len(),
            missing_axes,
            missing_circumstances: Vec::new(),
            crowd_k_joint,
            cliff_violations: 0,
            slices: slice_results,
            neighbors,
        })
    }
}

impl MultiLocateReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(MULTI_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("multi_locate".to_string()),
        );
        m.insert(
            "multi_id".to_string(),
            JsonValue::Str(self.multi_id.clone()),
        );
        m.insert(
            "combine_mode".to_string(),
            JsonValue::Str(self.combine_mode.clone()),
        );
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("early_exit".to_string(), JsonValue::Bool(self.early_exit));
        m.insert(
            "verdict".to_string(),
            match &self.verdict {
                Some(v) => JsonValue::Str(v.clone()),
                None => JsonValue::Null,
            },
        );
        m.insert(
            "possible_verdicts".to_string(),
            JsonValue::Array(
                self.possible_verdicts
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        m.insert(
            "active_slices".to_string(),
            JsonValue::Int(self.active_slices as i128),
        );
        m.insert(
            "missing_axes".to_string(),
            JsonValue::Array(
                self.missing_axes
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        m.insert(
            "missing_circumstances".to_string(),
            JsonValue::Array(
                self.missing_circumstances
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        m.insert(
            "crowd_k_joint".to_string(),
            JsonValue::Int(self.crowd_k_joint as i128),
        );
        m.insert(
            "cliff_violations".to_string(),
            JsonValue::Int(self.cliff_violations as i128),
        );
        m.insert(
            "slices".to_string(),
            JsonValue::Array(
                self.slices
                    .iter()
                    .map(|sr| {
                        let mut sm = BTreeMap::new();
                        sm.insert("slice_id".to_string(), JsonValue::Str(sr.slice_id.clone()));
                        sm.insert("axis_x".to_string(), JsonValue::Str(sr.axis_x.clone()));
                        sm.insert("axis_y".to_string(), JsonValue::Str(sr.axis_y.clone()));
                        sm.insert("status".to_string(), JsonValue::Str(sr.status.clone()));
                        sm.insert("early_exit".to_string(), JsonValue::Bool(sr.early_exit));
                        sm.insert(
                            "regime_id".to_string(),
                            match sr.regime_id {
                                Some(ri) => JsonValue::Int(ri as i128),
                                None => JsonValue::Null,
                            },
                        );
                        sm.insert(
                            "verdict".to_string(),
                            match &sr.verdict {
                                Some(v) => JsonValue::Str(v.clone()),
                                None => JsonValue::Null,
                            },
                        );
                        sm.insert(
                            "possible_verdicts".to_string(),
                            JsonValue::Array(
                                sr.possible_verdicts
                                    .iter()
                                    .cloned()
                                    .map(JsonValue::Str)
                                    .collect(),
                            ),
                        );
                        sm.insert(
                            "missing_axes".to_string(),
                            JsonValue::Array(
                                sr.missing_axes
                                    .iter()
                                    .cloned()
                                    .map(JsonValue::Str)
                                    .collect(),
                            ),
                        );
                        JsonValue::Object(sm)
                    })
                    .collect(),
            ),
        );
        m.insert(
            "neighbors".to_string(),
            JsonValue::Array(
                self.neighbors
                    .iter()
                    .map(|n| {
                        let mut nm = BTreeMap::new();
                        nm.insert("id".to_string(), JsonValue::Str(n.id.clone()));
                        let axm: BTreeMap<String, JsonValue> = n
                            .axes
                            .iter()
                            .map(|(k, v)| (k.clone(), JsonValue::Str(v.clone())))
                            .collect();
                        nm.insert("axes".to_string(), JsonValue::Object(axm));
                        nm.insert(
                            "verdict".to_string(),
                            match &n.verdict {
                                Some(v) => JsonValue::Str(v.clone()),
                                None => JsonValue::Null,
                            },
                        );
                        let rt_obj: BTreeMap<String, JsonValue> = n
                            .regime_tuple
                            .iter()
                            .map(|(sid, ri)| (sid.clone(), JsonValue::Int(*ri as i128)))
                            .collect();
                        nm.insert("regime_tuple".to_string(), JsonValue::Object(rt_obj));
                        nm.insert(
                            "dist_l2".to_string(),
                            JsonValue::RawFloat(format!("{:.6}", n.dist_l2)),
                        );
                        JsonValue::Object(nm)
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

    fn fleet_index(records: &[MultiRecordInput]) -> MultiAtlasIndex {
        let mut circ = BTreeMap::new();
        circ.insert("service_tier".to_string(), "standard".to_string());
        let slices = vec![
            (
                SliceSpec {
                    id: "capacity_slo".to_string(),
                    axis_x: "load_pct".to_string(),
                    axis_y: "error_rate_bps".to_string(),
                    circumstances: circ.clone(),
                },
                load_atlas("tiered-slo-atlas2d.json"),
            ),
            (
                SliceSpec {
                    id: "queue_risk".to_string(),
                    axis_x: "queue_depth".to_string(),
                    axis_y: "retry_rate_bps".to_string(),
                    circumstances: circ,
                },
                load_atlas("oblique-risk-atlas2d.json"),
            ),
        ];
        MultiAtlasIndex::build(
            "fleet-4d".to_string(),
            CombineMode::Priority(
                [
                    "shed", "alert", "escalate", "review", "throttle", "healthy", "clear",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            ),
            slices,
            records,
        )
        .unwrap()
    }

    #[test]
    fn multi_4d_locate_partial_early_exit_and_pruning() {
        let recs = parse_multi_records_jsonl(
            r#"{"id":"m1","axes":{"load_pct":"10","error_rate_bps":"10","queue_depth":"10","retry_rate_bps":"10"},"circumstances":{"service_tier":"standard"}}
{"id":"m2","axes":{"load_pct":"15","error_rate_bps":"12","queue_depth":"12","retry_rate_bps":"12"},"circumstances":{"service_tier":"standard"}}
{"id":"m3","axes":{"load_pct":"95","error_rate_bps":"10","queue_depth":"10","retry_rate_bps":"10"},"circumstances":{"service_tier":"standard"}}"#,
        )
        .unwrap();
        let idx = fleet_index(&recs);
        assert_eq!(idx.indexed_record_count(), 3);

        let mut std_c = BTreeMap::new();
        std_c.insert("service_tier".to_string(), "standard".to_string());

        // Full 4D locate finds only m1/m2 inside (healthy, clear) joint cell (never m3 in shed)
        let mut q4 = BTreeMap::new();
        q4.insert("load_pct".to_string(), Rat::from_int(11));
        q4.insert("error_rate_bps".to_string(), Rat::from_int(11));
        q4.insert("queue_depth".to_string(), Rat::from_int(11));
        q4.insert("retry_rate_bps".to_string(), Rat::from_int(11));
        let loc = idx.query(&q4, &std_c, 5).unwrap();
        assert_eq!(loc.status, "determined");
        assert!(!loc.early_exit);
        assert_eq!(loc.verdict.as_deref(), Some("healthy"));
        assert_eq!(loc.crowd_k_joint, 2);
        assert_eq!(loc.cliff_violations, 0);
        assert_eq!(loc.neighbors.len(), 2);

        // Cross-plane early exit: ONLY error_rate_bps=80 locks top priority "shed" across all 4D!
        let mut q_early = BTreeMap::new();
        q_early.insert("error_rate_bps".to_string(), Rat::from_int(80));
        let early = idx.query(&q_early, &std_c, 0).unwrap();
        assert_eq!(early.status, "determined");
        assert!(early.early_exit);
        assert_eq!(early.verdict.as_deref(), Some("shed"));

        // Exact lower-priority pruning: load=60, error=15 -> slice 0 = throttle (rank 4),
        // slice 1 unresolved -> "healthy" (rank 5) and "clear" (rank 6) pruned!
        let mut q_prune = BTreeMap::new();
        q_prune.insert("load_pct".to_string(), Rat::from_int(60));
        q_prune.insert("error_rate_bps".to_string(), Rat::from_int(15));
        let unres = idx.query(&q_prune, &std_c, 0).unwrap();
        assert_eq!(unres.status, "unresolved");
        assert!(!unres.early_exit);
        assert!(!unres.possible_verdicts.contains(&"clear".to_string()));
        assert!(!unres.possible_verdicts.contains(&"healthy".to_string()));
        assert!(unres.possible_verdicts.contains(&"throttle".to_string()));

        // Missing distinguishing circumstance -> unresolved; unknown -> outsideScope
        let empty_c = BTreeMap::new();
        let miss_c = idx.query(&q4, &empty_c, 0).unwrap();
        assert_eq!(miss_c.status, "unresolved");
        assert_eq!(miss_c.missing_circumstances, vec!["service_tier"]);

        let mut unk_c = BTreeMap::new();
        unk_c.insert("service_tier".to_string(), "maintenance".to_string());
        let oos = idx.query(&q4, &unk_c, 0).unwrap();
        assert_eq!(oos.status, "outsideScope");
    }

    #[test]
    fn unanimous_conflict_and_raw_float_fail_closed() {
        let atlas = load_atlas("oblique-risk-atlas2d.json");
        let idx = MultiAtlasIndex::build(
            "unan".to_string(),
            CombineMode::Unanimous,
            vec![
                (
                    SliceSpec {
                        id: "s0".to_string(),
                        axis_x: "x0".to_string(),
                        axis_y: "y0".to_string(),
                        circumstances: BTreeMap::new(),
                    },
                    atlas.clone(),
                ),
                (
                    SliceSpec {
                        id: "s1".to_string(),
                        axis_x: "x1".to_string(),
                        axis_y: "y1".to_string(),
                        circumstances: BTreeMap::new(),
                    },
                    atlas,
                ),
            ],
            &[],
        )
        .unwrap();

        let mut axes = BTreeMap::new();
        axes.insert("x0".to_string(), Rat::from_int(10));
        axes.insert("y0".to_string(), Rat::from_int(10)); // clear
        axes.insert("x1".to_string(), Rat::from_int(90));
        axes.insert("y1".to_string(), Rat::from_int(90)); // alert
        let rep = idx.query(&axes, &BTreeMap::new(), 0).unwrap();
        assert_eq!(rep.status, "conflict");

        let bad = parse_multi_records_jsonl(r#"{"id":"bad","axes":{"x0":12.5,"y0":"10"}}"#);
        assert!(bad.is_err());
    }
}
