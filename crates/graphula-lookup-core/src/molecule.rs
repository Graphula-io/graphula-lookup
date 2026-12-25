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

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::process::Command;

use crate::error::LookupError;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, BigRat, BigUInt, Rat};

pub const MOLECULE_SCHEMA_V1: &str = "graphula-lookup.molecule/v1";
pub const DEFAULT_MOLECULE_CAPACITY: usize = 256;

/// Zero-dependency FIPS 180-4 SHA-256 digest encoded as lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk_start in (0..padded.len()).step_by(64) {
        let chunk = &padded[chunk_start..chunk_start + 64];
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let o = i * 4;
            *slot = u32::from_be_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in &h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:08x}", word);
    }
    out
}

/// Canonicalizes JSON values for order-insensitive set-valued circumstance matching.
fn canonicalize_circumstance_value(v: &JsonValue) -> JsonValue {
    if let JsonValue::Array(items) = v {
        if items.iter().all(|x| matches!(x, JsonValue::Str(_))) {
            let mut strs: Vec<String> = items
                .iter()
                .filter_map(|x| x.as_str().ok().map(str::to_string))
                .collect();
            strs.sort();
            strs.dedup();
            return JsonValue::Array(strs.into_iter().map(JsonValue::Str).collect());
        }
    }
    v.clone()
}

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

/// Canonical context signature isolating atoms that share graph identity, fixed params,
/// circumstances, outputs, and param-bounds mode.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MoleculeContextKey {
    pub graph_id: String,
    pub graph_sha256: Option<String>,
    pub active_axes: Vec<String>,
    pub fixed_params: BTreeMap<String, Option<String>>,
    pub circumstances_json: String,
    pub output_names: Vec<String>,
    pub include_param_bounds: bool,
}

/// One cached local-cell atom parsed from `graphula local-cell --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCellAtom {
    pub graph_id: String,
    pub graph_sha256: Option<String>,
    pub cell_id: String,
    pub active_axes: Vec<String>,
    pub fixed_params: BTreeMap<String, Option<String>>,
    pub circumstances: BTreeMap<String, JsonValue>,
    pub defaulted: BTreeSet<String>,
    pub explicit_null_params: BTreeSet<String>,
    pub explicit_null_circumstances: BTreeSet<String>,
    pub strict_missing_origin: Option<bool>,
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
        if let Some(set_axes_val) = obj.get("active_set_axes") {
            let arr = set_axes_val.as_arr()?;
            if !arr.is_empty() {
                return Err(LookupError(
                    "molecule-eval does not support active set-valued axes ('active_set_axes'); keep set circumstances fixed via --circumstance-json".to_string(),
                ));
            }
        }
        if let Some(set_axes_val) = obj.get("set_axes") {
            let non_empty = match set_axes_val {
                JsonValue::Array(arr) => !arr.is_empty(),
                JsonValue::Object(map) => !map.is_empty(),
                JsonValue::Null => false,
                _ => true,
            };
            if non_empty {
                return Err(LookupError(
                    "molecule-eval does not support active set-valued axes ('set_axes'); keep set circumstances fixed via --circumstance-json".to_string(),
                ));
            }
        }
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
                circumstances.insert(k.clone(), canonicalize_circumstance_value(v));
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
            graph_sha256: None,
            cell_id,
            active_axes,
            fixed_params,
            circumstances,
            defaulted,
            explicit_null_params: BTreeSet::new(),
            explicit_null_circumstances: BTreeSet::new(),
            strict_missing_origin: None,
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
            graph_sha256: self.graph_sha256.clone(),
            active_axes: self.active_axes.clone(),
            fixed_params: self.fixed_params.clone(),
            circumstances_json: circ_json,
            output_names: self.outputs.keys().cloned().collect(),
            include_param_bounds: self.include_param_bounds,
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
/// Implement this trait to back `MoleculeCache` with any external high-scale KV engine
/// (in-memory hash map, LMDB, RocksDB, SQLite, or networked KV store).
pub trait MoleculeKvStore {
    fn get(&self, key: &TileKey) -> Result<Option<TileBucket>, LookupError>;
    fn put(&mut self, key: TileKey, val: TileBucket) -> Result<(), LookupError>;
    fn remove(&mut self, key: &TileKey) -> Result<(), LookupError>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn clear(&mut self) -> Result<(), LookupError>;
}

/// Zero-dependency in-memory `HashMap` implementation of `MoleculeKvStore`.
#[derive(Debug, Clone, Default)]
pub struct InMemoryTileKv {
    map: HashMap<TileKey, TileBucket>,
}

impl MoleculeKvStore for InMemoryTileKv {
    fn get(&self, key: &TileKey) -> Result<Option<TileBucket>, LookupError> {
        Ok(self.map.get(key).cloned())
    }

    fn put(&mut self, key: TileKey, val: TileBucket) -> Result<(), LookupError> {
        self.map.insert(key, val);
        Ok(())
    }

    fn remove(&mut self, key: &TileKey) -> Result<(), LookupError> {
        self.map.remove(key);
        Ok(())
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    fn clear(&mut self) -> Result<(), LookupError> {
        self.map.clear();
        Ok(())
    }
}

/// Evaluation context isolating cached molecule atoms and tile keys across graphs,
/// axis selections, fixed parameters, circumstances, outputs, and missingness modes.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct MoleculeEvalContext<'a> {
    pub graph_id: Option<&'a str>,
    pub graph_sha256: Option<&'a str>,
    pub expected_axes: &'a [String],
    pub base_params: &'a BTreeMap<String, Option<String>>,
    pub base_circumstances: &'a BTreeMap<String, JsonValue>,
    pub expected_outputs: &'a [String],
    pub include_param_bounds: bool,
    pub strict_missing: bool,
    pub graph_defaulted_params: Option<&'a BTreeSet<String>>,
    pub graph_defaulted_circumstances: Option<&'a BTreeSet<String>>,
}

impl<'a> MoleculeEvalContext<'a> {
    pub fn new(
        expected_axes: &'a [String],
        base_params: &'a BTreeMap<String, Option<String>>,
        base_circumstances: &'a BTreeMap<String, JsonValue>,
        expected_outputs: &'a [String],
    ) -> Self {
        Self {
            graph_id: None,
            graph_sha256: None,
            expected_axes,
            base_params,
            base_circumstances,
            expected_outputs,
            include_param_bounds: true,
            strict_missing: false,
            graph_defaulted_params: None,
            graph_defaulted_circumstances: None,
        }
    }

    pub fn with_graph_id(mut self, graph_id: &'a str) -> Self {
        self.graph_id = Some(graph_id);
        self
    }

    pub fn with_graph_sha256(mut self, graph_sha256: &'a str) -> Self {
        self.graph_sha256 = Some(graph_sha256);
        self
    }

    pub fn with_include_param_bounds(mut self, include_param_bounds: bool) -> Self {
        self.include_param_bounds = include_param_bounds;
        self
    }

    pub fn with_strict_missing(mut self, strict_missing: bool) -> Self {
        self.strict_missing = strict_missing;
        self
    }

    pub fn with_graph_defaults(
        mut self,
        params: &'a BTreeSet<String>,
        circumstances: &'a BTreeSet<String>,
    ) -> Self {
        self.graph_defaulted_params = Some(params);
        self.graph_defaulted_circumstances = Some(circumstances);
        self
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_tile_key(
    graph_id: Option<&str>,
    graph_sha256: Option<&str>,
    sorted_axes: &[String],
    eff_fixed: &BTreeMap<&str, Option<&str>>,
    eff_circs: &BTreeMap<&str, JsonValue>,
    expected_outputs: &[String],
    include_param_bounds: bool,
    strict_missing: bool,
    tile_width: Rat,
    tile_coords: &[i128],
) -> TileKey {
    let mut buf = Vec::with_capacity(96 + tile_coords.len() * 16);
    let push_bytes = |b: &mut Vec<u8>, s: &[u8]| {
        b.extend_from_slice(&(s.len() as u32).to_be_bytes());
        b.extend_from_slice(s);
    };
    match graph_id {
        Some(gid) => {
            buf.push(1);
            push_bytes(&mut buf, gid.as_bytes());
        }
        None => buf.push(0),
    }
    match graph_sha256 {
        Some(sha) => {
            buf.push(1);
            push_bytes(&mut buf, sha.as_bytes());
        }
        None => buf.push(0),
    }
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
    slot_key: (MoleculeContextKey, String),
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
    graph_id: Option<String>,
    graph_sha256: Option<String>,
    slots: Vec<LruSlot>,
    free_slots: Vec<usize>,
    index: HashMap<(MoleculeContextKey, String), usize>,
    by_cell_id: HashMap<String, Vec<usize>>,
    head: Option<usize>,
    tail: Option<usize>,
    live_count: usize,
    tile_width: Option<Rat>,
    max_tile_entries: usize,
    tile_kv: KV,
    tile_order: VecDeque<TileKey>,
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
            graph_id: None,
            graph_sha256: None,
            slots: Vec::with_capacity(capacity.min(1024)),
            free_slots: Vec::new(),
            index: HashMap::with_capacity(capacity.min(1024)),
            by_cell_id: HashMap::with_capacity(capacity.min(1024)),
            head: None,
            tail: None,
            live_count: 0,
            tile_width,
            max_tile_entries,
            tile_kv,
            tile_order: VecDeque::new(),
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

    pub fn set_graph_identity(&mut self, graph_id: String, graph_sha256: Option<String>) {
        self.graph_id = Some(graph_id);
        self.graph_sha256 = graph_sha256;
    }

    pub fn graph_id(&self) -> Option<&str> {
        self.graph_id.as_deref()
    }

    pub fn graph_sha256(&self) -> Option<&str> {
        self.graph_sha256.as_deref()
    }

    /// Validates fail-closed that a restored cache matches the target graph identity and digest.
    pub fn validate_graph_identity(
        &self,
        expected_graph_id: &str,
        expected_graph_sha256: Option<&str>,
    ) -> Result<(), LookupError> {
        if let Some(ref gid) = self.graph_id {
            if gid != expected_graph_id {
                return Err(LookupError(format!(
                    "molecule cache graph_id '{}' does not match target graph '{}'",
                    gid, expected_graph_id
                )));
            }
        }
        if let (Some(ref actual_sha), Some(req_sha)) = (&self.graph_sha256, expected_graph_sha256) {
            if actual_sha != req_sha {
                return Err(LookupError(format!(
                    "molecule cache graph_sha256 '{}' does not match target graph '{}' ('{}')",
                    actual_sha, expected_graph_id, req_sha
                )));
            }
        }
        for slot in self.iter_mru_slots() {
            let atom = &self.slots[slot].atom;
            if atom.graph_id != expected_graph_id {
                return Err(LookupError(format!(
                    "molecule cache atom '{}' belongs to graph '{}', expected '{}'",
                    atom.cell_id, atom.graph_id, expected_graph_id
                )));
            }
            if let (Some(ref atom_sha), Some(req_sha)) = (&atom.graph_sha256, expected_graph_sha256)
            {
                if atom_sha != req_sha {
                    return Err(LookupError(format!(
                        "molecule cache atom '{}' graph_sha256 '{}' does not match '{}'",
                        atom.cell_id, atom_sha, req_sha
                    )));
                }
            }
        }
        Ok(())
    }

    /// Overrides the maximum bounded tile-KV entry count (primarily for tests and memory tuning).
    pub fn set_max_tile_entries(&mut self, limit: usize) {
        self.max_tile_entries = limit.max(1);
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

    fn find_slot_for_cell_id(
        &self,
        cell_id: &str,
        query: &MoleculeQuery,
        ctx: &MoleculeEvalContext<'_>,
        verify_context_if_unique: bool,
    ) -> Option<usize> {
        let slots = self.by_cell_id.get(cell_id)?;
        if slots.len() == 1 && !verify_context_if_unique {
            let slot = slots[0];
            let atom = &self.slots[slot].atom;
            if let Some(gid) = ctx.graph_id {
                if atom.graph_id != gid {
                    return None;
                }
            }
            if let (Some(req_sha), Some(atom_sha)) =
                (ctx.graph_sha256, atom.graph_sha256.as_deref())
            {
                if atom_sha != req_sha {
                    return None;
                }
            }
            return Some(slot);
        }
        slots
            .iter()
            .copied()
            .find(|&slot| atom_matches_query_context(&self.slots[slot].atom, query, ctx))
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

    /// True O(1) insert into MRU position, deduplicating by `(MoleculeContextKey, cell_id)`
    /// and evicting LRU in O(1).
    pub fn insert_atom(&mut self, atom: LocalCellAtom) -> usize {
        if self.graph_id.is_none() {
            self.graph_id = Some(atom.graph_id.clone());
        }
        if self.graph_sha256.is_none() && atom.graph_sha256.is_some() {
            self.graph_sha256 = atom.graph_sha256.clone();
        }
        let cell_id = atom.cell_id.clone();
        let slot_key = (atom.context_key(), cell_id.clone());
        if let Some(&slot) = self.index.get(&slot_key) {
            self.slots[slot].atom = atom;
            self.promote_slot_mru(slot);
            return slot;
        }
        if self.live_count >= self.capacity {
            if let Some(victim_slot) = self.tail {
                self.unlink_slot(victim_slot);
                let victim_key = self.slots[victim_slot].slot_key.clone();
                let victim_id = self.slots[victim_slot].cell_id.clone();
                self.index.remove(&victim_key);
                if let Some(list) = self.by_cell_id.get_mut(&victim_id) {
                    list.retain(|&s| s != victim_slot);
                    if list.is_empty() {
                        self.by_cell_id.remove(&victim_id);
                    }
                }
                self.slots[victim_slot].occupied = false;
                self.free_slots.push(victim_slot);
                self.live_count -= 1;
                self.evictions += 1;
            }
        }
        let slot = if let Some(reused) = self.free_slots.pop() {
            self.slots[reused] = LruSlot {
                slot_key: slot_key.clone(),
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
                slot_key: slot_key.clone(),
                cell_id: cell_id.clone(),
                atom,
                prev: None,
                next: None,
                occupied: true,
            });
            idx
        };
        self.push_head(slot);
        self.index.insert(slot_key, slot);
        self.by_cell_id.entry(cell_id).or_default().push(slot);
        self.live_count += 1;
        slot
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
        slot: usize,
    ) -> Result<(), LookupError> {
        let cell_id = self.slots[slot].cell_id.clone();
        let is_pure = self.slots[slot].atom.tile_is_pure(tile_coords, width)?;
        let existing = self.tile_kv.get(&tile_key)?;
        if existing.is_none() {
            // Bounded FIFO eviction of the oldest tile key (never wipes the whole KV!).
            while self.tile_kv.len() >= self.max_tile_entries {
                if let Some(oldest) = self.tile_order.pop_front() {
                    self.tile_kv.remove(&oldest)?;
                } else {
                    self.tile_kv.clear()?;
                    break;
                }
            }
            self.tile_order.push_back(tile_key.clone());
        }
        if is_pure {
            self.tile_kv.put(tile_key, TileBucket::Pure { cell_id })?;
            return Ok(());
        }
        let mut candidates = match existing {
            Some(TileBucket::Straddling { candidates }) => candidates,
            Some(TileBucket::Pure { cell_id: prev_id }) => {
                if prev_id == cell_id {
                    return Ok(());
                }
                vec![prev_id]
            }
            None => Vec::new(),
        };
        candidates.retain(|cid| self.by_cell_id.contains_key(cid));
        if !candidates.iter().any(|cid| cid == &cell_id) {
            candidates.push(cell_id);
        }
        self.tile_kv
            .put(tile_key, TileBucket::Straddling { candidates })?;
        Ok(())
    }

    /// Computes `(tile_coords, tile_key)` when `self.tile_width` is active and axes are known.
    fn build_query_tile(
        &self,
        query: &MoleculeQuery,
        ctx: &MoleculeEvalContext<'_>,
    ) -> Result<Option<(Rat, Vec<i128>, TileKey)>, LookupError> {
        let Some(width) = self.tile_width else {
            return Ok(None);
        };
        let mut sorted_axes: Vec<String> = if !ctx.expected_axes.is_empty() {
            ctx.expected_axes.to_vec()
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
        for (k, v) in ctx.base_params {
            if !active_set.contains(k.as_str()) {
                eff_fixed.insert(k.as_str(), v.as_deref());
            }
        }
        for (k, v) in &query.fixed_params {
            if !active_set.contains(k.as_str()) {
                eff_fixed.insert(k.as_str(), v.as_deref());
            }
        }
        let mut eff_circs: BTreeMap<&str, JsonValue> = BTreeMap::new();
        for (k, v) in ctx.base_circumstances {
            eff_circs.insert(k.as_str(), canonicalize_circumstance_value(v));
        }
        for (k, v) in &query.circumstances {
            eff_circs.insert(k.as_str(), canonicalize_circumstance_value(v));
        }
        let mut sorted_outputs = ctx.expected_outputs.to_vec();
        sorted_outputs.sort();
        sorted_outputs.dedup();

        let key = encode_tile_key(
            ctx.graph_id,
            ctx.graph_sha256,
            &sorted_axes,
            &eff_fixed,
            &eff_circs,
            &sorted_outputs,
            ctx.include_param_bounds,
            ctx.strict_missing,
            width,
            &tile_coords,
        );
        Ok(Some((width, tile_coords, key)))
    }

    /// Attempts a pure-cache lookup.
    ///
    /// - When `tile_width` is configured: checks `MoleculeKvStore` first in **`O(1)` in cache
    ///   size `K`** (`PureTileKv` -> tile-scoped `Straddling` candidates). Only on a KV tile miss
    ///   does it check live cached atoms (MRU -> LRU) to avoid spawning a subprocess for an
    ///   off-center tile of an already-cached atom, stamping the tile on hit for future `O(1)`
    ///   lookups.
    /// - When `tile_width` is `None`: scans MRU -> LRU testing `SolidCore` then `PolytopeShell`.
    pub fn lookup_cached(
        &mut self,
        query: &MoleculeQuery,
        ctx: &MoleculeEvalContext<'_>,
    ) -> Result<Option<MoleculeQueryResult>, LookupError> {
        let tile_info = self.build_query_tile(query, ctx)?;

        let mut hit: Option<(usize, String, MoleculeHitTier, Vec<Rat>, bool)> = None;

        if let Some((_width, ref _tile_coords, ref tile_key)) = tile_info {
            // Tier 0 & Tier 1: O(1) KV lookup (zero K-scan on cached tiles!).
            let bucket_opt = self.tile_kv.get(tile_key)?;
            match bucket_opt {
                Some(TileBucket::Pure { cell_id }) => {
                    if let Some(slot) = self.find_slot_for_cell_id(&cell_id, query, ctx, false) {
                        let atom = &self.slots[slot].atom;
                        if let Ok(coords) = atom.pack_coords(&query.point) {
                            hit = Some((slot, cell_id, MoleculeHitTier::PureTileKv, coords, false));
                        }
                    }
                }
                Some(TileBucket::Straddling { candidates }) => {
                    for cid in candidates {
                        if let Some(slot) = self.find_slot_for_cell_id(&cid, query, ctx, true) {
                            let atom = &self.slots[slot].atom;
                            if let Ok(coords) = atom.pack_coords(&query.point) {
                                if atom.solid_core_contains(&coords)? {
                                    hit = Some((
                                        slot,
                                        cid,
                                        MoleculeHitTier::SolidCore,
                                        coords,
                                        false,
                                    ));
                                    break;
                                }
                                if atom.polytope_contains(&coords)? {
                                    hit = Some((
                                        slot,
                                        cid,
                                        MoleculeHitTier::PolytopeShell,
                                        coords,
                                        false,
                                    ));
                                    break;
                                }
                            }
                        }
                    }
                }
                None => {}
            }

            // Tier 2: On KV tile miss, check live cached atoms (starting at MRU) so off-center
            // tiles inside an already-cached atom resolve in-process without a cold subprocess
            // miss, and lazily stamp the visited tile into `tile_kv` for future O(1) hits.
            if hit.is_none() {
                let mut cur = self.head;
                while let Some(slot) = cur {
                    let atom = &self.slots[slot].atom;
                    if atom_matches_query_context(atom, query, ctx) {
                        if let Ok(coords) = atom.pack_coords(&query.point) {
                            if atom.solid_core_contains(&coords)? {
                                hit = Some((
                                    slot,
                                    atom.cell_id.clone(),
                                    MoleculeHitTier::SolidCore,
                                    coords,
                                    true,
                                ));
                                break;
                            }
                            if atom.polytope_contains(&coords)? {
                                hit = Some((
                                    slot,
                                    atom.cell_id.clone(),
                                    MoleculeHitTier::PolytopeShell,
                                    coords,
                                    true,
                                ));
                                break;
                            }
                        }
                    }
                    cur = self.slots[slot].next;
                }
            }
        } else {
            // Non-tiled cache scan (MRU -> LRU).
            let mut cur = self.head;
            while let Some(slot) = cur {
                let atom = &self.slots[slot].atom;
                if atom_matches_query_context(atom, query, ctx) {
                    if let Ok(coords) = atom.pack_coords(&query.point) {
                        if atom.solid_core_contains(&coords)? {
                            hit = Some((
                                slot,
                                atom.cell_id.clone(),
                                MoleculeHitTier::SolidCore,
                                coords,
                                false,
                            ));
                            break;
                        }
                        if atom.polytope_contains(&coords)? {
                            hit = Some((
                                slot,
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

        let Some((slot, cell_id, tier, coords, need_tile_stamp)) = hit else {
            return Ok(None);
        };

        self.promote_slot_mru(slot);
        if need_tile_stamp {
            if let Some((width, tile_coords, tile_key)) = tile_info {
                self.stamp_tile_kv(tile_key, &tile_coords, width, slot)?;
            }
        }

        let ctx_key = self.slots[slot].atom.context_key();
        self.record_bond_if_adjacent(&ctx_key, &cell_id, &coords)?;
        self.last_cell_by_context.insert(ctx_key, cell_id.clone());

        let atom = &self.slots[slot].atom;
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
        let Some(&prev_slot) = self.index.get(&(ctx_key.clone(), prev_id.clone())) else {
            return Ok(());
        };
        let prev_atom = &self.slots[prev_slot].atom;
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
    pub fn resolve<E: CellExtractor>(
        &mut self,
        query: &MoleculeQuery,
        ctx: &MoleculeEvalContext<'_>,
        extractor: &mut E,
    ) -> Result<MoleculeQueryResult, LookupError> {
        self.total_queries += 1;
        if let Some(hit) = self.lookup_cached(query, ctx)? {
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
        let mut atom = extractor.extract_atom(query)?;
        if let Some(expected_gid) = ctx.graph_id {
            if atom.graph_id != expected_gid {
                return Err(LookupError(format!(
                    "extractor returned atom for graph '{}', expected '{}'",
                    atom.graph_id, expected_gid
                )));
            }
        }
        atom.graph_sha256 = ctx.graph_sha256.map(str::to_string);
        atom.strict_missing_origin = Some(ctx.strict_missing);

        let active_set: BTreeSet<&str> = atom.active_axes.iter().map(String::as_str).collect();
        for (k, v) in ctx.base_params {
            if !active_set.contains(k.as_str()) {
                if v.is_none() {
                    atom.explicit_null_params.insert(k.clone());
                } else {
                    atom.explicit_null_params.remove(k);
                }
            }
        }
        for (k, v) in &query.fixed_params {
            if !active_set.contains(k.as_str()) {
                if v.is_none() {
                    atom.explicit_null_params.insert(k.clone());
                } else {
                    atom.explicit_null_params.remove(k);
                }
            }
        }
        for (k, v) in ctx.base_circumstances {
            if *v == JsonValue::Null {
                atom.explicit_null_circumstances.insert(k.clone());
            } else {
                atom.explicit_null_circumstances.remove(k);
            }
        }
        for (k, v) in &query.circumstances {
            if *v == JsonValue::Null {
                atom.explicit_null_circumstances.insert(k.clone());
            } else {
                atom.explicit_null_circumstances.remove(k);
            }
        }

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

        let tile_info = self.build_query_tile(query, ctx)?;

        self.record_bond_if_adjacent(&ctx_key, &cell_id, &coords)?;
        let slot = self.insert_atom(atom);
        if let Some((width, tile_coords, tile_key)) = tile_info {
            self.stamp_tile_kv(tile_key, &tile_coords, width, slot)?;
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
    pub fn prewarm_tile_kv(&mut self, ctx: &MoleculeEvalContext<'_>) -> Result<(), LookupError> {
        let Some(width) = self.tile_width else {
            return Ok(());
        };
        let empty_fixed: BTreeMap<String, Option<String>> = BTreeMap::new();
        let empty_circs: BTreeMap<String, JsonValue> = BTreeMap::new();
        let mru_slots = self.iter_mru_slots();
        let mut to_stamp: Vec<(TileKey, Vec<i128>, usize)> = Vec::new();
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
            if !atom_matches_query_context(atom, &probe, ctx) {
                continue;
            }
            if let Some((_w, tile_coords, tile_key)) = self.build_query_tile(&probe, ctx)? {
                to_stamp.push((tile_key, tile_coords, slot));
            }
        }
        for (tile_key, tile_coords, slot) in to_stamp {
            self.stamp_tile_kv(tile_key, &tile_coords, width, slot)?;
        }
        Ok(())
    }

    /// Serializes cached atoms (in MRU order), graph identity metadata, and discovered bonds
    /// for warm-cache persistence.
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
        if let Some(ref gid) = self.graph_id {
            m.insert("graph_id".to_string(), JsonValue::Str(gid.clone()));
        }
        if let Some(ref sha) = self.graph_sha256 {
            m.insert("graph_sha256".to_string(), JsonValue::Str(sha.clone()));
        }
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
        let kind = obj
            .get("kind")
            .ok_or_else(|| LookupError("molecule snapshot missing 'kind'".to_string()))?
            .as_str()?;
        if kind != "molecule_cache" {
            return Err(LookupError(format!(
                "unsupported molecule snapshot kind '{}' (expected 'molecule_cache')",
                kind
            )));
        }
        let snap_graph_id = match obj.get("graph_id") {
            Some(JsonValue::Null) | None => None,
            Some(v) => Some(v.as_str()?.to_string()),
        };
        let snap_graph_sha256 = match obj.get("graph_sha256") {
            Some(JsonValue::Null) | None => None,
            Some(v) => Some(v.as_str()?.to_string()),
        };
        let mut cache = Self::with_kv(capacity, tile_width, tile_kv)?;
        cache.graph_id = snap_graph_id;
        cache.graph_sha256 = snap_graph_sha256.clone();
        if let Some(atoms_val) = obj.get("atoms") {
            let arr = atoms_val.as_arr()?;
            for item in arr.iter().rev() {
                let mut atom = LocalCellAtom::from_json_value(item, retain_raw_json)?;
                if atom.graph_sha256.is_none() {
                    atom.graph_sha256 = snap_graph_sha256.clone();
                }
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

fn atom_matches_query_context(
    atom: &LocalCellAtom,
    query: &MoleculeQuery,
    ctx: &MoleculeEvalContext<'_>,
) -> bool {
    if let Some(gid) = ctx.graph_id {
        if atom.graph_id != gid {
            return false;
        }
    }
    if let (Some(req_sha), Some(atom_sha)) = (ctx.graph_sha256, atom.graph_sha256.as_deref()) {
        if atom_sha != req_sha {
            return false;
        }
    }
    if atom.include_param_bounds != ctx.include_param_bounds {
        return false;
    }
    if !ctx.expected_axes.is_empty() {
        let mut sorted_expected = ctx.expected_axes.to_vec();
        sorted_expected.sort();
        sorted_expected.dedup();
        if atom.active_axes != sorted_expected {
            return false;
        }
    }
    if !ctx.expected_outputs.is_empty() {
        let expected_set: BTreeSet<&str> =
            ctx.expected_outputs.iter().map(String::as_str).collect();
        let atom_set: BTreeSet<&str> = atom.outputs.keys().map(String::as_str).collect();
        if atom_set != expected_set {
            return false;
        }
    }

    let active_set: BTreeSet<&str> = atom.active_axes.iter().map(String::as_str).collect();
    let mut eff_fixed: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for (k, v) in ctx.base_params {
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
            if ctx.strict_missing {
                if actual.is_some() {
                    return false;
                }
            } else {
                match actual {
                    Some(_) => {
                        if !atom.defaulted.contains(k) {
                            return false;
                        }
                    }
                    None => {
                        // In non-strict mode, an omitted parameter that has a graph default cannot
                        // match a missing/null atom, nor can it match an atom built from an
                        // explicit null override or from `--strict-missing`.
                        if ctx.graph_defaulted_params.is_some_and(|d| d.contains(k))
                            || atom.explicit_null_params.contains(k)
                            || atom.strict_missing_origin == Some(true)
                        {
                            return false;
                        }
                    }
                }
            }
        }
    }

    let mut eff_circs: BTreeMap<&str, JsonValue> = BTreeMap::new();
    for (k, v) in ctx.base_circumstances {
        eff_circs.insert(k.as_str(), canonicalize_circumstance_value(v));
    }
    for (k, v) in &query.circumstances {
        eff_circs.insert(k.as_str(), canonicalize_circumstance_value(v));
    }
    for (k, expected_val) in &eff_circs {
        match atom.circumstances.get(*k) {
            Some(actual) if actual == expected_val => {}
            _ => return false,
        }
    }
    for (k, actual) in &atom.circumstances {
        if !eff_circs.contains_key(k.as_str()) {
            if ctx.strict_missing {
                if *actual != JsonValue::Null {
                    return false;
                }
            } else if *actual != JsonValue::Null {
                if !atom.defaulted.contains(k) {
                    return false;
                }
            } else if ctx
                .graph_defaulted_circumstances
                .is_some_and(|d| d.contains(k))
                || atom.explicit_null_circumstances.contains(k)
                || atom.strict_missing_origin == Some(true)
            {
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
            circumstances.insert(k.clone(), canonicalize_circumstance_value(v));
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
        let ctx = MoleculeEvalContext::new(&axes, &base_p, &base_c, &outs)
            .with_graph_id("multi-signal-scoring-v1-synthetic");

        let r1 = cache
            .resolve(&mk_q("q1", 50, 30, 25, 15), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r1.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(ext.calls, 1);

        let r2 = cache
            .resolve(&mk_q("q2", 53, 27, 22, 12), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r2.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 1);
        assert_eq!(
            r2.outputs["weighted_score"],
            AtomScalarOutcome::Num("169/5".to_string())
        );

        let r3 = cache
            .resolve(&mk_q("q3", 50, 30, 25, 25), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r3.hit_tier, MoleculeHitTier::PolytopeShell);
        assert_eq!(ext.calls, 1);

        let r4 = cache
            .resolve(&mk_q("q4", 55, 25, 20, 10), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r4.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(ext.calls, 2);
        assert_eq!(cache.bonds().len(), 1);

        let r5 = cache
            .resolve(&mk_q("q5", 50, 30, 25, 15), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r5.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 2);
        assert_eq!(cache.bonds().len(), 2);

        let snap = cache.snapshot_json().to_json_string();
        let mut reloaded = MoleculeCache::from_snapshot_str(&snap, 2).unwrap();
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.bonds().len(), 2);
        let r6 = reloaded
            .resolve(&mk_q("q6", 51, 29, 24, 14), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r6.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 2);

        let empty_p = BTreeMap::new();
        let empty_ctx = MoleculeEvalContext::new(&axes, &empty_p, &base_c, &outs)
            .with_graph_id("multi-signal-scoring-v1-synthetic");
        let miss_ctx = reloaded
            .lookup_cached(&mk_q("q7", 50, 30, 25, 15), &empty_ctx)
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
        let ctx = MoleculeEvalContext::new(&axes, &base_p, &base_c, &outs)
            .with_graph_id("multi-signal-scoring-v1-synthetic");

        // q1 cold miss -> stamps pure tile [25, 15, 12, 7] into KV.
        let r1 = cache
            .resolve(&mk_q("q1", 50, 30, 25, 15), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r1.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(cache.kv_store().len(), 1);

        // q2 at (51, 31, 24, 14) hashes to SAME pure tile [25, 15, 12, 7] -> O(1) PureTileKv hit!
        let r2 = cache
            .resolve(&mk_q("q2", 51, 31, 24, 14), &ctx, &mut ext)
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
        // hits cached atom and stamps the new pure tile -> q4 hits PureTileKv!
        let r3 = cache
            .resolve(&mk_q("q3", 49, 30, 25, 15), &ctx, &mut ext)
            .unwrap();
        assert_eq!(r3.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(ext.calls, 1);
        assert_eq!(cache.kv_store().len(), 2);

        let r4 = cache
            .resolve(&mk_q("q4", 48, 31, 24, 14), &ctx, &mut ext)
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
        let ctx =
            MoleculeEvalContext::new(&axes, &base_p, &base_c, &outs).with_graph_id("buckets-1d");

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
            let res = cache.resolve(&q, &ctx, &mut ext).unwrap();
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
        let hit = cache.resolve(&q_oldest, &ctx, &mut ext).unwrap();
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

    #[test]
    fn sha256_hex_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn snapshot_rejects_wrong_kind_and_isolates_graph_identity_and_digest() {
        let wrong_kind = format!(
            r#"{{"schema":"{}","kind":"molecule_eval","atoms":[],"bonds":[]}}"#,
            MOLECULE_SCHEMA_V1
        );
        let err = MoleculeCache::from_snapshot_str(&wrong_kind, 16).unwrap_err();
        assert!(err.0.contains("molecule_cache"));

        let mut cache_a = MoleculeCache::with_tile_width(16, Rat::from_int(2)).unwrap();
        cache_a.set_graph_identity(
            "multi-signal-scoring-v1-synthetic".to_string(),
            Some(sha256_hex(b"graph-a-v1")),
        );
        let mut atom_a = synthetic_atom_review();
        atom_a.graph_sha256 = Some(sha256_hex(b"graph-a-v1"));
        cache_a.insert_atom(atom_a);

        let snap = cache_a.snapshot_json().to_json_string();
        let mut restored = MoleculeCache::from_snapshot_str_with_options(
            &snap,
            16,
            Some(Rat::from_int(2)),
            false,
            InMemoryTileKv::default(),
        )
        .unwrap();

        // Wrong graph_id fails closed.
        let gid_err = restored
            .validate_graph_identity("other-graph", None)
            .unwrap_err();
        assert!(gid_err.0.contains("does not match"));

        // Same graph_id but mutated file digest fails closed.
        let sha_err = restored
            .validate_graph_identity(
                "multi-signal-scoring-v1-synthetic",
                Some(&sha256_hex(b"graph-a-v2")),
            )
            .unwrap_err();
        assert!(sha_err.0.contains("graph_sha256"));

        // Programmatic cross-graph lookup also returns None (zero cross-graph poisoning).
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
        let wrong_ctx =
            MoleculeEvalContext::new(&axes, &base_p, &base_c, &outs).with_graph_id("other-graph");
        assert!(restored
            .lookup_cached(&mk_q("q-cross", 50, 30, 25, 15), &wrong_ctx)
            .unwrap()
            .is_none());
    }

    #[test]
    fn omitted_default_vs_explicit_null_and_strict_missing_never_poison_cache() {
        // Atom built with explicit limit=null (missing) -> verdict=missing_limit.
        let raw_null = r#"{
            "schema":"graphula/v1","kind":"local_cell","graph_id":"defaults-g",
            "cell_id":"sha256:null-limit","active_axes":["x"],"dimension":1,
            "point":{"x":"10"},"include_param_bounds":true,
            "fixed_params":{"limit":null},"circumstances":{"env":null},"defaulted":[],
            "outputs":{"verdict":{"value":{"status":"determined","type":"sym","value":"missing_limit"},"formula":{"status":"determined","type":"sym","value":"missing_limit"}}},
            "active_branches":[],"citations":[],
            "walls":[{"id":0,"formula":"x < 100","coeffs":{"x":"1"},"op":"<","rhs":"100","is_param_bound":false}],
            "solid_core":{"center":{"x":"10"},"linf_radius":"20","closed":true,"on_boundary":false}
        }"#;
        let raw_default = r#"{
            "schema":"graphula/v1","kind":"local_cell","graph_id":"defaults-g",
            "cell_id":"sha256:default-limit","active_axes":["x"],"dimension":1,
            "point":{"x":"10"},"include_param_bounds":true,
            "fixed_params":{"limit":"50"},"circumstances":{"env":"prod"},"defaulted":["limit","env"],
            "outputs":{"verdict":{"value":{"status":"determined","type":"sym","value":"ok_default"},"formula":{"status":"determined","type":"sym","value":"ok_default"}}},
            "active_branches":[],"citations":[],
            "walls":[{"id":0,"formula":"x < 100","coeffs":{"x":"1"},"op":"<","rhs":"100","is_param_bound":false}],
            "solid_core":{"center":{"x":"10"},"linf_radius":"20","closed":true,"on_boundary":false}
        }"#;
        struct DefaultAwareExtractor {
            null_atom: LocalCellAtom,
            default_atom: LocalCellAtom,
            calls: usize,
        }
        impl CellExtractor for DefaultAwareExtractor {
            fn extract_atom(
                &mut self,
                query: &MoleculeQuery,
            ) -> Result<LocalCellAtom, LookupError> {
                self.calls += 1;
                if matches!(query.fixed_params.get("limit"), Some(None)) {
                    Ok(self.null_atom.clone())
                } else {
                    Ok(self.default_atom.clone())
                }
            }
        }

        let mut cache = MoleculeCache::with_tile_width(16, Rat::from_int(4)).unwrap();
        let mut ext = DefaultAwareExtractor {
            null_atom: LocalCellAtom::from_json_str(raw_null).unwrap(),
            default_atom: LocalCellAtom::from_json_str(raw_default).unwrap(),
            calls: 0,
        };
        let axes = vec!["x".to_string()];
        let empty_p = BTreeMap::new();
        let empty_c = BTreeMap::new();
        let outs = vec!["verdict".to_string()];
        let defaulted_p = BTreeSet::from(["limit".to_string()]);
        let defaulted_c = BTreeSet::from(["env".to_string()]);
        let ctx = MoleculeEvalContext::new(&axes, &empty_p, &empty_c, &outs)
            .with_graph_id("defaults-g")
            .with_graph_defaults(&defaulted_p, &defaulted_c);

        // Query 1: explicit limit=null -> caches null_atom.
        let q1 = MoleculeQuery {
            id: "q-null".to_string(),
            point: BTreeMap::from([("x".to_string(), Rat::from_int(10))]),
            fixed_params: BTreeMap::from([("limit".to_string(), None)]),
            circumstances: BTreeMap::from([("env".to_string(), JsonValue::Null)]),
        };
        let r1 = cache.resolve(&q1, &ctx, &mut ext).unwrap();
        assert_eq!(
            r1.outputs["verdict"],
            AtomScalarOutcome::Sym("missing_limit".to_string())
        );

        // Query 2: omits limit & env (non-strict mode) -> MUST NOT reuse null_atom!
        let q2 = MoleculeQuery {
            id: "q-omitted".to_string(),
            point: BTreeMap::from([("x".to_string(), Rat::from_int(11))]),
            fixed_params: BTreeMap::new(),
            circumstances: BTreeMap::new(),
        };
        let r2 = cache.resolve(&q2, &ctx, &mut ext).unwrap();
        assert_eq!(r2.hit_tier, MoleculeHitTier::Miss);
        assert_eq!(
            r2.outputs["verdict"],
            AtomScalarOutcome::Sym("ok_default".to_string())
        );
        assert_eq!(ext.calls, 2);

        // Query 3: same omitted context in same pure tile -> PureTileKv hit with ok_default!
        let q3 = MoleculeQuery {
            id: "q-omitted-2".to_string(),
            point: BTreeMap::from([("x".to_string(), Rat::from_int(9))]),
            fixed_params: BTreeMap::new(),
            circumstances: BTreeMap::new(),
        };
        let r3 = cache.resolve(&q3, &ctx, &mut ext).unwrap();
        assert_eq!(r3.hit_tier, MoleculeHitTier::PureTileKv);
        assert_eq!(
            r3.outputs["verdict"],
            AtomScalarOutcome::Sym("ok_default".to_string())
        );
        assert_eq!(ext.calls, 2);
    }

    #[test]
    fn set_circumstances_are_order_insensitive_and_active_set_axes_fail_closed() {
        let raw_with_set = r#"{
            "schema":"graphula/v1","kind":"local_cell","graph_id":"set-g",
            "cell_id":"sha256:set-01","active_axes":["x"],"dimension":1,
            "point":{"x":"10"},"include_param_bounds":true,
            "fixed_params":{},"circumstances":{"tags":["pay","web"]},"defaulted":[],
            "outputs":{"verdict":{"value":{"status":"determined","type":"sym","value":"allow"},"formula":{"status":"determined","type":"sym","value":"allow"}}},
            "active_branches":[],"citations":[],
            "walls":[{"id":0,"formula":"x < 100","coeffs":{"x":"1"},"op":"<","rhs":"100","is_param_bound":false}],
            "solid_core":{"center":{"x":"10"},"linf_radius":"10","closed":true,"on_boundary":false}
        }"#;
        let mut cache = MoleculeCache::with_tile_width(8, Rat::from_int(4)).unwrap();
        cache.insert_atom(LocalCellAtom::from_json_str(raw_with_set).unwrap());

        let axes = vec!["x".to_string()];
        let empty_p = BTreeMap::new();
        let empty_c = BTreeMap::new();
        let outs = vec!["verdict".to_string()];
        let ctx = MoleculeEvalContext::new(&axes, &empty_p, &empty_c, &outs).with_graph_id("set-g");

        // Reversed tag order ["web", "pay"] matches ["pay", "web"] and stamps canonical tile!
        let q1 = MoleculeQuery {
            id: "q1".to_string(),
            point: BTreeMap::from([("x".to_string(), Rat::from_int(10))]),
            fixed_params: BTreeMap::new(),
            circumstances: BTreeMap::from([(
                "tags".to_string(),
                JsonValue::Array(vec![
                    JsonValue::Str("web".to_string()),
                    JsonValue::Str("pay".to_string()),
                ]),
            )]),
        };
        let r1 = cache.lookup_cached(&q1, &ctx).unwrap().unwrap();
        assert_eq!(r1.hit_tier, MoleculeHitTier::SolidCore);

        // Next query with ["pay", "web"] hits the SAME PureTileKv entry!
        let q2 = MoleculeQuery {
            id: "q2".to_string(),
            point: BTreeMap::from([("x".to_string(), Rat::from_int(11))]),
            fixed_params: BTreeMap::new(),
            circumstances: BTreeMap::from([(
                "tags".to_string(),
                JsonValue::Array(vec![
                    JsonValue::Str("pay".to_string()),
                    JsonValue::Str("web".to_string()),
                ]),
            )]),
        };
        let r2 = cache.lookup_cached(&q2, &ctx).unwrap().unwrap();
        assert_eq!(r2.hit_tier, MoleculeHitTier::PureTileKv);

        // Active set-valued axes fail closed so set walls are never silently dropped.
        let raw_active_set = r#"{
            "schema":"graphula/v1","kind":"local_cell","graph_id":"set-g",
            "cell_id":"sha256:set-02","active_axes":["x"],"active_set_axes":["tags"],"dimension":1,
            "point":{"x":"10"},"include_param_bounds":true,
            "fixed_params":{},"circumstances":{"tags":["pay"]},"defaulted":[],
            "outputs":{"verdict":{"value":{"status":"determined","type":"sym","value":"allow"},"formula":{"status":"determined","type":"sym","value":"allow"}}},
            "active_branches":[],"citations":[],"walls":[],
            "solid_core":{"center":{"x":"10"},"linf_radius":null,"closed":true,"on_boundary":false}
        }"#;
        let err = LocalCellAtom::from_json_str(raw_active_set).unwrap_err();
        assert!(err.0.contains("active_set_axes"));
    }

    #[test]
    fn eq_wall_never_certifies_pure_tile_and_prewarm_plus_offcenter_and_fifo_work_offline() {
        // Equality wall `x == 5` must never certify a width > 0 tile as pure.
        let eq_wall = AtomWall {
            id: 0,
            formula: "x == 5".to_string(),
            terms: vec![(0, Rat::ONE)],
            op: AtomWallOp::Eq,
            rhs: Rat::from_int(5),
            is_param_bound: false,
        };
        assert!(!eq_wall
            .contains_entire_tile(&[2], Rat::from_int(2))
            .unwrap());

        // Offline prewarm_tile_kv + off-center tile hit on non-head atom + FIFO eviction.
        let mut cache = MoleculeCache::with_tile_width(8, Rat::from_int(2)).unwrap();
        cache.set_max_tile_entries(3);
        cache.insert_atom(synthetic_atom_review()); // older (tail)
        cache.insert_atom(synthetic_atom_clear()); // newer (head)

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
        let ctx = MoleculeEvalContext::new(&axes, &base_p, &base_c, &outs)
            .with_graph_id("multi-signal-scoring-v1-synthetic");

        cache.prewarm_tile_kv(&ctx).unwrap();
        assert_eq!(cache.kv_store().len(), 2);

        // Off-center tile inside non-head `review` atom (49, 30, 25, 15) must resolve
        // in-cache WITHOUT invoking an extractor, and lazily stamp tile #3!
        let r_off = cache
            .lookup_cached(&mk_q("offcenter", 49, 30, 25, 15), &ctx)
            .unwrap()
            .expect("off-center point in cached non-head atom must hit cache");
        assert_eq!(r_off.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(cache.kv_store().len(), 3);

        // Visiting a 4th distinct tile evicts only 1 oldest tile (FIFO -> len stays 3, never wiped to 1!).
        let r_off2 = cache
            .lookup_cached(&mk_q("offcenter-2", 47, 30, 25, 15), &ctx)
            .unwrap()
            .expect("second off-center point must hit cache");
        assert_eq!(r_off2.hit_tier, MoleculeHitTier::SolidCore);
        assert_eq!(
            cache.kv_store().len(),
            3,
            "bounded FIFO eviction must evict only the oldest tile, not clear the whole KV"
        );
    }
}
