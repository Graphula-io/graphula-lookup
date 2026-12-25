use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::atlas::Atlas2D;
use crate::error::LookupError;
use crate::json::parse_json;
use crate::rational::{BigRat, Rat};

pub const RULES_SCHEMA_V1: &str = "graphula-lookup.rules/v1";

/// Normalized N-variable linear constraint `sum(coeffs[i] * x_i) <= rhs` (or `<` when `strict`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearClause {
    pub coeffs: Vec<Rat>,
    pub rhs: Rat,
    pub strict: bool,
}

impl LinearClause {
    /// Evaluate whether `point` satisfies this constraint in exact arithmetic.
    pub fn matches(&self, point: &[Rat]) -> Result<bool, LookupError> {
        if point.len() != self.coeffs.len() {
            return Err(LookupError(format!(
                "linear clause dimension mismatch: expected {}, got {}",
                self.coeffs.len(),
                point.len()
            )));
        }
        let mut acc = BigRat::from_i128(0);
        for (c, &x) in self.coeffs.iter().zip(point.iter()) {
            if !c.is_zero() && !x.is_zero() {
                let term = BigRat::from_rat(*c).mul_br(&BigRat::from_rat(x));
                acc = acc.add_br(&term);
            }
        }
        let rhs_b = BigRat::from_rat(self.rhs);
        let ord = acc.cmp_br(&rhs_b);
        Ok(if self.strict {
            ord == Ordering::Less
        } else {
            ord != Ordering::Greater
        })
    }
}

pub(crate) type VerdictPolygon2D = (String, Vec<[Rat; 2]>);
pub(crate) type StrictVerdictPolygon2D = (String, Vec<[Rat; 2]>, Vec<bool>);
pub(crate) type AdjacencyEdge2D = (usize, usize, [Rat; 2], [Rat; 2]);

/// Exact 2D half-space `a*x + b*y <= c` (or `< c` when `strict`) in arbitrary-precision rationals.
#[derive(Debug, Clone)]
pub(crate) struct HalfSpace2DBr {
    pub a: BigRat,
    pub b: BigRat,
    pub c: BigRat,
    pub strict: bool,
}

#[derive(Debug, Clone)]
pub struct RuleEntry2D {
    pub id: String,
    pub verdict: String,
    pub clauses: Vec<LinearClause>,
}

#[derive(Debug, Clone)]
pub struct RuleSpec2D {
    pub graph_id: String,
    pub output: String,
    pub axis_x: String,
    pub min_x: Rat,
    pub max_x: Rat,
    pub axis_y: String,
    pub min_y: Rat,
    pub max_y: Rat,
    pub default_verdict: String,
    pub rules: Vec<RuleEntry2D>,
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
}

enum Factor {
    Num(Rat),
    Var(usize),
}

impl<'a> Lexer<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            src: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn read_number_or_rational(&mut self) -> Result<Rat, LookupError> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.src.len()
            && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'.')
        {
            self.pos += 1;
        }
        // Check for immediate `e`/`E` scientific notation -> fail closed
        if self.pos < self.src.len() && (self.src[self.pos] == b'e' || self.src[self.pos] == b'E') {
            return Err(LookupError(
                "scientific notation is not allowed in exact rule expressions".to_string(),
            ));
        }
        let first = std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|_| LookupError("non-utf8 number in rule expression".to_string()))?;
        let first_val = Rat::parse(first)?;

        // Consume optional integer denominator `a/b` immediately if followed by digits
        let saved = self.pos;
        self.skip_ws();
        if self.pos < self.src.len() && self.src[self.pos] == b'/' {
            self.pos += 1;
            self.skip_ws();
            if self.pos < self.src.len() && self.src[self.pos].is_ascii_digit() {
                let d_start = self.pos;
                while self.pos < self.src.len()
                    && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'.')
                {
                    self.pos += 1;
                }
                let den_str = std::str::from_utf8(&self.src[d_start..self.pos])
                    .map_err(|_| LookupError("non-utf8 denominator".to_string()))?;
                let den_val = Rat::parse(den_str)?;
                return first_val.checked_div(den_val);
            }
            self.pos = saved;
        } else {
            self.pos = saved;
        }
        Ok(first_val)
    }

    fn read_factor(&mut self, axis_names: &[&str]) -> Result<Factor, LookupError> {
        self.skip_ws();
        let Some(ch) = self.src.get(self.pos).copied() else {
            return Err(LookupError("unexpected end of rule expression".to_string()));
        };
        if ch.is_ascii_digit() {
            Ok(Factor::Num(self.read_number_or_rational()?))
        } else if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = self.pos;
            while self.pos < self.src.len() {
                let b = self.src[self.pos];
                if b.is_ascii_alphanumeric() || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            let ident = std::str::from_utf8(&self.src[start..self.pos])
                .map_err(|_| LookupError("non-utf8 identifier".to_string()))?;
            let idx = axis_names
                .iter()
                .position(|&name| name == ident)
                .ok_or_else(|| LookupError(format!("unknown axis identifier '{}'", ident)))?;
            Ok(Factor::Var(idx))
        } else {
            Err(LookupError(format!(
                "unexpected token '{}' in rule expression",
                ch as char
            )))
        }
    }

    fn read_signed_term(
        &mut self,
        first_term: bool,
        axis_names: &[&str],
    ) -> Result<(Option<usize>, Rat), LookupError> {
        let mut sign = 1i128;
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
            }
            Some(b'-') => {
                self.pos += 1;
                sign = -1;
            }
            Some(_) if first_term => {}
            Some(c) => {
                return Err(LookupError(format!(
                    "expected '+' or '-' before term, got '{}'",
                    c as char
                )));
            }
            None => return Err(LookupError("empty term in rule expression".to_string())),
        }

        let mut coeff = Rat::from_int(sign);
        let mut var_idx: Option<usize> = None;

        match self.read_factor(axis_names)? {
            Factor::Num(n) => coeff = coeff.checked_mul(n)?,
            Factor::Var(v) => var_idx = Some(v),
        }

        loop {
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    match self.read_factor(axis_names)? {
                        Factor::Num(n) => coeff = coeff.checked_mul(n)?,
                        Factor::Var(v) => {
                            if var_idx.is_some() {
                                return Err(LookupError(
                                    "non-linear variable product is not supported".to_string(),
                                ));
                            }
                            var_idx = Some(v);
                        }
                    }
                }
                Some(b'/') => {
                    self.pos += 1;
                    match self.read_factor(axis_names)? {
                        Factor::Num(n) => coeff = coeff.checked_div(n)?,
                        Factor::Var(v) => {
                            return Err(LookupError(format!(
                                "division by axis '{}' is non-linear and not supported",
                                axis_names[v]
                            )));
                        }
                    }
                }
                _ => break,
            }
        }

        Ok((var_idx, coeff))
    }
}

fn parse_linear_side(s: &str, axis_names: &[&str]) -> Result<(Vec<Rat>, Rat), LookupError> {
    let mut lex = Lexer::new(s);
    if lex.peek().is_none() {
        return Err(LookupError("empty side in linear rule clause".to_string()));
    }
    let mut coeffs = vec![Rat::ZERO; axis_names.len()];
    let mut constant = Rat::ZERO;
    let mut first = true;
    while lex.peek().is_some() {
        let (var_opt, val) = lex.read_signed_term(first, axis_names)?;
        first = false;
        match var_opt {
            Some(idx) => coeffs[idx] = coeffs[idx].checked_add(val)?,
            None => constant = constant.checked_add(val)?,
        }
    }
    Ok((coeffs, constant))
}

/// Parse an exact linear inequality `lhs (<= | < | >= | >) rhs` into normalized `sum(c_i * x_i) <= rhs`.
pub(crate) fn parse_linear_clause(
    expr: &str,
    axis_names: &[&str],
) -> Result<LinearClause, LookupError> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(LookupError("empty linear rule clause".to_string()));
    }
    if trimmed.contains("==") || trimmed.contains("!=") {
        return Err(LookupError(format!(
            "unsupported equality comparator in '{}' (use <=, <, >=, or >)",
            trimmed
        )));
    }

    let (op_pos, op_len, is_ge, strict) = if let Some(p) = trimmed.find("<=") {
        (p, 2, false, false)
    } else if let Some(p) = trimmed.find(">=") {
        (p, 2, true, false)
    } else if let Some(p) = trimmed.find('<') {
        (p, 1, false, true)
    } else if let Some(p) = trimmed.find('>') {
        (p, 1, true, true)
    } else {
        return Err(LookupError(format!(
            "missing comparator (<=, <, >=, >) in '{}'",
            trimmed
        )));
    };

    let lhs_str = &trimmed[..op_pos];
    let rhs_str = &trimmed[op_pos + op_len..];
    if rhs_str.contains('<') || rhs_str.contains('>') || rhs_str.contains('=') {
        return Err(LookupError(format!(
            "multiple comparators in single clause '{}'",
            trimmed
        )));
    }

    let (lhs_c, lhs_k) = parse_linear_side(lhs_str, axis_names)?;
    let (rhs_c, rhs_k) = parse_linear_side(rhs_str, axis_names)?;

    let mut coeffs = Vec::with_capacity(axis_names.len());
    for (lc, rc) in lhs_c.iter().zip(rhs_c.iter()) {
        let diff = lc.checked_sub(*rc)?;
        coeffs.push(if is_ge { diff.checked_neg()? } else { diff });
    }
    let rhs_raw = rhs_k.checked_sub(lhs_k)?;
    let rhs = if is_ge {
        rhs_raw.checked_neg()?
    } else {
        rhs_raw
    };

    Ok(LinearClause {
        coeffs,
        rhs,
        strict,
    })
}

pub(crate) fn polygon_area2_br(poly: &[[BigRat; 2]]) -> BigRat {
    if poly.len() < 3 {
        return BigRat::from_i128(0);
    }
    let mut sum = BigRat::from_i128(0);
    for i in 0..poly.len() {
        let a = &poly[i];
        let b = &poly[(i + 1) % poly.len()];
        let term = a[0].mul_br(&b[1]).sub_br(&b[0].mul_br(&a[1]));
        sum = sum.add_br(&term);
    }
    sum
}

fn eq_point_br(a: &[BigRat; 2], b: &[BigRat; 2]) -> bool {
    a[0].cmp_br(&b[0]) == Ordering::Equal && a[1].cmp_br(&b[1]) == Ordering::Equal
}

fn simplify_polygon_br(pts: Vec<[BigRat; 2]>) -> Vec<[BigRat; 2]> {
    let mut dedup: Vec<[BigRat; 2]> = Vec::with_capacity(pts.len());
    for p in pts {
        if dedup
            .last()
            .map(|last| eq_point_br(last, &p))
            .unwrap_or(false)
        {
            continue;
        }
        dedup.push(p);
    }
    if dedup.len() > 1 && eq_point_br(&dedup[0], dedup.last().unwrap()) {
        dedup.pop();
    }
    if dedup.len() < 3 {
        return Vec::new();
    }

    // Remove strictly collinear intermediate vertices along edges.
    let mut clean: Vec<[BigRat; 2]> = Vec::with_capacity(dedup.len());
    let n = dedup.len();
    for i in 0..n {
        let prev = &dedup[(i + n - 1) % n];
        let cur = &dedup[i];
        let next = &dedup[(i + 1) % n];
        let dx1 = cur[0].sub_br(&prev[0]);
        let dy1 = cur[1].sub_br(&prev[1]);
        let dx2 = next[0].sub_br(&cur[0]);
        let dy2 = next[1].sub_br(&cur[1]);
        let cross = dx1.mul_br(&dy2).sub_br(&dy1.mul_br(&dx2));
        if !cross.is_zero() {
            clean.push(cur.clone());
        }
    }
    if clean.len() < 3 || polygon_area2_br(&clean).num.signum() <= 0 {
        return Vec::new();
    }
    clean
}

/// Exact Sutherland-Hodgman polygon clip against `a*x + b*y <= c` returning CCW non-degenerate result.
pub(crate) fn clip_polygon_halfspace(
    poly: &[[BigRat; 2]],
    a: &BigRat,
    b: &BigRat,
    c: &BigRat,
) -> Vec<[BigRat; 2]> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let eval = |p: &[BigRat; 2]| a.mul_br(&p[0]).add_br(&b.mul_br(&p[1])).sub_br(c);
    let mut dists = Vec::with_capacity(poly.len());
    for p in poly {
        dists.push(eval(p));
    }

    let mut out: Vec<[BigRat; 2]> = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let in_i = dists[i].num.signum() <= 0;
        let in_j = dists[j].num.signum() <= 0;
        if in_i {
            out.push(poly[i].clone());
            if !in_j {
                let denom = dists[i].sub_br(&dists[j]);
                if !denom.is_zero() {
                    let t = dists[i].div_br(&denom).expect("non-zero denominator");
                    let ix = poly[i][0]
                        .add_br(&poly[j][0].sub_br(&poly[i][0]).mul_br(&t))
                        .reduce();
                    let iy = poly[i][1]
                        .add_br(&poly[j][1].sub_br(&poly[i][1]).mul_br(&t))
                        .reduce();
                    out.push([ix, iy]);
                }
            }
        } else if in_j {
            let denom = dists[i].sub_br(&dists[j]);
            if !denom.is_zero() {
                let t = dists[i].div_br(&denom).expect("non-zero denominator");
                let ix = poly[i][0]
                    .add_br(&poly[j][0].sub_br(&poly[i][0]).mul_br(&t))
                    .reduce();
                let iy = poly[i][1]
                    .add_br(&poly[j][1].sub_br(&poly[i][1]).mul_br(&t))
                    .reduce();
                out.push([ix, iy]);
            }
        }
    }
    simplify_polygon_br(out)
}

/// Evaluates `rules` (plus `default_verdict`) at exact `BigRat` point `pt`, returning
/// `(winning_rule_index, verdict)` where `winning_rule_index == rules.len()` for default.
fn eval_hs_rules_br<'a>(
    rules: &'a [(String, Vec<HalfSpace2DBr>)],
    default_verdict: &'a str,
    pt: &[BigRat; 2],
) -> (usize, &'a str) {
    for (idx, (verdict, clauses)) in rules.iter().enumerate() {
        let matched = clauses.iter().all(|hs| {
            let lhs = hs.a.mul_br(&pt[0]).add_br(&hs.b.mul_br(&pt[1]));
            let ord = lhs.cmp_br(&hs.c);
            if hs.strict {
                ord == Ordering::Less
            } else {
                ord != Ordering::Greater
            }
        });
        if matched {
            return (idx, verdict.as_str());
        }
    }
    (rules.len(), default_verdict)
}

/// Canonicalizes line `a*x + b*y = c` up to positive/negative scalar multiple so duplicate
/// or opposite-orientation lines (`x <= 50` and `x >= 50`) share one canonical key.
fn canonical_line_key_br(a: &BigRat, b: &BigRat, c: &BigRat) -> Option<(BigRat, BigRat, BigRat)> {
    let norm = if !a.is_zero() {
        a.clone()
    } else if !b.is_zero() {
        b.clone()
    } else {
        return None;
    };
    let na = a.div_br(&norm).ok()?;
    let nb = b.div_br(&norm).ok()?;
    let nc = c.div_br(&norm).ok()?;
    Some((na, nb, nc))
}

/// Priority-ordered exact convex partition of `[x_min, x_max] x [y_min, y_max]` preserving
/// per-edge open/closed strictness flags when any rule uses strict inequalities (`<` or `>`).
///
/// When strict inequalities are present, splits the rectangle by every unique supporting line
/// so every emitted polygon edge is an atomic 1D arrangement edge with uniform open/closed
/// ownership determined directly by exact `BigRat` rule evaluation at its midpoint.
pub(crate) fn partition_rect_by_rules_strict(
    x_min: Rat,
    x_max: Rat,
    y_min: Rat,
    y_max: Rat,
    rules: &[(String, Vec<HalfSpace2DBr>)],
    default_verdict: &str,
) -> Result<Vec<StrictVerdictPolygon2D>, LookupError> {
    if x_min >= x_max || y_min >= y_max {
        return Err(LookupError(
            "domain bounds must satisfy min < max on both axes".to_string(),
        ));
    }
    let has_strict = rules
        .iter()
        .any(|(_, clauses)| clauses.iter().any(|hs| hs.strict));

    let rx0 = BigRat::from_rat(x_min);
    let rx1 = BigRat::from_rat(x_max);
    let ry0 = BigRat::from_rat(y_min);
    let ry1 = BigRat::from_rat(y_max);
    let rect = vec![
        [rx0.clone(), ry0.clone()],
        [rx1.clone(), ry0],
        [rx1, ry1.clone()],
        [rx0, ry1],
    ];

    if !has_strict {
        // Closed-only path: priority-ordered carving keeps minimal polygon count and exact
        // compatibility with lowest-regime-index closed-edge tie-breaking.
        let mut uncovered = vec![rect];
        let mut regimes_br: Vec<(String, Vec<[BigRat; 2]>)> = Vec::new();

        for (verdict, clauses) in rules {
            if uncovered.is_empty() {
                break;
            }
            if clauses.is_empty() {
                for poly in uncovered.drain(..) {
                    regimes_br.push((verdict.clone(), poly));
                }
                break;
            }
            let mut next_uncovered = Vec::new();
            for poly in uncovered {
                let mut inside = vec![poly];
                for hs in clauses {
                    let mut next_inside = Vec::new();
                    for piece in inside {
                        let kept = clip_polygon_halfspace(&piece, &hs.a, &hs.b, &hs.c);
                        let rej = clip_polygon_halfspace(
                            &piece,
                            &hs.a.neg_br(),
                            &hs.b.neg_br(),
                            &hs.c.neg_br(),
                        );
                        if !kept.is_empty() {
                            next_inside.push(kept);
                        }
                        if !rej.is_empty() {
                            next_uncovered.push(rej);
                        }
                    }
                    inside = next_inside;
                    if inside.is_empty() {
                        break;
                    }
                }
                for matched in inside {
                    regimes_br.push((verdict.clone(), matched));
                }
            }
            uncovered = next_uncovered;
        }
        for leftover in uncovered {
            regimes_br.push((default_verdict.to_string(), leftover));
        }

        let mut out = Vec::with_capacity(regimes_br.len());
        for (verdict, poly) in regimes_br {
            let mut verts = Vec::with_capacity(poly.len());
            for pt in poly {
                verts.push([pt[0].to_rat()?, pt[1].to_rat()?]);
            }
            let stricts = vec![false; verts.len()];
            out.push((verdict, verts, stricts));
        }
        return Ok(out);
    }

    // Strict path: collect every unique supporting line across all rule clauses and build
    // elementary convex arrangement faces so every edge has uniform open/closed ownership.
    let mut lines: Vec<(BigRat, BigRat, BigRat)> = Vec::new();
    for (_, clauses) in rules {
        for hs in clauses {
            let Some(key) = canonical_line_key_br(&hs.a, &hs.b, &hs.c) else {
                continue;
            };
            let exists = lines.iter().any(|l| {
                l.0.cmp_br(&key.0) == Ordering::Equal
                    && l.1.cmp_br(&key.1) == Ordering::Equal
                    && l.2.cmp_br(&key.2) == Ordering::Equal
            });
            if !exists {
                lines.push(key);
            }
        }
    }

    let mut cells: Vec<Vec<[BigRat; 2]>> = vec![rect];
    for (la, lb, lc) in &lines {
        let neg_a = la.neg_br();
        let neg_b = lb.neg_br();
        let neg_c = lc.neg_br();
        let mut next_cells = Vec::with_capacity(cells.len() + 8);
        for poly in cells {
            let left = clip_polygon_halfspace(&poly, la, lb, lc);
            let right = clip_polygon_halfspace(&poly, &neg_a, &neg_b, &neg_c);
            if !left.is_empty() {
                next_cells.push(left);
            }
            if !right.is_empty() {
                next_cells.push(right);
            }
        }
        cells = next_cells;
    }

    let two = BigRat::from_i128(2);
    type RankedStrictPoly = (usize, usize, String, Vec<[Rat; 2]>, Vec<bool>);
    let mut ranked: Vec<RankedStrictPoly> = Vec::with_capacity(cells.len());
    for (cell_idx, poly) in cells.into_iter().enumerate() {
        let n = poly.len();
        let n_br = BigRat::from_i128(n as i128);
        let mut sx = BigRat::from_i128(0);
        let mut sy = BigRat::from_i128(0);
        for p in &poly {
            sx = sx.add_br(&p[0]);
            sy = sy.add_br(&p[1]);
        }
        let centroid = [sx.div_br(&n_br)?, sy.div_br(&n_br)?];
        let (win_rule_idx, verdict) = eval_hs_rules_br(rules, default_verdict, &centroid);

        let mut edge_strict = Vec::with_capacity(n);
        for i in 0..n {
            let p0 = &poly[i];
            let p1 = &poly[(i + 1) % n];
            let mid = [
                p0[0].add_br(&p1[0]).div_br(&two)?,
                p0[1].add_br(&p1[1]).div_br(&two)?,
            ];
            let (_, mid_verdict) = eval_hs_rules_br(rules, default_verdict, &mid);
            edge_strict.push(mid_verdict != verdict);
        }

        let mut verts = Vec::with_capacity(n);
        for p in poly {
            verts.push([p[0].to_rat()?, p[1].to_rat()?]);
        }
        ranked.push((
            win_rule_idx,
            cell_idx,
            verdict.to_string(),
            verts,
            edge_strict,
        ));
    }

    // Order by winning rule priority so lowest-regime-index tie-breaking at shared closed
    // corners agrees with rule-table priority order.
    ranked.sort_by_key(|(rule_idx, cell_idx, _, _, _)| (*rule_idx, *cell_idx));
    Ok(ranked
        .into_iter()
        .map(|(_, _, verdict, verts, stricts)| (verdict, verts, stricts))
        .collect())
}

/// Priority-ordered exact convex partition of `[x_min, x_max] x [y_min, y_max]`.
#[allow(dead_code)]
pub(crate) fn partition_rect_by_rules(
    x_min: Rat,
    x_max: Rat,
    y_min: Rat,
    y_max: Rat,
    rules: &[(String, Vec<HalfSpace2DBr>)],
    default_verdict: &str,
) -> Result<Vec<VerdictPolygon2D>, LookupError> {
    let strict_polys =
        partition_rect_by_rules_strict(x_min, x_max, y_min, y_max, rules, default_verdict)?;
    Ok(strict_polys
        .into_iter()
        .map(|(v, pts, _)| (v, pts))
        .collect())
}

fn poly_bbox(verts: &[[Rat; 2]]) -> (Rat, Rat, Rat, Rat) {
    let mut xmin = verts[0][0];
    let mut xmax = verts[0][0];
    let mut ymin = verts[0][1];
    let mut ymax = verts[0][1];
    for v in &verts[1..] {
        xmin = xmin.min(v[0]);
        xmax = xmax.max(v[0]);
        ymin = ymin.min(v[1]);
        ymax = ymax.max(v[1]);
    }
    (xmin, xmax, ymin, ymax)
}

/// Exact collinear boundary overlap extraction across all verdict-differing polygon pairs.
pub(crate) fn extract_verdict_adjacencies(
    regimes: &[VerdictPolygon2D],
) -> Result<Vec<AdjacencyEdge2D>, LookupError> {
    let bboxes: Vec<(Rat, Rat, Rat, Rat)> = regimes.iter().map(|(_, v)| poly_bbox(v)).collect();
    let mut out = Vec::new();
    let zero = BigRat::from_i128(0);
    let one = BigRat::from_i128(1);

    for i in 0..regimes.len() {
        for j in (i + 1)..regimes.len() {
            if regimes[i].0 == regimes[j].0 {
                continue;
            }
            let (ix0, ix1, iy0, iy1) = bboxes[i];
            let (jx0, jx1, jy0, jy1) = bboxes[j];
            if ix1 < jx0 || jx1 < ix0 || iy1 < jy0 || jy1 < iy0 {
                continue;
            }

            let vi = &regimes[i].1;
            let vj = &regimes[j].1;
            for ei in 0..vi.len() {
                let a0 = [BigRat::from_rat(vi[ei][0]), BigRat::from_rat(vi[ei][1])];
                let a1 = [
                    BigRat::from_rat(vi[(ei + 1) % vi.len()][0]),
                    BigRat::from_rat(vi[(ei + 1) % vi.len()][1]),
                ];
                let dx = a1[0].sub_br(&a0[0]);
                let dy = a1[1].sub_br(&a0[1]);
                if dx.is_zero() && dy.is_zero() {
                    continue;
                }

                for ej in 0..vj.len() {
                    let b0 = [BigRat::from_rat(vj[ej][0]), BigRat::from_rat(vj[ej][1])];
                    let b1 = [
                        BigRat::from_rat(vj[(ej + 1) % vj.len()][0]),
                        BigRat::from_rat(vj[(ej + 1) % vj.len()][1]),
                    ];
                    let w0x = b0[0].sub_br(&a0[0]);
                    let w0y = b0[1].sub_br(&a0[1]);
                    let w1x = b1[0].sub_br(&a0[0]);
                    let w1y = b1[1].sub_br(&a0[1]);
                    let c0 = dx.mul_br(&w0y).sub_br(&dy.mul_br(&w0x));
                    let c1 = dx.mul_br(&w1y).sub_br(&dy.mul_br(&w1x));
                    if !c0.is_zero() || !c1.is_zero() {
                        continue;
                    }

                    let (tb0, tb1) = if !dx.is_zero() {
                        (w0x.div_br(&dx)?, w1x.div_br(&dx)?)
                    } else {
                        (w0y.div_br(&dy)?, w1y.div_br(&dy)?)
                    };
                    let (lo_b, hi_b) = if tb0.cmp_br(&tb1) != Ordering::Greater {
                        (tb0, tb1)
                    } else {
                        (tb1, tb0)
                    };
                    let t0 = if lo_b.cmp_br(&zero) == Ordering::Greater {
                        lo_b
                    } else {
                        zero.clone()
                    };
                    let t1 = if hi_b.cmp_br(&one) == Ordering::Less {
                        hi_b
                    } else {
                        one.clone()
                    };
                    if t1.cmp_br(&t0) == Ordering::Greater {
                        let p0 = [
                            a0[0].add_br(&dx.mul_br(&t0)).to_rat()?,
                            a0[1].add_br(&dy.mul_br(&t0)).to_rat()?,
                        ];
                        let p1 = [
                            a0[0].add_br(&dx.mul_br(&t1)).to_rat()?,
                            a0[1].add_br(&dy.mul_br(&t1)).to_rat()?,
                        ];
                        out.push((i, j, p0, p1));
                        break;
                    }
                }
            }
        }
    }
    Ok(out)
}

impl RuleSpec2D {
    pub fn from_auto_str(raw: &str) -> Result<Self, LookupError> {
        if raw.trim_start().starts_with('{') {
            Self::from_json_str(raw)
        } else {
            Self::from_csv_str(raw)
        }
    }

    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        let obj = val.as_obj()?;
        let schema = obj
            .get("schema")
            .ok_or_else(|| LookupError("rule spec missing 'schema'".to_string()))?
            .as_str()?;
        if schema != RULES_SCHEMA_V1 {
            return Err(LookupError(format!(
                "unsupported rule schema '{}'; expected '{}'",
                schema, RULES_SCHEMA_V1
            )));
        }
        let graph_id = obj
            .get("graph_id")
            .ok_or_else(|| LookupError("rule spec missing 'graph_id'".to_string()))?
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
            .ok_or_else(|| LookupError("rule spec missing 'default'".to_string()))?
            .as_str()?
            .to_string();

        let ax_obj = obj
            .get("axis_x")
            .ok_or_else(|| LookupError("rule spec missing 'axis_x'".to_string()))?
            .as_obj()?;
        let axis_x = ax_obj
            .get("name")
            .ok_or_else(|| LookupError("axis_x missing 'name'".to_string()))?
            .as_str()?
            .to_string();
        let min_x = ax_obj
            .get("min")
            .ok_or_else(|| LookupError("axis_x missing 'min'".to_string()))?
            .as_exact_rat()?;
        let max_x = ax_obj
            .get("max")
            .ok_or_else(|| LookupError("axis_x missing 'max'".to_string()))?
            .as_exact_rat()?;

        let ay_obj = obj
            .get("axis_y")
            .ok_or_else(|| LookupError("rule spec missing 'axis_y'".to_string()))?
            .as_obj()?;
        let axis_y = ay_obj
            .get("name")
            .ok_or_else(|| LookupError("axis_y missing 'name'".to_string()))?
            .as_str()?
            .to_string();
        let min_y = ay_obj
            .get("min")
            .ok_or_else(|| LookupError("axis_y missing 'min'".to_string()))?
            .as_exact_rat()?;
        let max_y = ay_obj
            .get("max")
            .ok_or_else(|| LookupError("axis_y missing 'max'".to_string()))?
            .as_exact_rat()?;

        if axis_x == axis_y {
            return Err(LookupError(
                "axis_x and axis_y must have distinct names".to_string(),
            ));
        }
        if min_x >= max_x || min_y >= max_y {
            return Err(LookupError("axis min must be < max".to_string()));
        }

        let rules_arr = obj
            .get("rules")
            .ok_or_else(|| LookupError("rule spec missing 'rules'".to_string()))?
            .as_arr()?;
        let axis_names = [axis_x.as_str(), axis_y.as_str()];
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
                .ok_or_else(|| LookupError("rule entry missing 'verdict'".to_string()))?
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
                    "rule '{}' must specify 'when'/'expr' or 'clauses'",
                    id
                )));
            }
            rules.push(RuleEntry2D {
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
            default_verdict,
            rules,
        })
    }

    pub fn from_csv_str(raw: &str) -> Result<Self, LookupError> {
        let mut meta: BTreeMap<String, String> = BTreeMap::new();
        let mut header_seen = false;
        let mut row_lines: Vec<&str> = Vec::new();

        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(comment) = trimmed.strip_prefix('#') {
                let c = comment.trim();
                if let Some((k, v)) = c.split_once('=') {
                    meta.insert(k.trim().to_string(), v.trim().to_string());
                }
                continue;
            }
            if !header_seen {
                header_seen = true;
                if trimmed.starts_with("rule_id") {
                    continue;
                }
            }
            row_lines.push(trimmed);
        }

        let parse_axis_meta = |key: &str| -> Result<(String, Rat, Rat), LookupError> {
            let val = meta
                .get(key)
                .ok_or_else(|| LookupError(format!("CSV missing '# {}=name:min..max'", key)))?;
            let (name, bounds) = val
                .split_once(':')
                .ok_or_else(|| LookupError(format!("invalid axis metadata '{}'", val)))?;
            let (min_s, max_s) = bounds
                .split_once("..")
                .ok_or_else(|| LookupError(format!("invalid axis range '{}'", bounds)))?;
            let min_r = Rat::parse(min_s)?;
            let max_r = Rat::parse(max_s)?;
            if min_r >= max_r {
                return Err(LookupError(format!(
                    "axis '{}' must satisfy min < max",
                    name
                )));
            }
            Ok((name.trim().to_string(), min_r, max_r))
        };

        let graph_id = meta
            .get("graph_id")
            .ok_or_else(|| LookupError("CSV missing '# graph_id=...'".to_string()))?
            .clone();
        let output = meta
            .get("output")
            .cloned()
            .unwrap_or_else(|| "verdict".to_string());
        let default_verdict = meta
            .get("default")
            .ok_or_else(|| LookupError("CSV missing '# default=...'".to_string()))?
            .clone();
        let (axis_x, min_x, max_x) = parse_axis_meta("axis_x")?;
        let (axis_y, min_y, max_y) = parse_axis_meta("axis_y")?;
        if axis_x == axis_y {
            return Err(LookupError(
                "axis_x and axis_y must have distinct names".to_string(),
            ));
        }

        let axis_names = [axis_x.as_str(), axis_y.as_str()];
        let mut rules = Vec::with_capacity(row_lines.len());
        for line in row_lines {
            let parts: Vec<&str> = line.splitn(3, ',').collect();
            if parts.len() != 3 {
                return Err(LookupError(format!(
                    "CSV rule line must have 3 columns (rule_id,verdict,expr): '{}'",
                    line
                )));
            }
            let id = parts[0].trim().trim_matches('"').to_string();
            let verdict = parts[1].trim().trim_matches('"').to_string();
            let expr_col = parts[2].trim().trim_matches('"');
            if id.is_empty() || verdict.is_empty() || expr_col.is_empty() {
                return Err(LookupError(format!("empty column in CSV rule '{}'", line)));
            }
            let mut clauses = Vec::new();
            for part in expr_col.split("&&") {
                for sub in part.split(';') {
                    if !sub.trim().is_empty() {
                        clauses.push(parse_linear_clause(sub, &axis_names)?);
                    }
                }
            }
            rules.push(RuleEntry2D {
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
            default_verdict,
            rules,
        })
    }

    pub fn eval_point(&self, x: Rat, y: Rat) -> Option<&str> {
        if x < self.min_x || x > self.max_x || y < self.min_y || y > self.max_y {
            return None;
        }
        let pt = [x, y];
        for r in &self.rules {
            if r.clauses.iter().all(|c| c.matches(&pt).unwrap_or(false)) {
                return Some(&r.verdict);
            }
        }
        Some(&self.default_verdict)
    }

    pub fn eval_point_br(&self, pt: &[BigRat; 2]) -> Option<&str> {
        let bx0 = BigRat::from_rat(self.min_x);
        let bx1 = BigRat::from_rat(self.max_x);
        let by0 = BigRat::from_rat(self.min_y);
        let by1 = BigRat::from_rat(self.max_y);
        if pt[0].cmp_br(&bx0) == Ordering::Less
            || pt[0].cmp_br(&bx1) == Ordering::Greater
            || pt[1].cmp_br(&by0) == Ordering::Less
            || pt[1].cmp_br(&by1) == Ordering::Greater
        {
            return None;
        }
        for r in &self.rules {
            let matched = r.clauses.iter().all(|c| {
                let lhs = BigRat::from_rat(c.coeffs[0])
                    .mul_br(&pt[0])
                    .add_br(&BigRat::from_rat(c.coeffs[1]).mul_br(&pt[1]));
                let ord = lhs.cmp_br(&BigRat::from_rat(c.rhs));
                if c.strict {
                    ord == Ordering::Less
                } else {
                    ord != Ordering::Greater
                }
            });
            if matched {
                return Some(&r.verdict);
            }
        }
        Some(&self.default_verdict)
    }

    pub fn compile_atlas2d(&self) -> Result<Atlas2D, LookupError> {
        let mut hs_rules = Vec::with_capacity(self.rules.len());
        for r in &self.rules {
            let mut br_clauses = Vec::with_capacity(r.clauses.len());
            let mut impossible = false;
            for c in &r.clauses {
                if c.coeffs[0].is_zero() && c.coeffs[1].is_zero() {
                    let holds = if c.strict {
                        Rat::ZERO < c.rhs
                    } else {
                        Rat::ZERO <= c.rhs
                    };
                    if !holds {
                        impossible = true;
                        break;
                    }
                    continue;
                }
                br_clauses.push(HalfSpace2DBr {
                    a: BigRat::from_rat(c.coeffs[0]),
                    b: BigRat::from_rat(c.coeffs[1]),
                    c: BigRat::from_rat(c.rhs),
                    strict: c.strict,
                });
            }
            if !impossible {
                hs_rules.push((r.verdict.clone(), br_clauses));
            }
        }

        let strict_regimes = partition_rect_by_rules_strict(
            self.min_x,
            self.max_x,
            self.min_y,
            self.max_y,
            &hs_rules,
            &self.default_verdict,
        )?;
        let adj_input: Vec<VerdictPolygon2D> = strict_regimes
            .iter()
            .map(|(v, pts, _)| (v.clone(), pts.clone()))
            .collect();
        let adjacencies = extract_verdict_adjacencies(&adj_input)?;
        let atlas = Atlas2D::from_polygons_with_options(
            self.graph_id.clone(),
            self.axis_x.clone(),
            self.axis_y.clone(),
            self.output.clone(),
            strict_regimes,
            adjacencies,
            crate::atlas::AtlasBuildOptions::default(),
        )?;
        // Always certify every 2D face, 0D vertex, and atomic 1D sub-edge (for both strict
        // and closed rule tables) so zero-area boundary-only regimes always fail closed.
        certify_atlas_against_spec(self, &atlas)?;
        Ok(atlas)
    }
}

/// Exhaustively certifies that `atlas.classify_exact_br` agrees with `spec.eval_point_br` on every
/// 2D face (centroids), every 0D vertex, and every atomic 1D arrangement sub-segment midpoint.
/// Fails closed if any rule table leaves an unrepresentable zero-area boundary-only regime
/// (for example `x < 50` + `x > 50` leaving `x == 50`, or closed `x <= 0` on domain `[0, 100]`).
fn certify_atlas_against_spec(spec: &RuleSpec2D, atlas: &Atlas2D) -> Result<(), LookupError> {
    let check_point = |pt: &[BigRat; 2]| -> Result<(), LookupError> {
        let expected = spec.eval_point_br(pt);
        let actual = atlas
            .classify_exact_br(pt)
            .map(|ri| atlas.regimes[ri].verdict.as_str());
        if actual != expected {
            let x_s = pt[0]
                .to_rat()
                .map(crate::rational::rat_to_string)
                .unwrap_or_else(|_| "<wide>".to_string());
            let y_s = pt[1]
                .to_rat()
                .map(crate::rational::rat_to_string)
                .unwrap_or_else(|_| "<wide>".to_string());
            return Err(LookupError(format!(
                "rule table leaves an unrepresentable zero-area boundary regime at ({}, {}): rule spec evaluates to {:?}, atlas evaluates to {:?}",
                x_s, y_s, expected, actual
            )));
        }
        Ok(())
    };

    let mut all_verts: Vec<[Rat; 2]> = Vec::new();
    for r in &atlas.regimes {
        // Certify 2D face interior via exact BigRat polygon centroid.
        let n = r.vertices.len() as i128;
        let mut sx = BigRat::from_i128(0);
        let mut sy = BigRat::from_i128(0);
        for &v in &r.vertices {
            sx = sx.add_br(&BigRat::from_rat(v[0]));
            sy = sy.add_br(&BigRat::from_rat(v[1]));
            all_verts.push(v);
        }
        let cx = sx.div_br(&BigRat::from_i128(n))?;
        let cy = sy.div_br(&BigRat::from_i128(n))?;
        check_point(&[cx, cy])?;
    }
    all_verts.push([spec.min_x, spec.min_y]);
    all_verts.push([spec.max_x, spec.min_y]);
    all_verts.push([spec.max_x, spec.max_y]);
    all_verts.push([spec.min_x, spec.max_y]);
    all_verts.sort();
    all_verts.dedup();

    // Certify all 0D arrangement vertices.
    for &[vx, vy] in &all_verts {
        check_point(&[BigRat::from_rat(vx), BigRat::from_rat(vy)])?;
    }

    // Certify every atomic 1D arrangement sub-edge midpoint.
    let zero = BigRat::from_i128(0);
    let one = BigRat::from_i128(1);
    let two = BigRat::from_i128(2);
    for r in &atlas.regimes {
        let nv = r.vertices.len();
        for i in 0..nv {
            let p0 = r.vertices[i];
            let p1 = r.vertices[(i + 1) % nv];
            let ax = BigRat::from_rat(p0[0]);
            let ay = BigRat::from_rat(p0[1]);
            let dx = BigRat::from_rat(p1[0]).sub_br(&ax);
            let dy = BigRat::from_rat(p1[1]).sub_br(&ay);
            if dx.is_zero() && dy.is_zero() {
                continue;
            }
            let mut ts: Vec<BigRat> = vec![zero.clone(), one.clone()];
            for &v in &all_verts {
                let wx = BigRat::from_rat(v[0]).sub_br(&ax);
                let wy = BigRat::from_rat(v[1]).sub_br(&ay);
                let cross = dx.mul_br(&wy).sub_br(&dy.mul_br(&wx));
                if !cross.is_zero() {
                    continue;
                }
                let t = if !dx.is_zero() {
                    wx.div_br(&dx)?
                } else {
                    wy.div_br(&dy)?
                };
                if t.cmp_br(&zero) == Ordering::Greater && t.cmp_br(&one) == Ordering::Less {
                    ts.push(t);
                }
            }
            ts.sort_by(|u, w| u.cmp_br(w));
            ts.dedup_by(|u, w| u.cmp_br(w) == Ordering::Equal);
            for win in ts.windows(2) {
                let t_mid = win[0].add_br(&win[1]).div_br(&two)?;
                let mx = ax.add_br(&dx.mul_br(&t_mid));
                let my = ay.add_br(&dy.mul_br(&t_mid));
                check_point(&[mx, my])?;
            }
        }
    }
    Ok(())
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
    fn csv_rule_table_matches_tiered_slo_atlas_exhaustively() {
        let csv_raw = load_fixture("tiered-slo-rules.csv");
        let spec = RuleSpec2D::from_csv_str(&csv_raw).unwrap();
        let compiled = spec.compile_atlas2d().unwrap();
        let ref_atlas = Atlas2D::from_json_str(&load_fixture("tiered-slo-atlas2d.json")).unwrap();

        assert_eq!(compiled.cliffs.len(), 6);
        for ix in (1..100).step_by(3) {
            for iy in (1..100).step_by(3) {
                let x = Rat::new(ix * 10 + 1, 10).unwrap();
                let y = Rat::new(iy * 10 + 1, 10).unwrap();
                let r_idx = compiled.classify_exact(x, y).unwrap();
                let v_compiled = &compiled.regimes[r_idx].verdict;
                let v_ref = &ref_atlas.regimes[ref_atlas.classify_exact(x, y).unwrap()].verdict;
                assert_eq!(v_compiled, v_ref, "mismatch at ({}, {})", ix, iy);
                assert_eq!(v_compiled, spec.eval_point(x, y).unwrap());
            }
        }
        // Highest-priority rule wins at boundary `error_rate_bps == 75` because partition emits rules in priority order.
        let b_idx = compiled
            .classify_exact(Rat::from_int(0), Rat::from_int(75))
            .unwrap();
        assert_eq!(compiled.regimes[b_idx].verdict, "shed");
    }

    #[test]
    fn json_rules_conjunction_and_t_junction_cliffs() {
        let raw = r#"{
          "schema": "graphula-lookup.rules/v1",
          "graph_id": "t-junction-v1",
          "output": "verdict",
          "axis_x": {"name": "x", "min": "0", "max": "100"},
          "axis_y": {"name": "y", "min": "0", "max": "100"},
          "default": "low",
          "rules": [
            {"id": "box_top", "verdict": "crit", "when": "x >= 50 && y >= 50"},
            {"id": "right_band", "verdict": "warn", "when": "x >= 50"}
          ]
        }"#;
        let spec = RuleSpec2D::from_json_str(raw).unwrap();
        let atlas = spec.compile_atlas2d().unwrap();
        // crit [50,100]x[50,100] touches low along x=50 and warn along y=50; warn touches low along x=50
        assert_eq!(atlas.cliffs.len(), 3);
        for (px, py, want) in [
            (Rat::from_int(25), Rat::from_int(25), "low"),
            (Rat::from_int(75), Rat::from_int(25), "warn"),
            (Rat::from_int(75), Rat::from_int(75), "crit"),
        ] {
            let idx = atlas.classify_exact(px, py).unwrap();
            assert_eq!(atlas.regimes[idx].verdict, want);
        }
    }

    #[test]
    fn rejects_nonlinear_unknown_axis_and_raw_json_floats() {
        assert!(parse_linear_clause("x * y <= 10", &["x", "y"]).is_err());
        assert!(parse_linear_clause("1 / x <= 2", &["x", "y"]).is_err());
        assert!(parse_linear_clause("z >= 5", &["x", "y"]).is_err());
        assert!(parse_linear_clause("1e-3 * x <= 2", &["x", "y"]).is_err());

        let raw_float_json = r#"{
          "schema": "graphula-lookup.rules/v1",
          "graph_id": "bad",
          "axis_x": {"name": "x", "min": 0.5, "max": "10"},
          "axis_y": {"name": "y", "min": "0", "max": "10"},
          "default": "ok",
          "rules": []
        }"#;
        assert!(RuleSpec2D::from_json_str(raw_float_json).is_err());
    }

    #[test]
    fn compile_atlas2d_supports_strict_inequalities_and_rejects_zero_area_gaps() {
        // 1. Diagonal strict rule `x > y`: boundary `x == y` must stay in `default` ("equal_or_low").
        let diag_csv = "\
# graph_id=strict-diag
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=equal_or_low
rule_id,verdict,expr
r0,high,x > y
";
        let diag_spec = RuleSpec2D::from_csv_str(diag_csv).unwrap();
        let diag_atlas = diag_spec.compile_atlas2d().unwrap();

        // Round-trip via JSON must preserve `edge_strict` and exact boundary classification.
        let json_str = diag_atlas.to_graphula_json().to_json_string();
        assert!(json_str.contains("\"edge_strict\""));
        let reloaded = Atlas2D::from_json_str(&json_str).unwrap();

        for a in [0, 1, 25, 50, 75, 100] {
            let r = Rat::from_int(a);
            let idx = reloaded.classify_exact(r, r).unwrap();
            assert_eq!(reloaded.regimes[idx].verdict, "equal_or_low");
            assert_eq!(diag_spec.eval_point(r, r), Some("equal_or_low"));
        }
        assert_eq!(
            reloaded.regimes[reloaded
                .classify_exact(Rat::new(501, 10).unwrap(), Rat::from_int(50))
                .unwrap()]
            .verdict,
            "high"
        );
        assert_eq!(
            reloaded.regimes[reloaded
                .classify_exact(Rat::from_int(50), Rat::new(501, 10).unwrap())
                .unwrap()]
            .verdict,
            "equal_or_low"
        );

        // Counterfactual into a strict open target regime must step strictly past the open edge
        // and certify exact membership in "high" (never stopping on x == y).
        let idx_obj = crate::index::RegimeIndex::build(reloaded, &[]);
        let cf = idx_obj
            .counterfactual(Rat::from_int(20), Rat::from_int(60), "high", 1)
            .unwrap();
        assert!(cf.certified_target_regime);
        let tp = cf.target_point.unwrap();
        let tx = Rat::parse(&tp[0]).unwrap();
        let ty = Rat::parse(&tp[1]).unwrap();
        assert!(
            tx > ty,
            "counterfactual into x > y must be strictly inside: ({}, {})",
            tx,
            ty
        );
        assert_eq!(diag_spec.eval_point(tx, ty), Some("high"));

        // 2. Partial slice right along an open boundary `x == 50` for `x < 50`:
        let open_csv = "\
# graph_id=strict-open-slice
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=ok
rule_id,verdict,expr
r0,alert,x < 50 && y > 20
";
        let open_spec = RuleSpec2D::from_csv_str(open_csv).unwrap();
        let open_atlas = open_spec.compile_atlas2d().unwrap();
        let ivs = open_atlas
            .partial_slice(crate::atlas::PartialAxis::X, Rat::from_int(50))
            .unwrap()
            .unwrap();
        assert!(
            ivs.iter().all(|iv| iv.verdict == "ok"),
            "slice at x=50 must not see strict x<50 alert regime: {:?}",
            ivs
        );
        // Check corner (50, 20), edge (25, 20), edge (50, 60), interior (25, 60)
        for (px, py, want) in [
            (50, 20, "ok"),
            (25, 20, "ok"),
            (50, 60, "ok"),
            (25, 60, "alert"),
        ] {
            let x = Rat::from_int(px);
            let y = Rat::from_int(py);
            let got = &open_atlas.regimes[open_atlas.classify_exact(x, y).unwrap()].verdict;
            assert_eq!(got, want);
            assert_eq!(open_spec.eval_point(x, y), Some(want));
        }

        // 3. Zero-area boundary-only regime (`x < 50` + `x > 50` + default on line `x == 50`) must fail closed.
        let gap_line_csv = "\
# graph_id=strict-gap-line
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=line_only
rule_id,verdict,expr
r0,low,x < 50
r1,high,x > 50
";
        let gap_line_spec = RuleSpec2D::from_csv_str(gap_line_csv).unwrap();
        let err = gap_line_spec.compile_atlas2d().unwrap_err();
        assert!(
            err.to_string().contains("zero-area"),
            "unexpected error: {}",
            err
        );

        // 4. Single uncovered 0D pinwheel corner `(50, 50)` must also fail closed.
        let pinwheel_csv = "\
# graph_id=strict-pinwheel
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=center_point
rule_id,verdict,expr
r0,q1,x < 50 && y <= 50
r1,q2,x <= 50 && y > 50
r2,q3,x > 50 && y >= 50
r3,q4,x >= 50 && y < 50
";
        let pinwheel_spec = RuleSpec2D::from_csv_str(pinwheel_csv).unwrap();
        assert!(pinwheel_spec.compile_atlas2d().is_err());

        // 5. Unsatisfiable constant rules (both closed and strict) are ignored cleanly.
        let unsat_csv = "\
# graph_id=unsat-const
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=ok
rule_id,verdict,expr
r0,impossible,x - x <= -1
r0b,impossible_strict,x - x < 0
r1,always,x - x <= 0
";
        let unsat_spec = RuleSpec2D::from_csv_str(unsat_csv).unwrap();
        let atlas = unsat_spec.compile_atlas2d().unwrap();
        let idx = atlas
            .classify_exact(Rat::from_int(50), Rat::from_int(50))
            .unwrap();
        assert_eq!(atlas.regimes[idx].verdict, "always");

        // 6. Mixed multi-clause strict/closed rules (Skeptic Counterexamples A & B):
        //    100% representable 2D partitions must compile cleanly with zero 1D holes!
        let mixed_a = "\
# graph_id=mixed-a
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=ok
rule_id,verdict,expr
r0,a,x < 50 && y < 50
r1,b,x <= 50 && y >= 50
";
        let spec_a = RuleSpec2D::from_csv_str(mixed_a).unwrap();
        let atlas_a = spec_a.compile_atlas2d().unwrap();
        for (px, py, want) in [
            (25, 25, "a"),
            (25, 50, "b"),
            (50, 50, "b"),
            (50, 75, "b"),
            (50, 25, "ok"),
            (75, 75, "ok"),
        ] {
            let x = Rat::from_int(px);
            let y = Rat::from_int(py);
            let got = &atlas_a.regimes[atlas_a.classify_exact(x, y).unwrap()].verdict;
            assert_eq!(got, want, "mixed_a mismatch at ({}, {})", px, py);
            assert_eq!(spec_a.eval_point(x, y), Some(want));
        }

        let mixed_b = r#"{
            "schema": "graphula-lookup.rules/v1",
            "graph_id": "mixed-b-json",
            "output": "verdict",
            "axis_x": {"name": "x", "min": "0", "max": "100"},
            "axis_y": {"name": "y", "min": "0", "max": "100"},
            "default": "ok",
            "rules": [
                {"id": "r0", "verdict": "a", "when": "x <= 50 && y <= 50"},
                {"id": "r1", "verdict": "b", "when": "x >= 50 && y > 50"}
            ]
        }"#;
        let spec_b = RuleSpec2D::from_json_str(mixed_b).unwrap();
        let atlas_b = spec_b.compile_atlas2d().unwrap();
        for (px, py, want) in [
            (50, 50, "a"),
            (50, 75, "b"),
            (50, 25, "a"),
            (75, 50, "ok"),
            (75, 75, "b"),
        ] {
            let x = Rat::from_int(px);
            let y = Rat::from_int(py);
            let got = &atlas_b.regimes[atlas_b.classify_exact(x, y).unwrap()].verdict;
            assert_eq!(got, want, "mixed_b mismatch at ({}, {})", px, py);
            assert_eq!(spec_b.eval_point(x, y), Some(want));
        }

        // 7. Closed zero-area boundary-only rule (`x <= 0` on domain `[0, 100]`) must fail closed.
        let closed_edge_only = "\
# graph_id=closed-zero-area
# output=verdict
# axis_x=x:0..100
# axis_y=y:0..100
# default=allow
rule_id,verdict,expr
r0,block,x <= 0
";
        let closed_spec = RuleSpec2D::from_csv_str(closed_edge_only).unwrap();
        assert!(
            closed_spec.compile_atlas2d().is_err(),
            "closed zero-area boundary rule x <= 0 must fail closed"
        );
    }
}
