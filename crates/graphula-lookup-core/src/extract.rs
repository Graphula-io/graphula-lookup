use std::collections::BTreeMap;

use crate::batch::FeatureRowInput;
use crate::error::LookupError;
use crate::json::{parse_json, JsonValue};
use crate::rational::{rat_to_string, Rat};

pub const EXTRACT_SCHEMA_V1: &str = "graphula-lookup.extract/v1";

#[derive(Debug, Clone)]
pub struct ExtractFieldDef {
    pub name: String,
    pub aliases: Vec<String>,
    pub units: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ExtractSchema {
    pub fields: Vec<ExtractFieldDef>,
}

impl ExtractSchema {
    pub fn from_json_str(raw: &str) -> Result<Self, LookupError> {
        let val = parse_json(raw)?;
        let obj = val.as_obj()?;
        if let Some(s) = obj.get("schema") {
            let s_str = s.as_str()?;
            if s_str != EXTRACT_SCHEMA_V1 {
                return Err(LookupError(format!(
                    "unsupported extract schema '{}' (expected '{}')",
                    s_str, EXTRACT_SCHEMA_V1
                )));
            }
        }
        let arr = obj
            .get("fields")
            .ok_or_else(|| LookupError("extract schema missing 'fields'".to_string()))?
            .as_arr()?;
        let mut fields = Vec::with_capacity(arr.len());
        for (i, item) in arr.iter().enumerate() {
            let fobj = item
                .as_obj()
                .map_err(|e| LookupError(format!("extract field[{}]: {}", i, e)))?;
            let name = fobj
                .get("name")
                .ok_or_else(|| LookupError(format!("extract field[{}] missing 'name'", i)))?
                .as_str()?
                .trim()
                .to_string();
            if name.is_empty() {
                return Err(LookupError(format!(
                    "extract field[{}] name must be non-empty",
                    i
                )));
            }
            let mut aliases = Vec::new();
            if let Some(av) = fobj.get("aliases") {
                for a in av.as_arr()? {
                    let s = a.as_str()?.trim().to_ascii_lowercase();
                    if !s.is_empty() {
                        aliases.push(s);
                    }
                }
            }
            if !aliases.iter().any(|a| a == &name.to_ascii_lowercase()) {
                aliases.push(name.to_ascii_lowercase());
            }
            let mut units = Vec::new();
            if let Some(uv) = fobj.get("units") {
                for u in uv.as_arr()? {
                    let s = u.as_str()?.trim().to_ascii_lowercase();
                    if !s.is_empty() {
                        units.push(s);
                    }
                }
            }
            // Match longer units first when stripping suffixes.
            units.sort_by_key(|a| std::cmp::Reverse(a.len()));
            fields.push(ExtractFieldDef {
                name,
                aliases,
                units,
            });
        }
        Ok(Self { fields })
    }

    fn match_alias(&self, key: &str) -> Option<&ExtractFieldDef> {
        let norm = key.trim().to_ascii_lowercase();
        let norm_us = norm.replace([' ', '-'], "_");
        self.fields.iter().find(|f| {
            f.aliases
                .iter()
                .any(|a| a == &norm || a.replace([' ', '-'], "_") == norm_us)
        })
    }
}

#[derive(Debug, Clone)]
pub struct ExtractionSpan {
    pub field: String,
    pub source_kind: String,
    pub byte_start: usize,
    pub byte_end: usize,
    pub quote: String,
    pub value: Option<Rat>,
    pub uncertainty: Rat,
}

impl ExtractionSpan {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("field".to_string(), JsonValue::Str(self.field.clone()));
        m.insert(
            "source_kind".to_string(),
            JsonValue::Str(self.source_kind.clone()),
        );
        m.insert(
            "byte_start".to_string(),
            JsonValue::Int(self.byte_start as i128),
        );
        m.insert(
            "byte_end".to_string(),
            JsonValue::Int(self.byte_end as i128),
        );
        m.insert("quote".to_string(), JsonValue::Str(self.quote.clone()));
        m.insert(
            "value".to_string(),
            match self.value {
                Some(v) => JsonValue::Str(rat_to_string(v)),
                None => JsonValue::Null,
            },
        );
        m.insert(
            "uncertainty".to_string(),
            JsonValue::Str(rat_to_string(self.uncertainty)),
        );
        JsonValue::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct ExtractReport {
    pub id: String,
    pub feature_row: FeatureRowInput,
    pub provenance: Vec<ExtractionSpan>,
    pub conflicts: Vec<String>,
    pub extracted_count: usize,
    pub missing_count: usize,
}

impl ExtractReport {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(EXTRACT_SCHEMA_V1.to_string()),
        );
        m.insert("kind".to_string(), JsonValue::Str("extract".to_string()));
        m.insert("id".to_string(), JsonValue::Str(self.id.clone()));

        let mut row_obj = BTreeMap::new();
        row_obj.insert(
            "id".to_string(),
            JsonValue::Str(self.feature_row.id.clone()),
        );
        let mut params_obj = BTreeMap::new();
        for (k, v) in &self.feature_row.params {
            params_obj.insert(
                k.clone(),
                match v {
                    Some(r) => JsonValue::Str(rat_to_string(*r)),
                    None => JsonValue::Null,
                },
            );
        }
        row_obj.insert("params".to_string(), JsonValue::Object(params_obj));
        if !self.feature_row.uncertainty.is_empty() {
            let mut unc_obj = BTreeMap::new();
            for (k, v) in &self.feature_row.uncertainty {
                unc_obj.insert(k.clone(), JsonValue::Str(rat_to_string(*v)));
            }
            row_obj.insert("uncertainty".to_string(), JsonValue::Object(unc_obj));
        }
        m.insert("feature_row".to_string(), JsonValue::Object(row_obj));
        m.insert(
            "provenance".to_string(),
            JsonValue::Array(
                self.provenance
                    .iter()
                    .map(ExtractionSpan::to_json)
                    .collect(),
            ),
        );
        m.insert(
            "conflicts".to_string(),
            JsonValue::Array(self.conflicts.iter().cloned().map(JsonValue::Str).collect()),
        );
        m.insert(
            "extracted_count".to_string(),
            JsonValue::Int(self.extracted_count as i128),
        );
        m.insert(
            "missing_count".to_string(),
            JsonValue::Int(self.missing_count as i128),
        );
        JsonValue::Object(m)
    }
}

fn strip_units<'a>(raw: &'a str, units: &[String]) -> &'a str {
    let t = raw.trim();
    let low = t.to_ascii_lowercase();
    for u in units {
        if low.ends_with(u.as_str()) {
            let cut = t.len() - u.len();
            if t.is_char_boundary(cut) {
                return t[..cut].trim();
            }
        }
    }
    t
}

fn is_missing_token(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "" | "null" | "n/a" | "na" | "unknown" | "none" | "?" | "-" | "unreported" | "missing"
    )
}

enum ParsedExpr {
    Missing,
    Value(Rat, Rat),
}

fn parse_value_expr(raw: &str, units: &[String]) -> Option<ParsedExpr> {
    let cleaned = raw.trim().trim_end_matches(['.', ';', ',']);
    if is_missing_token(cleaned) {
        return Some(ParsedExpr::Missing);
    }

    // Uncertainty syntax: "<num> +/- <unc>" or "<num> ± <unc>"
    for sep in ["+/-", "±"] {
        if let Some(pos) = cleaned.find(sep) {
            let lhs = strip_units(&cleaned[..pos], units);
            let rhs = strip_units(&cleaned[pos + sep.len()..], units);
            let val = Rat::parse(lhs).ok()?;
            let unc = Rat::parse(rhs).ok()?;
            if unc < Rat::ZERO {
                return None;
            }
            return Some(ParsedExpr::Value(val, unc));
        }
    }

    // Range syntax: "<lo>..<hi>" or "<lo>-<hi>" (skip leading sign at index 0)
    if let Some(pos) = cleaned.find("..") {
        let lo_s = strip_units(&cleaned[..pos], units);
        let hi_s = strip_units(&cleaned[pos + 2..], units);
        let lo = Rat::parse(lo_s).ok()?;
        let hi = Rat::parse(hi_s).ok()?;
        if lo > hi {
            return None;
        }
        let two = Rat::from_int(2);
        let mid = lo.checked_add(hi).ok()?.checked_div(two).ok()?;
        let half = hi.checked_sub(lo).ok()?.checked_div(two).ok()?;
        return Some(ParsedExpr::Value(mid, half));
    }
    if cleaned.len() >= 3 {
        if let Some(rel) = cleaned[1..].find('-') {
            let pos = rel + 1;
            let lo_s = strip_units(&cleaned[..pos], units);
            let hi_s = strip_units(&cleaned[pos + 1..], units);
            if let (Ok(lo), Ok(hi)) = (Rat::parse(lo_s), Rat::parse(hi_s)) {
                if lo <= hi {
                    let two = Rat::from_int(2);
                    let mid = lo.checked_add(hi).ok()?.checked_div(two).ok()?;
                    let half = hi.checked_sub(lo).ok()?.checked_div(two).ok()?;
                    return Some(ParsedExpr::Value(mid, half));
                }
            }
        }
    }

    // Single exact rational with optional unit suffix.
    let num_s = strip_units(cleaned, units);
    let val = Rat::parse(num_s).ok()?;
    Some(ParsedExpr::Value(val, Rat::ZERO))
}

#[allow(clippy::too_many_arguments)]
fn push_verified_span(
    text: &str,
    spans: &mut Vec<ExtractionSpan>,
    field: &str,
    source_kind: &str,
    byte_start: usize,
    byte_end: usize,
    value: Option<Rat>,
    uncertainty: Rat,
) -> Result<(), LookupError> {
    let slice = text.get(byte_start..byte_end).ok_or_else(|| {
        LookupError(format!(
            "internal provenance slice out of bounds [{}..{}] for field '{}'",
            byte_start, byte_end, field
        ))
    })?;
    spans.push(ExtractionSpan {
        field: field.to_string(),
        source_kind: source_kind.to_string(),
        byte_start,
        byte_end,
        quote: slice.to_string(),
        value,
        uncertainty,
    });
    Ok(())
}

fn split_md_cells_with_offsets(line: &str, line_start: usize) -> Vec<(usize, usize, &str)> {
    let mut cells = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'|' {
        return cells;
    }
    i += 1; // skip leading '|'
    let mut seg_start = i;
    while i <= bytes.len() {
        if i == bytes.len() || bytes[i] == b'|' {
            let seg = &line[seg_start..i];
            let trim_l = seg.len() - seg.trim_start().len();
            let trim_r = seg.trim_end().len();
            if trim_l <= trim_r {
                let abs_s = line_start + seg_start + trim_l;
                let abs_e = line_start + seg_start + trim_r;
                cells.push((abs_s, abs_e, &seg[trim_l..trim_r]));
            }
            seg_start = i + 1;
        }
        i += 1;
    }
    // Drop empty trailing segment after closing '|'
    if let Some((_, _, txt)) = cells.last() {
        if txt.is_empty() {
            cells.pop();
        }
    }
    cells
}

fn is_md_separator_row(line: &str) -> bool {
    let t = line.trim();
    if !t.starts_with('|') {
        return false;
    }
    let inner = t.trim_matches('|');
    if inner.trim().is_empty() {
        return false;
    }
    inner.split('|').all(|cell| {
        let c = cell.trim().trim_matches(':');
        !c.is_empty() && c.chars().all(|ch| ch == '-')
    })
}

/// Pure-Rust zero-dependency deterministic facet extractor for Markdown tables and key-value text.
/// Preserves exact byte-offset quote spans and converts multi-mention conflicts into enclosing intervals.
pub fn extract_facets_from_text(
    id: &str,
    text: &str,
    schema: &ExtractSchema,
) -> Result<ExtractReport, LookupError> {
    if id.trim().is_empty() {
        return Err(LookupError("extract id must be non-empty".to_string()));
    }

    // Collect `(line_byte_start, line_str_without_newline)` preserving exact offsets.
    let mut lines: Vec<(usize, &str)> = Vec::new();
    let mut pos = 0usize;
    for chunk in text.split('\n') {
        let clean = chunk.strip_suffix('\r').unwrap_or(chunk);
        lines.push((pos, clean));
        pos += chunk.len() + 1;
    }

    let mut spans: Vec<ExtractionSpan> = Vec::new();
    let mut consumed_lines = vec![false; lines.len()];

    // Pass 1: Markdown tables (header | sep | data...)
    let mut li = 0usize;
    while li + 2 < lines.len() {
        let (h_start, h_line) = lines[li];
        let (_, s_line) = lines[li + 1];
        if h_line.trim_start().starts_with('|') && is_md_separator_row(s_line) {
            let hdr_cells = split_md_cells_with_offsets(h_line, h_start);
            let col_fields: Vec<Option<&ExtractFieldDef>> = hdr_cells
                .iter()
                .map(|&(_, _, hdr)| schema.match_alias(hdr))
                .collect();
            if col_fields.iter().any(Option::is_some) {
                consumed_lines[li] = true;
                consumed_lines[li + 1] = true;
                let mut di = li + 2;
                while di < lines.len() && lines[di].1.trim_start().starts_with('|') {
                    consumed_lines[di] = true;
                    let (d_start, d_line) = lines[di];
                    let data_cells = split_md_cells_with_offsets(d_line, d_start);
                    for (ci, maybe_field) in col_fields.iter().enumerate() {
                        let Some(field) = maybe_field else {
                            continue;
                        };
                        let Some(&(cs, ce, cell_txt)) = data_cells.get(ci) else {
                            continue;
                        };
                        if let Some(parsed) = parse_value_expr(cell_txt, &field.units) {
                            match parsed {
                                ParsedExpr::Missing => {
                                    push_verified_span(
                                        text,
                                        &mut spans,
                                        &field.name,
                                        "markdown_table",
                                        cs,
                                        ce,
                                        None,
                                        Rat::ZERO,
                                    )?;
                                }
                                ParsedExpr::Value(val, unc) => {
                                    push_verified_span(
                                        text,
                                        &mut spans,
                                        &field.name,
                                        "markdown_table",
                                        cs,
                                        ce,
                                        Some(val),
                                        unc,
                                    )?;
                                }
                            }
                        }
                    }
                    di += 1;
                }
                li = di;
                continue;
            }
        }
        li += 1;
    }

    // Pass 2: Key-value / inline segments split by ';' or ','
    for (idx, &(line_start, line)) in lines.iter().enumerate() {
        if consumed_lines[idx] {
            continue;
        }
        let mut seg_offset = 0usize;
        for seg in line.split([';', ',']) {
            let abs_seg_start = line_start + seg_offset;
            seg_offset += seg.len() + 1;
            // Support prefixed prose before key-value separator (e.g. "Update: trust = 70").
            let mut matched: Option<(&ExtractFieldDef, usize)> = None;
            for (ci, ch) in seg.char_indices() {
                if ch != ':' && ch != '=' {
                    continue;
                }
                let raw_key = &seg[..ci];
                let key_trim = raw_key.trim().trim_start_matches(['-', '*', '#', '>', ' ']);
                if let Some(f) = schema.match_alias(key_trim) {
                    matched = Some((f, ci));
                    break;
                }
                let raw_key_trim = raw_key.trim_end();
                if let Some(sub_pos) = raw_key_trim.rfind([':', ' ', '\t']) {
                    let tail = raw_key_trim[sub_pos + 1..].trim();
                    if let Some(f) = schema.match_alias(tail) {
                        matched = Some((f, ci));
                        break;
                    }
                }
            }
            let Some((field, si)) = matched else {
                continue;
            };
            let raw_val = &seg[si + 1..];
            let val_lead = raw_val.len() - raw_val.trim_start().len();
            let val_trim = raw_val.trim();
            if val_trim.is_empty() {
                continue;
            }
            let val_abs_start = abs_seg_start + si + 1 + val_lead;
            let val_abs_end = val_abs_start + val_trim.len();
            if let Some(parsed) = parse_value_expr(val_trim, &field.units) {
                match parsed {
                    ParsedExpr::Missing => {
                        push_verified_span(
                            text,
                            &mut spans,
                            &field.name,
                            "key_value",
                            val_abs_start,
                            val_abs_end,
                            None,
                            Rat::ZERO,
                        )?;
                    }
                    ParsedExpr::Value(val, unc) => {
                        push_verified_span(
                            text,
                            &mut spans,
                            &field.name,
                            "key_value",
                            val_abs_start,
                            val_abs_end,
                            Some(val),
                            unc,
                        )?;
                    }
                }
            }
        }
    }

    // Aggregate spans per schema field with conflict-to-interval soundness.
    let mut params: BTreeMap<String, Option<Rat>> = BTreeMap::new();
    let mut uncertainty: BTreeMap<String, Rat> = BTreeMap::new();
    let mut conflicts: Vec<String> = Vec::new();
    let mut extracted_count = 0usize;
    let mut missing_count = 0usize;

    for f in &schema.fields {
        let mut obs: Vec<(Rat, Rat)> = Vec::new();
        for sp in &spans {
            if sp.field == f.name {
                if let Some(v) = sp.value {
                    obs.push((v, sp.uncertainty));
                }
            }
        }
        if obs.is_empty() {
            params.insert(f.name.clone(), None);
            missing_count += 1;
            continue;
        }
        extracted_count += 1;
        let first = obs[0];
        if obs.len() == 1 || obs.iter().all(|&o| o == first) {
            params.insert(f.name.clone(), Some(first.0));
            if first.1 > Rat::ZERO {
                uncertainty.insert(f.name.clone(), first.1);
            }
        } else {
            conflicts.push(f.name.clone());
            let mut lo = obs[0].0.checked_sub(obs[0].1)?;
            let mut hi = obs[0].0.checked_add(obs[0].1)?;
            for &(v, u) in &obs[1..] {
                let vlo = v.checked_sub(u)?;
                let vhi = v.checked_add(u)?;
                if vlo < lo {
                    lo = vlo;
                }
                if vhi > hi {
                    hi = vhi;
                }
            }
            let two = Rat::from_int(2);
            let mid = lo.checked_add(hi)?.checked_div(two)?;
            let half = hi.checked_sub(lo)?.checked_div(two)?;
            params.insert(f.name.clone(), Some(mid));
            if half > Rat::ZERO {
                uncertainty.insert(f.name.clone(), half);
            }
        }
    }

    let feature_row = FeatureRowInput {
        id: id.to_string(),
        circumstances: BTreeMap::new(),
        params,
        uncertainty,
    };

    Ok(ExtractReport {
        id: id.to_string(),
        feature_row,
        provenance: spans,
        conflicts,
        extracted_count,
        missing_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_schema() -> ExtractSchema {
        ExtractSchema::from_json_str(
            r#"{
  "schema": "graphula-lookup.extract/v1",
  "fields": [
    {"name": "source_trust", "aliases": ["source_trust", "trust"], "units": ["%", "pts"]},
    {"name": "velocity", "aliases": ["velocity", "momentum"], "units": ["%", "/hr"]},
    {"name": "age_hours", "aliases": ["age_hours", "age"], "units": ["hours", "hrs", "hr", "h"]}
  ]
}"#,
        )
        .unwrap()
    }

    #[test]
    fn extract_markdown_table_kv_provenance_and_missing_null() {
        let doc = "| metric | trust | velocity | age |\n| --- | --- | --- | --- |\n| wire | 75 pts | n/a | 12 hours |\n";
        let rep = extract_facets_from_text("d1", doc, &test_schema()).unwrap();
        assert_eq!(rep.extracted_count, 2);
        assert_eq!(rep.missing_count, 1);
        assert_eq!(
            rep.feature_row.params["source_trust"],
            Some(Rat::from_int(75))
        );
        assert_eq!(rep.feature_row.params["velocity"], None);
        assert_eq!(rep.feature_row.params["age_hours"], Some(Rat::from_int(12)));
        assert!(rep.conflicts.is_empty());
        for sp in &rep.provenance {
            assert_eq!(&doc[sp.byte_start..sp.byte_end], sp.quote.as_str());
        }
    }

    #[test]
    fn extract_conflict_widens_interval_and_preserves_all_spans() {
        let doc = "trust: 60 +/- 2, velocity: 50..60, age: 4h\nUpdate: trust = 70\n";
        let rep = extract_facets_from_text("d2", doc, &test_schema()).unwrap();
        assert_eq!(rep.conflicts, vec!["source_trust"]);
        // [60-2, 70] = [58, 70] -> mid 64, half 6
        assert_eq!(
            rep.feature_row.params["source_trust"],
            Some(Rat::from_int(64))
        );
        assert_eq!(
            rep.feature_row.uncertainty["source_trust"],
            Rat::from_int(6)
        );
        // 50..60 -> mid 55, half 5
        assert_eq!(rep.feature_row.params["velocity"], Some(Rat::from_int(55)));
        assert_eq!(rep.feature_row.uncertainty["velocity"], Rat::from_int(5));
        for sp in &rep.provenance {
            assert_eq!(&doc[sp.byte_start..sp.byte_end], sp.quote.as_str());
        }
    }
}
