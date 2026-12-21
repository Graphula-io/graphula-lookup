use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::time::Instant;

use crate::atlas::{Atlas2D, BoxQueryReport, ConvexQueryReport, PartialAxis, RegimePolygon};
use crate::error::LookupError;
use crate::json::{parse_json, write_escaped_str, JsonValue};
use crate::rational::{rat_to_string, Rat};

pub const LOOKUP_SCHEMA_V1: &str = "graphula-lookup/v1";
pub(crate) const RARE_BUCKET_FLAT_THRESHOLD: usize = 256;

/// Allocate per-axis grid cell counts using continuous logarithmic water-filling so cell
/// aspect ratios match coordinate spans while freezing zero/thin axes at 1 and capping total cells.
pub(crate) fn allocate_anisotropic_grid(
    target_cells: f64,
    spans: &[f64],
    max_cells: usize,
    max_axis: usize,
) -> Vec<usize> {
    let d = spans.len();
    let mut dims = vec![1usize; d];
    if d == 0 || max_cells <= 1 || max_axis <= 1 {
        return dims;
    }
    let budget = target_cells.clamp(1.0, max_cells as f64);
    let max_span = spans
        .iter()
        .copied()
        .filter(|s| s.is_finite() && *s > 0.0)
        .fold(0.0f64, f64::max);
    if max_span <= 0.0 {
        return dims;
    }
    let mut active = vec![false; d];
    for i in 0..d {
        let s = spans[i];
        if s.is_finite() && s > 1e-12 * max_span {
            active[i] = true;
        }
    }
    let mut rem_budget = budget;
    loop {
        let mut k = 0usize;
        let mut log_sum = 0.0f64;
        for i in 0..d {
            if active[i] {
                k += 1;
                log_sum += spans[i].ln();
            }
        }
        if k == 0 {
            break;
        }
        let scale = (rem_budget.ln() - log_sum) / (k as f64);
        let mut froze = false;
        let mut min_u = f64::INFINITY;
        let mut min_idx = None;
        let mut max_u = 0.0f64;
        let mut max_idx = None;
        for i in 0..d {
            if !active[i] {
                continue;
            }
            let u = (spans[i].ln() + scale).exp();
            if u <= 1.0 && u < min_u {
                min_u = u;
                min_idx = Some(i);
            }
            if u >= (max_axis as f64) && u > max_u {
                max_u = u;
                max_idx = Some(i);
            }
        }
        if let Some(idx) = min_idx {
            dims[idx] = 1;
            active[idx] = false;
            froze = true;
        } else if let Some(idx) = max_idx {
            dims[idx] = max_axis;
            active[idx] = false;
            rem_budget = (rem_budget / (max_axis as f64)).max(1.0);
            froze = true;
        }
        if !froze {
            for i in 0..d {
                if active[i] {
                    let u = (spans[i].ln() + scale).exp();
                    dims[i] = (u.round() as usize).clamp(1, max_axis);
                }
            }
            break;
        }
    }
    loop {
        let prod: usize = dims
            .iter()
            .copied()
            .fold(1usize, |a, b| a.saturating_mul(b));
        if prod <= max_cells {
            break;
        }
        if let Some((idx, _)) = dims.iter().enumerate().max_by_key(|&(_, &v)| v) {
            if dims[idx] <= 1 {
                break;
            }
            dims[idx] = (dims[idx] / 2).max(1);
        } else {
            break;
        }
    }
    dims
}

#[inline]
pub(crate) fn clamp_bin_f64(val: f64, min_f: f64, inv_step: f64, grid_n: usize) -> usize {
    if inv_step == 0.0 || grid_n <= 1 {
        0
    } else {
        let raw = ((val - min_f) * inv_step).floor() as isize;
        raw.clamp(0, (grid_n as isize) - 1) as usize
    }
}

#[inline]
pub(crate) fn cell_bounds_f64(
    idx: usize,
    n: usize,
    min_f: f64,
    max_f: f64,
    step: f64,
) -> (f64, f64) {
    let c_lo = min_f + (idx as f64) * step;
    let c_hi = if idx + 1 >= n {
        max_f.max(min_f + (n as f64) * step)
    } else {
        min_f + ((idx + 1) as f64) * step
    };
    (c_lo, c_hi)
}

#[inline]
pub(crate) fn axis_gap_sq_f64(
    q: f64,
    idx: usize,
    n: usize,
    min_f: f64,
    max_f: f64,
    step: f64,
    pad: f64,
) -> f64 {
    let (c0_raw, c1_raw) = cell_bounds_f64(idx, n, min_f, max_f, step);
    let c0 = c0_raw - pad;
    let c1 = c1_raw + pad;
    let d = if q < c0 {
        c0 - q
    } else if q > c1 {
        q - c1
    } else {
        0.0
    };
    d * d
}

#[derive(Debug, Clone)]
pub struct RecordInput {
    pub id: String,
    pub x: Rat,
    pub y: Rat,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
enum IdStore {
    Explicit(Vec<String>),
    Synthetic,
}

impl IdStore {
    #[inline]
    fn get(&self, idx: usize) -> String {
        match self {
            Self::Explicit(v) => v[idx].clone(),
            Self::Synthetic => format!("r_{}", idx),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CompactRecord {
    x: Rat,
    y: Rat,
    xf: f64,
    yf: f64,
    regime_idx: Option<usize>,
    cliff_dist: f64,
    cliff_edge_idx: usize,
}

#[derive(Debug, Clone)]
struct RegimeBucket {
    record_indices: Vec<u32>,
    /// Sorted ascending by `(cliff_dist, record_idx)`.
    cliff_sorted: Vec<(f64, u32)>,
    /// Adaptive anisotropic `nx * ny` Compressed Sparse Row spatial index with SoA coordinates.
    nx: usize,
    ny: usize,
    cell_offsets: Vec<u32>,
    xs: Vec<f64>,
    ys: Vec<f64>,
    cell_rec_indices: Vec<u32>,
    x_min_f: f64,
    x_max_f: f64,
    y_min_f: f64,
    y_max_f: f64,
    step_x: f64,
    step_y: f64,
    inv_step_x: f64,
    inv_step_y: f64,
    pad_x: f64,
    pad_y: f64,
}

impl RegimeBucket {
    #[inline]
    fn cell_coords(&self, xf: f64, yf: f64) -> (usize, usize) {
        (
            clamp_bin_f64(xf, self.x_min_f, self.inv_step_x, self.nx),
            clamp_bin_f64(yf, self.y_min_f, self.inv_step_y, self.ny),
        )
    }

    #[inline]
    fn cell_min_dist_sq(&self, qx: f64, qy: f64, cx: usize, cy: usize) -> f64 {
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
        )
    }
}

/// Stable 8-pass 8-bit LSD radix sort on `(cliff_dist >= 0, rec_idx)`.
/// When `items` enters ordered by ascending `rec_idx`, stability preserves exact `(cliff_dist, rec_idx)` order.
fn radix_sort_cliff_sorted(items: &mut Vec<(f64, u32)>) {
    if items.len() < 256 {
        items.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        return;
    }
    let n = items.len();
    let mut scratch = vec![(0.0f64, 0u32); n];
    let mut in_items = true;

    for pass in 0..8_usize {
        let shift = pass * 8;
        let mut counts = [0usize; 256];
        {
            let src = if in_items {
                items.as_slice()
            } else {
                scratch.as_slice()
            };
            for &(d, _) in src {
                let bits = if d <= 0.0 { 0u64 } else { d.to_bits() };
                counts[((bits >> shift) & 0xff) as usize] += 1;
            }
        }
        // Skip pass cleanly if every key shares the exact same byte.
        if counts.contains(&n) {
            continue;
        }
        let mut offsets = [0usize; 256];
        let mut sum = 0usize;
        for b in 0..256 {
            offsets[b] = sum;
            sum += counts[b];
        }
        if in_items {
            for &item in items.iter() {
                let bits = if item.0 <= 0.0 {
                    0u64
                } else {
                    item.0.to_bits()
                };
                let bucket = ((bits >> shift) & 0xff) as usize;
                scratch[offsets[bucket]] = item;
                offsets[bucket] += 1;
            }
        } else {
            for &item in scratch.iter() {
                let bits = if item.0 <= 0.0 {
                    0u64
                } else {
                    item.0.to_bits()
                };
                let bucket = ((bits >> shift) & 0xff) as usize;
                items[offsets[bucket]] = item;
                offsets[bucket] += 1;
            }
        }
        in_items = !in_items;
    }

    if !in_items {
        *items = scratch;
    }
}

#[inline]
fn insert_sorted_knn(
    best: &mut Vec<(f64, u32)>,
    kth_sq: &mut f64,
    k: usize,
    dsq: f64,
    rec_idx: u32,
) {
    if best.len() < k || dsq < *kth_sq || (dsq == *kth_sq && rec_idx < best[k - 1].1) {
        let mut pos = best.len();
        while pos > 0 {
            let prev = best[pos - 1];
            if dsq < prev.0 || (dsq == prev.0 && rec_idx < prev.1) {
                pos -= 1;
            } else {
                break;
            }
        }
        if best.len() < k {
            best.insert(pos, (dsq, rec_idx));
        } else if pos < k {
            best.copy_within(pos..k - 1, pos + 1);
            best[pos] = (dsq, rec_idx);
        }
        if best.len() == k {
            *kth_sq = best[k - 1].0;
        }
    }
}

#[derive(Debug, Clone)]
pub struct NeighborMatch {
    pub id: String,
    pub x: String,
    pub y: String,
    pub regime_id: usize,
    pub verdict: String,
    pub dist_l2: f64,
    pub cliff_dist: f64,
}

#[derive(Debug, Clone)]
pub struct LocateReport {
    pub status: String,
    pub regime_id: Option<usize>,
    pub verdict: Option<String>,
    pub crowd_k: usize,
    pub nearest_cliff_dist: Option<f64>,
    pub nearest_cliff_target_verdict: Option<String>,
    pub cliff_violations: usize,
    pub neighbors: Vec<NeighborMatch>,
}

#[derive(Debug, Clone)]
pub struct PartialIntervalOut {
    pub regime_id: usize,
    pub verdict: String,
    pub lo: String,
    pub hi: String,
    pub crowd_k: usize,
}

#[derive(Debug, Clone)]
pub struct CliffThresholdOut {
    pub at: String,
    pub from_verdict: String,
    pub to_verdict: String,
}

#[derive(Debug, Clone)]
pub struct PartialReport {
    pub status: String,
    pub early_exit: bool,
    pub known_axis: String,
    pub known_value: String,
    pub missing_axis: Option<String>,
    pub verdict: Option<String>,
    pub possible_verdicts: Vec<String>,
    pub crowd_k_union: usize,
    pub conditional_entropy_bits: f64,
    pub crossing_intervals: Vec<PartialIntervalOut>,
    pub cliff_thresholds: Vec<CliffThresholdOut>,
}

#[derive(Debug, Clone)]
pub struct CliffBandHit {
    pub id: String,
    pub x: String,
    pub y: String,
    pub regime_id: usize,
    pub verdict: String,
    pub target_verdict: String,
    pub cliff_dist: f64,
}

#[derive(Debug, Clone)]
pub struct CliffBandReport {
    pub status: String,
    pub eps: String,
    pub total_hits: usize,
    pub hits: Vec<CliffBandHit>,
}

#[derive(Debug, Clone)]
pub struct CounterfactualReport {
    pub status: String,
    pub already_in_target: bool,
    pub source_regime_id: Option<usize>,
    pub source_verdict: Option<String>,
    pub target_regime_id: Option<usize>,
    pub target_verdict: String,
    pub target_point: Option<[String; 2]>,
    pub delta: Option<[f64; 2]>,
    pub l2_dist: Option<f64>,
    pub l1_dist: Option<f64>,
    pub certified_target_regime: bool,
    pub neighbors: Vec<NeighborMatch>,
}

#[derive(Debug, Clone)]
pub struct PolicyUpdateReport {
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

impl PolicyUpdateReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("policy_update".to_string()),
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

fn regime_contains_cell_box_conservative(
    r: &RegimePolygon,
    bx0: f64,
    bx1: f64,
    by0: f64,
    by1: f64,
) -> bool {
    let rx0 = r.x_min.to_f64();
    let rx1 = r.x_max.to_f64();
    let ry0 = r.y_min.to_f64();
    let ry1 = r.y_max.to_f64();
    let mx = 64.0 * f64::EPSILON * (rx1 - rx0).abs().max(rx0.abs()).max(rx1.abs()).max(1.0);
    let my = 64.0 * f64::EPSILON * (ry1 - ry0).abs().max(ry0.abs()).max(ry1.abs()).max(1.0);
    if bx0 <= rx0 + mx || bx1 >= rx1 - mx || by0 <= ry0 + my || by1 >= ry1 - my {
        return false;
    }
    for hs in &r.half_spaces {
        let af = hs.a as f64;
        let bf = hs.b as f64;
        let cf = hs.c as f64;
        let px = if af >= 0.0 { bx1 } else { bx0 };
        let py = if bf >= 0.0 { by1 } else { by0 };
        let val = af * px + bf * py - cf;
        let err = 64.0
            * f64::EPSILON
            * (af.abs() * bx0.abs().max(bx1.abs())
                + bf.abs() * by0.abs().max(by1.abs())
                + cf.abs()
                + 1.0);
        if !val.is_finite() || !err.is_finite() || val + err >= 0.0 {
            return false;
        }
    }
    true
}

fn canon_cliffs<'a>(
    atlas: &'a Atlas2D,
    r: &RegimePolygon,
) -> Vec<([Rat; 2], [Rat; 2], &'a str, &'a str)> {
    let mut v: Vec<([Rat; 2], [Rat; 2], &'a str, &'a str)> = r
        .verdict_cliff_indices
        .iter()
        .map(|&ci| {
            let c = &atlas.cliffs[ci];
            let (p0, p1) = if c.p0 <= c.p1 {
                (c.p0, c.p1)
            } else {
                (c.p1, c.p0)
            };
            let (lv, rv) = if c.left_verdict <= c.right_verdict {
                (c.left_verdict.as_str(), c.right_verdict.as_str())
            } else {
                (c.right_verdict.as_str(), c.left_verdict.as_str())
            };
            (p0, p1, lv, rv)
        })
        .collect();
    v.sort();
    v
}

fn regime_cliffs_match(
    old_atlas: &Atlas2D,
    old_r: &RegimePolygon,
    new_atlas: &Atlas2D,
    new_r: &RegimePolygon,
) -> bool {
    if old_r.verdict != new_r.verdict
        || old_r.verdict_cliff_indices.len() != new_r.verdict_cliff_indices.len()
    {
        return false;
    }
    canon_cliffs(old_atlas, old_r) == canon_cliffs(new_atlas, new_r)
}

fn build_regime_bucket(
    r: &RegimePolygon,
    rec_indices: Vec<u32>,
    records: &[CompactRecord],
) -> RegimeBucket {
    let len = rec_indices.len();
    let (x_min_f, x_max_f, y_min_f, y_max_f) = if len == 0 {
        (
            r.x_min.to_f64(),
            r.x_max.to_f64(),
            r.y_min.to_f64(),
            r.y_max.to_f64(),
        )
    } else {
        let mut x0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        let mut y0 = f64::INFINITY;
        let mut y1 = f64::NEG_INFINITY;
        for &rec_idx in &rec_indices {
            let rec = &records[rec_idx as usize];
            x0 = x0.min(rec.xf);
            x1 = x1.max(rec.xf);
            y0 = y0.min(rec.yf);
            y1 = y1.max(rec.yf);
        }
        (x0, x1, y0, y1)
    };
    let x_span_f = (x_max_f - x_min_f).max(0.0);
    let y_span_f = (y_max_f - y_min_f).max(0.0);
    let dims = if len <= RARE_BUCKET_FLAT_THRESHOLD {
        vec![1, 1]
    } else {
        allocate_anisotropic_grid((len as f64) / 4.5, &[x_span_f, y_span_f], 262_144, 512)
    };
    let nx = dims[0];
    let ny = dims[1];
    let step_x = x_span_f / (nx as f64);
    let step_y = y_span_f / (ny as f64);
    let inv_step_x = if step_x > 0.0 { 1.0 / step_x } else { 0.0 };
    let inv_step_y = if step_y > 0.0 { 1.0 / step_y } else { 0.0 };
    let x_abs_max = x_min_f.abs().max(x_max_f.abs()).max(x_span_f);
    let y_abs_max = y_min_f.abs().max(y_max_f.abs()).max(y_span_f);
    let mut pad_x = 16.0 * f64::EPSILON * x_abs_max;
    let mut pad_y = 16.0 * f64::EPSILON * y_abs_max;

    let n_cells = nx * ny;
    let mut counts = vec![0u32; n_cells];
    let mut cliff_sorted = Vec::with_capacity(len);
    for &rec_idx in &rec_indices {
        let rec = &records[rec_idx as usize];
        if rec.cliff_edge_idx != usize::MAX {
            cliff_sorted.push((rec.cliff_dist, rec_idx));
        }
        let cx = clamp_bin_f64(rec.xf, x_min_f, inv_step_x, nx);
        let cy = clamp_bin_f64(rec.yf, y_min_f, inv_step_y, ny);
        counts[cy * nx + cx] += 1;
    }
    radix_sort_cliff_sorted(&mut cliff_sorted);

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
    let mut cell_rec_indices = vec![0u32; len];
    for &rec_idx in &rec_indices {
        let rec = &records[rec_idx as usize];
        let cx = clamp_bin_f64(rec.xf, x_min_f, inv_step_x, nx);
        let cy = clamp_bin_f64(rec.yf, y_min_f, inv_step_y, ny);
        let (x0_raw, x1_raw) = cell_bounds_f64(cx, nx, x_min_f, x_max_f, step_x);
        let slip_x = (x0_raw - rec.xf).max(rec.xf - x1_raw);
        if slip_x > 0.0 && slip_x * 1.125 >= pad_x {
            pad_x = slip_x * 1.125 + 8.0 * f64::EPSILON * x_abs_max;
        }
        let (y0_raw, y1_raw) = cell_bounds_f64(cy, ny, y_min_f, y_max_f, step_y);
        let slip_y = (y0_raw - rec.yf).max(rec.yf - y1_raw);
        if slip_y > 0.0 && slip_y * 1.125 >= pad_y {
            pad_y = slip_y * 1.125 + 8.0 * f64::EPSILON * y_abs_max;
        }
        let flat = cy * nx + cx;
        let dst = cursors[flat] as usize;
        xs[dst] = rec.xf;
        ys[dst] = rec.yf;
        cell_rec_indices[dst] = rec_idx;
        cursors[flat] += 1;
    }

    RegimeBucket {
        record_indices: rec_indices,
        cliff_sorted,
        nx,
        ny,
        cell_offsets,
        xs,
        ys,
        cell_rec_indices,
        x_min_f,
        x_max_f,
        y_min_f,
        y_max_f,
        step_x,
        step_y,
        inv_step_x,
        inv_step_y,
        pad_x,
        pad_y,
    }
}

#[derive(Debug, Clone)]
pub struct BenchReport {
    pub graph_id: String,
    pub n_records: usize,
    pub n_queries: usize,
    pub n_regimes: usize,
    pub in_domain_records: usize,
    pub outside_scope_records: usize,
    pub build_ms: f64,
    pub locate_avg_us: f64,
    pub locate_p50_us: f64,
    pub locate_p99_us: f64,
    pub neighbors_k5_avg_us: f64,
    pub neighbors_k5_raw_avg_us: f64,
    pub cliff_violations: usize,
    pub partial_avg_us: f64,
    pub partial_early_exit_rate: f64,
    pub partial_false_certainty: usize,
    pub cliff_band_eps: String,
    pub cliff_band_avg_us: f64,
    pub cliff_band_hits: usize,
    pub counterfactual_avg_us: f64,
}

#[derive(Debug, Clone)]
pub struct RegimeStatsOut {
    pub regime_id: usize,
    pub verdict: String,
    pub crowd_k: usize,
    pub grid_dim: usize,
    pub cliff_edge_count: usize,
    pub x_min: String,
    pub x_max: String,
    pub y_min: String,
    pub y_max: String,
}

#[derive(Debug, Clone)]
pub struct StatsReport {
    pub graph_id: String,
    pub axis_x: String,
    pub axis_y: String,
    pub x_min: String,
    pub x_max: String,
    pub y_min: String,
    pub y_max: String,
    pub n_records: usize,
    pub in_domain_records: usize,
    pub outside_scope_records: usize,
    pub n_regimes: usize,
    pub n_cliffs: usize,
    pub regimes: Vec<RegimeStatsOut>,
}

pub struct RegimeIndex {
    pub atlas: Atlas2D,
    ids: IdStore,
    records: Vec<CompactRecord>,
    buckets: Vec<RegimeBucket>,
    tag_postings: HashMap<String, Vec<u32>>,
    outside_indices: Vec<u32>,
    outside_scope_count: usize,
}

pub(crate) fn cliff_band_tol(atlas: &Atlas2D, eps_f: f64) -> f64 {
    let dom_scale = (atlas.x_max_f - atlas.x_min_f)
        .abs()
        .max((atlas.y_max_f - atlas.y_min_f).abs());
    let coord_scale = atlas
        .x_min_f
        .abs()
        .max(atlas.x_max_f.abs())
        .max(atlas.y_min_f.abs())
        .max(atlas.y_max_f.abs())
        .max(dom_scale);
    let dsq_err = 64.0 * f64::EPSILON * (dom_scale * dom_scale).max(1.0);
    let linear_err = 64.0 * f64::EPSILON * (coord_scale + eps_f);
    if eps_f > 0.0 {
        (dsq_err / (2.0 * eps_f)).max((eps_f + dom_scale) * 1e-11) + linear_err + 1e-10
    } else {
        (dsq_err.sqrt() + linear_err).max(1e-7)
    }
}

impl RegimeIndex {
    pub fn build(atlas: Atlas2D, inputs: &[RecordInput]) -> Self {
        let explicit_ids: Vec<String> = inputs.iter().map(|r| r.id.clone()).collect();
        let mut tag_postings: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, inp) in inputs.iter().enumerate() {
            for t in &inp.tags {
                tag_postings.entry(t.clone()).or_default().push(i as u32);
            }
        }
        for list in tag_postings.values_mut() {
            list.sort_unstable();
            list.dedup();
        }
        let coords: Vec<(Rat, Rat)> = inputs.iter().map(|r| (r.x, r.y)).collect();
        Self::build_internal(
            atlas,
            &coords,
            IdStore::Explicit(explicit_ids),
            tag_postings,
        )
    }

    pub fn build_synthetic(atlas: Atlas2D, coords: &[(Rat, Rat)]) -> Self {
        Self::build_internal(atlas, coords, IdStore::Synthetic, HashMap::new())
    }

    fn build_internal(
        atlas: Atlas2D,
        coords: &[(Rat, Rat)],
        ids: IdStore,
        tag_postings: HashMap<String, Vec<u32>>,
    ) -> Self {
        let n_reg = atlas.regimes.len();
        let mut records = Vec::with_capacity(coords.len());
        let mut bucket_lists: Vec<Vec<u32>> = vec![Vec::new(); n_reg];
        let mut outside_indices = Vec::new();
        let mut outside_scope_count = 0usize;

        for (idx, &(x, y)) in coords.iter().enumerate() {
            let xf = x.to_f64();
            let yf = y.to_f64();
            let reg = atlas.classify_exact(x, y);
            let (cliff_dist, cliff_edge_idx) = if let Some(r_idx) = reg {
                bucket_lists[r_idx].push(idx as u32);
                let mut best_sq = f64::INFINITY;
                let mut best_ce = usize::MAX;
                for &ce_idx in &atlas.regimes[r_idx].verdict_cliff_indices {
                    let dsq = atlas.cliffs[ce_idx].dist_sq_f64(xf, yf);
                    if dsq < best_sq {
                        best_sq = dsq;
                        best_ce = ce_idx;
                    }
                }
                if best_ce == usize::MAX {
                    (f64::INFINITY, usize::MAX)
                } else {
                    (best_sq.sqrt(), best_ce)
                }
            } else {
                outside_indices.push(idx as u32);
                outside_scope_count += 1;
                (f64::INFINITY, usize::MAX)
            };

            records.push(CompactRecord {
                x,
                y,
                xf,
                yf,
                regime_idx: reg,
                cliff_dist,
                cliff_edge_idx,
            });
        }

        let mut buckets = Vec::with_capacity(n_reg);
        for (r_idx, r) in atlas.regimes.iter().enumerate() {
            let rec_indices = std::mem::take(&mut bucket_lists[r_idx]);
            buckets.push(build_regime_bucket(r, rec_indices, &records));
        }

        Self {
            atlas,
            ids,
            records,
            buckets,
            tag_postings,
            outside_indices,
            outside_scope_count,
        }
    }

    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    pub fn outside_scope_count(&self) -> usize {
        self.outside_scope_count
    }

    /// Incrementally update this index to `new_atlas`, skipping classification for CSR cells
    /// conservatively locked inside a target polygon and reusing untouched buckets in place.
    /// Fails closed before mutating `self` if axis names mismatch.
    pub fn update_atlas(&mut self, new_atlas: Atlas2D) -> Result<PolicyUpdateReport, LookupError> {
        #[cfg(not(target_arch = "wasm32"))]
        let t0 = Instant::now();
        if new_atlas.axis_x != self.atlas.axis_x || new_atlas.axis_y != self.atlas.axis_y {
            return Err(LookupError(format!(
                "update_atlas axis mismatch: old=({}, {}) new=({}, {})",
                self.atlas.axis_x, self.atlas.axis_y, new_atlas.axis_x, new_atlas.axis_y
            )));
        }

        let old_graph_id = self.atlas.graph_id.clone();
        let new_graph_id = new_atlas.graph_id.clone();
        let n_old = self.atlas.regimes.len();
        let n_new = new_atlas.regimes.len();

        let mut old_to_new_exact: Vec<Option<usize>> = vec![None; n_old];
        let mut new_to_old_exact: Vec<Option<usize>> = vec![None; n_new];
        for (oi, or) in self.atlas.regimes.iter().enumerate() {
            for (ni, nr) in new_atlas.regimes.iter().enumerate() {
                if nr.verdict == or.verdict && nr.half_spaces == or.half_spaces {
                    old_to_new_exact[oi] = Some(ni);
                    new_to_old_exact[ni] = Some(oi);
                    break;
                }
            }
        }

        let mut cells_total = 0usize;
        let mut cells_skipped_locked = 0usize;
        let mut records_skipped_locked = 0usize;
        let mut records_reclassified = 0usize;
        let mut records_flipped = 0usize;
        let mut bucket_dirty = vec![false; n_new];
        let mut incoming: Vec<Vec<u32>> = vec![Vec::new(); n_new];
        let mut new_outside_indices: Vec<u32> = Vec::new();
        let mut moved = vec![false; self.records.len()];

        let compute_cliff = |nr: usize, xf: f64, yf: f64| -> (f64, usize) {
            let mut best_sq = f64::INFINITY;
            let mut best_ce = usize::MAX;
            for &ce_idx in &new_atlas.regimes[nr].verdict_cliff_indices {
                let dsq = new_atlas.cliffs[ce_idx].dist_sq_f64(xf, yf);
                if dsq < best_sq {
                    best_sq = dsq;
                    best_ce = ce_idx;
                }
            }
            if best_ce == usize::MAX {
                (f64::INFINITY, usize::MAX)
            } else {
                (best_sq.sqrt(), best_ce)
            }
        };

        for (oi, bucket) in self.buckets.iter().enumerate() {
            if bucket.record_indices.is_empty() {
                continue;
            }
            let exact_new_opt = old_to_new_exact[oi];
            for cy in 0..bucket.ny {
                for cx in 0..bucket.nx {
                    let flat = cy * bucket.nx + cx;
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
                    let bx0 = x0 - bucket.pad_x;
                    let bx1 = x1 + bucket.pad_x;
                    let by0 = y0 - bucket.pad_y;
                    let by1 = y1 + bucket.pad_y;

                    let locked_new = if let Some(ni) = exact_new_opt {
                        Some(ni)
                    } else {
                        new_atlas
                            .regimes
                            .iter()
                            .find(|nr| {
                                regime_contains_cell_box_conservative(nr, bx0, bx1, by0, by1)
                            })
                            .map(|nr| nr.index)
                    };

                    if let Some(target_ni) = locked_new {
                        cells_skipped_locked += 1;
                        records_skipped_locked += end - start;
                        if Some(target_ni) != exact_new_opt {
                            records_flipped += end - start;
                            bucket_dirty[target_ni] = true;
                            for &ri in &bucket.cell_rec_indices[start..end] {
                                moved[ri as usize] = true;
                                let rec = &mut self.records[ri as usize];
                                rec.regime_idx = Some(target_ni);
                                let (cd, ce) = compute_cliff(target_ni, rec.xf, rec.yf);
                                rec.cliff_dist = cd;
                                rec.cliff_edge_idx = ce;
                                incoming[target_ni].push(ri);
                            }
                        }
                    } else {
                        for &ri in &bucket.cell_rec_indices[start..end] {
                            records_reclassified += 1;
                            let rec = &mut self.records[ri as usize];
                            let nreg = new_atlas.classify_exact(rec.x, rec.y);
                            if nreg != exact_new_opt {
                                moved[ri as usize] = true;
                                records_flipped += 1;
                                if let Some(old_ni) = exact_new_opt {
                                    bucket_dirty[old_ni] = true;
                                }
                                rec.regime_idx = nreg;
                                match nreg {
                                    Some(ni) => {
                                        bucket_dirty[ni] = true;
                                        let (cd, ce) = compute_cliff(ni, rec.xf, rec.yf);
                                        rec.cliff_dist = cd;
                                        rec.cliff_edge_idx = ce;
                                        incoming[ni].push(ri);
                                    }
                                    None => {
                                        rec.cliff_dist = f64::INFINITY;
                                        rec.cliff_edge_idx = usize::MAX;
                                        new_outside_indices.push(ri);
                                    }
                                }
                            } else if let Some(ni) = nreg {
                                rec.regime_idx = Some(ni);
                            }
                        }
                    }
                }
            }
        }

        // Re-evaluate previously outside-domain records in case the domain widened.
        for &ri in &self.outside_indices {
            records_reclassified += 1;
            let rec = &mut self.records[ri as usize];
            let nreg = new_atlas.classify_exact(rec.x, rec.y);
            rec.regime_idx = nreg;
            match nreg {
                Some(ni) => {
                    records_flipped += 1;
                    bucket_dirty[ni] = true;
                    let (cd, ce) = compute_cliff(ni, rec.xf, rec.yf);
                    rec.cliff_dist = cd;
                    rec.cliff_edge_idx = ce;
                    incoming[ni].push(ri);
                }
                None => {
                    rec.cliff_dist = f64::INFINITY;
                    rec.cliff_edge_idx = usize::MAX;
                    new_outside_indices.push(ri);
                }
            }
        }

        let mut old_buckets = std::mem::take(&mut self.buckets);
        let mut old_slots: Vec<Option<RegimeBucket>> = old_buckets.drain(..).map(Some).collect();
        let mut new_buckets = Vec::with_capacity(n_new);
        let mut buckets_reused = 0usize;
        let mut buckets_rebuilt = 0usize;

        for ni in 0..n_new {
            let nr = &new_atlas.regimes[ni];
            let exact_oi_opt = new_to_old_exact[ni];
            if let Some(oi) = exact_oi_opt {
                let cliffs_same =
                    regime_cliffs_match(&self.atlas, &self.atlas.regimes[oi], &new_atlas, nr);
                if !bucket_dirty[ni] && cliffs_same {
                    let reused = old_slots[oi].take().unwrap();
                    if oi != ni {
                        for &ri in &reused.record_indices {
                            self.records[ri as usize].regime_idx = Some(ni);
                        }
                    }
                    new_buckets.push(reused);
                    buckets_reused += 1;
                    continue;
                }
                buckets_rebuilt += 1;
                let mut list = std::mem::take(&mut incoming[ni]);
                if let Some(old_b) = old_slots[oi].take() {
                    for ri in old_b.record_indices {
                        if !moved[ri as usize] {
                            let rec = &mut self.records[ri as usize];
                            rec.regime_idx = Some(ni);
                            if !cliffs_same {
                                let (cd, ce) = compute_cliff(ni, rec.xf, rec.yf);
                                rec.cliff_dist = cd;
                                rec.cliff_edge_idx = ce;
                            }
                            list.push(ri);
                        }
                    }
                }
                list.sort_unstable();
                new_buckets.push(build_regime_bucket(nr, list, &self.records));
            } else {
                buckets_rebuilt += 1;
                let mut list = std::mem::take(&mut incoming[ni]);
                list.sort_unstable();
                new_buckets.push(build_regime_bucket(nr, list, &self.records));
            }
        }

        let outside_count = new_outside_indices.len();
        self.atlas = new_atlas;
        self.buckets = new_buckets;
        self.outside_indices = new_outside_indices;
        self.outside_scope_count = outside_count;

        #[cfg(not(target_arch = "wasm32"))]
        let elapsed_us = t0.elapsed().as_secs_f64() * 1e6;
        #[cfg(target_arch = "wasm32")]
        let elapsed_us = 0.0;

        Ok(PolicyUpdateReport {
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

    fn nearest_cliff_for_point(
        &self,
        r_idx: usize,
        xf: f64,
        yf: f64,
    ) -> (Option<f64>, Option<String>) {
        let r = &self.atlas.regimes[r_idx];
        let mut best_sq = f64::INFINITY;
        let mut best_target: Option<String> = None;
        for &ce_idx in &r.verdict_cliff_indices {
            let ce = &self.atlas.cliffs[ce_idx];
            let dsq = ce.dist_sq_f64(xf, yf);
            if dsq < best_sq {
                best_sq = dsq;
                best_target = Some(if ce.left_verdict == r.verdict {
                    ce.right_verdict.clone()
                } else {
                    ce.left_verdict.clone()
                });
            }
        }
        if best_target.is_some() {
            (Some(best_sq.sqrt()), best_target)
        } else {
            (None, None)
        }
    }

    /// Exact regime classification without materializing neighbor reports.
    #[inline]
    pub fn locate_regime(&self, x: Rat, y: Rat) -> Option<usize> {
        self.atlas.classify_exact(x, y)
    }

    /// Exact box-through-cliff uncertainty query over `[x_lo, x_hi] x [y_lo, y_hi]`.
    pub fn box_query(
        &self,
        x_lo: Rat,
        x_hi: Rat,
        y_lo: Rat,
        y_hi: Rat,
    ) -> Result<BoxQueryReport, LookupError> {
        self.atlas.box_query(x_lo, x_hi, y_lo, y_hi)
    }

    /// Exact convex-polygon-through-cliff uncertainty query over a convex polygon.
    pub fn convex_query(&self, vertices: &[[Rat; 2]]) -> Result<ConvexQueryReport, LookupError> {
        self.atlas.convex_query(vertices)
    }

    /// Zero-allocation exact regime classification + same-regime `k`-NN into caller-owned `out`
    /// (populated with sorted `(dist_sq, record_idx)` pairs). Returns `None` outside domain.
    pub fn locate_knn_raw(
        &self,
        x: Rat,
        y: Rat,
        k: usize,
        out: &mut Vec<(f64, u32)>,
    ) -> Option<usize> {
        out.clear();
        let r_idx = self.atlas.classify_exact(x, y)?;
        if k > 0 {
            self.regime_knn_raw(r_idx, x.to_f64(), y.to_f64(), k, out);
        }
        Some(r_idx)
    }

    /// Summarizes per-regime crowd counts, adaptive grid dimensions, and active cliff edges.
    pub fn stats(&self) -> StatsReport {
        let regimes = self
            .atlas
            .regimes
            .iter()
            .enumerate()
            .map(|(r_idx, r)| RegimeStatsOut {
                regime_id: r_idx,
                verdict: r.verdict.clone(),
                crowd_k: self.buckets[r_idx].record_indices.len(),
                grid_dim: self.buckets[r_idx].nx.max(self.buckets[r_idx].ny),
                cliff_edge_count: r.verdict_cliff_indices.len(),
                x_min: rat_to_string(r.x_min),
                x_max: rat_to_string(r.x_max),
                y_min: rat_to_string(r.y_min),
                y_max: rat_to_string(r.y_max),
            })
            .collect();
        StatsReport {
            graph_id: self.atlas.graph_id.clone(),
            axis_x: self.atlas.axis_x.clone(),
            axis_y: self.atlas.axis_y.clone(),
            x_min: rat_to_string(self.atlas.x_min),
            x_max: rat_to_string(self.atlas.x_max),
            y_min: rat_to_string(self.atlas.y_min),
            y_max: rat_to_string(self.atlas.y_max),
            n_records: self.records.len(),
            in_domain_records: self.records.len() - self.outside_scope_count,
            outside_scope_records: self.outside_scope_count,
            n_regimes: self.atlas.regimes.len(),
            n_cliffs: self.atlas.cliffs.len(),
            regimes,
        }
    }

    fn regime_knn_raw(
        &self,
        r_idx: usize,
        qx: f64,
        qy: f64,
        k: usize,
        out: &mut Vec<(f64, u32)>,
    ) -> usize {
        out.clear();
        let bucket = &self.buckets[r_idx];
        let crowd = bucket.record_indices.len();
        if k == 0 || crowd == 0 {
            return crowd;
        }
        if out.capacity() < k {
            out.reserve(k - out.capacity());
        }

        let nx = bucket.nx;
        let ny = bucket.ny;
        let mut kth_sq = f64::INFINITY;

        if nx == 1 && ny == 1 {
            let xs = &bucket.xs;
            let ys = &bucket.ys;
            let recs = &bucket.cell_rec_indices;
            for i in 0..xs.len() {
                let dx = xs[i] - qx;
                let dy = ys[i] - qy;
                let dsq = dx * dx + dy * dy;
                insert_sorted_knn(out, &mut kth_sq, k, dsq, recs[i]);
            }
            return crowd;
        }

        let (qcx, qcy) = bucket.cell_coords(qx, qy);

        let scan_cell = |cx: usize, cy: usize, out: &mut Vec<(f64, u32)>, kth_sq: &mut f64| {
            if out.len() >= k && bucket.cell_min_dist_sq(qx, qy, cx, cy) > *kth_sq {
                return;
            }
            let flat = cy * nx + cx;
            let start = bucket.cell_offsets[flat] as usize;
            let end = bucket.cell_offsets[flat + 1] as usize;
            let xs = &bucket.xs[start..end];
            let ys = &bucket.ys[start..end];
            let recs = &bucket.cell_rec_indices[start..end];
            for i in 0..xs.len() {
                let dx = xs[i] - qx;
                let dy = ys[i] - qy;
                let dsq = dx * dx + dy * dy;
                insert_sorted_knn(out, kth_sq, k, dsq, recs[i]);
            }
        };

        scan_cell(qcx, qcy, out, &mut kth_sq);

        let mut bx0 = qcx;
        let mut bx1 = qcx;
        let mut by0 = qcy;
        let mut by1 = qcy;

        loop {
            let mut best_face: u8 = 0;
            let mut best_lb = f64::INFINITY;
            if bx0 > 0 {
                let d = axis_gap_sq_f64(
                    qx,
                    bx0 - 1,
                    nx,
                    bucket.x_min_f,
                    bucket.x_max_f,
                    bucket.step_x,
                    bucket.pad_x,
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
                    bucket.x_min_f,
                    bucket.x_max_f,
                    bucket.step_x,
                    bucket.pad_x,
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
                    bucket.y_min_f,
                    bucket.y_max_f,
                    bucket.step_y,
                    bucket.pad_y,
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
                    bucket.y_min_f,
                    bucket.y_max_f,
                    bucket.step_y,
                    bucket.pad_y,
                );
                if d < best_lb {
                    best_lb = d;
                    best_face = 4;
                }
            }
            if best_face == 0 || (out.len() >= k && best_lb > kth_sq) {
                break;
            }
            match best_face {
                1 => {
                    bx0 -= 1;
                    for cy in by0..=by1 {
                        scan_cell(bx0, cy, out, &mut kth_sq);
                    }
                }
                2 => {
                    bx1 += 1;
                    for cy in by0..=by1 {
                        scan_cell(bx1, cy, out, &mut kth_sq);
                    }
                }
                3 => {
                    by0 -= 1;
                    for cx in bx0..=bx1 {
                        scan_cell(cx, by0, out, &mut kth_sq);
                    }
                }
                _ => {
                    by1 += 1;
                    for cx in bx0..=bx1 {
                        scan_cell(cx, by1, out, &mut kth_sq);
                    }
                }
            }
        }

        crowd
    }

    fn regime_knn(
        &self,
        r_idx: usize,
        qx: f64,
        qy: f64,
        k: usize,
        tag_filter: Option<&str>,
    ) -> (usize, Vec<NeighborMatch>) {
        if let Some(tag) = tag_filter {
            let Some(postings) = self.tag_postings.get(tag) else {
                return (0, Vec::new());
            };
            let bucket_recs = &self.buckets[r_idx].record_indices;
            let mut crowd = 0usize;
            let mut cands: Vec<(f64, u32)> = Vec::new();
            if postings.len() <= bucket_recs.len() {
                for &rec_idx in postings {
                    let rec = &self.records[rec_idx as usize];
                    if rec.regime_idx == Some(r_idx) {
                        crowd += 1;
                        if k > 0 {
                            let dx = rec.xf - qx;
                            let dy = rec.yf - qy;
                            cands.push((dx * dx + dy * dy, rec_idx));
                        }
                    }
                }
            } else {
                for &rec_idx in bucket_recs {
                    if postings.binary_search(&rec_idx).is_ok() {
                        crowd += 1;
                        if k > 0 {
                            let rec = &self.records[rec_idx as usize];
                            let dx = rec.xf - qx;
                            let dy = rec.yf - qy;
                            cands.push((dx * dx + dy * dy, rec_idx));
                        }
                    }
                }
            }
            cands.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            cands.truncate(k);
            return (crowd, self.materialize_neighbors(r_idx, &cands));
        }

        let mut raw = Vec::with_capacity(k);
        let crowd = self.regime_knn_raw(r_idx, qx, qy, k, &mut raw);
        if raw.is_empty() {
            return (crowd, Vec::new());
        }
        (crowd, self.materialize_neighbors(r_idx, &raw))
    }

    fn materialize_neighbors(&self, r_idx: usize, items: &[(f64, u32)]) -> Vec<NeighborMatch> {
        let verdict = &self.atlas.regimes[r_idx].verdict;
        items
            .iter()
            .map(|&(dsq, rec_idx)| {
                let rec = &self.records[rec_idx as usize];
                NeighborMatch {
                    id: self.ids.get(rec_idx as usize),
                    x: rat_to_string(rec.x),
                    y: rat_to_string(rec.y),
                    regime_id: r_idx,
                    verdict: verdict.clone(),
                    dist_l2: dsq.sqrt(),
                    cliff_dist: rec.cliff_dist,
                }
            })
            .collect()
    }

    pub fn locate(&self, x: Rat, y: Rat, k: usize, tag_filter: Option<&str>) -> LocateReport {
        let Some(r_idx) = self.atlas.classify_exact(x, y) else {
            return LocateReport {
                status: "outsideScope".to_string(),
                regime_id: None,
                verdict: None,
                crowd_k: 0,
                nearest_cliff_dist: None,
                nearest_cliff_target_verdict: None,
                cliff_violations: 0,
                neighbors: Vec::new(),
            };
        };

        let qx = x.to_f64();
        let qy = y.to_f64();
        let verdict = self.atlas.regimes[r_idx].verdict.clone();
        let (cliff_dist, cliff_target) = self.nearest_cliff_for_point(r_idx, qx, qy);
        let (crowd_k, neighbors) = self.regime_knn(r_idx, qx, qy, k, tag_filter);
        let cliff_violations = neighbors.iter().filter(|n| n.verdict != verdict).count();

        LocateReport {
            status: "determined".to_string(),
            regime_id: Some(r_idx),
            verdict: Some(verdict),
            crowd_k,
            nearest_cliff_dist: cliff_dist,
            nearest_cliff_target_verdict: cliff_target,
            cliff_violations,
            neighbors,
        }
    }

    pub fn partial(&self, known_axis: PartialAxis, val: Rat) -> Result<PartialReport, LookupError> {
        let known_name = match known_axis {
            PartialAxis::X => self.atlas.axis_x.clone(),
            PartialAxis::Y => self.atlas.axis_y.clone(),
        };
        let missing_name = match known_axis {
            PartialAxis::X => self.atlas.axis_y.clone(),
            PartialAxis::Y => self.atlas.axis_x.clone(),
        };

        let Some(intervals) = self.atlas.partial_slice(known_axis, val)? else {
            return Ok(PartialReport {
                status: "outsideScope".to_string(),
                early_exit: false,
                known_axis: known_name,
                known_value: rat_to_string(val),
                missing_axis: Some(missing_name),
                verdict: None,
                possible_verdicts: Vec::new(),
                crowd_k_union: 0,
                conditional_entropy_bits: 0.0,
                crossing_intervals: Vec::new(),
                cliff_thresholds: Vec::new(),
            });
        };

        let mut seen_regimes = BTreeSet::new();
        let mut verdict_weights: BTreeMap<String, f64> = BTreeMap::new();
        let mut crowd_k_union = 0usize;
        let use_record_weights = self.records.len() > self.outside_scope_count;

        let mut crossing_intervals = Vec::with_capacity(intervals.len());
        for iv in &intervals {
            let ck = self.buckets[iv.regime_idx].record_indices.len();
            if seen_regimes.insert(iv.regime_idx) {
                crowd_k_union += ck;
            }
            let w = if use_record_weights {
                ck as f64
            } else {
                (iv.hi.to_f64() - iv.lo.to_f64()).max(1e-9)
            };
            *verdict_weights.entry(iv.verdict.clone()).or_insert(0.0) += w;
            crossing_intervals.push(PartialIntervalOut {
                regime_id: iv.regime_idx,
                verdict: iv.verdict.clone(),
                lo: rat_to_string(iv.lo),
                hi: rat_to_string(iv.hi),
                crowd_k: ck,
            });
        }

        let possible_verdicts: Vec<String> = verdict_weights.keys().cloned().collect();
        let mut cliff_thresholds = Vec::new();
        for pair in intervals.windows(2) {
            if pair[0].verdict != pair[1].verdict {
                cliff_thresholds.push(CliffThresholdOut {
                    at: rat_to_string(pair[0].hi),
                    from_verdict: pair[0].verdict.clone(),
                    to_verdict: pair[1].verdict.clone(),
                });
            }
        }

        if possible_verdicts.len() == 1 {
            return Ok(PartialReport {
                status: "determined".to_string(),
                early_exit: true,
                known_axis: known_name,
                known_value: rat_to_string(val),
                missing_axis: None,
                verdict: possible_verdicts.into_iter().next(),
                possible_verdicts: vec![self.atlas.regimes[intervals[0].regime_idx]
                    .verdict
                    .clone()],
                crowd_k_union,
                conditional_entropy_bits: 0.0,
                crossing_intervals,
                cliff_thresholds: Vec::new(),
            });
        }

        let total_w: f64 = verdict_weights.values().sum();
        let mut entropy = 0.0f64;
        if total_w > 0.0 {
            for &w in verdict_weights.values() {
                if w > 0.0 {
                    let p = w / total_w;
                    entropy -= p * p.log2();
                }
            }
        }

        Ok(PartialReport {
            status: "unresolved".to_string(),
            early_exit: false,
            known_axis: known_name,
            known_value: rat_to_string(val),
            missing_axis: Some(missing_name),
            verdict: None,
            possible_verdicts,
            crowd_k_union,
            conditional_entropy_bits: entropy,
            crossing_intervals,
            cliff_thresholds,
        })
    }

    pub fn cliff_band(&self, eps: Rat, limit: usize) -> Result<CliffBandReport, LookupError> {
        if eps < Rat::ZERO {
            return Err(LookupError("cliff-band --eps must be >= 0".to_string()));
        }
        let eps_f = eps.to_f64();
        let tol = cliff_band_tol(&self.atlas, eps_f);
        let search_hi = eps_f + tol;
        let search_hi_sq = search_hi * search_hi;
        let exact_gate_lo = (eps_f - tol).max(0.0);

        let mut total_hits = 0usize;
        let mut top_candidates: Vec<(f64, u32, usize)> = Vec::new();
        for bucket in &self.buckets {
            if bucket.cliff_sorted.is_empty() {
                continue;
            }
            let exact_start = bucket
                .cliff_sorted
                .partition_point(|&(d, _)| d < exact_gate_lo);
            let end_idx = bucket
                .cliff_sorted
                .partition_point(|&(d, _)| d <= search_hi);

            total_hits += exact_start;
            let sure_take = exact_start.min(limit);
            for &(d, rec_idx) in &bucket.cliff_sorted[..sure_take] {
                let rec = &self.records[rec_idx as usize];
                top_candidates.push((d, rec_idx, rec.cliff_edge_idx));
            }

            let mut boundary_taken = 0usize;
            for &(d, rec_idx) in &bucket.cliff_sorted[exact_start..end_idx] {
                let rec = &self.records[rec_idx as usize];
                let r_idx = rec.regime_idx.unwrap();
                let mut matched_ce: Option<usize> = None;
                let ce_primary = &self.atlas.cliffs[rec.cliff_edge_idx];
                if ce_primary.dist_sq_le_exact(rec.x, rec.y, eps) {
                    matched_ce = Some(rec.cliff_edge_idx);
                } else {
                    for &ce_idx in &self.atlas.regimes[r_idx].verdict_cliff_indices {
                        if ce_idx == rec.cliff_edge_idx {
                            continue;
                        }
                        let ce = &self.atlas.cliffs[ce_idx];
                        if ce.dist_sq_f64(rec.xf, rec.yf) > search_hi_sq {
                            continue;
                        }
                        if ce.dist_sq_le_exact(rec.x, rec.y, eps) {
                            matched_ce = Some(ce_idx);
                            break;
                        }
                    }
                }
                if let Some(win_ce) = matched_ce {
                    total_hits += 1;
                    if sure_take + boundary_taken < limit {
                        top_candidates.push((d, rec_idx, win_ce));
                        boundary_taken += 1;
                    }
                }
            }
        }

        top_candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let hits = top_candidates
            .into_iter()
            .take(limit)
            .map(|(d, rec_idx, win_ce)| {
                let rec = &self.records[rec_idx as usize];
                let r_idx = rec.regime_idx.unwrap();
                let ce = &self.atlas.cliffs[win_ce];
                let r_verdict = &self.atlas.regimes[r_idx].verdict;
                let target_verdict = if &ce.left_verdict == r_verdict {
                    ce.right_verdict.clone()
                } else {
                    ce.left_verdict.clone()
                };
                CliffBandHit {
                    id: self.ids.get(rec_idx as usize),
                    x: rat_to_string(rec.x),
                    y: rat_to_string(rec.y),
                    regime_id: r_idx,
                    verdict: r_verdict.clone(),
                    target_verdict,
                    cliff_dist: d,
                }
            })
            .collect();

        Ok(CliffBandReport {
            status: "determined".to_string(),
            eps: rat_to_string(eps),
            total_hits,
            hits,
        })
    }

    pub fn counterfactual(
        &self,
        x: Rat,
        y: Rat,
        target_verdict: &str,
        k: usize,
    ) -> Result<CounterfactualReport, LookupError> {
        let valid = self.atlas.unique_verdicts();
        if !valid.iter().any(|v| v == target_verdict) {
            return Err(LookupError(format!(
                "unknown target verdict '{}'; valid verdicts: {}",
                target_verdict,
                valid.join(", ")
            )));
        }
        let Some(src_reg) = self.atlas.classify_exact(x, y) else {
            return Ok(CounterfactualReport {
                status: "outsideScope".to_string(),
                already_in_target: false,
                source_regime_id: None,
                source_verdict: None,
                target_regime_id: None,
                target_verdict: target_verdict.to_string(),
                target_point: None,
                delta: None,
                l2_dist: None,
                l1_dist: None,
                certified_target_regime: false,
                neighbors: Vec::new(),
            });
        };

        let src_verdict = self.atlas.regimes[src_reg].verdict.clone();
        let qx = x.to_f64();
        let qy = y.to_f64();
        if src_verdict == target_verdict {
            let (_crowd, neighbors) = self.regime_knn(src_reg, qx, qy, k, None);
            return Ok(CounterfactualReport {
                status: "determined".to_string(),
                already_in_target: true,
                source_regime_id: Some(src_reg),
                source_verdict: Some(src_verdict),
                target_regime_id: Some(src_reg),
                target_verdict: target_verdict.to_string(),
                target_point: Some([x.to_string(), y.to_string()]),
                delta: Some([0.0, 0.0]),
                l2_dist: Some(0.0),
                l1_dist: Some(0.0),
                certified_target_regime: true,
                neighbors,
            });
        }

        let mut best_sq = f64::INFINITY;
        let mut best_reg = 0usize;
        let mut best_pt = [0.0f64, 0.0f64];
        let mut best_e0 = [Rat::ZERO, Rat::ZERO];
        let mut best_e1 = [Rat::ZERO, Rat::ZERO];
        for r in &self.atlas.regimes {
            if r.verdict != target_verdict {
                continue;
            }
            let (dsq, pt, e0, e1) = r.min_point_dist_sq_f64(qx, qy);
            if dsq < best_sq {
                best_sq = dsq;
                best_reg = r.index;
                best_pt = pt;
                best_e0 = e0;
                best_e1 = e1;
            }
        }

        // Exact rational projection onto nearest target edge when representable in `Rat`;
        // fall back to span-relative quantization if denominators exceed `i128`.
        let exact_proj = exact_project_onto_segment(x, y, best_e0, best_e1);
        let (mut tx, mut ty) = if let Some([px, py]) = exact_proj {
            (
                px.max(self.atlas.x_min).min(self.atlas.x_max),
                py.max(self.atlas.y_min).min(self.atlas.y_max),
            )
        } else {
            let span_x = (self.atlas.x_max_f - self.atlas.x_min_f).abs().max(1e-18);
            let span_y = (self.atlas.y_max_f - self.atlas.y_min_f).abs().max(1e-18);
            let quant = |val: f64, lo: f64, span: f64| -> Result<Rat, LookupError> {
                let u = ((val - lo) / span).clamp(0.0, 1.0);
                let num = (u * 1_000_000.0).round() as i128;
                Rat::new(num, 1_000_000)
            };
            let ux = quant(best_pt[0], self.atlas.x_min_f, span_x)?;
            let uy = quant(best_pt[1], self.atlas.y_min_f, span_y)?;
            let rx = self.atlas.x_min.checked_add(
                self.atlas
                    .x_max
                    .checked_sub(self.atlas.x_min)?
                    .checked_mul(ux)?,
            )?;
            let ry = self.atlas.y_min.checked_add(
                self.atlas
                    .y_max
                    .checked_sub(self.atlas.y_min)?
                    .checked_mul(uy)?,
            )?;
            (rx, ry)
        };

        let in_target_verdict = |cx: Rat, cy: Rat| -> Option<usize> {
            let reg = self.atlas.classify_exact(cx, cy)?;
            if self.atlas.regimes[reg].verdict == target_verdict {
                Some(reg)
            } else {
                None
            }
        };

        let r_target = &self.atlas.regimes[best_reg];
        if in_target_verdict(tx, ty).is_none() {
            let n_v = r_target.vertices.len() as i128;
            let mut cx = Rat::ZERO;
            let mut cy = Rat::ZERO;
            for v in &r_target.vertices {
                cx = cx.checked_add(v[0])?;
                cy = cy.checked_add(v[1])?;
            }
            cx = cx.checked_div(Rat::from_int(n_v))?;
            cy = cy.checked_div(Rat::from_int(n_v))?;

            for step_den in [10_000i128, 1_000, 100, 10, 2, 1] {
                let eps_w = Rat::new(1, step_den)?;
                if let (Ok(dx_c), Ok(dy_c)) = (cx.checked_sub(tx), cy.checked_sub(ty)) {
                    if let (Ok(step_x), Ok(step_y)) =
                        (dx_c.checked_mul(eps_w), dy_c.checked_mul(eps_w))
                    {
                        if let (Ok(cand_x), Ok(cand_y)) =
                            (tx.checked_add(step_x), ty.checked_add(step_y))
                        {
                            if in_target_verdict(cand_x, cand_y).is_some() {
                                tx = cand_x;
                                ty = cand_y;
                                break;
                            }
                        }
                    }
                }
            }
        }

        let actual_target_reg = in_target_verdict(tx, ty).ok_or_else(|| {
            LookupError(format!(
                "failed to certify exact rational counterfactual witness in verdict '{}'",
                target_verdict
            ))
        })?;
        let txf = tx.to_f64();
        let tyf = ty.to_f64();
        let dx = txf - qx;
        let dy = tyf - qy;
        let l2 = (dx * dx + dy * dy).sqrt();
        let l1 = dx.abs() + dy.abs();
        let (_crowd, neighbors) = self.regime_knn(actual_target_reg, txf, tyf, k, None);

        Ok(CounterfactualReport {
            status: "determined".to_string(),
            already_in_target: false,
            source_regime_id: Some(src_reg),
            source_verdict: Some(src_verdict),
            target_regime_id: Some(actual_target_reg),
            target_verdict: target_verdict.to_string(),
            target_point: Some([tx.to_string(), ty.to_string()]),
            delta: Some([dx, dy]),
            l2_dist: Some(l2),
            l1_dist: Some(l1),
            certified_target_regime: true,
            neighbors,
        })
    }
}

fn exact_project_onto_segment(qx: Rat, qy: Rat, p0: [Rat; 2], p1: [Rat; 2]) -> Option<[Rat; 2]> {
    let dx = p1[0].checked_sub(p0[0]).ok()?;
    let dy = p1[1].checked_sub(p0[1]).ok()?;
    let len_sq = dx
        .checked_mul(dx)
        .ok()?
        .checked_add(dy.checked_mul(dy).ok()?)
        .ok()?;
    if len_sq.is_zero() {
        return Some(p0);
    }
    let wx = qx.checked_sub(p0[0]).ok()?;
    let wy = qy.checked_sub(p0[1]).ok()?;
    let dot = wx
        .checked_mul(dx)
        .ok()?
        .checked_add(wy.checked_mul(dy).ok()?)
        .ok()?;
    if dot <= Rat::ZERO {
        return Some(p0);
    }
    if dot >= len_sq {
        return Some(p1);
    }
    let t = dot.checked_div(len_sq).ok()?;
    let px = p0[0].checked_add(t.checked_mul(dx).ok()?).ok()?;
    let py = p0[1].checked_add(t.checked_mul(dy).ok()?).ok()?;
    Some([px, py])
}

pub fn parse_records_jsonl(raw: &str) -> Result<Vec<RecordInput>, LookupError> {
    parse_records_jsonl_with_axes(raw, None, None)
}

/// Parse 2D JSONL records accepting either the atlas's declared axis names
/// (`atlas.axis_x` / `atlas.axis_y`) or fallback `"x"` / `"y"` keys.
pub fn parse_records_jsonl_for_atlas(
    raw: &str,
    atlas: &Atlas2D,
) -> Result<Vec<RecordInput>, LookupError> {
    parse_records_jsonl_with_axes(
        raw,
        Some(atlas.axis_x.as_str()),
        Some(atlas.axis_y.as_str()),
    )
}

fn parse_records_jsonl_with_axes(
    raw: &str,
    axis_x: Option<&str>,
    axis_y: Option<&str>,
) -> Result<Vec<RecordInput>, LookupError> {
    let mut out = Vec::new();
    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val = parse_json(trimmed)
            .map_err(|e| LookupError(format!("line {}: {}", line_idx + 1, e)))?;
        let obj = val.as_obj()?;
        let id = obj
            .get("id")
            .ok_or_else(|| LookupError(format!("line {}: missing 'id'", line_idx + 1)))?
            .as_str()?
            .to_string();
        let extract = |axis_name: Option<&str>, short_key: &str| -> Result<Rat, LookupError> {
            let v = match axis_name {
                Some(name) => obj
                    .get(name)
                    .or_else(|| obj.get(short_key))
                    .ok_or_else(|| {
                        LookupError(format!(
                            "line {}: missing '{}'/'{}'",
                            line_idx + 1,
                            name,
                            short_key
                        ))
                    })?,
                None => obj.get(short_key).ok_or_else(|| {
                    LookupError(format!("line {}: missing '{}'", line_idx + 1, short_key))
                })?,
            };
            v.as_exact_rat().map_err(|e| {
                LookupError(format!(
                    "line {} field '{}': {}",
                    line_idx + 1,
                    short_key,
                    e
                ))
            })
        };
        let x = extract(axis_x, "x")?;
        let y = extract(axis_y, "y")?;
        let tags = match obj.get("tags") {
            Some(tv) => {
                let arr = tv.as_arr()?;
                let mut ts = Vec::with_capacity(arr.len());
                for item in arr {
                    ts.push(item.as_str()?.to_string());
                }
                ts
            }
            None => Vec::new(),
        };
        out.push(RecordInput { id, x, y, tags });
    }
    Ok(out)
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

pub fn run_benchmark(
    atlas: Atlas2D,
    n_records: usize,
    n_queries: usize,
    eps: Rat,
) -> Result<BenchReport, LookupError> {
    if n_records == 0 || n_queries == 0 {
        return Err(LookupError(
            "n_records and n_queries must be >= 1".to_string(),
        ));
    }
    let scale = 1000i128;
    let x0_scaled = (atlas.x_min.to_f64() * (scale as f64)).round() as i128;
    let x1_scaled = (atlas.x_max.to_f64() * (scale as f64)).round() as i128;
    let y0_scaled = (atlas.y_min.to_f64() * (scale as f64)).round() as i128;
    let y1_scaled = (atlas.y_max.to_f64() * (scale as f64)).round() as i128;
    let span_x = (x1_scaled - x0_scaled).max(1) as u64;
    let span_y = (y1_scaled - y0_scaled).max(1) as u64;

    let mut st = 0x2026_1215_u64;
    let mut coords = Vec::with_capacity(n_records);
    for _ in 0..n_records {
        let rx = x0_scaled + ((splitmix64(&mut st) % (span_x + 1)) as i128);
        let ry = y0_scaled + ((splitmix64(&mut st) % (span_y + 1)) as i128);
        coords.push((Rat::new(rx, scale)?, Rat::new(ry, scale)?));
    }

    let t_build = Instant::now();
    let idx = RegimeIndex::build_synthetic(atlas, &coords);
    let build_ms = t_build.elapsed().as_secs_f64() * 1000.0;

    let mut queries = Vec::with_capacity(n_queries);
    for _ in 0..n_queries {
        let rx = x0_scaled + ((splitmix64(&mut st) % (span_x + 1)) as i128);
        let ry = y0_scaled + ((splitmix64(&mut st) % (span_y + 1)) as i128);
        queries.push((Rat::new(rx, scale)?, Rat::new(ry, scale)?));
    }

    // 1. Locate (k=0) latency
    let mut loc_ns = Vec::with_capacity(n_queries);
    let mut loc_sink = 0usize;
    for &(qx, qy) in &queries {
        let t0 = Instant::now();
        let r = idx.locate(qx, qy, 0, None);
        loc_ns.push(t0.elapsed().as_nanos());
        loc_sink += r.crowd_k;
    }
    loc_ns.sort_unstable();
    let loc_avg_us = (loc_ns.iter().sum::<u128>() as f64) / (n_queries as f64) / 1000.0;
    let loc_p50_us = (loc_ns[(n_queries - 1) / 2] as f64) / 1000.0;
    let loc_p99_us = (loc_ns[((n_queries - 1) * 99 / 100).min(n_queries - 1)] as f64) / 1000.0;

    // 2. Locate + k=5 cliff-safe neighbors latency (full report vs zero-alloc raw) + brute-force exact neighbor verification
    let mut cliff_violations = 0usize;
    let t_knn = Instant::now();
    for &(qx, qy) in &queries {
        let r = idx.locate(qx, qy, 5, None);
        cliff_violations += r.cliff_violations;
        loc_sink += r.neighbors.len();
    }
    let neighbors_k5_avg_us = t_knn.elapsed().as_secs_f64() * 1_000_000.0 / (n_queries as f64);

    let mut raw_buf: Vec<(f64, u32)> = Vec::with_capacity(8);
    let t_knn_raw = Instant::now();
    for &(qx, qy) in &queries {
        if idx.locate_knn_raw(qx, qy, 5, &mut raw_buf).is_some() {
            loc_sink += raw_buf.len();
        }
    }
    let neighbors_k5_raw_avg_us =
        t_knn_raw.elapsed().as_secs_f64() * 1_000_000.0 / (n_queries as f64);

    // Non-vacuous geometric verification pass (outside timed loop): verify every returned neighbor's
    // raw coordinates (n.x, n.y) against classify_exact_bruteforce on a uniform subsample + tail.
    for &(qx, qy) in queries.iter().take(500) {
        let r = idx.locate(qx, qy, 5, None);
        let q_v = idx
            .atlas
            .classify_exact_bruteforce(qx, qy)
            .map(|ri| idx.atlas.regimes[ri].verdict.as_str());
        for n in &r.neighbors {
            let nx = Rat::parse(&n.x)?;
            let ny = Rat::parse(&n.y)?;
            let n_v = idx
                .atlas
                .classify_exact_bruteforce(nx, ny)
                .map(|ri| idx.atlas.regimes[ri].verdict.as_str());
            if n_v != q_v {
                cliff_violations += 1;
            }
        }
    }

    // 3. Partial-query early-exit rate & multi-point brute-force false-certainty check
    let mut early_exits = 0usize;
    let mut partial_false_certainty = 0usize;
    let mut early_checks: Vec<(PartialAxis, Rat, String)> = Vec::new();
    let t_part = Instant::now();
    for (qi, &(qx, qy)) in queries.iter().enumerate() {
        let (axis, val) = if qi % 2 == 0 {
            (PartialAxis::X, qx)
        } else {
            (PartialAxis::Y, qy)
        };
        let rep = idx.partial(axis, val)?;
        if rep.early_exit {
            early_exits += 1;
            if let Some(v) = rep.verdict {
                early_checks.push((axis, val, v));
            }
        }
    }
    let partial_avg_us = t_part.elapsed().as_secs_f64() * 1_000_000.0 / (n_queries as f64);
    for (axis, known_v, claimed) in early_checks {
        let (free_lo, free_hi) = match axis {
            PartialAxis::X => (idx.atlas.y_min, idx.atlas.y_max),
            PartialAxis::Y => (idx.atlas.x_min, idx.atlas.x_max),
        };
        let span = free_hi.checked_sub(free_lo)?;
        for frac in 0..=4_i128 {
            let free_v = free_lo.checked_add(span.checked_mul(Rat::new(frac, 4)?)?)?;
            let (sx, sy) = match axis {
                PartialAxis::X => (known_v, free_v),
                PartialAxis::Y => (free_v, known_v),
            };
            let actual = idx
                .atlas
                .classify_exact_bruteforce(sx, sy)
                .map(|ri| idx.atlas.regimes[ri].verdict.as_str());
            if actual != Some(claimed.as_str()) {
                partial_false_certainty += 1;
            }
        }
    }

    // 4. Cliff-band exact search
    let cb_iters = 50usize;
    let t_cb = Instant::now();
    let mut cb_hits = 0usize;
    for _ in 0..cb_iters {
        let rep = idx.cliff_band(eps, 50)?;
        cb_hits = rep.total_hits;
    }
    let cliff_band_avg_us = t_cb.elapsed().as_secs_f64() * 1_000_000.0 / (cb_iters as f64);

    // 5. Counterfactual queries (target = final verdict in sorted unique list)
    let verdicts = idx.atlas.unique_verdicts();
    let target_v = verdicts.last().unwrap().clone();
    let cf_n = n_queries.min(500);
    let t_cf = Instant::now();
    for &(qx, qy) in &queries[..cf_n] {
        let rep = idx.counterfactual(qx, qy, &target_v, 3)?;
        loc_sink += usize::from(rep.certified_target_regime);
    }
    let counterfactual_avg_us = t_cf.elapsed().as_secs_f64() * 1_000_000.0 / (cf_n as f64);
    std::hint::black_box(loc_sink);

    Ok(BenchReport {
        graph_id: idx.atlas.graph_id.clone(),
        n_records,
        n_queries,
        n_regimes: idx.atlas.regimes.len(),
        in_domain_records: n_records - idx.outside_scope_count,
        outside_scope_records: idx.outside_scope_count,
        build_ms,
        locate_avg_us: loc_avg_us,
        locate_p50_us: loc_p50_us,
        locate_p99_us: loc_p99_us,
        neighbors_k5_avg_us,
        neighbors_k5_raw_avg_us,
        cliff_violations,
        partial_avg_us,
        partial_early_exit_rate: (early_exits as f64) / (n_queries as f64),
        partial_false_certainty,
        cliff_band_eps: eps.to_string(),
        cliff_band_avg_us,
        cliff_band_hits: cb_hits,
        counterfactual_avg_us,
    })
}

fn json_f64(v: f64) -> JsonValue {
    if v.is_finite() {
        JsonValue::RawFloat(format!("{:.4}", v))
    } else {
        JsonValue::Null
    }
}

fn neighbor_to_json(n: &NeighborMatch) -> JsonValue {
    let mut m = BTreeMap::new();
    m.insert("id".to_string(), JsonValue::Str(n.id.clone()));
    m.insert("x".to_string(), JsonValue::Str(n.x.clone()));
    m.insert("y".to_string(), JsonValue::Str(n.y.clone()));
    m.insert("regime_id".to_string(), JsonValue::Int(n.regime_id as i128));
    m.insert("verdict".to_string(), JsonValue::Str(n.verdict.clone()));
    m.insert("dist_l2".to_string(), json_f64(n.dist_l2));
    m.insert("cliff_dist".to_string(), json_f64(n.cliff_dist));
    JsonValue::Object(m)
}

impl LocateReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("locate".to_string()));
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert(
            "regime_id".to_string(),
            self.regime_id
                .map(|v| JsonValue::Int(v as i128))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert("crowd_k".to_string(), JsonValue::Int(self.crowd_k as i128));
        m.insert(
            "nearest_cliff_dist".to_string(),
            self.nearest_cliff_dist
                .map(json_f64)
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "nearest_cliff_target_verdict".to_string(),
            self.nearest_cliff_target_verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "cliff_violations".to_string(),
            JsonValue::Int(self.cliff_violations as i128),
        );
        m.insert(
            "neighbors".to_string(),
            JsonValue::Array(self.neighbors.iter().map(neighbor_to_json).collect()),
        );
        JsonValue::Object(m)
    }
}

impl PartialReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("partial".to_string()));
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("early_exit".to_string(), JsonValue::Bool(self.early_exit));
        m.insert(
            "known_axis".to_string(),
            JsonValue::Str(self.known_axis.clone()),
        );
        m.insert(
            "known_value".to_string(),
            JsonValue::Str(self.known_value.clone()),
        );
        m.insert(
            "missing_axis".to_string(),
            self.missing_axis
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "possible_verdicts".to_string(),
            JsonValue::Array(
                self.possible_verdicts
                    .iter()
                    .map(|v| JsonValue::Str(v.clone()))
                    .collect(),
            ),
        );
        m.insert(
            "crowd_k_union".to_string(),
            JsonValue::Int(self.crowd_k_union as i128),
        );
        m.insert(
            "conditional_entropy_bits".to_string(),
            json_f64(self.conditional_entropy_bits),
        );
        m.insert(
            "crossing_intervals".to_string(),
            JsonValue::Array(
                self.crossing_intervals
                    .iter()
                    .map(|iv| {
                        let mut im = BTreeMap::new();
                        im.insert(
                            "regime_id".to_string(),
                            JsonValue::Int(iv.regime_id as i128),
                        );
                        im.insert("verdict".to_string(), JsonValue::Str(iv.verdict.clone()));
                        im.insert("lo".to_string(), JsonValue::Str(iv.lo.clone()));
                        im.insert("hi".to_string(), JsonValue::Str(iv.hi.clone()));
                        im.insert("crowd_k".to_string(), JsonValue::Int(iv.crowd_k as i128));
                        JsonValue::Object(im)
                    })
                    .collect(),
            ),
        );
        m.insert(
            "cliff_thresholds".to_string(),
            JsonValue::Array(
                self.cliff_thresholds
                    .iter()
                    .map(|ct| {
                        let mut cm = BTreeMap::new();
                        cm.insert("at".to_string(), JsonValue::Str(ct.at.clone()));
                        cm.insert(
                            "from_verdict".to_string(),
                            JsonValue::Str(ct.from_verdict.clone()),
                        );
                        cm.insert(
                            "to_verdict".to_string(),
                            JsonValue::Str(ct.to_verdict.clone()),
                        );
                        JsonValue::Object(cm)
                    })
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

impl CliffBandReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("cliff_band".to_string()));
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert("eps".to_string(), JsonValue::Str(self.eps.clone()));
        m.insert(
            "total_hits".to_string(),
            JsonValue::Int(self.total_hits as i128),
        );
        m.insert(
            "hits".to_string(),
            JsonValue::Array(
                self.hits
                    .iter()
                    .map(|h| {
                        let mut hm = BTreeMap::new();
                        hm.insert("id".to_string(), JsonValue::Str(h.id.clone()));
                        hm.insert("x".to_string(), JsonValue::Str(h.x.clone()));
                        hm.insert("y".to_string(), JsonValue::Str(h.y.clone()));
                        hm.insert("regime_id".to_string(), JsonValue::Int(h.regime_id as i128));
                        hm.insert("verdict".to_string(), JsonValue::Str(h.verdict.clone()));
                        hm.insert(
                            "target_verdict".to_string(),
                            JsonValue::Str(h.target_verdict.clone()),
                        );
                        hm.insert("cliff_dist".to_string(), json_f64(h.cliff_dist));
                        JsonValue::Object(hm)
                    })
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }

    pub fn to_json_string_direct(&self) -> String {
        let mut out = String::with_capacity(160 + self.hits.len() * 144);
        out.push_str("{\"eps\":");
        write_escaped_str(&self.eps, &mut out);
        out.push_str(",\"hits\":[");
        for (i, h) in self.hits.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"cliff_dist\":");
            if h.cliff_dist.is_finite() {
                let _ = write!(out, "{:.4}", h.cliff_dist);
            } else {
                out.push_str("null");
            }
            out.push_str(",\"id\":");
            write_escaped_str(&h.id, &mut out);
            let _ = write!(out, ",\"regime_id\":{}", h.regime_id);
            out.push_str(",\"target_verdict\":");
            write_escaped_str(&h.target_verdict, &mut out);
            out.push_str(",\"verdict\":");
            write_escaped_str(&h.verdict, &mut out);
            out.push_str(",\"x\":");
            write_escaped_str(&h.x, &mut out);
            out.push_str(",\"y\":");
            write_escaped_str(&h.y, &mut out);
            out.push('}');
        }
        out.push_str("],\"kind\":\"cliff_band\",\"schema\":");
        write_escaped_str(LOOKUP_SCHEMA_V1, &mut out);
        out.push_str(",\"status\":");
        write_escaped_str(&self.status, &mut out);
        let _ = write!(out, ",\"total_hits\":{}}}", self.total_hits);
        out
    }
}

impl CounterfactualReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("counterfactual".to_string()),
        );
        m.insert("status".to_string(), JsonValue::Str(self.status.clone()));
        m.insert(
            "already_in_target".to_string(),
            JsonValue::Bool(self.already_in_target),
        );
        m.insert(
            "source_regime_id".to_string(),
            self.source_regime_id
                .map(|v| JsonValue::Int(v as i128))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "source_verdict".to_string(),
            self.source_verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "target_regime_id".to_string(),
            self.target_regime_id
                .map(|v| JsonValue::Int(v as i128))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "target_verdict".to_string(),
            JsonValue::Str(self.target_verdict.clone()),
        );
        m.insert(
            "target_point".to_string(),
            self.target_point
                .as_ref()
                .map(|p| {
                    JsonValue::Array(vec![
                        JsonValue::Str(p[0].clone()),
                        JsonValue::Str(p[1].clone()),
                    ])
                })
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "delta".to_string(),
            self.delta
                .map(|d| JsonValue::Array(vec![json_f64(d[0]), json_f64(d[1])]))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "l2_dist".to_string(),
            self.l2_dist.map(json_f64).unwrap_or(JsonValue::Null),
        );
        m.insert(
            "l1_dist".to_string(),
            self.l1_dist.map(json_f64).unwrap_or(JsonValue::Null),
        );
        m.insert(
            "certified_target_regime".to_string(),
            JsonValue::Bool(self.certified_target_regime),
        );
        m.insert(
            "neighbors".to_string(),
            JsonValue::Array(self.neighbors.iter().map(neighbor_to_json).collect()),
        );
        JsonValue::Object(m)
    }
}

impl BenchReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("bench".to_string()));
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
            "n_regimes".to_string(),
            JsonValue::Int(self.n_regimes as i128),
        );
        m.insert(
            "in_domain_records".to_string(),
            JsonValue::Int(self.in_domain_records as i128),
        );
        m.insert(
            "outside_scope_records".to_string(),
            JsonValue::Int(self.outside_scope_records as i128),
        );
        m.insert("build_ms".to_string(), json_f64(self.build_ms));
        m.insert("locate_avg_us".to_string(), json_f64(self.locate_avg_us));
        m.insert("locate_p50_us".to_string(), json_f64(self.locate_p50_us));
        m.insert("locate_p99_us".to_string(), json_f64(self.locate_p99_us));
        m.insert(
            "neighbors_k5_avg_us".to_string(),
            json_f64(self.neighbors_k5_avg_us),
        );
        m.insert(
            "neighbors_k5_raw_avg_us".to_string(),
            json_f64(self.neighbors_k5_raw_avg_us),
        );
        m.insert(
            "cliff_violations".to_string(),
            JsonValue::Int(self.cliff_violations as i128),
        );
        m.insert("partial_avg_us".to_string(), json_f64(self.partial_avg_us));
        m.insert(
            "partial_early_exit_rate".to_string(),
            json_f64(self.partial_early_exit_rate),
        );
        m.insert(
            "partial_false_certainty".to_string(),
            JsonValue::Int(self.partial_false_certainty as i128),
        );
        m.insert(
            "cliff_band_eps".to_string(),
            JsonValue::Str(self.cliff_band_eps.clone()),
        );
        m.insert(
            "cliff_band_avg_us".to_string(),
            json_f64(self.cliff_band_avg_us),
        );
        m.insert(
            "cliff_band_hits".to_string(),
            JsonValue::Int(self.cliff_band_hits as i128),
        );
        m.insert(
            "counterfactual_avg_us".to_string(),
            json_f64(self.counterfactual_avg_us),
        );
        JsonValue::Object(m)
    }
}

impl StatsReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("stats".to_string()));
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("axis_x".to_string(), JsonValue::Str(self.axis_x.clone()));
        m.insert("axis_y".to_string(), JsonValue::Str(self.axis_y.clone()));
        m.insert("x_min".to_string(), JsonValue::Str(self.x_min.clone()));
        m.insert("x_max".to_string(), JsonValue::Str(self.x_max.clone()));
        m.insert("y_min".to_string(), JsonValue::Str(self.y_min.clone()));
        m.insert("y_max".to_string(), JsonValue::Str(self.y_max.clone()));
        m.insert(
            "n_records".to_string(),
            JsonValue::Int(self.n_records as i128),
        );
        m.insert(
            "in_domain_records".to_string(),
            JsonValue::Int(self.in_domain_records as i128),
        );
        m.insert(
            "outside_scope_records".to_string(),
            JsonValue::Int(self.outside_scope_records as i128),
        );
        m.insert(
            "n_regimes".to_string(),
            JsonValue::Int(self.n_regimes as i128),
        );
        m.insert(
            "n_cliffs".to_string(),
            JsonValue::Int(self.n_cliffs as i128),
        );
        m.insert(
            "regimes".to_string(),
            JsonValue::Array(
                self.regimes
                    .iter()
                    .map(|rs| {
                        let mut rm = BTreeMap::new();
                        rm.insert(
                            "regime_id".to_string(),
                            JsonValue::Int(rs.regime_id as i128),
                        );
                        rm.insert("verdict".to_string(), JsonValue::Str(rs.verdict.clone()));
                        rm.insert("crowd_k".to_string(), JsonValue::Int(rs.crowd_k as i128));
                        rm.insert("grid_dim".to_string(), JsonValue::Int(rs.grid_dim as i128));
                        rm.insert(
                            "cliff_edge_count".to_string(),
                            JsonValue::Int(rs.cliff_edge_count as i128),
                        );
                        rm.insert("x_min".to_string(), JsonValue::Str(rs.x_min.clone()));
                        rm.insert("x_max".to_string(), JsonValue::Str(rs.x_max.clone()));
                        rm.insert("y_min".to_string(), JsonValue::Str(rs.y_min.clone()));
                        rm.insert("y_max".to_string(), JsonValue::Str(rs.y_max.clone()));
                        JsonValue::Object(rm)
                    })
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct ExplorerRecordInfo {
    pub rec_idx: u32,
    pub id: String,
    pub x: Rat,
    pub y: Rat,
    pub xf: f64,
    pub yf: f64,
    pub regime_idx: Option<usize>,
    pub verdict: String,
    pub cliff_dist: f64,
}

impl RegimeIndex {
    pub(crate) fn record_info(&self, rec_idx: usize) -> ExplorerRecordInfo {
        let rec = &self.records[rec_idx];
        let verdict = match rec.regime_idx {
            Some(ri) => self.atlas.regimes[ri].verdict.clone(),
            None => "outsideScope".to_string(),
        };
        ExplorerRecordInfo {
            rec_idx: rec_idx as u32,
            id: self.ids.get(rec_idx),
            x: rec.x,
            y: rec.y,
            xf: rec.xf,
            yf: rec.yf,
            regime_idx: rec.regime_idx,
            verdict,
            cliff_dist: rec.cliff_dist,
        }
    }

    /// Samples up to `max_points` record indices, prioritizing near-cliff points first.
    pub(crate) fn sample_explorer_record_indices(&self, eps: Rat, max_points: usize) -> Vec<u32> {
        if max_points == 0 || self.records.is_empty() {
            return Vec::new();
        }
        let mut chosen = Vec::with_capacity(max_points.min(self.records.len()));
        let mut seen = vec![false; self.records.len()];

        // 1. Pull near-cliff points up to max_points / 2 so boundaries stay crisp.
        let half = (max_points / 2).max(1).min(max_points);
        if let Ok(band) = self.cliff_band(eps, half) {
            let eps_f = eps.to_f64();
            let mut near: Vec<(f64, u32)> = Vec::new();
            for b in &self.buckets {
                for &(d, rec_idx) in &b.cliff_sorted {
                    if d <= eps_f + 1e-6 {
                        near.push((d, rec_idx));
                    } else {
                        break;
                    }
                }
            }
            if band.total_hits > 0 && !near.is_empty() {
                near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                let stride = (near.len() / half).max(1);
                for &(_, rec_idx) in near.iter().step_by(stride) {
                    if chosen.len() >= half {
                        break;
                    }
                    let u = rec_idx as usize;
                    if !seen[u] {
                        seen[u] = true;
                        chosen.push(rec_idx);
                    }
                }
            }
        }

        // 2. Fill remaining budget with evenly strided records across all indices.
        if chosen.len() < max_points {
            let rem = max_points - chosen.len();
            let stride = (self.records.len() / rem).max(1);
            for rec_idx in (0..self.records.len()).step_by(stride) {
                if chosen.len() >= max_points {
                    break;
                }
                if !seen[rec_idx] {
                    seen[rec_idx] = true;
                    chosen.push(rec_idx as u32);
                }
            }
        }
        chosen
    }

    /// Computes unconstrained brute-force Euclidean `k`-NN across all in-domain records
    /// so the explorer can contrast cliff-safe retrieval against boundary-blind KNN leaks.
    pub(crate) fn unconstrained_knn_preview(
        &self,
        qx: f64,
        qy: f64,
        k: usize,
    ) -> Vec<NeighborMatch> {
        if k == 0 || self.records.is_empty() {
            return Vec::new();
        }
        let mut best: Vec<(f64, u32)> = Vec::with_capacity(k + 1);
        let mut kth_sq = f64::INFINITY;
        for (idx_u, rec) in self.records.iter().enumerate() {
            if rec.regime_idx.is_none() {
                continue;
            }
            let dx = rec.xf - qx;
            let dy = rec.yf - qy;
            let dsq = dx * dx + dy * dy;
            insert_sorted_knn(&mut best, &mut kth_sq, k, dsq, idx_u as u32);
        }
        best.into_iter()
            .map(|(dsq, r_u32)| {
                let rec = &self.records[r_u32 as usize];
                let ri = rec.regime_idx.unwrap();
                NeighborMatch {
                    id: self.ids.get(r_u32 as usize),
                    x: rat_to_string(rec.x),
                    y: rat_to_string(rec.y),
                    regime_id: ri,
                    verdict: self.atlas.regimes[ri].verdict.clone(),
                    dist_l2: dsq.sqrt(),
                    cliff_dist: rec.cliff_dist,
                }
            })
            .collect()
    }

    /// Picks a deterministic representative query near an active cliff edge (or domain center).
    pub(crate) fn suggest_near_cliff_query(&self) -> (Rat, Rat) {
        let two = Rat::from_int(2);
        if let Some(ce) = self.atlas.cliffs.first() {
            let mx = ce.p0[0]
                .checked_add(ce.p1[0])
                .and_then(|s| s.checked_div(two));
            let my = ce.p0[1]
                .checked_add(ce.p1[1])
                .and_then(|s| s.checked_div(two));
            if let (Ok(mx), Ok(my)) = (mx, my) {
                let left = &self.atlas.regimes[ce.left_regime];
                let mut cx = Rat::ZERO;
                let mut cy = Rat::ZERO;
                let n = Rat::from_int(left.vertices.len().max(1) as i128);
                let mut ok = true;
                for v in &left.vertices {
                    if let (Ok(ax), Ok(ay)) = (cx.checked_add(v[0]), cy.checked_add(v[1])) {
                        cx = ax;
                        cy = ay;
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    if let (Ok(cx), Ok(cy)) = (cx.checked_div(n), cy.checked_div(n)) {
                        // Step 1/32 from cliff midpoint toward left-regime centroid
                        if let (Ok(step), Ok(dx), Ok(dy)) =
                            (Rat::new(1, 32), cx.checked_sub(mx), cy.checked_sub(my))
                        {
                            if let (Ok(ox), Ok(oy)) = (
                                dx.checked_mul(step).and_then(|d| mx.checked_add(d)),
                                dy.checked_mul(step).and_then(|d| my.checked_add(d)),
                            ) {
                                return (ox, oy);
                            }
                        }
                    }
                }
                return (mx, my);
            }
        }
        let cx = self
            .atlas
            .x_min
            .checked_add(self.atlas.x_max)
            .and_then(|s| s.checked_div(two))
            .unwrap_or(self.atlas.x_min);
        let cy = self
            .atlas
            .y_min
            .checked_add(self.atlas.y_max)
            .and_then(|s| s.checked_div(two))
            .unwrap_or(self.atlas.y_min);
        (cx, cy)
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
    fn regime_index_zero_cliff_violations_and_exact_cliff_band() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let mut records = Vec::new();
        for iy in 0..20 {
            for ix in 0..20 {
                let x = Rat::from_int(ix * 5 + 2);
                let y = Rat::from_int(iy * 5 + 2);
                let tags = if ix % 2 == 0 {
                    vec!["edge".to_string()]
                } else {
                    vec!["core".to_string()]
                };
                records.push(RecordInput {
                    id: format!("rec_{}_{}", ix, iy),
                    x,
                    y,
                    tags,
                });
            }
        }
        let idx = RegimeIndex::build(atlas, &records);

        // Locate across domain: strictly 0 cliff violations verified independently by brute force
        for qy in (1..100).step_by(9) {
            for qx in (1..100).step_by(9) {
                let qx_r = Rat::from_int(qx);
                let qy_r = Rat::from_int(qy);
                let rep = idx.locate(qx_r, qy_r, 5, None);
                assert_eq!(rep.status, "determined");
                assert_eq!(rep.cliff_violations, 0);
                let bf_reg = idx.atlas.classify_exact_bruteforce(qx_r, qy_r).unwrap();
                let bf_verdict = idx.atlas.regimes[bf_reg].verdict.as_str();
                assert_eq!(rep.verdict.as_deref(), Some(bf_verdict));
                for n in &rep.neighbors {
                    let nx = Rat::parse(&n.x).unwrap();
                    let ny = Rat::parse(&n.y).unwrap();
                    let n_reg = idx.atlas.classify_exact_bruteforce(nx, ny).unwrap();
                    assert_eq!(idx.atlas.regimes[n_reg].verdict, bf_verdict);
                }
            }
        }

        // Tag filter intersects cleanly
        let tagged = idx.locate(Rat::from_int(12), Rat::from_int(12), 5, Some("edge"));
        assert!(tagged.crowd_k > 0);

        // Cliff band matches exact brute-force count over all verdict-opposing edges
        let eps = Rat::from_int(4);
        let cb = idx.cliff_band(eps, 500).unwrap();
        let mut bf_ids = BTreeSet::new();
        for rec in &records {
            let r_idx = idx.atlas.classify_exact_bruteforce(rec.x, rec.y).unwrap();
            let rv = &idx.atlas.regimes[r_idx].verdict;
            let hit = idx.atlas.cliffs.iter().any(|ce| {
                (ce.left_verdict == *rv) != (ce.right_verdict == *rv)
                    && ce.dist_sq_le_exact(rec.x, rec.y, eps)
            });
            if hit {
                bf_ids.insert(rec.id.clone());
            }
        }
        assert_eq!(cb.total_hits, bf_ids.len());
        let got_ids: BTreeSet<String> = cb.hits.iter().map(|h| h.id.clone()).collect();
        assert_eq!(got_ids, bf_ids);

        // Counterfactual from healthy (5, 5) to shed is certified inside shed
        let cf = idx
            .counterfactual(Rat::from_int(5), Rat::from_int(5), "shed", 3)
            .unwrap();
        assert_eq!(cf.status, "determined");
        assert!(!cf.already_in_target);
        assert!(cf.certified_target_regime);
        assert!(cf.l2_dist.unwrap() > 0.0);

        // Outside scope query
        let oos = idx.locate(Rat::from_int(150), Rat::from_int(50), 3, None);
        assert_eq!(oos.status, "outsideScope");
    }

    #[test]
    fn cliff_band_matches_bruteforce_exact_count_on_tiered_slo() {
        // B5 fails-before: regime 2 (shed, y >= 75) only has a direct label_flip edge on x <= 45,
        // while (46, 75.1) and (50, 75.1) sit within eps=5 of the oblique shed->escalate cliff across
        // the same-verdict rule_change seam at y=75!
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let records = vec![
            RecordInput {
                id: "near_rule_change_46".to_string(),
                x: Rat::from_int(46),
                y: Rat::parse("75.1").unwrap(),
                tags: vec![],
            },
            RecordInput {
                id: "near_rule_change_50".to_string(),
                x: Rat::from_int(50),
                y: Rat::parse("75.1").unwrap(),
                tags: vec![],
            },
            RecordInput {
                id: "deep_shed".to_string(),
                x: Rat::from_int(5),
                y: Rat::from_int(95),
                tags: vec![],
            },
        ];
        let idx = RegimeIndex::build(atlas, &records);

        let loc46 = idx.locate(Rat::from_int(46), Rat::parse("75.1").unwrap(), 5, None);
        assert_eq!(loc46.verdict.as_deref(), Some("shed"));
        assert_eq!(
            loc46.nearest_cliff_target_verdict.as_deref(),
            Some("escalate")
        );
        assert!(
            loc46.nearest_cliff_dist.unwrap() < 0.6,
            "expected ~0.4858, got {:?}",
            loc46.nearest_cliff_dist
        );

        let cb = idx.cliff_band(Rat::from_int(5), 10).unwrap();
        assert_eq!(cb.total_hits, 2);
        let ids: Vec<&str> = cb.hits.iter().map(|h| h.id.as_str()).collect();
        assert!(ids.contains(&"near_rule_change_46"));
        assert!(ids.contains(&"near_rule_change_50"));
    }

    #[test]
    fn partial_slice_on_axis_aligned_cliff_x90_is_monotonic_and_exact() {
        // B6 fails-before: x = 90 runs along an axis-aligned cliff separating regime 1/3 and regime 4/5.
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let idx = RegimeIndex::build(atlas, &[]);
        let rep = idx.partial(PartialAxis::X, Rat::from_int(90)).unwrap();
        assert_eq!(rep.status, "unresolved");
        assert_eq!(
            rep.possible_verdicts,
            vec![
                "escalate".to_string(),
                "shed".to_string(),
                "throttle".to_string()
            ]
        );
        // Intervals must be non-overlapping and strictly monotonic
        for w in rep.crossing_intervals.windows(2) {
            let h0 = Rat::parse(&w[0].hi).unwrap();
            let l1 = Rat::parse(&w[1].lo).unwrap();
            assert!(h0 <= l1, "overlapping intervals: {:?} vs {:?}", w[0], w[1]);
        }
        // Thresholds must only appear on genuine verdict transitions (180/7 and 390/7), never y=75!
        let ats: Vec<&str> = rep.cliff_thresholds.iter().map(|t| t.at.as_str()).collect();
        assert_eq!(ats, vec!["180/7", "390/7"]);

        // Also check y = 75 horizontal seam: [0, 45] touches lower-index regime 1 (escalate),
        // while (45, 100] lies in regime 2 (shed); partial must stay consistent with classify_exact!
        let rep_y75 = idx.partial(PartialAxis::Y, Rat::from_int(75)).unwrap();
        assert!(!rep_y75.early_exit);
        assert_eq!(
            rep_y75.possible_verdicts,
            vec!["escalate".to_string(), "shed".to_string()]
        );
        assert_eq!(rep_y75.cliff_thresholds.len(), 1);
        assert_eq!(rep_y75.cliff_thresholds[0].at, "45");
        assert_eq!(
            idx.locate(Rat::from_int(10), Rat::from_int(75), 0, None)
                .verdict
                .as_deref(),
            Some("escalate")
        );
        assert_eq!(
            idx.locate(Rat::from_int(50), Rat::from_int(75), 0, None)
                .verdict
                .as_deref(),
            Some("shed")
        );
    }

    #[test]
    fn counterfactual_certifies_on_micro_scale_domain() {
        // B7 fails-before: domain [0, 1e-7]^2 previously rounded back to (0, 0) under hardcoded 1e6 scale.
        let micro_json = r#"{
          "schema": "graphula/v1",
          "graph_id": "micro-domain",
          "axis_x": "x",
          "axis_y": "y",
          "regimes": [
            {
              "index": 0,
              "outputs": {"verdict": {"at_witness": {"status": "determined", "sym": "low"}}},
              "vertices": [{"x": "0", "y": "0"}, {"x": "1/20000000", "y": "0"}, {"x": "1/20000000", "y": "1/10000000"}, {"x": "0", "y": "1/10000000"}]
            },
            {
              "index": 1,
              "outputs": {"verdict": {"at_witness": {"status": "determined", "sym": "high"}}},
              "vertices": [{"x": "1/20000000", "y": "0"}, {"x": "1/10000000", "y": "0"}, {"x": "1/10000000", "y": "1/10000000"}, {"x": "1/20000000", "y": "1/10000000"}]
            }
          ],
          "adjacencies": [
            {
              "left_regime": 0,
              "right_regime": 1,
              "edge": [{"x": "1/20000000", "y": "0"}, {"x": "1/20000000", "y": "1/10000000"}]
            }
          ]
        }"#;
        let atlas = Atlas2D::from_json_str(micro_json).unwrap();
        let idx = RegimeIndex::build(atlas, &[]);
        let cf = idx
            .counterfactual(
                Rat::new(1, 100_000_000).unwrap(),
                Rat::new(1, 100_000_000).unwrap(),
                "high",
                3,
            )
            .unwrap();
        assert_eq!(cf.status, "determined");
        assert!(cf.certified_target_regime);
        let tp = cf.target_point.unwrap();
        let tx = Rat::parse(&tp[0]).unwrap();
        let ty = Rat::parse(&tp[1]).unwrap();
        assert_eq!(
            idx.atlas
                .classify_exact(tx, ty)
                .map(|r| idx.atlas.regimes[r].verdict.as_str()),
            Some("high")
        );
    }

    #[test]
    fn jsonl_rejects_raw_floats_fail_closed() {
        let err = parse_records_jsonl("{\"id\":\"bad\",\"x\":12.5,\"y\":\"10\"}\n").unwrap_err();
        assert!(err.to_string().contains("raw IEEE-754 float"));
    }

    #[test]
    fn parse_records_jsonl_for_atlas_accepts_named_and_fallback_axes() {
        let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        p.pop();
        p.pop();
        p.push("fixtures");
        p.push("tiered-slo-atlas2d.json");
        let atlas = Atlas2D::from_json_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        let raw =
            "{\"id\":\"named\",\"load_pct\":\"10\",\"error_rate_bps\":\"20\",\"tags\":[\"a\"]}\n\
                   {\"id\":\"short\",\"x\":\"15\",\"y\":\"25\"}\n";
        let recs = parse_records_jsonl_for_atlas(raw, &atlas).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].id, "named");
        assert_eq!(recs[0].x, Rat::from_int(10));
        assert_eq!(recs[0].y, Rat::from_int(20));
        assert_eq!(recs[0].tags, vec!["a".to_string()]);
        assert_eq!(recs[1].id, "short");
        assert_eq!(recs[1].x, Rat::from_int(15));
        assert_eq!(recs[1].y, Rat::from_int(25));

        let bad = "{\"id\":\"bad\",\"load_pct\":1.5,\"error_rate_bps\":\"20\"}\n";
        assert!(parse_records_jsonl_for_atlas(bad, &atlas).is_err());
    }

    #[test]
    fn radix_sort_matches_total_cmp_with_ties() {
        let mut st = 0x1234_5678_u64;
        let mut a = Vec::with_capacity(2000);
        for rec_idx in 0..2000_u32 {
            let v = if rec_idx % 7 == 0 {
                0.0f64
            } else if rec_idx % 5 == 0 {
                12.5f64
            } else {
                ((splitmix64(&mut st) % 50_000) as f64) / 100.0
            };
            a.push((v, rec_idx));
        }
        let mut b = a.clone();
        radix_sort_cliff_sorted(&mut a);
        b.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(&y.1)));
        assert_eq!(a.len(), b.len());
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            assert_eq!(
                x.0.to_bits(),
                y.0.to_bits(),
                "mismatch at {}: {:?} vs {:?}",
                i,
                x,
                y
            );
            assert_eq!(x.1, y.1, "tie-break mismatch at {}", i);
        }
    }

    #[test]
    fn adaptive_csr_knn_matches_bruteforce_exact_top_k() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let mut st = 0xCAFE_BABEu64;
        let mut records = Vec::with_capacity(4500);
        for i in 0..4500_usize {
            let rx = (splitmix64(&mut st) % 100_001) as i128;
            let ry = (splitmix64(&mut st) % 100_001) as i128;
            // Deliberately add some coordinate ties too
            let x = Rat::new(if i % 31 == 0 { 50_000 } else { rx }, 1000).unwrap();
            let y = Rat::new(if i % 37 == 0 { 50_000 } else { ry }, 1000).unwrap();
            records.push(RecordInput {
                id: format!("r_{}", i),
                x,
                y,
                tags: vec![],
            });
        }
        let idx = RegimeIndex::build(atlas, &records);

        let mut raw_buf = Vec::new();
        for qi in 0..100_usize {
            let (qx, qy) = match qi {
                0 => (Rat::ZERO, Rat::ZERO),
                1 => (Rat::from_int(100), Rat::from_int(100)),
                2 => (Rat::from_int(90), Rat::new(180, 7).unwrap()),
                3 => (Rat::from_int(45), Rat::from_int(75)),
                _ => {
                    let rx = (splitmix64(&mut st) % 100_001) as i128;
                    let ry = (splitmix64(&mut st) % 100_001) as i128;
                    (Rat::new(rx, 1000).unwrap(), Rat::new(ry, 1000).unwrap())
                }
            };
            let k = match qi % 3 {
                0 => 1,
                1 => 5,
                _ => 20,
            };
            let r_idx = idx.locate_knn_raw(qx, qy, k, &mut raw_buf).unwrap();
            assert_eq!(idx.locate_regime(qx, qy), Some(r_idx));

            let qxf = qx.to_f64();
            let qyf = qy.to_f64();
            let mut bf: Vec<(f64, u32)> = idx.buckets[r_idx]
                .record_indices
                .iter()
                .map(|&rec_idx| {
                    let rec = &idx.records[rec_idx as usize];
                    let dx = rec.xf - qxf;
                    let dy = rec.yf - qyf;
                    (dx * dx + dy * dy, rec_idx)
                })
                .collect();
            bf.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            bf.truncate(k);

            assert_eq!(raw_buf.len(), bf.len(), "qi={}", qi);
            for (g, w) in raw_buf.iter().zip(bf.iter()) {
                assert_eq!(g.0.to_bits(), w.0.to_bits(), "dist mismatch qi={}", qi);
                assert_eq!(g.1, w.1, "id mismatch qi={}", qi);
            }
        }
    }

    #[test]
    fn stats_report_matches_index_counts() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let records = vec![
            RecordInput {
                id: "a".to_string(),
                x: Rat::from_int(10),
                y: Rat::from_int(10),
                tags: vec![],
            },
            RecordInput {
                id: "b".to_string(),
                x: Rat::from_int(95),
                y: Rat::from_int(10),
                tags: vec![],
            },
            RecordInput {
                id: "oos".to_string(),
                x: Rat::from_int(150),
                y: Rat::from_int(10),
                tags: vec![],
            },
        ];
        let idx = RegimeIndex::build(atlas, &records);
        let st = idx.stats();
        assert_eq!(st.n_records, 3);
        assert_eq!(st.in_domain_records, 2);
        assert_eq!(st.outside_scope_records, 1);
        assert_eq!(st.n_regimes, 6);
        let sum_crowd: usize = st.regimes.iter().map(|r| r.crowd_k).sum();
        assert_eq!(sum_crowd, 2);
        for rs in &st.regimes {
            assert!(rs.grid_dim >= 1);
        }
        let j = st.to_json();
        assert_eq!(
            j.as_obj().unwrap().get("kind").unwrap().as_str().unwrap(),
            "stats"
        );
    }

    #[test]
    fn grid_cell_pruning_never_drops_closer_neighbor_on_ulp_seam() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let mut records = Vec::with_capacity(2400);
        records.push(RecordInput {
            id: "rec_0_closer".to_string(),
            x: Rat::parse("62.5").unwrap(),
            y: Rat::parse("75.1").unwrap(),
            tags: vec![],
        });
        records.push(RecordInput {
            id: "rec_1_farther".to_string(),
            x: Rat::from_int(61),
            y: Rat::parse("87.55993579437713").unwrap(),
            tags: vec![],
        });
        for i in 2..2400 {
            let x = Rat::from_int(80 + (i % 20) as i128);
            let y = Rat::from_int(76 + ((i / 20) % 24) as i128);
            records.push(RecordInput {
                id: format!("pad_{}", i),
                x,
                y,
                tags: vec![],
            });
        }
        let idx = RegimeIndex::build(atlas, &records);
        let qx = Rat::from_int(10);
        let qy = Rat::parse("75.1").unwrap();
        let rep = idx.locate(qx, qy, 1, None);
        assert_eq!(rep.neighbors[0].id, "rec_0_closer");

        let mut raw = Vec::new();
        let r_idx = idx.locate_knn_raw(qx, qy, 1, &mut raw).unwrap();
        assert!(idx.buckets[r_idx].nx * idx.buckets[r_idx].ny >= 256);
        assert_eq!(idx.ids.get(raw[0].1 as usize), "rec_0_closer");
    }

    #[test]
    fn cliff_band_handles_shifted_large_coordinate_domain_exactly() {
        use crate::atlas::Atlas2D;
        let base: i128 = 1_000_000_000_000;
        let raw = format!(
            r#"{{
  "schema": "graphula/v1",
  "graph_id": "shifted-domain-test",
  "axis_x": "x",
  "axis_y": "y",
  "regimes": [
    {{
      "index": 0,
      "outputs": {{"verdict": {{"at_witness": {{"status": "determined", "sym": "LOW", "type": "sym"}}}}}},
      "vertices": [
        {{"x": "{0}", "y": "0"}},
        {{"x": "{1}", "y": "0"}},
        {{"x": "{1}", "y": "100"}},
        {{"x": "{0}", "y": "100"}}
      ]
    }},
    {{
      "index": 1,
      "outputs": {{"verdict": {{"at_witness": {{"status": "determined", "sym": "HIGH", "type": "sym"}}}}}},
      "vertices": [
        {{"x": "{1}", "y": "0"}},
        {{"x": "{2}", "y": "0"}},
        {{"x": "{2}", "y": "100"}},
        {{"x": "{1}", "y": "100"}}
      ]
    }}
  ],
  "adjacencies": [
    {{
      "left_regime": 0,
      "right_regime": 1,
      "kind": "label_flip",
      "edge": [{{"x": "{1}", "y": "0"}}, {{"x": "{1}", "y": "100"}}]
    }}
  ]
}}"#,
            base,
            base + 50,
            base + 100
        );
        let atlas = Atlas2D::from_json_str(&raw).unwrap();
        let rec_in = RecordInput {
            id: "just_inside".to_string(),
            x: Rat::parse("1000000000054.99995").unwrap(),
            y: Rat::from_int(50),
            tags: vec![],
        };
        let rec_out = RecordInput {
            id: "just_outside".to_string(),
            x: Rat::parse("1000000000055.00005").unwrap(),
            y: Rat::from_int(50),
            tags: vec![],
        };

        let eps_in = Rat::new(499_999, 100_000).unwrap(); // 4.99999 >= 4.99995
        let eps_out = Rat::new(250_001, 50_000).unwrap(); // 5.00002 < 5.00005

        let idx_in = RegimeIndex::build(atlas.clone(), std::slice::from_ref(&rec_in));
        let band_only_in = idx_in.cliff_band(eps_in, 10).unwrap();
        assert_eq!(band_only_in.total_hits, 1);
        assert_eq!(band_only_in.hits[0].id, "just_inside");

        let idx_out = RegimeIndex::build(atlas.clone(), std::slice::from_ref(&rec_out));
        let band_only_out = idx_out.cliff_band(eps_out, 10).unwrap();
        assert_eq!(band_only_out.total_hits, 0);

        let idx_both = RegimeIndex::build(atlas, &[rec_in, rec_out]);
        let band_both_in = idx_both.cliff_band(eps_in, 10).unwrap();
        assert_eq!(band_both_in.total_hits, 1);
        assert_eq!(band_both_in.hits[0].id, "just_inside");
        let band_both_out = idx_both.cliff_band(eps_out, 10).unwrap();
        assert_eq!(band_both_out.total_hits, 1);
        assert_eq!(band_both_out.hits[0].id, "just_inside");
        assert_eq!(
            band_both_in.to_json_string_direct(),
            band_both_in.to_json().to_json_string()
        );
    }

    #[test]
    fn rare_bucket_flat_scan_and_selectivity_tag_filter_match_bruteforce() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let mut records = Vec::new();
        // 300 common-tag records in shed (x=10..30, y=80..98)
        for i in 0..300usize {
            let mut tags = vec!["common".to_string()];
            if i == 17 || i == 113 || i == 251 {
                tags.push("rare_tag".to_string());
            }
            records.push(RecordInput {
                id: format!("shed_{}", i),
                x: Rat::new((100 + (i % 200)) as i128, 10).unwrap(),
                y: Rat::new((800 + (i % 180)) as i128, 10).unwrap(),
                tags,
            });
        }
        // 40 rare-bucket records in healthy (x=1..20, y=1..20) all carrying "common"
        for i in 0..40usize {
            records.push(RecordInput {
                id: format!("healthy_{}", i),
                x: Rat::new((10 + (i * 4)) as i128, 10).unwrap(),
                y: Rat::new((10 + (i % 19) * 10) as i128, 10).unwrap(),
                tags: vec!["common".to_string()],
            });
        }
        let idx = RegimeIndex::build(atlas, &records);
        let h_reg = idx
            .locate_regime(Rat::from_int(5), Rat::from_int(5))
            .unwrap();
        assert_eq!(idx.buckets[h_reg].nx, 1);
        assert_eq!(idx.buckets[h_reg].ny, 1);

        // Flat scan k-NN parity
        let mut got = Vec::new();
        let qx = Rat::from_int(5);
        let qy = Rat::from_int(5);
        idx.locate_knn_raw(qx, qy, 7, &mut got).unwrap();
        let qxf = qx.to_f64();
        let qyf = qy.to_f64();
        let mut bf: Vec<(f64, u32)> = idx.buckets[h_reg]
            .record_indices
            .iter()
            .map(|&ri| {
                let r = &idx.records[ri as usize];
                ((r.xf - qxf).powi(2) + (r.yf - qyf).powi(2), ri)
            })
            .collect();
        bf.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        bf.truncate(7);
        assert_eq!(got, bf);

        // Rare-tag on large bucket (postings.len() <= bucket.len())
        let rare_hit = idx.locate(Rat::from_int(15), Rat::from_int(85), 5, Some("rare_tag"));
        assert_eq!(rare_hit.crowd_k, 3);
        assert_eq!(rare_hit.neighbors.len(), 3);
        assert_eq!(rare_hit.cliff_violations, 0);

        // Common-tag on rare bucket (postings.len() > bucket.len() => bucket scan + binary search)
        let common_hit = idx.locate(Rat::from_int(5), Rat::from_int(5), 5, Some("common"));
        assert_eq!(common_hit.crowd_k, 40);
        assert_eq!(common_hit.neighbors.len(), 5);
        assert_eq!(common_hit.cliff_violations, 0);

        // Unknown tag
        let miss = idx.locate(Rat::from_int(5), Rat::from_int(5), 5, Some("missing_tag"));
        assert_eq!(miss.crowd_k, 0);
        assert!(miss.neighbors.is_empty());
    }

    #[test]
    fn update_atlas_matches_fresh_build_and_reuses_untouched_buckets() {
        let v1 = load_atlas("tiered-slo-atlas2d.json");
        let v2 = load_atlas("tiered-slo-v2-atlas2d.json");
        let mut st: u64 = 0xD00D_F00D_CAFE_BABE;
        let mut records = Vec::with_capacity(1200);
        for i in 0..1200usize {
            let x = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            let y = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            records.push(RecordInput {
                id: format!("rec_{}", i),
                x,
                y,
                tags: vec![],
            });
        }

        let mut idx = RegimeIndex::build(v1.clone(), &records);
        // No-op update reuses every bucket
        let rep_noop = idx.update_atlas(v1.clone()).unwrap();
        assert_eq!(rep_noop.records_flipped, 0);
        assert_eq!(rep_noop.buckets_reused, rep_noop.buckets_total);
        assert_eq!(rep_noop.buckets_rebuilt, 0);

        // v1 -> v2 incremental update matches fresh build exactly
        let rep_v2 = idx.update_atlas(v2.clone()).unwrap();
        let fresh = RegimeIndex::build(v2.clone(), &records);
        assert_eq!(idx.outside_scope_count(), fresh.outside_scope_count());
        for (ri, (a, b)) in idx.records.iter().zip(fresh.records.iter()).enumerate() {
            assert_eq!(a.regime_idx, b.regime_idx, "rec {} regime mismatch", ri);
            assert_eq!(
                a.cliff_edge_idx, b.cliff_edge_idx,
                "rec {} cliff edge mismatch",
                ri
            );
            assert!((a.cliff_dist - b.cliff_dist).abs() <= 1e-12);
        }
        assert!(rep_v2.records_flipped > 0);
        let cb_inc = idx.cliff_band(Rat::from_int(5), 50).unwrap();
        let cb_fresh = fresh.cliff_band(Rat::from_int(5), 50).unwrap();
        assert_eq!(cb_inc.total_hits, cb_fresh.total_hits);
        assert_eq!(
            cb_inc.to_json_string_direct(),
            cb_fresh.to_json_string_direct()
        );

        let mut buf_a = Vec::new();
        let mut buf_b = Vec::new();
        for _ in 0..80 {
            let qx = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            let qy = Rat::new((splitmix64(&mut st) % 1001) as i128, 10).unwrap();
            assert_eq!(
                idx.locate_knn_raw(qx, qy, 5, &mut buf_a),
                fresh.locate_knn_raw(qx, qy, 5, &mut buf_b)
            );
            assert_eq!(buf_a, buf_b);
        }

        // Axis mismatch fails closed without mutating self
        let mut bad = v1;
        bad.axis_x = "wrong_axis".to_string();
        assert!(idx.update_atlas(bad).is_err());
        assert_eq!(idx.atlas.graph_id, v2.graph_id);
    }

    #[test]
    fn box_query_2d_fast_path_shares_degenerate_and_fuzz_zero_false_invariance() {
        let atlas = load_atlas("tiered-slo-atlas2d.json");
        let idx = RegimeIndex::build(atlas, &[]);

        // 1. Interior invariant box locks via fast path
        let inv = idx
            .box_query(
                Rat::from_int(5),
                Rat::from_int(15),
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
        assert!(inv.crossed_cliffs.is_empty());

        // 2. Cliff-straddling box around x=90 vertical cliff (y in [5, 15]: throttle vs shed)
        let strad = idx
            .box_query(
                Rat::from_int(85),
                Rat::from_int(95),
                Rat::from_int(5),
                Rat::from_int(15),
            )
            .unwrap();
        assert_eq!(strad.status, "cliff_straddling");
        assert!(!strad.invariant);
        assert!(strad.escalate);
        assert!(!strad.crossed_cliffs.is_empty());
        assert!(strad.box_entropy_bits > 0.0);
        let sum_shares: f64 = strad.verdict_shares.values().sum();
        assert!((sum_shares - 1.0).abs() < 1e-4, "sum={}", sum_shares);

        // 3. Partially outside domain escalates even if in-domain slice is pure
        let part_oos = idx
            .box_query(
                Rat::from_int(-5),
                Rat::from_int(10),
                Rat::from_int(5),
                Rat::from_int(15),
            )
            .unwrap();
        assert!(part_oos.partially_outside_domain);
        assert!(!part_oos.invariant);
        assert!(part_oos.escalate);

        // 4. Fully outside domain
        let oos = idx
            .box_query(
                Rat::from_int(110),
                Rat::from_int(120),
                Rat::from_int(5),
                Rat::from_int(15),
            )
            .unwrap();
        assert_eq!(oos.status, "outsideScope");
        assert!(!oos.invariant);
        assert!(oos.escalate);

        // 5. Degenerate 0D point & 1D segment
        let pt = idx
            .box_query(
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
                Rat::from_int(10),
            )
            .unwrap();
        assert!(pt.invariant);
        assert_eq!(pt.verdict.as_deref(), Some("healthy"));

        let seg_mix = idx
            .box_query(
                Rat::from_int(85),
                Rat::from_int(95),
                Rat::from_int(10),
                Rat::from_int(10),
            )
            .unwrap();
        assert!(!seg_mix.invariant);
        assert!(seg_mix.escalate);

        // 6. Invalid min > max fails closed
        assert!(idx
            .box_query(
                Rat::from_int(20),
                Rat::from_int(10),
                Rat::from_int(0),
                Rat::from_int(10),
            )
            .is_err());

        // 7. Randomized 200-box dense verification: strictly 0 false invariances
        let mut st: u64 = 0xB0C5_2D00_2026_1218;
        for bi in 0..200usize {
            let cx = (splitmix64(&mut st) % 1001) as i128;
            let cy = (splitmix64(&mut st) % 1001) as i128;
            let rx = ((splitmix64(&mut st) % 120) + 1) as i128;
            let ry = ((splitmix64(&mut st) % 120) + 1) as i128;
            let x0 = Rat::new((cx - rx).max(0), 10).unwrap();
            let x1 = Rat::new((cx + rx).min(1000), 10).unwrap();
            let y0 = Rat::new((cy - ry).max(0), 10).unwrap();
            let y1 = Rat::new((cy + ry).min(1000), 10).unwrap();
            let rep = idx.box_query(x0, x1, y0, y1).unwrap();
            if rep.invariant {
                let want = rep.verdict.as_deref().unwrap();
                for ix in 0..=4i128 {
                    for iy in 0..=4i128 {
                        let tx = x0
                            .checked_add(
                                x1.checked_sub(x0)
                                    .unwrap()
                                    .checked_mul(Rat::new(ix, 4).unwrap())
                                    .unwrap(),
                            )
                            .unwrap();
                        let ty = y0
                            .checked_add(
                                y1.checked_sub(y0)
                                    .unwrap()
                                    .checked_mul(Rat::new(iy, 4).unwrap())
                                    .unwrap(),
                            )
                            .unwrap();
                        let r = idx.atlas.classify_exact(tx, ty).unwrap();
                        assert_eq!(
                            idx.atlas.regimes[r].verdict, want,
                            "false invariance box {} at ({}, {})",
                            bi, tx, ty
                        );
                    }
                }
            }
        }
    }
}
