#ifndef GRAPHULA_LOOKUP_H
#define GRAPHULA_LOOKUP_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Opaque indexed 2D policy atlas handle. */
typedef struct GlIndex GlIndex;

/** Raw nearest-neighbor tuple returned by zero-alloc k-NN APIs. */
typedef struct GlRawNeighbor {
    double dist_sq;
    uint32_t rec_idx;
    uint32_t _pad;
} GlRawNeighbor;

/** Allocates an 8-byte aligned byte buffer (useful inside wasm32 guests). */
uint8_t *gl_alloc(size_t len);

/** Frees a byte buffer previously returned by gl_alloc. */
void gl_dealloc(uint8_t *ptr, size_t len);

/** Frees a NUL-terminated JSON string returned by gl_index_*_json APIs. */
void gl_string_free(char *ptr);

/** Returns the byte length (excluding NUL) of a C string, or 0 for NULL. */
size_t gl_cstr_len(const char *ptr);

/**
 * Error reporting & ownership:
 * - Error state from failed FFI calls is stored in thread-local storage
 *   (`gl_last_error_ptr` / `gl_last_error_len`) on the calling thread and cleared
 *   before every API invocation on that thread.
 * - Any non-NULL `char *` returned by `*_json` / `gl_cond3d_diff_rational_arrays`
 *   is owned by the caller and MUST be freed once via `gl_string_free`.
 * - Any non-NULL `GlIndex *` or `GlCond3DIndex *` handle MUST be freed once via
 *   `gl_index_free` or `gl_cond3d_index_free`.
 * - Output buffers passed to zero-allocation batch APIs (`out_regime_ids`,
 *   `out_verdict_ids`, `out_counts`, `out_neighbors`) MUST NOT alias input arrays.
 */
/** Returns byte length (excluding NUL) of the last thread-local error, or 0 if none. */
size_t gl_last_error_len(void);

/**
 * Returns a NUL-terminated thread-local error message pointer (empty string if none).
 * The returned pointer remains valid until the next FFI call on the same thread.
 */
const char *gl_last_error_ptr(void);

/**
 * Builds a GlIndex from UTF-8 graphula/v1 atlas JSON bytes and optional UTF-8
 * JSONL record bytes (records_len == 0 builds an empty-records index).
 * Returns NULL on error (details in gl_last_error_ptr()).
 */
GlIndex *gl_index_new(
    const uint8_t *atlas_ptr,
    size_t atlas_len,
    const uint8_t *records_ptr,
    size_t records_len
);

/**
 * Builds a GlIndex from UTF-8 atlas JSON bytes and parallel rational coordinate
 * arrays (x_num[i]/x_den[i], y_num[i]/y_den[i]) with denominators > 0.
 * Assigns synthetic r_<idx> record IDs. Returns NULL on error.
 */
GlIndex *gl_index_new_rational_arrays(
    const uint8_t *atlas_ptr,
    size_t atlas_len,
    const int64_t *x_num,
    const int64_t *x_den,
    const int64_t *y_num,
    const int64_t *y_den,
    size_t n_records
);

/** Frees a GlIndex handle created by gl_index_new*. Safe to call with NULL. */
void gl_index_free(GlIndex *handle);

/**
 * Exact rational classification without allocating.
 * Returns >= 0 regime index, -1 for outsideScope, or -2 on invalid input.
 */
int32_t gl_index_locate_regime_rat(
    const GlIndex *handle,
    int64_t x_num,
    int64_t x_den,
    int64_t y_num,
    int64_t y_den
);

/**
 * Zero-allocation exact regime classification + same-regime k-NN.
 * Returns >= 0 neighbor count written (<= out_cap), -1 for outsideScope, or -2 on error.
 * When out_regime_id != NULL, writes the regime ID (>= 0) or -1 (outsideScope).
 */
int32_t gl_index_locate_knn_raw_rat(
    const GlIndex *handle,
    int64_t x_num,
    int64_t x_den,
    int64_t y_num,
    int64_t y_den,
    size_t k,
    GlRawNeighbor *out_neighbors,
    size_t out_cap,
    int32_t *out_regime_id
);

/**
 * Batch exact regime classification + same-regime k-NN across n_queries.
 * out_regime_ids[i] receives >= 0 or -1 (outsideScope); out_counts[i] receives
 * the number of neighbors written into out_neighbors[i * k .. i * k + count].
 * Returns 0 on success or -2 on error.
 */
int32_t gl_index_batch_locate_knn_raw_rat(
    const GlIndex *handle,
    const int64_t *x_num,
    const int64_t *x_den,
    const int64_t *y_num,
    const int64_t *y_den,
    size_t n_queries,
    size_t k,
    int32_t *out_regime_ids,
    uint32_t *out_counts,
    GlRawNeighbor *out_neighbors
);

/** Full JSON locate report (caller frees with gl_string_free). NULL on error. */
char *gl_index_locate_json(
    const GlIndex *handle,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    size_t k,
    const uint8_t *tag_ptr,
    size_t tag_len
);

/** Full JSON partial-slice report (axis: 0 = x, 1 = y; free with gl_string_free). */
char *gl_index_partial_json(
    const GlIndex *handle,
    uint8_t axis,
    const uint8_t *val_ptr,
    size_t val_len
);

/** Full JSON cliff-band report (free with gl_string_free). */
char *gl_index_cliff_band_json(
    const GlIndex *handle,
    const uint8_t *eps_ptr,
    size_t eps_len,
    size_t limit
);

/** Full JSON certified counterfactual report (free with gl_string_free). */
char *gl_index_counterfactual_json(
    const GlIndex *handle,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *target_ptr,
    size_t target_len,
    size_t k
);

/** Full JSON index statistics report (free with gl_string_free). */
char *gl_index_stats_json(const GlIndex *handle);

/**
 * Incrementally update a live 2D GlIndex to a new graphula/v1 atlas JSON payload.
 * Leaves the existing index untouched on error. Free return with gl_string_free.
 */
char *gl_index_update_atlas_json(
    GlIndex *handle,
    const uint8_t *atlas_ptr,
    size_t atlas_len
);

/**
 * Exact 2D box-through-cliff uncertainty query over [x_min, x_max] x [y_min, y_max].
 * Free return with gl_string_free.
 */
char *gl_index_box_query_json(
    const GlIndex *handle,
    const uint8_t *x_min_ptr,
    size_t x_min_len,
    const uint8_t *x_max_ptr,
    size_t x_max_len,
    const uint8_t *y_min_ptr,
    size_t y_min_len,
    const uint8_t *y_max_ptr,
    size_t y_max_len
);

/** Full JSON policy blast-radius diff comparing old vs new compiled atlases. */
char *gl_diff_atlases_json(
    const uint8_t *old_atlas_ptr,
    size_t old_atlas_len,
    const uint8_t *new_atlas_ptr,
    size_t new_atlas_len,
    const uint8_t *records_ptr,
    size_t records_len,
    const uint8_t *eps_ptr,
    size_t eps_len,
    size_t limit
);

/** Full JSON boundary-mining report for graphula-ml workflows. */
char *gl_index_mine_boundary_json(
    const GlIndex *handle,
    const uint8_t *eps_ptr,
    size_t eps_len,
    size_t limit,
    const uint8_t *target_ptr,
    size_t target_len,
    size_t k_context
);

/** Compile JSON or CSV linear decision rules into canonical graphula/v1 atlas2d JSON. */
char *gl_compile_rules_json(const uint8_t *rules_ptr, size_t rules_len);

/** Derive a conditional 2D slice (axis: 0=x, 1=y, 2=z) + critical z breakpoints from a cond3d spec. */
char *gl_cond3d_slice_json(
    const uint8_t *spec_ptr,
    size_t spec_len,
    uint8_t axis,
    const uint8_t *val_ptr,
    size_t val_len
);

/** Evaluate exact conditional 3D point classification and zero-violation 3D k-NN. */
char *gl_cond3d_locate_json(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const uint8_t *records_ptr,
    size_t records_len,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *z_ptr,
    size_t z_len,
    size_t k
);

/** Evaluate conditional 3D partial-query reachability and cross-axis early-exit. */
char *gl_cond3d_partial_json(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *z_ptr,
    size_t z_len
);

typedef struct GlCond3DIndex GlCond3DIndex;

/**
 * Build stateful 3D spatial CSR index from UTF-8 Cond3DSpec JSON and optional JSONL records.
 * `records_len == 0` builds an empty-records index. Returns NULL on error.
 */
GlCond3DIndex *gl_cond3d_index_new(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const uint8_t *records_ptr,
    size_t records_len
);

/** Build stateful 3D spatial CSR index from exact rational coordinate arrays. */
GlCond3DIndex *gl_cond3d_index_new_rational_arrays(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const int64_t *x_num,
    const int64_t *x_den,
    const int64_t *y_num,
    const int64_t *y_den,
    const int64_t *z_num,
    const int64_t *z_den,
    size_t n_records
);

/** Destroy a GlCond3DIndex handle (NULL is a no-op). */
void gl_cond3d_index_free(GlCond3DIndex *handle);

/** Stateful exact 3D locate + k-NN JSON on a live GlCond3DIndex. Free with gl_string_free. */
char *gl_cond3d_index_locate_json(
    const GlCond3DIndex *handle,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *z_ptr,
    size_t z_len,
    size_t k
);

/** Stateful 3D partial-query reachability JSON on a live GlCond3DIndex. Free with gl_string_free. */
char *gl_cond3d_index_partial_json(
    const GlCond3DIndex *handle,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *z_ptr,
    size_t z_len
);

/** Stateful certified 3D counterfactual JSON on a live GlCond3DIndex. Free with gl_string_free. */
char *gl_cond3d_index_counterfactual_json(
    const GlCond3DIndex *handle,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *z_ptr,
    size_t z_len,
    const uint8_t *target_ptr,
    size_t target_len,
    size_t k
);

/**
 * Incrementally update a live GlCond3DIndex to a new cond3d/v1 JSON spec payload.
 * Leaves the existing index untouched on error. Free return with gl_string_free.
 */
char *gl_cond3d_index_update_spec_json(
    GlCond3DIndex *handle,
    const uint8_t *spec_ptr,
    size_t spec_len
);

/**
 * Exact 3D box-through-cliff uncertainty query over [x_min, x_max] x [y_min, y_max] x [z_min, z_max].
 * Free return with gl_string_free.
 */
char *gl_cond3d_index_box_query_json(
    const GlCond3DIndex *handle,
    const uint8_t *x_min_ptr,
    size_t x_min_len,
    const uint8_t *x_max_ptr,
    size_t x_max_len,
    const uint8_t *y_min_ptr,
    size_t y_min_len,
    const uint8_t *y_max_ptr,
    size_t y_max_len,
    const uint8_t *z_min_ptr,
    size_t z_min_len,
    const uint8_t *z_max_ptr,
    size_t z_max_len
);

/** Zero-allocation batch conditional 3D exact classification + 3D CSR k-NN. */
int32_t gl_cond3d_index_batch_locate_knn_raw_rat(
    const GlCond3DIndex *handle,
    const int64_t *x_num,
    const int64_t *x_den,
    const int64_t *y_num,
    const int64_t *y_den,
    const int64_t *z_num,
    const int64_t *z_den,
    size_t n_queries,
    size_t k,
    int32_t *out_verdict_ids,
    uint32_t *out_counts,
    GlRawNeighbor *out_neighbors
);

/** Full JSON conditional 3D policy blast-radius diff comparing old vs new specs. */
char *gl_cond3d_diff_json(
    const uint8_t *old_spec_ptr,
    size_t old_spec_len,
    const uint8_t *new_spec_ptr,
    size_t new_spec_len,
    const uint8_t *records_ptr,
    size_t records_len,
    const uint8_t *eps_ptr,
    size_t eps_len,
    size_t limit
);

/**
 * Columnar conditional 3D policy blast-radius diff over parallel exact rational arrays
 * (synthetic record IDs r_<idx>). Free non-NULL return with gl_string_free.
 */
char *gl_cond3d_diff_rational_arrays(
    const uint8_t *old_spec_ptr,
    size_t old_spec_len,
    const uint8_t *new_spec_ptr,
    size_t new_spec_len,
    const int64_t *x_num,
    const int64_t *x_den,
    const int64_t *y_num,
    const int64_t *y_den,
    const int64_t *z_num,
    const int64_t *z_den,
    size_t n_records,
    const uint8_t *eps_ptr,
    size_t eps_len,
    size_t limit
);

/** Full JSON certified conditional 3D counterfactual query. */
char *gl_cond3d_counterfactual_json(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const uint8_t *records_ptr,
    size_t records_len,
    const uint8_t *x_ptr,
    size_t x_len,
    const uint8_t *y_ptr,
    size_t y_len,
    const uint8_t *z_ptr,
    size_t z_len,
    const uint8_t *target_ptr,
    size_t target_len,
    size_t k
);

/**
 * Batch-evaluate nested {id, circumstances?, params, uncertainty?} JSONL feature rows
 * against a 2D graphula/v1 atlas (and optional compare atlas). Free return with gl_string_free.
 */
char *gl_atlas_batch_eval_json(
    const uint8_t *atlas_ptr,
    size_t atlas_len,
    const uint8_t *compare_ptr,
    size_t compare_len,
    const uint8_t *rows_ptr,
    size_t rows_len,
    uint8_t drifted_only
);

/**
 * Batch-evaluate nested {id, circumstances?, params, uncertainty?} JSONL feature rows
 * against a conditional 3D spec (and optional compare spec). Free return with gl_string_free.
 */
char *gl_cond3d_batch_eval_json(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const uint8_t *compare_ptr,
    size_t compare_len,
    const uint8_t *rows_ptr,
    size_t rows_len,
    uint8_t drifted_only
);

/**
 * Exact 2D convex-polygon-through-cliff uncertainty query on a live GlIndex.
 * Rejects non-convex or degenerate polygons fail-closed. Free return with gl_string_free.
 */
char *gl_index_convex_query_json(
    const GlIndex *handle,
    const uint8_t *poly_ptr,
    size_t poly_len
);

/**
 * Split-conformal 2D uncertainty region calibration (shape_code: 0=box, 1=diamond, 2=hull).
 * `alpha_ptr` accepts exact rational `<q>` strings (e.g. `"1/10"` or `"0.10"`).
 * Free return with gl_string_free.
 */
char *gl_calibrate_2d_json(
    const uint8_t *pairs_ptr,
    size_t pairs_len,
    const uint8_t *ax_ptr,
    size_t ax_len,
    const uint8_t *ay_ptr,
    size_t ay_len,
    const uint8_t *alpha_ptr,
    size_t alpha_len,
    uint8_t shape_code
);

/**
 * Coarse-to-fine discrete tier evaluation over a conditional 3D spec.
 * Free return with gl_string_free.
 */
char *gl_cond3d_tier_eval_json(
    const uint8_t *spec_ptr,
    size_t spec_len,
    const uint8_t *tiers_ptr,
    size_t tiers_len,
    const uint8_t *rows_ptr,
    size_t rows_len
);

/**
 * Deterministic text facet extraction with byte-offset provenance verification.
 * Free return with gl_string_free.
 */
char *gl_extract_facets_json(
    const uint8_t *schema_ptr,
    size_t schema_len,
    const uint8_t *text_ptr,
    size_t text_len,
    const uint8_t *id_ptr,
    size_t id_len
);

#ifdef __cplusplus
}
#endif

#endif /* GRAPHULA_LOOKUP_H */
