use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::error::LookupError;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, BigRat, Rat};
use crate::rules::{clip_polygon_halfspace, polygon_area2_br};

pub const CALIBRATE_SCHEMA_V1: &str = "graphula-lookup.calibrate/v1";
const NORMAL_DEN: i128 = 1000;
const MIN_SCALE: f64 = 1e-4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalShape {
    Box,
    Diamond,
    Hull,
}

impl CalShape {
    pub fn parse(raw: &str) -> Result<Self, LookupError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "box" | "l_inf" | "linf" => Ok(Self::Box),
            "diamond" | "l_1" | "l1" => Ok(Self::Diamond),
            "hull" | "octagon" | "oriented" => Ok(Self::Hull),
            other => Err(LookupError(format!(
                "unsupported calibration shape '{}' (expected box, diamond, or hull)",
                other
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Diamond => "diamond",
            Self::Hull => "hull",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CalPair {
    pub id: String,
    pub actual: BTreeMap<String, Rat>,
    pub predicted: BTreeMap<String, Rat>,
}

/// Parses JSONL residual pairs `{"id"?: "...", "actual": {...}, "predicted": {...}}`.
/// Rejects raw IEEE-754 floats fail-closed.
pub fn parse_cal_pairs_jsonl(raw: &str) -> Result<Vec<CalPair>, LookupError> {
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
        let id = match obj.get("id") {
            Some(v) => v
                .as_str()
                .map_err(|e| LookupError(format!("line {} field 'id': {}", ln, e)))?
                .to_string(),
            None => format!("cal_{}", ln),
        };
        let a_obj = obj
            .get("actual")
            .ok_or_else(|| LookupError(format!("line {}: missing 'actual'", ln)))?
            .as_obj()
            .map_err(|e| LookupError(format!("line {} field 'actual': {}", ln, e)))?;
        let p_obj = obj
            .get("predicted")
            .ok_or_else(|| LookupError(format!("line {}: missing 'predicted'", ln)))?
            .as_obj()
            .map_err(|e| LookupError(format!("line {} field 'predicted': {}", ln, e)))?;

        let mut actual = BTreeMap::new();
        for (k, v) in a_obj {
            actual.insert(
                k.clone(),
                v.as_exact_rat()
                    .map_err(|e| LookupError(format!("line {} actual '{}': {}", ln, k, e)))?,
            );
        }
        let mut predicted = BTreeMap::new();
        for (k, v) in p_obj {
            predicted.insert(
                k.clone(),
                v.as_exact_rat()
                    .map_err(|e| LookupError(format!("line {} predicted '{}': {}", ln, k, e)))?,
            );
        }
        out.push(CalPair {
            id,
            actual,
            predicted,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct Calibrate2DReport {
    pub shape: CalShape,
    pub axis_x: String,
    pub axis_y: String,
    pub alpha: f64,
    pub target_coverage: f64,
    pub n_total: usize,
    pub n_fit: usize,
    pub n_cal: usize,
    pub q_hat: Rat,
    pub mean_shift: [Rat; 2],
    pub template_vertices: Vec<[Rat; 2]>,
    pub template_area: f64,
    pub empirical_cal_coverage: f64,
}

impl Calibrate2DReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(CALIBRATE_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("calibrate_2d".to_string()),
        );
        m.insert(
            "shape".to_string(),
            JsonValue::Str(self.shape.as_str().to_string()),
        );
        m.insert("axis_x".to_string(), JsonValue::Str(self.axis_x.clone()));
        m.insert("axis_y".to_string(), JsonValue::Str(self.axis_y.clone()));
        m.insert(
            "alpha".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.alpha)),
        );
        m.insert(
            "target_coverage".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.target_coverage)),
        );
        m.insert("n_total".to_string(), JsonValue::Int(self.n_total as i128));
        m.insert("n_fit".to_string(), JsonValue::Int(self.n_fit as i128));
        m.insert("n_cal".to_string(), JsonValue::Int(self.n_cal as i128));
        m.insert(
            "q_hat".to_string(),
            JsonValue::Str(rat_to_string(self.q_hat)),
        );
        m.insert(
            "mean_shift".to_string(),
            JsonValue::Array(vec![
                JsonValue::Str(rat_to_string(self.mean_shift[0])),
                JsonValue::Str(rat_to_string(self.mean_shift[1])),
            ]),
        );
        m.insert(
            "template_vertices".to_string(),
            JsonValue::Array(
                self.template_vertices
                    .iter()
                    .map(|p| {
                        JsonValue::Array(vec![
                            JsonValue::Str(rat_to_string(p[0])),
                            JsonValue::Str(rat_to_string(p[1])),
                        ])
                    })
                    .collect(),
            ),
        );
        m.insert(
            "template_area".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.template_area)),
        );
        m.insert(
            "empirical_cal_coverage".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.empirical_cal_coverage)),
        );
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct Calibrate3DReport {
    pub axis_x: String,
    pub axis_y: String,
    pub axis_z: String,
    pub alpha: f64,
    pub target_coverage: f64,
    pub n_total: usize,
    pub n_fit: usize,
    pub n_cal: usize,
    pub q_hat: Rat,
    pub half_widths: BTreeMap<String, Rat>,
    pub empirical_cal_coverage: f64,
}

impl Calibrate3DReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(CALIBRATE_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("calibrate_3d".to_string()),
        );
        m.insert("axis_x".to_string(), JsonValue::Str(self.axis_x.clone()));
        m.insert("axis_y".to_string(), JsonValue::Str(self.axis_y.clone()));
        m.insert("axis_z".to_string(), JsonValue::Str(self.axis_z.clone()));
        m.insert(
            "alpha".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.alpha)),
        );
        m.insert(
            "target_coverage".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.target_coverage)),
        );
        m.insert("n_total".to_string(), JsonValue::Int(self.n_total as i128));
        m.insert("n_fit".to_string(), JsonValue::Int(self.n_fit as i128));
        m.insert("n_cal".to_string(), JsonValue::Int(self.n_cal as i128));
        m.insert(
            "q_hat".to_string(),
            JsonValue::Str(rat_to_string(self.q_hat)),
        );
        let mut hw = BTreeMap::new();
        for (k, &v) in &self.half_widths {
            hw.insert(k.clone(), JsonValue::Str(rat_to_string(v)));
        }
        m.insert("half_widths".to_string(), JsonValue::Object(hw));
        m.insert(
            "empirical_cal_coverage".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.empirical_cal_coverage)),
        );
        JsonValue::Object(m)
    }
}

fn quantize_rat_round(v: f64, den: i128) -> Result<Rat, LookupError> {
    if !v.is_finite() {
        return Err(LookupError(
            "non-finite value during quantization".to_string(),
        ));
    }
    let scaled = (v * (den as f64)).round();
    if !scaled.is_finite() || scaled.abs() > (i128::MAX as f64) / 4.0 {
        return Err(LookupError("quantized value out of i128 range".to_string()));
    }
    Rat::new(scaled as i128, den)
}

fn quantize_normal_nonzero(v: f64, den: i128) -> Result<Rat, LookupError> {
    let q = quantize_rat_round(v, den)?;
    if q == Rat::ZERO {
        return Ok(Rat::ZERO);
    }
    Ok(q)
}

/// Conservative ceiling of an exact `BigRat` to `k / den` (`k >= 1`).
fn ceil_br_to_rat(br: &BigRat, den: i128) -> Result<Rat, LookupError> {
    if br.num.signum() <= 0 {
        return Rat::new(1, den);
    }
    let num_scaled = br.mul_br(&BigRat::from_i128(den)).reduce();
    let (q, r) = num_scaled.num.mag.div_rem(&num_scaled.den)?;
    let mut k = i128::try_from(
        q.to_u128()
            .ok_or_else(|| LookupError("conformal quantile overflows u128".to_string()))?,
    )
    .map_err(|_| LookupError("conformal quantile overflows i128".to_string()))?;
    if !r.is_zero() {
        k = k
            .checked_add(1)
            .ok_or_else(|| LookupError("conformal quantile overflow".to_string()))?;
    }
    if k < 1 {
        k = 1;
    }
    Rat::new(k, den)
}

fn finite_sample_quantile_rank(n_cal: usize, alpha: f64) -> usize {
    let raw = (((n_cal + 1) as f64) * (1.0 - alpha)).ceil() as usize;
    raw.clamp(1, n_cal)
}

/// Parses an exact rational miscoverage level `alpha` (e.g. `"1/10"` or `"0.10"`)
/// and verifies strictly `0 < alpha < 1` both in exact `Rat` and after conversion to `f64`.
pub fn parse_alpha(raw: &str) -> Result<f64, LookupError> {
    let trimmed = raw.trim();
    let r = Rat::parse(trimmed)
        .map_err(|e| LookupError(format!("invalid alpha '{}': {}", trimmed, e)))?;
    if r <= Rat::ZERO || r >= Rat::ONE {
        return Err(LookupError(format!(
            "alpha must satisfy 0 < alpha < 1, got '{}'",
            trimmed
        )));
    }
    let f = r.to_f64();
    if !f.is_finite() || f <= 0.0 || f >= 1.0 {
        return Err(LookupError(format!(
            "alpha '{}' underflows or rounds out of (0, 1)",
            trimmed
        )));
    }
    Ok(f)
}

/// Offsets a calibrated template polygon by query center `(cx, cy)` in exact rational arithmetic.
pub fn offset_polygon(
    template: &[[Rat; 2]],
    cx: Rat,
    cy: Rat,
) -> Result<Vec<[Rat; 2]>, LookupError> {
    let mut out = Vec::with_capacity(template.len());
    for &[dx, dy] in template {
        out.push([cx.checked_add(dx)?, cy.checked_add(dy)?]);
    }
    Ok(out)
}

fn pair_residual(p: &CalPair, axis: &str) -> Result<Rat, LookupError> {
    let a = *p
        .actual
        .get(axis)
        .ok_or_else(|| LookupError(format!("pair '{}' missing actual '{}'", p.id, axis)))?;
    let pr = *p
        .predicted
        .get(axis)
        .ok_or_else(|| LookupError(format!("pair '{}' missing predicted '{}'", p.id, axis)))?;
    a.checked_sub(pr)
}

/// Split-conformal 2D uncertainty region calibration in exact rational arithmetic.
/// Fits geometry (`Box`, `Diamond`, or covariance-aligned 8-gon `Hull`) on the first half of
/// `pairs` and computes the finite-sample conformal quantile on the held-out second half.
pub fn calibrate_2d(
    pairs: &[CalPair],
    axis_x: &str,
    axis_y: &str,
    alpha: f64,
    shape: CalShape,
) -> Result<Calibrate2DReport, LookupError> {
    if !alpha.is_finite() || alpha <= 0.0 || alpha >= 1.0 {
        return Err(LookupError(format!(
            "alpha must satisfy 0 < alpha < 1, got {}",
            alpha
        )));
    }
    let min_pairs = match shape {
        CalShape::Hull => 4,
        CalShape::Box | CalShape::Diamond => 2,
    };
    if pairs.len() < min_pairs {
        return Err(LookupError(format!(
            "calibrate_2d ({}) requires at least {} pairs, got {}",
            shape.as_str(),
            min_pairs,
            pairs.len()
        )));
    }

    let mut residuals: Vec<[Rat; 2]> = Vec::with_capacity(pairs.len());
    for p in pairs {
        residuals.push([pair_residual(p, axis_x)?, pair_residual(p, axis_y)?]);
    }

    let n_total = residuals.len();
    let n_fit = (n_total / 2).max(1);
    let fit_slice = &residuals[..n_fit];
    let cal_slice = &residuals[n_fit..];
    let n_cal = cal_slice.len();

    // Build exact rational outward normals (nx, ny) and mean shift (mx, my) strictly from fit_slice.
    let (mean_shift, normals_rat): ([Rat; 2], Vec<[Rat; 2]>) = match shape {
        CalShape::Box | CalShape::Diamond => {
            let mut sx_sq = 0.0f64;
            let mut sy_sq = 0.0f64;
            for &[rx, ry] in fit_slice {
                let xf = rx.to_f64();
                let yf = ry.to_f64();
                sx_sq += xf * xf;
                sy_sq += yf * yf;
            }
            let sx = (sx_sq / (n_fit as f64)).sqrt().max(MIN_SCALE);
            let sy = (sy_sq / (n_fit as f64)).sqrt().max(MIN_SCALE);
            // Normalize normals relative to max(1/sx, 1/sy) so integer weights stay crisp.
            let m_inv = (1.0 / sx).max(1.0 / sy);
            let wx = ((1.0 / sx) / m_inv).max(0.001);
            let wy = ((1.0 / sy) / m_inv).max(0.001);
            let qwx = quantize_normal_nonzero(wx, NORMAL_DEN)?;
            let qwy = quantize_normal_nonzero(wy, NORMAL_DEN)?;
            let qwx = if qwx == Rat::ZERO {
                Rat::new(1, NORMAL_DEN)?
            } else {
                qwx
            };
            let qwy = if qwy == Rat::ZERO {
                Rat::new(1, NORMAL_DEN)?
            } else {
                qwy
            };
            let normals = if shape == CalShape::Box {
                vec![
                    [qwx, Rat::ZERO],
                    [qwx.checked_neg()?, Rat::ZERO],
                    [Rat::ZERO, qwy],
                    [Rat::ZERO, qwy.checked_neg()?],
                ]
            } else {
                vec![
                    [qwx, qwy],
                    [qwx, qwy.checked_neg()?],
                    [qwx.checked_neg()?, qwy],
                    [qwx.checked_neg()?, qwy.checked_neg()?],
                ]
            };
            ([Rat::ZERO, Rat::ZERO], normals)
        }
        CalShape::Hull => {
            let nf = n_fit as f64;
            let mut mx_f = 0.0f64;
            let mut my_f = 0.0f64;
            for &[rx, ry] in fit_slice {
                mx_f += rx.to_f64();
                my_f += ry.to_f64();
            }
            mx_f /= nf;
            my_f /= nf;
            let mut cxx = 0.0f64;
            let mut cxy = 0.0f64;
            let mut cyy = 0.0f64;
            let denom = (nf - 1.0).max(1.0);
            for &[rx, ry] in fit_slice {
                let dx = rx.to_f64() - mx_f;
                let dy = ry.to_f64() - my_f;
                cxx += dx * dx;
                cxy += dx * dy;
                cyy += dy * dy;
            }
            cxx /= denom;
            cxy /= denom;
            cyy /= denom;
            let theta = 0.5 * (2.0 * cxy).atan2(cxx - cyy);
            let ux = theta.cos();
            let uy = theta.sin();
            let vx = -uy;
            let vy = ux;
            let mut var_u = 0.0f64;
            let mut var_v = 0.0f64;
            for &[rx, ry] in fit_slice {
                let dx = rx.to_f64() - mx_f;
                let dy = ry.to_f64() - my_f;
                let pu = dx * ux + dy * uy;
                let pv = dx * vx + dy * vy;
                var_u += pu * pu;
                var_v += pv * pv;
            }
            let su = (var_u / denom).sqrt().max(MIN_SCALE);
            let sv = (var_v / denom).sqrt().max(MIN_SCALE);
            let raw_dirs = [
                (ux / su, uy / su),
                (-ux / su, -uy / su),
                (vx / sv, vy / sv),
                (-vx / sv, -vy / sv),
                (
                    (ux / su + vx / sv) * std::f64::consts::FRAC_1_SQRT_2,
                    (uy / su + vy / sv) * std::f64::consts::FRAC_1_SQRT_2,
                ),
                (
                    (ux / su - vx / sv) * std::f64::consts::FRAC_1_SQRT_2,
                    (uy / su - vy / sv) * std::f64::consts::FRAC_1_SQRT_2,
                ),
                (
                    (-ux / su + vx / sv) * std::f64::consts::FRAC_1_SQRT_2,
                    (-uy / su + vy / sv) * std::f64::consts::FRAC_1_SQRT_2,
                ),
                (
                    (-ux / su - vx / sv) * std::f64::consts::FRAC_1_SQRT_2,
                    (-uy / su - vy / sv) * std::f64::consts::FRAC_1_SQRT_2,
                ),
            ];
            let mut max_mag = 0.0f64;
            for &(nx, ny) in &raw_dirs {
                let m = nx.abs().max(ny.abs());
                if m > max_mag {
                    max_mag = m;
                }
            }
            let scale = if max_mag > 0.0 { 1.0 / max_mag } else { 1.0 };
            let mut normals = Vec::with_capacity(8);
            for &(nx, ny) in &raw_dirs {
                let qx = quantize_normal_nonzero(nx * scale, NORMAL_DEN)?;
                let qy = quantize_normal_nonzero(ny * scale, NORMAL_DEN)?;
                if qx != Rat::ZERO || qy != Rat::ZERO {
                    normals.push([qx, qy]);
                }
            }
            if normals.len() < 4 {
                return Err(LookupError(
                    "degenerate hull normals after quantization".to_string(),
                ));
            }
            let qmx = quantize_rat_round(mx_f, NORMAL_DEN)?;
            let qmy = quantize_rat_round(my_f, NORMAL_DEN)?;
            ([qmx, qmy], normals)
        }
    };

    // Exact nonconformity scores on held-out cal_slice.
    let normals_br: Vec<[BigRat; 2]> = normals_rat
        .iter()
        .map(|&[nx, ny]| [BigRat::from_rat(nx), BigRat::from_rat(ny)])
        .collect();
    let mx_br = BigRat::from_rat(mean_shift[0]);
    let my_br = BigRat::from_rat(mean_shift[1]);
    let mut scores: Vec<BigRat> = Vec::with_capacity(n_cal);
    for &[rx, ry] in cal_slice {
        let dx = BigRat::from_rat(rx).sub_br(&mx_br);
        let dy = BigRat::from_rat(ry).sub_br(&my_br);
        let mut best = normals_br[0][0]
            .mul_br(&dx)
            .add_br(&normals_br[0][1].mul_br(&dy));
        for nrm in &normals_br[1..] {
            let s = nrm[0].mul_br(&dx).add_br(&nrm[1].mul_br(&dy));
            if s.cmp_br(&best) == Ordering::Greater {
                best = s;
            }
        }
        scores.push(best);
    }
    scores.sort_by(|a, b| a.cmp_br(b));
    let rank = finite_sample_quantile_rank(n_cal, alpha);
    let q_raw = &scores[rank - 1];
    let q_hat = ceil_br_to_rat(q_raw, NORMAL_DEN)?;
    let q_hat_br = BigRat::from_rat(q_hat);

    // Compute exact empirical coverage on cal_slice against the rounded-up q_hat region.
    let mut covered = 0usize;
    for s in &scores {
        if s.cmp_br(&q_hat_br) != Ordering::Greater {
            covered += 1;
        }
    }
    let empirical_cal_coverage = (covered as f64) / (n_cal as f64);

    // Determine conservative bounding box R enclosing the calibrated polygon centered at mean_shift.
    let mut max_span = 1.0f64;
    for &[rx, ry] in &residuals {
        let d = (rx.to_f64() - mean_shift[0].to_f64())
            .abs()
            .max((ry.to_f64() - mean_shift[1].to_f64()).abs());
        if d > max_span {
            max_span = d;
        }
    }
    let r_bound = (max_span * 16.0).ceil().max(q_hat.to_f64() * 1000.0 + 16.0) as i128;
    let r_br = BigRat::from_i128(r_bound);
    let mut poly = vec![
        [mx_br.sub_br(&r_br), my_br.sub_br(&r_br)],
        [mx_br.add_br(&r_br), my_br.sub_br(&r_br)],
        [mx_br.add_br(&r_br), my_br.add_br(&r_br)],
        [mx_br.sub_br(&r_br), my_br.add_br(&r_br)],
    ];

    for nrm in &normals_br {
        // nrm . (p - mean_shift) <= q_hat  <==>  nrm . p <= q_hat + nrm . mean_shift
        let rhs = q_hat_br
            .add_br(&nrm[0].mul_br(&mx_br))
            .add_br(&nrm[1].mul_br(&my_br));
        poly = clip_polygon_halfspace(&poly, &nrm[0], &nrm[1], &rhs);
        if poly.len() < 3 {
            return Err(LookupError(
                "calibrated polygon collapsed under half-space clipping".to_string(),
            ));
        }
    }

    let area2 = polygon_area2_br(&poly);
    let template_area = if area2.is_zero() {
        0.0
    } else if let Ok(r) = area2.to_rat() {
        r.to_f64() * 0.5
    } else {
        let sign = if area2.num.neg { -1.0 } else { 1.0 };
        let shift_n = area2.num.mag.limbs.len().saturating_sub(1);
        let shift_d = area2.den.limbs.len().saturating_sub(1);
        let top_n = area2.num.mag.limbs.get(shift_n).copied().unwrap_or(0) as f64;
        let top_d = area2.den.limbs.get(shift_d).copied().unwrap_or(1).max(1) as f64;
        let exp_diff = (shift_n as i32 - shift_d as i32) * 64;
        sign * (top_n / top_d) * 2.0f64.powi(exp_diff) * 0.5
    };

    // Fail closed if any calibrated polygon vertex overflows i128 exact rational representation.
    let mut template_vertices: Vec<[Rat; 2]> = Vec::with_capacity(poly.len());
    for pt in &poly {
        let rx = pt[0].to_rat()?;
        let ry = pt[1].to_rat()?;
        template_vertices.push([rx, ry]);
    }

    Ok(Calibrate2DReport {
        shape,
        axis_x: axis_x.to_string(),
        axis_y: axis_y.to_string(),
        alpha,
        target_coverage: 1.0 - alpha,
        n_total,
        n_fit,
        n_cal,
        q_hat,
        mean_shift,
        template_vertices,
        template_area,
        empirical_cal_coverage,
    })
}

/// Split-conformal 3D `l_inf` box calibration returning conservative ceiling half-widths.
pub fn calibrate_3d(
    pairs: &[CalPair],
    axis_x: &str,
    axis_y: &str,
    axis_z: &str,
    alpha: f64,
) -> Result<Calibrate3DReport, LookupError> {
    if !alpha.is_finite() || alpha <= 0.0 || alpha >= 1.0 {
        return Err(LookupError(format!(
            "alpha must satisfy 0 < alpha < 1, got {}",
            alpha
        )));
    }
    if pairs.len() < 2 {
        return Err(LookupError(format!(
            "calibrate_3d requires at least 2 pairs, got {}",
            pairs.len()
        )));
    }
    let mut residuals: Vec<[Rat; 3]> = Vec::with_capacity(pairs.len());
    for p in pairs {
        residuals.push([
            pair_residual(p, axis_x)?,
            pair_residual(p, axis_y)?,
            pair_residual(p, axis_z)?,
        ]);
    }
    let n_total = residuals.len();
    let n_fit = (n_total / 2).max(1);
    let fit_slice = &residuals[..n_fit];
    let cal_slice = &residuals[n_fit..];
    let n_cal = cal_slice.len();

    let mut s_sq = [0.0f64; 3];
    for r in fit_slice {
        for j in 0..3 {
            let v = r[j].to_f64();
            s_sq[j] += v * v;
        }
    }
    let scales = [
        (s_sq[0] / (n_fit as f64)).sqrt().max(MIN_SCALE),
        (s_sq[1] / (n_fit as f64)).sqrt().max(MIN_SCALE),
        (s_sq[2] / (n_fit as f64)).sqrt().max(MIN_SCALE),
    ];
    let mut scores: Vec<f64> = Vec::with_capacity(n_cal);
    for r in cal_slice {
        let s = (r[0].to_f64().abs() / scales[0])
            .max(r[1].to_f64().abs() / scales[1])
            .max(r[2].to_f64().abs() / scales[2]);
        scores.push(s);
    }
    scores.sort_by(|a, b| a.total_cmp(b));
    let rank = finite_sample_quantile_rank(n_cal, alpha);
    let q_raw = scores[rank - 1];
    let q_hat = ceil_br_to_rat(
        &BigRat::from_rat(quantize_rat_round(q_raw.max(0.0), NORMAL_DEN)?),
        NORMAL_DEN,
    )?;
    let q_f = q_hat.to_f64().max(q_raw);

    let dx = ceil_br_to_rat(
        &BigRat::from_rat(quantize_rat_round((q_f * scales[0]).max(0.0), NORMAL_DEN)?),
        100,
    )?;
    let dy = ceil_br_to_rat(
        &BigRat::from_rat(quantize_rat_round((q_f * scales[1]).max(0.0), NORMAL_DEN)?),
        100,
    )?;
    let dz = ceil_br_to_rat(
        &BigRat::from_rat(quantize_rat_round((q_f * scales[2]).max(0.0), NORMAL_DEN)?),
        100,
    )?;

    let mut covered = 0usize;
    for r in cal_slice {
        if r[0].to_f64().abs() <= dx.to_f64()
            && r[1].to_f64().abs() <= dy.to_f64()
            && r[2].to_f64().abs() <= dz.to_f64()
        {
            covered += 1;
        }
    }
    let empirical_cal_coverage = (covered as f64) / (n_cal as f64);

    let mut half_widths = BTreeMap::new();
    half_widths.insert(axis_x.to_string(), dx);
    half_widths.insert(axis_y.to_string(), dy);
    half_widths.insert(axis_z.to_string(), dz);

    Ok(Calibrate3DReport {
        axis_x: axis_x.to_string(),
        axis_y: axis_y.to_string(),
        axis_z: axis_z.to_string(),
        alpha,
        target_coverage: 1.0 - alpha,
        n_total,
        n_fit,
        n_cal,
        q_hat,
        half_widths,
        empirical_cal_coverage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas::Atlas2D;

    #[test]
    fn calibrate_2d_box_diamond_hull_and_sound_coverage() {
        let mut lines = Vec::new();
        for i in 0..80 {
            // Strongly anti-correlated residuals along (-1, +1) direction.
            let t = (i % 20) - 10;
            let n = (i % 5) - 2;
            let rx = t * 2;
            let ry = -t * 2 + n;
            lines.push(format!(
                r#"{{"id":"p{}","actual":{{"x":"{}","y":"{}"}},"predicted":{{"x":"0","y":"0"}}}}"#,
                i, rx, ry
            ));
        }
        let pairs = parse_cal_pairs_jsonl(&lines.join("\n")).unwrap();
        let r_box = calibrate_2d(&pairs, "x", "y", 0.10, CalShape::Box).unwrap();
        let r_dia = calibrate_2d(&pairs, "x", "y", 0.10, CalShape::Diamond).unwrap();
        let r_hull = calibrate_2d(&pairs, "x", "y", 0.10, CalShape::Hull).unwrap();

        assert!(
            r_box.empirical_cal_coverage >= 0.85,
            "{}",
            r_box.empirical_cal_coverage
        );
        assert!(
            r_dia.empirical_cal_coverage >= 0.85,
            "{}",
            r_dia.empirical_cal_coverage
        );
        assert!(
            r_hull.empirical_cal_coverage >= 0.85,
            "{}",
            r_hull.empirical_cal_coverage
        );
        assert!(
            r_hull.template_area < r_box.template_area,
            "hull {} vs box {}",
            r_hull.template_area,
            r_box.template_area
        );
        assert!(r_hull.template_vertices.len() >= 4);

        // Verify exact convex_query accepts calibrated hull against oblique-risk atlas.
        let atlas_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/oblique-risk-atlas2d.json"
        );
        let atlas = Atlas2D::from_json_str(&std::fs::read_to_string(atlas_path).unwrap()).unwrap();
        let poly = offset_polygon(
            &r_hull.template_vertices,
            Rat::from_int(30),
            Rat::from_int(30),
        )
        .unwrap();
        let cq = atlas.convex_query(&poly).unwrap();
        assert!(!cq.reachable_verdicts.is_empty());
    }

    #[test]
    fn calibrate_rejects_raw_float_and_bad_alpha() {
        let bad = r#"{"id":"x","actual":{"x":1.5,"y":"0"},"predicted":{"x":"0","y":"0"}}"#;
        assert!(parse_cal_pairs_jsonl(bad).is_err());
        let ok = parse_cal_pairs_jsonl(
            r#"{"id":"a","actual":{"x":"1","y":"1"},"predicted":{"x":"0","y":"0"}}
{"id":"b","actual":{"x":"-1","y":"-1"},"predicted":{"x":"0","y":"0"}}"#,
        )
        .unwrap();
        assert!(calibrate_2d(&ok, "x", "y", 0.0, CalShape::Box).is_err());
        assert!(calibrate_2d(&ok, "x", "y", 1.0, CalShape::Box).is_err());
        assert_eq!(parse_alpha("1/10").unwrap(), parse_alpha("0.1").unwrap());
        assert_eq!(parse_alpha("1/10").unwrap(), parse_alpha("0.10").unwrap());
        assert!((parse_alpha("1/20").unwrap() - 0.05).abs() < 1e-12);
        for bad_alpha in ["0", "1", "-1/10", "11/10", "1/0", "abc", "NaN", ""] {
            assert!(
                parse_alpha(bad_alpha).is_err(),
                "expected parse_alpha({:?}) to fail closed",
                bad_alpha
            );
        }
    }
}
