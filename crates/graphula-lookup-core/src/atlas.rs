use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::error::LookupError;
use crate::index::LOOKUP_SCHEMA_V1;
use crate::json::{parse_json, JsonValue};
use crate::rational::{gcd_u128, halfspace_eval_sign, rat_to_string, BigRat, Rat, I512};
use crate::rules::{clip_polygon_halfspace, polygon_area2_br};

pub const GRAPHULA_SCHEMA_V1: &str = "graphula/v1";
pub const TILE_GRID: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct HalfSpace {
    /// Inward half-space `a*x + b*y <= c` (or `< c` when `strict`) with primitive integer coefficients.
    pub a: i128,
    pub b: i128,
    pub c: i128,
    pub strict: bool,
}

impl HalfSpace {
    #[inline]
    pub const fn closed(a: i128, b: i128, c: i128) -> Self {
        Self {
            a,
            b,
            c,
            strict: false,
        }
    }

    #[inline]
    pub const fn strict(a: i128, b: i128, c: i128) -> Self {
        Self {
            a,
            b,
            c,
            strict: true,
        }
    }

    #[inline]
    pub fn eval_sign(&self, x: Rat, y: Rat) -> Ordering {
        halfspace_eval_sign(self.a, self.b, self.c, x, y)
    }

    #[inline]
    pub fn contains(&self, x: Rat, y: Rat) -> bool {
        let ord = self.eval_sign(x, y);
        if self.strict {
            ord == Ordering::Less
        } else {
            ord != Ordering::Greater
        }
    }

    #[inline]
    pub fn strictly_inside(&self, x: Rat, y: Rat) -> bool {
        self.eval_sign(x, y) == Ordering::Less
    }
}

#[derive(Debug, Clone)]
pub struct RegimePolygon {
    pub index: usize,
    pub verdict: String,
    pub vertices: Vec<[Rat; 2]>,
    pub half_spaces: Vec<HalfSpace>,
    pub x_min: Rat,
    pub x_max: Rat,
    pub y_min: Rat,
    pub y_max: Rat,
    /// Indices into `Atlas2D::cliffs` of every verdict-flipping edge adjacent to `self.verdict`
    /// (including non-adjacent edges separated by same-verdict `rule_change` boundaries).
    pub verdict_cliff_indices: Vec<usize>,
    pub has_verdict_cliff: bool,
}

impl RegimePolygon {
    pub fn contains_exact(&self, x: Rat, y: Rat) -> bool {
        if x < self.x_min || x > self.x_max || y < self.y_min || y > self.y_max {
            return false;
        }
        self.half_spaces.iter().all(|hs| hs.contains(x, y))
    }

    pub fn strictly_contains_exact(&self, x: Rat, y: Rat) -> bool {
        if x <= self.x_min || x >= self.x_max || y <= self.y_min || y >= self.y_max {
            return false;
        }
        self.half_spaces.iter().all(|hs| hs.strictly_inside(x, y))
    }

    /// Approximate Euclidean minimum squared distance + nearest edge endpoints from `(qx, qy)` to
    /// any edge of this convex polygon (exact witness certification uses `Rat` / `BigRat`).
    pub fn min_point_dist_sq_f64(&self, qx: f64, qy: f64) -> (f64, [f64; 2], [Rat; 2], [Rat; 2]) {
        let mut best_sq = f64::INFINITY;
        let mut best_pt = [0.0f64, 0.0f64];
        let mut best_p0 = self.vertices[0];
        let mut best_p1 = self.vertices[0];
        let n = self.vertices.len();
        for i in 0..n {
            let e0 = self.vertices[i];
            let e1 = self.vertices[(i + 1) % n];
            let p0 = [e0[0].to_f64(), e0[1].to_f64()];
            let p1 = [e1[0].to_f64(), e1[1].to_f64()];
            let (dsq, proj) = seg_dist_sq_f64(qx, qy, p0, p1);
            if dsq < best_sq {
                best_sq = dsq;
                best_pt = proj;
                best_p0 = e0;
                best_p1 = e1;
            }
        }
        (best_sq, best_pt, best_p0, best_p1)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CliffEdgeFastI128 {
    pub p0x: i128,
    pub p0y: i128,
    pub p1x: i128,
    pub p1y: i128,
    pub dx: i128,
    pub dy: i128,
    pub len_sq: i128,
}

impl CliffEdgeFastI128 {
    #[inline]
    fn dist_sq_le_exact_i128(&self, qx: i128, qy: i128, eps: i128) -> Option<bool> {
        let eps_sq = eps.checked_mul(eps)?;
        let wx = qx.checked_sub(self.p0x)?;
        let wy = qy.checked_sub(self.p0y)?;
        if self.len_sq == 0 {
            let d2 = wx.checked_mul(wx)?.checked_add(wy.checked_mul(wy)?)?;
            return Some(d2 <= eps_sq);
        }
        let dot = wx
            .checked_mul(self.dx)?
            .checked_add(wy.checked_mul(self.dy)?)?;
        if dot <= 0 {
            let d2 = wx.checked_mul(wx)?.checked_add(wy.checked_mul(wy)?)?;
            return Some(d2 <= eps_sq);
        }
        if dot >= self.len_sq {
            let ex = qx.checked_sub(self.p1x)?;
            let ey = qy.checked_sub(self.p1y)?;
            let d2 = ex.checked_mul(ex)?.checked_add(ey.checked_mul(ey)?)?;
            return Some(d2 <= eps_sq);
        }
        let cross = wx
            .checked_mul(self.dy)?
            .checked_sub(wy.checked_mul(self.dx)?)?;
        let cross_sq = cross.checked_mul(cross)?;
        let rhs = eps_sq.checked_mul(self.len_sq)?;
        Some(cross_sq <= rhs)
    }
}

#[derive(Debug, Clone)]
pub struct CliffEdge {
    pub index: usize,
    pub left_regime: usize,
    pub right_regime: usize,
    pub left_verdict: String,
    pub right_verdict: String,
    pub p0: [Rat; 2],
    pub p1: [Rat; 2],
    pub p0f: [f64; 2],
    pub p1f: [f64; 2],
    pub dxf: f64,
    pub dyf: f64,
    pub inv_len_sq_f: f64,
    dx_r: Option<Rat>,
    dy_r: Option<Rat>,
    len_sq_r: Option<Rat>,
    int_fast: Option<CliffEdgeFastI128>,
}

impl CliffEdge {
    pub fn new(
        index: usize,
        left_regime: usize,
        right_regime: usize,
        left_verdict: String,
        right_verdict: String,
        p0: [Rat; 2],
        p1: [Rat; 2],
    ) -> Self {
        let p0f = [p0[0].to_f64(), p0[1].to_f64()];
        let p1f = [p1[0].to_f64(), p1[1].to_f64()];
        let dxf = p1f[0] - p0f[0];
        let dyf = p1f[1] - p0f[1];
        let len_sq = dxf * dxf + dyf * dyf;
        let inv_len_sq_f = if len_sq > 0.0 { 1.0 / len_sq } else { 0.0 };
        let dx_r = p1[0].checked_sub(p0[0]).ok();
        let dy_r = p1[1].checked_sub(p0[1]).ok();
        let len_sq_r = dx_r.and_then(|dx| {
            let dy = dy_r?;
            dx.checked_mul(dx)
                .ok()?
                .checked_add(dy.checked_mul(dy).ok()?)
                .ok()
        });
        let int_fast = if p0[0].den == 1 && p0[1].den == 1 && p1[0].den == 1 && p1[1].den == 1 {
            (|| -> Option<CliffEdgeFastI128> {
                let p0x = p0[0].num;
                let p0y = p0[1].num;
                let p1x = p1[0].num;
                let p1y = p1[1].num;
                let dx = p1x.checked_sub(p0x)?;
                let dy = p1y.checked_sub(p0y)?;
                let len_sq_i = dx.checked_mul(dx)?.checked_add(dy.checked_mul(dy)?)?;
                Some(CliffEdgeFastI128 {
                    p0x,
                    p0y,
                    p1x,
                    p1y,
                    dx,
                    dy,
                    len_sq: len_sq_i,
                })
            })()
        } else {
            None
        };
        Self {
            index,
            left_regime,
            right_regime,
            left_verdict,
            right_verdict,
            p0,
            p1,
            p0f,
            p1f,
            dxf,
            dyf,
            inv_len_sq_f,
            dx_r,
            dy_r,
            len_sq_r,
            int_fast,
        }
    }

    #[inline]
    pub fn dist_sq_f64(&self, qx: f64, qy: f64) -> f64 {
        let wx = qx - self.p0f[0];
        let wy = qy - self.p0f[1];
        if self.inv_len_sq_f == 0.0 {
            return wx * wx + wy * wy;
        }
        let t = ((wx * self.dxf + wy * self.dyf) * self.inv_len_sq_f).clamp(0.0, 1.0);
        let ex = wx - t * self.dxf;
        let ey = wy - t * self.dyf;
        ex * ex + ey * ey
    }

    #[inline]
    fn dist_sq_le_exact_fast(&self, qx: Rat, qy: Rat, eps: Rat) -> Option<bool> {
        if let Some(fast) = self.int_fast {
            if qx.den == 1 && qy.den == 1 && eps.den == 1 {
                if let Some(ans) = fast.dist_sq_le_exact_i128(qx.num, qy.num, eps.num) {
                    return Some(ans);
                }
            }
        }
        let dx = self.dx_r?;
        let dy = self.dy_r?;
        let len_sq = self.len_sq_r?;
        let eps_sq = eps.checked_mul(eps).ok()?;
        let wx = qx.checked_sub(self.p0[0]).ok()?;
        let wy = qy.checked_sub(self.p0[1]).ok()?;

        if len_sq.is_zero() {
            let d2 = wx
                .checked_mul(wx)
                .ok()?
                .checked_add(wy.checked_mul(wy).ok()?)
                .ok()?;
            return Some(d2 <= eps_sq);
        }
        let dot = wx
            .checked_mul(dx)
            .ok()?
            .checked_add(wy.checked_mul(dy).ok()?)
            .ok()?;
        if dot <= Rat::ZERO {
            let d2 = wx
                .checked_mul(wx)
                .ok()?
                .checked_add(wy.checked_mul(wy).ok()?)
                .ok()?;
            return Some(d2 <= eps_sq);
        }
        if dot >= len_sq {
            let ex = qx.checked_sub(self.p1[0]).ok()?;
            let ey = qy.checked_sub(self.p1[1]).ok()?;
            let d2 = ex
                .checked_mul(ex)
                .ok()?
                .checked_add(ey.checked_mul(ey).ok()?)
                .ok()?;
            return Some(d2 <= eps_sq);
        }
        let cross = wx
            .checked_mul(dy)
            .ok()?
            .checked_sub(wy.checked_mul(dx).ok()?)
            .ok()?;
        let cross_sq = cross.checked_mul(cross).ok()?;
        let rhs = eps_sq.checked_mul(len_sq).ok()?;
        Some(cross_sq <= rhs)
    }

    /// Arbitrary-precision `BigRat` fallback for squared distance `<= eps^2`.
    pub fn dist_sq_le_exact_bigrat(&self, qx: Rat, qy: Rat, eps: Rat) -> bool {
        let p0x = BigRat::from_rat(self.p0[0]);
        let p0y = BigRat::from_rat(self.p0[1]);
        let p1x = BigRat::from_rat(self.p1[0]);
        let p1y = BigRat::from_rat(self.p1[1]);
        let qxb = BigRat::from_rat(qx);
        let qyb = BigRat::from_rat(qy);
        let eps_b = BigRat::from_rat(eps);
        let eps_sq = eps_b.mul_br(&eps_b);

        let dx = p1x.sub_br(&p0x);
        let dy = p1y.sub_br(&p0y);
        let len_sq = dx.mul_br(&dx).add_br(&dy.mul_br(&dy));
        let wx = qxb.sub_br(&p0x);
        let wy = qyb.sub_br(&p0y);

        if len_sq.is_zero() {
            let d2 = wx.mul_br(&wx).add_br(&wy.mul_br(&wy));
            return d2.cmp_br(&eps_sq) != Ordering::Greater;
        }
        let dot = wx.mul_br(&dx).add_br(&wy.mul_br(&dy));
        if dot.num.signum() <= 0 {
            let d2 = wx.mul_br(&wx).add_br(&wy.mul_br(&wy));
            return d2.cmp_br(&eps_sq) != Ordering::Greater;
        }
        if dot.cmp_br(&len_sq) != Ordering::Less {
            let ex = qxb.sub_br(&p1x);
            let ey = qyb.sub_br(&p1y);
            let d2 = ex.mul_br(&ex).add_br(&ey.mul_br(&ey));
            return d2.cmp_br(&eps_sq) != Ordering::Greater;
        }
        let cross = wx.mul_br(&dy).sub_br(&wy.mul_br(&dx));
        let cross_sq = cross.mul_br(&cross);
        let rhs = eps_sq.mul_br(&len_sq);
        cross_sq.cmp_br(&rhs) != Ordering::Greater
    }

    /// Overflow-free exact check whether squared distance from `(qx, qy)` to segment `[p0, p1]`
    /// is `<= eps^2` (checked `i128` rational fast path with `BigRat` fallback).
    #[inline]
    pub fn dist_sq_le_exact(&self, qx: Rat, qy: Rat, eps: Rat) -> bool {
        if let Some(ans) = self.dist_sq_le_exact_fast(qx, qy, eps) {
            ans
        } else {
            self.dist_sq_le_exact_bigrat(qx, qy, eps)
        }
    }
}

#[inline]
pub fn seg_dist_sq_f64(qx: f64, qy: f64, p0: [f64; 2], p1: [f64; 2]) -> (f64, [f64; 2]) {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 0.0 {
        let ex = qx - p0[0];
        let ey = qy - p0[1];
        return (ex * ex + ey * ey, p0);
    }
    let t = (((qx - p0[0]) * dx + (qy - p0[1]) * dy) / len_sq).clamp(0.0, 1.0);
    let px = p0[0] + t * dx;
    let py = p0[1] + t * dy;
    let ex = qx - px;
    let ey = qy - py;
    (ex * ex + ey * ey, [px, py])
}

#[derive(Debug, Clone)]
enum TileCell {
    Pure(usize),
    Boundary(Vec<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialAxis {
    X,
    Y,
}

#[derive(Debug, Clone)]
pub struct BoxCliffHit {
    pub cliff_edge_index: usize,
    pub left_verdict: String,
    pub right_verdict: String,
}

#[derive(Debug, Clone)]
pub struct BoxQueryReport {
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
    pub verdict: Option<String>,
    pub center_verdict: Option<String>,
    pub reachable_verdicts: Vec<String>,
    pub verdict_shares: BTreeMap<String, f64>,
    pub box_entropy_bits: f64,
    pub center_cliff_dist: Option<f64>,
    pub crossed_cliffs: Vec<BoxCliffHit>,
}

impl BoxQueryReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("box_query".to_string()));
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
            "center_cliff_dist".to_string(),
            self.center_cliff_dist
                .map(|d| JsonValue::RawFloat(format!("{:.6}", d)))
                .unwrap_or(JsonValue::Null),
        );
        let j_cliffs = self
            .crossed_cliffs
            .iter()
            .map(|c| {
                let mut cm = BTreeMap::new();
                cm.insert(
                    "cliff_edge_index".to_string(),
                    JsonValue::Int(c.cliff_edge_index as i128),
                );
                cm.insert(
                    "left_verdict".to_string(),
                    JsonValue::Str(c.left_verdict.clone()),
                );
                cm.insert(
                    "right_verdict".to_string(),
                    JsonValue::Str(c.right_verdict.clone()),
                );
                JsonValue::Object(cm)
            })
            .collect();
        m.insert("crossed_cliffs".to_string(), JsonValue::Array(j_cliffs));
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct ConvexQueryReport {
    pub graph_id: String,
    pub status: String,
    pub invariant: bool,
    pub escalate: bool,
    pub fast_path_locked: bool,
    pub partially_outside_domain: bool,
    pub vertices: Vec<[String; 2]>,
    pub polygon_area: f64,
    pub verdict: Option<String>,
    pub centroid_verdict: Option<String>,
    pub reachable_verdicts: Vec<String>,
    pub verdict_shares: BTreeMap<String, f64>,
    pub convex_entropy_bits: f64,
    pub crossed_cliffs: Vec<BoxCliffHit>,
}

impl ConvexQueryReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("convex_query".to_string()),
        );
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
        m.insert(
            "vertices".to_string(),
            JsonValue::Array(
                self.vertices
                    .iter()
                    .map(|p| {
                        JsonValue::Array(vec![
                            JsonValue::Str(p[0].clone()),
                            JsonValue::Str(p[1].clone()),
                        ])
                    })
                    .collect(),
            ),
        );
        m.insert(
            "polygon_area".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.polygon_area)),
        );
        m.insert(
            "verdict".to_string(),
            self.verdict
                .as_ref()
                .map(|v| JsonValue::Str(v.clone()))
                .unwrap_or(JsonValue::Null),
        );
        m.insert(
            "centroid_verdict".to_string(),
            self.centroid_verdict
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
            "convex_entropy_bits".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.convex_entropy_bits)),
        );
        let j_cliffs = self
            .crossed_cliffs
            .iter()
            .map(|c| {
                let mut cm = BTreeMap::new();
                cm.insert(
                    "cliff_edge_index".to_string(),
                    JsonValue::Int(c.cliff_edge_index as i128),
                );
                cm.insert(
                    "left_verdict".to_string(),
                    JsonValue::Str(c.left_verdict.clone()),
                );
                cm.insert(
                    "right_verdict".to_string(),
                    JsonValue::Str(c.right_verdict.clone()),
                );
                JsonValue::Object(cm)
            })
            .collect();
        m.insert("crossed_cliffs".to_string(), JsonValue::Array(j_cliffs));
        JsonValue::Object(m)
    }
}

/// Parses a JSON polygon encoded as `[[x, y], ...]` or `[{"x": ..., "y": ...}, ...]`.
/// Rejects raw IEEE-754 floats fail-closed.
pub fn parse_polygon_json(raw: &str) -> Result<Vec<[Rat; 2]>, LookupError> {
    let val = parse_json(raw)?;
    let arr = val.as_arr()?;
    if arr.len() < 3 {
        return Err(LookupError(
            "convex query polygon requires at least 3 vertices".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        match item {
            JsonValue::Array(pair) => {
                if pair.len() != 2 {
                    return Err(LookupError(format!(
                        "polygon vertex[{}] expected [x, y] pair",
                        i
                    )));
                }
                let x = pair[0]
                    .as_exact_rat()
                    .map_err(|e| LookupError(format!("polygon vertex[{}].x: {}", i, e)))?;
                let y = pair[1]
                    .as_exact_rat()
                    .map_err(|e| LookupError(format!("polygon vertex[{}].y: {}", i, e)))?;
                out.push([x, y]);
            }
            JsonValue::Object(obj) => {
                let x = obj
                    .get("x")
                    .ok_or_else(|| LookupError(format!("polygon vertex[{}] missing 'x'", i)))?
                    .as_exact_rat()
                    .map_err(|e| LookupError(format!("polygon vertex[{}].x: {}", i, e)))?;
                let y = obj
                    .get("y")
                    .ok_or_else(|| LookupError(format!("polygon vertex[{}] missing 'y'", i)))?
                    .as_exact_rat()
                    .map_err(|e| LookupError(format!("polygon vertex[{}].y: {}", i, e)))?;
                out.push([x, y]);
            }
            _ => {
                return Err(LookupError(format!(
                    "polygon vertex[{}] expected [x, y] or {{\"x\", \"y\"}}",
                    i
                )));
            }
        }
    }
    Ok(out)
}

/// Exact 1D rational Liang-Barsky test for segment `p0..p1` vs convex half-spaces `a*x + b*y <= c`.
fn segment_intersects_convex_br(
    p0: [Rat; 2],
    p1: [Rat; 2],
    halfspaces: &[(BigRat, BigRat, BigRat)],
) -> bool {
    let s0x = BigRat::from_rat(p0[0]);
    let s0y = BigRat::from_rat(p0[1]);
    let dx = BigRat::from_rat(p1[0]).sub_br(&s0x);
    let dy = BigRat::from_rat(p1[1]).sub_br(&s0y);
    let mut t0 = BigRat::from_i128(0);
    let mut t1 = BigRat::from_i128(1);
    for (a, b, c) in halfspaces {
        let p = a.mul_br(&dx).add_br(&b.mul_br(&dy));
        let q = c.sub_br(&a.mul_br(&s0x)).sub_br(&b.mul_br(&s0y));
        if p.is_zero() {
            if q.num.signum() < 0 {
                return false;
            }
            continue;
        }
        let Ok(r) = q.div_br(&p) else {
            return false;
        };
        if p.num.signum() < 0 {
            if r.cmp_br(&t1) == Ordering::Greater {
                return false;
            }
            if r.cmp_br(&t0) == Ordering::Greater {
                t0 = r;
            }
        } else {
            if r.cmp_br(&t0) == Ordering::Less {
                return false;
            }
            if r.cmp_br(&t1) == Ordering::Less {
                t1 = r;
            }
        }
    }
    t0.cmp_br(&t1) != Ordering::Greater
}

fn bigrat_to_f64_lossy(br: &BigRat) -> f64 {
    if br.is_zero() {
        return 0.0;
    }
    if let Ok(r) = br.to_rat() {
        return r.to_f64();
    }
    let sign = if br.num.neg { -1.0 } else { 1.0 };
    let n_bits = br.num.mag.limbs.len() * 64;
    let d_bits = br.den.limbs.len() * 64;
    let shift_n = n_bits.saturating_sub(64) / 64;
    let shift_d = d_bits.saturating_sub(64) / 64;
    let top_n = br.num.mag.limbs.get(shift_n).copied().unwrap_or(0) as f64;
    let top_d = br.den.limbs.get(shift_d).copied().unwrap_or(1).max(1) as f64;
    let exp_diff = (shift_n as i32 - shift_d as i32) * 64;
    sign * (top_n / top_d) * 2.0f64.powi(exp_diff)
}

fn bigrat_in_domain(p: &[BigRat; 2], x_min: Rat, x_max: Rat, y_min: Rat, y_max: Rat) -> bool {
    let bx0 = BigRat::from_rat(x_min);
    let bx1 = BigRat::from_rat(x_max);
    let by0 = BigRat::from_rat(y_min);
    let by1 = BigRat::from_rat(y_max);
    p[0].cmp_br(&bx0) != Ordering::Less
        && p[0].cmp_br(&bx1) != Ordering::Greater
        && p[1].cmp_br(&by0) != Ordering::Less
        && p[1].cmp_br(&by1) != Ordering::Greater
}

fn halfspace_contains_br(hs: &HalfSpace, p: &[BigRat; 2]) -> bool {
    let lhs = BigRat::from_i128(hs.a)
        .mul_br(&p[0])
        .add_br(&BigRat::from_i128(hs.b).mul_br(&p[1]));
    let ord = lhs.cmp_br(&BigRat::from_i128(hs.c));
    if hs.strict {
        ord == Ordering::Less
    } else {
        ord != Ordering::Greater
    }
}

/// Exact Liang-Barsky segment-vs-axis-aligned-box intersection in arbitrary-precision `BigRat`.
fn segment_intersects_box_exact(
    p0: [Rat; 2],
    p1: [Rat; 2],
    x0: Rat,
    x1: Rat,
    y0: Rat,
    y1: Rat,
) -> bool {
    let bx0 = BigRat::from_rat(x0);
    let bx1 = BigRat::from_rat(x1);
    let by0 = BigRat::from_rat(y0);
    let by1 = BigRat::from_rat(y1);
    let s0x = BigRat::from_rat(p0[0]);
    let s0y = BigRat::from_rat(p0[1]);
    let dx = BigRat::from_rat(p1[0]).sub_br(&s0x);
    let dy = BigRat::from_rat(p1[1]).sub_br(&s0y);

    let mut t0 = BigRat::from_i128(0);
    let mut t1 = BigRat::from_i128(1);

    let mut clip = |p: &BigRat, q: &BigRat| -> bool {
        if p.is_zero() {
            return q.num.signum() >= 0;
        }
        let Ok(r) = q.div_br(p) else {
            return false;
        };
        if p.num.signum() < 0 {
            if r.cmp_br(&t1) == Ordering::Greater {
                return false;
            }
            if r.cmp_br(&t0) == Ordering::Greater {
                t0 = r;
            }
        } else {
            if r.cmp_br(&t0) == Ordering::Less {
                return false;
            }
            if r.cmp_br(&t1) == Ordering::Less {
                t1 = r;
            }
        }
        true
    };

    if !clip(&dx.neg_br(), &s0x.sub_br(&bx0)) {
        return false;
    }
    if !clip(&dx, &bx1.sub_br(&s0x)) {
        return false;
    }
    if !clip(&dy.neg_br(), &s0y.sub_br(&by0)) {
        return false;
    }
    if !clip(&dy, &by1.sub_br(&s0y)) {
        return false;
    }
    t0.cmp_br(&t1) != Ordering::Greater
}

fn shannon_entropy_bits(shares: &BTreeMap<String, f64>) -> f64 {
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

fn clip_poly_to_box_br(
    verts: &[[Rat; 2]],
    ix0: Rat,
    ix1: Rat,
    iy0: Rat,
    iy1: Rat,
) -> Vec<[BigRat; 2]> {
    let poly: Vec<[BigRat; 2]> = verts
        .iter()
        .map(|v| [BigRat::from_rat(v[0]), BigRat::from_rat(v[1])])
        .collect();
    let one = BigRat::from_i128(1);
    let neg_one = BigRat::from_i128(-1);
    let zero = BigRat::from_i128(0);
    let p1 = clip_polygon_halfspace(&poly, &one, &zero, &BigRat::from_rat(ix1));
    let p2 = clip_polygon_halfspace(&p1, &neg_one, &zero, &BigRat::from_rat(ix0).neg_br());
    let p3 = clip_polygon_halfspace(&p2, &zero, &one, &BigRat::from_rat(iy1));
    clip_polygon_halfspace(&p3, &zero, &neg_one, &BigRat::from_rat(iy0).neg_br())
}

fn ratio_br_to_f64(num: &BigRat, den: &BigRat) -> f64 {
    if den.is_zero() || num.is_zero() {
        return 0.0;
    }
    if let Ok(q) = num.div_br(den) {
        if let Ok(r) = q.to_rat() {
            return r.to_f64().clamp(0.0, 1.0);
        }
    }
    0.0
}

#[derive(Debug, Clone)]
pub struct SliceInterval {
    pub regime_idx: usize,
    pub verdict: String,
    pub lo: Rat,
    pub hi: Rat,
}

#[derive(Debug, Clone)]
pub struct Atlas2D {
    pub graph_id: String,
    pub output: String,
    pub axis_x: String,
    pub axis_y: String,
    pub x_min: Rat,
    pub x_max: Rat,
    pub y_min: Rat,
    pub y_max: Rat,
    pub x_min_f: f64,
    pub x_max_f: f64,
    pub y_min_f: f64,
    pub y_max_f: f64,
    pub regimes: Vec<RegimePolygon>,
    pub cliffs: Vec<CliffEdge>,
    tiles: Vec<TileCell>,
}

fn parse_vertex(v: &JsonValue) -> Result<[Rat; 2], LookupError> {
    let obj = v.as_obj()?;
    let x = obj
        .get("x")
        .ok_or_else(|| LookupError("vertex missing 'x'".to_string()))?
        .as_exact_rat()?;
    let y = obj
        .get("y")
        .ok_or_else(|| LookupError("vertex missing 'y'".to_string()))?
        .as_exact_rat()?;
    Ok([x, y])
}

fn extract_verdict(outputs: &JsonValue) -> Result<String, LookupError> {
    let obj = outputs.as_obj()?;
    if obj.is_empty() {
        return Err(LookupError("regime outputs map is empty".to_string()));
    }
    // Prefer "verdict" if present, otherwise first deterministic key in BTreeMap.
    let (_out_name, out_val) = obj
        .get_key_value("verdict")
        .unwrap_or_else(|| obj.iter().next().unwrap());
    let out_obj = out_val.as_obj()?;
    let at_wit = out_obj
        .get("at_witness")
        .or_else(|| out_obj.get("formula"))
        .ok_or_else(|| LookupError("regime output missing 'at_witness'/'formula'".to_string()))?
        .as_obj()?;
    let status = at_wit
        .get("status")
        .ok_or_else(|| LookupError("output missing 'status'".to_string()))?
        .as_str()?;
    if status != "determined" {
        return Ok(status.to_string());
    }
    if let Some(sym) = at_wit.get("sym") {
        return Ok(sym.as_str()?.to_string());
    }
    if let Some(val) = at_wit.get("value") {
        return Ok(val.as_exact_rat()?.to_string());
    }
    if let Some(tags) = at_wit.get("tags") {
        let arr = tags.as_arr()?;
        let mut parts = Vec::with_capacity(arr.len());
        for t in arr {
            parts.push(t.as_str()?.to_string());
        }
        return Ok(parts.join("+"));
    }
    Ok("determined".to_string())
}

fn ensure_ccw_with_strict(
    verts: &mut [[Rat; 2]],
    edge_strict: &mut [bool],
) -> Result<(), LookupError> {
    let n = verts.len();
    if n < 3 {
        return Err(LookupError(format!(
            "regime polygon needs >= 3 vertices, got {}",
            n
        )));
    }
    if edge_strict.len() != n {
        return Err(LookupError(format!(
            "edge_strict length {} != vertices length {}",
            edge_strict.len(),
            n
        )));
    }
    let mut area2 = Rat::ZERO;
    for i in 0..n {
        let j = (i + 1) % n;
        let term = verts[i][0]
            .checked_mul(verts[j][1])?
            .checked_sub(verts[j][0].checked_mul(verts[i][1])?)?;
        area2 = area2.checked_add(term)?;
    }
    if area2.is_zero() {
        return Err(LookupError(
            "degenerate zero-area regime polygon".to_string(),
        ));
    }
    if area2.num < 0 {
        verts.reverse();
        let old = edge_strict.to_vec();
        for (k, slot) in edge_strict.iter_mut().enumerate() {
            *slot = old[(2 * n - 2 - k) % n];
        }
    }
    Ok(())
}

fn lcm_u128_checked(a: u128, b: u128) -> Result<u128, LookupError> {
    let g = gcd_u128(a, b);
    (a / g)
        .checked_mul(b)
        .ok_or_else(|| LookupError("half-space denominator LCM overflow".to_string()))
}

fn build_inward_halfspace(
    p0: [Rat; 2],
    p1: [Rat; 2],
    strict: bool,
) -> Result<HalfSpace, LookupError> {
    let dx = p1[0].checked_sub(p0[0])?;
    let dy = p1[1].checked_sub(p0[1])?;
    // For CCW edge p0 -> p1: (x - p0.x)*dy - (y - p0.y)*dx <= 0
    // => dy*x + (-dx)*y <= dy*p0.x - dx*p0.y
    let a_r = dy;
    let b_r = dx.checked_neg()?;
    let c_r = dy.checked_mul(p0[0])?.checked_sub(dx.checked_mul(p0[1])?)?;

    let l_ab = lcm_u128_checked(a_r.den as u128, b_r.den as u128)?;
    let l_all = lcm_u128_checked(l_ab, c_r.den as u128)?;

    let scale_term = |r: Rat| -> Result<i128, LookupError> {
        let mul = l_all / (r.den as u128);
        let prod = I512::mul_i128(r.num, 1).scale_u128(mul);
        prod.try_to_i128()
            .ok_or_else(|| LookupError("half-space i128 overflow".to_string()))
    };

    let a_i = scale_term(a_r)?;
    let b_i = scale_term(b_r)?;
    let c_i = scale_term(c_r)?;
    let g_ab = gcd_u128(a_i.unsigned_abs(), b_i.unsigned_abs());
    let g = gcd_u128(g_ab, c_i.unsigned_abs()).max(1) as i128;

    Ok(HalfSpace {
        a: a_i / g,
        b: b_i / g,
        c: c_i / g,
        strict,
    })
}

fn polygon_intersects_box(poly: &RegimePolygon, x0: Rat, x1: Rat, y0: Rat, y1: Rat) -> bool {
    if poly.x_max < x0 || poly.x_min > x1 || poly.y_max < y0 || poly.y_min > y1 {
        return false;
    }
    for hs in &poly.half_spaces {
        let cx = if hs.a >= 0 { x0 } else { x1 };
        let cy = if hs.b >= 0 { y0 } else { y1 };
        if hs.eval_sign(cx, cy) == Ordering::Greater {
            return false;
        }
    }
    true
}

pub type StrictPolygon2D = (String, Vec<[Rat; 2]>, Vec<bool>);
type IndexedRegimePart = (usize, String, Vec<[Rat; 2]>, Vec<bool>);

/// Construction options for [`Atlas2D::from_polygons_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasBuildOptions {
    /// Build the 64x64 exact rational tile accelerator (true for persistent indexes,
    /// false for ephemeral cross-section slices).
    pub build_tiles: bool,
}

impl Default for AtlasBuildOptions {
    fn default() -> Self {
        Self { build_tiles: true }
    }
}

impl Atlas2D {
    /// Construct an `Atlas2D` directly from verified closed convex polygon vertices and adjacent cliffs.
    pub fn from_polygons(
        graph_id: String,
        axis_x: String,
        axis_y: String,
        output: String,
        raw_regimes: Vec<(String, Vec<[Rat; 2]>)>,
        raw_adjacencies: Vec<(usize, usize, [Rat; 2], [Rat; 2])>,
    ) -> Result<Self, LookupError> {
        let strict_polys: Vec<StrictPolygon2D> = raw_regimes
            .into_iter()
            .map(|(v, pts)| {
                let s = vec![false; pts.len()];
                (v, pts, s)
            })
            .collect();
        Self::from_polygons_with_options(
            graph_id,
            axis_x,
            axis_y,
            output,
            strict_polys,
            raw_adjacencies,
            AtlasBuildOptions::default(),
        )
    }

    /// Construct an `Atlas2D` from convex polygons with explicit per-edge open/closed flags
    /// and configurable tile-accelerator options.
    pub fn from_polygons_with_options(
        graph_id: String,
        axis_x: String,
        axis_y: String,
        output: String,
        raw_regimes: Vec<StrictPolygon2D>,
        raw_adjacencies: Vec<(usize, usize, [Rat; 2], [Rat; 2])>,
        opts: AtlasBuildOptions,
    ) -> Result<Self, LookupError> {
        let indexed: Vec<IndexedRegimePart> = raw_regimes
            .into_iter()
            .enumerate()
            .map(|(i, (v, pts, s))| (i, v, pts, s))
            .collect();
        Self::build_from_parts(
            graph_id,
            axis_x,
            axis_y,
            output,
            indexed,
            raw_adjacencies,
            opts.build_tiles,
        )
    }

    /// Construct an untiled `Atlas2D` without precomputing the 64x64 tile accelerator,
    /// avoiding overhead on ephemeral cross-section slices.
    pub fn from_polygons_untiled(
        graph_id: String,
        axis_x: String,
        axis_y: String,
        output: String,
        raw_regimes: Vec<(String, Vec<[Rat; 2]>)>,
        raw_adjacencies: Vec<(usize, usize, [Rat; 2], [Rat; 2])>,
    ) -> Result<Self, LookupError> {
        let strict_polys: Vec<StrictPolygon2D> = raw_regimes
            .into_iter()
            .map(|(v, pts)| {
                let s = vec![false; pts.len()];
                (v, pts, s)
            })
            .collect();
        Self::from_polygons_with_options(
            graph_id,
            axis_x,
            axis_y,
            output,
            strict_polys,
            raw_adjacencies,
            AtlasBuildOptions { build_tiles: false },
        )
    }

    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        Self::from_json_value(&val)
    }

    pub fn from_json_value(val: &JsonValue) -> Result<Self, LookupError> {
        let obj = val.as_obj()?;
        let schema = obj
            .get("schema")
            .ok_or_else(|| LookupError("atlas missing 'schema'".to_string()))?
            .as_str()?;
        if schema != GRAPHULA_SCHEMA_V1 {
            return Err(LookupError(format!(
                "unsupported atlas schema '{}'; expected '{}'",
                schema, GRAPHULA_SCHEMA_V1
            )));
        }
        let graph_id = obj
            .get("graph_id")
            .ok_or_else(|| LookupError("atlas missing 'graph_id'".to_string()))?
            .as_str()?
            .to_string();
        let axis_x = obj
            .get("axis_x")
            .ok_or_else(|| {
                LookupError("atlas missing 'axis_x' (expected atlas2d JSON)".to_string())
            })?
            .as_str()?
            .to_string();
        let axis_y = obj
            .get("axis_y")
            .ok_or_else(|| {
                LookupError("atlas missing 'axis_y' (expected atlas2d JSON)".to_string())
            })?
            .as_str()?
            .to_string();

        let regimes_arr = obj
            .get("regimes")
            .ok_or_else(|| LookupError("atlas missing 'regimes'".to_string()))?
            .as_arr()?;
        if regimes_arr.is_empty() {
            return Err(LookupError("atlas has zero regimes".to_string()));
        }

        let output = match obj.get("output") {
            Some(v) => v.as_str()?.to_string(),
            None => {
                let first_outputs = regimes_arr[0]
                    .as_obj()?
                    .get("outputs")
                    .ok_or_else(|| LookupError("regime missing 'outputs'".to_string()))?
                    .as_obj()?;
                first_outputs
                    .get_key_value("verdict")
                    .or_else(|| first_outputs.iter().next())
                    .map(|(k, _)| k.clone())
                    .unwrap_or_else(|| "verdict".to_string())
            }
        };

        let mut indexed_regimes = Vec::with_capacity(regimes_arr.len());
        for (pos, rv) in regimes_arr.iter().enumerate() {
            let robj = rv.as_obj()?;
            let idx = robj
                .get("index")
                .map(|v| {
                    let raw_i = v.as_i128()?;
                    usize::try_from(raw_i)
                        .map_err(|_| LookupError(format!("regime index out of range: {}", raw_i)))
                })
                .transpose()?
                .unwrap_or(pos);
            let verdict = extract_verdict(
                robj.get("outputs")
                    .ok_or_else(|| LookupError("regime missing 'outputs'".to_string()))?,
            )?;
            let v_arr = robj
                .get("vertices")
                .ok_or_else(|| LookupError("regime missing 'vertices'".to_string()))?
                .as_arr()?;
            let mut vertices = Vec::with_capacity(v_arr.len());
            for pv in v_arr {
                vertices.push(parse_vertex(pv)?);
            }
            let edge_strict = match robj.get("edge_strict") {
                Some(es_val) => {
                    let arr = es_val.as_arr()?;
                    if arr.len() != vertices.len() {
                        return Err(LookupError(format!(
                            "regime {} 'edge_strict' length {} != vertices length {}",
                            idx,
                            arr.len(),
                            vertices.len()
                        )));
                    }
                    let mut flags = Vec::with_capacity(arr.len());
                    for fv in arr {
                        flags.push(fv.as_bool()?);
                    }
                    flags
                }
                None => vec![false; vertices.len()],
            };
            indexed_regimes.push((idx, verdict, vertices, edge_strict));
        }

        let mut raw_adjacencies = Vec::new();
        if let Some(adj_val) = obj.get("adjacencies") {
            for av in adj_val.as_arr()? {
                let aobj = av.as_obj()?;
                let left_raw = aobj
                    .get("left_regime")
                    .ok_or_else(|| LookupError("adjacency missing 'left_regime'".to_string()))?
                    .as_i128()?;
                let right_raw = aobj
                    .get("right_regime")
                    .ok_or_else(|| LookupError("adjacency missing 'right_regime'".to_string()))?
                    .as_i128()?;
                let left = usize::try_from(left_raw).map_err(|_| {
                    LookupError(format!("adjacency left_regime out of range: {}", left_raw))
                })?;
                let right = usize::try_from(right_raw).map_err(|_| {
                    LookupError(format!(
                        "adjacency right_regime out of range: {}",
                        right_raw
                    ))
                })?;
                let edge_arr = aobj
                    .get("edge")
                    .ok_or_else(|| LookupError("adjacency missing 'edge'".to_string()))?
                    .as_arr()?;
                if edge_arr.len() != 2 {
                    return Err(LookupError(
                        "adjacency edge must have 2 endpoints".to_string(),
                    ));
                }
                let p0 = parse_vertex(&edge_arr[0])?;
                let p1 = parse_vertex(&edge_arr[1])?;
                raw_adjacencies.push((left, right, p0, p1));
            }
        }

        Self::build_from_parts(
            graph_id,
            axis_x,
            axis_y,
            output,
            indexed_regimes,
            raw_adjacencies,
            true,
        )
    }

    fn build_from_parts(
        graph_id: String,
        axis_x: String,
        axis_y: String,
        output: String,
        raw_regimes: Vec<IndexedRegimePart>,
        raw_adjacencies: Vec<(usize, usize, [Rat; 2], [Rat; 2])>,
        build_tiles: bool,
    ) -> Result<Self, LookupError> {
        if raw_regimes.is_empty() {
            return Err(LookupError("atlas has zero regimes".to_string()));
        }

        let mut regimes = Vec::with_capacity(raw_regimes.len());
        let mut gx_min: Option<Rat> = None;
        let mut gx_max: Option<Rat> = None;
        let mut gy_min: Option<Rat> = None;
        let mut gy_max: Option<Rat> = None;

        for (idx, verdict, mut vertices, mut edge_strict) in raw_regimes {
            ensure_ccw_with_strict(&mut vertices, &mut edge_strict)?;

            let mut half_spaces = Vec::with_capacity(vertices.len());
            let mut rx_min = vertices[0][0];
            let mut rx_max = vertices[0][0];
            let mut ry_min = vertices[0][1];
            let mut ry_max = vertices[0][1];

            for i in 0..vertices.len() {
                let p0 = vertices[i];
                let p1 = vertices[(i + 1) % vertices.len()];
                if p0[0] != p1[0] || p0[1] != p1[1] {
                    half_spaces.push(build_inward_halfspace(p0, p1, edge_strict[i])?);
                }
                if p0[0] < rx_min {
                    rx_min = p0[0];
                }
                if p0[0] > rx_max {
                    rx_max = p0[0];
                }
                if p0[1] < ry_min {
                    ry_min = p0[1];
                }
                if p0[1] > ry_max {
                    ry_max = p0[1];
                }
            }

            gx_min = Some(match gx_min {
                Some(m) => m.min(rx_min),
                None => rx_min,
            });
            gx_max = Some(match gx_max {
                Some(m) => m.max(rx_max),
                None => rx_max,
            });
            gy_min = Some(match gy_min {
                Some(m) => m.min(ry_min),
                None => ry_min,
            });
            gy_max = Some(match gy_max {
                Some(m) => m.max(ry_max),
                None => ry_max,
            });

            regimes.push(RegimePolygon {
                index: idx,
                verdict,
                vertices,
                half_spaces,
                x_min: rx_min,
                x_max: rx_max,
                y_min: ry_min,
                y_max: ry_max,
                verdict_cliff_indices: Vec::new(),
                has_verdict_cliff: false,
            });
        }

        // Keep regime indices aligned with vector slots
        regimes.sort_by_key(|r| r.index);
        for (slot, r) in regimes.iter().enumerate() {
            if r.index != slot {
                return Err(LookupError(format!(
                    "regime indices must be contiguous 0..N-1 (expected {}, got {})",
                    slot, r.index
                )));
            }
        }

        let x_min = gx_min.unwrap();
        let x_max = gx_max.unwrap();
        let y_min = gy_min.unwrap();
        let y_max = gy_max.unwrap();
        if x_min >= x_max || y_min >= y_max {
            return Err(LookupError(
                "atlas domain box must have positive area".to_string(),
            ));
        }

        let mut cliffs = Vec::new();
        for (left, right, p0, p1) in raw_adjacencies {
            if left >= regimes.len() || right >= regimes.len() {
                return Err(LookupError(
                    "adjacency regime index out of range".to_string(),
                ));
            }
            if left == right {
                return Err(LookupError(format!(
                    "adjacency cannot connect regime {} to itself",
                    left
                )));
            }
            let lv = &regimes[left].verdict;
            let rv = &regimes[right].verdict;
            if lv == rv {
                continue;
            }
            let c_idx = cliffs.len();
            cliffs.push(CliffEdge::new(
                c_idx,
                left,
                right,
                lv.clone(),
                rv.clone(),
                p0,
                p1,
            ));
        }

        for r in &mut regimes {
            for ce in &cliffs {
                if (ce.left_verdict == r.verdict) != (ce.right_verdict == r.verdict) {
                    r.verdict_cliff_indices.push(ce.index);
                    r.has_verdict_cliff = true;
                }
            }
        }

        let tiles = if build_tiles {
            // Build exact 64x64 rational tile accelerator
            let span_x = x_max.checked_sub(x_min)?;
            let span_y = y_max.checked_sub(y_min)?;
            let grid_r = Rat::from_int(TILE_GRID as i128);
            let mut tiles = Vec::with_capacity(TILE_GRID * TILE_GRID);

            for ty in 0..TILE_GRID {
                let ty0 = y_min.checked_add(
                    span_y
                        .checked_mul(Rat::from_int(ty as i128))?
                        .checked_div(grid_r)?,
                )?;
                let ty1 = y_min.checked_add(
                    span_y
                        .checked_mul(Rat::from_int((ty + 1) as i128))?
                        .checked_div(grid_r)?,
                )?;
                for tx in 0..TILE_GRID {
                    let tx0 = x_min.checked_add(
                        span_x
                            .checked_mul(Rat::from_int(tx as i128))?
                            .checked_div(grid_r)?,
                    )?;
                    let tx1 = x_min.checked_add(
                        span_x
                            .checked_mul(Rat::from_int((tx + 1) as i128))?
                            .checked_div(grid_r)?,
                    )?;

                    let mut pure_regime: Option<usize> = None;
                    let mut candidates = Vec::new();
                    for r in &regimes {
                        if r.strictly_contains_exact(tx0, ty0)
                            && r.strictly_contains_exact(tx1, ty0)
                            && r.strictly_contains_exact(tx0, ty1)
                            && r.strictly_contains_exact(tx1, ty1)
                        {
                            pure_regime = Some(r.index);
                            break;
                        }
                        if polygon_intersects_box(r, tx0, tx1, ty0, ty1) {
                            candidates.push(r.index);
                        }
                    }
                    if let Some(pidx) = pure_regime {
                        tiles.push(TileCell::Pure(pidx));
                    } else {
                        if candidates.is_empty() {
                            // Fallback if domain is non-rectangular: keep all indices
                            candidates = (0..regimes.len()).collect();
                        }
                        tiles.push(TileCell::Boundary(candidates));
                    }
                }
            }
            tiles
        } else {
            Vec::new()
        };

        Ok(Self {
            graph_id,
            output,
            axis_x,
            axis_y,
            x_min,
            x_max,
            y_min,
            y_max,
            x_min_f: x_min.to_f64(),
            x_max_f: x_max.to_f64(),
            y_min_f: y_min.to_f64(),
            y_max_f: y_max.to_f64(),
            regimes,
            cliffs,
            tiles,
        })
    }

    /// Serialize to canonical `graphula/v1` `atlas2d` JSON with exact rational vertices/edges.
    pub fn to_graphula_json(&self) -> JsonValue {
        let mut root = BTreeMap::new();
        root.insert(
            "schema".to_string(),
            JsonValue::Str(GRAPHULA_SCHEMA_V1.to_string()),
        );
        root.insert("kind".to_string(), JsonValue::Str("atlas2d".to_string()));
        root.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        root.insert("output".to_string(), JsonValue::Str(self.output.clone()));
        root.insert("axis_x".to_string(), JsonValue::Str(self.axis_x.clone()));
        root.insert("axis_y".to_string(), JsonValue::Str(self.axis_y.clone()));

        let mut axes_map = BTreeMap::new();
        axes_map.insert("x".to_string(), JsonValue::Str(self.axis_x.clone()));
        axes_map.insert("y".to_string(), JsonValue::Str(self.axis_y.clone()));
        root.insert("axes".to_string(), JsonValue::Object(axes_map));

        let mut j_regimes = Vec::with_capacity(self.regimes.len());
        for r in &self.regimes {
            let mut rm = BTreeMap::new();
            rm.insert("index".to_string(), JsonValue::Int(r.index as i128));
            let mut at_w = BTreeMap::new();
            at_w.insert(
                "status".to_string(),
                JsonValue::Str("determined".to_string()),
            );
            at_w.insert("sym".to_string(), JsonValue::Str(r.verdict.clone()));
            at_w.insert("type".to_string(), JsonValue::Str("sym".to_string()));
            let mut out_entry = BTreeMap::new();
            out_entry.insert("at_witness".to_string(), JsonValue::Object(at_w));
            let mut outs = BTreeMap::new();
            outs.insert(self.output.clone(), JsonValue::Object(out_entry));
            rm.insert("outputs".to_string(), JsonValue::Object(outs));

            let mut verts = Vec::with_capacity(r.vertices.len());
            for v in &r.vertices {
                let mut vm = BTreeMap::new();
                vm.insert("x".to_string(), JsonValue::Str(rat_to_string(v[0])));
                vm.insert("y".to_string(), JsonValue::Str(rat_to_string(v[1])));
                verts.push(JsonValue::Object(vm));
            }
            rm.insert("vertices".to_string(), JsonValue::Array(verts));
            if r.half_spaces.len() == r.vertices.len() && r.half_spaces.iter().any(|hs| hs.strict) {
                rm.insert(
                    "edge_strict".to_string(),
                    JsonValue::Array(
                        r.half_spaces
                            .iter()
                            .map(|hs| JsonValue::Bool(hs.strict))
                            .collect(),
                    ),
                );
            }
            j_regimes.push(JsonValue::Object(rm));
        }
        root.insert("regimes".to_string(), JsonValue::Array(j_regimes));

        let mut j_adjs = Vec::with_capacity(self.cliffs.len());
        for c in &self.cliffs {
            let mut am = BTreeMap::new();
            am.insert(
                "left_regime".to_string(),
                JsonValue::Int(c.left_regime as i128),
            );
            am.insert(
                "right_regime".to_string(),
                JsonValue::Int(c.right_regime as i128),
            );
            am.insert("kind".to_string(), JsonValue::Str("label_flip".to_string()));
            let mut pts = Vec::with_capacity(2);
            for pt in [c.p0, c.p1] {
                let mut pm = BTreeMap::new();
                pm.insert("x".to_string(), JsonValue::Str(rat_to_string(pt[0])));
                pm.insert("y".to_string(), JsonValue::Str(rat_to_string(pt[1])));
                pts.push(JsonValue::Object(pm));
            }
            am.insert("edge".to_string(), JsonValue::Array(pts));
            j_adjs.push(JsonValue::Object(am));
        }
        root.insert("adjacencies".to_string(), JsonValue::Array(j_adjs));

        JsonValue::Object(root)
    }

    #[inline]
    pub fn in_domain(&self, x: Rat, y: Rat) -> bool {
        x >= self.x_min && x <= self.x_max && y >= self.y_min && y <= self.y_max
    }

    /// Exact arbitrary-precision `BigRat` point classification (never drops points on `>i128` denominators).
    pub(crate) fn classify_exact_br(&self, pt: &[BigRat; 2]) -> Option<usize> {
        if let (Ok(rx), Ok(ry)) = (pt[0].to_rat(), pt[1].to_rat()) {
            return self.classify_exact(rx, ry);
        }
        if !bigrat_in_domain(pt, self.x_min, self.x_max, self.y_min, self.y_max) {
            return None;
        }
        self.regimes
            .iter()
            .position(|r| r.half_spaces.iter().all(|hs| halfspace_contains_br(hs, pt)))
    }

    /// Exhaustively collects every verdict reachable along closed boundary segment `a..b`
    /// by splitting `a..b` at every regime half-space intersection and classifying every
    /// breakpoint and atomic 1D sub-segment midpoint in exact `BigRat` arithmetic.
    ///
    /// Guarantees zero false invariance even when a regime touches a query box or polygon
    /// solely along a zero-area boundary sub-segment or isolated boundary point.
    fn sample_segment_boundary_verdicts(
        &self,
        a: &[BigRat; 2],
        b: &[BigRat; 2],
        reachable_set: &mut BTreeSet<String>,
    ) -> Result<(), LookupError> {
        let dx = b[0].sub_br(&a[0]);
        let dy = b[1].sub_br(&a[1]);
        if dx.is_zero() && dy.is_zero() {
            if let Some(ri) = self.classify_exact_br(a) {
                reachable_set.insert(self.regimes[ri].verdict.clone());
            }
            return Ok(());
        }
        let zero = BigRat::from_i128(0);
        let one = BigRat::from_i128(1);
        let two = BigRat::from_i128(2);
        let mut ts: Vec<BigRat> = vec![zero.clone(), one.clone()];

        for r in &self.regimes {
            for hs in &r.half_spaces {
                let ha = BigRat::from_i128(hs.a);
                let hb = BigRat::from_i128(hs.b);
                let hc = BigRat::from_i128(hs.c);
                let denom = ha.mul_br(&dx).add_br(&hb.mul_br(&dy));
                if denom.is_zero() {
                    continue;
                }
                let num = hc.sub_br(&ha.mul_br(&a[0])).sub_br(&hb.mul_br(&a[1]));
                let t = num.div_br(&denom)?;
                if t.cmp_br(&zero) == Ordering::Greater && t.cmp_br(&one) == Ordering::Less {
                    ts.push(t);
                }
            }
        }
        ts.sort_by(|u, w| u.cmp_br(w));
        ts.dedup_by(|u, w| u.cmp_br(w) == Ordering::Equal);

        for t in &ts {
            let pt = [a[0].add_br(&dx.mul_br(t)), a[1].add_br(&dy.mul_br(t))];
            if let Some(ri) = self.classify_exact_br(&pt) {
                reachable_set.insert(self.regimes[ri].verdict.clone());
            }
        }
        for win in ts.windows(2) {
            let t_mid = win[0].add_br(&win[1]).div_br(&two)?;
            let pt = [
                a[0].add_br(&dx.mul_br(&t_mid)),
                a[1].add_br(&dy.mul_br(&t_mid)),
            ];
            if let Some(ri) = self.classify_exact_br(&pt) {
                reachable_set.insert(self.regimes[ri].verdict.clone());
            }
        }
        Ok(())
    }

    /// Brute-force exact classification (lowest regime index tie-break on shared cliff edges).
    pub fn classify_exact_bruteforce(&self, x: Rat, y: Rat) -> Option<usize> {
        if !self.in_domain(x, y) {
            return None;
        }
        self.regimes
            .iter()
            .find(|r| r.contains_exact(x, y))
            .map(|r| r.index)
    }

    /// Tile-accelerated exact classification, provably bit-for-bit identical to brute force.
    #[inline]
    pub fn classify_exact(&self, x: Rat, y: Rat) -> Option<usize> {
        if !self.in_domain(x, y) {
            return None;
        }
        if self.tiles.is_empty() {
            return self.classify_exact_bruteforce(x, y);
        }
        let xf = x.to_f64();
        let yf = y.to_f64();
        let nx = ((xf - self.x_min_f) / (self.x_max_f - self.x_min_f)).clamp(0.0, 0.999_999);
        let ny = ((yf - self.y_min_f) / (self.y_max_f - self.y_min_f)).clamp(0.0, 0.999_999);
        let tx = (nx * (TILE_GRID as f64)) as usize;
        let ty = (ny * (TILE_GRID as f64)) as usize;
        let tile = &self.tiles[ty * TILE_GRID + tx];
        match tile {
            TileCell::Pure(idx) => {
                // Use strict interior fast path; any boundary or sub-ULP seam falls back to
                // canonical brute force to guarantee exact lowest-index tie-break parity.
                if self.regimes[*idx].strictly_contains_exact(x, y) {
                    Some(*idx)
                } else {
                    self.classify_exact_bruteforce(x, y)
                }
            }
            TileCell::Boundary(cands) => {
                for &idx in cands {
                    if self.regimes[idx].strictly_contains_exact(x, y) {
                        return Some(idx);
                    }
                }
                self.classify_exact_bruteforce(x, y)
            }
        }
    }

    /// Exact affine line slice intersecting `known_axis = val` across all regimes,
    /// partitioned at sorted breakpoints with exact lowest-index tie-breaking.
    pub fn partial_slice(
        &self,
        known_axis: PartialAxis,
        val: Rat,
    ) -> Result<Option<Vec<SliceInterval>>, LookupError> {
        let in_axis = match known_axis {
            PartialAxis::X => val >= self.x_min && val <= self.x_max,
            PartialAxis::Y => val >= self.y_min && val <= self.y_max,
        };
        if !in_axis {
            return Ok(None);
        }

        struct RawSliceInterval {
            regime_idx: usize,
            verdict: String,
            lo: Rat,
            hi: Rat,
            lo_strict: bool,
            hi_strict: bool,
        }

        let mut raw_intervals: Vec<RawSliceInterval> = Vec::new();
        for r in &self.regimes {
            let (mut lo, mut hi) = match known_axis {
                PartialAxis::X => {
                    if val < r.x_min || val > r.x_max {
                        continue;
                    }
                    (r.y_min, r.y_max)
                }
                PartialAxis::Y => {
                    if val < r.y_min || val > r.y_max {
                        continue;
                    }
                    (r.x_min, r.x_max)
                }
            };
            let mut lo_strict = false;
            let mut hi_strict = false;

            let mut feasible = true;
            for hs in &r.half_spaces {
                let (coeff_known, coeff_free) = match known_axis {
                    PartialAxis::X => (hs.a, hs.b),
                    PartialAxis::Y => (hs.b, hs.a),
                };
                if coeff_free == 0 {
                    let sign = match known_axis {
                        PartialAxis::X => halfspace_eval_sign(hs.a, 0, hs.c, val, Rat::ZERO),
                        PartialAxis::Y => halfspace_eval_sign(0, hs.b, hs.c, Rat::ZERO, val),
                    };
                    if sign == Ordering::Greater || (hs.strict && sign == Ordering::Equal) {
                        feasible = false;
                        break;
                    }
                    continue;
                }
                let rhs = Rat::from_int(hs.c)
                    .checked_sub(Rat::from_int(coeff_known).checked_mul(val)?)?;
                let bound = rhs.checked_div(Rat::from_int(coeff_free))?;
                if coeff_free > 0 {
                    if bound < hi {
                        hi = bound;
                        hi_strict = hs.strict;
                    } else if bound == hi {
                        hi_strict |= hs.strict;
                    }
                } else if bound > lo {
                    lo = bound;
                    lo_strict = hs.strict;
                } else if bound == lo {
                    lo_strict |= hs.strict;
                }
                if lo > hi || (lo == hi && (lo_strict || hi_strict)) {
                    feasible = false;
                    break;
                }
            }

            if feasible && (lo < hi || (lo == hi && !lo_strict && !hi_strict)) {
                raw_intervals.push(RawSliceInterval {
                    regime_idx: r.index,
                    verdict: r.verdict.clone(),
                    lo,
                    hi,
                    lo_strict,
                    hi_strict,
                });
            }
        }

        if raw_intervals.is_empty() {
            return Ok(Some(Vec::new()));
        }

        let mut pts: Vec<Rat> = Vec::with_capacity(raw_intervals.len() * 2);
        for iv in &raw_intervals {
            pts.push(iv.lo);
            pts.push(iv.hi);
        }
        pts.sort();
        pts.dedup();

        // raw_intervals is already ordered by ascending regime_idx because self.regimes is sorted.
        let win_open_seg = |a: Rat, b: Rat| -> Option<&RawSliceInterval> {
            raw_intervals.iter().find(|iv| iv.lo <= a && iv.hi >= b)
        };
        let win_point = |p: Rat| -> Option<&RawSliceInterval> {
            raw_intervals.iter().find(|iv| {
                (p > iv.lo || (!iv.lo_strict && p == iv.lo))
                    && (p < iv.hi || (!iv.hi_strict && p == iv.hi))
            })
        };

        let seg_winners: Vec<Option<&RawSliceInterval>> =
            pts.windows(2).map(|w| win_open_seg(w[0], w[1])).collect();

        let mut partitioned: Vec<SliceInterval> = Vec::new();
        for (k, &pt) in pts.iter().enumerate() {
            if let Some(pw) = win_point(pt) {
                let left_v = if k > 0 {
                    seg_winners[k - 1].map(|s| s.verdict.as_str())
                } else {
                    None
                };
                let right_v = if k < seg_winners.len() {
                    seg_winners[k].map(|s| s.verdict.as_str())
                } else {
                    None
                };
                // Keep isolated single-point regime winners if their verdict differs from adjacent segments
                let isolated_verdict =
                    left_v != Some(pw.verdict.as_str()) && right_v != Some(pw.verdict.as_str());
                if pts.len() == 1 || isolated_verdict {
                    partitioned.push(SliceInterval {
                        regime_idx: pw.regime_idx,
                        verdict: pw.verdict.clone(),
                        lo: pt,
                        hi: pt,
                    });
                }
            }
            if k < seg_winners.len() {
                if let Some(sw) = seg_winners[k] {
                    partitioned.push(SliceInterval {
                        regime_idx: sw.regime_idx,
                        verdict: sw.verdict.clone(),
                        lo: pts[k],
                        hi: pts[k + 1],
                    });
                }
            }
        }

        let mut coalesced: Vec<SliceInterval> = Vec::with_capacity(partitioned.len());
        for iv in partitioned {
            if let Some(last) = coalesced.last_mut() {
                if last.regime_idx == iv.regime_idx && last.hi == iv.lo {
                    last.hi = iv.hi;
                    continue;
                }
            }
            coalesced.push(iv);
        }

        Ok(Some(coalesced))
    }

    /// Exact box-through-cliff reachability query over `[x_lo, x_hi] x [y_lo, y_hi]`.
    /// Returns `invariant = true, escalate = false` iff every point inside the box lies in-domain
    /// and maps to the exact same verdict.
    /// Exact convex-polygon-through-cliff uncertainty query over an arbitrary CCW/CW convex polygon.
    /// Rejects degenerate or non-convex polygons fail-closed with zero false invariance.
    pub fn convex_query(&self, vertices: &[[Rat; 2]]) -> Result<ConvexQueryReport, LookupError> {
        if vertices.len() < 3 {
            return Err(LookupError(
                "convex query polygon requires at least 3 vertices".to_string(),
            ));
        }
        let mut raw_poly: Vec<[BigRat; 2]> = Vec::with_capacity(vertices.len());
        for &[rx, ry] in vertices {
            let p = [BigRat::from_rat(rx), BigRat::from_rat(ry)];
            if let Some(last) = raw_poly.last() {
                if last[0].cmp_br(&p[0]) == Ordering::Equal
                    && last[1].cmp_br(&p[1]) == Ordering::Equal
                {
                    continue;
                }
            }
            raw_poly.push(p);
        }
        if raw_poly.len() > 1 {
            let first = &raw_poly[0];
            let last = raw_poly.last().unwrap();
            if first[0].cmp_br(&last[0]) == Ordering::Equal
                && first[1].cmp_br(&last[1]) == Ordering::Equal
            {
                raw_poly.pop();
            }
        }
        if raw_poly.len() < 3 {
            return Err(LookupError(
                "convex query polygon has fewer than 3 distinct vertices".to_string(),
            ));
        }

        let mut area2 = polygon_area2_br(&raw_poly);
        if area2.is_zero() {
            return Err(LookupError(
                "convex query polygon has zero area".to_string(),
            ));
        }
        if area2.num.signum() < 0 {
            raw_poly.reverse();
            area2 = area2.neg_br();
        }

        let n = raw_poly.len();
        let mut poly: Vec<[BigRat; 2]> = Vec::with_capacity(n);
        for i in 0..n {
            let prev = &raw_poly[(i + n - 1) % n];
            let cur = &raw_poly[i];
            let next = &raw_poly[(i + 1) % n];
            let dx1 = cur[0].sub_br(&prev[0]);
            let dy1 = cur[1].sub_br(&prev[1]);
            let dx2 = next[0].sub_br(&cur[0]);
            let dy2 = next[1].sub_br(&cur[1]);
            let cross = dx1.mul_br(&dy2).sub_br(&dy1.mul_br(&dx2));
            let s = cross.num.signum();
            if s < 0 {
                return Err(LookupError(format!(
                    "query polygon is non-convex at vertex {}",
                    i
                )));
            }
            if s > 0 {
                poly.push(cur.clone());
            }
        }
        if poly.len() < 3 {
            return Err(LookupError(
                "convex query polygon has fewer than 3 strict corners".to_string(),
            ));
        }

        let poly_area = bigrat_to_f64_lossy(&area2) * 0.5;
        let out_verts: Vec<[String; 2]> = vertices
            .iter()
            .map(|&[x, y]| [rat_to_string(x), rat_to_string(y)])
            .collect();

        let partially_outside_domain = !poly
            .iter()
            .all(|p| bigrat_in_domain(p, self.x_min, self.x_max, self.y_min, self.y_max));

        let one = BigRat::from_i128(1);
        let neg_one = BigRat::from_i128(-1);
        let zero = BigRat::from_i128(0);
        let q1 = clip_polygon_halfspace(&poly, &one, &zero, &BigRat::from_rat(self.x_max));
        let q2 =
            clip_polygon_halfspace(&q1, &neg_one, &zero, &BigRat::from_rat(self.x_min).neg_br());
        let q3 = clip_polygon_halfspace(&q2, &zero, &one, &BigRat::from_rat(self.y_max));
        let q_in =
            clip_polygon_halfspace(&q3, &zero, &neg_one, &BigRat::from_rat(self.y_min).neg_br());

        if q_in.len() < 3 || polygon_area2_br(&q_in).num.signum() <= 0 {
            let mut touch_verdicts = BTreeSet::new();
            let mut touches = false;
            for i in 0..poly.len() {
                if let (Ok(x0), Ok(y0), Ok(x1), Ok(y1)) = (
                    poly[i][0].to_rat(),
                    poly[i][1].to_rat(),
                    poly[(i + 1) % poly.len()][0].to_rat(),
                    poly[(i + 1) % poly.len()][1].to_rat(),
                ) {
                    if segment_intersects_box_exact(
                        [x0, y0],
                        [x1, y1],
                        self.x_min,
                        self.x_max,
                        self.y_min,
                        self.y_max,
                    ) {
                        touches = true;
                        if let Some(ri) = self.classify_exact(x0, y0) {
                            touch_verdicts.insert(self.regimes[ri].verdict.clone());
                        }
                        if let Some(ri) = self.classify_exact(x1, y1) {
                            touch_verdicts.insert(self.regimes[ri].verdict.clone());
                        }
                    }
                }
            }
            if !touches {
                return Ok(ConvexQueryReport {
                    graph_id: self.graph_id.clone(),
                    status: "outsideScope".to_string(),
                    invariant: false,
                    escalate: true,
                    fast_path_locked: false,
                    partially_outside_domain: true,
                    vertices: out_verts,
                    polygon_area: poly_area,
                    verdict: None,
                    centroid_verdict: None,
                    reachable_verdicts: Vec::new(),
                    verdict_shares: BTreeMap::new(),
                    convex_entropy_bits: 0.0,
                    crossed_cliffs: Vec::new(),
                });
            }
            let reachable: Vec<String> = touch_verdicts.into_iter().collect();
            return Ok(ConvexQueryReport {
                graph_id: self.graph_id.clone(),
                status: "cliff_straddling".to_string(),
                invariant: false,
                escalate: true,
                fast_path_locked: false,
                partially_outside_domain: true,
                vertices: out_verts,
                polygon_area: poly_area,
                verdict: None,
                centroid_verdict: None,
                reachable_verdicts: reachable,
                verdict_shares: BTreeMap::new(),
                convex_entropy_bits: 0.0,
                crossed_cliffs: Vec::new(),
            });
        }

        let mut q_hs: Vec<(BigRat, BigRat, BigRat)> = Vec::with_capacity(q_in.len());
        for i in 0..q_in.len() {
            let p0 = &q_in[i];
            let p1 = &q_in[(i + 1) % q_in.len()];
            let a = p1[1].sub_br(&p0[1]);
            let b = p0[0].sub_br(&p1[0]);
            let c = a.mul_br(&p0[0]).add_br(&b.mul_br(&p0[1]));
            q_hs.push((a, b, c));
        }

        let crossed_cliffs: Vec<BoxCliffHit> = self
            .cliffs
            .iter()
            .filter(|ce| segment_intersects_convex_br(ce.p0, ce.p1, &q_hs))
            .map(|ce| BoxCliffHit {
                cliff_edge_index: ce.index,
                left_verdict: ce.left_verdict.clone(),
                right_verdict: ce.right_verdict.clone(),
            })
            .collect();

        let n_in = BigRat::from_i128(q_in.len() as i128);
        let mut sx = BigRat::from_i128(0);
        let mut sy = BigRat::from_i128(0);
        for p in &q_in {
            sx = sx.add_br(&p[0]);
            sy = sy.add_br(&p[1]);
        }
        let cx_br = sx.div_br(&n_in)?;
        let cy_br = sy.div_br(&n_in)?;
        let centroid_reg = if let (Ok(cx), Ok(cy)) = (cx_br.to_rat(), cy_br.to_rat()) {
            self.classify_exact(cx, cy)
        } else {
            let cpt = [cx_br, cy_br];
            self.regimes.iter().position(|r| {
                r.half_spaces
                    .iter()
                    .all(|hs| halfspace_contains_br(hs, &cpt))
            })
        };
        let centroid_verdict = centroid_reg.map(|ri| self.regimes[ri].verdict.clone());

        if !partially_outside_domain {
            if let Some(cri) = centroid_reg {
                let r = &self.regimes[cri];
                if vertices
                    .iter()
                    .all(|&[vx, vy]| r.strictly_contains_exact(vx, vy))
                {
                    let v = r.verdict.clone();
                    let mut shares = BTreeMap::new();
                    shares.insert(v.clone(), 1.0);
                    return Ok(ConvexQueryReport {
                        graph_id: self.graph_id.clone(),
                        status: "invariant".to_string(),
                        invariant: true,
                        escalate: false,
                        fast_path_locked: true,
                        partially_outside_domain: false,
                        vertices: out_verts,
                        polygon_area: poly_area,
                        verdict: Some(v.clone()),
                        centroid_verdict: Some(v.clone()),
                        reachable_verdicts: vec![v],
                        verdict_shares: shares,
                        convex_entropy_bits: 0.0,
                        crossed_cliffs,
                    });
                }
            }
        }

        let q_area2 = polygon_area2_br(&q_in);
        let mut qx0 = q_in[0][0].clone();
        let mut qx1 = q_in[0][0].clone();
        let mut qy0 = q_in[0][1].clone();
        let mut qy1 = q_in[0][1].clone();
        for p in &q_in[1..] {
            if p[0].cmp_br(&qx0) == Ordering::Less {
                qx0 = p[0].clone();
            }
            if p[0].cmp_br(&qx1) == Ordering::Greater {
                qx1 = p[0].clone();
            }
            if p[1].cmp_br(&qy0) == Ordering::Less {
                qy0 = p[1].clone();
            }
            if p[1].cmp_br(&qy1) == Ordering::Greater {
                qy1 = p[1].clone();
            }
        }

        let mut weights: BTreeMap<String, BigRat> = BTreeMap::new();
        let mut reachable_set = BTreeSet::new();
        let two_br = BigRat::from_i128(2);

        for r in &self.regimes {
            if qx1.cmp_br(&BigRat::from_rat(r.x_min)) == Ordering::Less
                || qx0.cmp_br(&BigRat::from_rat(r.x_max)) == Ordering::Greater
                || qy1.cmp_br(&BigRat::from_rat(r.y_min)) == Ordering::Less
                || qy0.cmp_br(&BigRat::from_rat(r.y_max)) == Ordering::Greater
            {
                continue;
            }
            let mut cur = q_in.clone();
            for hs in &r.half_spaces {
                cur = clip_polygon_halfspace(
                    &cur,
                    &BigRat::from_i128(hs.a),
                    &BigRat::from_i128(hs.b),
                    &BigRat::from_i128(hs.c),
                );
                if cur.len() < 3 {
                    break;
                }
            }
            if cur.len() >= 3 {
                let a2 = polygon_area2_br(&cur);
                if a2.num.signum() > 0 {
                    reachable_set.insert(r.verdict.clone());
                    let entry = weights
                        .entry(r.verdict.clone())
                        .or_insert_with(|| BigRat::from_i128(0));
                    *entry = entry.add_br(&a2);
                }
                for i in 0..cur.len() {
                    let p0 = &cur[i];
                    let p1 = &cur[(i + 1) % cur.len()];
                    if let (Ok(rx), Ok(ry)) = (p0[0].to_rat(), p0[1].to_rat()) {
                        if let Some(ri) = self.classify_exact(rx, ry) {
                            reachable_set.insert(self.regimes[ri].verdict.clone());
                        }
                    }
                    let mid_x = p0[0].add_br(&p1[0]).div_br(&two_br)?;
                    let mid_y = p0[1].add_br(&p1[1]).div_br(&two_br)?;
                    if let (Ok(rx), Ok(ry)) = (mid_x.to_rat(), mid_y.to_rat()) {
                        if let Some(ri) = self.classify_exact(rx, ry) {
                            reachable_set.insert(self.regimes[ri].verdict.clone());
                        }
                    }
                }
            }
        }
        for i in 0..q_in.len() {
            let p0 = &q_in[i];
            let p1 = &q_in[(i + 1) % q_in.len()];
            self.sample_segment_boundary_verdicts(p0, p1, &mut reachable_set)?;
        }
        if let Some(ref cv) = centroid_verdict {
            reachable_set.insert(cv.clone());
        }

        let mut shares = BTreeMap::new();
        for v in &reachable_set {
            let s = weights
                .get(v)
                .map(|w| ratio_br_to_f64(w, &q_area2))
                .unwrap_or(0.0);
            shares.insert(v.clone(), s);
        }
        let reachable: Vec<String> = reachable_set.into_iter().collect();
        let invariant = reachable.len() == 1 && !partially_outside_domain;
        let ent = shannon_entropy_bits(&shares);

        Ok(ConvexQueryReport {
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
            vertices: out_verts,
            polygon_area: poly_area,
            verdict: if invariant {
                reachable.first().cloned()
            } else {
                None
            },
            centroid_verdict,
            reachable_verdicts: reachable,
            verdict_shares: shares,
            convex_entropy_bits: ent,
            crossed_cliffs,
        })
    }

    pub fn box_query(
        &self,
        x_lo: Rat,
        x_hi: Rat,
        y_lo: Rat,
        y_hi: Rat,
    ) -> Result<BoxQueryReport, LookupError> {
        if x_lo > x_hi || y_lo > y_hi {
            return Err(LookupError(format!(
                "invalid box bounds: x=[{}, {}], y=[{}, {}] (require min <= max)",
                rat_to_string(x_lo),
                rat_to_string(x_hi),
                rat_to_string(y_lo),
                rat_to_string(y_hi)
            )));
        }

        let partially_outside_domain =
            x_lo < self.x_min || x_hi > self.x_max || y_lo < self.y_min || y_hi > self.y_max;
        let ix0 = x_lo.max(self.x_min);
        let ix1 = x_hi.min(self.x_max);
        let iy0 = y_lo.max(self.y_min);
        let iy1 = y_hi.min(self.y_max);

        if ix0 > ix1 || iy0 > iy1 {
            return Ok(BoxQueryReport {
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
                verdict: None,
                center_verdict: None,
                reachable_verdicts: Vec::new(),
                verdict_shares: BTreeMap::new(),
                box_entropy_bits: 0.0,
                center_cliff_dist: None,
                crossed_cliffs: Vec::new(),
            });
        }

        let two = Rat::from_int(2);
        let mx = ix0.checked_add(ix1)?.checked_div(two)?;
        let my = iy0.checked_add(iy1)?.checked_div(two)?;
        let center_reg = self.classify_exact(mx, my);
        let center_verdict = center_reg.map(|ri| self.regimes[ri].verdict.clone());
        let center_cliff_dist = center_reg.and_then(|ri| {
            let mxf = mx.to_f64();
            let myf = my.to_f64();
            let mut best_sq = f64::INFINITY;
            for &ci in &self.regimes[ri].verdict_cliff_indices {
                let dsq = self.cliffs[ci].dist_sq_f64(mxf, myf);
                if dsq < best_sq {
                    best_sq = dsq;
                }
            }
            if best_sq.is_finite() {
                Some(best_sq.sqrt())
            } else {
                None
            }
        });

        let crossed_cliffs: Vec<BoxCliffHit> = self
            .cliffs
            .iter()
            .filter(|ce| segment_intersects_box_exact(ce.p0, ce.p1, ix0, ix1, iy0, iy1))
            .map(|ce| BoxCliffHit {
                cliff_edge_index: ce.index,
                left_verdict: ce.left_verdict.clone(),
                right_verdict: ce.right_verdict.clone(),
            })
            .collect();

        // Degenerate 0D point box
        if ix0 == ix1 && iy0 == iy1 {
            let mut reachable = Vec::new();
            let mut shares = BTreeMap::new();
            if let Some(ref v) = center_verdict {
                reachable.push(v.clone());
                shares.insert(v.clone(), 1.0);
            }
            let invariant = reachable.len() == 1 && !partially_outside_domain;
            return Ok(BoxQueryReport {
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
                verdict: if invariant {
                    center_verdict.clone()
                } else {
                    None
                },
                center_verdict,
                reachable_verdicts: reachable,
                verdict_shares: shares,
                box_entropy_bits: 0.0,
                center_cliff_dist,
                crossed_cliffs,
            });
        }

        // Degenerate 1D line-segment box
        if ix0 == ix1 || iy0 == iy1 {
            let (axis, fixed_val, seg_lo, seg_hi) = if ix0 == ix1 {
                (PartialAxis::X, ix0, iy0, iy1)
            } else {
                (PartialAxis::Y, iy0, ix0, ix1)
            };
            let ivs = self.partial_slice(axis, fixed_val)?.unwrap_or_default();
            let seg_len = BigRat::from_rat(seg_hi.checked_sub(seg_lo)?);
            let mut weights: BTreeMap<String, BigRat> = BTreeMap::new();
            let mut reachable_set = BTreeSet::new();
            for iv in &ivs {
                let lo = iv.lo.max(seg_lo);
                let hi = iv.hi.min(seg_hi);
                if lo > hi {
                    continue;
                }
                if lo == hi {
                    let (px, py) = match axis {
                        PartialAxis::X => (fixed_val, lo),
                        PartialAxis::Y => (lo, fixed_val),
                    };
                    if let Some(ri) = self.classify_exact(px, py) {
                        reachable_set.insert(self.regimes[ri].verdict.clone());
                    }
                    continue;
                }
                reachable_set.insert(iv.verdict.clone());
                let len_br = BigRat::from_rat(hi.checked_sub(lo)?);
                let entry = weights
                    .entry(iv.verdict.clone())
                    .or_insert_with(|| BigRat::from_i128(0));
                *entry = entry.add_br(&len_br);
            }
            let mut shares = BTreeMap::new();
            for v in &reachable_set {
                let s = weights
                    .get(v)
                    .map(|w| ratio_br_to_f64(w, &seg_len))
                    .unwrap_or(0.0);
                shares.insert(v.clone(), s);
            }
            let reachable: Vec<String> = reachable_set.into_iter().collect();
            let invariant = reachable.len() == 1 && !partially_outside_domain;
            let ent = shannon_entropy_bits(&shares);
            return Ok(BoxQueryReport {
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
                verdict: if invariant {
                    reachable.first().cloned()
                } else {
                    None
                },
                center_verdict,
                reachable_verdicts: reachable,
                verdict_shares: shares,
                box_entropy_bits: ent,
                center_cliff_dist,
                crossed_cliffs,
            });
        }

        // Full 2D box fast path: strict interior containment of all 4 corners proves invariance by convexity.
        if let Some(cri) = center_reg {
            let r = &self.regimes[cri];
            if r.strictly_contains_exact(ix0, iy0)
                && r.strictly_contains_exact(ix1, iy0)
                && r.strictly_contains_exact(ix0, iy1)
                && r.strictly_contains_exact(ix1, iy1)
            {
                let v = r.verdict.clone();
                let mut shares = BTreeMap::new();
                shares.insert(v.clone(), 1.0);
                let invariant = !partially_outside_domain;
                return Ok(BoxQueryReport {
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
                    verdict: if invariant { Some(v.clone()) } else { None },
                    center_verdict: Some(v.clone()),
                    reachable_verdicts: vec![v],
                    verdict_shares: shares,
                    box_entropy_bits: 0.0,
                    center_cliff_dist,
                    crossed_cliffs,
                });
            }
        }

        // Exact boundary clipping path in arbitrary-precision BigRat
        let box_area2 = BigRat::from_i128(2)
            .mul_br(&BigRat::from_rat(ix1.checked_sub(ix0)?))
            .mul_br(&BigRat::from_rat(iy1.checked_sub(iy0)?));
        let mut weights: BTreeMap<String, BigRat> = BTreeMap::new();
        let mut reachable_set = BTreeSet::new();

        for r in &self.regimes {
            if !polygon_intersects_box(r, ix0, ix1, iy0, iy1) {
                continue;
            }
            let clipped = clip_poly_to_box_br(&r.vertices, ix0, ix1, iy0, iy1);
            if clipped.len() >= 3 {
                let a2 = polygon_area2_br(&clipped);
                if a2.num.signum() > 0 {
                    reachable_set.insert(r.verdict.clone());
                    let entry = weights
                        .entry(r.verdict.clone())
                        .or_insert_with(|| BigRat::from_i128(0));
                    *entry = entry.add_br(&a2);
                }
                // Check clipped vertices and edge midpoints via classify_exact for seam tie-breaks
                for i in 0..clipped.len() {
                    let p0 = &clipped[i];
                    let p1 = &clipped[(i + 1) % clipped.len()];
                    if let (Ok(rx), Ok(ry)) = (p0[0].to_rat(), p0[1].to_rat()) {
                        if let Some(ri) = self.classify_exact(rx, ry) {
                            reachable_set.insert(self.regimes[ri].verdict.clone());
                        }
                    }
                    let mid_x = p0[0].add_br(&p1[0]).div_br(&BigRat::from_i128(2))?;
                    let mid_y = p0[1].add_br(&p1[1]).div_br(&BigRat::from_i128(2))?;
                    if let (Ok(rx), Ok(ry)) = (mid_x.to_rat(), mid_y.to_rat()) {
                        if let Some(ri) = self.classify_exact(rx, ry) {
                            reachable_set.insert(self.regimes[ri].verdict.clone());
                        }
                    }
                }
            }
        }
        // Exhaustively sample all 4 box edges at every hyperplane intersection and atomic
        // sub-segment midpoint so zero-area boundary contacts can never yield false invariance.
        let bx0 = BigRat::from_rat(ix0);
        let bx1 = BigRat::from_rat(ix1);
        let by0 = BigRat::from_rat(iy0);
        let by1 = BigRat::from_rat(iy1);
        let box_ring = [
            [bx0.clone(), by0.clone()],
            [bx1.clone(), by0],
            [bx1, by1.clone()],
            [bx0, by1],
        ];
        for i in 0..4 {
            self.sample_segment_boundary_verdicts(
                &box_ring[i],
                &box_ring[(i + 1) % 4],
                &mut reachable_set,
            )?;
        }

        let mut shares = BTreeMap::new();
        for v in &reachable_set {
            let s = weights
                .get(v)
                .map(|w| ratio_br_to_f64(w, &box_area2))
                .unwrap_or(0.0);
            shares.insert(v.clone(), s);
        }
        let reachable: Vec<String> = reachable_set.into_iter().collect();
        let invariant = reachable.len() == 1 && !partially_outside_domain;
        let ent = shannon_entropy_bits(&shares);
        Ok(BoxQueryReport {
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
            verdict: if invariant {
                reachable.first().cloned()
            } else {
                None
            },
            center_verdict,
            reachable_verdicts: reachable,
            verdict_shares: shares,
            box_entropy_bits: ent,
            center_cliff_dist,
            crossed_cliffs,
        })
    }

    pub fn unique_verdicts(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for r in &self.regimes {
            set.insert(r.verdict.clone());
        }
        set.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_fixture(name: &str) -> Atlas2D {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join(name);
        let raw = std::fs::read_to_string(p).unwrap();
        Atlas2D::from_json_str(&raw).unwrap()
    }

    #[test]
    fn tile_accelerator_matches_bruteforce_exhaustively() {
        for name in ["oblique-risk-atlas2d.json", "tiered-slo-atlas2d.json"] {
            let atlas = load_fixture(name);
            assert!(!atlas.cliffs.is_empty());
            // Test 51x51 grid (2,601 exact points including boundaries & corners) + all regime vertices
            for iy in 0..=50 {
                for ix in 0..=50 {
                    let x = Rat::new(ix * 2, 1).unwrap();
                    let y = Rat::new(iy * 2, 1).unwrap();
                    assert_eq!(
                        atlas.classify_exact(x, y),
                        atlas.classify_exact_bruteforce(x, y),
                        "mismatch on {} at ({}, {})",
                        name,
                        x,
                        y
                    );
                }
            }
            for r in &atlas.regimes {
                for v in &r.vertices {
                    assert_eq!(
                        atlas.classify_exact(v[0], v[1]),
                        atlas.classify_exact_bruteforce(v[0], v[1])
                    );
                }
            }
        }
    }

    #[test]
    fn partial_slice_detects_determined_early_exit_and_unresolved_cliffs() {
        let slo = load_fixture("tiered-slo-atlas2d.json");
        // error_rate_bps = 80 (>= 75) -> always shed regardless of load_pct!
        let det_y = slo
            .partial_slice(PartialAxis::Y, Rat::from_int(80))
            .unwrap()
            .unwrap();
        let verdicts: BTreeSet<&str> = det_y.iter().map(|s| s.verdict.as_str()).collect();
        assert_eq!(verdicts.len(), 1);
        assert!(verdicts.contains("shed"));

        // load_pct = 50 -> crosses healthy, throttle, escalate, shed
        let unres_x = slo
            .partial_slice(PartialAxis::X, Rat::from_int(50))
            .unwrap()
            .unwrap();
        let verdicts_x: BTreeSet<&str> = unres_x.iter().map(|s| s.verdict.as_str()).collect();
        assert_eq!(verdicts_x.len(), 4);

        // Outside domain -> None (outsideScope)
        assert!(slo
            .partial_slice(PartialAxis::X, Rat::from_int(120))
            .unwrap()
            .is_none());
    }

    #[test]
    fn classify_exact_matches_bruteforce_at_sub_ulp_tile_seam() {
        // B4 fails-before: a diagonal regime covering x + y <= 2 adjacent to x + y >= 2 on [0, 64]^2
        // where tile seam x = 1 intersects shared seam near y = 1.
        let sub_ulp_json = r#"{
          "schema": "graphula/v1",
          "graph_id": "sub-ulp-seam",
          "axis_x": "x",
          "axis_y": "y",
          "regimes": [
            {
              "index": 0,
              "outputs": {"verdict": {"at_witness": {"status": "determined", "sym": "low"}}},
              "vertices": [{"x": "0", "y": "0"}, {"x": "2", "y": "0"}, {"x": "0", "y": "2"}]
            },
            {
              "index": 1,
              "outputs": {"verdict": {"at_witness": {"status": "determined", "sym": "high"}}},
              "vertices": [{"x": "2", "y": "0"}, {"x": "64", "y": "0"}, {"x": "64", "y": "64"}, {"x": "0", "y": "64"}, {"x": "0", "y": "2"}]
            }
          ],
          "adjacencies": []
        }"#;
        let atlas = Atlas2D::from_json_str(sub_ulp_json).unwrap();
        // Point (1 - 10^-20, 1 + 10^-20) rounds in f64 to tile tx=1 (x >= 1),
        // even though exact x + y = 2 lies on the shared seam belonging to regime 0!
        let eps = Rat::new(1, 100_000_000_000_000_000_000).unwrap();
        let x = Rat::ONE.checked_sub(eps).unwrap();
        let y = Rat::ONE.checked_add(eps).unwrap();
        assert_eq!(atlas.classify_exact_bruteforce(x, y), Some(0));
        assert_eq!(
            atlas.classify_exact(x, y),
            atlas.classify_exact_bruteforce(x, y)
        );
    }

    #[test]
    fn cliff_edge_dist_sq_le_exact_handles_large_denominators() {
        let ce = CliffEdge::new(
            0,
            0,
            1,
            "a".to_string(),
            "b".to_string(),
            [Rat::from_int(0), Rat::from_int(0)],
            [Rat::from_int(10), Rat::from_int(10)],
        );
        let d = 1_000_000_000_003_i128;
        let qx = Rat::new(5 * d + 1, d).unwrap();
        let qy = Rat::new(5 * d, d).unwrap();
        // Exact perpendicular distance is (1/d) / sqrt(2)
        assert!(ce.dist_sq_le_exact(qx, qy, Rat::new(1, d).unwrap()));
        assert!(!ce.dist_sq_le_exact(qx, qy, Rat::new(1, 2 * d).unwrap()));

        // Differential check: fast path matches pure BigRat across endpoints, interior, and overflow
        let ce_diag = CliffEdge::new(
            1,
            0,
            1,
            "a".to_string(),
            "b".to_string(),
            [Rat::from_int(0), Rat::new(240, 7).unwrap()],
            [Rat::from_int(80), Rat::from_int(0)],
        );
        let eps = Rat::from_int(5);
        for &px in &[-5, 0, 40, 79, 80, 85] {
            for &py in &[-5, 0, 17, 34, 40] {
                let rx = Rat::new(px * 1000 + 3, 1000).unwrap();
                let ry = Rat::new(py * 1000 + 7, 1000).unwrap();
                assert_eq!(
                    ce_diag.dist_sq_le_exact(rx, ry, eps),
                    ce_diag.dist_sq_le_exact_bigrat(rx, ry, eps)
                );
            }
        }
    }

    #[test]
    fn rejects_negative_overflow_and_self_loop_indices() {
        let bad_neg = r#"{"schema":"graphula/v1","graph_id":"g","axis_x":"x","axis_y":"y","regimes":[{"index":-1,"outputs":{"verdict":{"at_witness":{"status":"determined","sym":"a"}}},"vertices":[{"x":"0","y":"0"},{"x":"1","y":"0"},{"x":"0","y":"1"}]}]}"#;
        assert!(Atlas2D::from_json_str(bad_neg).is_err());

        let self_loop = r#"{"schema":"graphula/v1","graph_id":"g","axis_x":"x","axis_y":"y","regimes":[{"index":0,"outputs":{"verdict":{"at_witness":{"status":"determined","sym":"a"}}},"vertices":[{"x":"0","y":"0"},{"x":"1","y":"0"},{"x":"0","y":"1"}]}],"adjacencies":[{"left_regime":0,"right_regime":0,"edge":[{"x":"0","y":"0"},{"x":"1","y":"0"}]}]}"#;
        assert!(Atlas2D::from_json_str(self_loop).is_err());
    }

    #[test]
    fn to_graphula_json_round_trips_tiered_slo_and_from_polygons_exact() {
        let orig = load_fixture("tiered-slo-atlas2d.json");
        let rt = Atlas2D::from_json_str(&orig.to_graphula_json().to_json_string()).unwrap();
        assert_eq!(orig.graph_id, rt.graph_id);
        assert_eq!(orig.output, rt.output);
        assert_eq!(orig.regimes.len(), rt.regimes.len());
        assert_eq!(orig.cliffs.len(), rt.cliffs.len());
        for (a, b) in orig.regimes.iter().zip(rt.regimes.iter()) {
            assert_eq!(a.verdict, b.verdict);
            assert_eq!(a.half_spaces, b.half_spaces);
        }
        for ix in (0..=100).step_by(7) {
            for iy in (0..=100).step_by(7) {
                let x = Rat::from_int(ix);
                let y = Rat::from_int(iy);
                assert_eq!(orig.classify_exact(x, y), rt.classify_exact(x, y));
            }
        }

        let built = Atlas2D::from_polygons(
            "poly-build".to_string(),
            "x".to_string(),
            "y".to_string(),
            "verdict".to_string(),
            vec![
                (
                    "low".to_string(),
                    vec![
                        [Rat::from_int(0), Rat::from_int(0)],
                        [Rat::from_int(10), Rat::from_int(0)],
                        [Rat::from_int(0), Rat::from_int(10)],
                    ],
                ),
                (
                    "high".to_string(),
                    vec![
                        [Rat::from_int(10), Rat::from_int(0)],
                        [Rat::from_int(10), Rat::from_int(10)],
                        [Rat::from_int(0), Rat::from_int(10)],
                    ],
                ),
            ],
            vec![(
                0,
                1,
                [Rat::from_int(10), Rat::from_int(0)],
                [Rat::from_int(0), Rat::from_int(10)],
            )],
        )
        .unwrap();
        assert_eq!(built.cliffs.len(), 1);
        assert_eq!(
            built.classify_exact(Rat::from_int(2), Rat::from_int(2)),
            Some(0)
        );
        assert_eq!(
            built.classify_exact(Rat::from_int(8), Rat::from_int(8)),
            Some(1)
        );
    }

    #[test]
    fn convex_query_oblique_hull_invariant_vs_box_and_rejects_nonconvex() {
        let atlas_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/oblique-risk-atlas2d.json"
        );
        let atlas = Atlas2D::from_json_str(&std::fs::read_to_string(atlas_path).unwrap()).unwrap();
        // Cliff between clear and review is (200/3, 0) -- (0, 75), i.e., 9x + 8y = 600.
        // Center at (30, 28): 9*30+8*28=494 (clear).
        // A tilted diamond/strip parallel to the cliff stays strictly inside 'clear',
        // while its axis-aligned bounding box crosses into 'review'.
        let hull = vec![
            [Rat::from_int(40), Rat::from_int(15)],
            [Rat::from_int(44), Rat::from_int(19)],
            [Rat::from_int(20), Rat::from_int(41)],
            [Rat::from_int(16), Rat::from_int(37)],
        ];
        let cq = atlas.convex_query(&hull).unwrap();
        assert!(cq.invariant && !cq.escalate, "{:?}", cq);
        assert_eq!(cq.verdict.as_deref(), Some("clear"));
        assert!(cq.crossed_cliffs.is_empty());

        let bx = atlas
            .box_query(
                Rat::from_int(16),
                Rat::from_int(44),
                Rat::from_int(15),
                Rat::from_int(41),
            )
            .unwrap();
        assert!(!bx.invariant && bx.escalate, "{:?}", bx);

        // Non-convex dart polygon fails closed.
        let nonconvex = vec![
            [Rat::from_int(0), Rat::from_int(0)],
            [Rat::from_int(10), Rat::from_int(0)],
            [Rat::from_int(5), Rat::from_int(3)],
            [Rat::from_int(10), Rat::from_int(10)],
            [Rat::from_int(0), Rat::from_int(10)],
        ];
        assert!(atlas.convex_query(&nonconvex).is_err());

        // Outside scope polygon reports outsideScope.
        let out_poly = vec![
            [Rat::from_int(120), Rat::from_int(120)],
            [Rat::from_int(140), Rat::from_int(120)],
            [Rat::from_int(130), Rat::from_int(140)],
        ];
        let oq = atlas.convex_query(&out_poly).unwrap();
        assert_eq!(oq.status, "outsideScope");
        assert!(oq.escalate && !oq.invariant);
    }

    #[test]
    fn box_and_convex_query_catch_zero_area_boundary_segment_contact() {
        // 1-rule Skeptic counterexample: `block` touches query [0,50]x[0,80] strictly along
        // 1D boundary segment x=50, y in (45, 55) — misses corners & full-edge midpoint (50, 40)!
        for expr in [
            "x >= 50 && y > 45 && y < 55",
            "x >= 50 && y >= 45 && y <= 55",
        ] {
            let csv = format!(
                "# graph_id=boundary-contact\n# output=verdict\n# axis_x=x:0..100\n# axis_y=y:0..100\n# default=allow\nrule_id,verdict,expr\nr0,block,{}\n",
                expr
            );
            let spec = crate::rules::RuleSpec2D::from_csv_str(&csv).unwrap();
            let atlas = spec.compile_atlas2d().unwrap();

            // Verify (50, 50) truly classifies as "block"
            let ri = atlas
                .classify_exact(Rat::from_int(50), Rat::from_int(50))
                .unwrap();
            assert_eq!(atlas.regimes[ri].verdict, "block");

            let bx = atlas
                .box_query(
                    Rat::from_int(0),
                    Rat::from_int(50),
                    Rat::from_int(0),
                    Rat::from_int(80),
                )
                .unwrap();
            assert!(
                !bx.invariant && bx.escalate,
                "box_query false invariance on expr='{}': {:?}",
                expr,
                bx
            );
            assert!(
                bx.reachable_verdicts.contains(&"block".to_string()),
                "box_query missed boundary-touching 'block': {:?}",
                bx
            );

            let poly = vec![
                [Rat::from_int(0), Rat::from_int(0)],
                [Rat::from_int(50), Rat::from_int(0)],
                [Rat::from_int(50), Rat::from_int(80)],
                [Rat::from_int(0), Rat::from_int(80)],
            ];
            let cq = atlas.convex_query(&poly).unwrap();
            assert!(
                !cq.invariant && cq.escalate,
                "convex_query false invariance on expr='{}': {:?}",
                expr,
                cq
            );
            assert!(
                cq.reachable_verdicts.contains(&"block".to_string()),
                "convex_query missed boundary-touching 'block': {:?}",
                cq
            );
        }
    }

    #[test]
    fn edge_strict_json_validation_and_cw_reversal_preserve_semantics() {
        // CW square [0,10]^2 with strict top edge (y=10: v2=(10,10) -> v1=(0,10), i.e., CW edge 1:
        // CW order: (0,0)->(0,10) [x=0, F], (0,10)->(10,10) [y=10, T], (10,10)->(10,0) [x=10, F], (10,0)->(0,0) [y=0, F])
        let cw_json = r#"{
            "schema": "graphula/v1",
            "kind": "atlas2d",
            "graph_id": "cw-strict",
            "output": "verdict",
            "axis_x": "x",
            "axis_y": "y",
            "regimes": [{
                "index": 0,
                "outputs": {"verdict": {"at_witness": {"status": "determined", "type": "sym", "sym": "ok"}}},
                "vertices": [
                    {"x": "0", "y": "0"},
                    {"x": "0", "y": "10"},
                    {"x": "10", "y": "10"},
                    {"x": "10", "y": "0"}
                ],
                "edge_strict": [false, true, false, false]
            }],
            "adjacencies": []
        }"#;
        let atlas = Atlas2D::from_json_str(cw_json).unwrap();
        // Top edge y=10 must be strictly excluded; bottom y=0, left x=0, right x=10 must be included.
        assert_eq!(
            atlas.classify_exact(Rat::from_int(5), Rat::from_int(10)),
            None
        );
        assert_eq!(
            atlas.classify_exact(Rat::from_int(5), Rat::from_int(0)),
            Some(0)
        );
        assert_eq!(
            atlas.classify_exact(Rat::from_int(0), Rat::from_int(5)),
            Some(0)
        );
        assert_eq!(
            atlas.classify_exact(Rat::from_int(10), Rat::from_int(5)),
            Some(0)
        );

        // Malformed edge_strict length mismatch, non-bool element, and non-array must fail closed.
        for bad_es in ["[false, true]", "[false, 1, false, false]", "true"] {
            let bad_json = cw_json.replace("[false, true, false, false]", bad_es);
            assert!(
                Atlas2D::from_json_str(&bad_json).is_err(),
                "expected error for malformed edge_strict={}",
                bad_es
            );
        }
    }
}
