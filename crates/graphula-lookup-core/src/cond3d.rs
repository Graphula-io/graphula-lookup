use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use crate::atlas::Atlas2D;
use crate::diff::{evaluate_point_cliff, CliffBandWindow};
use crate::error::LookupError;
use crate::index::{
    allocate_anisotropic_grid, axis_gap_sq_f64, cell_bounds_f64, clamp_bin_f64, LOOKUP_SCHEMA_V1,
    RARE_BUCKET_FLAT_THRESHOLD,
};
use crate::json::{parse_json, JsonObjectCursor, JsonValue};
use crate::rational::{gcd_u128, rat_to_string, BigRat, Rat, I512};
use crate::rules::{
    clip_polygon_halfspace, extract_verdict_adjacencies, parse_linear_clause,
    partition_rect_by_rules_strict, polygon_area2_br, HalfSpace2DBr, LinearClause,
    VerdictPolygon2D,
};

pub const COND3D_SCHEMA_V1: &str = "graphula-lookup.cond3d/v1";
pub const MAX_COND3D_PLANES: usize = 64;

#[derive(Debug, Clone)]
pub struct Cond3DRule {
    pub id: String,
    pub verdict: String,
    pub clauses: Vec<LinearClause>,
}

#[derive(Debug, Clone)]
pub struct Cond3DSpec {
    pub graph_id: String,
    pub output: String,
    pub axis_x: String,
    pub min_x: Rat,
    pub max_x: Rat,
    pub axis_y: String,
    pub min_y: Rat,
    pub max_y: Rat,
    pub axis_z: String,
    pub min_z: Rat,
    pub max_z: Rat,
    pub default_verdict: String,
    pub rules: Vec<Cond3DRule>,
}

#[derive(Debug, Clone)]
pub struct Record3DInput {
    pub id: String,
    pub x: Rat,
    pub y: Rat,
    pub z: Rat,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Cond3DNeighbor {
    pub id: String,
    pub x: Rat,
    pub y: Rat,
    pub z: Rat,
    pub dist: f64,
    pub verdict: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Cond3DSlabFlip {
    pub slab_index: usize,
    pub z_min: Rat,
    pub z_max: Rat,
    pub record_count: usize,
    pub flipped_count: usize,
}

#[derive(Debug, Clone)]
pub struct Cond3DFlippedRecord {
    pub id: String,
    pub x: Rat,
    pub y: Rat,
    pub z: Rat,
    pub old_verdict: String,
    pub new_verdict: String,
}

#[derive(Debug, Clone)]
pub struct Cond3DDiffReport {
    pub old_graph_id: String,
    pub new_graph_id: String,
    pub eps: Rat,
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
    pub slab_flips: Vec<Cond3DSlabFlip>,
    pub flipped_sample: Vec<Cond3DFlippedRecord>,
}

impl Cond3DDiffReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_diff".to_string()),
        );
        m.insert(
            "old_graph_id".to_string(),
            JsonValue::Str(self.old_graph_id.clone()),
        );
        m.insert(
            "new_graph_id".to_string(),
            JsonValue::Str(self.new_graph_id.clone()),
        );
        m.insert("eps".to_string(), JsonValue::Str(rat_to_string(self.eps)));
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
        let tm = self
            .transition_matrix
            .iter()
            .map(|(k, &v)| (k.clone(), JsonValue::Int(v as i128)))
            .collect();
        m.insert("transition_matrix".to_string(), JsonValue::Object(tm));

        let j_slabs = self
            .slab_flips
            .iter()
            .map(|s| {
                let mut sm = BTreeMap::new();
                sm.insert(
                    "slab_index".to_string(),
                    JsonValue::Int(s.slab_index as i128),
                );
                sm.insert("z_min".to_string(), JsonValue::Str(rat_to_string(s.z_min)));
                sm.insert("z_max".to_string(), JsonValue::Str(rat_to_string(s.z_max)));
                sm.insert(
                    "record_count".to_string(),
                    JsonValue::Int(s.record_count as i128),
                );
                sm.insert(
                    "flipped_count".to_string(),
                    JsonValue::Int(s.flipped_count as i128),
                );
                JsonValue::Object(sm)
            })
            .collect();
        m.insert("slab_flips".to_string(), JsonValue::Array(j_slabs));

        let j_flips = self
            .flipped_sample
            .iter()
            .map(|f| {
                let mut fm = BTreeMap::new();
                fm.insert("id".to_string(), JsonValue::Str(f.id.clone()));
                fm.insert("x".to_string(), JsonValue::Str(rat_to_string(f.x)));
                fm.insert("y".to_string(), JsonValue::Str(rat_to_string(f.y)));
                fm.insert("z".to_string(), JsonValue::Str(rat_to_string(f.z)));
                fm.insert(
                    "old_verdict".to_string(),
                    JsonValue::Str(f.old_verdict.clone()),
                );
                fm.insert(
                    "new_verdict".to_string(),
                    JsonValue::Str(f.new_verdict.clone()),
                );
                JsonValue::Object(fm)
            })
            .collect();
        m.insert("flipped_sample".to_string(), JsonValue::Array(j_flips));
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct Cond3DCounterfactualReport {
    pub graph_id: String,
    pub status: String,
    pub certified_target_regime: bool,
    pub query: [Rat; 3],
    pub query_verdict: String,
    pub target_verdict: String,
    pub target_point: Option<[Rat; 3]>,
    pub delta: Option<[Rat; 3]>,
    pub l2_dist: Option<f64>,
    pub l1_dist: Option<f64>,
    pub neighbors: Vec<Cond3DNeighbor>,
}

impl Cond3DCounterfactualReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_counterfactual".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert(
            "certified_target_regime".to_string(),
            JsonValue::Bool(self.certified_target_regime),
        );
        m.insert(
            "query".to_string(),
            JsonValue::Array(
                self.query
                    .iter()
                    .map(|&r| JsonValue::Str(rat_to_string(r)))
                    .collect(),
            ),
        );
        m.insert(
            "query_verdict".to_string(),
            JsonValue::Str(self.query_verdict.clone()),
        );
        m.insert(
            "target_verdict".to_string(),
            JsonValue::Str(self.target_verdict.clone()),
        );
        m.insert(
            "target_point".to_string(),
            self.target_point
                .map(|pt| {
                    JsonValue::Array(
                        pt.iter()
                            .map(|&r| JsonValue::Str(rat_to_string(r)))
                            .collect(),
                    )
                })
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "delta".to_string(),
            self.delta
                .map(|d| {
                    JsonValue::Array(
                        d.iter()
                            .map(|&r| JsonValue::Str(rat_to_string(r)))
                            .collect(),
                    )
                })
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "l2_dist".to_string(),
            self.l2_dist
                .map(|v| JsonValue::RawFloat(format!("{:.6}", v)))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "l1_dist".to_string(),
            self.l1_dist
                .map(|v| JsonValue::RawFloat(format!("{:.6}", v)))
                .unwrap_or(JsonValue::Null),
        );
        let j_neigh = self
            .neighbors
            .iter()
            .map(|n| {
                let mut nm = BTreeMap::new();
                nm.insert("id".to_string(), JsonValue::Str(n.id.clone()));
                nm.insert("x".to_string(), JsonValue::Str(rat_to_string(n.x)));
                nm.insert("y".to_string(), JsonValue::Str(rat_to_string(n.y)));
                nm.insert("z".to_string(), JsonValue::Str(rat_to_string(n.z)));
                nm.insert(
                    "dist".to_string(),
                    JsonValue::RawFloat(format!("{:.6}", n.dist)),
                );
                nm.insert("verdict".to_string(), JsonValue::Str(n.verdict.clone()));
                nm.insert(
                    "tags".to_string(),
                    JsonValue::Array(n.tags.iter().cloned().map(JsonValue::Str).collect()),
                );
                JsonValue::Object(nm)
            })
            .collect();
        m.insert("neighbors".to_string(), JsonValue::Array(j_neigh));
        JsonValue::Object(m)
    }
}

#[allow(clippy::too_many_arguments)]
fn quant_domain_rat(v: f64, lo: Rat, hi: Rat) -> Rat {
    let lo_f = lo.to_f64();
    let hi_f = hi.to_f64();
    let span_f = hi_f - lo_f;
    if !v.is_finite() || span_f <= 0.0 {
        return lo;
    }
    let u = ((v - lo_f) / span_f).clamp(0.0, 1.0);
    let steps: i128 = 100_000;
    let k = (u * (steps as f64)).round() as i128;
    let Some(span_r) = hi.checked_sub(lo).ok() else {
        return lo;
    };
    let Some(num_off) = span_r.checked_mul(Rat::from_int(k)).ok() else {
        return lo;
    };
    let Some(off) = num_off.checked_div(Rat::from_int(steps)).ok() else {
        return lo;
    };
    lo.checked_add(off).unwrap_or(lo).max(lo).min(hi)
}

#[allow(clippy::too_many_arguments)]
fn is_near_3d_verdict_cliff(
    spec: &Cond3DSpec,
    fast: &FastSpec3D,
    rule_idx: usize,
    cur_v: usize,
    x: Rat,
    y: Rat,
    z: Rat,
    eps: Rat,
    eps_f: f64,
    tol: f64,
    span_max: f64,
) -> bool {
    let xf = x.to_f64();
    let yf = y.to_f64();
    let zf = z.to_f64();
    let max_rule = rule_idx.min(fast.rules.len().saturating_sub(1));
    let span_x = (spec.max_x.to_f64() - spec.min_x.to_f64()).abs();
    let span_y = (spec.max_y.to_f64() - spec.min_y.to_f64()).abs();
    let span_z = (spec.max_z.to_f64() - spec.min_z.to_f64()).abs();
    let step_mag = (span_max * 1e-4).clamp(1e-12, 0.01);

    let to_domain_pt = |pxf: f64, pyf: f64, pzf: f64| -> (Rat, Rat, Rat) {
        let q_axis = |vf: f64, lo: Rat, hi: Rat, span_a: f64| -> Rat {
            if span_a > 0.0 && span_a < 10.0 {
                quant_domain_rat(vf, lo, hi)
            } else {
                let s = 100_000i128;
                Rat::new((vf * (s as f64)).round() as i128, s)
                    .unwrap_or(lo)
                    .max(lo)
                    .min(hi)
            }
        };
        (
            q_axis(pxf, spec.min_x, spec.max_x, span_x),
            q_axis(pyf, spec.min_y, spec.max_y, span_y),
            q_axis(pzf, spec.min_z, spec.max_z, span_z),
        )
    };

    for (ri, (rv_idx, clauses)) in fast.rules.iter().take(max_rule + 1).enumerate() {
        if ri < rule_idx && *rv_idx == cur_v {
            continue;
        }
        let mut all_near = !clauses.is_empty();
        for cl in clauses {
            if cl.inv_norm_f == 0.0 {
                all_near = false;
                continue;
            }
            let d = cl.dist_f64(xf, yf, zf);
            if d > eps_f + tol {
                all_near = false;
                continue;
            }
            let exact_in_band = if d <= (eps_f - tol).max(0.0) {
                true
            } else {
                cl.dist_sq_le_exact(x, y, z, eps)
            };
            if !exact_in_band {
                all_near = false;
                continue;
            }
            let norm_sq_f = cl.a_f * cl.a_f + cl.b_f * cl.b_f + cl.d_f * cl.d_f;
            if norm_sq_f <= 0.0 {
                continue;
            }
            let signed = cl.a_f * xf + cl.b_f * yf + cl.d_f * zf - cl.c_f;
            let sign_dir = if ri < rule_idx { -1.0 } else { 1.0 };
            let nx_u = cl.a_f * cl.inv_norm_f;
            let ny_u = cl.b_f * cl.inv_norm_f;
            let nz_u = cl.d_f * cl.inv_norm_f;
            let pxf = xf - (signed / norm_sq_f) * cl.a_f + sign_dir * step_mag * nx_u;
            let pyf = yf - (signed / norm_sq_f) * cl.b_f + sign_dir * step_mag * ny_u;
            let pzf = zf - (signed / norm_sq_f) * cl.d_f + sign_dir * step_mag * nz_u;
            let (px, py, pz) = to_domain_pt(pxf, pyf, pzf);
            if let Some((_, probe_v)) = fast.eval_exact(spec, px, py, pz) {
                if probe_v != cur_v {
                    return true;
                }
            }
        }
        // Conjunction corner probe when every clause of a higher-priority rule lies within eps.
        if all_near && clauses.len() > 1 && ri < rule_idx {
            let mut pxf = xf;
            let mut pyf = yf;
            let mut pzf = zf;
            for _ in 0..6 {
                for cl in clauses {
                    let nsq = cl.a_f * cl.a_f + cl.b_f * cl.b_f + cl.d_f * cl.d_f;
                    if nsq <= 0.0 {
                        continue;
                    }
                    let val = cl.a_f * pxf + cl.b_f * pyf + cl.d_f * pzf - cl.c_f;
                    if val > 0.0 || (cl.strict && val >= 0.0) {
                        let push = (val + if cl.strict { step_mag } else { 0.0 }) / nsq;
                        pxf -= push * cl.a_f;
                        pyf -= push * cl.b_f;
                        pzf -= push * cl.d_f;
                    }
                }
            }
            let d2_corner =
                (pxf - xf) * (pxf - xf) + (pyf - yf) * (pyf - yf) + (pzf - zf) * (pzf - zf);
            if d2_corner.sqrt() <= eps_f + tol {
                let mut mx = 0.0;
                let mut my = 0.0;
                let mut mz = 0.0;
                for cl in clauses {
                    mx -= cl.a_f * cl.inv_norm_f;
                    my -= cl.b_f * cl.inv_norm_f;
                    mz -= cl.d_f * cl.inv_norm_f;
                }
                let mn = (mx * mx + my * my + mz * mz).sqrt();
                if mn > 0.0 {
                    pxf += (step_mag / mn) * mx;
                    pyf += (step_mag / mn) * my;
                    pzf += (step_mag / mn) * mz;
                }
                let (px, py, pz) = to_domain_pt(pxf, pyf, pzf);
                if let Some((_, probe_v)) = fast.eval_exact(spec, px, py, pz) {
                    if probe_v != cur_v {
                        return true;
                    }
                }
            }
        }
    }
    false
}

struct DiffCond3DAcc {
    old_fast: FastSpec3D,
    new_fast: FastSpec3D,
    new_bps: Vec<Rat>,
    slab_flips: Vec<Cond3DSlabFlip>,
    unified_verdicts: Vec<String>,
    old_to_u: Vec<usize>,
    new_to_u: Vec<usize>,
    outside_u: usize,
    stride: usize,
    trans_counts: Vec<usize>,
    eps: Rat,
    eps_f: f64,
    span_max: f64,
    tol: f64,
    limit: usize,
    n_records: usize,
    flipped_count: usize,
    unchanged_count: usize,
    entered_domain_count: usize,
    exited_domain_count: usize,
    outside_both_count: usize,
    newly_near_cliff_count: usize,
    left_cliff_band_count: usize,
    still_near_cliff_count: usize,
    flipped_sample: Vec<Cond3DFlippedRecord>,
}

impl DiffCond3DAcc {
    fn new(
        old_spec: &Cond3DSpec,
        new_spec: &Cond3DSpec,
        eps: Rat,
        limit: usize,
    ) -> Result<Self, LookupError> {
        if eps < Rat::ZERO {
            return Err(LookupError("cond3d-diff --eps must be >= 0".to_string()));
        }
        let old_fast = FastSpec3D::compile(old_spec);
        let new_fast = FastSpec3D::compile(new_spec);
        let new_bps = new_spec.critical_z_breakpoints()?;
        let n_slabs = new_bps.len().saturating_sub(1);
        let slab_flips: Vec<Cond3DSlabFlip> = (0..n_slabs)
            .map(|i| Cond3DSlabFlip {
                slab_index: i,
                z_min: new_bps[i],
                z_max: new_bps[i + 1],
                record_count: 0,
                flipped_count: 0,
            })
            .collect();

        let mut unified_verdicts: Vec<String> = Vec::new();
        let mut intern = |v: &str| -> usize {
            if let Some(pos) = unified_verdicts.iter().position(|u| u == v) {
                pos
            } else {
                unified_verdicts.push(v.to_string());
                unified_verdicts.len() - 1
            }
        };
        let old_to_u: Vec<usize> = old_fast.verdicts.iter().map(|v| intern(v)).collect();
        let new_to_u: Vec<usize> = new_fast.verdicts.iter().map(|v| intern(v)).collect();
        let outside_u = unified_verdicts.len();
        let stride = outside_u + 1;

        let eps_f = eps.to_f64();
        let span_max = (old_spec.max_x.to_f64() - old_spec.min_x.to_f64())
            .abs()
            .max((new_spec.max_x.to_f64() - new_spec.min_x.to_f64()).abs())
            .max((old_spec.max_y.to_f64() - old_spec.min_y.to_f64()).abs())
            .max((new_spec.max_y.to_f64() - new_spec.min_y.to_f64()).abs())
            .max((old_spec.max_z.to_f64() - old_spec.min_z.to_f64()).abs())
            .max((new_spec.max_z.to_f64() - new_spec.min_z.to_f64()).abs())
            .max(1e-12);
        let tol = (eps_f + span_max) * 1e-8;

        Ok(Self {
            old_fast,
            new_fast,
            new_bps,
            slab_flips,
            unified_verdicts,
            old_to_u,
            new_to_u,
            outside_u,
            stride,
            trans_counts: vec![0usize; stride * stride],
            eps,
            eps_f,
            span_max,
            tol,
            limit,
            n_records: 0,
            flipped_count: 0,
            unchanged_count: 0,
            entered_domain_count: 0,
            exited_domain_count: 0,
            outside_both_count: 0,
            newly_near_cliff_count: 0,
            left_cliff_band_count: 0,
            still_near_cliff_count: 0,
            flipped_sample: Vec::with_capacity(limit.min(64)),
        })
    }

    #[inline]
    fn step_point(
        &mut self,
        old_spec: &Cond3DSpec,
        new_spec: &Cond3DSpec,
        x: Rat,
        y: Rat,
        z: Rat,
        make_id: impl FnOnce() -> String,
    ) {
        self.n_records += 1;
        let old_res = self.old_fast.eval_exact(old_spec, x, y, z);
        let new_res = self.new_fast.eval_exact(new_spec, x, y, z);

        let s_idx = if new_res.is_some() {
            new_spec.z_slab_for(&self.new_bps, z).map(|(i, _, _)| i)
        } else {
            None
        };
        if let Some(si) = s_idx {
            self.slab_flips[si].record_count += 1;
        }

        match (old_res, new_res) {
            (None, None) => self.outside_both_count += 1,
            (None, Some((_, nvi))) => {
                self.entered_domain_count += 1;
                let nu = self.new_to_u[nvi];
                self.trans_counts[self.outside_u * self.stride + nu] += 1;
            }
            (Some((_, ovi)), None) => {
                self.exited_domain_count += 1;
                let ou = self.old_to_u[ovi];
                self.trans_counts[ou * self.stride + self.outside_u] += 1;
            }
            (Some((old_ri, ovi)), Some((new_ri, nvi))) => {
                let ou = self.old_to_u[ovi];
                let nu = self.new_to_u[nvi];
                if ou != nu {
                    self.flipped_count += 1;
                    self.trans_counts[ou * self.stride + nu] += 1;
                    if let Some(si) = s_idx {
                        self.slab_flips[si].flipped_count += 1;
                    }
                    if self.flipped_sample.len() < self.limit {
                        self.flipped_sample.push(Cond3DFlippedRecord {
                            id: make_id(),
                            x,
                            y,
                            z,
                            old_verdict: self.unified_verdicts[ou].clone(),
                            new_verdict: self.unified_verdicts[nu].clone(),
                        });
                    }
                } else {
                    self.unchanged_count += 1;
                    let old_near = is_near_3d_verdict_cliff(
                        old_spec,
                        &self.old_fast,
                        old_ri,
                        ovi,
                        x,
                        y,
                        z,
                        self.eps,
                        self.eps_f,
                        self.tol,
                        self.span_max,
                    );
                    let new_near = is_near_3d_verdict_cliff(
                        new_spec,
                        &self.new_fast,
                        new_ri,
                        nvi,
                        x,
                        y,
                        z,
                        self.eps,
                        self.eps_f,
                        self.tol,
                        self.span_max,
                    );
                    match (old_near, new_near) {
                        (false, true) => self.newly_near_cliff_count += 1,
                        (true, false) => self.left_cliff_band_count += 1,
                        (true, true) => self.still_near_cliff_count += 1,
                        (false, false) => {}
                    }
                }
            }
        }
    }

    fn finish(self, old_spec: &Cond3DSpec, new_spec: &Cond3DSpec) -> Cond3DDiffReport {
        let label_for = |u: usize| -> &str {
            if u == self.outside_u {
                "outsideScope"
            } else {
                self.unified_verdicts[u].as_str()
            }
        };
        let mut transition_matrix = BTreeMap::new();
        for from in 0..self.stride {
            for to in 0..self.stride {
                let cnt = self.trans_counts[from * self.stride + to];
                if cnt > 0 {
                    transition_matrix
                        .insert(format!("{}->{}", label_for(from), label_for(to)), cnt);
                }
            }
        }
        let flip_rate = if self.n_records > 0 {
            (self.flipped_count as f64) / (self.n_records as f64)
        } else {
            0.0
        };
        Cond3DDiffReport {
            old_graph_id: old_spec.graph_id.clone(),
            new_graph_id: new_spec.graph_id.clone(),
            eps: self.eps,
            n_records: self.n_records,
            flipped_count: self.flipped_count,
            flip_rate,
            unchanged_count: self.unchanged_count,
            entered_domain_count: self.entered_domain_count,
            exited_domain_count: self.exited_domain_count,
            outside_both_count: self.outside_both_count,
            newly_near_cliff_count: self.newly_near_cliff_count,
            left_cliff_band_count: self.left_cliff_band_count,
            still_near_cliff_count: self.still_near_cliff_count,
            transition_matrix,
            slab_flips: self.slab_flips,
            flipped_sample: self.flipped_sample,
        }
    }
}

/// Exact conditional 3D policy blast-radius audit comparing `old_spec` against `new_spec`.
pub fn diff_cond3d(
    old_spec: &Cond3DSpec,
    new_spec: &Cond3DSpec,
    records: &[Record3DInput],
    eps: Rat,
    limit: usize,
) -> Result<Cond3DDiffReport, LookupError> {
    let mut acc = DiffCond3DAcc::new(old_spec, new_spec, eps, limit)?;
    for rec in records {
        acc.step_point(old_spec, new_spec, rec.x, rec.y, rec.z, || rec.id.clone());
    }
    Ok(acc.finish(old_spec, new_spec))
}

/// Columnar zero-string-allocation conditional 3D policy diff over parallel `Rat` coordinate slices.
pub fn diff_cond3d_coords(
    old_spec: &Cond3DSpec,
    new_spec: &Cond3DSpec,
    xs: &[Rat],
    ys: &[Rat],
    zs: &[Rat],
    eps: Rat,
    limit: usize,
) -> Result<Cond3DDiffReport, LookupError> {
    if xs.len() != ys.len() || ys.len() != zs.len() {
        return Err(LookupError(format!(
            "3D coordinate slices must share length, got ({}, {}, {})",
            xs.len(),
            ys.len(),
            zs.len()
        )));
    }
    let mut acc = DiffCond3DAcc::new(old_spec, new_spec, eps, limit)?;
    for i in 0..xs.len() {
        acc.step_point(old_spec, new_spec, xs[i], ys[i], zs[i], || {
            format!("r_{}", i)
        });
    }
    Ok(acc.finish(old_spec, new_spec))
}

/// Zero-DOM streaming conditional 3D policy diff over raw JSONL bytes with full fail-closed parsing.
pub fn diff_cond3d_jsonl(
    old_spec: &Cond3DSpec,
    new_spec: &Cond3DSpec,
    raw: &str,
    eps: Rat,
    limit: usize,
) -> Result<Cond3DDiffReport, LookupError> {
    let mut acc = DiffCond3DAcc::new(old_spec, new_spec, eps, limit)?;
    let mut key_buf = String::with_capacity(32);
    let mut id_buf = String::with_capacity(32);

    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_no = idx + 1;
        let wrap = |e: LookupError| LookupError(format!("line {}: {}", line_no, e));

        let mut cursor = JsonObjectCursor::new_object(trimmed).map_err(wrap)?;
        let mut first = true;
        let mut has_id = false;
        id_buf.clear();
        let mut xp: Option<Rat> = None;
        let mut xf: Option<Rat> = None;
        let mut yp: Option<Rat> = None;
        let mut yf: Option<Rat> = None;
        let mut zp: Option<Rat> = None;
        let mut zf: Option<Rat> = None;

        while cursor.next_field(&mut key_buf, &mut first).map_err(wrap)? {
            if key_buf == "id" {
                cursor.read_string_into(&mut id_buf).map_err(wrap)?;
                has_id = true;
            } else if key_buf == new_spec.axis_x {
                xp = Some(cursor.read_exact_rat().map_err(wrap)?);
            } else if key_buf == "x" {
                xf = Some(cursor.read_exact_rat().map_err(wrap)?);
            } else if key_buf == new_spec.axis_y {
                yp = Some(cursor.read_exact_rat().map_err(wrap)?);
            } else if key_buf == "y" {
                yf = Some(cursor.read_exact_rat().map_err(wrap)?);
            } else if key_buf == new_spec.axis_z {
                zp = Some(cursor.read_exact_rat().map_err(wrap)?);
            } else if key_buf == "z" {
                zf = Some(cursor.read_exact_rat().map_err(wrap)?);
            } else if key_buf == "tags" {
                cursor.expect_string_array().map_err(wrap)?;
            } else {
                cursor.skip_value().map_err(wrap)?;
            }
        }

        if !has_id {
            return Err(LookupError(format!("line {}: missing 'id'", line_no)));
        }
        let x = xp.or(xf).ok_or_else(|| {
            LookupError(format!(
                "line {}: missing '{}'/'x'",
                line_no, new_spec.axis_x
            ))
        })?;
        let y = yp.or(yf).ok_or_else(|| {
            LookupError(format!(
                "line {}: missing '{}'/'y'",
                line_no, new_spec.axis_y
            ))
        })?;
        let z = zp.or(zf).ok_or_else(|| {
            LookupError(format!(
                "line {}: missing '{}'/'z'",
                line_no, new_spec.axis_z
            ))
        })?;

        acc.step_point(old_spec, new_spec, x, y, z, || id_buf.clone());
    }

    Ok(acc.finish(old_spec, new_spec))
}

#[derive(Debug, Clone)]
pub struct Cond3DBoxReport {
    pub graph_id: String,
    pub status: String,
    pub invariant: bool,
    pub escalate: bool,
    pub fast_path_locked: bool,
    pub partially_outside_domain: bool,
    pub x_min: String,
    pub x_max: String,
    pub y_min: String,
    pub y_max: String,
    pub z_min: String,
    pub z_max: String,
    pub verdict: Option<String>,
    pub center_verdict: Option<String>,
    pub reachable_verdicts: Vec<String>,
    pub verdict_shares: BTreeMap<String, f64>,
    pub box_entropy_bits: f64,
    pub crossing_rules: Vec<String>,
}

impl Cond3DBoxReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("cond3d_box".to_string()));
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("invariant".to_string(), JsonValue::Bool(self.invariant));
        m.insert("escalate".to_string(), JsonValue::Bool(self.escalate));
        m.insert(
            "fast_path_locked".to_string(),
            JsonValue::Bool(self.fast_path_locked),
        );
        m.insert(
            "partially_outside_domain".to_string(),
            JsonValue::Bool(self.partially_outside_domain),
        );
        m.insert("x_min".to_string(), JsonValue::Str(self.x_min.clone()));
        m.insert("x_max".to_string(), JsonValue::Str(self.x_max.clone()));
        m.insert("y_min".to_string(), JsonValue::Str(self.y_min.clone()));
        m.insert("y_max".to_string(), JsonValue::Str(self.y_max.clone()));
        m.insert("z_min".to_string(), JsonValue::Str(self.z_min.clone()));
        m.insert("z_max".to_string(), JsonValue::Str(self.z_max.clone()));
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "center_verdict".to_string(),
            self.center_verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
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
            "crossing_rules".to_string(),
            JsonValue::Array(
                self.crossing_rules
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

fn poly_area2_f64_from_br(poly: &[[BigRat; 2]]) -> f64 {
    if poly.len() < 3 {
        return 0.0;
    }
    let a2 = polygon_area2_br(poly);
    if let Ok(r) = a2.to_rat() {
        return r.to_f64().max(0.0);
    }
    // Fallback to f64 shoelace when exact BigRat intermediate exceeds i128
    let mut sum = 0.0f64;
    for i in 0..poly.len() {
        let j = (i + 1) % poly.len();
        let (Ok(ax), Ok(ay), Ok(bx), Ok(by)) = (
            poly[i][0].to_rat(),
            poly[i][1].to_rat(),
            poly[j][0].to_rat(),
            poly[j][1].to_rat(),
        ) else {
            return 0.0;
        };
        sum += ax.to_f64() * by.to_f64() - bx.to_f64() * ay.to_f64();
    }
    sum.max(0.0)
}

fn slice_verdict_area2_f64(
    slice: &Atlas2D,
    u0: Rat,
    u1: Rat,
    v0: Rat,
    v1: Rat,
) -> BTreeMap<String, f64> {
    let one = BigRat::from_i128(1);
    let neg_one = BigRat::from_i128(-1);
    let zero = BigRat::from_i128(0);
    let bu1 = BigRat::from_rat(u1);
    let nbu0 = BigRat::from_rat(u0).neg_br();
    let bv1 = BigRat::from_rat(v1);
    let nbv0 = BigRat::from_rat(v0).neg_br();
    let mut areas: BTreeMap<String, f64> = BTreeMap::new();
    for r in &slice.regimes {
        let poly: Vec<[BigRat; 2]> = r
            .vertices
            .iter()
            .map(|p| [BigRat::from_rat(p[0]), BigRat::from_rat(p[1])])
            .collect();
        let p1 = clip_polygon_halfspace(&poly, &one, &zero, &bu1);
        let p2 = clip_polygon_halfspace(&p1, &neg_one, &zero, &nbu0);
        let p3 = clip_polygon_halfspace(&p2, &zero, &one, &bv1);
        let p4 = clip_polygon_halfspace(&p3, &zero, &neg_one, &nbv0);
        if p4.len() >= 3 {
            let a2 = poly_area2_f64_from_br(&p4);
            if a2 > 0.0 {
                *areas.entry(r.verdict.clone()).or_insert(0.0) += a2;
            }
        }
    }
    areas
}

fn entropy_bits_from_shares(shares: &BTreeMap<String, f64>) -> f64 {
    let mut ent = 0.0f64;
    for &p in shares.values() {
        if p > 0.0 {
            ent -= p * p.log2();
        }
    }
    if ent.abs() < 1e-12 {
        0.0
    } else {
        ent
    }
}

#[derive(Debug, Clone)]
pub struct Cond3DLocateReport {
    pub graph_id: String,
    pub status: String,
    pub x: Rat,
    pub y: Rat,
    pub z: Rat,
    pub verdict: Option<String>,
    pub rule_idx: Option<usize>,
    pub z_slab_index: Option<usize>,
    pub z_slab_min: Option<Rat>,
    pub z_slab_max: Option<Rat>,
    pub slice_regime_id: Option<usize>,
    pub slice_cliff_dist: Option<f64>,
    pub slice_nearest_verdict: Option<String>,
    pub cliff_violations: usize,
    pub neighbors: Vec<Cond3DNeighbor>,
}

impl Cond3DLocateReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_locate".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("x".to_string(), JsonValue::Str(rat_to_string(self.x)));
        m.insert("y".to_string(), JsonValue::Str(rat_to_string(self.y)));
        m.insert("z".to_string(), JsonValue::Str(rat_to_string(self.z)));
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "rule_idx".to_string(),
            self.rule_idx
                .map(|i| JsonValue::Int(i as i128))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "z_slab_index".to_string(),
            self.z_slab_index
                .map(|i| JsonValue::Int(i as i128))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "z_slab_min".to_string(),
            self.z_slab_min
                .map(|r| JsonValue::Str(rat_to_string(r)))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "z_slab_max".to_string(),
            self.z_slab_max
                .map(|r| JsonValue::Str(rat_to_string(r)))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "slice_regime_id".to_string(),
            self.slice_regime_id
                .map(|i| JsonValue::Int(i as i128))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "slice_cliff_dist".to_string(),
            self.slice_cliff_dist
                .map(|d| JsonValue::RawFloat(format!("{:.6}", d)))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "slice_nearest_verdict".to_string(),
            self.slice_nearest_verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "cliff_violations".to_string(),
            JsonValue::Int(self.cliff_violations as i128),
        );
        let j_neigh = self
            .neighbors
            .iter()
            .map(|n| {
                let mut nm = BTreeMap::new();
                nm.insert("id".to_string(), JsonValue::Str(n.id.clone()));
                nm.insert("x".to_string(), JsonValue::Str(rat_to_string(n.x)));
                nm.insert("y".to_string(), JsonValue::Str(rat_to_string(n.y)));
                nm.insert("z".to_string(), JsonValue::Str(rat_to_string(n.z)));
                nm.insert(
                    "dist".to_string(),
                    JsonValue::RawFloat(format!("{:.6}", n.dist)),
                );
                nm.insert("verdict".to_string(), JsonValue::Str(n.verdict.clone()));
                nm.insert(
                    "tags".to_string(),
                    JsonValue::Array(n.tags.iter().cloned().map(JsonValue::Str).collect()),
                );
                JsonValue::Object(nm)
            })
            .collect();
        m.insert("neighbors".to_string(), JsonValue::Array(j_neigh));
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct SliceInterval1D {
    pub lo: Rat,
    pub hi: Rat,
    pub lo_closed: bool,
    pub hi_closed: bool,
    pub verdict: String,
}

#[derive(Debug, Clone)]
pub struct Cond3DPartialReport {
    pub graph_id: String,
    pub status: String,
    pub early_exit: bool,
    pub verdict: Option<String>,
    pub reachable_verdicts: Vec<String>,
    pub missing_axes: Vec<String>,
    pub intervals_1d_axis: Option<String>,
    pub intervals_1d: Vec<SliceInterval1D>,
}

impl Cond3DPartialReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_partial".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("early_exit".to_string(), JsonValue::Bool(self.early_exit));
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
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
            "intervals_1d_axis".to_string(),
            self.intervals_1d_axis
                .as_ref()
                .map(|s| JsonValue::Str(s.clone()))
                .unwrap_or(JsonValue::Null),
        );
        let j_ivs = self
            .intervals_1d
            .iter()
            .map(|iv| {
                let mut im = BTreeMap::new();
                im.insert("lo".to_string(), JsonValue::Str(rat_to_string(iv.lo)));
                im.insert("hi".to_string(), JsonValue::Str(rat_to_string(iv.hi)));
                im.insert("lo_closed".to_string(), JsonValue::Bool(iv.lo_closed));
                im.insert("hi_closed".to_string(), JsonValue::Bool(iv.hi_closed));
                im.insert("verdict".to_string(), JsonValue::Str(iv.verdict.clone()));
                JsonValue::Object(im)
            })
            .collect();
        m.insert("intervals_1d".to_string(), JsonValue::Array(j_ivs));
        JsonValue::Object(m)
    }
}

fn parse_axis_obj(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<(String, Rat, Rat), LookupError> {
    let ax = obj
        .get(key)
        .ok_or_else(|| LookupError(format!("cond3d spec missing '{}'", key)))?
        .as_obj()?;
    let name = ax
        .get("name")
        .ok_or_else(|| LookupError(format!("{} missing 'name'", key)))?
        .as_str()?
        .to_string();
    let min_v = ax
        .get("min")
        .ok_or_else(|| LookupError(format!("{} missing 'min'", key)))?
        .as_exact_rat()?;
    let max_v = ax
        .get("max")
        .ok_or_else(|| LookupError(format!("{} missing 'max'", key)))?
        .as_exact_rat()?;
    if min_v >= max_v {
        return Err(LookupError(format!("{} must satisfy min < max", key)));
    }
    Ok((name, min_v, max_v))
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PlaneKey {
    a: i128,
    a_den: i128,
    b: i128,
    b_den: i128,
    d: i128,
    d_den: i128,
    c: i128,
    c_den: i128,
}

fn normalize_plane_key(a: Rat, b: Rat, d: Rat, c: Rat) -> Result<Option<PlaneKey>, LookupError> {
    let pivot = if !a.is_zero() {
        a
    } else if !b.is_zero() {
        b
    } else if !d.is_zero() {
        d
    } else {
        return Ok(None);
    };
    let na = a.checked_div(pivot)?;
    let nb = b.checked_div(pivot)?;
    let nd = d.checked_div(pivot)?;
    let nc = c.checked_div(pivot)?;
    Ok(Some(PlaneKey {
        a: na.num,
        a_den: na.den,
        b: nb.num,
        b_den: nb.den,
        d: nd.num,
        d_den: nd.den,
        c: nc.num,
        c_den: nc.den,
    }))
}

fn det3_br(m: &[[BigRat; 3]; 3]) -> BigRat {
    let t0 = m[0][0].mul_br(&m[1][1].mul_br(&m[2][2]).sub_br(&m[1][2].mul_br(&m[2][1])));
    let t1 = m[0][1].mul_br(&m[1][0].mul_br(&m[2][2]).sub_br(&m[1][2].mul_br(&m[2][0])));
    let t2 = m[0][2].mul_br(&m[1][0].mul_br(&m[2][1]).sub_br(&m[1][1].mul_br(&m[2][0])));
    t0.sub_br(&t1).add_br(&t2)
}

fn solve_triple_planes(
    p0: &[BigRat; 4],
    p1: &[BigRat; 4],
    p2: &[BigRat; 4],
) -> Result<Option<[BigRat; 3]>, LookupError> {
    let mat = [
        [p0[0].clone(), p0[1].clone(), p0[2].clone()],
        [p1[0].clone(), p1[1].clone(), p1[2].clone()],
        [p2[0].clone(), p2[1].clone(), p2[2].clone()],
    ];
    let det = det3_br(&mat);
    if det.is_zero() {
        return Ok(None);
    }
    let rhs = [&p0[3], &p1[3], &p2[3]];
    let mat_x = [
        [rhs[0].clone(), mat[0][1].clone(), mat[0][2].clone()],
        [rhs[1].clone(), mat[1][1].clone(), mat[1][2].clone()],
        [rhs[2].clone(), mat[2][1].clone(), mat[2][2].clone()],
    ];
    let mat_y = [
        [mat[0][0].clone(), rhs[0].clone(), mat[0][2].clone()],
        [mat[1][0].clone(), rhs[1].clone(), mat[1][2].clone()],
        [mat[2][0].clone(), rhs[2].clone(), mat[2][2].clone()],
    ];
    let mat_z = [
        [mat[0][0].clone(), mat[0][1].clone(), rhs[0].clone()],
        [mat[1][0].clone(), mat[1][1].clone(), rhs[1].clone()],
        [mat[2][0].clone(), mat[2][1].clone(), rhs[2].clone()],
    ];
    let x = det3_br(&mat_x).div_br(&det)?;
    let y = det3_br(&mat_y).div_br(&det)?;
    let z = det3_br(&mat_z).div_br(&det)?;
    Ok(Some([x, y, z]))
}

impl Cond3DSpec {
    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        let obj = val.as_obj()?;
        let schema = obj
            .get("schema")
            .ok_or_else(|| LookupError("cond3d spec missing 'schema'".to_string()))?
            .as_str()?;
        if schema != COND3D_SCHEMA_V1 {
            return Err(LookupError(format!(
                "unsupported cond3d schema '{}'; expected '{}'",
                schema, COND3D_SCHEMA_V1
            )));
        }
        let graph_id = obj
            .get("graph_id")
            .ok_or_else(|| LookupError("cond3d spec missing 'graph_id'".to_string()))?
            .as_str()?
            .to_string();
        let output = obj
            .get("output")
            .map(|v| v.as_str().map(str::to_string))
            .transpose()?
            .unwrap_or_else(|| "verdict".to_string());
        let default_verdict = obj
            .get("default")
            .or_else(|| obj.get("default_verdict"))
            .ok_or_else(|| LookupError("cond3d spec missing 'default'".to_string()))?
            .as_str()?
            .to_string();

        let (axis_x, min_x, max_x) = parse_axis_obj(obj, "axis_x")?;
        let (axis_y, min_y, max_y) = parse_axis_obj(obj, "axis_y")?;
        let (axis_z, min_z, max_z) = parse_axis_obj(obj, "axis_z")?;
        if axis_x == axis_y || axis_x == axis_z || axis_y == axis_z {
            return Err(LookupError(
                "axis_x, axis_y, and axis_z must have distinct names".to_string(),
            ));
        }

        let rules_arr = obj
            .get("rules")
            .ok_or_else(|| LookupError("cond3d spec missing 'rules'".to_string()))?
            .as_arr()?;
        let axis_names = [axis_x.as_str(), axis_y.as_str(), axis_z.as_str()];
        let mut rules = Vec::with_capacity(rules_arr.len());

        for (idx, rv) in rules_arr.iter().enumerate() {
            let robj = rv.as_obj()?;
            let id = robj
                .get("id")
                .map(|v| v.as_str().map(str::to_string))
                .transpose()?
                .unwrap_or_else(|| format!("rule_{}", idx));
            let verdict = robj
                .get("verdict")
                .ok_or_else(|| LookupError("cond3d rule missing 'verdict'".to_string()))?
                .as_str()?
                .to_string();

            let mut clauses = Vec::new();
            if let Some(expr_v) = robj.get("when").or_else(|| robj.get("expr")) {
                for part in expr_v.as_str()?.split("&&") {
                    for sub in part.split(';') {
                        if !sub.trim().is_empty() {
                            clauses.push(parse_linear_clause(sub, &axis_names)?);
                        }
                    }
                }
            } else if let Some(arr_v) = robj.get("clauses") {
                for cv in arr_v.as_arr()? {
                    clauses.push(parse_linear_clause(cv.as_str()?, &axis_names)?);
                }
            } else {
                return Err(LookupError(format!(
                    "cond3d rule '{}' must specify 'when'/'expr' or 'clauses'",
                    id
                )));
            }
            rules.push(Cond3DRule {
                id,
                verdict,
                clauses,
            });
        }

        Ok(Self {
            graph_id,
            output,
            axis_x,
            min_x,
            max_x,
            axis_y,
            min_y,
            max_y,
            axis_z,
            min_z,
            max_z,
            default_verdict,
            rules,
        })
    }

    pub fn in_domain(&self, x: Rat, y: Rat, z: Rat) -> bool {
        x >= self.min_x
            && x <= self.max_x
            && y >= self.min_y
            && y <= self.max_y
            && z >= self.min_z
            && z <= self.max_z
    }

    pub fn eval_point_exact(&self, x: Rat, y: Rat, z: Rat) -> Option<(usize, &str)> {
        if !self.in_domain(x, y, z) {
            return None;
        }
        let pt = [x, y, z];
        for (idx, r) in self.rules.iter().enumerate() {
            if r.clauses.iter().all(|c| c.matches(&pt).unwrap_or(false)) {
                return Some((idx, r.verdict.as_str()));
            }
        }
        Some((self.rules.len(), self.default_verdict.as_str()))
    }

    /// Compute sorted deduplicated exact rational `z` breakpoints `[min_z, ..., max_z]` where
    /// 2D cross-section topology changes (triple-plane intersections & `z`-aligned walls).
    pub fn critical_z_breakpoints(&self) -> Result<Vec<Rat>, LookupError> {
        let mut seen: BTreeSet<PlaneKey> = BTreeSet::new();
        let mut planes: Vec<[BigRat; 4]> = Vec::new();
        let mut crit_z: BTreeSet<Rat> = BTreeSet::new();

        let mut push_plane = |a: Rat, b: Rat, d: Rat, c: Rat| -> Result<(), LookupError> {
            let Some(key) = normalize_plane_key(a, b, d, c)? else {
                return Ok(());
            };
            if !seen.insert(key) {
                return Ok(());
            }
            if planes.len() >= MAX_COND3D_PLANES {
                return Err(LookupError(format!(
                    "cond3d unique plane count exceeds cap {}",
                    MAX_COND3D_PLANES
                )));
            }
            planes.push([
                BigRat::from_rat(a),
                BigRat::from_rat(b),
                BigRat::from_rat(d),
                BigRat::from_rat(c),
            ]);
            Ok(())
        };

        for r in &self.rules {
            for cl in &r.clauses {
                let (a, b, d) = (cl.coeffs[0], cl.coeffs[1], cl.coeffs[2]);
                if a.is_zero() && b.is_zero() && !d.is_zero() {
                    let z_star = cl.rhs.checked_div(d)?;
                    if z_star > self.min_z && z_star < self.max_z {
                        crit_z.insert(z_star);
                    }
                }
                push_plane(a, b, d, cl.rhs)?;
            }
        }

        // Domain side walls: x = min_x, x = max_x, y = min_y, y = max_y
        push_plane(Rat::ONE, Rat::ZERO, Rat::ZERO, self.min_x)?;
        push_plane(Rat::ONE, Rat::ZERO, Rat::ZERO, self.max_x)?;
        push_plane(Rat::ZERO, Rat::ONE, Rat::ZERO, self.min_y)?;
        push_plane(Rat::ZERO, Rat::ONE, Rat::ZERO, self.max_y)?;

        let bx0 = BigRat::from_rat(self.min_x);
        let bx1 = BigRat::from_rat(self.max_x);
        let by0 = BigRat::from_rat(self.min_y);
        let by1 = BigRat::from_rat(self.max_y);
        let bz0 = BigRat::from_rat(self.min_z);
        let bz1 = BigRat::from_rat(self.max_z);

        let n = planes.len();
        for i in 0..n {
            for j in (i + 1)..n {
                for k in (j + 1)..n {
                    if let Some([ix, iy, iz]) =
                        solve_triple_planes(&planes[i], &planes[j], &planes[k])?
                    {
                        if iz.cmp_br(&bz0) == Ordering::Greater
                            && iz.cmp_br(&bz1) == Ordering::Less
                            && ix.cmp_br(&bx0) != Ordering::Less
                            && ix.cmp_br(&bx1) != Ordering::Greater
                            && iy.cmp_br(&by0) != Ordering::Less
                            && iy.cmp_br(&by1) != Ordering::Greater
                        {
                            let zr = iz.to_rat()?;
                            crit_z.insert(zr);
                        }
                    }
                }
            }
        }

        let mut out = Vec::with_capacity(crit_z.len() + 2);
        out.push(self.min_z);
        out.extend(crit_z);
        out.push(self.max_z);
        Ok(out)
    }

    pub fn z_slab_for(&self, breakpoints: &[Rat], z: Rat) -> Option<(usize, Rat, Rat)> {
        if z < self.min_z || z > self.max_z || breakpoints.len() < 2 {
            return None;
        }
        if z < breakpoints[0] || z > breakpoints[breakpoints.len() - 1] {
            return None;
        }
        let p = breakpoints.partition_point(|&bp| bp <= z);
        let idx = p.saturating_sub(1).min(breakpoints.len() - 2);
        Some((idx, breakpoints[idx], breakpoints[idx + 1]))
    }

    fn slice_at_axis(&self, fixed_idx: usize, fixed_val: Rat) -> Result<Atlas2D, LookupError> {
        let (f_name, f_min, f_max, u_idx, u_name, u_min, u_max, v_idx, v_name, v_min, v_max) =
            match fixed_idx {
                2 => (
                    &self.axis_z,
                    self.min_z,
                    self.max_z,
                    0usize,
                    &self.axis_x,
                    self.min_x,
                    self.max_x,
                    1usize,
                    &self.axis_y,
                    self.min_y,
                    self.max_y,
                ),
                0 => (
                    &self.axis_x,
                    self.min_x,
                    self.max_x,
                    1usize,
                    &self.axis_y,
                    self.min_y,
                    self.max_y,
                    2usize,
                    &self.axis_z,
                    self.min_z,
                    self.max_z,
                ),
                1 => (
                    &self.axis_y,
                    self.min_y,
                    self.max_y,
                    0usize,
                    &self.axis_x,
                    self.min_x,
                    self.max_x,
                    2usize,
                    &self.axis_z,
                    self.min_z,
                    self.max_z,
                ),
                _ => return Err(LookupError("invalid fixed axis index".to_string())),
            };

        if fixed_val < f_min || fixed_val > f_max {
            return Err(LookupError(format!(
                "slice {}={} is outside [{}, {}]",
                f_name,
                rat_to_string(fixed_val),
                rat_to_string(f_min),
                rat_to_string(f_max)
            )));
        }

        let mut hs_rules: Vec<(String, Vec<HalfSpace2DBr>)> = Vec::with_capacity(self.rules.len());
        for rule in &self.rules {
            let mut active = Vec::new();
            let mut impossible = false;
            for cl in &rule.clauses {
                let cu = cl.coeffs[u_idx];
                let cv = cl.coeffs[v_idx];
                let cf = cl.coeffs[fixed_idx];
                let rhs_eff = cl.rhs.checked_sub(cf.checked_mul(fixed_val)?)?;

                if cu.is_zero() && cv.is_zero() {
                    let holds = if cl.strict {
                        Rat::ZERO < rhs_eff
                    } else {
                        Rat::ZERO <= rhs_eff
                    };
                    if !holds {
                        impossible = true;
                        break;
                    }
                    continue;
                }
                active.push(HalfSpace2DBr {
                    a: BigRat::from_rat(cu),
                    b: BigRat::from_rat(cv),
                    c: BigRat::from_rat(rhs_eff),
                    strict: cl.strict,
                });
            }
            if !impossible {
                hs_rules.push((rule.verdict.clone(), active));
            }
        }

        let strict_regimes = partition_rect_by_rules_strict(
            u_min,
            u_max,
            v_min,
            v_max,
            &hs_rules,
            &self.default_verdict,
        )?;
        let adj_input: Vec<VerdictPolygon2D> = strict_regimes
            .iter()
            .map(|(v, pts, _)| (v.clone(), pts.clone()))
            .collect();
        let adjacencies = extract_verdict_adjacencies(&adj_input)?;
        Atlas2D::from_polygons_with_options(
            format!("{}|{}={}", self.graph_id, f_name, rat_to_string(fixed_val)),
            u_name.clone(),
            v_name.clone(),
            self.output.clone(),
            strict_regimes,
            adjacencies,
            crate::atlas::AtlasBuildOptions { build_tiles: false },
        )
    }

    pub fn slice_at_z(&self, z: Rat) -> Result<Atlas2D, LookupError> {
        self.slice_at_axis(2, z)
    }

    pub fn slice_at_x(&self, x: Rat) -> Result<Atlas2D, LookupError> {
        self.slice_at_axis(0, x)
    }

    pub fn slice_at_y(&self, y: Rat) -> Result<Atlas2D, LookupError> {
        self.slice_at_axis(1, y)
    }

    /// Exact 3D box-through-cliff reachability query over `[x_lo, x_hi] x [y_lo, y_hi] x [z_lo, z_hi]`.
    pub fn box_query3d(
        &self,
        x_lo: Rat,
        x_hi: Rat,
        y_lo: Rat,
        y_hi: Rat,
        z_lo: Rat,
        z_hi: Rat,
    ) -> Result<Cond3DBoxReport, LookupError> {
        let fast = FastSpec3D::compile(self);
        self.box_query3d_with_fast(&fast, x_lo, x_hi, y_lo, y_hi, z_lo, z_hi)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn box_query3d_with_fast(
        &self,
        fast: &FastSpec3D,
        x_lo: Rat,
        x_hi: Rat,
        y_lo: Rat,
        y_hi: Rat,
        z_lo: Rat,
        z_hi: Rat,
    ) -> Result<Cond3DBoxReport, LookupError> {
        if x_lo > x_hi || y_lo > y_hi || z_lo > z_hi {
            return Err(LookupError(format!(
                "invalid 3D box bounds: x=[{}, {}], y=[{}, {}], z=[{}, {}] (require min <= max)",
                rat_to_string(x_lo),
                rat_to_string(x_hi),
                rat_to_string(y_lo),
                rat_to_string(y_hi),
                rat_to_string(z_lo),
                rat_to_string(z_hi)
            )));
        }

        let partially_outside_domain = x_lo < self.min_x
            || x_hi > self.max_x
            || y_lo < self.min_y
            || y_hi > self.max_y
            || z_lo < self.min_z
            || z_hi > self.max_z;
        let ix0 = x_lo.max(self.min_x);
        let ix1 = x_hi.min(self.max_x);
        let iy0 = y_lo.max(self.min_y);
        let iy1 = y_hi.min(self.max_y);
        let iz0 = z_lo.max(self.min_z);
        let iz1 = z_hi.min(self.max_z);

        if ix0 > ix1 || iy0 > iy1 || iz0 > iz1 {
            return Ok(Cond3DBoxReport {
                graph_id: self.graph_id.clone(),
                status: "outsideScope".to_string(),
                invariant: false,
                escalate: true,
                fast_path_locked: false,
                partially_outside_domain: true,
                x_min: rat_to_string(x_lo),
                x_max: rat_to_string(x_hi),
                y_min: rat_to_string(y_lo),
                y_max: rat_to_string(y_hi),
                z_min: rat_to_string(z_lo),
                z_max: rat_to_string(z_hi),
                verdict: None,
                center_verdict: None,
                reachable_verdicts: Vec::new(),
                verdict_shares: BTreeMap::new(),
                box_entropy_bits: 0.0,
                crossing_rules: Vec::new(),
            });
        }

        let two = Rat::from_int(2);
        let mx = ix0.checked_add(ix1)?.checked_div(two)?;
        let my = iy0.checked_add(iy1)?.checked_div(two)?;
        let mz = iz0.checked_add(iz1)?.checked_div(two)?;
        let center_verdict = fast
            .eval_exact(self, mx, my, mz)
            .map(|(_, vi)| fast.verdicts[vi].clone());

        // Fast path: exact rational interval evaluation across priority rules
        let mut active_rules: Vec<Cond3DRule> = Vec::new();
        let mut candidate_verdicts: BTreeSet<String> = BTreeSet::new();
        let mut crossing_rules: Vec<String> = Vec::new();
        let mut folded_default = self.default_verdict.clone();
        let mut terminated_early = false;

        for (ri, (rv_idx, clauses)) in fast.rules.iter().enumerate() {
            let mut any_false = false;
            let mut all_true = true;
            for cl in clauses {
                match cl.eval_box_exact(ix0, ix1, iy0, iy1, iz0, iz1) {
                    ClauseBoxState::AlwaysFalse => {
                        any_false = true;
                        break;
                    }
                    ClauseBoxState::Mixed => {
                        all_true = false;
                    }
                    ClauseBoxState::AlwaysTrue => {}
                }
            }
            if any_false {
                continue;
            }
            let rv_name = fast.verdicts[*rv_idx].clone();
            if all_true {
                candidate_verdicts.insert(rv_name.clone());
                folded_default = rv_name;
                terminated_early = true;
                break;
            }
            candidate_verdicts.insert(rv_name);
            crossing_rules.push(self.rules[ri].id.clone());
            active_rules.push(self.rules[ri].clone());
        }
        if !terminated_early {
            candidate_verdicts.insert(folded_default.clone());
        }

        if candidate_verdicts.len() == 1 {
            let v = candidate_verdicts.into_iter().next().unwrap();
            let mut shares = BTreeMap::new();
            shares.insert(v.clone(), 1.0);
            let invariant = !partially_outside_domain;
            return Ok(Cond3DBoxReport {
                graph_id: self.graph_id.clone(),
                status: if invariant {
                    "invariant"
                } else {
                    "cliff_straddling"
                }
                .to_string(),
                invariant,
                escalate: !invariant,
                fast_path_locked: true,
                partially_outside_domain,
                x_min: rat_to_string(x_lo),
                x_max: rat_to_string(x_hi),
                y_min: rat_to_string(y_lo),
                y_max: rat_to_string(y_hi),
                z_min: rat_to_string(z_lo),
                z_max: rat_to_string(z_hi),
                verdict: if invariant { Some(v.clone()) } else { None },
                center_verdict,
                reachable_verdicts: vec![v],
                verdict_shares: shares,
                box_entropy_bits: 0.0,
                crossing_rules,
            });
        }

        // Exact sub-box resolution when interval test reports > 1 candidate verdicts
        let fx_fixed = ix0 == ix1;
        let fy_fixed = iy0 == iy1;
        let fz_fixed = iz0 == iz1;
        let fixed_count = fx_fixed as usize + fy_fixed as usize + fz_fixed as usize;

        let mut reachable_set = BTreeSet::new();
        let mut weights: BTreeMap<String, f64> = BTreeMap::new();

        match fixed_count {
            3 => {
                if let Some(ref v) = center_verdict {
                    reachable_set.insert(v.clone());
                    weights.insert(v.clone(), 1.0);
                }
            }
            2 => {
                // Restricted 1D sweep over the single free axis
                let (free_idx, lo_f, hi_f) = if !fx_fixed {
                    (0usize, ix0, ix1)
                } else if !fy_fixed {
                    (1usize, iy0, iy1)
                } else {
                    (2usize, iz0, iz1)
                };
                let sub_spec = Cond3DSpec {
                    graph_id: self.graph_id.clone(),
                    output: self.output.clone(),
                    axis_x: self.axis_x.clone(),
                    min_x: if fx_fixed { self.min_x } else { ix0 },
                    max_x: if fx_fixed { self.max_x } else { ix1 },
                    axis_y: self.axis_y.clone(),
                    min_y: if fy_fixed { self.min_y } else { iy0 },
                    max_y: if fy_fixed { self.max_y } else { iy1 },
                    axis_z: self.axis_z.clone(),
                    min_z: if fz_fixed { self.min_z } else { iz0 },
                    max_z: if fz_fixed { self.max_z } else { iz1 },
                    default_verdict: folded_default,
                    rules: active_rules,
                };
                let sub_idx = Cond3DIndex::build(sub_spec, &[])?;
                let p_rep = sub_idx.partial_1d_sweep(
                    free_idx,
                    if fx_fixed { Some(ix0) } else { None },
                    if fy_fixed { Some(iy0) } else { None },
                    if fz_fixed { Some(iz0) } else { None },
                )?;
                let span_f = (hi_f.to_f64() - lo_f.to_f64()).max(1e-300);
                for iv in p_rep.intervals_1d {
                    let a = iv.lo.max(lo_f);
                    let b = iv.hi.min(hi_f);
                    if a > b {
                        continue;
                    }
                    reachable_set.insert(iv.verdict.clone());
                    let len = (b.to_f64() - a.to_f64()).max(0.0) / span_f;
                    if len > 0.0 {
                        *weights.entry(iv.verdict).or_insert(0.0) += len;
                    }
                }
            }
            1 => {
                // Restricted 2D slice over the two free axes
                let (fixed_idx, fixed_val, u0, u1, v0, v1) = if fx_fixed {
                    (0usize, ix0, iy0, iy1, iz0, iz1)
                } else if fy_fixed {
                    (1usize, iy0, ix0, ix1, iz0, iz1)
                } else {
                    (2usize, iz0, ix0, ix1, iy0, iy1)
                };
                let sub_spec = Cond3DSpec {
                    graph_id: self.graph_id.clone(),
                    output: self.output.clone(),
                    axis_x: self.axis_x.clone(),
                    min_x: if fx_fixed { self.min_x } else { ix0 },
                    max_x: if fx_fixed { self.max_x } else { ix1 },
                    axis_y: self.axis_y.clone(),
                    min_y: if fy_fixed { self.min_y } else { iy0 },
                    max_y: if fy_fixed { self.max_y } else { iy1 },
                    axis_z: self.axis_z.clone(),
                    min_z: if fz_fixed { self.min_z } else { iz0 },
                    max_z: if fz_fixed { self.max_z } else { iz1 },
                    default_verdict: folded_default,
                    rules: active_rules,
                };
                let sub_idx = Cond3DIndex::build(sub_spec, &[])?;
                let slice = sub_idx.spec.slice_at_axis(fixed_idx, fixed_val)?;
                sub_idx.collect_slice_verdicts(&slice, fixed_idx, fixed_val, &mut reachable_set)?;
                let area2_map = slice_verdict_area2_f64(&slice, u0, u1, v0, v1);
                for (v, a2) in area2_map {
                    if a2 > 0.0 {
                        reachable_set.insert(v.clone());
                        *weights.entry(v).or_insert(0.0) += a2;
                    }
                }
            }
            _ => {
                // Full 3D sub-box: exact critical-z breakpoints + slab seam coverage + open 3-point quadratic volume
                let sub_spec = Cond3DSpec {
                    graph_id: self.graph_id.clone(),
                    output: self.output.clone(),
                    axis_x: self.axis_x.clone(),
                    min_x: ix0,
                    max_x: ix1,
                    axis_y: self.axis_y.clone(),
                    min_y: iy0,
                    max_y: iy1,
                    axis_z: self.axis_z.clone(),
                    min_z: iz0,
                    max_z: iz1,
                    default_verdict: folded_default,
                    rules: active_rules,
                };
                let sub_idx = Cond3DIndex::build(sub_spec, &[])?;
                let bps = &sub_idx.critical_z;
                let four = Rat::from_int(4);
                let three = Rat::from_int(3);

                // Check every breakpoint slice for exact lower-dimensional / strict seams
                for &zb in bps {
                    let slice = sub_idx.spec.slice_at_z(zb)?;
                    sub_idx.collect_slice_verdicts(&slice, 2, zb, &mut reachable_set)?;
                }

                // Check every slab midpoint and integrate exact 3D volume via open 3-point quadratic rule
                for pair in bps.windows(2) {
                    let za = pair[0];
                    let zb = pair[1];
                    if zb <= za {
                        continue;
                    }
                    let dz = (zb.to_f64() - za.to_f64()).max(0.0);
                    let z_mid = za.checked_add(zb)?.checked_div(two)?;
                    let z_14 = three.checked_mul(za)?.checked_add(zb)?.checked_div(four)?;
                    let z_34 = za.checked_add(three.checked_mul(zb)?)?.checked_div(four)?;

                    let sl_mid = sub_idx.spec.slice_at_z(z_mid)?;
                    sub_idx.collect_slice_verdicts(&sl_mid, 2, z_mid, &mut reachable_set)?;
                    let sl_14 = sub_idx.spec.slice_at_z(z_14)?;
                    let sl_34 = sub_idx.spec.slice_at_z(z_34)?;

                    let a_14 = slice_verdict_area2_f64(&sl_14, ix0, ix1, iy0, iy1);
                    let a_mid = slice_verdict_area2_f64(&sl_mid, ix0, ix1, iy0, iy1);
                    let a_34 = slice_verdict_area2_f64(&sl_34, ix0, ix1, iy0, iy1);
                    let mut slab_vs = BTreeSet::new();
                    slab_vs.extend(a_14.keys().cloned());
                    slab_vs.extend(a_mid.keys().cloned());
                    slab_vs.extend(a_34.keys().cloned());

                    for v in slab_vs {
                        let f14 = a_14.get(&v).copied().unwrap_or(0.0);
                        let fmid = a_mid.get(&v).copied().unwrap_or(0.0);
                        let f34 = a_34.get(&v).copied().unwrap_or(0.0);
                        let vol = ((dz / 3.0) * (2.0 * f14 - fmid + 2.0 * f34)).max(0.0);
                        if vol > 0.0 {
                            reachable_set.insert(v.clone());
                            *weights.entry(v).or_insert(0.0) += vol;
                        }
                    }
                }
            }
        }

        let total_w: f64 = weights.values().sum();
        let mut shares = BTreeMap::new();
        for v in &reachable_set {
            let s = if total_w > 0.0 {
                weights.get(v).copied().unwrap_or(0.0) / total_w
            } else {
                0.0
            };
            shares.insert(v.clone(), s.clamp(0.0, 1.0));
        }

        let reachable: Vec<String> = reachable_set.into_iter().collect();
        let invariant = reachable.len() == 1 && !partially_outside_domain;
        let ent = entropy_bits_from_shares(&shares);

        Ok(Cond3DBoxReport {
            graph_id: self.graph_id.clone(),
            status: if invariant {
                "invariant"
            } else {
                "cliff_straddling"
            }
            .to_string(),
            invariant,
            escalate: !invariant,
            fast_path_locked: false,
            partially_outside_domain,
            x_min: rat_to_string(x_lo),
            x_max: rat_to_string(x_hi),
            y_min: rat_to_string(y_lo),
            y_max: rat_to_string(y_hi),
            z_min: rat_to_string(z_lo),
            z_max: rat_to_string(z_hi),
            verdict: if invariant {
                reachable.first().cloned()
            } else {
                None
            },
            center_verdict,
            reachable_verdicts: reachable,
            verdict_shares: shares,
            box_entropy_bits: ent,
            crossing_rules,
        })
    }
}

pub fn parse_records_3d_jsonl(
    raw: &str,
    spec: &Cond3DSpec,
) -> Result<Vec<Record3DInput>, LookupError> {
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val =
            parse_json(trimmed).map_err(|e| LookupError(format!("line {}: {}", idx + 1, e)))?;
        let obj = val
            .as_obj()
            .map_err(|e| LookupError(format!("line {}: {}", idx + 1, e)))?;
        let id = obj
            .get("id")
            .ok_or_else(|| LookupError(format!("line {}: missing 'id'", idx + 1)))?
            .as_str()
            .map_err(|e| LookupError(format!("line {}: {}", idx + 1, e)))?
            .to_string();

        let extract_coord = |axis_name: &str, short_key: &str| -> Result<Rat, LookupError> {
            let v = obj
                .get(axis_name)
                .or_else(|| obj.get(short_key))
                .ok_or_else(|| {
                    LookupError(format!(
                        "line {}: missing '{}'/'{}'",
                        idx + 1,
                        axis_name,
                        short_key
                    ))
                })?;
            v.as_exact_rat()
                .map_err(|e| LookupError(format!("line {}: {}", idx + 1, e)))
        };

        let x = extract_coord(&spec.axis_x, "x")?;
        let y = extract_coord(&spec.axis_y, "y")?;
        let z = extract_coord(&spec.axis_z, "z")?;

        let mut tags = Vec::new();
        if let Some(tv) = obj.get("tags") {
            for t in tv.as_arr()? {
                tags.push(t.as_str()?.to_string());
            }
        }
        out.push(Record3DInput { id, x, y, z, tags });
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClauseBoxState {
    AlwaysTrue,
    AlwaysFalse,
    Mixed,
}

#[derive(Debug, Clone)]
pub struct FastClause3D {
    pub fast: Option<(i128, i128, i128, i128)>,
    pub norm_sq_i128: Option<i128>,
    pub strict: bool,
    pub a_f: f64,
    pub b_f: f64,
    pub d_f: f64,
    pub c_f: f64,
    pub inv_norm_f: f64,
    pub fallback: LinearClause,
}

fn lcm_u128_opt(a: u128, b: u128) -> Option<u128> {
    let g = gcd_u128(a, b);
    (a / g).checked_mul(b)
}

impl FastClause3D {
    pub fn from_linear(cl: &LinearClause) -> Self {
        let ca = cl.coeffs[0];
        let cb = cl.coeffs[1];
        let cd = cl.coeffs[2];
        let cc = cl.rhs;

        let fast = (|| {
            let l0 = lcm_u128_opt(ca.den as u128, cb.den as u128)?;
            let l1 = lcm_u128_opt(l0, cd.den as u128)?;
            let l_all = lcm_u128_opt(l1, cc.den as u128)?;
            let scale = |r: Rat| -> Option<i128> {
                I512::mul_i128(r.num, 1)
                    .scale_u128(l_all / (r.den as u128))
                    .try_to_i128()
            };
            let ai = scale(ca)?;
            let bi = scale(cb)?;
            let di = scale(cd)?;
            let ci = scale(cc)?;
            let g0 = gcd_u128(ai.unsigned_abs(), bi.unsigned_abs());
            let g1 = gcd_u128(g0, di.unsigned_abs());
            let g = gcd_u128(g1, ci.unsigned_abs()).max(1);
            let div_signed = |v: i128| -> Option<i128> {
                let q = i128::try_from(v.unsigned_abs() / g).ok()?;
                if q == 0 {
                    Some(0)
                } else if v < 0 {
                    q.checked_neg().filter(|&n| n != i128::MIN)
                } else {
                    Some(q)
                }
            };
            Some((
                div_signed(ai)?,
                div_signed(bi)?,
                div_signed(di)?,
                div_signed(ci)?,
            ))
        })();

        let norm_sq_i128 = fast.and_then(|(a, b, d, _)| {
            a.checked_mul(a)?
                .checked_add(b.checked_mul(b)?)?
                .checked_add(d.checked_mul(d)?)
        });

        let a_f = ca.to_f64();
        let b_f = cb.to_f64();
        let d_f = cd.to_f64();
        let c_f = cc.to_f64();
        let norm = (a_f * a_f + b_f * b_f + d_f * d_f).sqrt();
        let inv_norm_f = if norm > 0.0 { 1.0 / norm } else { 0.0 };

        Self {
            fast,
            norm_sq_i128,
            strict: cl.strict,
            a_f,
            b_f,
            d_f,
            c_f,
            inv_norm_f,
            fallback: cl.clone(),
        }
    }

    #[inline]
    pub fn matches_fast(&self, x: Rat, y: Rat, z: Rat) -> bool {
        if let Some((a, b, d, c)) = self.fast {
            if x.den == 1 && y.den == 1 && z.den == 1 {
                if let (Some(ax), Some(by), Some(dz)) = (
                    a.checked_mul(x.num),
                    b.checked_mul(y.num),
                    d.checked_mul(z.num),
                ) {
                    if let Some(lhs) = ax.checked_add(by).and_then(|v| v.checked_add(dz)) {
                        return if self.strict { lhs < c } else { lhs <= c };
                    }
                }
            } else if x.den == y.den && y.den == z.den {
                if let (Some(ax), Some(by), Some(dz), Some(rhs)) = (
                    a.checked_mul(x.num),
                    b.checked_mul(y.num),
                    d.checked_mul(z.num),
                    c.checked_mul(x.den),
                ) {
                    if let Some(lhs) = ax.checked_add(by).and_then(|v| v.checked_add(dz)) {
                        return if self.strict { lhs < rhs } else { lhs <= rhs };
                    }
                }
            } else if let Some(dyz) = y.den.checked_mul(z.den) {
                if let (Some(dxz), Some(dxy), Some(d_all)) = (
                    x.den.checked_mul(z.den),
                    x.den.checked_mul(y.den),
                    x.den.checked_mul(dyz),
                ) {
                    if let (Some(ax), Some(by), Some(dz), Some(rhs)) = (
                        a.checked_mul(x.num).and_then(|v| v.checked_mul(dyz)),
                        b.checked_mul(y.num).and_then(|v| v.checked_mul(dxz)),
                        d.checked_mul(z.num).and_then(|v| v.checked_mul(dxy)),
                        c.checked_mul(d_all),
                    ) {
                        if let Some(lhs) = ax.checked_add(by).and_then(|v| v.checked_add(dz)) {
                            return if self.strict { lhs < rhs } else { lhs <= rhs };
                        }
                    }
                }
            }
        }
        self.fallback.matches(&[x, y, z]).unwrap_or(false)
    }

    #[inline]
    pub fn dist_f64(&self, xf: f64, yf: f64, zf: f64) -> f64 {
        (self.a_f * xf + self.b_f * yf + self.d_f * zf - self.c_f).abs() * self.inv_norm_f
    }

    pub fn dist_sq_le_exact(&self, x: Rat, y: Rat, z: Rat, eps: Rat) -> bool {
        if let (Some((a, b, d, c)), Some(nsq)) = (self.fast, self.norm_sq_i128) {
            if x.den == 1 && y.den == 1 && z.den == 1 {
                if let (Some(ax), Some(by), Some(dz)) = (
                    a.checked_mul(x.num),
                    b.checked_mul(y.num),
                    d.checked_mul(z.num),
                ) {
                    if let Some(diff) = ax
                        .checked_add(by)
                        .and_then(|v| v.checked_add(dz))
                        .and_then(|v| v.checked_sub(c))
                    {
                        if let (Some(diff_sq), Some(eps_n_sq), Some(eps_d_sq)) = (
                            diff.checked_mul(diff),
                            eps.num.checked_mul(eps.num),
                            eps.den.checked_mul(eps.den),
                        ) {
                            if let (Some(lhs), Some(rhs)) =
                                (diff_sq.checked_mul(eps_d_sq), eps_n_sq.checked_mul(nsq))
                            {
                                return lhs <= rhs;
                            }
                        }
                    }
                }
            }
        }
        let ca = BigRat::from_rat(self.fallback.coeffs[0]);
        let cb = BigRat::from_rat(self.fallback.coeffs[1]);
        let cd = BigRat::from_rat(self.fallback.coeffs[2]);
        let cc = BigRat::from_rat(self.fallback.rhs);
        let rx = BigRat::from_rat(x);
        let ry = BigRat::from_rat(y);
        let rz = BigRat::from_rat(z);
        let diff = ca
            .mul_br(&rx)
            .add_br(&cb.mul_br(&ry))
            .add_br(&cd.mul_br(&rz))
            .sub_br(&cc);
        let norm_sq = ca
            .mul_br(&ca)
            .add_br(&cb.mul_br(&cb))
            .add_br(&cd.mul_br(&cd));
        let re = BigRat::from_rat(eps);
        let lhs = diff.mul_br(&diff);
        let rhs = re.mul_br(&re).mul_br(&norm_sq);
        lhs.cmp_br(&rhs) != Ordering::Greater
    }

    #[inline]
    pub(crate) fn eval_box_f64_conservative(
        &self,
        bx0: f64,
        bx1: f64,
        by0: f64,
        by1: f64,
        bz0: f64,
        bz1: f64,
    ) -> ClauseBoxState {
        let (a, b, d, c) = (self.a_f, self.b_f, self.d_f, self.c_f);
        let ax0 = a * bx0;
        let ax1 = a * bx1;
        let by0v = b * by0;
        let by1v = b * by1;
        let dz0 = d * bz0;
        let dz1 = d * bz1;
        let f_max = ax0.max(ax1) + by0v.max(by1v) + dz0.max(dz1) - c;
        let f_min = ax0.min(ax1) + by0v.min(by1v) + dz0.min(dz1) - c;
        let err = 64.0
            * f64::EPSILON
            * (a.abs() * bx0.abs().max(bx1.abs())
                + b.abs() * by0.abs().max(by1.abs())
                + d.abs() * bz0.abs().max(bz1.abs())
                + c.abs()
                + 1.0);
        if !f_max.is_finite() || !f_min.is_finite() || !err.is_finite() {
            return ClauseBoxState::Mixed;
        }
        if f_max + err < 0.0 {
            ClauseBoxState::AlwaysTrue
        } else if f_min - err > 0.0 {
            ClauseBoxState::AlwaysFalse
        } else {
            ClauseBoxState::Mixed
        }
    }

    #[inline]
    pub(crate) fn eval_box_exact(
        &self,
        x0: Rat,
        x1: Rat,
        y0: Rat,
        y1: Rat,
        z0: Rat,
        z1: Rat,
    ) -> ClauseBoxState {
        let c0 = self.fallback.coeffs[0];
        let c1 = self.fallback.coeffs[1];
        let c2 = self.fallback.coeffs[2];
        let (max_x, min_x) = if c0 >= Rat::ZERO { (x1, x0) } else { (x0, x1) };
        let (max_y, min_y) = if c1 >= Rat::ZERO { (y1, y0) } else { (y0, y1) };
        let (max_z, min_z) = if c2 >= Rat::ZERO { (z1, z0) } else { (z0, z1) };
        if self.matches_fast(max_x, max_y, max_z) {
            ClauseBoxState::AlwaysTrue
        } else if !self.matches_fast(min_x, min_y, min_z) {
            ClauseBoxState::AlwaysFalse
        } else {
            ClauseBoxState::Mixed
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FastSpec3D {
    pub rules: Vec<(usize, Vec<FastClause3D>)>,
    pub verdicts: Vec<String>,
    pub default_verdict_idx: usize,
}

impl FastSpec3D {
    pub fn compile(spec: &Cond3DSpec) -> Self {
        let mut v_set: BTreeSet<String> = BTreeSet::new();
        v_set.insert(spec.default_verdict.clone());
        for r in &spec.rules {
            v_set.insert(r.verdict.clone());
        }
        let verdicts: Vec<String> = v_set.into_iter().collect();
        let idx_of = |s: &str| verdicts.binary_search_by(|k| k.as_str().cmp(s)).unwrap();

        let default_verdict_idx = idx_of(&spec.default_verdict);
        let rules = spec
            .rules
            .iter()
            .map(|r| {
                let v_idx = idx_of(&r.verdict);
                let cls = r.clauses.iter().map(FastClause3D::from_linear).collect();
                (v_idx, cls)
            })
            .collect();

        Self {
            rules,
            verdicts,
            default_verdict_idx,
        }
    }

    #[inline]
    pub fn eval_exact(&self, spec: &Cond3DSpec, x: Rat, y: Rat, z: Rat) -> Option<(usize, usize)> {
        if !spec.in_domain(x, y, z) {
            return None;
        }
        for (rule_idx, (v_idx, clauses)) in self.rules.iter().enumerate() {
            if clauses.iter().all(|c| c.matches_fast(x, y, z)) {
                return Some((rule_idx, *v_idx));
            }
        }
        Some((self.rules.len(), self.default_verdict_idx))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn classify_cell_box_conservative(
        &self,
        spec: &Cond3DSpec,
        bx0: f64,
        bx1: f64,
        by0: f64,
        by1: f64,
        bz0: f64,
        bz1: f64,
    ) -> Option<usize> {
        let x0 = spec.min_x.to_f64();
        let x1 = spec.max_x.to_f64();
        let y0 = spec.min_y.to_f64();
        let y1 = spec.max_y.to_f64();
        let z0 = spec.min_z.to_f64();
        let z1 = spec.max_z.to_f64();
        let mx = 64.0 * f64::EPSILON * (x1 - x0).abs().max(x0.abs()).max(x1.abs()).max(1.0);
        let my = 64.0 * f64::EPSILON * (y1 - y0).abs().max(y0.abs()).max(y1.abs()).max(1.0);
        let mz = 64.0 * f64::EPSILON * (z1 - z0).abs().max(z0.abs()).max(z1.abs()).max(1.0);
        if bx0 <= x0 + mx
            || bx1 >= x1 - mx
            || by0 <= y0 + my
            || by1 >= y1 - my
            || bz0 <= z0 + mz
            || bz1 >= z1 - mz
        {
            return None;
        }

        let mut possible_verdict: Option<usize> = None;
        for (rv_idx, clauses) in &self.rules {
            let mut any_false = false;
            let mut all_true = true;
            for cl in clauses {
                match cl.eval_box_f64_conservative(bx0, bx1, by0, by1, bz0, bz1) {
                    ClauseBoxState::AlwaysFalse => {
                        any_false = true;
                        break;
                    }
                    ClauseBoxState::Mixed => {
                        all_true = false;
                    }
                    ClauseBoxState::AlwaysTrue => {}
                }
            }
            if any_false {
                continue;
            }
            if all_true {
                return if possible_verdict.is_none() || possible_verdict == Some(*rv_idx) {
                    Some(*rv_idx)
                } else {
                    None
                };
            }
            match possible_verdict {
                None => possible_verdict = Some(*rv_idx),
                Some(prev) if prev != *rv_idx => {
                    return None;
                }
                Some(_) => {}
            }
        }
        match possible_verdict {
            None => Some(self.default_verdict_idx),
            Some(prev) if prev == self.default_verdict_idx => Some(self.default_verdict_idx),
            Some(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
enum IdStore3D {
    Explicit(Vec<String>),
    Synthetic { prefix: &'static str, len: usize },
}

impl IdStore3D {
    #[inline]
    fn get_id(&self, idx: usize) -> String {
        match self {
            IdStore3D::Explicit(v) => v[idx].clone(),
            IdStore3D::Synthetic { prefix, len } => {
                debug_assert!(idx < *len);
                format!("{}{:06}", prefix, idx)
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CompactRecord3D {
    x: Rat,
    y: Rat,
    z: Rat,
    xf: f64,
    yf: f64,
    zf: f64,
    verdict_idx: Option<usize>,
}

#[derive(Debug, Clone)]
struct VerdictBucket3D {
    nx: usize,
    ny: usize,
    nz: usize,
    x_min_f: f64,
    x_max_f: f64,
    y_min_f: f64,
    y_max_f: f64,
    z_min_f: f64,
    z_max_f: f64,
    step_x: f64,
    step_y: f64,
    step_z: f64,
    inv_step_x: f64,
    inv_step_y: f64,
    inv_step_z: f64,
    pad_x: f64,
    pad_y: f64,
    pad_z: f64,
    cell_offsets: Vec<u32>,
    xs: Vec<f64>,
    ys: Vec<f64>,
    zs: Vec<f64>,
    rec_indices: Vec<u32>,
}

#[inline]
fn insert_sorted_slice(
    out: &mut [(f64, u32)],
    count: &mut usize,
    k: usize,
    kth_sq: &mut f64,
    dsq: f64,
    rec_idx: u32,
) {
    if *count < k || dsq < *kth_sq || (dsq == *kth_sq && rec_idx < out[k - 1].1) {
        let mut pos = *count;
        while pos > 0 {
            let prev = out[pos - 1];
            if dsq < prev.0 || (dsq == prev.0 && rec_idx < prev.1) {
                pos -= 1;
            } else {
                break;
            }
        }
        if *count < k {
            out.copy_within(pos..*count, pos + 1);
            out[pos] = (dsq, rec_idx);
            *count += 1;
        } else if pos < k {
            out.copy_within(pos..(k - 1), pos + 1);
            out[pos] = (dsq, rec_idx);
        }
        if *count == k {
            *kth_sq = out[k - 1].0;
        }
    }
}

impl VerdictBucket3D {
    fn build(rec_indices: Vec<u32>, records: &[CompactRecord3D]) -> Self {
        let len = rec_indices.len();
        if len == 0 {
            return Self {
                nx: 1,
                ny: 1,
                nz: 1,
                x_min_f: 0.0,
                x_max_f: 0.0,
                y_min_f: 0.0,
                y_max_f: 0.0,
                z_min_f: 0.0,
                z_max_f: 0.0,
                step_x: 0.0,
                step_y: 0.0,
                step_z: 0.0,
                inv_step_x: 0.0,
                inv_step_y: 0.0,
                inv_step_z: 0.0,
                pad_x: 0.0,
                pad_y: 0.0,
                pad_z: 0.0,
                cell_offsets: vec![0, 0],
                xs: Vec::new(),
                ys: Vec::new(),
                zs: Vec::new(),
                rec_indices: Vec::new(),
            };
        }

        let mut x0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        let mut y0 = f64::INFINITY;
        let mut y1 = f64::NEG_INFINITY;
        let mut z0 = f64::INFINITY;
        let mut z1 = f64::NEG_INFINITY;
        for &ri in &rec_indices {
            let r = &records[ri as usize];
            x0 = x0.min(r.xf);
            x1 = x1.max(r.xf);
            y0 = y0.min(r.yf);
            y1 = y1.max(r.yf);
            z0 = z0.min(r.zf);
            z1 = z1.max(r.zf);
        }

        let x_span_f = (x1 - x0).max(0.0);
        let y_span_f = (y1 - y0).max(0.0);
        let z_span_f = (z1 - z0).max(0.0);
        let (nx, ny, nz) = if len <= RARE_BUCKET_FLAT_THRESHOLD {
            (1, 1, 1)
        } else {
            let dims = allocate_anisotropic_grid(
                (len as f64) / 4.0,
                &[x_span_f, y_span_f, z_span_f],
                262_144,
                512,
            );
            (dims[0], dims[1], dims[2])
        };

        let step_x = x_span_f / (nx as f64);
        let step_y = y_span_f / (ny as f64);
        let step_z = z_span_f / (nz as f64);
        let inv_step_x = if step_x > 0.0 { 1.0 / step_x } else { 0.0 };
        let inv_step_y = if step_y > 0.0 { 1.0 / step_y } else { 0.0 };
        let inv_step_z = if step_z > 0.0 { 1.0 / step_z } else { 0.0 };

        let x_abs_max = x0.abs().max(x1.abs()).max(x_span_f);
        let y_abs_max = y0.abs().max(y1.abs()).max(y_span_f);
        let z_abs_max = z0.abs().max(z1.abs()).max(z_span_f);
        let mut pad_x = 16.0 * f64::EPSILON * x_abs_max;
        let mut pad_y = 16.0 * f64::EPSILON * y_abs_max;
        let mut pad_z = 16.0 * f64::EPSILON * z_abs_max;

        let n_cells = nx * ny * nz;
        let mut counts = vec![0u32; n_cells];
        for &ri in &rec_indices {
            let r = &records[ri as usize];
            let cx = clamp_bin_f64(r.xf, x0, inv_step_x, nx);
            let cy = clamp_bin_f64(r.yf, y0, inv_step_y, ny);
            let cz = clamp_bin_f64(r.zf, z0, inv_step_z, nz);
            counts[(cz * ny + cy) * nx + cx] += 1;
        }

        let mut cell_offsets = Vec::with_capacity(n_cells + 1);
        let mut cursors = Vec::with_capacity(n_cells);
        let mut total = 0u32;
        cell_offsets.push(0);
        for &c in &counts {
            cursors.push(total);
            total += c;
            cell_offsets.push(total);
        }

        let mut xs = vec![0.0f64; len];
        let mut ys = vec![0.0f64; len];
        let mut zs = vec![0.0f64; len];
        let mut cell_rec_indices = vec![0u32; len];
        for &ri in &rec_indices {
            let r = &records[ri as usize];
            let cx = clamp_bin_f64(r.xf, x0, inv_step_x, nx);
            let cy = clamp_bin_f64(r.yf, y0, inv_step_y, ny);
            let cz = clamp_bin_f64(r.zf, z0, inv_step_z, nz);

            let check_slip = |coord: f64,
                              c_idx: usize,
                              c_n: usize,
                              min_f: f64,
                              max_f: f64,
                              step: f64,
                              abs_m: f64,
                              pad: &mut f64| {
                let (c_lo, c_hi) = cell_bounds_f64(c_idx, c_n, min_f, max_f, step);
                let slip = (c_lo - coord).max(coord - c_hi);
                if slip > 0.0 && slip * 1.125 >= *pad {
                    *pad = slip * 1.125 + 8.0 * f64::EPSILON * abs_m;
                }
            };
            check_slip(r.xf, cx, nx, x0, x1, step_x, x_abs_max, &mut pad_x);
            check_slip(r.yf, cy, ny, y0, y1, step_y, y_abs_max, &mut pad_y);
            check_slip(r.zf, cz, nz, z0, z1, step_z, z_abs_max, &mut pad_z);

            let flat = (cz * ny + cy) * nx + cx;
            let dst = cursors[flat] as usize;
            cursors[flat] += 1;
            xs[dst] = r.xf;
            ys[dst] = r.yf;
            zs[dst] = r.zf;
            cell_rec_indices[dst] = ri;
        }

        Self {
            nx,
            ny,
            nz,
            x_min_f: x0,
            x_max_f: x1,
            y_min_f: y0,
            y_max_f: y1,
            z_min_f: z0,
            z_max_f: z1,
            step_x,
            step_y,
            step_z,
            inv_step_x,
            inv_step_y,
            inv_step_z,
            pad_x,
            pad_y,
            pad_z,
            cell_offsets,
            xs,
            ys,
            zs,
            rec_indices: cell_rec_indices,
        }
    }

    #[inline]
    fn cell_min_dist_sq(&self, qx: f64, qy: f64, qz: f64, cx: usize, cy: usize, cz: usize) -> f64 {
        axis_gap_sq_f64(
            qx,
            cx,
            self.nx,
            self.x_min_f,
            self.x_max_f,
            self.step_x,
            self.pad_x,
        ) + axis_gap_sq_f64(
            qy,
            cy,
            self.ny,
            self.y_min_f,
            self.y_max_f,
            self.step_y,
            self.pad_y,
        ) + axis_gap_sq_f64(
            qz,
            cz,
            self.nz,
            self.z_min_f,
            self.z_max_f,
            self.step_z,
            self.pad_z,
        )
    }

    fn knn_raw(&self, qx: f64, qy: f64, qz: f64, k: usize, out: &mut [(f64, u32)]) -> usize {
        let target_k = k.min(out.len());
        if target_k == 0 || self.rec_indices.is_empty() {
            return 0;
        }

        let (nx, ny, nz) = (self.nx, self.ny, self.nz);
        let mut count = 0usize;
        let mut kth_sq = f64::INFINITY;

        if nx == 1 && ny == 1 && nz == 1 {
            let xs = &self.xs;
            let ys = &self.ys;
            let zs = &self.zs;
            let recs = &self.rec_indices;
            for i in 0..xs.len() {
                let dx = xs[i] - qx;
                let dy = ys[i] - qy;
                let dz = zs[i] - qz;
                let dsq = dx * dx + dy * dy + dz * dz;
                insert_sorted_slice(out, &mut count, target_k, &mut kth_sq, dsq, recs[i]);
            }
            return count;
        }

        let qcx = clamp_bin_f64(qx, self.x_min_f, self.inv_step_x, nx);
        let qcy = clamp_bin_f64(qy, self.y_min_f, self.inv_step_y, ny);
        let qcz = clamp_bin_f64(qz, self.z_min_f, self.inv_step_z, nz);

        let scan_cell = |cx: usize,
                         cy: usize,
                         cz: usize,
                         out: &mut [(f64, u32)],
                         count: &mut usize,
                         kth_sq: &mut f64| {
            if *count >= target_k && self.cell_min_dist_sq(qx, qy, qz, cx, cy, cz) > *kth_sq {
                return;
            }
            let flat = (cz * ny + cy) * nx + cx;
            let start = self.cell_offsets[flat] as usize;
            let end = self.cell_offsets[flat + 1] as usize;
            let xs = &self.xs[start..end];
            let ys = &self.ys[start..end];
            let zs = &self.zs[start..end];
            let recs = &self.rec_indices[start..end];
            for i in 0..xs.len() {
                let dx = xs[i] - qx;
                let dy = ys[i] - qy;
                let dz = zs[i] - qz;
                let dsq = dx * dx + dy * dy + dz * dz;
                insert_sorted_slice(out, count, target_k, kth_sq, dsq, recs[i]);
            }
        };

        scan_cell(qcx, qcy, qcz, out, &mut count, &mut kth_sq);

        let mut bx0 = qcx;
        let mut bx1 = qcx;
        let mut by0 = qcy;
        let mut by1 = qcy;
        let mut bz0 = qcz;
        let mut bz1 = qcz;

        loop {
            let mut best_face: u8 = 0;
            let mut best_lb = f64::INFINITY;
            if bx0 > 0 {
                let d = axis_gap_sq_f64(
                    qx,
                    bx0 - 1,
                    nx,
                    self.x_min_f,
                    self.x_max_f,
                    self.step_x,
                    self.pad_x,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 1;
                }
            }
            if bx1 + 1 < nx {
                let d = axis_gap_sq_f64(
                    qx,
                    bx1 + 1,
                    nx,
                    self.x_min_f,
                    self.x_max_f,
                    self.step_x,
                    self.pad_x,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 2;
                }
            }
            if by0 > 0 {
                let d = axis_gap_sq_f64(
                    qy,
                    by0 - 1,
                    ny,
                    self.y_min_f,
                    self.y_max_f,
                    self.step_y,
                    self.pad_y,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 3;
                }
            }
            if by1 + 1 < ny {
                let d = axis_gap_sq_f64(
                    qy,
                    by1 + 1,
                    ny,
                    self.y_min_f,
                    self.y_max_f,
                    self.step_y,
                    self.pad_y,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 4;
                }
            }
            if bz0 > 0 {
                let d = axis_gap_sq_f64(
                    qz,
                    bz0 - 1,
                    nz,
                    self.z_min_f,
                    self.z_max_f,
                    self.step_z,
                    self.pad_z,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 5;
                }
            }
            if bz1 + 1 < nz {
                let d = axis_gap_sq_f64(
                    qz,
                    bz1 + 1,
                    nz,
                    self.z_min_f,
                    self.z_max_f,
                    self.step_z,
                    self.pad_z,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 6;
                }
            }

            if best_face == 0 || (count >= target_k && best_lb > kth_sq) {
                break;
            }
            match best_face {
                1 => {
                    bx0 -= 1;
                    for cz in bz0..=bz1 {
                        for cy in by0..=by1 {
                            scan_cell(bx0, cy, cz, out, &mut count, &mut kth_sq);
                        }
                    }
                }
                2 => {
                    bx1 += 1;
                    for cz in bz0..=bz1 {
                        for cy in by0..=by1 {
                            scan_cell(bx1, cy, cz, out, &mut count, &mut kth_sq);
                        }
                    }
                }
                3 => {
                    by0 -= 1;
                    for cz in bz0..=bz1 {
                        for cx in bx0..=bx1 {
                            scan_cell(cx, by0, cz, out, &mut count, &mut kth_sq);
                        }
                    }
                }
                4 => {
                    by1 += 1;
                    for cz in bz0..=bz1 {
                        for cx in bx0..=bx1 {
                            scan_cell(cx, by1, cz, out, &mut count, &mut kth_sq);
                        }
                    }
                }
                5 => {
                    bz0 -= 1;
                    for cy in by0..=by1 {
                        for cx in bx0..=bx1 {
                            scan_cell(cx, cy, bz0, out, &mut count, &mut kth_sq);
                        }
                    }
                }
                _ => {
                    bz1 += 1;
                    for cy in by0..=by1 {
                        for cx in bx0..=bx1 {
                            scan_cell(cx, cy, bz1, out, &mut count, &mut kth_sq);
                        }
                    }
                }
            }
        }

        count
    }
}

#[derive(Debug, Clone)]
pub struct Cond3DIndex {
    pub spec: Cond3DSpec,
    pub critical_z: Vec<Rat>,
    pub verdicts: Vec<String>,
    fast_spec: FastSpec3D,
    ids: IdStore3D,
    tags: Vec<Vec<String>>,
    tag_postings: HashMap<String, Vec<u32>>,
    records: Vec<CompactRecord3D>,
    buckets: Vec<VerdictBucket3D>,
    outside_indices: Vec<u32>,
    in_domain_records: usize,
    outside_scope_records: usize,
}

#[derive(Debug, Clone)]
pub struct Cond3DPolicyUpdateReport {
    pub old_graph_id: String,
    pub new_graph_id: String,
    pub n_records: usize,
    pub cells_total: usize,
    pub cells_skipped_locked: usize,
    pub records_skipped_locked: usize,
    pub records_reclassified: usize,
    pub records_flipped: usize,
    pub buckets_total: usize,
    pub buckets_reused: usize,
    pub buckets_rebuilt: usize,
    pub elapsed_us: f64,
}

impl Cond3DPolicyUpdateReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_policy_update".to_string()),
        );
        m.insert(
            "old_graph_id".to_string(),
            JsonValue::Str(self.old_graph_id.clone()),
        );
        m.insert(
            "new_graph_id".to_string(),
            JsonValue::Str(self.new_graph_id.clone()),
        );
        m.insert(
            "n_records".to_string(),
            JsonValue::Int(self.n_records as i128),
        );
        m.insert(
            "cells_total".to_string(),
            JsonValue::Int(self.cells_total as i128),
        );
        m.insert(
            "cells_skipped_locked".to_string(),
            JsonValue::Int(self.cells_skipped_locked as i128),
        );
        m.insert(
            "records_skipped_locked".to_string(),
            JsonValue::Int(self.records_skipped_locked as i128),
        );
        m.insert(
            "records_reclassified".to_string(),
            JsonValue::Int(self.records_reclassified as i128),
        );
        m.insert(
            "records_flipped".to_string(),
            JsonValue::Int(self.records_flipped as i128),
        );
        m.insert(
            "buckets_total".to_string(),
            JsonValue::Int(self.buckets_total as i128),
        );
        m.insert(
            "buckets_reused".to_string(),
            JsonValue::Int(self.buckets_reused as i128),
        );
        m.insert(
            "buckets_rebuilt".to_string(),
            JsonValue::Int(self.buckets_rebuilt as i128),
        );
        m.insert(
            "elapsed_us".to_string(),
            JsonValue::RawFloat(format!("{:.4}", self.elapsed_us)),
        );
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct Cond3DBenchReport {
    pub graph_id: String,
    pub n_records: usize,
    pub n_queries: usize,
    pub critical_z_count: usize,
    pub build_ms: f64,
    pub locate_avg_us: f64,
    pub knn5_raw_avg_us: f64,
    pub partial_avg_us: f64,
    pub partial_early_exit_rate: f64,
    pub cliff_violations: usize,
}

impl Cond3DBenchReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_bench".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert(
            "n_records".to_string(),
            JsonValue::Int(self.n_records as i128),
        );
        m.insert(
            "n_queries".to_string(),
            JsonValue::Int(self.n_queries as i128),
        );
        m.insert(
            "critical_z_count".to_string(),
            JsonValue::Int(self.critical_z_count as i128),
        );
        m.insert(
            "build_ms".to_string(),
            JsonValue::RawFloat(format!("{:.4}", self.build_ms)),
        );
        m.insert(
            "locate_avg_us".to_string(),
            JsonValue::RawFloat(format!("{:.4}", self.locate_avg_us)),
        );
        m.insert(
            "knn5_raw_avg_us".to_string(),
            JsonValue::RawFloat(format!("{:.4}", self.knn5_raw_avg_us)),
        );
        m.insert(
            "partial_avg_us".to_string(),
            JsonValue::RawFloat(format!("{:.4}", self.partial_avg_us)),
        );
        m.insert(
            "partial_early_exit_rate".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.partial_early_exit_rate)),
        );
        m.insert(
            "cliff_violations".to_string(),
            JsonValue::Int(self.cliff_violations as i128),
        );
        JsonValue::Object(m)
    }
}

impl Cond3DIndex {
    pub fn build(spec: Cond3DSpec, inputs: &[Record3DInput]) -> Result<Self, LookupError> {
        let critical_z = spec.critical_z_breakpoints()?;
        let fast_spec = FastSpec3D::compile(&spec);
        let n_verdicts = fast_spec.verdicts.len();
        let mut records = Vec::with_capacity(inputs.len());
        let mut explicit_ids = Vec::with_capacity(inputs.len());
        let mut tags = Vec::with_capacity(inputs.len());
        let mut tag_postings: HashMap<String, Vec<u32>> = HashMap::new();
        let mut bucket_lists: Vec<Vec<u32>> = vec![Vec::new(); n_verdicts];
        let mut outside_indices = Vec::new();
        let mut in_domain = 0usize;
        let mut outside = 0usize;

        for (idx, rec) in inputs.iter().enumerate() {
            let v_opt = fast_spec
                .eval_exact(&spec, rec.x, rec.y, rec.z)
                .map(|(_, vi)| vi);
            if let Some(v_idx) = v_opt {
                bucket_lists[v_idx].push(idx as u32);
                in_domain += 1;
            } else {
                outside_indices.push(idx as u32);
                outside += 1;
            }
            for t in &rec.tags {
                tag_postings.entry(t.clone()).or_default().push(idx as u32);
            }
            explicit_ids.push(rec.id.clone());
            tags.push(rec.tags.clone());
            records.push(CompactRecord3D {
                x: rec.x,
                y: rec.y,
                z: rec.z,
                xf: rec.x.to_f64(),
                yf: rec.y.to_f64(),
                zf: rec.z.to_f64(),
                verdict_idx: v_opt,
            });
        }
        for list in tag_postings.values_mut() {
            list.sort_unstable();
            list.dedup();
        }

        let buckets = bucket_lists
            .into_iter()
            .map(|list| VerdictBucket3D::build(list, &records))
            .collect();

        Ok(Self {
            verdicts: fast_spec.verdicts.clone(),
            spec,
            critical_z,
            fast_spec,
            ids: IdStore3D::Explicit(explicit_ids),
            tags,
            tag_postings,
            records,
            buckets,
            outside_indices,
            in_domain_records: in_domain,
            outside_scope_records: outside,
        })
    }

    /// Build a zero-overhead `Cond3DIndex` directly from exact `(x, y, z)` coordinates (synthetic IDs).
    pub fn build_from_coords(
        spec: Cond3DSpec,
        coords: &[(Rat, Rat, Rat)],
    ) -> Result<Self, LookupError> {
        let critical_z = spec.critical_z_breakpoints()?;
        let fast_spec = FastSpec3D::compile(&spec);
        let n_verdicts = fast_spec.verdicts.len();
        let mut records = Vec::with_capacity(coords.len());
        let mut bucket_lists: Vec<Vec<u32>> = vec![Vec::new(); n_verdicts];
        let mut outside_indices = Vec::new();
        let mut in_domain = 0usize;
        let mut outside = 0usize;

        for (idx, &(x, y, z)) in coords.iter().enumerate() {
            let v_opt = fast_spec.eval_exact(&spec, x, y, z).map(|(_, vi)| vi);
            if let Some(v_idx) = v_opt {
                bucket_lists[v_idx].push(idx as u32);
                in_domain += 1;
            } else {
                outside_indices.push(idx as u32);
                outside += 1;
            }
            records.push(CompactRecord3D {
                x,
                y,
                z,
                xf: x.to_f64(),
                yf: y.to_f64(),
                zf: z.to_f64(),
                verdict_idx: v_opt,
            });
        }

        let buckets = bucket_lists
            .into_iter()
            .map(|list| VerdictBucket3D::build(list, &records))
            .collect();

        Ok(Self {
            verdicts: fast_spec.verdicts.clone(),
            spec,
            critical_z,
            fast_spec,
            ids: IdStore3D::Synthetic {
                prefix: "rec_",
                len: coords.len(),
            },
            tags: Vec::new(),
            tag_postings: HashMap::new(),
            records,
            buckets,
            outside_indices,
            in_domain_records: in_domain,
            outside_scope_records: outside,
        })
    }

    pub fn in_domain_count(&self) -> usize {
        self.in_domain_records
    }

    pub fn outside_scope_count(&self) -> usize {
        self.outside_scope_records
    }

    /// Incrementally update this index to `new_spec` using conservative CSR cell-box locking
    /// so untouched cells and buckets avoid reclassification and spatial rebuilds.
    /// Fails closed before mutating `self` if axes mismatch or breakpoint computation fails.
    pub fn update_spec(
        &mut self,
        new_spec: Cond3DSpec,
    ) -> Result<Cond3DPolicyUpdateReport, LookupError> {
        #[cfg(not(target_arch = "wasm32"))]
        let t0 = Instant::now();
        if new_spec.axis_x != self.spec.axis_x
            || new_spec.axis_y != self.spec.axis_y
            || new_spec.axis_z != self.spec.axis_z
        {
            return Err(LookupError(format!(
                "cond3d update_spec axis mismatch: old=({}, {}, {}) new=({}, {}, {})",
                self.spec.axis_x,
                self.spec.axis_y,
                self.spec.axis_z,
                new_spec.axis_x,
                new_spec.axis_y,
                new_spec.axis_z
            )));
        }
        let new_critical_z = new_spec.critical_z_breakpoints()?;
        let new_fast = FastSpec3D::compile(&new_spec);
        let old_graph_id = self.spec.graph_id.clone();
        let new_graph_id = new_spec.graph_id.clone();
        let n_old = self.verdicts.len();
        let n_new = new_fast.verdicts.len();

        let old_to_new: Vec<Option<usize>> = self
            .verdicts
            .iter()
            .map(|v| {
                new_fast
                    .verdicts
                    .binary_search_by(|k| k.as_str().cmp(v))
                    .ok()
            })
            .collect();
        let new_to_old: Vec<Option<usize>> = new_fast
            .verdicts
            .iter()
            .map(|v| self.verdicts.binary_search_by(|k| k.as_str().cmp(v)).ok())
            .collect();

        let mut cells_total = 0usize;
        let mut cells_skipped_locked = 0usize;
        let mut records_skipped_locked = 0usize;
        let mut records_reclassified = 0usize;
        let mut records_flipped = 0usize;
        let mut bucket_dirty = vec![false; n_new];
        let mut incoming: Vec<Vec<u32>> = vec![Vec::new(); n_new];
        let mut new_outside_indices: Vec<u32> = Vec::new();
        let mut moved = vec![false; self.records.len()];

        for (ov, bucket) in self.buckets.iter().enumerate() {
            let mapped_ov = old_to_new[ov];
            if bucket.rec_indices.is_empty() {
                continue;
            }
            if mapped_ov.is_none() {
                // Old verdict vanished from new_spec; every record in this bucket must flip.
                for cz in 0..bucket.nz {
                    for cy in 0..bucket.ny {
                        for cx in 0..bucket.nx {
                            let flat = (cz * bucket.ny + cy) * bucket.nx + cx;
                            let start = bucket.cell_offsets[flat] as usize;
                            let end = bucket.cell_offsets[flat + 1] as usize;
                            if start == end {
                                continue;
                            }
                            cells_total += 1;
                            let (x0, x1) = cell_bounds_f64(
                                cx,
                                bucket.nx,
                                bucket.x_min_f,
                                bucket.x_max_f,
                                bucket.step_x,
                            );
                            let (y0, y1) = cell_bounds_f64(
                                cy,
                                bucket.ny,
                                bucket.y_min_f,
                                bucket.y_max_f,
                                bucket.step_y,
                            );
                            let (z0, z1) = cell_bounds_f64(
                                cz,
                                bucket.nz,
                                bucket.z_min_f,
                                bucket.z_max_f,
                                bucket.step_z,
                            );
                            if let Some(locked_nv) = new_fast.classify_cell_box_conservative(
                                &new_spec,
                                x0 - bucket.pad_x,
                                x1 + bucket.pad_x,
                                y0 - bucket.pad_y,
                                y1 + bucket.pad_y,
                                z0 - bucket.pad_z,
                                z1 + bucket.pad_z,
                            ) {
                                cells_skipped_locked += 1;
                                records_skipped_locked += end - start;
                                records_flipped += end - start;
                                bucket_dirty[locked_nv] = true;
                                for &ri in &bucket.rec_indices[start..end] {
                                    moved[ri as usize] = true;
                                    self.records[ri as usize].verdict_idx = Some(locked_nv);
                                    incoming[locked_nv].push(ri);
                                }
                            } else {
                                for &ri in &bucket.rec_indices[start..end] {
                                    moved[ri as usize] = true;
                                    records_reclassified += 1;
                                    records_flipped += 1;
                                    let rec = &mut self.records[ri as usize];
                                    let nv_opt = new_fast
                                        .eval_exact(&new_spec, rec.x, rec.y, rec.z)
                                        .map(|(_, vi)| vi);
                                    rec.verdict_idx = nv_opt;
                                    match nv_opt {
                                        Some(nv) => {
                                            bucket_dirty[nv] = true;
                                            incoming[nv].push(ri);
                                        }
                                        None => new_outside_indices.push(ri),
                                    }
                                }
                            }
                        }
                    }
                }
                continue;
            }

            let same_nv = mapped_ov.unwrap();
            for cz in 0..bucket.nz {
                for cy in 0..bucket.ny {
                    for cx in 0..bucket.nx {
                        let flat = (cz * bucket.ny + cy) * bucket.nx + cx;
                        let start = bucket.cell_offsets[flat] as usize;
                        let end = bucket.cell_offsets[flat + 1] as usize;
                        if start == end {
                            continue;
                        }
                        cells_total += 1;
                        let (x0, x1) = cell_bounds_f64(
                            cx,
                            bucket.nx,
                            bucket.x_min_f,
                            bucket.x_max_f,
                            bucket.step_x,
                        );
                        let (y0, y1) = cell_bounds_f64(
                            cy,
                            bucket.ny,
                            bucket.y_min_f,
                            bucket.y_max_f,
                            bucket.step_y,
                        );
                        let (z0, z1) = cell_bounds_f64(
                            cz,
                            bucket.nz,
                            bucket.z_min_f,
                            bucket.z_max_f,
                            bucket.step_z,
                        );
                        if let Some(locked_nv) = new_fast.classify_cell_box_conservative(
                            &new_spec,
                            x0 - bucket.pad_x,
                            x1 + bucket.pad_x,
                            y0 - bucket.pad_y,
                            y1 + bucket.pad_y,
                            z0 - bucket.pad_z,
                            z1 + bucket.pad_z,
                        ) {
                            cells_skipped_locked += 1;
                            records_skipped_locked += end - start;
                            if locked_nv != same_nv {
                                records_flipped += end - start;
                                bucket_dirty[same_nv] = true;
                                bucket_dirty[locked_nv] = true;
                                for &ri in &bucket.rec_indices[start..end] {
                                    moved[ri as usize] = true;
                                    self.records[ri as usize].verdict_idx = Some(locked_nv);
                                    incoming[locked_nv].push(ri);
                                }
                            }
                        } else {
                            for &ri in &bucket.rec_indices[start..end] {
                                records_reclassified += 1;
                                let rec = &mut self.records[ri as usize];
                                let nv_opt = new_fast
                                    .eval_exact(&new_spec, rec.x, rec.y, rec.z)
                                    .map(|(_, vi)| vi);
                                if nv_opt != Some(same_nv) {
                                    moved[ri as usize] = true;
                                    records_flipped += 1;
                                    bucket_dirty[same_nv] = true;
                                    rec.verdict_idx = nv_opt;
                                    match nv_opt {
                                        Some(nv) => {
                                            bucket_dirty[nv] = true;
                                            incoming[nv].push(ri);
                                        }
                                        None => new_outside_indices.push(ri),
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Re-evaluate previously outside-domain records in case the new domain expanded.
        for &ri in &self.outside_indices {
            records_reclassified += 1;
            let rec = &mut self.records[ri as usize];
            let nv_opt = new_fast
                .eval_exact(&new_spec, rec.x, rec.y, rec.z)
                .map(|(_, vi)| vi);
            rec.verdict_idx = nv_opt;
            match nv_opt {
                Some(nv) => {
                    records_flipped += 1;
                    bucket_dirty[nv] = true;
                    incoming[nv].push(ri);
                }
                None => new_outside_indices.push(ri),
            }
        }

        let mut old_buckets = std::mem::take(&mut self.buckets);
        let mut new_buckets: Vec<VerdictBucket3D> = Vec::with_capacity(n_new);
        let mut buckets_reused = 0usize;
        let mut buckets_rebuilt = 0usize;
        let mut old_slots: Vec<Option<VerdictBucket3D>> = old_buckets.drain(..).map(Some).collect();
        debug_assert_eq!(old_slots.len(), n_old);

        for (nv, &ov_opt) in new_to_old.iter().enumerate() {
            if !bucket_dirty[nv] {
                if let Some(ov) = ov_opt {
                    let reused = old_slots[ov].take().unwrap();
                    if ov != nv {
                        for &ri in &reused.rec_indices {
                            self.records[ri as usize].verdict_idx = Some(nv);
                        }
                    }
                    new_buckets.push(reused);
                    buckets_reused += 1;
                    continue;
                }
            }
            buckets_rebuilt += 1;
            let mut list = std::mem::take(&mut incoming[nv]);
            if let Some(ov) = ov_opt {
                if let Some(old_b) = old_slots[ov].take() {
                    for ri in old_b.rec_indices {
                        if !moved[ri as usize] {
                            self.records[ri as usize].verdict_idx = Some(nv);
                            list.push(ri);
                        }
                    }
                }
            }
            list.sort_unstable();
            new_buckets.push(VerdictBucket3D::build(list, &self.records));
        }

        let outside_count = new_outside_indices.len();
        let in_domain_count = self.records.len() - outside_count;
        self.verdicts = new_fast.verdicts.clone();
        self.spec = new_spec;
        self.critical_z = new_critical_z;
        self.fast_spec = new_fast;
        self.buckets = new_buckets;
        self.outside_indices = new_outside_indices;
        self.outside_scope_records = outside_count;
        self.in_domain_records = in_domain_count;

        #[cfg(not(target_arch = "wasm32"))]
        let elapsed_us = t0.elapsed().as_secs_f64() * 1e6;
        #[cfg(target_arch = "wasm32")]
        let elapsed_us = 0.0;

        Ok(Cond3DPolicyUpdateReport {
            old_graph_id,
            new_graph_id,
            n_records: self.records.len(),
            cells_total,
            cells_skipped_locked,
            records_skipped_locked,
            records_reclassified,
            records_flipped,
            buckets_total: n_new,
            buckets_reused,
            buckets_rebuilt,
            elapsed_us,
        })
    }

    #[inline]
    pub fn eval_fast_exact(&self, x: Rat, y: Rat, z: Rat) -> Option<(usize, usize)> {
        self.fast_spec.eval_exact(&self.spec, x, y, z)
    }

    /// Exact 3D box-through-cliff reachability query reusing this index's compiled `FastSpec3D`.
    pub fn box_query3d(
        &self,
        x_lo: Rat,
        x_hi: Rat,
        y_lo: Rat,
        y_hi: Rat,
        z_lo: Rat,
        z_hi: Rat,
    ) -> Result<Cond3DBoxReport, LookupError> {
        self.spec
            .box_query3d_with_fast(&self.fast_spec, x_lo, x_hi, y_lo, y_hi, z_lo, z_hi)
    }

    /// Zero-allocation exact verdict classification + 3D CSR `k`-NN returning `Some((verdict_idx, count))`.
    #[inline]
    pub fn locate3d_knn_raw(
        &self,
        x: Rat,
        y: Rat,
        z: Rat,
        k: usize,
        out: &mut [(f64, u32)],
    ) -> Option<(usize, usize)> {
        let (_, v_idx) = self.fast_spec.eval_exact(&self.spec, x, y, z)?;
        let count = if k > 0 && !out.is_empty() {
            self.buckets[v_idx].knn_raw(x.to_f64(), y.to_f64(), z.to_f64(), k, out)
        } else {
            0
        };
        Some((v_idx, count))
    }

    pub fn locate3d(
        &self,
        x: Rat,
        y: Rat,
        z: Rat,
        k: usize,
    ) -> Result<Cond3DLocateReport, LookupError> {
        self.locate3d_filtered(x, y, z, k, None)
    }

    pub fn locate3d_filtered(
        &self,
        x: Rat,
        y: Rat,
        z: Rat,
        k: usize,
        tag_filter: Option<&str>,
    ) -> Result<Cond3DLocateReport, LookupError> {
        let Some((rule_idx, v_idx)) = self.fast_spec.eval_exact(&self.spec, x, y, z) else {
            return Ok(Cond3DLocateReport {
                graph_id: self.spec.graph_id.clone(),
                status: "outsideScope".to_string(),
                x,
                y,
                z,
                verdict: None,
                rule_idx: None,
                z_slab_index: None,
                z_slab_min: None,
                z_slab_max: None,
                slice_regime_id: None,
                slice_cliff_dist: None,
                slice_nearest_verdict: None,
                cliff_violations: 0,
                neighbors: Vec::new(),
            });
        };
        let verdict = &self.verdicts[v_idx];

        let (slab_idx, slab_min, slab_max) = self
            .spec
            .z_slab_for(&self.critical_z, z)
            .ok_or_else(|| LookupError("in-domain z missed slab lookup".to_string()))?;

        let slice = self.spec.slice_at_z(z)?;
        let win = CliffBandWindow::new(&slice, Rat::ZERO);
        let ev = evaluate_point_cliff(&slice, x, y, x.to_f64(), y.to_f64(), &win);
        let slice_regime_id = ev.regime_idx;
        let strict_seam_verdict = match slice_regime_id {
            Some(ri) => {
                Some(slice.regimes[ri].verdict.as_str()).filter(|&sv| sv != verdict.as_str())
            }
            None => slice
                .regimes
                .iter()
                .find(|r| {
                    r.verdict != verdict.as_str()
                        && r.half_spaces
                            .iter()
                            .all(|hs| hs.eval_sign(x, y) != Ordering::Greater)
                })
                .map(|r| r.verdict.as_str()),
        };
        let (slice_cliff_dist, slice_nearest_verdict) = if let Some(sv) = strict_seam_verdict {
            (Some(0.0), Some(sv.to_string()))
        } else if ev.cliff_dist.is_finite() {
            (Some(ev.cliff_dist), ev.target_verdict)
        } else {
            (None, None)
        };

        let mut neighbors = Vec::new();
        if k > 0 && !self.buckets[v_idx].rec_indices.is_empty() {
            let raw = if let Some(tag) = tag_filter {
                if let Some(postings) = self.tag_postings.get(tag) {
                    let qxf = x.to_f64();
                    let qyf = y.to_f64();
                    let qzf = z.to_f64();
                    let bucket_recs = &self.buckets[v_idx].rec_indices;
                    let mut cands: Vec<(f64, u32)> = Vec::new();
                    if postings.len() <= bucket_recs.len() {
                        for &rec_idx in postings {
                            let rec = &self.records[rec_idx as usize];
                            if rec.verdict_idx == Some(v_idx) {
                                let dx = rec.xf - qxf;
                                let dy = rec.yf - qyf;
                                let dz = rec.zf - qzf;
                                cands.push((dx * dx + dy * dy + dz * dz, rec_idx));
                            }
                        }
                    } else {
                        for &rec_idx in bucket_recs {
                            if postings.binary_search(&rec_idx).is_ok() {
                                let rec = &self.records[rec_idx as usize];
                                let dx = rec.xf - qxf;
                                let dy = rec.yf - qyf;
                                let dz = rec.zf - qzf;
                                cands.push((dx * dx + dy * dy + dz * dz, rec_idx));
                            }
                        }
                    }
                    cands.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                    if cands.len() > 1
                        && cands
                            .windows(2)
                            .any(|w| (w[0].0 - w[1].0).abs() <= 1e-12 * w[1].0.max(1.0))
                    {
                        cands.sort_by(|a, b| {
                            let ra = &self.records[a.1 as usize];
                            let rb = &self.records[b.1 as usize];
                            let da_br = {
                                let bx = BigRat::from_rat(ra.x).sub_br(&BigRat::from_rat(x));
                                let by = BigRat::from_rat(ra.y).sub_br(&BigRat::from_rat(y));
                                let bz = BigRat::from_rat(ra.z).sub_br(&BigRat::from_rat(z));
                                bx.mul_br(&bx)
                                    .add_br(&by.mul_br(&by))
                                    .add_br(&bz.mul_br(&bz))
                            };
                            let db_br = {
                                let bx = BigRat::from_rat(rb.x).sub_br(&BigRat::from_rat(x));
                                let by = BigRat::from_rat(rb.y).sub_br(&BigRat::from_rat(y));
                                let bz = BigRat::from_rat(rb.z).sub_br(&BigRat::from_rat(z));
                                bx.mul_br(&bx)
                                    .add_br(&by.mul_br(&by))
                                    .add_br(&bz.mul_br(&bz))
                            };
                            da_br.cmp_br(&db_br).then_with(|| a.1.cmp(&b.1))
                        });
                    }
                    cands.truncate(k);
                    cands
                } else {
                    Vec::new()
                }
            } else {
                let k_fetch = k.saturating_add(16).min(self.records.len());
                let mut raw = vec![(0.0f64, 0u32); k_fetch];
                let written = self.buckets[v_idx].knn_raw(
                    x.to_f64(),
                    y.to_f64(),
                    z.to_f64(),
                    k_fetch,
                    &mut raw,
                );
                raw.truncate(written);
                let kth_f64 = if written >= k {
                    raw[k - 1].0
                } else {
                    f64::INFINITY
                };
                let boundary_tie = written == k_fetch
                    && (raw[k_fetch - 1].0 - kth_f64).abs() <= 1e-12 * kth_f64.max(1.0);
                if boundary_tie {
                    let qxf = x.to_f64();
                    let qyf = y.to_f64();
                    let qzf = z.to_f64();
                    raw = self
                        .records
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.verdict_idx == Some(v_idx))
                        .map(|(ri, r)| {
                            let dx = r.xf - qxf;
                            let dy = r.yf - qyf;
                            let dz = r.zf - qzf;
                            (dx * dx + dy * dy + dz * dz, ri as u32)
                        })
                        .collect();
                }
                // Verify any exact floating-point distance ties in arbitrary-precision BigRat
                if raw.len() > 1
                    && (boundary_tie
                        || raw
                            .windows(2)
                            .any(|w| (w[0].0 - w[1].0).abs() <= 1e-12 * w[1].0.max(1.0)))
                {
                    raw.sort_by(|a, b| {
                        let ra = &self.records[a.1 as usize];
                        let rb = &self.records[b.1 as usize];
                        let da_br = {
                            let bx = BigRat::from_rat(ra.x).sub_br(&BigRat::from_rat(x));
                            let by = BigRat::from_rat(ra.y).sub_br(&BigRat::from_rat(y));
                            let bz = BigRat::from_rat(ra.z).sub_br(&BigRat::from_rat(z));
                            bx.mul_br(&bx)
                                .add_br(&by.mul_br(&by))
                                .add_br(&bz.mul_br(&bz))
                        };
                        let db_br = {
                            let bx = BigRat::from_rat(rb.x).sub_br(&BigRat::from_rat(x));
                            let by = BigRat::from_rat(rb.y).sub_br(&BigRat::from_rat(y));
                            let bz = BigRat::from_rat(rb.z).sub_br(&BigRat::from_rat(z));
                            bx.mul_br(&bx)
                                .add_br(&by.mul_br(&by))
                                .add_br(&bz.mul_br(&bz))
                        };
                        da_br.cmp_br(&db_br).then_with(|| a.1.cmp(&b.1))
                    });
                }
                raw.truncate(k);
                raw
            };
            for (d2_f, rec_idx) in raw {
                let r_i = rec_idx as usize;
                let rec = &self.records[r_i];
                let r_tags = if r_i < self.tags.len() {
                    self.tags[r_i].clone()
                } else {
                    Vec::new()
                };
                neighbors.push(Cond3DNeighbor {
                    id: self.ids.get_id(r_i),
                    x: rec.x,
                    y: rec.y,
                    z: rec.z,
                    dist: d2_f.max(0.0).sqrt(),
                    verdict: self.verdicts[rec.verdict_idx.unwrap_or(v_idx)].clone(),
                    tags: r_tags,
                });
            }
        }

        Ok(Cond3DLocateReport {
            graph_id: self.spec.graph_id.clone(),
            status: "inDomain".to_string(),
            x,
            y,
            z,
            verdict: Some(verdict.clone()),
            rule_idx: Some(rule_idx),
            z_slab_index: Some(slab_idx),
            z_slab_min: Some(slab_min),
            z_slab_max: Some(slab_max),
            slice_regime_id,
            slice_cliff_dist,
            slice_nearest_verdict,
            cliff_violations: 0,
            neighbors,
        })
    }

    fn consider_cf3d_candidate(
        &self,
        q: [Rat; 3],
        target_v_idx: usize,
        cand: [Rat; 3],
        best: &mut (Option<[Rat; 3]>, f64, Option<BigRat>),
    ) {
        let Some((_, v_idx)) = self
            .fast_spec
            .eval_exact(&self.spec, cand[0], cand[1], cand[2])
        else {
            return;
        };
        if v_idx != target_v_idx {
            return;
        }
        let bx = BigRat::from_rat(cand[0]).sub_br(&BigRat::from_rat(q[0]));
        let by = BigRat::from_rat(cand[1]).sub_br(&BigRat::from_rat(q[1]));
        let bz = BigRat::from_rat(cand[2]).sub_br(&BigRat::from_rat(q[2]));
        let d2_br = bx
            .mul_br(&bx)
            .add_br(&by.mul_br(&by))
            .add_br(&bz.mul_br(&bz));
        let is_better = match &best.2 {
            None => true,
            Some(prev) => d2_br.cmp_br(prev) == Ordering::Less,
        };
        if is_better {
            let dx = cand[0].to_f64() - q[0].to_f64();
            let dy = cand[1].to_f64() - q[1].to_f64();
            let dz = cand[2].to_f64() - q[2].to_f64();
            best.0 = Some(cand);
            best.1 = dx * dx + dy * dy + dz * dz;
            best.2 = Some(d2_br);
        }
    }

    /// Certify the minimum-L2 3D point `(cx, cy, cz)` inside `target_verdict`.
    pub fn counterfactual3d(
        &self,
        x: Rat,
        y: Rat,
        z: Rat,
        target_verdict: &str,
        k: usize,
    ) -> Result<Cond3DCounterfactualReport, LookupError> {
        let Ok(target_v_idx) = self
            .verdicts
            .binary_search_by(|v| v.as_str().cmp(target_verdict))
        else {
            return Err(LookupError(format!(
                "unknown target verdict '{}'",
                target_verdict
            )));
        };
        let Some((_, q_v_idx)) = self.fast_spec.eval_exact(&self.spec, x, y, z) else {
            return Ok(Cond3DCounterfactualReport {
                graph_id: self.spec.graph_id.clone(),
                status: "outsideScope".to_string(),
                certified_target_regime: false,
                query: [x, y, z],
                query_verdict: "outsideScope".to_string(),
                target_verdict: target_verdict.to_string(),
                target_point: None,
                delta: None,
                l2_dist: None,
                l1_dist: None,
                neighbors: Vec::new(),
            });
        };
        let query_verdict = self.verdicts[q_v_idx].clone();
        let q = [x, y, z];
        let mut best: (Option<[Rat; 3]>, f64, Option<BigRat>) = (None, f64::INFINITY, None);

        if q_v_idx == target_v_idx {
            self.consider_cf3d_candidate(q, target_v_idx, q, &mut best);
        } else {
            let qxf = x.to_f64();
            let qyf = y.to_f64();
            let qzf = z.to_f64();
            let x_min_f = self.spec.min_x.to_f64();
            let x_max_f = self.spec.max_x.to_f64();
            let y_min_f = self.spec.min_y.to_f64();
            let y_max_f = self.spec.max_y.to_f64();
            let z_min_f = self.spec.min_z.to_f64();
            let z_max_f = self.spec.max_z.to_f64();
            let span_max = (x_max_f - x_min_f)
                .abs()
                .max((y_max_f - y_min_f).abs())
                .max((z_max_f - z_min_f).abs())
                .max(1e-12);
            let axis_step = |lo: Rat, hi: Rat, denom: i128| -> Rat {
                hi.checked_sub(lo)
                    .ok()
                    .and_then(|s| s.checked_div(Rat::from_int(denom)).ok())
                    .filter(|s| !s.is_zero())
                    .unwrap_or(Rat::ZERO)
            };
            let tiny_nudge = (span_max * 1e-4).clamp(1e-12, 1e-2);

            // 1. Exact single-clause orthogonal projection + normalized alternating half-space projections.
            for (rv_idx, clauses) in &self.fast_spec.rules {
                if *rv_idx != target_v_idx {
                    continue;
                }
                if clauses.len() == 1 {
                    let cl = &clauses[0];
                    let ca = cl.fallback.coeffs[0];
                    let cb = cl.fallback.coeffs[1];
                    let cd = cl.fallback.coeffs[2];
                    let cc = cl.fallback.rhs;
                    let norm_sq = ca
                        .checked_mul(ca)
                        .and_then(|v| v.checked_add(cb.checked_mul(cb)?))
                        .and_then(|v| v.checked_add(cd.checked_mul(cd)?));
                    if let Ok(nsq) = norm_sq {
                        if !nsq.is_zero() {
                            if let Ok(diff) = ca
                                .checked_mul(x)
                                .and_then(|v| v.checked_add(cb.checked_mul(y)?))
                                .and_then(|v| v.checked_add(cd.checked_mul(z)?))
                                .and_then(|v| v.checked_sub(cc))
                            {
                                if let Ok(t_r) = diff.checked_div(nsq) {
                                    if let (Ok(px), Ok(py), Ok(pz)) = (
                                        x.checked_sub(ca.checked_mul(t_r).unwrap_or(Rat::ZERO)),
                                        y.checked_sub(cb.checked_mul(t_r).unwrap_or(Rat::ZERO)),
                                        z.checked_sub(cd.checked_mul(t_r).unwrap_or(Rat::ZERO)),
                                    ) {
                                        self.consider_cf3d_candidate(
                                            q,
                                            target_v_idx,
                                            [px, py, pz],
                                            &mut best,
                                        );
                                        if cl.inv_norm_f > 0.0 {
                                            let nx = quant_domain_rat(
                                                px.to_f64() - cl.a_f * cl.inv_norm_f * tiny_nudge,
                                                self.spec.min_x,
                                                self.spec.max_x,
                                            );
                                            let ny = quant_domain_rat(
                                                py.to_f64() - cl.b_f * cl.inv_norm_f * tiny_nudge,
                                                self.spec.min_y,
                                                self.spec.max_y,
                                            );
                                            let nz = quant_domain_rat(
                                                pz.to_f64() - cl.d_f * cl.inv_norm_f * tiny_nudge,
                                                self.spec.min_z,
                                                self.spec.max_z,
                                            );
                                            self.consider_cf3d_candidate(
                                                q,
                                                target_v_idx,
                                                [nx, ny, nz],
                                                &mut best,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let mut px = qxf;
                let mut py = qyf;
                let mut pz = qzf;
                for _ in 0..8 {
                    for cl in clauses {
                        let norm_sq = cl.a_f * cl.a_f + cl.b_f * cl.b_f + cl.d_f * cl.d_f;
                        if norm_sq <= 0.0 {
                            continue;
                        }
                        let val = cl.a_f * px + cl.b_f * py + cl.d_f * pz - cl.c_f;
                        if val > 0.0 || (cl.strict && val >= 0.0) {
                            let push = (val + if cl.strict { tiny_nudge } else { 0.0 }) / norm_sq;
                            px -= push * cl.a_f;
                            py -= push * cl.b_f;
                            pz -= push * cl.d_f;
                        }
                    }
                    px = px.clamp(x_min_f, x_max_f);
                    py = py.clamp(y_min_f, y_max_f);
                    pz = pz.clamp(z_min_f, z_max_f);
                }
                self.consider_cf3d_candidate(
                    q,
                    target_v_idx,
                    [
                        quant_domain_rat(px, self.spec.min_x, self.spec.max_x),
                        quant_domain_rat(py, self.spec.min_y, self.spec.max_y),
                        quant_domain_rat(pz, self.spec.min_z, self.spec.max_z),
                    ],
                    &mut best,
                );
            }

            // 2. Fixed-z 2D slice polygon edge projections (with interior step for open seams).
            if let Ok(slice) = self.spec.slice_at_z(z) {
                for r in &slice.regimes {
                    if r.verdict != target_verdict {
                        continue;
                    }
                    let (_, proj_f, p0, p1) = r.min_point_dist_sq_f64(qxf, qyf);
                    self.consider_cf3d_candidate(q, target_v_idx, [p0[0], p0[1], z], &mut best);
                    self.consider_cf3d_candidate(q, target_v_idx, [p1[0], p1[1], z], &mut best);
                    let px_r = quant_domain_rat(proj_f[0], self.spec.min_x, self.spec.max_x);
                    let py_r = quant_domain_rat(proj_f[1], self.spec.min_y, self.spec.max_y);
                    self.consider_cf3d_candidate(q, target_v_idx, [px_r, py_r, z], &mut best);
                    // Nudge slightly from boundary toward regime centroid
                    if let Some(cent) = polygon_centroid(&r.vertices) {
                        let cx_f = cent[0].to_f64() - proj_f[0];
                        let cy_f = cent[1].to_f64() - proj_f[1];
                        let clen = (cx_f * cx_f + cy_f * cy_f).sqrt();
                        if clen > 0.0 {
                            let in_x = quant_domain_rat(
                                proj_f[0] + (cx_f / clen) * tiny_nudge,
                                self.spec.min_x,
                                self.spec.max_x,
                            );
                            let in_y = quant_domain_rat(
                                proj_f[1] + (cy_f / clen) * tiny_nudge,
                                self.spec.min_y,
                                self.spec.max_y,
                            );
                            self.consider_cf3d_candidate(
                                q,
                                target_v_idx,
                                [in_x, in_y, z],
                                &mut best,
                            );
                        }
                        self.consider_cf3d_candidate(
                            q,
                            target_v_idx,
                            [cent[0], cent[1], z],
                            &mut best,
                        );
                    }
                }
            }

            // 3. Exact 1D axis sweeps along x, y, and z (with open-endpoint boundary nudges).
            for (mx, my, mz, lo_b, hi_b) in [
                (None, Some(y), Some(z), self.spec.min_x, self.spec.max_x),
                (Some(x), None, Some(z), self.spec.min_y, self.spec.max_y),
                (Some(x), Some(y), None, self.spec.min_z, self.spec.max_z),
            ] {
                if let Ok(rep) = self.partial3d(mx, my, mz) {
                    let dom_eps = axis_step(lo_b, hi_b, 100_000);
                    for iv in rep.intervals_1d {
                        if iv.verdict != target_verdict {
                            continue;
                        }
                        let pick_u = |u: Rat| -> [Rat; 3] {
                            [mx.unwrap_or(u), my.unwrap_or(u), mz.unwrap_or(u)]
                        };
                        self.consider_cf3d_candidate(q, target_v_idx, pick_u(iv.lo), &mut best);
                        self.consider_cf3d_candidate(q, target_v_idx, pick_u(iv.hi), &mut best);
                        let iv_span = iv.hi.checked_sub(iv.lo).unwrap_or(Rat::ZERO);
                        for frac in [Rat::from_int(2), Rat::from_int(16), Rat::from_int(1024)] {
                            if let Ok(step) = iv_span.checked_div(frac) {
                                if !step.is_zero() {
                                    if let Ok(lo_in) = iv.lo.checked_add(step) {
                                        self.consider_cf3d_candidate(
                                            q,
                                            target_v_idx,
                                            pick_u(lo_in),
                                            &mut best,
                                        );
                                    }
                                    if let Ok(hi_in) = iv.hi.checked_sub(step) {
                                        self.consider_cf3d_candidate(
                                            q,
                                            target_v_idx,
                                            pick_u(hi_in),
                                            &mut best,
                                        );
                                    }
                                }
                            }
                        }
                        if !dom_eps.is_zero() {
                            if !iv.lo_closed {
                                if let Ok(lo_in) = iv.lo.checked_add(dom_eps) {
                                    self.consider_cf3d_candidate(
                                        q,
                                        target_v_idx,
                                        pick_u(lo_in.min(iv.hi)),
                                        &mut best,
                                    );
                                }
                            }
                            if !iv.hi_closed {
                                if let Ok(hi_in) = iv.hi.checked_sub(dom_eps) {
                                    self.consider_cf3d_candidate(
                                        q,
                                        target_v_idx,
                                        pick_u(hi_in.max(iv.lo)),
                                        &mut best,
                                    );
                                }
                            }
                        }
                    }
                }
            }

            // 4. Nearest real indexed record in target verdict bucket.
            let mut raw = [(0.0f64, 0u32); 8];
            let written = self.buckets[target_v_idx].knn_raw(qxf, qyf, qzf, 8, &mut raw);
            for &(_, rec_idx) in &raw[..written] {
                let rec = &self.records[rec_idx as usize];
                self.consider_cf3d_candidate(q, target_v_idx, [rec.x, rec.y, rec.z], &mut best);
            }

            // 5. Fallback / default-verdict / multi-slab 2D slice projection across critical_z & slab midpoints.
            if target_v_idx == self.fast_spec.default_verdict_idx || best.0.is_none() {
                let mut cand_z = Vec::with_capacity(self.critical_z.len() * 2);
                let z_eps = axis_step(self.spec.min_z, self.spec.max_z, 100_000);
                for i in 0..self.critical_z.len() {
                    let cz = self.critical_z[i];
                    cand_z.push(cz);
                    if !z_eps.is_zero() {
                        if let Ok(zn) = cz.checked_sub(z_eps) {
                            if zn >= self.spec.min_z {
                                cand_z.push(zn);
                            }
                        }
                        if let Ok(zp) = cz.checked_add(z_eps) {
                            if zp <= self.spec.max_z {
                                cand_z.push(zp);
                            }
                        }
                    }
                    if i + 1 < self.critical_z.len() {
                        if let Ok(mid_z) = cz
                            .checked_add(self.critical_z[i + 1])
                            .and_then(|s| s.checked_div(Rat::from_int(2)))
                        {
                            cand_z.push(mid_z);
                        }
                    }
                }
                cand_z.sort_by(|a, b| {
                    (a.to_f64() - qzf)
                        .abs()
                        .total_cmp(&(b.to_f64() - qzf).abs())
                });
                cand_z.dedup();
                for cz in cand_z {
                    let dz_f = cz.to_f64() - qzf;
                    if best.0.is_some() && dz_f * dz_f >= best.1 {
                        break;
                    }
                    if let Ok(slice) = self.spec.slice_at_z(cz) {
                        for r in &slice.regimes {
                            if r.verdict != target_verdict {
                                continue;
                            }
                            let (_, proj_f, p0, p1) = r.min_point_dist_sq_f64(qxf, qyf);
                            self.consider_cf3d_candidate(
                                q,
                                target_v_idx,
                                [p0[0], p0[1], cz],
                                &mut best,
                            );
                            self.consider_cf3d_candidate(
                                q,
                                target_v_idx,
                                [p1[0], p1[1], cz],
                                &mut best,
                            );
                            let px_r =
                                quant_domain_rat(proj_f[0], self.spec.min_x, self.spec.max_x);
                            let py_r =
                                quant_domain_rat(proj_f[1], self.spec.min_y, self.spec.max_y);
                            self.consider_cf3d_candidate(
                                q,
                                target_v_idx,
                                [px_r, py_r, cz],
                                &mut best,
                            );
                            if let Some(cent) = polygon_centroid(&r.vertices) {
                                self.consider_cf3d_candidate(
                                    q,
                                    target_v_idx,
                                    [cent[0], cent[1], cz],
                                    &mut best,
                                );
                            }
                        }
                    }
                }
            }
        }

        let mut neighbors = Vec::new();
        let certified = best.0.is_some();
        let (delta, l2_dist, l1_dist) = if let Some(tp) = best.0 {
            let dx = tp[0].checked_sub(x)?;
            let dy = tp[1].checked_sub(y)?;
            let dz = tp[2].checked_sub(z)?;
            let l1 = dx.to_f64().abs() + dy.to_f64().abs() + dz.to_f64().abs();
            if k > 0 && !self.buckets[target_v_idx].rec_indices.is_empty() {
                let mut raw = vec![(0.0f64, 0u32); k];
                let written = self.buckets[target_v_idx].knn_raw(
                    tp[0].to_f64(),
                    tp[1].to_f64(),
                    tp[2].to_f64(),
                    k,
                    &mut raw,
                );
                for &(d2_f, rec_idx) in &raw[..written] {
                    let r_i = rec_idx as usize;
                    let rec = &self.records[r_i];
                    let r_tags = if r_i < self.tags.len() {
                        self.tags[r_i].clone()
                    } else {
                        Vec::new()
                    };
                    neighbors.push(Cond3DNeighbor {
                        id: self.ids.get_id(r_i),
                        x: rec.x,
                        y: rec.y,
                        z: rec.z,
                        dist: d2_f.max(0.0).sqrt(),
                        verdict: self.verdicts[rec.verdict_idx.unwrap_or(target_v_idx)].clone(),
                        tags: r_tags,
                    });
                }
            }
            (Some([dx, dy, dz]), Some(best.1.max(0.0).sqrt()), Some(l1))
        } else {
            (None, None, None)
        };

        Ok(Cond3DCounterfactualReport {
            graph_id: self.spec.graph_id.clone(),
            status: if certified {
                "determined".to_string()
            } else {
                "unreachable".to_string()
            },
            certified_target_regime: certified,
            query: q,
            query_verdict,
            target_verdict: target_verdict.to_string(),
            target_point: best.0,
            delta,
            l2_dist,
            l1_dist,
            neighbors,
        })
    }

    fn partial_1d_sweep(
        &self,
        missing_idx: usize,
        known_x: Option<Rat>,
        known_y: Option<Rat>,
        known_z: Option<Rat>,
    ) -> Result<Cond3DPartialReport, LookupError> {
        let (axis_name, u_min, u_max) = match missing_idx {
            0 => (&self.spec.axis_x, self.spec.min_x, self.spec.max_x),
            1 => (&self.spec.axis_y, self.spec.min_y, self.spec.max_y),
            2 => (&self.spec.axis_z, self.spec.min_z, self.spec.max_z),
            _ => return Err(LookupError("invalid missing axis index".to_string())),
        };

        let mut bps: BTreeSet<Rat> = BTreeSet::new();
        bps.insert(u_min);
        bps.insert(u_max);

        let k0 = known_x.unwrap_or(Rat::ZERO);
        let k1 = known_y.unwrap_or(Rat::ZERO);
        let k2 = known_z.unwrap_or(Rat::ZERO);

        for rule in &self.spec.rules {
            for cl in &rule.clauses {
                let cu = cl.coeffs[missing_idx];
                if cu.is_zero() {
                    continue;
                }
                let mut known_sum = Rat::ZERO;
                if missing_idx != 0 {
                    known_sum = known_sum.checked_add(cl.coeffs[0].checked_mul(k0)?)?;
                }
                if missing_idx != 1 {
                    known_sum = known_sum.checked_add(cl.coeffs[1].checked_mul(k1)?)?;
                }
                if missing_idx != 2 {
                    known_sum = known_sum.checked_add(cl.coeffs[2].checked_mul(k2)?)?;
                }
                let u_star = cl.rhs.checked_sub(known_sum)?.checked_div(cu)?;
                if u_star > u_min && u_star < u_max {
                    bps.insert(u_star);
                }
            }
        }

        let sorted_bps: Vec<Rat> = bps.into_iter().collect();
        let eval_at = |u: Rat| -> String {
            let x = if missing_idx == 0 { u } else { k0 };
            let y = if missing_idx == 1 { u } else { k1 };
            let z = if missing_idx == 2 { u } else { k2 };
            self.spec
                .eval_point_exact(x, y, z)
                .map(|(_, v)| v.to_string())
                .unwrap_or_else(|| "outsideScope".to_string())
        };

        let mut intervals: Vec<SliceInterval1D> = Vec::new();
        let mut reachable_set = BTreeSet::new();

        let n_seg = sorted_bps.len() - 1;
        let mut v_pts = Vec::with_capacity(sorted_bps.len());
        for &bp in &sorted_bps {
            let vp = eval_at(bp);
            reachable_set.insert(vp.clone());
            v_pts.push(vp);
        }
        let mut v_mids = Vec::with_capacity(n_seg);
        for i in 0..n_seg {
            let mid = sorted_bps[i]
                .checked_add(sorted_bps[i + 1])?
                .checked_div(Rat::from_int(2))?;
            let vm = eval_at(mid);
            reachable_set.insert(vm.clone());
            v_mids.push(vm);
        }

        if v_pts[0] != v_mids[0] {
            intervals.push(SliceInterval1D {
                lo: sorted_bps[0],
                hi: sorted_bps[0],
                lo_closed: true,
                hi_closed: true,
                verdict: v_pts[0].clone(),
            });
        }
        for i in 0..n_seg {
            let lo = sorted_bps[i];
            let hi = sorted_bps[i + 1];
            let lo_closed = v_pts[i] == v_mids[i];
            let hi_closed = v_pts[i + 1] == v_mids[i];
            let mut merged = false;
            if let Some(last) = intervals.last_mut() {
                if last.verdict == v_mids[i] && last.hi == lo && lo_closed {
                    last.hi = hi;
                    last.hi_closed = hi_closed;
                    merged = true;
                }
            }
            if !merged {
                intervals.push(SliceInterval1D {
                    lo,
                    hi,
                    lo_closed,
                    hi_closed,
                    verdict: v_mids[i].clone(),
                });
            }
            let next_differs = i + 1 >= n_seg || v_pts[i + 1] != v_mids[i + 1];
            if !hi_closed && next_differs {
                intervals.push(SliceInterval1D {
                    lo: hi,
                    hi,
                    lo_closed: true,
                    hi_closed: true,
                    verdict: v_pts[i + 1].clone(),
                });
            }
        }

        let reachable: Vec<String> = reachable_set.into_iter().collect();
        let (status, early_exit, verdict) = if reachable.len() == 1 {
            ("determined".to_string(), true, Some(reachable[0].clone()))
        } else {
            ("unresolved".to_string(), false, None)
        };

        Ok(Cond3DPartialReport {
            graph_id: self.spec.graph_id.clone(),
            status,
            early_exit,
            verdict,
            reachable_verdicts: reachable,
            missing_axes: vec![axis_name.clone()],
            intervals_1d_axis: Some(axis_name.clone()),
            intervals_1d: intervals,
        })
    }

    pub fn partial3d(
        &self,
        x: Option<Rat>,
        y: Option<Rat>,
        z: Option<Rat>,
    ) -> Result<Cond3DPartialReport, LookupError> {
        let out_of_bounds = x
            .map(|v| v < self.spec.min_x || v > self.spec.max_x)
            .unwrap_or(false)
            || y.map(|v| v < self.spec.min_y || v > self.spec.max_y)
                .unwrap_or(false)
            || z.map(|v| v < self.spec.min_z || v > self.spec.max_z)
                .unwrap_or(false);
        if out_of_bounds {
            let mut missing = Vec::new();
            if x.is_none() {
                missing.push(self.spec.axis_x.clone());
            }
            if y.is_none() {
                missing.push(self.spec.axis_y.clone());
            }
            if z.is_none() {
                missing.push(self.spec.axis_z.clone());
            }
            return Ok(Cond3DPartialReport {
                graph_id: self.spec.graph_id.clone(),
                status: "outsideScope".to_string(),
                early_exit: false,
                verdict: None,
                reachable_verdicts: Vec::new(),
                missing_axes: missing,
                intervals_1d_axis: None,
                intervals_1d: Vec::new(),
            });
        }

        let known_count = x.is_some() as usize + y.is_some() as usize + z.is_some() as usize;
        match known_count {
            3 => {
                let loc = self.locate3d(x.unwrap(), y.unwrap(), z.unwrap(), 0)?;
                let v = loc.verdict.clone();
                let rv = v.iter().cloned().collect();
                Ok(Cond3DPartialReport {
                    graph_id: self.spec.graph_id.clone(),
                    status: "determined".to_string(),
                    early_exit: false,
                    verdict: v,
                    reachable_verdicts: rv,
                    missing_axes: Vec::new(),
                    intervals_1d_axis: None,
                    intervals_1d: Vec::new(),
                })
            }
            2 => {
                let missing_idx = if x.is_none() {
                    0
                } else if y.is_none() {
                    1
                } else {
                    2
                };
                self.partial_1d_sweep(missing_idx, x, y, z)
            }
            1 => {
                let (slice, fixed_idx, fixed_val, missing) = if let Some(xv) = x {
                    (
                        self.spec.slice_at_x(xv)?,
                        0usize,
                        xv,
                        vec![self.spec.axis_y.clone(), self.spec.axis_z.clone()],
                    )
                } else if let Some(yv) = y {
                    (
                        self.spec.slice_at_y(yv)?,
                        1usize,
                        yv,
                        vec![self.spec.axis_x.clone(), self.spec.axis_z.clone()],
                    )
                } else {
                    let zv = z.unwrap();
                    (
                        self.spec.slice_at_z(zv)?,
                        2usize,
                        zv,
                        vec![self.spec.axis_x.clone(), self.spec.axis_y.clone()],
                    )
                };

                let mut reachable_set = BTreeSet::new();
                self.collect_slice_verdicts(&slice, fixed_idx, fixed_val, &mut reachable_set)?;
                let reachable: Vec<String> = reachable_set.into_iter().collect();
                let (status, early_exit, verdict) = if reachable.len() == 1 {
                    ("determined".to_string(), true, Some(reachable[0].clone()))
                } else {
                    ("unresolved".to_string(), false, None)
                };
                Ok(Cond3DPartialReport {
                    graph_id: self.spec.graph_id.clone(),
                    status,
                    early_exit,
                    verdict,
                    reachable_verdicts: reachable,
                    missing_axes: missing,
                    intervals_1d_axis: None,
                    intervals_1d: Vec::new(),
                })
            }
            _ => {
                let mut sample_z = Vec::with_capacity(self.critical_z.len() * 2);
                for i in 0..self.critical_z.len() {
                    sample_z.push(self.critical_z[i]);
                    if i + 1 < self.critical_z.len() {
                        sample_z.push(
                            self.critical_z[i]
                                .checked_add(self.critical_z[i + 1])?
                                .checked_div(Rat::from_int(2))?,
                        );
                    }
                }
                let mut reachable_set = BTreeSet::new();
                for zv in sample_z {
                    let slice = self.spec.slice_at_z(zv)?;
                    self.collect_slice_verdicts(&slice, 2, zv, &mut reachable_set)?;
                }
                let reachable: Vec<String> = reachable_set.into_iter().collect();
                let (status, early_exit, verdict) = if reachable.len() == 1 {
                    ("determined".to_string(), true, Some(reachable[0].clone()))
                } else {
                    ("unresolved".to_string(), false, None)
                };
                Ok(Cond3DPartialReport {
                    graph_id: self.spec.graph_id.clone(),
                    status,
                    early_exit,
                    verdict,
                    reachable_verdicts: reachable,
                    missing_axes: vec![
                        self.spec.axis_x.clone(),
                        self.spec.axis_y.clone(),
                        self.spec.axis_z.clone(),
                    ],
                    intervals_1d_axis: None,
                    intervals_1d: Vec::new(),
                })
            }
        }
    }

    fn collect_slice_verdicts(
        &self,
        slice: &Atlas2D,
        fixed_idx: usize,
        fixed_val: Rat,
        reachable_set: &mut BTreeSet<String>,
    ) -> Result<(), LookupError> {
        let (u_idx, v_idx, u_min, u_max, v_min, v_max) = match fixed_idx {
            0 => (
                1usize,
                2usize,
                self.spec.min_y,
                self.spec.max_y,
                self.spec.min_z,
                self.spec.max_z,
            ),
            1 => (
                0usize,
                2usize,
                self.spec.min_x,
                self.spec.max_x,
                self.spec.min_z,
                self.spec.max_z,
            ),
            _ => (
                0usize,
                1usize,
                self.spec.min_x,
                self.spec.max_x,
                self.spec.min_y,
                self.spec.max_y,
            ),
        };
        let eval_uv = |u: Rat, v: Rat| -> Option<&str> {
            let (px, py, pz) = match fixed_idx {
                0 => (fixed_val, u, v),
                1 => (u, fixed_val, v),
                _ => (u, v, fixed_val),
            };
            self.spec.eval_point_exact(px, py, pz).map(|(_, vv)| vv)
        };

        // 1. Evaluate interior centroids of every 2D polygon in the closed slice.
        for r in &slice.regimes {
            if let Some(cent) = polygon_centroid(&r.vertices) {
                if let Some(vv) = eval_uv(cent[0], cent[1]) {
                    reachable_set.insert(vv.to_string());
                }
            }
        }

        // 2. Collect all 2D lines (a*u + b*v = c) from slice box bounds and projected rule clauses.
        let mut lines: Vec<(BigRat, BigRat, BigRat)> = vec![
            (
                BigRat::from_rat(Rat::ONE),
                BigRat::from_rat(Rat::ZERO),
                BigRat::from_rat(u_min),
            ),
            (
                BigRat::from_rat(Rat::ONE),
                BigRat::from_rat(Rat::ZERO),
                BigRat::from_rat(u_max),
            ),
            (
                BigRat::from_rat(Rat::ZERO),
                BigRat::from_rat(Rat::ONE),
                BigRat::from_rat(v_min),
            ),
            (
                BigRat::from_rat(Rat::ZERO),
                BigRat::from_rat(Rat::ONE),
                BigRat::from_rat(v_max),
            ),
        ];
        for rule in &self.spec.rules {
            for cl in &rule.clauses {
                let cu = cl.coeffs[u_idx];
                let cv = cl.coeffs[v_idx];
                if cu.is_zero() && cv.is_zero() {
                    continue;
                }
                let rhs_eff = cl
                    .rhs
                    .checked_sub(cl.coeffs[fixed_idx].checked_mul(fixed_val)?)?;
                lines.push((
                    BigRat::from_rat(cu),
                    BigRat::from_rat(cv),
                    BigRat::from_rat(rhs_eff),
                ));
            }
        }

        let u_min_br = BigRat::from_rat(u_min);
        let u_max_br = BigRat::from_rat(u_max);
        let v_min_br = BigRat::from_rat(v_min);
        let v_max_br = BigRat::from_rat(v_max);
        let mut line_pts: Vec<Vec<[Rat; 2]>> = vec![Vec::new(); lines.len()];

        for i in 0..lines.len() {
            let (ref a1, ref b1, ref c1) = lines[i];
            for j in (i + 1)..lines.len() {
                let (ref a2, ref b2, ref c2) = lines[j];
                let det = a1.mul_br(b2).sub_br(&a2.mul_br(b1));
                if det.is_zero() {
                    continue;
                }
                let u_br = c1.mul_br(b2).sub_br(&c2.mul_br(b1)).div_br(&det)?;
                let v_br = a1.mul_br(c2).sub_br(&a2.mul_br(c1)).div_br(&det)?;
                if u_br.cmp_br(&u_min_br) == Ordering::Less
                    || u_br.cmp_br(&u_max_br) == Ordering::Greater
                    || v_br.cmp_br(&v_min_br) == Ordering::Less
                    || v_br.cmp_br(&v_max_br) == Ordering::Greater
                {
                    continue;
                }
                if let (Ok(ur), Ok(vr)) = (u_br.to_rat(), v_br.to_rat()) {
                    if let Some(vv) = eval_uv(ur, vr) {
                        reachable_set.insert(vv.to_string());
                    }
                    line_pts[i].push([ur, vr]);
                    line_pts[j].push([ur, vr]);
                }
            }
        }

        // 3. Probe midpoints along every 1D open segment between intersections on each line.
        let two = Rat::from_int(2);
        for pts in &mut line_pts {
            pts.sort();
            pts.dedup();
            for w in pts.windows(2) {
                if let (Ok(mu), Ok(mv)) = (
                    w[0][0]
                        .checked_add(w[1][0])
                        .and_then(|s| s.checked_div(two)),
                    w[0][1]
                        .checked_add(w[1][1])
                        .and_then(|s| s.checked_div(two)),
                ) {
                    if let Some(vv) = eval_uv(mu, mv) {
                        reachable_set.insert(vv.to_string());
                    }
                }
            }
        }
        Ok(())
    }
}

fn polygon_centroid(verts: &[[Rat; 2]]) -> Option<[Rat; 2]> {
    if verts.is_empty() {
        return None;
    }
    let mut sx = BigRat::from_rat(Rat::ZERO);
    let mut sy = BigRat::from_rat(Rat::ZERO);
    for v in verts {
        sx = sx.add_br(&BigRat::from_rat(v[0]));
        sy = sy.add_br(&BigRat::from_rat(v[1]));
    }
    let n = BigRat::from_rat(Rat::from_int(verts.len() as i128));
    let cx = sx.div_br(&n).ok()?.to_rat().ok()?;
    let cy = sy.div_br(&n).ok()?.to_rat().ok()?;
    Some([cx, cy])
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic 3D benchmark (`build_ms`, `locate_avg_us`, `knn5_raw_avg_us`, `partial_avg_us`).
pub fn run_cond3d_benchmark(
    spec: Cond3DSpec,
    n_records: usize,
    n_queries: usize,
) -> Result<Cond3DBenchReport, LookupError> {
    if n_records == 0 || n_queries == 0 {
        return Err(LookupError(
            "cond3d benchmark requires n_records > 0 and n_queries > 0".to_string(),
        ));
    }
    let scale: i128 = 1000;
    let to_scaled = |v: Rat| -> Result<i128, LookupError> {
        let s = v.checked_mul(Rat::from_int(scale))?;
        Ok(s.num / s.den)
    };
    let x0 = to_scaled(spec.min_x)?;
    let sx = (to_scaled(spec.max_x)? - x0).max(1) as u64;
    let y0 = to_scaled(spec.min_y)?;
    let sy = (to_scaled(spec.max_y)? - y0).max(1) as u64;
    let z0 = to_scaled(spec.min_z)?;
    let sz = (to_scaled(spec.max_z)? - z0).max(1) as u64;

    let mut st: u64 = 0x2026_1217_3D00_0001;
    let mut coords = Vec::with_capacity(n_records);
    for _ in 0..n_records {
        let rx = x0 + ((splitmix64(&mut st) % (sx + 1)) as i128);
        let ry = y0 + ((splitmix64(&mut st) % (sy + 1)) as i128);
        let rz = z0 + ((splitmix64(&mut st) % (sz + 1)) as i128);
        coords.push((
            Rat::new(rx, scale)?,
            Rat::new(ry, scale)?,
            Rat::new(rz, scale)?,
        ));
    }

    let t_build = Instant::now();
    let idx = Cond3DIndex::build_from_coords(spec, &coords)?;
    let build_ms = t_build.elapsed().as_secs_f64() * 1000.0;

    let mut queries = Vec::with_capacity(n_queries);
    for _ in 0..n_queries {
        let rx = x0 + ((splitmix64(&mut st) % (sx + 1)) as i128);
        let ry = y0 + ((splitmix64(&mut st) % (sy + 1)) as i128);
        let rz = z0 + ((splitmix64(&mut st) % (sz + 1)) as i128);
        queries.push((
            Rat::new(rx, scale)?,
            Rat::new(ry, scale)?,
            Rat::new(rz, scale)?,
        ));
    }

    let t_loc = Instant::now();
    let mut sink = 0usize;
    for &(qx, qy, qz) in &queries {
        if let Some((ri, vi)) = idx.eval_fast_exact(qx, qy, qz) {
            sink = sink.wrapping_add(ri ^ vi);
        }
    }
    let locate_avg_us = t_loc.elapsed().as_secs_f64() * 1_000_000.0 / (n_queries as f64);

    let mut raw_buf = [(0.0f64, 0u32); 5];
    let t_knn = Instant::now();
    let mut cliff_violations = 0usize;
    for &(qx, qy, qz) in &queries {
        if let Some((v_idx, cnt)) = idx.locate3d_knn_raw(qx, qy, qz, 5, &mut raw_buf) {
            sink = sink.wrapping_add(cnt);
            for &(_, ri) in &raw_buf[..cnt] {
                if idx.records[ri as usize].verdict_idx != Some(v_idx) {
                    cliff_violations += 1;
                }
            }
        }
    }
    let knn5_raw_avg_us = t_knn.elapsed().as_secs_f64() * 1_000_000.0 / (n_queries as f64);

    let partial_n = n_queries.min(200);
    let t_part = Instant::now();
    let mut early_exits = 0usize;
    for (qi, &(qx, _qy, qz)) in queries.iter().take(partial_n).enumerate() {
        let rep = if qi % 2 == 0 {
            idx.partial3d(None, None, Some(qz))?
        } else {
            idx.partial3d(Some(qx), None, None)?
        };
        if rep.early_exit {
            early_exits += 1;
        }
    }
    let partial_avg_us = t_part.elapsed().as_secs_f64() * 1_000_000.0 / (partial_n as f64);
    let _ = sink;

    Ok(Cond3DBenchReport {
        graph_id: idx.spec.graph_id.clone(),
        n_records: idx.in_domain_records,
        n_queries,
        critical_z_count: idx.critical_z.len(),
        build_ms,
        locate_avg_us,
        knn5_raw_avg_us,
        partial_avg_us,
        partial_early_exit_rate: (early_exits as f64) / (partial_n as f64),
        cliff_violations,
    })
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
    fn critical_z_breakpoints_and_conditional_slices_match_point_eval() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let bps = spec.critical_z_breakpoints().unwrap();
        assert!(bps.contains(&Rat::from_int(0)));
        assert!(bps.contains(&Rat::from_int(85)));
        assert!(bps.contains(&Rat::from_int(100)));
        assert!(bps.len() > 3);

        for z_i in [10, 45, 70, 90] {
            let zv = Rat::from_int(z_i);
            let slice = spec.slice_at_z(zv).unwrap();
            for x_i in (5..100).step_by(11) {
                for y_i in (5..100).step_by(11) {
                    let xv = Rat::new(x_i * 10 + 3, 10).unwrap();
                    let yv = Rat::new(y_i * 10 + 7, 10).unwrap();
                    let r_idx = slice.classify_exact(xv, yv).unwrap();
                    let v_slice = &slice.regimes[r_idx].verdict;
                    let (_, v_exact) = spec.eval_point_exact(xv, yv, zv).unwrap();
                    assert_eq!(v_slice, v_exact, "mismatch at ({}, {}, {})", x_i, y_i, z_i);
                }
            }
        }
    }

    #[test]
    fn locate3d_and_partial3d_early_exit_zero_false_certainty() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let recs = parse_records_3d_jsonl(&load_fixture("fleet-3d-records.jsonl"), &spec).unwrap();
        let idx = Cond3DIndex::build(spec, &recs).unwrap();

        let loc = idx
            .locate3d(Rat::from_int(20), Rat::from_int(20), Rat::from_int(10), 3)
            .unwrap();
        assert_eq!(loc.status, "inDomain");
        assert_eq!(loc.verdict.as_deref(), Some("healthy"));
        assert_eq!(loc.cliff_violations, 0);
        assert_eq!(loc.neighbors.len(), 3);
        for n in &loc.neighbors {
            assert_eq!(n.verdict, "healthy");
        }

        // Single known axis triggers cross-plane early exit
        let p_z90 = idx.partial3d(None, None, Some(Rat::from_int(90))).unwrap();
        assert_eq!(p_z90.status, "determined");
        assert!(p_z90.early_exit);
        assert_eq!(p_z90.verdict.as_deref(), Some("shed"));

        let p_x95 = idx.partial3d(Some(Rat::from_int(95)), None, None).unwrap();
        assert_eq!(p_x95.status, "determined");
        assert!(p_x95.early_exit);
        assert_eq!(p_x95.verdict.as_deref(), Some("shed"));

        // Non-determining single axis must remain unresolved
        let p_z20 = idx.partial3d(None, None, Some(Rat::from_int(20))).unwrap();
        assert_eq!(p_z20.status, "unresolved");
        assert!(!p_z20.early_exit);
        assert!(p_z20.reachable_verdicts.len() > 1);

        // Two known axes yield exact 1D intervals along z
        let p_xy = idx
            .partial3d(Some(Rat::from_int(10)), Some(Rat::from_int(10)), None)
            .unwrap();
        assert_eq!(p_xy.status, "unresolved");
        assert_eq!(p_xy.intervals_1d_axis.as_deref(), Some("queue_depth"));
        assert_eq!(p_xy.intervals_1d.len(), 2);
        assert_eq!(p_xy.intervals_1d[0].verdict, "healthy");
        assert_eq!(p_xy.intervals_1d[0].hi, Rat::from_int(85));
        assert!(!p_xy.intervals_1d[0].hi_closed);
        assert_eq!(p_xy.intervals_1d[1].verdict, "shed");
        assert_eq!(p_xy.intervals_1d[1].lo, Rat::from_int(85));
        assert!(p_xy.intervals_1d[1].lo_closed);
    }

    #[test]
    fn cond3d_rejects_raw_float_jsonl_and_spec() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let bad_jsonl = r#"{"id":"bad","error_rate":12.5,"latency":"10","queue_depth":"5"}"#;
        assert!(parse_records_3d_jsonl(bad_jsonl, &spec).is_err());

        let bad_spec =
            load_fixture("fleet-3d-policy.json").replace("\"min\": \"0\"", "\"min\": 0.5");
        assert!(Cond3DSpec::from_json_str(&bad_spec).is_err());
    }

    #[test]
    fn cond3d_fast_eval_matches_bigrat_at_large_denominators() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let fast = FastSpec3D::compile(&spec);

        let d1 = 10_000_000_000_000_000_003_i128;
        let d2 = 10_000_000_000_000_000_007_i128;
        let d3 = 10_000_000_000_000_000_009_i128;
        let samples = [
            Rat::ZERO,
            Rat::from_int(50),
            Rat::new(85 * d1 - 1, d1).unwrap(),
            Rat::new(85 * d2, d2).unwrap(),
            Rat::new(89 * d3 + d3 - 1, d3).unwrap(),
            Rat::from_int(95),
        ];
        for &x in &samples {
            for &y in &samples {
                for &z in &samples {
                    let ref_ans = spec.eval_point_exact(x, y, z);
                    let fast_ans = fast.eval_exact(&spec, x, y, z);
                    assert_eq!(
                        ref_ans.map(|(ri, vs)| (ri, vs.to_string())),
                        fast_ans.map(|(ri, vi)| (ri, fast.verdicts[vi].clone()))
                    );
                }
            }
        }
    }

    #[test]
    fn cond3d_csr_grid_knn_matches_bruteforce_exhaustively() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let mut st: u64 = 0x9123_4567_89AB_CDEF;
        let mut coords = Vec::with_capacity(600);
        for i in 0..600 {
            let rx = if i % 5 == 0 {
                (splitmix64(&mut st) % 20) as i128
            } else {
                (splitmix64(&mut st) % 101) as i128
            };
            let ry = (splitmix64(&mut st) % 101) as i128;
            let rz = (splitmix64(&mut st) % 101) as i128;
            coords.push((Rat::from_int(rx), Rat::from_int(ry), Rat::from_int(rz)));
        }
        let idx = Cond3DIndex::build_from_coords(spec, &coords).unwrap();

        let mut buf = [(0.0f64, 0u32); 5];
        for qi in 0..80 {
            let qx = Rat::new((splitmix64(&mut st) % 1000) as i128, 10).unwrap();
            let qy = Rat::new((splitmix64(&mut st) % 1000) as i128, 10).unwrap();
            let qz = Rat::new((splitmix64(&mut st) % 1000) as i128, 10).unwrap();
            let (v_idx, cnt) = idx
                .locate3d_knn_raw(qx, qy, qz, 5, &mut buf)
                .expect("in domain");

            let qxf = qx.to_f64();
            let qyf = qy.to_f64();
            let qzf = qz.to_f64();
            let mut brute: Vec<(f64, u32)> = idx
                .records
                .iter()
                .enumerate()
                .filter(|(_, r)| r.verdict_idx == Some(v_idx))
                .map(|(ri, r)| {
                    let dx = r.xf - qxf;
                    let dy = r.yf - qyf;
                    let dz = r.zf - qzf;
                    (dx * dx + dy * dy + dz * dz, ri as u32)
                })
                .collect();
            brute.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            brute.truncate(5);

            assert_eq!(cnt, brute.len(), "count mismatch on query {}", qi);
            for slot in 0..cnt {
                assert_eq!(
                    buf[slot].1, brute[slot].1,
                    "neighbor mismatch at query {}, slot {}",
                    qi, slot
                );
                assert!((buf[slot].0 - brute[slot].0).abs() <= 1e-12);
            }
        }
    }

    #[test]
    fn cond3d_diff_detects_flips_slabs_and_near_cliff() {
        let v1 = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let v2 = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-v2-policy.json")).unwrap();
        let recs = parse_records_3d_jsonl(&load_fixture("fleet-3d-records.jsonl"), &v1).unwrap();
        let diff = diff_cond3d(&v1, &v2, &recs, Rat::from_int(5), 25).unwrap();
        assert_eq!(diff.n_records, recs.len());
        assert!(diff.flipped_count > 0);
        assert!(!diff.transition_matrix.is_empty());
        assert!(!diff.slab_flips.is_empty());
        assert!(diff.newly_near_cliff_count > 0 || diff.still_near_cliff_count > 0);
        assert!(diff_cond3d(&v1, &v2, &recs, Rat::from_int(-1), 5).is_err());
    }

    #[test]
    fn cond3d_counterfactual_certifies_3d_diagonal_flip() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let recs = parse_records_3d_jsonl(&load_fixture("fleet-3d-records.jsonl"), &spec).unwrap();
        let idx = Cond3DIndex::build(spec, &recs).unwrap();

        let cf = idx
            .counterfactual3d(
                Rat::from_int(20),
                Rat::from_int(20),
                Rat::from_int(10),
                "shed",
                3,
            )
            .unwrap();
        assert!(cf.certified_target_regime);
        let tp = cf.target_point.unwrap();
        let (_, vi) = idx.eval_fast_exact(tp[0], tp[1], tp[2]).unwrap();
        assert_eq!(idx.verdicts[vi], "shed");
        assert!(cf.l2_dist.unwrap() > 0.0);
        assert_eq!(cf.neighbors.len(), 3);
        for n in &cf.neighbors {
            assert_eq!(n.verdict, "shed");
        }
        assert!(idx
            .counterfactual3d(
                Rat::from_int(20),
                Rat::from_int(20),
                Rat::from_int(10),
                "nonexistent",
                1
            )
            .is_err());
    }

    #[test]
    fn p0_fixes_preserve_rec_idx_strict_partial_counterfactual_and_corner_cliffs() {
        // 1. Outside-domain input rows must keep original caller rec_idx parity
        let fleet = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let coords = vec![
            (Rat::from_int(999), Rat::from_int(999), Rat::from_int(999)), // outside
            (Rat::from_int(20), Rat::from_int(20), Rat::from_int(10)),    // healthy -> caller idx 1
            (Rat::from_int(92), Rat::from_int(15), Rat::from_int(20)),    // shed    -> caller idx 2
        ];
        let idx = Cond3DIndex::build_from_coords(fleet.clone(), &coords).unwrap();
        let mut buf = [(0.0f64, 0u32); 2];
        let (_, c1) = idx
            .locate3d_knn_raw(
                Rat::from_int(20),
                Rat::from_int(20),
                Rat::from_int(10),
                2,
                &mut buf,
            )
            .unwrap();
        assert_eq!(c1, 1);
        assert_eq!(buf[0].1, 1);
        let (_, c2) = idx
            .locate3d_knn_raw(
                Rat::from_int(92),
                Rat::from_int(15),
                Rat::from_int(20),
                2,
                &mut buf,
            )
            .unwrap();
        assert_eq!(c2, 1);
        assert_eq!(buf[0].1, 2);

        // 2. Pinpoint & strict partial3d must never report false early-exit certainty
        let pinpoint_json = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "pinpoint-test",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "normal",
          "rules": [{"id": "pin", "verdict": "pinpoint", "when": "x >= 30 && x <= 30 && y >= 40 && y <= 40"}]
        }"#;
        let pin_idx =
            Cond3DIndex::build(Cond3DSpec::from_json_str(pinpoint_json).unwrap(), &[]).unwrap();
        let pin_part = pin_idx
            .partial3d(None, None, Some(Rat::from_int(50)))
            .unwrap();
        assert!(!pin_part.early_exit);
        assert!(pin_part
            .reachable_verdicts
            .contains(&"pinpoint".to_string()));

        let strict_json = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "strict-strip-test",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "secret",
          "rules": [
            {"id": "lx", "verdict": "a", "when": "x < 30"},
            {"id": "gx", "verdict": "a", "when": "x > 30"},
            {"id": "ly", "verdict": "a", "when": "y < 10"},
            {"id": "gy", "verdict": "a", "when": "y > 20"}
          ]
        }"#;
        let st_idx =
            Cond3DIndex::build(Cond3DSpec::from_json_str(strict_json).unwrap(), &[]).unwrap();
        let st_part = st_idx
            .partial3d(None, None, Some(Rat::from_int(50)))
            .unwrap();
        assert!(!st_part.early_exit);
        assert!(st_part.reachable_verdicts.contains(&"secret".to_string()));

        // 3. counterfactual3d certifies default verdict ("healthy") cleanly even with 0 indexed records
        let empty_fleet = Cond3DIndex::build(fleet, &[]).unwrap();
        let cf_def = empty_fleet
            .counterfactual3d(
                Rat::from_int(95),
                Rat::from_int(80),
                Rat::from_int(90),
                "healthy",
                1,
            )
            .unwrap();
        assert!(cf_def.certified_target_regime);
        let tp = cf_def.target_point.unwrap();
        assert_eq!(
            empty_fleet.verdicts[empty_fleet.eval_fast_exact(tp[0], tp[1], tp[2]).unwrap().1],
            "healthy"
        );

        // Micro-scale counterfactual domain [0, 1/10000]^3
        let micro_json = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "micro-cf",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "1/10000"},
          "axis_y": {"name": "y", "min": "0", "max": "1/10000"},
          "axis_z": {"name": "z", "min": "0", "max": "1/10000"},
          "default": "ok",
          "rules": [{"id": "hi", "verdict": "alert", "when": "x > 1/20000 && y > 1/20000"}]
        }"#;
        let micro_idx =
            Cond3DIndex::build(Cond3DSpec::from_json_str(micro_json).unwrap(), &[]).unwrap();
        let tiny_pt = Rat::new(1, 100_000).unwrap();
        let micro_cf = micro_idx
            .counterfactual3d(tiny_pt, tiny_pt, tiny_pt, "alert", 0)
            .unwrap();
        assert!(micro_cf.certified_target_regime);

        // 4. Corner & large-coeff cliffs detected by diff_cond3d
        let v1_box = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "corner-v1",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "ok",
          "rules": []
        }"#;
        let v2_corner = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "corner-v2",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "ok",
          "rules": [{"id": "c", "verdict": "alert", "when": "x >= 50 && y >= 50"}]
        }"#;
        let corner_rec = vec![Record3DInput {
            id: "c1".to_string(),
            x: Rat::from_int(49),
            y: Rat::from_int(49),
            z: Rat::from_int(50),
            tags: Vec::new(),
        }];
        let corner_diff = diff_cond3d(
            &Cond3DSpec::from_json_str(v1_box).unwrap(),
            &Cond3DSpec::from_json_str(v2_corner).unwrap(),
            &corner_rec,
            Rat::from_int(5),
            5,
        )
        .unwrap();
        assert_eq!(corner_diff.newly_near_cliff_count, 1);

        let v2_large = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "large-coeff-v2",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "ok",
          "rules": [{"id": "hi", "verdict": "alert", "when": "10000*x >= 500000"}]
        }"#;
        let large_diff = diff_cond3d(
            &Cond3DSpec::from_json_str(v1_box).unwrap(),
            &Cond3DSpec::from_json_str(v2_large).unwrap(),
            &corner_rec,
            Rat::from_int(5),
            5,
        )
        .unwrap();
        assert_eq!(large_diff.newly_near_cliff_count, 1);
    }

    #[test]
    fn anisotropic_grid_fuzz_matches_bruteforce_on_skew_zero_width_and_ties() {
        let mut records = Vec::with_capacity(600);
        // 1000:1 aspect ratio + zero-width axis (z = 0) + exact coordinate ties
        for i in 0..200 {
            let x = (i % 50) * 200; // [0..9800]
            let y = i / 50; // [0..3]
            records.push(CompactRecord3D {
                x: Rat::from_int(x),
                y: Rat::from_int(y),
                z: Rat::ZERO,
                xf: x as f64,
                yf: y as f64,
                zf: 0.0,
                verdict_idx: Some(0),
            });
            // Exact duplicate coordinate to exercise deterministic rec_idx tie-breaking
            records.push(CompactRecord3D {
                x: Rat::from_int(x),
                y: Rat::from_int(y),
                z: Rat::ZERO,
                xf: x as f64,
                yf: y as f64,
                zf: 0.0,
                verdict_idx: Some(0),
            });
        }
        // Negative / fractional slab records
        for i in 0..200 {
            let x = -5000 + i * 51;
            let y = (i % 7) - 3;
            let z = (i % 11) * 100;
            records.push(CompactRecord3D {
                x: Rat::from_int(x),
                y: Rat::from_int(y),
                z: Rat::from_int(z),
                xf: x as f64,
                yf: y as f64,
                zf: z as f64,
                verdict_idx: Some(0),
            });
        }
        let all_ids: Vec<u32> = (0..records.len() as u32).collect();
        let flat_ids: Vec<u32> = (0..400u32).collect();
        let bucket_all = VerdictBucket3D::build(all_ids.clone(), &records);
        let bucket_flat = VerdictBucket3D::build(flat_ids.clone(), &records);

        assert_eq!(bucket_flat.nz, 1);

        let queries = [
            (-10000.0, -50.0, -20.0),
            (4900.0, 1.5, 0.0),
            (9800.0, 3.0, 0.0),
            (12345.0, 99.0, 5000.0),
            (0.0, 0.0, 0.0),
            (-2500.5, 0.5, 500.0),
        ];
        for (qx, qy, qz) in queries {
            for k in [1usize, 5, 12] {
                let mut got = vec![(0.0f64, 0u32); k];
                let n_got = bucket_all.knn_raw(qx, qy, qz, k, &mut got);
                got.truncate(n_got);

                let mut bf: Vec<(f64, u32)> = all_ids
                    .iter()
                    .map(|&ri| {
                        let r = &records[ri as usize];
                        let dx = r.xf - qx;
                        let dy = r.yf - qy;
                        let dz = r.zf - qz;
                        (dx * dx + dy * dy + dz * dz, ri)
                    })
                    .collect();
                bf.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                bf.truncate(k);
                assert_eq!(got, bf, "mismatch for q=({}, {}, {}), k={}", qx, qy, qz, k);

                let mut got_flat = vec![(0.0f64, 0u32); k];
                let n_flat = bucket_flat.knn_raw(qx, qy, qz, k, &mut got_flat);
                got_flat.truncate(n_flat);
                let mut bf_flat: Vec<(f64, u32)> = flat_ids
                    .iter()
                    .map(|&ri| {
                        let r = &records[ri as usize];
                        let dx = r.xf - qx;
                        let dy = r.yf - qy;
                        let dz = r.zf - qz;
                        (dx * dx + dy * dy + dz * dz, ri)
                    })
                    .collect();
                bf_flat.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                bf_flat.truncate(k);
                assert_eq!(
                    got_flat, bf_flat,
                    "flat mismatch for q=({}, {}, {}), k={}",
                    qx, qy, qz, k
                );
            }
        }
    }

    #[test]
    fn streaming_diff_jsonl_and_coords_and_slab_partition_match_dom() {
        let old_spec = Cond3DSpec::from_json_str(
            r#"{
              "schema": "graphula-lookup.cond3d/v1",
              "graph_id": "diff-parity-v1",
              "output": "verdict",
              "axis_x": {"name": "load", "min": "0", "max": "100"},
              "axis_y": {"name": "err", "min": "0", "max": "100"},
              "axis_z": {"name": "age", "min": "0", "max": "100"},
              "default": "ok",
              "rules": [
                {"id": "r1", "verdict": "shed", "when": "age >= 80"},
                {"id": "r2", "verdict": "throttle", "when": "load + err >= 100"}
              ]
            }"#,
        )
        .unwrap();
        let new_spec = Cond3DSpec::from_json_str(
            r#"{
              "schema": "graphula-lookup.cond3d/v1",
              "graph_id": "diff-parity-v2",
              "output": "verdict",
              "axis_x": {"name": "load", "min": "0", "max": "100"},
              "axis_y": {"name": "err", "min": "0", "max": "100"},
              "axis_z": {"name": "age", "min": "0", "max": "100"},
              "default": "ok",
              "rules": [
                {"id": "r1", "verdict": "shed", "when": "age >= 70"},
                {"id": "r2", "verdict": "throttle", "when": "load + err >= 90"}
              ]
            }"#,
        )
        .unwrap();

        let bps = new_spec.critical_z_breakpoints().unwrap();
        let linear_slab = |z: Rat| -> Option<(usize, Rat, Rat)> {
            for i in 0..(bps.len() - 1) {
                let lo = bps[i];
                let hi = bps[i + 1];
                let is_last = i + 2 == bps.len();
                if z >= lo && (z < hi || (is_last && z == hi)) {
                    return Some((i, lo, hi));
                }
            }
            None
        };
        for &bp in &bps {
            assert_eq!(new_spec.z_slab_for(&bps, bp), linear_slab(bp));
        }
        for z in [0, 35, 69, 70, 71, 80, 100] {
            let zr = Rat::from_int(z);
            assert_eq!(new_spec.z_slab_for(&bps, zr), linear_slab(zr));
        }

        let jsonl = concat!(
            r#"{"id":"r_0","load":50,"err":45,"age":10,"extra":{"nested":[1,true,null]}}"#,
            "\n",
            r#"{"id":"r_1","x":10,"y":10,"z":75,"tags":["edge","test"]}"#,
            "\n",
            r#"{"id":"r_2","load":"20/1","err":20,"age":10,"extra_float":1.25}"#,
            "\n",
            r#"{"id":"r_3","load":120,"err":10,"age":10}"#,
            "\n"
        );
        let parsed = parse_records_3d_jsonl(jsonl, &new_spec).unwrap();
        let dom_rep = diff_cond3d(&old_spec, &new_spec, &parsed, Rat::from_int(5), 10).unwrap();
        let stream_rep =
            diff_cond3d_jsonl(&old_spec, &new_spec, jsonl, Rat::from_int(5), 10).unwrap();
        assert_eq!(
            dom_rep.to_json().to_json_string(),
            stream_rep.to_json().to_json_string()
        );
        assert_eq!(stream_rep.flipped_count, 2);

        let xs: Vec<Rat> = parsed.iter().map(|r| r.x).collect();
        let ys: Vec<Rat> = parsed.iter().map(|r| r.y).collect();
        let zs: Vec<Rat> = parsed.iter().map(|r| r.z).collect();
        let coord_rep =
            diff_cond3d_coords(&old_spec, &new_spec, &xs, &ys, &zs, Rat::from_int(5), 10).unwrap();
        assert_eq!(
            dom_rep.to_json().to_json_string(),
            coord_rep.to_json().to_json_string()
        );

        for bad in [
            r#"{"id":"f","load":1.5,"err":10,"age":10}"#,
            r#"{"load":10,"err":10,"age":10}"#,
            r#"{"id":"m","load":10,"err":10}"#,
            r#"{"id":"t","load":10,"err":10,"age":10,"tags":[123]}"#,
            r#"{"id":"tr","load":10,"err":10,"age":10} trailing"#,
        ] {
            assert!(parse_records_3d_jsonl(bad, &new_spec).is_err());
            assert!(diff_cond3d_jsonl(&old_spec, &new_spec, bad, Rat::from_int(5), 5).is_err());
        }
    }

    #[test]
    fn rare_bucket_3d_flat_scan_and_selectivity_tag_filter_match_bruteforce() {
        let spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let mut inputs = Vec::new();
        // 300 records in healthy with "common" (+ 3 with "rare_tag")
        for i in 0..300usize {
            let mut tags = vec!["common".to_string()];
            if i == 11 || i == 99 || i == 222 {
                tags.push("rare_tag".to_string());
            }
            inputs.push(Record3DInput {
                id: format!("h_{}", i),
                x: Rat::new((50 + (i % 200)) as i128, 10).unwrap(),
                y: Rat::new((50 + (i % 150)) as i128, 10).unwrap(),
                z: Rat::new((50 + (i % 100)) as i128, 10).unwrap(),
                tags,
            });
        }
        // 30 rare-bucket records in shed all carrying "common"
        for i in 0..30usize {
            inputs.push(Record3DInput {
                id: format!("s_{}", i),
                x: Rat::new((910 + (i % 8) * 10) as i128, 10).unwrap(),
                y: Rat::new((100 + (i % 10) * 10) as i128, 10).unwrap(),
                z: Rat::new((100 + (i % 5) * 10) as i128, 10).unwrap(),
                tags: vec!["common".to_string()],
            });
        }
        let idx = Cond3DIndex::build(spec, &inputs).unwrap();
        let shed_vi = idx.verdicts.iter().position(|v| v == "shed").unwrap();
        assert_eq!(idx.buckets[shed_vi].nx, 1);
        assert_eq!(idx.buckets[shed_vi].ny, 1);
        assert_eq!(idx.buckets[shed_vi].nz, 1);

        // Flat scan k-NN parity
        let mut got = [(0.0f64, 0u32); 6];
        let (_, cnt) = idx
            .locate3d_knn_raw(
                Rat::from_int(94),
                Rat::from_int(14),
                Rat::from_int(12),
                6,
                &mut got,
            )
            .unwrap();
        assert_eq!(cnt, 6);
        let (qxf, qyf, qzf) = (94.0f64, 14.0f64, 12.0f64);
        let mut bf: Vec<(f64, u32)> = idx.buckets[shed_vi]
            .rec_indices
            .iter()
            .map(|&ri| {
                let r = &idx.records[ri as usize];
                (
                    (r.xf - qxf).powi(2) + (r.yf - qyf).powi(2) + (r.zf - qzf).powi(2),
                    ri,
                )
            })
            .collect();
        bf.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        bf.truncate(6);
        assert_eq!(&got[..cnt], bf.as_slice());

        // Rare-tag on large bucket
        let rare = idx
            .locate3d_filtered(
                Rat::from_int(15),
                Rat::from_int(12),
                Rat::from_int(10),
                5,
                Some("rare_tag"),
            )
            .unwrap();
        assert_eq!(rare.neighbors.len(), 3);
        assert_eq!(rare.cliff_violations, 0);

        // Common-tag on rare bucket
        let common = idx
            .locate3d_filtered(
                Rat::from_int(94),
                Rat::from_int(14),
                Rat::from_int(12),
                5,
                Some("common"),
            )
            .unwrap();
        assert_eq!(common.neighbors.len(), 5);
        assert_eq!(common.cliff_violations, 0);

        // Unknown tag
        let miss = idx
            .locate3d_filtered(
                Rat::from_int(94),
                Rat::from_int(14),
                Rat::from_int(12),
                5,
                Some("no_such_tag"),
            )
            .unwrap();
        assert!(miss.neighbors.is_empty());
    }

    #[test]
    fn cond3d_update_spec_matches_fresh_build_and_reuses_untouched_buckets() {
        let base_spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let mut st: u64 = 0x517C_C1B7_2722_0A95;
        let mut inputs = Vec::with_capacity(2000);
        for i in 0..2000usize {
            let x = Rat::new((splitmix64(&mut st) % 1200) as i128 - 100, 10).unwrap();
            let y = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            let z = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            inputs.push(Record3DInput {
                id: format!("rec_{}", i),
                x,
                y,
                z,
                tags: vec![],
            });
        }

        // 1. Axis mismatch must fail closed without mutating self
        let mut idx_keep = Cond3DIndex::build(base_spec.clone(), &inputs).unwrap();
        let mut bad_axis = base_spec.clone();
        bad_axis.axis_x = "err_x".to_string();
        assert!(idx_keep.update_spec(bad_axis).is_err());
        assert_eq!(idx_keep.spec.graph_id, base_spec.graph_id);

        // 2. Identical / zero-flip update reuses all buckets
        let rep_noop = idx_keep.update_spec(base_spec.clone()).unwrap();
        assert_eq!(rep_noop.records_flipped, 0);
        assert_eq!(rep_noop.buckets_reused, rep_noop.buckets_total);
        assert_eq!(rep_noop.buckets_rebuilt, 0);

        // 3. Threshold + oblique slope shift (fleet v1 -> v2) matches fresh build bit-for-bit
        let v2_spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-v2-policy.json")).unwrap();
        let mut inc_idx = Cond3DIndex::build(base_spec.clone(), &inputs).unwrap();
        let rep_v2 = inc_idx.update_spec(v2_spec.clone()).unwrap();
        let fresh_v2 = Cond3DIndex::build(v2_spec.clone(), &inputs).unwrap();
        assert_eq!(inc_idx.in_domain_count(), fresh_v2.in_domain_count());
        assert_eq!(
            inc_idx.outside_scope_count(),
            fresh_v2.outside_scope_count()
        );
        assert_eq!(inc_idx.verdicts, fresh_v2.verdicts);
        assert!(rep_v2.records_flipped > 0);
        assert!(rep_v2.cells_skipped_locked > 0);
        for (ri, (a, b)) in inc_idx
            .records
            .iter()
            .zip(fresh_v2.records.iter())
            .enumerate()
        {
            assert_eq!(a.verdict_idx, b.verdict_idx, "record {} mismatch", ri);
        }

        let mut buf_a = [(0.0f64, 0u32); 5];
        let mut buf_b = [(0.0f64, 0u32); 5];
        for _ in 0..100 {
            let qx = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            let qy = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            let qz = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            let a = inc_idx.locate3d_knn_raw(qx, qy, qz, 5, &mut buf_a);
            let b = fresh_v2.locate3d_knn_raw(qx, qy, qz, 5, &mut buf_b);
            assert_eq!(a, b);
            if let Some((_, cnt)) = a {
                assert_eq!(&buf_a[..cnt], &buf_b[..cnt]);
            }
        }

        // 4. Add a new verdict & expand domain, then remove it & shrink domain
        let added_json = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "fleet-expanded",
          "output": "verdict",
          "axis_x": {"name": "error_rate", "min": "-10", "max": "110"},
          "axis_y": {"name": "latency", "min": "0", "max": "100"},
          "axis_z": {"name": "queue_depth", "min": "0", "max": "100"},
          "default": "healthy",
          "rules": [
            {"id": "crit", "verdict": "aaa_critical", "when": "error_rate >= 95 && queue_depth >= 80"},
            {"id": "shed", "verdict": "shed", "when": "error_rate >= 85"}
          ]
        }"#;
        let added_spec = Cond3DSpec::from_json_str(added_json).unwrap();
        let rep_add = inc_idx.update_spec(added_spec.clone()).unwrap();
        let fresh_add = Cond3DIndex::build(added_spec, &inputs).unwrap();
        assert_eq!(inc_idx.verdicts, fresh_add.verdicts);
        assert_eq!(inc_idx.in_domain_count(), fresh_add.in_domain_count());
        assert_eq!(
            inc_idx.outside_scope_count(),
            fresh_add.outside_scope_count()
        );
        assert!(rep_add.buckets_rebuilt >= 1);
        for (ri, (a, b)) in inc_idx
            .records
            .iter()
            .zip(fresh_add.records.iter())
            .enumerate()
        {
            assert_eq!(a.verdict_idx, b.verdict_idx, "expanded rec {} mismatch", ri);
        }

        // Shrink back & drop aaa_critical
        let shrunk_spec = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        inc_idx.update_spec(shrunk_spec.clone()).unwrap();
        let fresh_shrunk = Cond3DIndex::build(shrunk_spec, &inputs).unwrap();
        assert_eq!(inc_idx.verdicts, fresh_shrunk.verdicts);
        assert_eq!(inc_idx.in_domain_count(), fresh_shrunk.in_domain_count());
        assert_eq!(
            inc_idx.outside_scope_count(),
            fresh_shrunk.outside_scope_count()
        );
        for (ri, (a, b)) in inc_idx
            .records
            .iter()
            .zip(fresh_shrunk.records.iter())
            .enumerate()
        {
            assert_eq!(a.verdict_idx, b.verdict_idx, "shrunk rec {} mismatch", ri);
        }
    }

    #[test]
    fn cond3d_box_query_fast_path_interval_false_pos_seam_and_fuzz() {
        let fleet = Cond3DSpec::from_json_str(&load_fixture("fleet-3d-policy.json")).unwrap();
        let idx = Cond3DIndex::build(fleet, &[]).unwrap();

        // 1. Interior invariant box locks immediately via interval fast path
        let inv = idx
            .box_query3d(
                Rat::from_int(10),
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(20),
                Rat::from_int(5),
                Rat::from_int(15),
            )
            .unwrap();
        assert_eq!(inv.status, "invariant");
        assert!(inv.invariant);
        assert!(!inv.escalate);
        assert!(inv.fast_path_locked);
        assert_eq!(inv.verdict.as_deref(), Some("healthy"));
        assert_eq!(inv.box_entropy_bits, 0.0);

        // 2. Cliff-straddling box around error_rate = 85 returns ~50/50 volume share
        let strad = idx
            .box_query3d(
                Rat::from_int(80),
                Rat::from_int(90),
                Rat::from_int(10),
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(20),
            )
            .unwrap();
        assert_eq!(strad.status, "cliff_straddling");
        assert!(!strad.invariant);
        assert!(strad.escalate);
        assert!(!strad.crossing_rules.is_empty());
        assert!(strad.box_entropy_bits > 0.5);
        let sum_sh: f64 = strad.verdict_shares.values().sum();
        assert!((sum_sh - 1.0).abs() < 1e-4, "sum={}", sum_sh);

        // 3. Interval-false-positive test: both clauses x >= 60 and y >= 60 are Mixed in x+y <= 100
        // over [50, 70] x [50, 70] — wait: rule is x + y >= 150 && x >= 55 && y >= 55!
        // On [50, 70] x [50, 70] x [0, 10], max(x+y) = 140 < 150 (always false).
        // Better: two clauses `x - y >= 40` and `y - x >= 40` (contradictory inside [0, 60]^2!).
        let fp_json = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "interval-fp",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "safe",
          "rules": [
            {"id": "contradict", "verdict": "alert", "when": "x - y >= 40 && y - x >= 40"}
          ]
        }"#;
        let fp_idx = Cond3DIndex::build(Cond3DSpec::from_json_str(fp_json).unwrap(), &[]).unwrap();
        let fp_rep = fp_idx
            .box_query3d(
                Rat::from_int(0),
                Rat::from_int(60),
                Rat::from_int(0),
                Rat::from_int(60),
                Rat::from_int(0),
                Rat::from_int(10),
            )
            .unwrap();
        assert!(!fp_rep.fast_path_locked);
        assert!(fp_rep.invariant);
        assert!(!fp_rep.escalate);
        assert_eq!(fp_rep.verdict.as_deref(), Some("safe"));

        // 4. Strict-inequality zero-measure seam must NOT report invariant
        let seam_json = r#"{
          "schema": "graphula-lookup.cond3d/v1",
          "graph_id": "strict-seam",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "axis_z": {"name": "z", "min": "0", "max": "100"},
          "default": "seam_hit",
          "rules": [
            {"id": "lo", "verdict": "ok", "when": "x < 50"},
            {"id": "hi", "verdict": "ok", "when": "x > 50"}
          ]
        }"#;
        let seam_idx =
            Cond3DIndex::build(Cond3DSpec::from_json_str(seam_json).unwrap(), &[]).unwrap();
        let seam_rep = seam_idx
            .box_query3d(
                Rat::from_int(40),
                Rat::from_int(60),
                Rat::from_int(10),
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(20),
            )
            .unwrap();
        assert!(!seam_rep.invariant);
        assert!(seam_rep.escalate);
        assert!(seam_rep
            .reachable_verdicts
            .contains(&"seam_hit".to_string()));

        // 5. Degenerate 0D, 1D, 2D boxes + partial OOS + invalid bounds
        let p0 = idx
            .box_query3d(
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
            )
            .unwrap();
        assert!(p0.invariant);
        let p1 = idx
            .box_query3d(
                Rat::from_int(80),
                Rat::from_int(90),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
            )
            .unwrap();
        assert!(!p1.invariant);
        assert!(p1.escalate);
        let p2 = idx
            .box_query3d(
                Rat::from_int(80),
                Rat::from_int(90),
                Rat::from_int(10),
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(10),
            )
            .unwrap();
        assert!(!p2.invariant);
        assert!(p2.escalate);
        let part_oos = idx
            .box_query3d(
                Rat::from_int(-5),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(20),
            )
            .unwrap();
        assert!(part_oos.partially_outside_domain);
        assert!(!part_oos.invariant);
        assert!(idx
            .box_query3d(
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(0),
                Rat::from_int(10),
                Rat::from_int(0),
                Rat::from_int(10),
            )
            .is_err());

        // 6. Randomized 200-box dense verification: strictly 0 false invariances
        let mut st: u64 = 0xB0C5_3D00_2026_1218;
        for bi in 0..200usize {
            let cx = (splitmix64(&mut st) % 1001) as i128;
            let cy = (splitmix64(&mut st) % 1001) as i128;
            let cz = (splitmix64(&mut st) % 1001) as i128;
            let rx = ((splitmix64(&mut st) % 120) + 1) as i128;
            let ry = ((splitmix64(&mut st) % 120) + 1) as i128;
            let rz = ((splitmix64(&mut st) % 120) + 1) as i128;
            let x0 = Rat::new((cx - rx).max(0), 10).unwrap();
            let x1 = Rat::new((cx + rx).min(1000), 10).unwrap();
            let y0 = Rat::new((cy - ry).max(0), 10).unwrap();
            let y1 = Rat::new((cy + ry).min(1000), 10).unwrap();
            let z0 = Rat::new((cz - rz).max(0), 10).unwrap();
            let z1 = Rat::new((cz + rz).min(1000), 10).unwrap();
            let rep = idx.box_query3d(x0, x1, y0, y1, z0, z1).unwrap();
            if rep.invariant {
                let want = rep.verdict.as_deref().unwrap();
                for ix in 0..=2i128 {
                    for iy in 0..=2i128 {
                        for iz in 0..=2i128 {
                            let tx = x0
                                .checked_add(
                                    x1.checked_sub(x0)
                                        .unwrap()
                                        .checked_mul(Rat::new(ix, 2).unwrap())
                                        .unwrap(),
                                )
                                .unwrap();
                            let ty = y0
                                .checked_add(
                                    y1.checked_sub(y0)
                                        .unwrap()
                                        .checked_mul(Rat::new(iy, 2).unwrap())
                                        .unwrap(),
                                )
                                .unwrap();
                            let tz = z0
                                .checked_add(
                                    z1.checked_sub(z0)
                                        .unwrap()
                                        .checked_mul(Rat::new(iz, 2).unwrap())
                                        .unwrap(),
                                )
                                .unwrap();
                            let (_, vi) = idx.eval_fast_exact(tx, ty, tz).unwrap();
                            assert_eq!(
                                idx.verdicts[vi], want,
                                "false 3D invariance box {} at ({}, {}, {})",
                                bi, tx, ty, tz
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cond3d_strict_slice_preserves_edge_strict_and_seam_cliff_distance_zero() {
        let raw = r#"{
            "schema": "graphula-lookup.cond3d/v1",
            "graph_id": "strict-seam-3d",
            "output": "verdict",
            "axis_x": {"name": "x", "min": "0", "max": "100"},
            "axis_y": {"name": "y", "min": "0", "max": "100"},
            "axis_z": {"name": "z", "min": "0", "max": "100"},
            "default": "seam",
            "rules": [
                {"id": "lo", "verdict": "low", "when": "x < 50"},
                {"id": "hi", "verdict": "high", "when": "x > 50"}
            ]
        }"#;
        let spec = Cond3DSpec::from_json_str(raw).unwrap();
        let slice = spec.slice_at_z(Rat::from_int(50)).unwrap();
        assert!(
            slice
                .to_graphula_json()
                .to_json_string()
                .contains("\"edge_strict\""),
            "expected edge_strict on strict 3D slice"
        );
        assert_eq!(
            slice.classify_exact(Rat::from_int(50), Rat::from_int(50)),
            None
        );

        let idx = Cond3DIndex::build(spec, &[]).unwrap();
        let loc = idx
            .locate3d(Rat::from_int(50), Rat::from_int(50), Rat::from_int(50), 1)
            .unwrap();
        assert_eq!(loc.verdict.as_deref(), Some("seam"));
        assert_eq!(
            loc.slice_cliff_dist,
            Some(0.0),
            "point on 1D strict seam must report slice_cliff_dist=0.0, got {:?}",
            loc
        );
        assert!(
            matches!(
                loc.slice_nearest_verdict.as_deref(),
                Some("low") | Some("high")
            ),
            "expected adjacent seam verdict, got {:?}",
            loc.slice_nearest_verdict
        );
    }
}
