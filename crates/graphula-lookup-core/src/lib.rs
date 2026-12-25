pub mod atlas;
pub mod batch;
pub mod bridge;
pub mod calibrate;
pub mod cond3d;
pub mod diff;
pub mod error;
pub mod explorer;
pub mod extract;
pub mod index;
pub mod json;
pub mod molecule;
pub mod multi;
pub mod rational;
pub mod rules;
pub mod tiers;

pub use atlas::{
    parse_polygon_json, Atlas2D, AtlasBuildOptions, BoxCliffHit, BoxQueryReport, CliffEdge,
    ConvexQueryReport, HalfSpace, PartialAxis, RegimePolygon, SliceInterval, StrictPolygon2D,
    GRAPHULA_SCHEMA_V1,
};
pub use batch::{
    compare_feature_rows_2d, compare_feature_rows_3d, eval_feature_rows_2d, eval_feature_rows_3d,
    parse_feature_rows_jsonl, BatchCompareItem, BatchCompareReport, BatchEvalItem, BatchEvalReport,
    FeatureRowInput, FEATURE_BATCH_SCHEMA_V1,
};
pub use bridge::{mine_boundary, BoundaryMiningItem, BoundaryMiningReport, BOUNDARY_SCHEMA_V1};
pub use calibrate::{
    calibrate_2d, calibrate_3d, offset_polygon, parse_alpha, parse_cal_pairs_jsonl, CalPair,
    CalShape, Calibrate2DReport, Calibrate3DReport, CALIBRATE_SCHEMA_V1,
};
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
pub use extract::{
    extract_facets_from_text, ExtractFieldDef, ExtractReport, ExtractSchema, ExtractionSpan,
    EXTRACT_SCHEMA_V1,
};
pub use index::{
    parse_records_jsonl, parse_records_jsonl_for_atlas, run_benchmark, BenchReport, CliffBandHit,
    CliffBandReport, CliffThresholdOut, CounterfactualReport, LocateReport, NeighborMatch,
    PartialIntervalOut, PartialReport, PolicyUpdateReport, RecordInput, RegimeIndex,
    RegimeStatsOut, StatsReport, LOOKUP_SCHEMA_V1,
};
pub use json::{parse_json, JsonValue, MAX_JSON_DEPTH};
pub use molecule::{
    floor_div_rat, molecule_summary_json, parse_molecule_queries_jsonl, parse_molecule_query_line,
    sha256_hex, AtomOutputFormula, AtomScalarOutcome, AtomWall, AtomWallOp, CellExtractor,
    InMemoryTileKv, LocalCellAtom, MoleculeBond, MoleculeCache, MoleculeCacheStats,
    MoleculeContextKey, MoleculeEvalContext, MoleculeEvalReport, MoleculeHitTier, MoleculeKvStore,
    MoleculeQuery, MoleculeQueryResult, SubprocessCellExtractor, TileBucket, TileKey,
    DEFAULT_MOLECULE_CAPACITY, MOLECULE_SCHEMA_V1,
};
pub use multi::{
    parse_multi_records_jsonl, CombineMode, MultiAtlasIndex, MultiLocateReport, MultiNeighborMatch,
    MultiRecordInput, MultiSliceResult, SliceSpec, MULTI_SCHEMA_V1,
};
pub use rational::{rat_to_string, BigInt, BigRat, BigUInt, Rat, I512, U512};
pub use rules::{LinearClause, RuleEntry2D, RuleSpec2D, RULES_SCHEMA_V1};
pub use tiers::{
    eval_tier_rows_2d, eval_tier_rows_3d, parse_tier_rows_jsonl, TierCellInput, TierCodebook,
    TierEvalItem, TierEvalReport, TierInterval, TierRowInput, TIERS_SCHEMA_V1,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
