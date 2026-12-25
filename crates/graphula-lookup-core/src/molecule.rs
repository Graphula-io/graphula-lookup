//! Stateful exact multi-dimensional LRU molecule chunk cache with pluggable O(1) KV tile index
//! (`graphula-lookup.molecule/v1`).
//!
//! Consumes stateless `graphula local-cell --compact --json` payloads (`schema: "graphula/v1"`,
//! `kind: "local_cell"`) over a strict process boundary (zero Cargo coupling) and maintains a
//! bounded O(1) doubly-linked-list LRU cache of exact half-space cells ("atoms") plus an
//! optional pluggable key-value spatial tile index (`MoleculeKvStore`):
//!
//! - **Tier 0 — Exact Interval-Certified Pure Tile KV (`O(d)` key + `O(1)` KV get):**
//!   When `--tile-width` is enabled, every tile `[q_j * Δ, (q_j + 1) * Δ)` is proven
//!   100% contained inside an atom's walls via exact interval arithmetic in `O(m * d)` (zero
//!   corner enumeration even in 250D). Subsequent queries hashing into a certified pure tile
//!   hit in `O(1)` regardless of cache size `K` — zero wall checks, zero cache scan.
//! - **Tier 1 — Inscribed Solid Core (`O(d)`):** checks `||x - center||_inf <= r` (or `< r`
//!   when open) with zero dot products.
//! - **Tier 2 — Exact Polytope Shell (`O(m * d)`):** checks exact half-spaces `a_i . x <op> b_i`
//!   with `Rat` fast path and `BigRat` overflow fallback.
//! - **Lazy Cache Miss:** invokes `CellExtractor` (`graphula local-cell --compact --json`)
//!   only on miss, inserts into O(1) MRU position (evicting LRU in O(1) when full), stamps the
//!   tile KV, and records exact bidirectional 1-hop molecule bonds on single-wall crossings.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::process::Command;

use crate::error::LookupError;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, BigRat, BigUInt, Rat};

pub const MOLECULE_SCHEMA_V1: &str = "graphula-lookup.molecule/v1";
pub const DEFAULT_MOLECULE_CAPACITY: usize = 256;

/// Canonical half-space comparator emitted by `graphula local-cell --json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomWallOp {
    Eq,
    Lt,
    Le,
}

impl AtomWallOp {
    pub fn parse(s: &str) -> Result<Self, LookupError> {
        match s {
            "==" => Ok(AtomWallOp::Eq),
            "<" => Ok(AtomWallOp::Lt),
            "<=" => Ok(AtomWallOp::Le),
            other => Err(LookupError(format!(
                "unsupported half-space op '{}'",
                other
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AtomWallOp::Eq => "==",
            AtomWallOp::Lt => "<",
            AtomWallOp::Le => "<=",
        }
    }

    fn satisfies_ord(self, ord: std::cmp::Ordering) -> bool {
        match self {
            AtomWallOp::Eq => ord == std::cmp::Ordering::Equal,
            AtomWallOp::Lt => ord == std::cmp::Ordering::Less,
            AtomWallOp::Le => ord != std::cmp::Ordering::Greater,
        }
    }
}

/// One exact half-space wall `sum(coeff_j * x[axis_idx_j]) <op> rhs` belonging to a cached atom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomWall {
    pub id: usize,
    pub formula: String,
    /// Sparse `(axis_index_in_active_axes, exact_slope)` pairs.
    pub terms: Vec<(usize, Rat)>,
    pub op: AtomWallOp,
    pub rhs: Rat,
    pub is_param_bound: bool,
}

impl AtomWall {
    /// Exact rational half-space membership test with `BigRat` fallback on `i128` overflow.
    pub fn contains(&self, coords: &[Rat]) -> Result<bool, LookupError> {
        match self.eval_lhs_rat(coords) {
            Ok(lhs) => Ok(self.op.satisfies_ord(lhs.cmp(&self.rhs))),
            Err(_) => {
                let mut acc = BigRat::from_rat(Rat::ZERO);
                for &(idx, coeff) in &self.terms {
                    let v = coords
                        .get(idx)
                        .copied()
                        .ok_or_else(|| LookupError(format!("axis index {} out of bounds", idx)))?;
                    let term = BigRat::from_rat(coeff).mul_br(&BigRat::from_rat(v));
                    acc = acc.add_br(&term);
                }
                let rhs = BigRat::from_rat(self.rhs);
                Ok(self.op.satisfies_ord(acc.cmp_br(&rhs)))
            }
        }
    }

    /// Exact interval-arithmetic check: returns `true` iff EVERY point `x` in the closed tile
    /// box `x_j in [tile[j] * width, (tile[j] + 1) * width]` satisfies this wall.
    ///
    /// Runs in O(nnz) exact rational operations with zero corner enumeration.
    pub fn contains_entire_tile(&self, tile: &[i128], width: Rat) -> Result<bool, LookupError> {
        if self.op == AtomWallOp::Eq {
            // An equality hyperplane has zero d-D volume and never contains a full width > 0 tile.
            return Ok(false);
        }
        match self.eval_tile_max_rat(tile, width) {
            Ok(max_lhs) => Ok(self.op.satisfies_ord(max_lhs.cmp(&self.rhs))),
            Err(_) => {
                let w_big = BigRat::from_rat(width);
                let mut acc = BigRat::from_rat(Rat::ZERO);
                for &(idx, coeff) in &self.terms {
                    let q = tile.get(idx).copied().ok_or_else(|| {
                        LookupError(format!("axis index {} out of bounds in tile check", idx))
                    })?;
                    let endpoint = if coeff.num > 0 {
                        BigRat::from_rat(Rat::from_int(q)).add_br(&BigRat::from_rat(Rat::ONE))
                    } else {
                        BigRat::from_rat(Rat::from_int(q))
                    };
                    let coord = endpoint.mul_br(&w_big);
                    acc = acc.add_br(&BigRat::from_rat(coeff).mul_br(&coord));
                }
                let rhs = BigRat::from_rat(self.rhs);
                Ok(self.op.satisfies_ord(acc.cmp_br(&rhs)))
            }
        }
    }

    fn eval_tile_max_rat(&self, tile: &[i128], width: Rat) -> Result<Rat, LookupError> {
        let mut acc = Rat::ZERO;
        for &(idx, coeff) in &self.terms {
            let q = tile
                .get(idx)
                .copied()
                .ok_or_else(|| LookupError(format!("axis index {} out of bounds", idx)))?;
            let ep = if coeff.num > 0 {
                q.checked_add(1)
                    .ok_or_else(|| LookupError("tile endpoint overflow".to_string()))?
            } else {
                q
            };
            let coord = Rat::from_int(ep).checked_mul(width)?;
            acc = acc.checked_add(coeff.checked_mul(coord)?)?;
        }
        Ok(acc)
    }

    fn eval_lhs_rat(&self, coords: &[Rat]) -> Result<Rat, LookupError> {
        let mut acc = Rat::ZERO;
        for &(idx, coeff) in &self.terms {
            let v = coords
                .get(idx)
                .copied()
                .ok_or_else(|| LookupError(format!("axis index {} out of bounds", idx)))?;
            acc = acc.checked_add(coeff.checked_mul(v)?)?;
        }
        Ok(acc)
    }
}

/// Exact mathematical floor `floor(x / width)` for `width > 0`.
pub fn floor_div_rat(x: Rat, width: Rat) -> Result<i128, LookupError> {
    if width.num <= 0 {
        return Err(LookupError(
            "tile width must be strictly positive".to_string(),
        ));
    }
    if let (Some(num), Some(den)) = (x.num.checked_mul(width.den), x.den.checked_mul(width.num)) {
        return Ok(num.div_euclid(den));
    }
    // Exact BigUInt fallback on i128 intermediate overflow.
    let num_mag =
        BigUInt::from_u128(x.num.unsigned_abs()).mul_big(&BigUInt::from_u128(width.den as u128));
    let den_mag = BigUInt::from_u128(x.den as u128).mul_big(&BigUInt::from_u128(width.num as u128));
    let (q_mag, r_mag) = num_mag.div_rem(&den_mag)?;
    let q_u128 = q_mag
        .to_u128()
        .ok_or_else(|| LookupError("tile coordinate overflows i128".to_string()))?;
    if x.num >= 0 {
        i128::try_from(q_u128)
            .map_err(|_| LookupError("tile coordinate overflows i128".to_string()))
    } else if r_mag.is_zero() {
        let pos = i128::try_from(q_u128)
            .map_err(|_| LookupError("tile coordinate overflows i128".to_string()))?;
        pos.checked_neg()
            .ok_or_else(|| LookupError("tile coordinate overflows i128".to_string()))
    } else {
        let plus1 = q_u128
            .checked_add(1)
            .ok_or_else(|| LookupError("tile coordinate overflows i128".to_string()))?;
        let pos = i128::try_from(plus1)
            .map_err(|_| LookupError("tile coordinate overflows i128".to_string()))?;
        pos.checked_neg()
            .ok_or_else(|| LookupError("tile coordinate overflows i128".to_string()))
    }
}

/// Exact output formula carried by a cached atom across its entire cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtomOutputFormula {
    Num {
        constant: Rat,
        terms: Vec<(usize, Rat)>,
        formula: String,
    },
    Sym(String),
    Set(Vec<String>),
    Unresolved(String),
    OutsideScope(String),
}

/// Exact concrete output value evaluated at a query point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtomScalarOutcome {
    Num(String),
    Sym(String),
    Set(Vec<String>),
    Unresolved(String),
    OutsideScope(String),
}

impl AtomScalarOutcome {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        match self {
            AtomScalarOutcome::Num(s) => {
                m.insert(
                    "status".to_string(),
                    JsonValue::Str("determined".to_string()),
                );
                m.insert("type".to_string(), JsonValue::Str("num".to_string()));
                m.insert("value".to_string(), JsonValue::Str(s.clone()));
            }
            AtomScalarOutcome::Sym(s) => {
                m.insert(
                    "status".to_string(),
                    JsonValue::Str("determined".to_string()),
                );
                m.insert("type".to_string(), JsonValue::Str("sym".to_string()));
                m.insert("value".to_string(), JsonValue::Str(s.clone()));
            }
            AtomScalarOutcome::Set(items) => {
                m.insert(
                    "status".to_string(),
                    JsonValue::Str("determined".to_string()),
                );
                m.insert("type".to_string(), JsonValue::Str("set".to_string()));
                m.insert(
                    "value".to_string(),
                    JsonValue::Array(items.iter().cloned().map(JsonValue::Str).collect()),
                );
            }
            AtomScalarOutcome::Unresolved(missing) => {
                m.insert(
                    "status".to_string(),
                    JsonValue::Str("unresolved".to_string()),
                );
                m.insert("missing".to_string(), JsonValue::Str(missing.clone()));
            }
            AtomScalarOutcome::OutsideScope(boundary) => {
                m.insert(
                    "status".to_string(),
                    JsonValue::Str("outsideScope".to_string()),
                );
                m.insert("boundary".to_string(), JsonValue::Str(boundary.clone()));
            }
        }
        JsonValue::Object(m)
    }
}

impl AtomOutputFormula {
    pub fn eval_at(&self, coords: &[Rat]) -> Result<AtomScalarOutcome, LookupError> {
        match self {
            AtomOutputFormula::Num {
                constant, terms, ..
            } => {
                let mut rat_ok = Ok(*constant);
                for &(idx, coeff) in terms {
                    let v = coords
                        .get(idx)
                        .copied()
                        .ok_or_else(|| LookupError(format!("axis index {} out of bounds", idx)))?;
                    rat_ok = rat_ok.and_then(|acc| acc.checked_add(coeff.checked_mul(v)?));
                    if rat_ok.is_err() {
                        break;
                    }
                }
                match rat_ok {
                    Ok(r) => Ok(AtomScalarOutcome::Num(rat_to_string(r))),
                    Err(_) => {
                        let mut acc = BigRat::from_rat(*constant);
                        for &(idx, coeff) in terms {
                            let v = coords.get(idx).copied().ok_or_else(|| {
                                LookupError(format!("axis index {} out of bounds", idx))
                            })?;
                            acc = acc.add_br(&BigRat::from_rat(coeff).mul_br(&BigRat::from_rat(v)));
                        }
                        let r = acc.to_rat()?;
                        Ok(AtomScalarOutcome::Num(rat_to_string(r)))
                    }
                }
            }
            AtomOutputFormula::Sym(s) => Ok(AtomScalarOutcome::Sym(s.clone())),
            AtomOutputFormula::Set(items) => Ok(AtomScalarOutcome::Set(items.clone())),
            AtomOutputFormula::Unresolved(m) => Ok(AtomScalarOutcome::Unresolved(m.clone())),
            AtomOutputFormula::OutsideScope(b) => Ok(AtomScalarOutcome::OutsideScope(b.clone())),
        }
    }
}

/// Canonical context signature isolating atoms that share fixed params and circumstances.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MoleculeContextKey {
    pub graph_id: String,
    pub active_axes: Vec<String>,
    pub fixed_params: BTreeMap<String, Option<String>>,
    pub circumstances_json: String,
    pub output_names: Vec<String>,
}

/// One cached local-cell atom parsed from `graphula local-cell --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCellAtom {
    pub graph_id: String,
    pub cell_id: String,
    pub active_axes: Vec<String>,
    pub fixed_params: BTreeMap<String, Option<String>>,
    pub circumstances: BTreeMap<String, JsonValue>,
    pub defaulted: BTreeSet<String>,
    pub include_param_bounds: bool,
    pub core_center: Vec<Rat>,
    pub core_radius: Option<Rat>,
    pub core_closed: bool,
    pub on_boundary: bool,
    pub walls: Vec<AtomWall>,
    pub outputs: BTreeMap<String, AtomOutputFormula>,
    pub active_branches: Vec<String>,
    pub citations: Vec<String>,
    /// Compact UTF-8 JSON retained only when cache persistence (`--cache-out`) is enabled.
    pub raw_json: Option<String>,
}

impl LocalCellAtom {
    /// Parses a `graphula local-cell --json` payload (`schema: "graphula/v1"`, `kind: "local_cell"`),
    /// retaining its compact JSON string for snapshot persistence.
    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        Self::from_json_str_with_raw(raw, true)
    }

    /// Parses a `graphula local-cell --json` payload, optionally dropping `raw_json` to cut
    /// per-atom RAM by ~10x when snapshot persistence is not required.
    pub fn from_json_str_with_raw(raw: &str, retain_raw: bool) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        let mut atom = Self::from_json_value(&val, false)?;
        if retain_raw {
            atom.raw_json = Some(raw.trim().to_string());
        }
        Ok(atom)
    }

    pub fn from_json_value(val: &JsonValue, retain_raw: bool) -> Result<Self, LookupError> {
        let obj = val.as_obj()?;
        let schema = obj
            .get("schema")
            .ok_or_else(|| LookupError("local_cell JSON missing 'schema'".to_string()))?
            .as_str()?;
        if schema != "graphula/v1" {
            return Err(LookupError(format!(
                "unsupported local_cell schema '{}' (expected 'graphula/v1')",
                schema
            )));
        }
        let kind = obj
            .get("kind")
            .ok_or_else(|| LookupError("local_cell JSON missing 'kind'".to_string()))?
            .as_str()?;
        if kind != "local_cell" {
            return Err(LookupError(format!(
                "unsupported local_cell kind '{}' (expected 'local_cell')",
                kind
            )));
        }

        let graph_id = obj
            .get("graph_id")
            .ok_or_else(|| LookupError("local_cell JSON missing 'graph_id'".to_string()))?
            .as_str()?
            .to_string();
        let cell_id = obj
            .get("cell_id")
            .ok_or_else(|| LookupError("local_cell JSON missing 'cell_id'".to_string()))?
            .as_str()?
            .to_string();

        let axes_arr = obj
            .get("active_axes")
            .ok_or_else(|| LookupError("local_cell JSON missing 'active_axes'".to_string()))?
            .as_arr()?;
        let mut active_axes = Vec::with_capacity(axes_arr.len());
        let mut axis_index = BTreeMap::new();
        for (idx, a) in axes_arr.iter().enumerate() {
            let name = a.as_str()?.to_string();
            if axis_index.insert(name.clone(), idx).is_some() {
                return Err(LookupError(format!(
                    "duplicate active axis '{}' in local_cell JSON",
                    name
                )));
            }
            active_axes.push(name);
        }
        if active_axes.is_empty() {
            return Err(LookupError(
                "local_cell JSON must declare at least one active axis".to_string(),
            ));
        }

        let include_param_bounds = match obj.get("include_param_bounds") {
            Some(JsonValue::Bool(b)) => *b,
            _ => true,
        };

        let mut fixed_params = BTreeMap::new();
        if let Some(fp_val) = obj.get("fixed_params") {
            for (k, v) in fp_val.as_obj()? {
                match v {
                    JsonValue::Null => {
                        fixed_params.insert(k.clone(), None);
                    }
                    other => {
                        let r = other.as_exact_rat()?;
                        fixed_params.insert(k.clone(), Some(rat_to_string(r)));
                    }
                }
            }
        }

        let mut circumstances = BTreeMap::new();
        if let Some(c_val) = obj.get("circumstances") {
            for (k, v) in c_val.as_obj()? {
                circumstances.insert(k.clone(), v.clone());
            }
        }

        let mut defaulted = BTreeSet::new();
        if let Some(d_val) = obj.get("defaulted") {
            for item in d_val.as_arr()? {
                defaulted.insert(item.as_str()?.to_string());
            }
        }

        let sc = obj
            .get("solid_core")
            .ok_or_else(|| LookupError("local_cell JSON missing 'solid_core'".to_string()))?
            .as_obj()?;
        let center_obj = sc
            .get("center")
            .ok_or_else(|| LookupError("solid_core missing 'center'".to_string()))?
            .as_obj()?;
        let mut core_center = Vec::with_capacity(active_axes.len());
        for axis in &active_axes {
            let coord = center_obj
                .get(axis)
                .ok_or_else(|| LookupError(format!("solid_core.center missing axis '{}'", axis)))?
                .as_exact_rat()?;
            core_center.push(coord);
        }
        let core_radius = match sc.get("linf_radius") {
            Some(JsonValue::Null) | None => None,
            Some(v) => Some(v.as_exact_rat()?),
        };
        let core_closed = match sc.get("closed") {
            Some(JsonValue::Bool(b)) => *b,
            _ => {
                return Err(LookupError(
                    "solid_core missing boolean 'closed'".to_string(),
                ))
            }
        };
        let on_boundary = match sc.get("on_boundary") {
            Some(JsonValue::Bool(b)) => *b,
            _ => false,
        };

        let walls_arr = obj
            .get("walls")
            .ok_or_else(|| LookupError("local_cell JSON missing 'walls'".to_string()))?
            .as_arr()?;
        let mut walls = Vec::with_capacity(walls_arr.len());
        for wv in walls_arr {
            let wo = wv.as_obj()?;
            let id = usize::try_from(
                wo.get("id")
                    .ok_or_else(|| LookupError("wall missing 'id'".to_string()))?
                    .as_i128()?,
            )
            .map_err(|_| LookupError("negative wall id".to_string()))?;
            let formula = wo
                .get("formula")
                .and_then(|v| v.as_str().ok())
                .unwrap_or("")
                .to_string();
            let op = AtomWallOp::parse(
                wo.get("op")
                    .ok_or_else(|| LookupError("wall missing 'op'".to_string()))?
                    .as_str()?,
            )?;
            let rhs = wo
                .get("rhs")
                .ok_or_else(|| LookupError("wall missing 'rhs'".to_string()))?
                .as_exact_rat()?;
            let is_param_bound = match wo.get("is_param_bound") {
                Some(JsonValue::Bool(b)) => *b,
                _ => false,
            };
            let coeffs_obj = wo
                .get("coeffs")
                .ok_or_else(|| LookupError("wall missing 'coeffs'".to_string()))?
                .as_obj()?;
            let mut terms = Vec::with_capacity(coeffs_obj.len());
            for (k, cv) in coeffs_obj {
                let &idx = axis_index.get(k).ok_or_else(|| {
                    LookupError(format!(
                        "wall {} references unknown active axis '{}'",
                        id, k
                    ))
                })?;
                let c = cv.as_exact_rat()?;
                if !c.is_zero() {
                    terms.push((idx, c));
                }
            }
            walls.push(AtomWall {
                id,
                formula,
                terms,
                op,
                rhs,
                is_param_bound,
            });
        }

        let outputs_obj = obj
            .get("outputs")
            .ok_or_else(|| LookupError("local_cell JSON missing 'outputs'".to_string()))?
            .as_obj()?;
        let mut outputs = BTreeMap::new();
        for (oid, ov) in outputs_obj {
            let om = ov.as_obj()?;
            let fm = om
                .get("formula")
                .ok_or_else(|| LookupError(format!("output '{}' missing 'formula'", oid)))?
                .as_obj()?;
            let status = fm
                .get("status")
                .ok_or_else(|| LookupError(format!("output '{}' formula missing 'status'", oid)))?
                .as_str()?;
            let parsed = match status {
                "determined" => {
                    let ty = fm
                        .get("type")
                        .ok_or_else(|| {
                            LookupError(format!("output '{}' formula missing 'type'", oid))
                        })?
                        .as_str()?;
                    match ty {
                        "num" => {
                            let constant = fm
                                .get("constant")
                                .ok_or_else(|| {
                                    LookupError(format!("num output '{}' missing 'constant'", oid))
                                })?
                                .as_exact_rat()?;
                            let coeffs_obj = fm
                                .get("coeffs")
                                .ok_or_else(|| {
                                    LookupError(format!("num output '{}' missing 'coeffs'", oid))
                                })?
                                .as_obj()?;
                            let mut terms = Vec::with_capacity(coeffs_obj.len());
                            for (k, cv) in coeffs_obj {
                                let &idx = axis_index.get(k).ok_or_else(|| {
                                    LookupError(format!(
                                        "output '{}' formula references unknown axis '{}'",
                                        oid, k
                                    ))
                                })?;
                                let c = cv.as_exact_rat()?;
                                if !c.is_zero() {
                                    terms.push((idx, c));
                                }
                            }
                            let formula_str = fm
                                .get("formula")
                                .and_then(|v| v.as_str().ok())
                                .unwrap_or("")
                                .to_string();
                            AtomOutputFormula::Num {
                                constant,
                                terms,
                                formula: formula_str,
                            }
                        }
                        "sym" => AtomOutputFormula::Sym(
                            fm.get("value")
                                .ok_or_else(|| {
                                    LookupError(format!("sym output '{}' missing 'value'", oid))
                                })?
                                .as_str()?
                                .to_string(),
                        ),
                        "set" => {
                            let arr = fm
                                .get("value")
                                .ok_or_else(|| {
                                    LookupError(format!("set output '{}' missing 'value'", oid))
                                })?
                                .as_arr()?;
                            let mut items = Vec::with_capacity(arr.len());
                            for it in arr {
                                items.push(it.as_str()?.to_string());
                            }
                            AtomOutputFormula::Set(items)
                        }
                        other => {
                            return Err(LookupError(format!(
                                "unsupported output formula type '{}'",
                                other
                            )))
                        }
                    }
                }
                "unresolved" => AtomOutputFormula::Unresolved(
                    fm.get("missing")
                        .and_then(|v| v.as_str().ok())
                        .unwrap_or("")
                        .to_string(),
                ),
                "outsideScope" => AtomOutputFormula::OutsideScope(
                    fm.get("boundary")
                        .and_then(|v| v.as_str().ok())
                        .unwrap_or("")
                        .to_string(),
                ),
                other => {
                    return Err(LookupError(format!(
                        "unsupported output formula status '{}'",
                        other
                    )))
                }
            };
            outputs.insert(oid.clone(), parsed);
        }

        let active_branches = match obj.get("active_branches") {
            Some(v) => v
                .as_arr()?
                .iter()
                .map(|x| Ok(x.as_str()?.to_string()))
                .collect::<Result<Vec<_>, LookupError>>()?,
            None => Vec::new(),
        };
        let citations = match obj.get("citations") {
            Some(v) => v
                .as_arr()?
                .iter()
                .map(|x| Ok(x.as_str()?.to_string()))
                .collect::<Result<Vec<_>, LookupError>>()?,
            None => Vec::new(),
        };

        Ok(Self {
            graph_id,
            cell_id,
            active_axes,
            fixed_params,
            circumstances,
            defaulted,
            include_param_bounds,
            core_center,
            core_radius,
            core_closed,
            on_boundary,
            walls,
            outputs,
            active_branches,
            citations,
            raw_json: if retain_raw {
                Some(val.to_json_string())
            } else {
                None
            },
        })
    }

    pub fn context_key(&self) -> MoleculeContextKey {
        let circ_json = JsonValue::Object(self.circumstances.clone()).to_json_string();
        MoleculeContextKey {
            graph_id: self.graph_id.clone(),
            active_axes: self.active_axes.clone(),
            fixed_params: self.fixed_params.clone(),
            circumstances_json: circ_json,
            output_names: self.outputs.keys().cloned().collect(),
        }
    }

    /// Extracts ordered coordinate vector matching `self.active_axes`.
    pub fn pack_coords(&self, point: &BTreeMap<String, Rat>) -> Result<Vec<Rat>, LookupError> {
        let mut coords = Vec::with_capacity(self.active_axes.len());
        for axis in &self.active_axes {
            let v = point.get(axis).copied().ok_or_else(|| {
                LookupError(format!(
                    "query missing coordinate for active axis '{}'",
                    axis
                ))
            })?;
            coords.push(v);
        }
        Ok(coords)
    }

    /// O(d) Russian-doll Solid Core check (zero dot products, exact rational).
    pub fn solid_core_contains(&self, coords: &[Rat]) -> Result<bool, LookupError> {
        if coords.len() != self.core_center.len() {
            return Err(LookupError(format!(
                "coordinate dimension mismatch: got {}, expected {}",
                coords.len(),
                self.core_center.len()
            )));
        }
        let Some(radius) = self.core_radius else {
            return Ok(true);
        };
        for (&x, &c) in coords.iter().zip(self.core_center.iter()) {
            let dist_ok =
                match x
                    .checked_sub(c)
                    .and_then(|d| if d.num < 0 { d.checked_neg() } else { Ok(d) })
                {
                    Ok(dist) => {
                        if self.core_closed {
                            dist <= radius
                        } else {
                            dist < radius
                        }
                    }
                    Err(_) => {
                        let mut diff = BigRat::from_rat(x).sub_br(&BigRat::from_rat(c));
                        diff.num.neg = false;
                        let r_big = BigRat::from_rat(radius);
                        let ord = diff.cmp_br(&r_big);
                        if self.core_closed {
                            ord != std::cmp::Ordering::Greater
                        } else {
                            ord == std::cmp::Ordering::Less
                        }
                    }
                };
            if !dist_ok {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// O(m * d) exact half-space polytope shell check.
    pub fn polytope_contains(&self, coords: &[Rat]) -> Result<bool, LookupError> {
        if coords.len() != self.active_axes.len() {
            return Err(LookupError(format!(
                "coordinate dimension mismatch: got {}, expected {}",
                coords.len(),
                self.active_axes.len()
            )));
        }
        for w in &self.walls {
            if !w.contains(coords)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// O(m * d) exact interval-arithmetic proof: returns `true` iff EVERY point in the tile
    /// `x_j in [tile[j] * width, (tile[j] + 1) * width)` satisfies every wall of this atom.
    pub fn tile_is_pure(&self, tile: &[i128], width: Rat) -> Result<bool, LookupError> {
        if tile.len() != self.active_axes.len() {
            return Err(LookupError(format!(
                "tile dimension mismatch: got {}, expected {}",
                tile.len(),
                self.active_axes.len()
            )));
        }
        for w in &self.walls {
            if !w.contains_entire_tile(tile, width)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Returns `Some((wall_id, wall_formula))` if `coords` violates **exactly one** wall of
    /// this atom (identifying an exact 1-hop molecule bond crossing).
    pub fn single_violated_wall(
        &self,
        coords: &[Rat],
    ) -> Result<Option<(usize, String)>, LookupError> {
        let mut violated: Option<(usize, String)> = None;
        for w in &self.walls {
            if !w.contains(coords)? {
                if violated.is_some() {
                    return Ok(None);
                }
                violated = Some((w.id, w.formula.clone()));
            }
        }
        Ok(violated)
    }

    /// Evaluates every cached output formula at `coords` without calling `graphula`.
    pub fn eval_outputs(
        &self,
        coords: &[Rat],
    ) -> Result<BTreeMap<String, AtomScalarOutcome>, LookupError> {
        let mut out = BTreeMap::new();
        for (oid, formula) in &self.outputs {
            out.insert(oid.clone(), formula.eval_at(coords)?);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Pluggable O(1) KV Tile Index (`MoleculeKvStore`)
// ---------------------------------------------------------------------------

/// Canonical byte-addressable key for an O(1) quantized tile in a KV backend.
///
/// Byte-encoded deterministically so any external KV store (in-memory hash map, LMDB,
/// RocksDB, or billion-key storage engine) can index it with zero geometric awareness.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey(pub Vec<u8>);

/// Value stored in `MoleculeKvStore` for a quantized spatial tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileBucket {
    /// Exact interval-certified pure tile: EVERY point hashing to this key lies strictly
    /// inside `cell_id` (zero wall checks needed on hit!).
    Pure { cell_id: String },
    /// Tile that straddles one or more policy walls: stores only the small set of local
    /// candidate `cell_id`s observed in this tile (O(1) in total cache size K).
    Straddling { candidates: Vec<String> },
}

/// Minimal pluggable KV backend trait for O(1) spatial tile lookup.
///
/// Implement this trait to back `MoleculeCache` with any external high-scale KV engine.
pub trait MoleculeKvStore {
    fn get(&self, key: &TileKey) -> Option<&TileBucket>;
    fn put(&mut self, key: TileKey, val: TileBucket);
    fn remove(&mut self, key: &TileKey);
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn clear(&mut self);
}

/// Zero-dependency in-memory `HashMap` implementation of `MoleculeKvStore`.
#[derive(Debug, Clone, Default)]
pub struct InMemoryTileKv {
    map: HashMap<TileKey, TileBucket>,
}

impl MoleculeKvStore for InMemoryTileKv {
    fn get(&self, key: &TileKey) -> Option<&TileBucket> {
        self.map.get(key)
    }

    fn put(&mut self, key: TileKey, val: TileBucket) {
        self.map.insert(key, val);
    }

    fn remove(&mut self, key: &TileKey) {
        self.map.remove(key);
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    fn clear(&mut self) {
        self.map.clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_tile_key(
    sorted_axes: &[String],
    eff_fixed: &BTreeMap<&str, Option<&str>>,
    eff_circs: &BTreeMap<&str, &JsonValue>,
    expected_outputs: &[String],
    include_param_bounds: bool,
    strict_missing: bool,
    tile_width: Rat,
    tile_coords: &[i128],
) -> TileKey {
    let mut buf = Vec::with_capacity(64 + tile_coords.len() * 16);
    let push_bytes = |b: &mut Vec<u8>, s: &[u8]| {
        b.extend_from_slice(&(s.len() as u32).to_be_bytes());
        b.extend_from_slice(s);
    };
    buf.push(if include_param_bounds { 1 } else { 0 });
    buf.push(if strict_missing { 1 } else { 0 });
    buf.extend_from_slice(&tile_width.num.to_be_bytes());
    buf.extend_from_slice(&tile_width.den.to_be_bytes());

    buf.extend_from_slice(&(sorted_axes.len() as u32).to_be_bytes());
    for a in sorted_axes {
        push_bytes(&mut buf, a.as_bytes());
    }
    buf.extend_from_slice(&(expected_outputs.len() as u32).to_be_bytes());
    for o in expected_outputs {
        push_bytes(&mut buf, o.as_bytes());
    }
    buf.extend_from_slice(&(eff_fixed.len() as u32).to_be_bytes());
    for (k, v) in eff_fixed {
        push_bytes(&mut buf, k.as_bytes());
        match v {
            Some(s) => {
                buf.push(1);
                let norm = Rat::parse(s)
                    .map(rat_to_string)
                    .unwrap_or_else(|_| (*s).to_string());
                push_bytes(&mut buf, norm.as_bytes());
            }
            None => buf.push(0),
        }
    }
    buf.extend_from_slice(&(eff_circs.len() as u32).to_be_bytes());
    for (k, v) in eff_circs {
        push_bytes(&mut buf, k.as_bytes());
        let s = v.to_json_string();
        push_bytes(&mut buf, s.as_bytes());
    }
    buf.extend_from_slice(&(tile_coords.len() as u32).to_be_bytes());
    for &q in tile_coords {
        buf.extend_from_slice(&q.to_be_bytes());
    }
    TileKey(buf)
}

/// Which cache tier resolved a molecule query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoleculeHitTier {
    /// Resolved in O(1) via exact interval-certified pure tile in `MoleculeKvStore` (zero wall checks!).
    PureTileKv,
    /// Resolved in O(d) via the atom's inscribed L-infinity solid core.
    SolidCore,
    /// Resolved in O(m * d) via the atom's exact half-space polytope shell.
    PolytopeShell,
    /// Cache miss: lazily extracted a fresh local-cell atom.
    Miss,
}

impl MoleculeHitTier {
    pub fn as_str(self) -> &'static str {
        match self {
            MoleculeHitTier::PureTileKv => "pure_tile_kv",
            MoleculeHitTier::SolidCore => "solid_core",
            MoleculeHitTier::PolytopeShell => "polytope_shell",
            MoleculeHitTier::Miss => "miss",
        }
    }
}

/// Discovered 1-hop molecule bond between two cached cells across one wall.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MoleculeBond {
    pub from_cell_id: String,
    pub wall_id: usize,
    pub wall_formula: String,
    pub to_cell_id: String,
}

/// Result of resolving one query point through the molecule cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoleculeQueryResult {
    pub id: String,
    pub cell_id: String,
    pub hit_tier: MoleculeHitTier,
    pub point: BTreeMap<String, String>,
    pub outputs: BTreeMap<String, AtomScalarOutcome>,
    pub active_branches: Vec<String>,
    pub citations: Vec<String>,
}

impl MoleculeQueryResult {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), JsonValue::Str(self.id.clone()));
        m.insert("cell_id".to_string(), JsonValue::Str(self.cell_id.clone()));
        m.insert(
            "hit_tier".to_string(),
            JsonValue::Str(self.hit_tier.as_str().to_string()),
        );
        m.insert(
            "point".to_string(),
            JsonValue::Object(
                self.point
                    .iter()
                    .map(|(k, v)| (k.clone(), JsonValue::Str(v.clone())))
                    .collect(),
            ),
        );
        m.insert(
            "outputs".to_string(),
            JsonValue::Object(
                self.outputs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_json()))
                    .collect(),
            ),
        );
        m.insert(
            "active_branches".to_string(),
            JsonValue::Array(
                self.active_branches
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        m.insert(
            "citations".to_string(),
            JsonValue::Array(self.citations.iter().cloned().map(JsonValue::Str).collect()),
        );
        JsonValue::Object(m)
    }
}

/// Cumulative cache performance & molecule topology counters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoleculeCacheStats {
    pub capacity: usize,
    pub cached_atoms: usize,
    pub tile_kv_entries: usize,
    pub tile_width: Option<String>,
    pub total_queries: usize,
    pub pure_tile_kv_hits: usize,
    pub solid_core_hits: usize,
    pub polytope_shell_hits: usize,
    pub cache_misses: usize,
    pub evictions: usize,
    pub discovered_bonds: usize,
}

impl MoleculeCacheStats {
    pub fn total_hits(&self) -> usize {
        self.pure_tile_kv_hits + self.solid_core_hits + self.polytope_shell_hits
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "capacity".to_string(),
            JsonValue::Int(self.capacity as i128),
        );
        m.insert(
            "cached_atoms".to_string(),
            JsonValue::Int(self.cached_atoms as i128),
        );
        m.insert(
            "tile_kv_entries".to_string(),
            JsonValue::Int(self.tile_kv_entries as i128),
        );
        m.insert(
            "tile_width".to_string(),
            match &self.tile_width {
                Some(w) => JsonValue::Str(w.clone()),
                None => JsonValue::Null,
            },
        );
        m.insert(
            "total_queries".to_string(),
            JsonValue::Int(self.total_queries as i128),
        );
        m.insert(
            "total_hits".to_string(),
            JsonValue::Int(self.total_hits() as i128),
        );
        m.insert(
            "pure_tile_kv_hits".to_string(),
            JsonValue::Int(self.pure_tile_kv_hits as i128),
        );
        m.insert(
            "solid_core_hits".to_string(),
            JsonValue::Int(self.solid_core_hits as i128),
        );
        m.insert(
            "polytope_shell_hits".to_string(),
            JsonValue::Int(self.polytope_shell_hits as i128),
        );
        m.insert(
            "cache_misses".to_string(),
            JsonValue::Int(self.cache_misses as i128),
        );
        m.insert(
            "evictions".to_string(),
            JsonValue::Int(self.evictions as i128),
        );
        m.insert(
            "discovered_bonds".to_string(),
            JsonValue::Int(self.discovered_bonds as i128),
        );
        let hit_rate = if self.total_queries == 0 {
            "0".to_string()
        } else {
            rat_to_string(
                Rat::new(self.total_hits() as i128, self.total_queries as i128)
                    .unwrap_or(Rat::ZERO),
            )
        };
        m.insert("hit_rate".to_string(), JsonValue::Str(hit_rate));
        JsonValue::Object(m)
    }
}

/// Query specification fed into `MoleculeCache::resolve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoleculeQuery {
    pub id: String,
    /// Active axis coordinate values (exact rationals).
    pub point: BTreeMap<String, Rat>,
    /// Optional per-query overrides for inactive/fixed params (`None` = explicitly missing).
    pub fixed_params: BTreeMap<String, Option<String>>,
    /// Optional per-query circumstance overrides (JSON string, array of strings, or null).
    pub circumstances: BTreeMap<String, JsonValue>,
}

/// Pluggable lazy atom extractor invoked strictly on cache miss.
pub trait CellExtractor {
    fn extract_atom(&mut self, query: &MoleculeQuery) -> Result<LocalCellAtom, LookupError>;
}

/// Process-boundary extractor invoking `graphula local-cell --compact --json` via `Command::new`.
#[derive(Debug, Clone)]
pub struct SubprocessCellExtractor {
    pub graphula_bin: String,
    pub graph_path: String,
    pub active_axes: Vec<String>,
    pub outputs: Vec<String>,
    pub base_params: BTreeMap<String, Option<String>>,
    pub base_circumstances: BTreeMap<String, JsonValue>,
    pub include_param_bounds: bool,
    pub strict_missing: bool,
    /// Retain compact raw JSON string inside extracted atoms (needed only for `--cache-out`).
    pub retain_raw_json: bool,
}

impl CellExtractor for SubprocessCellExtractor {
    fn extract_atom(&mut self, query: &MoleculeQuery) -> Result<LocalCellAtom, LookupError> {
        let mut cmd = Command::new(&self.graphula_bin);
        cmd.args(["local-cell", &self.graph_path]);
        if !self.active_axes.is_empty() {
            cmd.args(["--axes", &self.active_axes.join(",")]);
        }
        if !self.include_param_bounds {
            cmd.arg("--no-param-bounds");
        }
        if self.strict_missing {
            cmd.arg("--strict-missing");
        }
        for oid in &self.outputs {
            cmd.args(["--output", oid]);
        }

        let mut merged_params: BTreeMap<String, Option<String>> = self.base_params.clone();
        for (k, v) in &query.fixed_params {
            merged_params.insert(k.clone(), v.clone());
        }
        for (k, &v) in &query.point {
            merged_params.insert(k.clone(), Some(rat_to_string(v)));
        }
        for (k, v) in &merged_params {
            let val_str = v.as_deref().unwrap_or("missing");
            cmd.args(["--param", &format!("{}={}", k, val_str)]);
        }

        let mut merged_circs: BTreeMap<String, JsonValue> = self.base_circumstances.clone();
        for (k, v) in &query.circumstances {
            merged_circs.insert(k.clone(), v.clone());
        }
        for (k, v) in &merged_circs {
            cmd.args([
                "--circumstance-json",
                &format!("{}={}", k, v.to_json_string()),
            ]);
        }

        cmd.args(["--compact", "--json"]);

        let out = cmd.output().map_err(|e| {
            LookupError(format!(
                "failed to invoke '{}' local-cell: {}",
                self.graphula_bin, e
            ))
        })?;
        if !out.status.success() {
            return Err(LookupError(format!(
                "graphula local-cell failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let stdout_str = String::from_utf8(out.stdout)
            .map_err(|_| LookupError("graphula local-cell emitted non-UTF-8 output".to_string()))?;
        LocalCellAtom::from_json_str_with_raw(&stdout_str, self.retain_raw_json)
    }
}

// ---------------------------------------------------------------------------
// O(1) Arena Doubly-Linked-List LRU
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct LruSlot {
    cell_id: String,
    atom: LocalCellAtom,
    prev: Option<usize>,
    next: Option<usize>,
    occupied: bool,
}

/// Bounded O(1) LRU cache of exact multi-dimensional local-cell atoms with optional
/// pluggable O(1) KV tile index (`MoleculeKvStore`), Russian-doll solid-core fast paths,
/// and automatic 1-hop bond discovery.
#[derive(Debug, Clone)]
pub struct MoleculeCache<KV: MoleculeKvStore = InMemoryTileKv> {
    capacity: usize,
    slots: Vec<LruSlot>,
    free_slots: Vec<usize>,
    index: HashMap<String, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    live_count: usize,
    tile_width: Option<Rat>,
    max_tile_entries: usize,
    tile_kv: KV,
    bonds: BTreeSet<MoleculeBond>,
    last_cell_by_context: BTreeMap<MoleculeContextKey, String>,
    total_queries: usize,
    pure_tile_kv_hits: usize,
    solid_core_hits: usize,
    polytope_shell_hits: usize,
    cache_misses: usize,
    evictions: usize,
}

impl MoleculeCache<InMemoryTileKv> {
    pub fn new(capacity: usize) -> Result<Self, LookupError> {
        Self::with_kv(capacity, None, InMemoryTileKv::default())
    }

    pub fn with_tile_width(capacity: usize, tile_width: Rat) -> Result<Self, LookupError> {
        if tile_width.num <= 0 {
            return Err(LookupError(
                "tile_width must be strictly positive".to_string(),
            ));
        }
        Self::with_kv(capacity, Some(tile_width), InMemoryTileKv::default())
    }
}

impl<KV: MoleculeKvStore> MoleculeCache<KV> {
    pub fn with_kv(
        capacity: usize,
        tile_width: Option<Rat>,
        tile_kv: KV,
    ) -> Result<Self, LookupError> {
        if capacity == 0 {
            return Err(LookupError(
                "molecule cache capacity must be >= 1".to_string(),
            ));
        }
        if let Some(tw) = tile_width {
            if tw.num <= 0 {
                return Err(LookupError(
                    "tile_width must be strictly positive".to_string(),
                ));
            }
        }
        let max_tile_entries = capacity.saturating_mul(32).max(4096);
        Ok(Self {
            capacity,
            slots: Vec::with_capacity(capacity.min(1024)),
            free_slots: Vec::new(),
            index: HashMap::with_capacity(capacity.min(1024)),
            head: None,
            tail: None,
            live_count: 0,
            tile_width,
            max_tile_entries,
            tile_kv,
            bonds: BTreeSet::new(),
            last_cell_by_context: BTreeMap::new(),
            total_queries: 0,
            pure_tile_kv_hits: 0,
            solid_core_hits: 0,
            polytope_shell_hits: 0,
            cache_misses: 0,
            evictions: 0,
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.live_count
    }

    pub fn is_empty(&self) -> bool {
        self.live_count == 0
    }

    pub fn tile_width(&self) -> Option<Rat> {
        self.tile_width
    }

    pub fn kv_store(&self) -> &KV {
        &self.tile_kv
    }

    pub fn bonds(&self) -> Vec<MoleculeBond> {
        self.bonds.iter().cloned().collect()
    }

    pub fn stats(&self) -> MoleculeCacheStats {
        MoleculeCacheStats {
            capacity: self.capacity,
            cached_atoms: self.live_count,
            tile_kv_entries: self.tile_kv.len(),
            tile_width: self.tile_width.map(rat_to_string),
            total_queries: self.total_queries,
            pure_tile_kv_hits: self.pure_tile_kv_hits,
            solid_core_hits: self.solid_core_hits,
            polytope_shell_hits: self.polytope_shell_hits,
            cache_misses: self.cache_misses,
            evictions: self.evictions,
            discovered_bonds: self.bonds.len(),
        }
    }

    fn get_atom(&self, cell_id: &str) -> Option<&LocalCellAtom> {
        let &slot = self.index.get(cell_id)?;
        Some(&self.slots[slot].atom)
    }

    fn unlink_slot(&mut self, slot: usize) {
        let prev = self.slots[slot].prev;
        let next = self.slots[slot].next;
        match prev {
            Some(p) => self.slots[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.slots[n].prev = prev,
            None => self.tail = prev,
        }
        self.slots[slot].prev = None;
        self.slots[slot].next = None;
    }

    fn push_head(&mut self, slot: usize) {
        self.slots[slot].prev = None;
        self.slots[slot].next = self.head;
        match self.head {
            Some(old_head) => self.slots[old_head].prev = Some(slot),
            None => self.tail = Some(slot),
        }
        self.head = Some(slot);
    }

    /// True O(1) MRU promotion via doubly-linked arena pointers.
    fn promote_slot_mru(&mut self, slot: usize) {
        if self.head == Some(slot) {
            return;
        }
        self.unlink_slot(slot);
        self.push_head(slot);
    }

    fn promote_mru(&mut self, cell_id: &str) {
        if let Some(&slot) = self.index.get(cell_id) {
            self.promote_slot_mru(slot);
        }
    }

    /// True O(1) insert into MRU position, deduplicating by `cell_id` and evicting LRU in O(1).
    pub fn insert_atom(&mut self, atom: LocalCellAtom) {
        let cell_id = atom.cell_id.clone();
        if let Some(&slot) = self.index.get(&cell_id) {
            self.slots[slot].atom = atom;
            self.promote_slot_mru(slot);
            return;
        }
        if self.live_count >= self.capacity {
            if let Some(victim_slot) = self.tail {
                self.unlink_slot(victim_slot);
                let victim_id = self.slots[victim_slot].cell_id.clone();
                self.index.remove(&victim_id);
                self.slots[victim_slot].occupied = false;
                self.free_slots.push(victim_slot);
                self.live_count -= 1;
                self.evictions += 1;
            }
        }
        let slot = if let Some(reused) = self.free_slots.pop() {
            self.slots[reused] = LruSlot {
                cell_id: cell_id.clone(),
                atom,
                prev: None,
                next: None,
                occupied: true,
            };
            reused
        } else {
            let idx = self.slots.len();
            self.slots.push(LruSlot {
                cell_id: cell_id.clone(),
                atom,
                prev: None,
                next: None,
                occupied: true,
            });
            idx
        };
        self.push_head(slot);
        self.index.insert(cell_id, slot);
        self.live_count += 1;
    }

    fn iter_mru_slots(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.live_count);
        let mut cur = self.head;
        while let Some(s) = cur {
            out.push(s);
            cur = self.slots[s].next;
        }
        out
    }

    fn stamp_tile_kv(
        &mut self,
        tile_key: TileKey,
        tile_coords: &[i128],
        width: Rat,
        cell_id: &str,
    ) -> Result<(), LookupError> {
        if self.tile_kv.len() >= self.max_tile_entries && self.tile_kv.get(&tile_key).is_none() {
            self.tile_kv.clear();
        }
        let is_pure = match self.get_atom(cell_id) {
            Some(atom) => atom.tile_is_pure(tile_coords, width)?,
            None => false,
        };
        if is_pure {
            self.tile_kv.put(
                tile_key,
                TileBucket::Pure {
                    cell_id: cell_id.to_string(),
                },
            );
            return Ok(());
        }
        let mut candidates = match self.tile_kv.get(&tile_key) {
            Some(TileBucket::Straddling { candidates }) => candidates.clone(),
            Some(TileBucket::Pure { cell_id: existing }) => {
                if existing == cell_id {
                    return Ok(());
                }
                vec![existing.clone()]
            }
            None => Vec::new(),
        };
        // Prune evicted cell IDs lazily and cap per-tile candidate fan-out.
        candidates.retain(|cid| self.index.contains_key(cid));
        if !candidates.iter().any(|cid| cid == cell_id) {
            candidates.push(cell_id.to_string());
        }
        self.tile_kv
            .put(tile_key, TileBucket::Straddling { candidates });
        Ok(())
    }

    /// Computes `(tile_coords, tile_key)` when `self.tile_width` is active and `expected_axes`
    /// is non-empty (sorted deterministically).
    #[allow(clippy::too_many_arguments)]
    fn build_query_tile(
        &self,
        query: &MoleculeQuery,
        expected_axes: &[String],
        base_params: &BTreeMap<String, Option<String>>,
        base_circumstances: &BTreeMap<String, JsonValue>,
        expected_outputs: &[String],
        include_param_bounds: bool,
        strict_missing: bool,
    ) -> Result<Option<(Rat, Vec<i128>, TileKey)>, LookupError> {
        let Some(width) = self.tile_width else {
            return Ok(None);
        };
        let mut sorted_axes: Vec<String> = if !expected_axes.is_empty() {
            expected_axes.to_vec()
        } else {
            query.point.keys().cloned().collect()
        };
        sorted_axes.sort();
        sorted_axes.dedup();
        if sorted_axes.is_empty() {
            return Ok(None);
        }
        let mut tile_coords = Vec::with_capacity(sorted_axes.len());
        for a in &sorted_axes {
            let Some(&v) = query.point.get(a) else {
                return Ok(None);
            };
            tile_coords.push(floor_div_rat(v, width)?);
        }

        let active_set: BTreeSet<&str> = sorted_axes.iter().map(String::as_str).collect();
        let mut eff_fixed: BTreeMap<&str, Option<&str>> = BTreeMap::new();
        for (k, v) in base_params {
            if !active_set.contains(k.as_str()) {
                eff_fixed.insert(k.as_str(), v.as_deref());
            }
        }
        for (k, v) in &query.fixed_params {
            if !active_set.contains(k.as_str()) {
                eff_fixed.insert(k.as_str(), v.as_deref());
            }
        }
        let mut eff_circs: BTreeMap<&str, &JsonValue> = BTreeMap::new();
        for (k, v) in base_circumstances {
            eff_circs.insert(k.as_str(), v);
        }
        for (k, v) in &query.circumstances {
            eff_circs.insert(k.as_str(), v);
        }
        let mut sorted_outputs = expected_outputs.to_vec();
        sorted_outputs.sort();
        sorted_outputs.dedup();

        let key = encode_tile_key(
            &sorted_axes,
            &eff_fixed,
            &eff_circs,
            &sorted_outputs,
            include_param_bounds,
            strict_missing,
            width,
            &tile_coords,
        );
        Ok(Some((width, tile_coords, key)))
    }

    /// Attempts a pure-cache lookup.
    ///
    /// - When `tile_width` is configured: runs strictly **O(1) in cache size K** via
    ///   `MoleculeKvStore` (`PureTileKv` -> tile-scoped `Straddling` candidates -> single MRU
    ///   continuity check), NEVER scanning all K atoms.
    /// - When `tile_width` is `None`: scans MRU -> LRU testing `SolidCore` then `PolytopeShell`.
    #[allow(clippy::too_many_arguments)]
    pub fn lookup_cached(
        &mut self,
        query: &MoleculeQuery,
        expected_axes: &[String],
        base_params: &BTreeMap<String, Option<String>>,
        base_circumstances: &BTreeMap<String, JsonValue>,
        expected_outputs: &[String],
        include_param_bounds: bool,
        strict_missing: bool,
    ) -> Result<Option<MoleculeQueryResult>, LookupError> {
        let tile_info = self.build_query_tile(
            query,
            expected_axes,
            base_params,
            base_circumstances,
            expected_outputs,
            include_param_bounds,
            strict_missing,
        )?;

        let mut hit: Option<(String, MoleculeHitTier, Vec<Rat>, bool)> = None;

        if let Some((_width, ref _tile_coords, ref tile_key)) = tile_info {
            // Tier 0 & Tier 1: O(1) KV lookup (zero K-scan!).
            let bucket_opt = self.tile_kv.get(tile_key).cloned();
            match bucket_opt {
                Some(TileBucket::Pure { cell_id }) => {
                    if let Some(atom) = self.get_atom(&cell_id) {
                        if let Ok(coords) = atom.pack_coords(&query.point) {
                            hit = Some((cell_id, MoleculeHitTier::PureTileKv, coords, false));
                        }
                    }
                }
                Some(TileBucket::Straddling { candidates }) => {
                    for cid in candidates {
                        if let Some(atom) = self.get_atom(&cid) {
                            if let Ok(coords) = atom.pack_coords(&query.point) {
                                if atom.solid_core_contains(&coords)? {
                                    hit = Some((cid, MoleculeHitTier::SolidCore, coords, false));
                                    break;
                                }
                                if atom.polytope_contains(&coords)? {
                                    hit =
                                        Some((cid, MoleculeHitTier::PolytopeShell, coords, false));
                                    break;
                                }
                            }
                        }
                    }
                }
                None => {}
            }

            // Tier 2: O(1) MRU continuity check (handles smooth drift across tile seams
            // inside the same large cell, then stamps the newly visited tile into the KV!).
            if hit.is_none() {
                if let Some(head_slot) = self.head {
                    let atom = &self.slots[head_slot].atom;
                    if atom_matches_query_context(
                        atom,
                        query,
                        expected_axes,
                        base_params,
                        base_circumstances,
                        expected_outputs,
                        include_param_bounds,
                        strict_missing,
                    ) {
                        if let Ok(coords) = atom.pack_coords(&query.point) {
                            let cid = atom.cell_id.clone();
                            if atom.solid_core_contains(&coords)? {
                                hit = Some((cid, MoleculeHitTier::SolidCore, coords, true));
                            } else if atom.polytope_contains(&coords)? {
                                hit = Some((cid, MoleculeHitTier::PolytopeShell, coords, true));
                            }
                        }
                    }
                }
            }
        } else {
            // Legacy small-cache scan (MRU -> LRU).
            let mut cur = self.head;
            while let Some(slot) = cur {
                let atom = &self.slots[slot].atom;
                if atom_matches_query_context(
                    atom,
                    query,
                    expected_axes,
                    base_params,
                    base_circumstances,
                    expected_outputs,
                    include_param_bounds,
                    strict_missing,
                ) {
                    if let Ok(coords) = atom.pack_coords(&query.point) {
                        if atom.solid_core_contains(&coords)? {
                            hit = Some((
                                atom.cell_id.clone(),
                                MoleculeHitTier::SolidCore,
                                coords,
                                false,
                            ));
                            break;
                        }
                        if atom.polytope_contains(&coords)? {
                            hit = Some((
                                atom.cell_id.clone(),
                                MoleculeHitTier::PolytopeShell,
                                coords,
                                false,
                            ));
                            break;
                        }
                    }
                }
                cur = self.slots[slot].next;
            }
        }

        let Some((cell_id, tier, coords, need_tile_stamp)) = hit else {
            return Ok(None);
        };

        self.promote_mru(&cell_id);
        if need_tile_stamp {
            if let Some((width, tile_coords, tile_key)) = tile_info {
                self.stamp_tile_kv(tile_key, &tile_coords, width, &cell_id)?;
            }
        }

        let ctx_key = self.get_atom(&cell_id).expect("live atom").context_key();
        self.record_bond_if_adjacent(&ctx_key, &cell_id, &coords)?;
        self.last_cell_by_context.insert(ctx_key, cell_id.clone());

        let atom = self.get_atom(&cell_id).expect("live atom");
        let outputs = atom.eval_outputs(&coords)?;
        let point_map = atom
            .active_axes
            .iter()
            .zip(coords.iter())
            .map(|(a, &v)| (a.clone(), rat_to_string(v)))
            .collect();

        Ok(Some(MoleculeQueryResult {
            id: query.id.clone(),
            cell_id,
            hit_tier: tier,
            point: point_map,
            outputs,
            active_branches: atom.active_branches.clone(),
            citations: atom.citations.clone(),
        }))
    }

    fn record_bond_if_adjacent(
        &mut self,
        ctx_key: &MoleculeContextKey,
        new_cell_id: &str,
        coords: &[Rat],
    ) -> Result<(), LookupError> {
        let Some(prev_id) = self.last_cell_by_context.get(ctx_key) else {
            return Ok(());
        };
        if prev_id == new_cell_id {
            return Ok(());
        }
        let Some(prev_atom) = self.get_atom(prev_id) else {
            return Ok(());
        };
        if let Some((wall_id, wall_formula)) = prev_atom.single_violated_wall(coords)? {
            self.bonds.insert(MoleculeBond {
                from_cell_id: prev_id.clone(),
                wall_id,
                wall_formula,
                to_cell_id: new_cell_id.to_string(),
            });
        }
        Ok(())
    }

    /// Resolves `query` through the molecule cache, lazily invoking `extractor` strictly on miss.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve<E: CellExtractor>(
        &mut self,
        query: &MoleculeQuery,
        expected_axes: &[String],
        base_params: &BTreeMap<String, Option<String>>,
        base_circumstances: &BTreeMap<String, JsonValue>,
        expected_outputs: &[String],
        include_param_bounds: bool,
        strict_missing: bool,
        extractor: &mut E,
    ) -> Result<MoleculeQueryResult, LookupError> {
        self.total_queries += 1;
        if let Some(hit) = self.lookup_cached(
            query,
            expected_axes,
            base_params,
            base_circumstances,
            expected_outputs,
            include_param_bounds,
            strict_missing,
        )? {
            match hit.hit_tier {
                MoleculeHitTier::PureTileKv => self.pure_tile_kv_hits += 1,
                MoleculeHitTier::SolidCore => self.solid_core_hits += 1,
                MoleculeHitTier::PolytopeShell => self.polytope_shell_hits += 1,
                MoleculeHitTier::Miss => {}
            }
            return Ok(hit);
        }

        // Cache miss -> lazily extract the exact local cell via process boundary.
        self.cache_misses += 1;
        let atom = extractor.extract_atom(query)?;
        let coords = atom.pack_coords(&query.point)?;
        let outputs = atom.eval_outputs(&coords)?;
        let cell_id = atom.cell_id.clone();
        let active_branches = atom.active_branches.clone();
        let citations = atom.citations.clone();
        let point_map = atom
            .active_axes
            .iter()
            .zip(coords.iter())
            .map(|(a, &v)| (a.clone(), rat_to_string(v)))
            .collect();
        let ctx_key = atom.context_key();

        let tile_info = self.build_query_tile(
            query,
            expected_axes,
            base_params,
            base_circumstances,
            expected_outputs,
            include_param_bounds,
            strict_missing,
        )?;

        self.record_bond_if_adjacent(&ctx_key, &cell_id, &coords)?;
        self.insert_atom(atom);
        if let Some((width, tile_coords, tile_key)) = tile_info {
            self.stamp_tile_kv(tile_key, &tile_coords, width, &cell_id)?;
        }
        self.last_cell_by_context.insert(ctx_key, cell_id.clone());

        Ok(MoleculeQueryResult {
            id: query.id.clone(),
            cell_id,
            hit_tier: MoleculeHitTier::Miss,
            point: point_map,
            outputs,
            active_branches,
            citations,
        })
    }

    /// Pre-stamps each cached atom's `core_center` tile into `tile_kv` when `tile_width` is active.
    ///
    /// Used after restoring a `--cache-in` snapshot so warm restarts with `--tile-width` hit
    /// `pure_tile_kv` immediately with zero redundant cold misses.
    pub fn prewarm_tile_kv(
        &mut self,
        expected_axes: &[String],
        base_params: &BTreeMap<String, Option<String>>,
        base_circumstances: &BTreeMap<String, JsonValue>,
        expected_outputs: &[String],
        include_param_bounds: bool,
        strict_missing: bool,
    ) -> Result<(), LookupError> {
        let Some(width) = self.tile_width else {
            return Ok(());
        };
        let empty_fixed: BTreeMap<String, Option<String>> = BTreeMap::new();
        let empty_circs: BTreeMap<String, JsonValue> = BTreeMap::new();
        let mru_slots = self.iter_mru_slots();
        let mut to_stamp: Vec<(TileKey, Vec<i128>, String)> = Vec::new();
        for slot in mru_slots {
            let atom = &self.slots[slot].atom;
            let point: BTreeMap<String, Rat> = atom
                .active_axes
                .iter()
                .zip(atom.core_center.iter())
                .map(|(a, &v)| (a.clone(), v))
                .collect();
            let probe = MoleculeQuery {
                id: String::new(),
                point,
                fixed_params: empty_fixed.clone(),
                circumstances: empty_circs.clone(),
            };
            if !atom_matches_query_context(
                atom,
                &probe,
                expected_axes,
                base_params,
                base_circumstances,
                expected_outputs,
                include_param_bounds,
                strict_missing,
            ) {
                continue;
            }
            if let Some((_w, tile_coords, tile_key)) = self.build_query_tile(
                &probe,
                expected_axes,
                base_params,
                base_circumstances,
                expected_outputs,
                include_param_bounds,
                strict_missing,
            )? {
                to_stamp.push((tile_key, tile_coords, atom.cell_id.clone()));
            }
        }
        for (tile_key, tile_coords, cell_id) in to_stamp {
            self.stamp_tile_kv(tile_key, &tile_coords, width, &cell_id)?;
        }
        Ok(())
    }

    /// Serializes cached atoms (in MRU order) and discovered bonds for warm-cache persistence.
    pub fn snapshot_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(MOLECULE_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("molecule_cache".to_string()),
        );
        m.insert("stats".to_string(), self.stats().to_json());
        let mut atoms_arr = Vec::with_capacity(self.live_count);
        for slot in self.iter_mru_slots() {
            if let Some(ref raw) = self.slots[slot].atom.raw_json {
                if let Ok(parsed) = parse_json(raw) {
                    atoms_arr.push(parsed);
                }
            }
        }
        m.insert("atoms".to_string(), JsonValue::Array(atoms_arr));
        let bonds_arr: Vec<JsonValue> = self
            .bonds
            .iter()
            .map(|b| {
                let mut bm = BTreeMap::new();
                bm.insert(
                    "from_cell_id".to_string(),
                    JsonValue::Str(b.from_cell_id.clone()),
                );
                bm.insert("wall_id".to_string(), JsonValue::Int(b.wall_id as i128));
                bm.insert(
                    "wall_formula".to_string(),
                    JsonValue::Str(b.wall_formula.clone()),
                );
                bm.insert(
                    "to_cell_id".to_string(),
                    JsonValue::Str(b.to_cell_id.clone()),
                );
                JsonValue::Object(bm)
            })
            .collect();
        m.insert("bonds".to_string(), JsonValue::Array(bonds_arr));
        JsonValue::Object(m)
    }

    /// Restores cached atoms & bonds from a `snapshot_json` document into a fresh cache.
    pub fn from_snapshot_str_with_options(
        raw: &str,
        capacity: usize,
        tile_width: Option<Rat>,
        retain_raw_json: bool,
        tile_kv: KV,
    ) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        let obj = val.as_obj()?;
        let schema = obj
            .get("schema")
            .ok_or_else(|| LookupError("molecule snapshot missing 'schema'".to_string()))?
            .as_str()?;
        if schema != MOLECULE_SCHEMA_V1 {
            return Err(LookupError(format!(
                "unsupported molecule snapshot schema '{}' (expected '{}')",
                schema, MOLECULE_SCHEMA_V1
            )));
        }
        let mut cache = Self::with_kv(capacity, tile_width, tile_kv)?;
        if let Some(atoms_val) = obj.get("atoms") {
            let arr = atoms_val.as_arr()?;
            for item in arr.iter().rev() {
                let atom = LocalCellAtom::from_json_value(item, retain_raw_json)?;
                cache.insert_atom(atom);
            }
            cache.evictions = 0;
        }
        if let Some(bonds_val) = obj.get("bonds") {
            for bv in bonds_val.as_arr()? {
                let bo = bv.as_obj()?;
                let from_cell_id = bo
                    .get("from_cell_id")
                    .ok_or_else(|| LookupError("bond missing 'from_cell_id'".to_string()))?
                    .as_str()?
                    .to_string();
                let wall_id = usize::try_from(
                    bo.get("wall_id")
                        .ok_or_else(|| LookupError("bond missing 'wall_id'".to_string()))?
                        .as_i128()?,
                )
                .map_err(|_| LookupError("negative wall_id in bond".to_string()))?;
                let wall_formula = bo
                    .get("wall_formula")
                    .and_then(|v| v.as_str().ok())
                    .unwrap_or("")
                    .to_string();
                let to_cell_id = bo
                    .get("to_cell_id")
                    .ok_or_else(|| LookupError("bond missing 'to_cell_id'".to_string()))?
                    .as_str()?
                    .to_string();
                cache.bonds.insert(MoleculeBond {
                    from_cell_id,
                    wall_id,
                    wall_formula,
                    to_cell_id,
                });
            }
        }
        Ok(cache)
    }
}

impl MoleculeCache<InMemoryTileKv> {
    pub fn from_snapshot_str(raw: &str, capacity: usize) -> Result<Self, LookupError> {
        Self::from_snapshot_str_with_options(raw, capacity, None, true, InMemoryTileKv::default())
    }
}

#[allow(clippy::too_many_arguments)]
fn atom_matches_query_context(
    atom: &LocalCellAtom,
    query: &MoleculeQuery,
    expected_axes: &[String],
    base_params: &BTreeMap<String, Option<String>>,
    base_circumstances: &BTreeMap<String, JsonValue>,
    expected_outputs: &[String],
    include_param_bounds: bool,
    strict_missing: bool,
) -> bool {
    if atom.include_param_bounds != include_param_bounds {
        return false;
    }
    if !expected_axes.is_empty() {
        let mut sorted_expected = expected_axes.to_vec();
        sorted_expected.sort();
        if atom.active_axes != sorted_expected {
            return false;
        }
    }
    if !expected_outputs.is_empty() {
        let expected_set: BTreeSet<&str> = expected_outputs.iter().map(String::as_str).collect();
        let atom_set: BTreeSet<&str> = atom.outputs.keys().map(String::as_str).collect();
        if atom_set != expected_set {
            return false;
        }
    }

    let active_set: BTreeSet<&str> = atom.active_axes.iter().map(String::as_str).collect();
    let mut eff_fixed: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for (k, v) in base_params {
        if !active_set.contains(k.as_str()) {
            eff_fixed.insert(k.as_str(), v.as_deref());
        }
    }
    for (k, v) in &query.fixed_params {
        if !active_set.contains(k.as_str()) {
            eff_fixed.insert(k.as_str(), v.as_deref());
        }
    }
    for (k, expected_val) in &eff_fixed {
        match atom.fixed_params.get(*k) {
            Some(actual) => {
                let norm_expected = match expected_val {
                    Some(s) => Rat::parse(s).ok().map(rat_to_string),
                    None => None,
                };
                if actual.as_deref() != norm_expected.as_deref() {
                    return false;
                }
            }
            None => return false,
        }
    }
    for (k, actual) in &atom.fixed_params {
        if !eff_fixed.contains_key(k.as_str()) {
            if strict_missing {
                if actual.is_some() {
                    return false;
                }
            } else if actual.is_some() && !atom.defaulted.contains(k) {
                return false;
            }
        }
    }

    let mut eff_circs: BTreeMap<&str, &JsonValue> = BTreeMap::new();
    for (k, v) in base_circumstances {
        eff_circs.insert(k.as_str(), v);
    }
    for (k, v) in &query.circumstances {
        eff_circs.insert(k.as_str(), v);
    }
    for (k, expected_val) in &eff_circs {
        match atom.circumstances.get(*k) {
            Some(actual) if actual == *expected_val => {}
            _ => return false,
        }
    }
    for (k, actual) in &atom.circumstances {
        if !eff_circs.contains_key(k.as_str()) {
            if strict_missing {
                if *actual != JsonValue::Null {
                    return false;
                }
            } else if *actual != JsonValue::Null && !atom.defaulted.contains(k) {
                return false;
            }
        }
    }

    true
}

/// Parses one JSONL line into a `MoleculeQuery` (for O(1)-memory streaming ingestion).
pub fn parse_molecule_query_line(
    line: &str,
    line_num: usize,
    active_set: &BTreeSet<&str>,
) -> Result<Option<MoleculeQuery>, LookupError> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = parse_json(trimmed).map_err(|e| LookupError(format!("line {}: {}", line_num, e)))?;
    let obj = val
        .as_obj()
        .map_err(|e| LookupError(format!("line {}: {}", line_num, e)))?;
    let id = match obj.get("id") {
        Some(v) => v
            .as_str()
            .map_err(|e| LookupError(format!("line {} id: {}", line_num, e)))?
            .to_string(),
        None => format!("q-{}", line_num),
    };

    let mut point = BTreeMap::new();
    let mut fixed_params = BTreeMap::new();

    if let Some(pt_val) = obj.get("point") {
        for (k, v) in pt_val.as_obj()? {
            let r = v
                .as_exact_rat()
                .map_err(|e| LookupError(format!("line {} point.{}: {}", line_num, k, e)))?;
            point.insert(k.clone(), r);
        }
    }
    if let Some(p_val) = obj.get("params") {
        for (k, v) in p_val.as_obj()? {
            if active_set.is_empty() || active_set.contains(k.as_str()) {
                let r = v
                    .as_exact_rat()
                    .map_err(|e| LookupError(format!("line {} params.{}: {}", line_num, k, e)))?;
                point.insert(k.clone(), r);
            } else {
                match v {
                    JsonValue::Null => {
                        fixed_params.insert(k.clone(), None);
                    }
                    other => {
                        let r = other.as_exact_rat().map_err(|e| {
                            LookupError(format!("line {} params.{}: {}", line_num, k, e))
                        })?;
                        fixed_params.insert(k.clone(), Some(rat_to_string(r)));
                    }
                }
            }
        }
    }
    if let Some(fp_val) = obj.get("fixed_params") {
        for (k, v) in fp_val.as_obj()? {
            match v {
                JsonValue::Null => {
                    fixed_params.insert(k.clone(), None);
                }
                other => {
                    let r = other.as_exact_rat().map_err(|e| {
                        LookupError(format!("line {} fixed_params.{}: {}", line_num, k, e))
                    })?;
                    fixed_params.insert(k.clone(), Some(rat_to_string(r)));
                }
            }
        }
    }
    if point.is_empty() {
        return Err(LookupError(format!(
            "line {}: query '{}' must specify at least one coordinate in 'point' or 'params'",
            line_num, id
        )));
    }

    let mut circumstances = BTreeMap::new();
    if let Some(c_val) = obj.get("circumstances") {
        for (k, v) in c_val.as_obj()? {
            circumstances.insert(k.clone(), v.clone());
        }
    }

    Ok(Some(MoleculeQuery {
        id,
        point,
        fixed_params,
        circumstances,
    }))
}

/// Parses a full JSONL string of multi-D molecule queries.
pub fn parse_molecule_queries_jsonl(
    raw: &str,
    active_axes: &[String],
) -> Result<Vec<MoleculeQuery>, LookupError> {
    let active_set: BTreeSet<&str> = active_axes.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for (line_idx, line) in raw.lines().enumerate() {
        if let Some(q) = parse_molecule_query_line(line, line_idx + 1, &active_set)? {
            out.push(q);
        }
    }
    Ok(out)
}

/// Serializes summary stats & discovered bonds (used by both `--json` and streaming `--jsonl`).
pub fn molecule_summary_json(
    graph_id: &str,
    active_axes: &[String],
    stats: &MoleculeCacheStats,
    bonds: &[MoleculeBond],
) -> JsonValue {
    let mut m = BTreeMap::new();
    m.insert(
        "schema".to_string(),
        JsonValue::Str(MOLECULE_SCHEMA_V1.to_string()),
    );
    m.insert(
        "kind".to_string(),
        JsonValue::Str("molecule_eval_summary".to_string()),
    );
    m.insert("graph_id".to_string(), JsonValue::Str(graph_id.to_string()));
    m.insert(
        "active_axes".to_string(),
        JsonValue::Array(active_axes.iter().cloned().map(JsonValue::Str).collect()),
    );
    m.insert("stats".to_string(), stats.to_json());
    m.insert(
        "bonds".to_string(),
        JsonValue::Array(
            bonds
                .iter()
                .map(|b| {
                    let mut bm = BTreeMap::new();
                    bm.insert(
                        "from_cell_id".to_string(),
                        JsonValue::Str(b.from_cell_id.clone()),
                    );
                    bm.insert("wall_id".to_string(), JsonValue::Int(b.wall_id as i128));
                    bm.insert(
                        "wall_formula".to_string(),
                        JsonValue::Str(b.wall_formula.clone()),
                    );
                    bm.insert(
                        "to_cell_id".to_string(),
                        JsonValue::Str(b.to_cell_id.clone()),
                    );
                    JsonValue::Object(bm)
                })
                .collect(),
        ),
    );
    JsonValue::Object(m)
}

/// Summary report emitted by batch evaluation over a molecule cache (`--json`).
#[derive(Debug, Clone)]
pub struct MoleculeEvalReport {
    pub graph_id: String,
    pub active_axes: Vec<String>,
    pub stats: MoleculeCacheStats,
    pub bonds: Vec<MoleculeBond>,
    pub items: Vec<MoleculeQueryResult>,
}

impl MoleculeEvalReport {
    pub fn to_json(&self) -> JsonValue {
        let mut obj =
            molecule_summary_json(&self.graph_id, &self.active_axes, &self.stats, &self.bonds);
        if let JsonValue::Object(ref mut m) = obj {
            m.insert(
                "kind".to_string(),
                JsonValue::Str("molecule_eval".to_string()),
            );
            m.insert(
                "items".to_string(),
                JsonValue::Array(
                    self.items
                        .iter()
                        .map(MoleculeQueryResult::to_json)
                        .collect(),
                ),
            );
        }
        obj
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_atom_review() -> LocalCellAtom {
        let raw = r#"{
            "schema": "graphula/v1",
            "kind": "local_cell",
            "graph_id": "multi-signal-scoring-v1-synthetic",
            "cell_id": "sha256:review-cell-001",
            "active_axes": ["alert_threshold", "weight_a", "weight_b", "weight_c"],
            "dimension": 4,
            "point": {"alert_threshold": "50", "weight_a": "30", "weight_b": "25", "weight_c": "15"},
            "include_param_bounds": true,
            "fixed_params": {"signal_a": "80", "signal_b": "40", "signal_c": "20", "signal_d": "10"},
            "circumstances": {"record_scope": "active"},
            "defaulted": ["record_scope"],
            "outputs": {
                "verdict": {
                    "value": {"status": "determined", "type": "sym", "value": "review"},
                    "formula": {"status": "determined", "type": "sym", "value": "review"}
                },
                "weighted_score": {
                    "value": {"status": "determined", "type": "num", "value": "38"},
                    "formula": {
                        "status": "determined",
                        "type": "num",
                        "constant": "1",
                        "coeffs": {"weight_a": "4/5", "weight_b": "2/5", "weight_c": "1/5"},
                        "formula": "4/5*weight_a + 2/5*weight_b + 1/5*weight_c + 1"
                    }
                }
            },
            "active_branches": ["verdict:review_cut"],
            "citations": ["multisig.synth/v1#verdict"],
            "walls": [
                {
                    "id": 1,
                    "formula": "-alert_threshold + 4/5*weight_a + 2/5*weight_b + 1/5*weight_c < -1",
                    "coeffs": {"alert_threshold": "-1", "weight_a": "4/5", "weight_b": "2/5", "weight_c": "1/5"},
                    "op": "<",
                    "rhs": "-1",
                    "is_param_bound": false
                },
                {
                    "id": 3,
                    "formula": "3/5*alert_threshold - 4/5*weight_a - 2/5*weight_b - 1/5*weight_c <= 1",
                    "coeffs": {"alert_threshold": "3/5", "weight_a": "-4/5", "weight_b": "-2/5", "weight_c": "-1/5"},
                    "op": "<=",
                    "rhs": "1",
                    "is_param_bound": false
                }
            ],
            "solid_core": {
                "center": {"alert_threshold": "50", "weight_a": "30", "weight_b": "25", "weight_c": "15"},
                "linf_radius": "4",
                "closed": true,
                "on_boundary": false
            }
        }"#;
        LocalCellAtom::from_json_str(raw).unwrap()
    }

    fn synthetic_atom_clear() -> LocalCellAtom {
        let raw = r#"{
            "schema": "graphula/v1",
            "kind": "local_cell",
            "graph_id": "multi-signal-scoring-v1-synthetic",
            "cell_id": "sha256:clear-cell-002",
            "active_axes": ["alert_threshold", "weight_a", "weight_b", "weight_c"],
            "dimension": 4,
            "point": {"alert_threshold": "60", "weight_a": "20", "weight_b": "20", "weight_c": "10"},
            "include_param_bounds": true,
            "fixed_params": {"signal_a": "80", "signal_b": "40", "signal_c": "20", "signal_d": "10"},
            "circumstances": {"record_scope": "active"},
            "defaulted": ["record_scope"],
            "outputs": {
                "verdict": {
                    "value": {"status": "determined", "type": "sym", "value": "clear"},
                    "formula": {"status": "determined", "type": "sym", "value": "clear"}
                },
                "weighted_score": {
                    "value": {"status": "determined", "type": "num", "value": "27"},
                    "formula": {
                        "status": "determined",
                        "type": "num",
                        "constant": "1",
                        "coeffs": {"weight_a": "4/5", "weight_b": "2/5", "weight_c": "1/5"},
                        "formula": "4/5*weight_a + 2/5*weight_b + 1/5*weight_c + 1"
                    }
                }
            },
            "active_branches": ["verdict:default"],
            "citations": ["multisig.synth/v1#verdict"],
            "walls": [
                {
                    "id": 0,
                    "formula": "-3/5*alert_threshold + 4/5*weight_a + 2/5*weight_b + 1/5*weight_c < -1",
                    "coeffs": {"alert_threshold": "-3/5", "weight_a": "4/5", "weight_b": "2/5", "weight_c": "1/5"},
                    "op": "<",
                    "rhs": "-1",
                    "is_param_bound": false
                }
            ],
            "solid_core": {
                "center": {"alert_threshold": "60", "weight_a": "20", "weight_b": "20", "weight_c": "10"},
                "linf_radius": "9/2",
                "closed": false,
                "on_boundary": false
            }
        }"#;
        LocalCellAtom::from_json_str(raw).unwrap()
    }

    struct MockExtractor {
        calls: usize,
        review: LocalCellAtom,
        clear: LocalCellAtom,
    }

    impl CellExtractor for MockExtractor {
        fn extract_atom(&mut self, query: &MoleculeQuery) -> Result<LocalCellAtom, LookupError> {
            self.calls += 1;
            let coords = self.review.pack_coords(&query.point)?;
            if self.review.polytope_contains(&coords)? {
                Ok(self.review.clone())
            } else {
                Ok(self.clear.clone())
            }
        }
    }

    fn mk_q(id: &str, at: i128, wa: i128, wb: i128, wc: i128) -> MoleculeQuery {
        MoleculeQuery {
            id: id.to_string(),
            point: BTreeMap::from([
                ("alert_threshold".to_string(), Rat::from_int(at)),
                ("weight_a".to_string(), Rat::from_int(wa)),
                ("weight_b".to_string(), Rat::from_int(wb)),
                ("weight_c".to_string(), Rat::from_int(wc)),
            ]),
            fixed_params: BTreeMap::new(),
            circumstances: BTreeMap::new(),
        }
    }

    #[test]
    fn two_tier_russian_doll_hits_bond_discovery_and_lru_eviction() {
        let mut cache = MoleculeCache::new(2).unwrap();
        let mut ext = MockExtractor {
            calls: 0,
            review: synthetic_atom_review(),
            clear: synthetic_atom_clear(),
        };
        let axes = vec![
            "alert_threshold".to_string(),
            "weight_a".to_string(),
            "weight_b".to_string(),
            "weight_c".to_string(),
        ];
        let base_p = BTreeMap::from([
            ("signal_a".to_string(), Some("80".to_string())),
            ("signal_b".to_string(), Some("40".to_string())),
            ("signal_c".to_string(), Some("20".to_string())),
            ("signal_d".to_string(), Some("10".to_string())),
        ]);
        let base_c = BTreeMap::new();
        let outs = vec!["verdict".to_string(), "weighted_score".to_string()];

        let r1 = cache
            .resolve(
                &mk_q("q1", 50, 30, 25, 15),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r1.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(ext.calls, 1);

        let r2 = cache
            .resolve(
                &mk_q("q2", 53, 27, 22, 12),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r2.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 1);
        assert_eq!(
            r2.outputs["weighted_score"],
            AtomScalarOutcome::Num("169/5".to_string())
        );

        let r3 = cache
            .resolve(
                &mk_q("q3", 50, 30, 25, 25),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r3.hit_tier, MoleculeHitTier::PolytopeShell);
        assert_eq!(ext.calls, 1);

        let r4 = cache
            .resolve(
                &mk_q("q4", 55, 25, 20, 10),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r4.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(ext.calls, 2);
        assert_eq!(cache.bonds().len(), 1);

        let r5 = cache
            .resolve(
                &mk_q("q5", 50, 30, 25, 15),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r5.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 2);
        assert_eq!(cache.bonds().len(), 2);

        let snap = cache.snapshot_json().to_json_string();
        let mut reloaded = MoleculeCache::from_snapshot_str(&snap, 2).unwrap();
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.bonds().len(), 2);
        let r6 = reloaded
            .resolve(
                &mk_q("q6", 51, 29, 24, 14),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r6.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 2);

        let empty_p = BTreeMap::new();
        let miss_ctx = reloaded
            .lookup_cached(
                &mk_q("q7", 50, 30, 25, 15),
                &axes,
                &empty_p,
                &base_c,
                &outs,
                true,
                false,
            )
            .unwrap();
        assert!(miss_ctx.is_none());

        let mut tiny = MoleculeCache::new(1).unwrap();
        tiny.insert_atom(synthetic_atom_review());
        tiny.insert_atom(synthetic_atom_clear());
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny.stats().evictions, 1);
    }

    #[test]
    fn tile_kv_certifies_pure_tiles_and_guards_straddling_cliff_tiles() {
        let atom = synthetic_atom_review();
        let width = Rat::from_int(2);

        // Tile [50,52) x [30,32) x [24,26) x [14,16):
        // Worst-case wall #1: -50 + 0.8*32 + 0.4*26 + 0.2*16 = -50 + 25.6 + 10.4 + 3.2 = -10.8 < -1 (PURE!)
        // Worst-case wall #3: 0.6*52 - 0.8*30 - 0.4*24 - 0.2*14 = 31.2 - 24 - 9.6 - 2.8 = -5.2 <= 1 (PURE!)
        assert!(atom.tile_is_pure(&[25, 15, 12, 7], width).unwrap());

        // Tile [54,56) x [24,26) x [20,22) x [10,12) crosses review_cut wall #3 -> NOT pure!
        assert!(!atom.tile_is_pure(&[27, 12, 10, 5], width).unwrap());

        // Floor division on negative and fractional rationals.
        assert_eq!(
            floor_div_rat(Rat::new(-1, 2).unwrap(), Rat::from_int(2)).unwrap(),
            -1
        );
        assert_eq!(
            floor_div_rat(Rat::from_int(-4), Rat::from_int(2)).unwrap(),
            -2
        );
        assert_eq!(
            floor_div_rat(Rat::from_int(50), Rat::from_int(2)).unwrap(),
            25
        );

        // End-to-end O(1) PureTileKv hit with zero wall checks on second query in same tile!
        let mut cache = MoleculeCache::with_tile_width(64, width).unwrap();
        let mut ext = MockExtractor {
            calls: 0,
            review: atom,
            clear: synthetic_atom_clear(),
        };
        let axes = vec![
            "alert_threshold".to_string(),
            "weight_a".to_string(),
            "weight_b".to_string(),
            "weight_c".to_string(),
        ];
        let base_p = BTreeMap::from([
            ("signal_a".to_string(), Some("80".to_string())),
            ("signal_b".to_string(), Some("40".to_string())),
            ("signal_c".to_string(), Some("20".to_string())),
            ("signal_d".to_string(), Some("10".to_string())),
        ]);
        let base_c = BTreeMap::new();
        let outs = vec!["verdict".to_string(), "weighted_score".to_string()];

        // q1 cold miss -> stamps pure tile [25, 15, 12, 7] into KV.
        let r1 = cache
            .resolve(
                &mk_q("q1", 50, 30, 25, 15),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r1.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(cache.kv_store().len(), 1);

        // q2 at (51, 31, 24, 14) hashes to SAME pure tile [25, 15, 12, 7] -> O(1) PureTileKv hit!
        let r2 = cache
            .resolve(
                &mk_q("q2", 51, 31, 24, 14),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r2.hit_tier, MoleculeHitTier::PureTileKv);
        assert_eq!(ext.calls, 1);
        assert_eq!(cache.stats().pure_tile_kv_hits, 1);
        // Exact formula evaluation: 0.8*31 + 0.4*24 + 0.2*14 + 1 = 24.8 + 9.6 + 2.8 + 1 = 38.2 = 191/5
        assert_eq!(
            r2.outputs["weighted_score"],
            AtomScalarOutcome::Num("191/5".to_string())
        );

        // q3 drifts to adjacent tile [24, 15, 12, 7] (49, 30, 25, 15) inside MRU solid core:
        // hits MRU continuity in O(1) and stamps the new pure tile -> q4 hits PureTileKv!
        let r3 = cache
            .resolve(
                &mk_q("q3", 49, 30, 25, 15),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r3.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 1);
        assert_eq!(cache.kv_store().len(), 2);

        let r4 = cache
            .resolve(
                &mk_q("q4", 48, 31, 24, 14),
                &axes,
                &base_p,
                &base_c,
                &outs,
                true,
                false,
                &mut ext,
            )
            .unwrap();
        assert_eq!(r4.hit_tier, MoleculeHitTier::PureTileKv);
        assert_eq!(ext.calls, 1);
    }

    #[test]
    fn o1_tile_kv_hits_oldest_lru_atom_directly_among_thousands_of_cells() {
        // Populate 2,000 disjoint 1D cells [10*k, 10*k + 10) into a capacity-4096 cache
        // backed by TileKvIndex (width = 2). Querying the VERY OLDEST cell (k=0, at tail
        // of LRU behind 1,999 newer cells!) must hit PureTileKv directly in O(1)!
        let width = Rat::from_int(2);
        let mut cache = MoleculeCache::with_tile_width(4096, width).unwrap();
        let axes = vec!["x".to_string()];
        let base_p = BTreeMap::new();
        let base_c = BTreeMap::new();
        let outs = vec!["bucket".to_string()];

        struct BucketExtractor;
        impl CellExtractor for BucketExtractor {
            fn extract_atom(
                &mut self,
                query: &MoleculeQuery,
            ) -> Result<LocalCellAtom, LookupError> {
                let x = query.point["x"];
                let k = floor_div_rat(x, Rat::from_int(10))?;
                let lo = k * 10;
                let hi = lo + 10;
                let raw = format!(
                    r#"{{
                        "schema":"graphula/v1","kind":"local_cell","graph_id":"buckets-1d",
                        "cell_id":"sha256:bucket-{}","active_axes":["x"],"dimension":1,
                        "point":{{"x":"{}"}},"include_param_bounds":true,
                        "fixed_params":{{}},"circumstances":{{}},"defaulted":[],
                        "outputs":{{"bucket":{{"value":{{"status":"determined","type":"sym","value":"b{}"}},"formula":{{"status":"determined","type":"sym","value":"b{}"}}}}}},
                        "active_branches":[],"citations":[],
                        "walls":[
                            {{"id":0,"formula":"-x <= {}","coeffs":{{"x":"-1"}},"op":"<=","rhs":"{}","is_param_bound":false}},
                            {{"id":1,"formula":"x < {}","coeffs":{{"x":"1"}},"op":"<","rhs":"{}","is_param_bound":false}}
                        ],
                        "solid_core":{{"center":{{"x":"{}"}},"linf_radius":"1","closed":false,"on_boundary":false}}
                    }}"#,
                    k,
                    lo + 5,
                    k,
                    k,
                    -lo,
                    -lo,
                    hi,
                    hi,
                    lo + 5
                );
                LocalCellAtom::from_json_str_with_raw(&raw, false)
            }
        }

        let mut ext = BucketExtractor;
        for k in 0i128..2000 {
            let q = MoleculeQuery {
                id: format!("seed-{}", k),
                point: BTreeMap::from([("x".to_string(), Rat::from_int(k * 10 + 4))]),
                fixed_params: BTreeMap::new(),
                circumstances: BTreeMap::new(),
            };
            let res = cache
                .resolve(&q, &axes, &base_p, &base_c, &outs, true, false, &mut ext)
                .unwrap();
            assert_eq!(res.hit_tier, MoleculeHitTier::Miss);
        }
        assert_eq!(cache.len(), 2000);
        assert_eq!(cache.kv_store().len(), 2000);

        // Now hit the VERY OLDEST cell (k=0, tile [4, 6), query x = 5) -> O(1) PureTileKv!
        let q_oldest = MoleculeQuery {
            id: "hit-oldest".to_string(),
            point: BTreeMap::from([("x".to_string(), Rat::from_int(5))]),
            fixed_params: BTreeMap::new(),
            circumstances: BTreeMap::new(),
        };
        let hit = cache
            .resolve(
                &q_oldest, &axes, &base_p, &base_c, &outs, true, false, &mut ext,
            )
            .unwrap();
        assert_eq!(hit.hit_tier, MoleculeHitTier::PureTileKv);
        assert_eq!(hit.cell_id, "sha256:bucket-0");
        assert_eq!(
            hit.outputs["bucket"],
            AtomScalarOutcome::Sym("b0".to_string())
        );
    }

    #[test]
    fn parse_molecule_queries_rejects_raw_ieee754_floats_fail_closed() {
        let bad = r#"{"id":"q1","point":{"x":12.34}}"#;
        let err = parse_molecule_queries_jsonl(bad, &["x".to_string()]).unwrap_err();
        assert!(err.0.contains("raw IEEE-754 float"));
    }
}
