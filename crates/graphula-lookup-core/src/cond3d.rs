use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::atlas::Atlas2D;
use crate::diff::{evaluate_point_cliff, CliffBandWindow};
use crate::error::LookupError;
use crate::index::LOOKUP_SCHEMA_V1;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, BigRat, Rat};
use crate::rules::{
    extract_verdict_adjacencies, parse_linear_clause, partition_rect_by_rules, HalfSpace2DBr,
    LinearClause,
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
        let mut crit_z: BTreeSet<(RatCmpKey, Rat)> = BTreeSet::new();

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
                        crit_z.insert((RatCmpKey(z_star), z_star));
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
                            crit_z.insert((RatCmpKey(zr), zr));
                        }
                    }
                }
            }
        }

        let mut out = Vec::with_capacity(crit_z.len() + 2);
        out.push(self.min_z);
        for (_, z) in crit_z {
            out.push(z);
        }
        out.push(self.max_z);
        Ok(out)
    }

    pub fn z_slab_for(&self, breakpoints: &[Rat], z: Rat) -> Option<(usize, Rat, Rat)> {
        if z < self.min_z || z > self.max_z || breakpoints.len() < 2 {
            return None;
        }
        for i in 0..(breakpoints.len() - 1) {
            let lo = breakpoints[i];
            let hi = breakpoints[i + 1];
            let is_last = i + 2 == breakpoints.len();
            if z >= lo && (z < hi || (is_last && z == hi)) {
                return Some((i, lo, hi));
            }
        }
        None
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
                });
            }
            if !impossible {
                hs_rules.push((rule.verdict.clone(), active));
            }
        }

        let regimes =
            partition_rect_by_rules(u_min, u_max, v_min, v_max, &hs_rules, &self.default_verdict)?;
        let adjacencies = extract_verdict_adjacencies(&regimes)?;
        Atlas2D::from_polygons(
            format!("{}|{}={}", self.graph_id, f_name, rat_to_string(fixed_val)),
            u_name.clone(),
            v_name.clone(),
            self.output.clone(),
            regimes,
            adjacencies,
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RatCmpKey(Rat);

impl Ord for RatCmpKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for RatCmpKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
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

#[derive(Debug, Clone)]
struct Stored3DRecord {
    id: String,
    x: Rat,
    y: Rat,
    z: Rat,
    xf: f64,
    yf: f64,
    zf: f64,
    verdict: String,
    tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Cond3DIndex {
    pub spec: Cond3DSpec,
    pub critical_z: Vec<Rat>,
    records: Vec<Stored3DRecord>,
    by_verdict: BTreeMap<String, Vec<usize>>,
}

impl Cond3DIndex {
    pub fn build(spec: Cond3DSpec, inputs: &[Record3DInput]) -> Result<Self, LookupError> {
        let critical_z = spec.critical_z_breakpoints()?;
        let mut records = Vec::new();
        let mut by_verdict: BTreeMap<String, Vec<usize>> = BTreeMap::new();

        for rec in inputs {
            let Some((_, verdict)) = spec.eval_point_exact(rec.x, rec.y, rec.z) else {
                continue;
            };
            let idx = records.len();
            let v_str = verdict.to_string();
            by_verdict.entry(v_str.clone()).or_default().push(idx);
            records.push(Stored3DRecord {
                id: rec.id.clone(),
                x: rec.x,
                y: rec.y,
                z: rec.z,
                xf: rec.x.to_f64(),
                yf: rec.y.to_f64(),
                zf: rec.z.to_f64(),
                verdict: v_str,
                tags: rec.tags.clone(),
            });
        }

        Ok(Self {
            spec,
            critical_z,
            records,
            by_verdict,
        })
    }

    pub fn locate3d(
        &self,
        x: Rat,
        y: Rat,
        z: Rat,
        k: usize,
    ) -> Result<Cond3DLocateReport, LookupError> {
        let Some((rule_idx, verdict)) = self.spec.eval_point_exact(x, y, z) else {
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

        let (slab_idx, slab_min, slab_max) = self
            .spec
            .z_slab_for(&self.critical_z, z)
            .ok_or_else(|| LookupError("in-domain z missed slab lookup".to_string()))?;

        let slice = self.spec.slice_at_z(z)?;
        let win = CliffBandWindow::new(&slice, Rat::ZERO);
        let ev = evaluate_point_cliff(&slice, x, y, x.to_f64(), y.to_f64(), &win);
        let slice_regime_id = ev.regime_idx;
        let (slice_cliff_dist, slice_nearest_verdict) = if ev.cliff_dist.is_finite() {
            (Some(ev.cliff_dist), ev.target_verdict)
        } else {
            (None, None)
        };

        let mut neighbors = Vec::new();
        if k > 0 {
            if let Some(bucket) = self.by_verdict.get(verdict) {
                let qx = x.to_f64();
                let qy = y.to_f64();
                let qz = z.to_f64();
                let mut cands: Vec<(f64, BigRat, usize)> = Vec::with_capacity(bucket.len());
                for &rec_idx in bucket {
                    let rec = &self.records[rec_idx];
                    let dx = rec.xf - qx;
                    let dy = rec.yf - qy;
                    let dz = rec.zf - qz;
                    let d2_f = dx * dx + dy * dy + dz * dz;
                    let bx = BigRat::from_rat(rec.x).sub_br(&BigRat::from_rat(x));
                    let by = BigRat::from_rat(rec.y).sub_br(&BigRat::from_rat(y));
                    let bz = BigRat::from_rat(rec.z).sub_br(&BigRat::from_rat(z));
                    let d2_br = bx
                        .mul_br(&bx)
                        .add_br(&by.mul_br(&by))
                        .add_br(&bz.mul_br(&bz));
                    cands.push((d2_f, d2_br, rec_idx));
                }
                cands.sort_by(|a, b| a.1.cmp_br(&b.1).then_with(|| a.2.cmp(&b.2)));
                for (d2_f, _, rec_idx) in cands.into_iter().take(k) {
                    let rec = &self.records[rec_idx];
                    neighbors.push(Cond3DNeighbor {
                        id: rec.id.clone(),
                        x: rec.x,
                        y: rec.y,
                        z: rec.z,
                        dist: d2_f.max(0.0).sqrt(),
                        verdict: rec.verdict.clone(),
                        tags: rec.tags.clone(),
                    });
                }
            }
        }

        Ok(Cond3DLocateReport {
            graph_id: self.spec.graph_id.clone(),
            status: "inDomain".to_string(),
            x,
            y,
            z,
            verdict: Some(verdict.to_string()),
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

        let mut bps: BTreeSet<(RatCmpKey, Rat)> = BTreeSet::new();
        bps.insert((RatCmpKey(u_min), u_min));
        bps.insert((RatCmpKey(u_max), u_max));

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
                    bps.insert((RatCmpKey(u_star), u_star));
                }
            }
        }

        let sorted_bps: Vec<Rat> = bps.into_iter().map(|(_, r)| r).collect();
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
        for r in &slice.regimes {
            reachable_set.insert(r.verdict.clone());
            for i in 0..r.vertices.len() {
                let a = r.vertices[i];
                let b = r.vertices[(i + 1) % r.vertices.len()];
                let mid_u = a[0].checked_add(b[0])?.checked_div(Rat::from_int(2))?;
                let mid_v = a[1].checked_add(b[1])?.checked_div(Rat::from_int(2))?;
                for (u, v) in [(a[0], a[1]), (mid_u, mid_v)] {
                    let (px, py, pz) = match fixed_idx {
                        0 => (fixed_val, u, v),
                        1 => (u, fixed_val, v),
                        _ => (u, v, fixed_val),
                    };
                    if let Some((_, vv)) = self.spec.eval_point_exact(px, py, pz) {
                        reachable_set.insert(vv.to_string());
                    }
                }
            }
        }
        Ok(())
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
}
