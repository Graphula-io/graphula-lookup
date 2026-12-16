use std::collections::BTreeMap;

use crate::error::LookupError;
use crate::index::RegimeIndex;
use crate::json::JsonValue;
use crate::rational::{rat_to_string, Rat};

pub const BOUNDARY_SCHEMA_V1: &str = "graphula-lookup.boundary/v1";

#[derive(Debug, Clone)]
pub struct BoundaryMiningItem {
    pub id: String,
    pub params: BTreeMap<String, String>,
    pub regime_id: usize,
    pub verdict: String,
    pub target_verdict: String,
    pub cliff_dist: f64,
    pub certified_target_regime: bool,
    pub counterfactual_params: Option<BTreeMap<String, String>>,
    pub l2_dist: Option<f64>,
    pub l1_dist: Option<f64>,
    pub same_regime_neighbor_ids: Vec<String>,
    pub target_regime_neighbor_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BoundaryMiningReport {
    pub graph_id: String,
    pub eps: String,
    pub total_band_hits: usize,
    pub mined_count: usize,
    pub certified_count: usize,
    pub items: Vec<BoundaryMiningItem>,
}

/// Mines near-cliff records and certifies exact rational counterfactuals formatted
/// cleanly for downstream `graphula-ml` hard-negative and calibration workflows.
pub fn mine_boundary(
    idx: &RegimeIndex,
    eps: Rat,
    limit: usize,
    target_verdict: Option<&str>,
    k_context: usize,
) -> Result<BoundaryMiningReport, LookupError> {
    let explicit_target = target_verdict.filter(|s| !s.is_empty());
    if let Some(tgt) = explicit_target {
        if !idx.atlas.regimes.iter().any(|r| r.verdict == tgt) {
            return Err(LookupError(format!(
                "unknown target verdict '{}' for atlas '{}'",
                tgt, idx.atlas.graph_id
            )));
        }
    }

    let band = idx.cliff_band(eps, limit)?;
    let axis_x = idx.atlas.axis_x.clone();
    let axis_y = idx.atlas.axis_y.clone();

    let mut certified_count = 0usize;
    let mut items = Vec::with_capacity(band.hits.len());

    for hit in &band.hits {
        let rx = Rat::parse(&hit.x)?;
        let ry = Rat::parse(&hit.y)?;
        let tgt = explicit_target.unwrap_or(&hit.target_verdict);

        let mut params = BTreeMap::new();
        params.insert(axis_x.clone(), hit.x.clone());
        params.insert(axis_y.clone(), hit.y.clone());

        let loc = idx.locate(rx, ry, k_context, None);
        let same_ids: Vec<String> = loc.neighbors.into_iter().map(|n| n.id).collect();

        let cf = idx.counterfactual(rx, ry, tgt, k_context)?;
        if cf.certified_target_regime {
            certified_count += 1;
        }
        let counterfactual_params = cf.target_point.map(|[tx, ty]| {
            let mut cm = BTreeMap::new();
            cm.insert(axis_x.clone(), tx);
            cm.insert(axis_y.clone(), ty);
            cm
        });
        let target_ids: Vec<String> = cf.neighbors.into_iter().map(|n| n.id).collect();

        items.push(BoundaryMiningItem {
            id: hit.id.clone(),
            params,
            regime_id: hit.regime_id,
            verdict: hit.verdict.clone(),
            target_verdict: tgt.to_string(),
            cliff_dist: hit.cliff_dist,
            certified_target_regime: cf.certified_target_regime,
            counterfactual_params,
            l2_dist: cf.l2_dist,
            l1_dist: cf.l1_dist,
            same_regime_neighbor_ids: same_ids,
            target_regime_neighbor_ids: target_ids,
        });
    }

    Ok(BoundaryMiningReport {
        graph_id: idx.atlas.graph_id.clone(),
        eps: rat_to_string(eps),
        total_band_hits: band.total_hits,
        mined_count: items.len(),
        certified_count,
        items,
    })
}

impl BoundaryMiningItem {
    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(BOUNDARY_SCHEMA_V1.to_string()),
        );
        m.insert("id".to_string(), JsonValue::Str(self.id.clone()));
        let pm: BTreeMap<String, JsonValue> = self
            .params
            .iter()
            .map(|(k, v)| (k.clone(), JsonValue::Str(v.clone())))
            .collect();
        m.insert("params".to_string(), JsonValue::Object(pm));
        m.insert(
            "regime_id".to_string(),
            JsonValue::Int(self.regime_id as i128),
        );
        m.insert("verdict".to_string(), JsonValue::Str(self.verdict.clone()));
        m.insert(
            "target_verdict".to_string(),
            JsonValue::Str(self.target_verdict.clone()),
        );
        m.insert(
            "cliff_dist".to_string(),
            JsonValue::RawFloat(format!("{:.6}", self.cliff_dist)),
        );
        m.insert(
            "certified_target_regime".to_string(),
            JsonValue::Bool(self.certified_target_regime),
        );
        m.insert(
            "counterfactual_params".to_string(),
            match &self.counterfactual_params {
                Some(cm) => JsonValue::Object(
                    cm.iter()
                        .map(|(k, v)| (k.clone(), JsonValue::Str(v.clone())))
                        .collect(),
                ),
                None => JsonValue::Null,
            },
        );
        m.insert(
            "l2_dist".to_string(),
            match self.l2_dist {
                Some(d) => JsonValue::RawFloat(format!("{:.6}", d)),
                None => JsonValue::Null,
            },
        );
        m.insert(
            "l1_dist".to_string(),
            match self.l1_dist {
                Some(d) => JsonValue::RawFloat(format!("{:.6}", d)),
                None => JsonValue::Null,
            },
        );
        m.insert(
            "same_regime_neighbor_ids".to_string(),
            JsonValue::Array(
                self.same_regime_neighbor_ids
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        m.insert(
            "target_regime_neighbor_ids".to_string(),
            JsonValue::Array(
                self.target_regime_neighbor_ids
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        JsonValue::Object(m)
    }
}

impl BoundaryMiningReport {
    pub fn to_jsonl(&self) -> String {
        let mut out = String::new();
        for item in &self.items {
            out.push_str(&item.to_json().to_json_string());
            out.push('\n');
        }
        out
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(BOUNDARY_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("mine_boundary".to_string()),
        );
        m.insert(
            "graph_id".to_string(),
            JsonValue::Str(self.graph_id.clone()),
        );
        m.insert("eps".to_string(), JsonValue::Str(self.eps.clone()));
        m.insert(
            "total_band_hits".to_string(),
            JsonValue::Int(self.total_band_hits as i128),
        );
        m.insert(
            "mined_count".to_string(),
            JsonValue::Int(self.mined_count as i128),
        );
        m.insert(
            "certified_count".to_string(),
            JsonValue::Int(self.certified_count as i128),
        );
        m.insert(
            "items".to_string(),
            JsonValue::Array(self.items.iter().map(BoundaryMiningItem::to_json).collect()),
        );
        JsonValue::Object(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas::Atlas2D;
    use crate::index::parse_records_jsonl;
    use std::path::PathBuf;

    fn load_fixture(name: &str) -> String {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join(name);
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn mine_boundary_emits_exact_certified_jsonl_and_supports_target_override() {
        let atlas = Atlas2D::from_json_str(&load_fixture("tiered-slo-atlas2d.json")).unwrap();
        let records = parse_records_jsonl(&load_fixture("sample-records.jsonl")).unwrap();
        let idx = RegimeIndex::build(atlas, &records);

        let rep = mine_boundary(&idx, Rat::from_int(5), 10, None, 3).unwrap();
        assert!(rep.total_band_hits >= rep.mined_count);
        assert!(rep.mined_count > 0);
        assert_eq!(rep.certified_count, rep.mined_count);
        for item in &rep.items {
            assert!(item.certified_target_regime);
            let cf = item.counterfactual_params.as_ref().unwrap();
            for v in item.params.values().chain(cf.values()) {
                assert!(Rat::parse(v).is_ok());
            }
        }
        let jsonl = rep.to_jsonl();
        assert_eq!(jsonl.lines().count(), rep.mined_count);
        for ln in jsonl.lines() {
            assert!(ln.contains(BOUNDARY_SCHEMA_V1));
        }

        let ovr = mine_boundary(&idx, Rat::from_int(5), 5, Some("shed"), 2).unwrap();
        assert!(ovr.items.iter().all(|it| it.target_verdict == "shed"));

        assert!(mine_boundary(&idx, Rat::from_int(5), 5, Some("nonexistent"), 2).is_err());
    }
}
