//! Stateful exact multi-dimensional LRU molecule chunk cache (`graphula-lookup.molecule/v1`).
//!
//! Consumes stateless `graphula local-cell --json` payloads (`schema: "graphula/v1"`,
//! `kind: "local_cell"`) over a strict process boundary (zero Cargo coupling) and maintains a
//! bounded LRU cache of exact half-space cells ("atoms") with two-tier Russian-doll lookup:
//!
//! 1. **Solid Core fast path (`O(d)`):** checks whether the query point `x` lies inside the
//!    cached atom's inscribed L-infinity hypercube `||x - center||_inf <= r` (or `< r` when
//!    open). Zero dot products, exact rational arithmetic, mathematically proven invariant.
//! 2. **Polytope Shell fallback (`O(m * d)`):** checks all `m` exact linear half-spaces
//!    `a_i . x <op> b_i` of the cached atom using exact `Rat` with `BigRat` overflow fallback.
//! 3. **Lazy Cache Miss:** invokes the configured `CellExtractor` (e.g. `graphula local-cell`)
//!    only when no cached atom in the same context contains `x`, inserts the newly extracted
//!    atom into MRU position (evicting LRU when over capacity), and records exact 1-hop
//!    molecule wall-crossing bonds whenever a miss crosses exactly one wall of the previously
//!    active atom.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::process::Command;

use crate::error::LookupError;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, BigRat, Rat};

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
    /// Canonical JSON snapshot retained verbatim for lossless persistence (`--cache-out`).
    pub raw_json: JsonValue,
}

impl LocalCellAtom {
    /// Parses a `graphula local-cell --json` payload (`schema: "graphula/v1"`, `kind: "local_cell"`).
    /// Fails closed on raw IEEE-754 floats or malformed schemas.
    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        Self::from_json_value(&val)
    }

    pub fn from_json_value(val: &JsonValue) -> Result<Self, LookupError> {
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
            raw_json: val.clone(),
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

    /// Returns `Some(wall_id)` if `coords` violates **exactly one** wall of this atom
    /// (identifying an exact 1-hop molecule bond crossing).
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

/// Which cache tier resolved a molecule query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoleculeHitTier {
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
    pub total_queries: usize,
    pub solid_core_hits: usize,
    pub polytope_shell_hits: usize,
    pub cache_misses: usize,
    pub evictions: usize,
    pub discovered_bonds: usize,
}

impl MoleculeCacheStats {
    pub fn total_hits(&self) -> usize {
        self.solid_core_hits + self.polytope_shell_hits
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
            "total_queries".to_string(),
            JsonValue::Int(self.total_queries as i128),
        );
        m.insert(
            "total_hits".to_string(),
            JsonValue::Int(self.total_hits() as i128),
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

/// Process-boundary extractor invoking `graphula local-cell --json` via `Command::new`.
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

        // Merge base fixed params -> per-query fixed params -> active point coordinates.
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

        cmd.arg("--json");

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
        LocalCellAtom::from_json_str(&stdout_str)
    }
}

/// Bounded LRU cache of exact multi-dimensional local-cell atoms with Russian-doll solid-core
/// fast paths and automatic 1-hop bond discovery.
#[derive(Debug, Clone)]
pub struct MoleculeCache {
    capacity: usize,
    /// MRU at front (index 0), LRU at back.
    lru: VecDeque<String>,
    atoms: BTreeMap<String, LocalCellAtom>,
    bonds: BTreeSet<MoleculeBond>,
    last_cell_by_context: BTreeMap<MoleculeContextKey, String>,
    total_queries: usize,
    solid_core_hits: usize,
    polytope_shell_hits: usize,
    cache_misses: usize,
    evictions: usize,
}

impl MoleculeCache {
    pub fn new(capacity: usize) -> Result<Self, LookupError> {
        if capacity == 0 {
            return Err(LookupError(
                "molecule cache capacity must be >= 1".to_string(),
            ));
        }
        Ok(Self {
            capacity,
            lru: VecDeque::with_capacity(capacity),
            atoms: BTreeMap::new(),
            bonds: BTreeSet::new(),
            last_cell_by_context: BTreeMap::new(),
            total_queries: 0,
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
        self.atoms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.atoms.is_empty()
    }

    pub fn bonds(&self) -> Vec<MoleculeBond> {
        self.bonds.iter().cloned().collect()
    }

    pub fn stats(&self) -> MoleculeCacheStats {
        MoleculeCacheStats {
            capacity: self.capacity,
            cached_atoms: self.atoms.len(),
            total_queries: self.total_queries,
            solid_core_hits: self.solid_core_hits,
            polytope_shell_hits: self.polytope_shell_hits,
            cache_misses: self.cache_misses,
            evictions: self.evictions,
            discovered_bonds: self.bonds.len(),
        }
    }

    fn promote_mru(&mut self, cell_id: &str) {
        if let Some(pos) = self.lru.iter().position(|id| id == cell_id) {
            if pos != 0 {
                let id = self.lru.remove(pos).expect("valid index");
                self.lru.push_front(id);
            }
        }
    }

    /// Inserts an atom into MRU position, deduplicating by `cell_id` and evicting LRU if full.
    pub fn insert_atom(&mut self, atom: LocalCellAtom) {
        let cell_id = atom.cell_id.clone();
        if self.atoms.contains_key(&cell_id) {
            self.atoms.insert(cell_id.clone(), atom);
            self.promote_mru(&cell_id);
            return;
        }
        if self.atoms.len() >= self.capacity {
            if let Some(victim) = self.lru.pop_back() {
                self.atoms.remove(&victim);
                self.evictions += 1;
            }
        }
        self.lru.push_front(cell_id.clone());
        self.atoms.insert(cell_id, atom);
    }

    /// Attempts a pure-cache lookup across cached atoms compatible with `query`'s context
    /// (`fixed_params` and `circumstances` must match if specified on the atom/query).
    ///
    /// Scans in MRU -> LRU order, testing each candidate's O(d) solid core before its
    /// O(m * d) polytope shell.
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
        let mut hit: Option<(String, MoleculeHitTier, Vec<Rat>)> = None;

        for cell_id in &self.lru {
            let atom = &self.atoms[cell_id];
            if !atom_matches_query_context(
                atom,
                query,
                expected_axes,
                base_params,
                base_circumstances,
                expected_outputs,
                include_param_bounds,
                strict_missing,
            ) {
                continue;
            }
            let Ok(coords) = atom.pack_coords(&query.point) else {
                continue;
            };
            if atom.solid_core_contains(&coords)? {
                hit = Some((cell_id.clone(), MoleculeHitTier::SolidCore, coords));
                break;
            }
            if atom.polytope_contains(&coords)? {
                hit = Some((cell_id.clone(), MoleculeHitTier::PolytopeShell, coords));
                break;
            }
        }

        let Some((cell_id, tier, coords)) = hit else {
            return Ok(None);
        };

        self.promote_mru(&cell_id);
        let ctx_key = self.atoms[&cell_id].context_key();
        self.record_bond_if_adjacent(&ctx_key, &cell_id, &coords)?;
        self.last_cell_by_context.insert(ctx_key, cell_id.clone());

        let atom = &self.atoms[&cell_id];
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
        let Some(prev_atom) = self.atoms.get(prev_id) else {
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

    /// Resolves `query` through the two-tier LRU molecule cache, lazily invoking `extractor`
    /// strictly on cache miss.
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

        self.record_bond_if_adjacent(&ctx_key, &cell_id, &coords)?;
        self.insert_atom(atom);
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
        let atoms_arr: Vec<JsonValue> = self
            .lru
            .iter()
            .filter_map(|id| self.atoms.get(id).map(|a| a.raw_json.clone()))
            .collect();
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
    pub fn from_snapshot_str(raw: &str, capacity: usize) -> Result<Self, LookupError> {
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
        let mut cache = Self::new(capacity)?;
        if let Some(atoms_val) = obj.get("atoms") {
            let arr = atoms_val.as_arr()?;
            // Insert in reverse so original MRU order is preserved at the front.
            for item in arr.iter().rev() {
                let atom = LocalCellAtom::from_json_value(item)?;
                cache.insert_atom(atom);
            }
            // Loading warm atoms is not an eviction of live queries.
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
    // Check every query/base fixed param exists and matches on atom.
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
    // Fail-closed guard: any atom fixed param NOT explicitly set in eff_fixed must have been
    // defaulted (under non-strict mode) or None (under strict_missing or no-default), so a
    // query omitting an input never falsely hits an atom built from an explicit override.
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

/// Parses a JSONL stream of multi-D molecule queries.
///
/// Each line is a JSON object with:
/// - optional `"id"` (defaults to `q-<1-based-line>`)
/// - `"point"` or `"params"`: object mapping axis names to exact rationals (rejects raw floats)
/// - optional `"fixed_params"`: object of inactive parameter overrides (string/int or `null`)
/// - optional `"circumstances"`: object of circumstance overrides
pub fn parse_molecule_queries_jsonl(
    raw: &str,
    active_axes: &[String],
) -> Result<Vec<MoleculeQuery>, LookupError> {
    let active_set: BTreeSet<&str> = active_axes.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val = parse_json(trimmed)
            .map_err(|e| LookupError(format!("line {}: {}", line_idx + 1, e)))?;
        let obj = val
            .as_obj()
            .map_err(|e| LookupError(format!("line {}: {}", line_idx + 1, e)))?;
        let id = match obj.get("id") {
            Some(v) => v
                .as_str()
                .map_err(|e| LookupError(format!("line {} id: {}", line_idx + 1, e)))?
                .to_string(),
            None => format!("q-{}", line_idx + 1),
        };

        let mut point = BTreeMap::new();
        let mut fixed_params = BTreeMap::new();

        if let Some(pt_val) = obj.get("point") {
            for (k, v) in pt_val.as_obj()? {
                let r = v.as_exact_rat().map_err(|e| {
                    LookupError(format!("line {} point.{}: {}", line_idx + 1, k, e))
                })?;
                point.insert(k.clone(), r);
            }
        }
        if let Some(p_val) = obj.get("params") {
            for (k, v) in p_val.as_obj()? {
                if active_set.is_empty() || active_set.contains(k.as_str()) {
                    let r = v.as_exact_rat().map_err(|e| {
                        LookupError(format!("line {} params.{}: {}", line_idx + 1, k, e))
                    })?;
                    point.insert(k.clone(), r);
                } else {
                    match v {
                        JsonValue::Null => {
                            fixed_params.insert(k.clone(), None);
                        }
                        other => {
                            let r = other.as_exact_rat().map_err(|e| {
                                LookupError(format!("line {} params.{}: {}", line_idx + 1, k, e))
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
                            LookupError(format!("line {} fixed_params.{}: {}", line_idx + 1, k, e))
                        })?;
                        fixed_params.insert(k.clone(), Some(rat_to_string(r)));
                    }
                }
            }
        }
        if point.is_empty() {
            return Err(LookupError(format!(
                "line {}: query '{}' must specify at least one coordinate in 'point' or 'params'",
                line_idx + 1,
                id
            )));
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

        out.push(MoleculeQuery {
            id,
            point,
            fixed_params,
            circumstances,
        });
    }
    Ok(out)
}

/// Summary report emitted by batch evaluation over a molecule cache.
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
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(MOLECULE_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("molecule_eval".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert(
            "active_axes".to_string(),
            JsonValue::Array(
                self.active_axes
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        m.insert("stats".to_string(), self.stats.to_json());
        m.insert(
            "bonds".to_string(),
            JsonValue::Array(
                self.bonds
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
        m.insert(
            "items".to_string(),
            JsonValue::Array(
                self.items
                    .iter()
                    .map(MoleculeQueryResult::to_json)
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_atom_review() -> LocalCellAtom {
        // Exact 4D local-cell payload matching graphula local-cell --json:
        // solid core radius = 4 (closed) around (50, 30, 25, 15).
        // Wall #1: -alert_threshold + 0.8*weight_a + 0.4*weight_b + 0.2*weight_c < -1
        // Wall #3: 0.6*alert_threshold - 0.8*weight_a - 0.4*weight_b - 0.2*weight_c <= 1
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

        // 1. Cold miss at center (50, 30, 25, 15) -> loads review atom.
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

        // 2. Inside solid core r=4 (53, 27, 22, 12) -> O(d) SolidCore hit, zero extractor call!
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
            r2.outputs["verdict"],
            AtomScalarOutcome::Sym("review".to_string())
        );
        // Exact formula evaluation: 0.8*27 + 0.4*22 + 0.2*12 + 1 = 21.6 + 8.8 + 2.4 + 1 = 33.8 = 169/5
        assert_eq!(
            r2.outputs["weighted_score"],
            AtomScalarOutcome::Num("169/5".to_string())
        );

        // 3. Outside solid core (|weight_c - 15| = 10 > 4) yet inside exact polytope shell:
        // (50, 30, 25, 25): score = 24 + 10 + 5 + 1 = 40 -> 30 <= 40 < 50 -> PolytopeShell hit!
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
        assert_eq!(
            r3.outputs["weighted_score"],
            AtomScalarOutcome::Num("40".to_string())
        );

        // 4. Cross ONLY wall #3 into clear cell (55, 25, 20, 10): score = 20+8+2+1=31 < 33 -> Miss + Bond!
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
        assert_eq!(
            r4.outputs["verdict"],
            AtomScalarOutcome::Sym("clear".to_string())
        );
        assert_eq!(cache.bonds().len(), 1);
        assert_eq!(cache.bonds()[0].from_cell_id, "sha256:review-cell-001");
        assert_eq!(cache.bonds()[0].wall_id, 3);
        assert_eq!(cache.bonds()[0].to_cell_id, "sha256:clear-cell-002");

        // 5. Return to review cell solid core -> still cached (capacity 2), zero extractor call,
        // and discovers the reverse 1-hop bond clear -> review across wall #0!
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

        // 6. Snapshot persistence round-trip preserves warm atoms and bidirectional bonds!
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

        // 7. Context isolation: omitting signal_a (which was NOT defaulted on cached atom)
        // MUST miss instead of falsely reusing the signal_a=80 atom!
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

        // 8. Capacity-1 cache exercises LRU eviction cleanly.
        let mut tiny = MoleculeCache::new(1).unwrap();
        tiny.insert_atom(synthetic_atom_review());
        tiny.insert_atom(synthetic_atom_clear());
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny.stats().evictions, 1);
    }

    #[test]
    fn parse_molecule_queries_rejects_raw_ieee754_floats_fail_closed() {
        let bad = r#"{"id":"q1","point":{"x":12.34}}"#;
        let err = parse_molecule_queries_jsonl(bad, &["x".to_string()]).unwrap_err();
        assert!(err.0.contains("raw IEEE-754 float"));
    }
}
