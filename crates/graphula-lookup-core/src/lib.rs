pub mod atlas;
pub mod batch;
pub mod bridge;
pub mod cond3d;
pub mod diff;
pub mod error;
pub mod explorer;
pub mod index;
pub mod json;
pub mod multi;
pub mod rational;
pub mod rules;

pub use atlas::{
    Atlas2D, BoxCliffHit, BoxQueryReport, CliffEdge, HalfSpace, PartialAxis, RegimePolygon,
    SliceInterval, GRAPHULA_SCHEMA_V1,
};
pub use batch::{
    compare_feature_rows_2d, compare_feature_rows_3d, eval_feature_rows_2d, eval_feature_rows_3d,
    parse_feature_rows_jsonl, BatchCompareItem, BatchCompareReport, BatchEvalItem, BatchEvalReport,
    FeatureRowInput, FEATURE_BATCH_SCHEMA_V1,
};
pub use bridge::{mine_boundary, BoundaryMiningItem, BoundaryMiningReport, BOUNDARY_SCHEMA_V1};
pub use cond3d::{
    diff_cond3d, diff_cond3d_coords, diff_cond3d_jsonl, parse_records_3d_jsonl,
    run_cond3d_benchmark, Cond3DBenchReport, Cond3DBoxReport, Cond3DCounterfactualReport,
    Cond3DDiffReport, Cond3DFlippedRecord, Cond3DIndex, Cond3DLocateReport, Cond3DNeighbor,
    Cond3DPartialReport, Cond3DPolicyUpdateReport, Cond3DRule, Cond3DSlabFlip, Cond3DSpec,
    FastClause3D, Record3DInput, SliceInterval1D, COND3D_SCHEMA_V1,
};
pub use diff::{diff_atlases, AtlasDiffReport, FlippedRecord, FragileRecord};
pub use error::LookupError;
pub use explorer::{export_cond3d_html, export_diff_html, export_explorer_html, ExplorerOptions};
pub use index::{
    parse_records_jsonl, parse_records_jsonl_for_atlas, run_benchmark, BenchReport, CliffBandHit,
    CliffBandReport, CliffThresholdOut, CounterfactualReport, LocateReport, NeighborMatch,
    PartialIntervalOut, PartialReport, PolicyUpdateReport, RecordInput, RegimeIndex,
    RegimeStatsOut, StatsReport, LOOKUP_SCHEMA_V1,
};
pub use json::{parse_json, JsonValue, MAX_JSON_DEPTH};
pub use multi::{
    parse_multi_records_jsonl, CombineMode, MultiAtlasIndex, MultiLocateReport, MultiNeighborMatch,
    MultiRecordInput, MultiSliceResult, SliceSpec, MULTI_SCHEMA_V1,
};
pub use rational::{rat_to_string, BigInt, BigRat, BigUInt, Rat, I512, U512};
pub use rules::{LinearClause, RuleEntry2D, RuleSpec2D, RULES_SCHEMA_V1};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
