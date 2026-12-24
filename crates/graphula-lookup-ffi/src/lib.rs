#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::slice;

use graphula_lookup_core::{
    calibrate_2d, compare_feature_rows_2d, compare_feature_rows_3d, diff_atlases,
    diff_cond3d_coords, diff_cond3d_jsonl, eval_feature_rows_2d, eval_feature_rows_3d,
    eval_tier_rows_3d, extract_facets_from_text, mine_boundary, parse_alpha, parse_cal_pairs_jsonl,
    parse_feature_rows_jsonl, parse_polygon_json, parse_records_3d_jsonl,
    parse_records_jsonl_for_atlas, parse_tier_rows_jsonl, rat_to_string, Atlas2D, CalShape,
    Cond3DIndex, Cond3DSpec, ExtractSchema, JsonValue, PartialAxis, Rat, RegimeIndex, RuleSpec2D,
    TierCodebook, LOOKUP_SCHEMA_V1,
};

const ALLOC_ALIGN: usize = 8;

thread_local! {
    static LAST_ERROR: RefCell<Vec<u8>> = RefCell::new(vec![0]);
    static KNN_SCRATCH: RefCell<Vec<(f64, u32)>> = const { RefCell::new(Vec::new()) };
}

fn clear_last_error() {
    LAST_ERROR.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        buf.push(0);
    });
}

fn set_last_error(msg: &str) {
    LAST_ERROR.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        for &b in msg.as_bytes() {
            buf.push(if b == 0 { b' ' } else { b });
        }
        buf.push(0);
    });
}

fn guard_ptr<T, F>(f: F) -> *mut T
where
    F: FnOnce() -> Result<*mut T, String>,
{
    clear_last_error();
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(p)) => p,
        Ok(Err(err)) => {
            set_last_error(&err);
            ptr::null_mut()
        }
        Err(_) => {
            set_last_error("internal panic caught at FFI boundary");
            ptr::null_mut()
        }
    }
}

fn guard_i32<F>(f: F) -> i32
where
    F: FnOnce() -> Result<i32, String>,
{
    clear_last_error();
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(code)) => code,
        Ok(Err(err)) => {
            set_last_error(&err);
            -2
        }
        Err(_) => {
            set_last_error("internal panic caught at FFI boundary");
            -2
        }
    }
}

fn check_slice_bounds<T>(is_null: bool, len: usize, name: &str) -> Result<(), String> {
    if len == 0 {
        return Ok(());
    }
    if is_null {
        return Err(format!("{} pointer is null with len={}", name, len));
    }
    let bytes = len
        .checked_mul(std::mem::size_of::<T>())
        .ok_or_else(|| format!("{} byte length overflowed usize (len={})", name, len))?;
    if bytes > isize::MAX as usize {
        return Err(format!("{} byte length exceeds isize::MAX", name));
    }
    Ok(())
}

unsafe fn raw_slice<'a, T>(ptr: *const T, len: usize, name: &str) -> Result<&'a [T], String> {
    check_slice_bounds::<T>(ptr.is_null(), len, name)?;
    if len == 0 {
        return Ok(&[]);
    }
    Ok(slice::from_raw_parts(ptr, len))
}

unsafe fn raw_slice_mut<'a, T>(ptr: *mut T, len: usize, name: &str) -> Result<&'a mut [T], String> {
    check_slice_bounds::<T>(ptr.is_null(), len, name)?;
    if len == 0 {
        return Ok(&mut []);
    }
    Ok(slice::from_raw_parts_mut(ptr, len))
}

unsafe fn utf8_from_raw<'a>(ptr: *const u8, len: usize, name: &str) -> Result<&'a str, String> {
    let bytes = raw_slice(ptr, len, name)?;
    std::str::from_utf8(bytes).map_err(|e| format!("{} invalid UTF-8: {}", name, e))
}

unsafe fn index_ref<'a>(handle: *const GlIndex) -> Result<&'a RegimeIndex, String> {
    if handle.is_null() {
        return Err("GlIndex handle is null".to_string());
    }
    Ok(&(*handle).inner)
}

unsafe fn index_mut<'a>(handle: *mut GlIndex) -> Result<&'a mut RegimeIndex, String> {
    if handle.is_null() {
        return Err("GlIndex handle is null".to_string());
    }
    Ok(&mut (*handle).inner)
}

#[repr(C)]
pub struct GlCond3DIndex {
    inner: Cond3DIndex,
}

unsafe fn cond3d_ref<'a>(handle: *const GlCond3DIndex) -> Result<&'a Cond3DIndex, String> {
    if handle.is_null() {
        return Err("GlCond3DIndex handle is null".to_string());
    }
    Ok(&(*handle).inner)
}

unsafe fn cond3d_mut<'a>(handle: *mut GlCond3DIndex) -> Result<&'a mut Cond3DIndex, String> {
    if handle.is_null() {
        return Err("GlCond3DIndex handle is null".to_string());
    }
    Ok(&mut (*handle).inner)
}

fn rat_from_i64(num: i64, den: i64, name: &str) -> Result<Rat, String> {
    if den <= 0 {
        return Err(format!("{} denominator must be > 0, got {}", name, den));
    }
    Rat::new(num as i128, den as i128).map_err(|e| format!("{}: {}", name, e))
}

fn string_to_c_char(s: String) -> Result<*mut c_char, String> {
    let cs = CString::new(s).map_err(|_| "JSON output contained interior NUL byte".to_string())?;
    Ok(cs.into_raw())
}

/// Opaque indexed 2D policy atlas handle.
pub struct GlIndex {
    inner: RegimeIndex,
}

/// Raw nearest-neighbor record tuple compatible with C and wasm32 ABIs.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlRawNeighbor {
    pub dist_sq: f64,
    pub rec_idx: u32,
    pub _pad: u32,
}

/// Allocates an 8-byte aligned byte buffer of length `len`. Returns null if `len == 0` or OOM.
#[no_mangle]
pub extern "C" fn gl_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::null_mut();
    }
    match Layout::from_size_align(len, ALLOC_ALIGN) {
        Ok(layout) => unsafe { alloc(layout) },
        Err(_) => ptr::null_mut(),
    }
}

/// Frees a byte buffer previously allocated with `gl_alloc`.
///
/// # Safety
/// `ptr` must be null or have been returned by `gl_alloc(len)`.
#[no_mangle]
pub unsafe extern "C" fn gl_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, ALLOC_ALIGN) {
        let _ = catch_unwind(AssertUnwindSafe(|| dealloc(ptr, layout)));
    }
}

/// Frees a NUL-terminated string returned by `gl_index_*_json`. Safe to call with null.
///
/// # Safety
/// `ptr` must be null or have been returned by a `gl_index_*_json` function in this crate.
#[no_mangle]
pub unsafe extern "C" fn gl_string_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(CString::from_raw(ptr));
    }));
}

/// Returns byte length (excluding trailing NUL) of a C string, or 0 if null.
///
/// # Safety
/// `ptr` must be null or point to a valid NUL-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn gl_cstr_len(ptr: *const c_char) -> usize {
    if ptr.is_null() {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| CStr::from_ptr(ptr).to_bytes().len())).unwrap_or(0)
}

/// Returns byte length (excluding trailing NUL) of the last thread-local error, or 0 if none.
#[no_mangle]
pub extern "C" fn gl_last_error_len() -> usize {
    LAST_ERROR.with(|cell| cell.borrow().len().saturating_sub(1))
}

/// Returns a pointer to the NUL-terminated thread-local error message.
#[no_mangle]
pub extern "C" fn gl_last_error_ptr() -> *const c_char {
    LAST_ERROR.with(|cell| cell.borrow().as_ptr() as *const c_char)
}

/// Builds a `GlIndex` from UTF-8 `graphula/v1` atlas JSON bytes and optional UTF-8 JSONL records.
///
/// # Safety
/// Pointers with non-zero length must remain valid for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn gl_index_new(
    atlas_ptr: *const u8,
    atlas_len: usize,
    records_ptr: *const u8,
    records_len: usize,
) -> *mut GlIndex {
    guard_ptr(|| {
        if atlas_len == 0 {
            return Err("atlas payload is empty".to_string());
        }
        let atlas_str = utf8_from_raw(atlas_ptr, atlas_len, "atlas")?;
        let atlas = Atlas2D::from_json_str(atlas_str).map_err(|e| e.to_string())?;
        let records = if records_len == 0 {
            Vec::new()
        } else {
            let rec_str = utf8_from_raw(records_ptr, records_len, "records")?;
            parse_records_jsonl_for_atlas(rec_str, &atlas).map_err(|e| e.to_string())?
        };
        let idx = RegimeIndex::build(atlas, &records);
        Ok(Box::into_raw(Box::new(GlIndex { inner: idx })))
    })
}

/// Builds a `GlIndex` from UTF-8 atlas JSON bytes and parallel `(x_num/x_den, y_num/y_den)` arrays.
///
/// # Safety
/// All non-empty coordinate arrays must contain at least `n_records` readable elements.
#[no_mangle]
pub unsafe extern "C" fn gl_index_new_rational_arrays(
    atlas_ptr: *const u8,
    atlas_len: usize,
    x_num: *const i64,
    x_den: *const i64,
    y_num: *const i64,
    y_den: *const i64,
    n_records: usize,
) -> *mut GlIndex {
    guard_ptr(|| {
        if atlas_len == 0 {
            return Err("atlas payload is empty".to_string());
        }
        let atlas_str = utf8_from_raw(atlas_ptr, atlas_len, "atlas")?;
        let atlas = Atlas2D::from_json_str(atlas_str).map_err(|e| e.to_string())?;
        let xn = raw_slice(x_num, n_records, "x_num")?;
        let xd = raw_slice(x_den, n_records, "x_den")?;
        let yn = raw_slice(y_num, n_records, "y_num")?;
        let yd = raw_slice(y_den, n_records, "y_den")?;
        let mut coords = Vec::with_capacity(n_records);
        for i in 0..n_records {
            let rx = rat_from_i64(xn[i], xd[i], "x").map_err(|e| format!("record[{}] {}", i, e))?;
            let ry = rat_from_i64(yn[i], yd[i], "y").map_err(|e| format!("record[{}] {}", i, e))?;
            coords.push((rx, ry));
        }
        let idx = RegimeIndex::build_synthetic(atlas, &coords);
        Ok(Box::into_raw(Box::new(GlIndex { inner: idx })))
    })
}

/// Frees a `GlIndex` allocated by `gl_index_new*`. Safe to call with null.
///
/// # Safety
/// `handle` must be null or a valid pointer previously returned by `gl_index_new*`.
#[no_mangle]
pub unsafe extern "C" fn gl_index_free(handle: *mut GlIndex) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(Box::from_raw(handle));
    }));
}

/// Exact rational classification without allocation.
/// Returns `>= 0` regime index, `-1` for `outsideScope`, or `-2` on error.
///
/// # Safety
/// `handle` must be null or a valid `GlIndex` pointer.
#[no_mangle]
pub unsafe extern "C" fn gl_index_locate_regime_rat(
    handle: *const GlIndex,
    x_num: i64,
    x_den: i64,
    y_num: i64,
    y_den: i64,
) -> i32 {
    guard_i32(|| {
        let idx = index_ref(handle)?;
        let qx = rat_from_i64(x_num, x_den, "x")?;
        let qy = rat_from_i64(y_num, y_den, "y")?;
        match idx.locate_regime(qx, qy) {
            Some(r) => i32::try_from(r).map_err(|_| "regime id overflowed i32".to_string()),
            None => Ok(-1),
        }
    })
}

/// Zero-allocation exact classification + same-regime `k`-NN.
/// Returns written neighbor count (`>= 0`), `-1` for `outsideScope`, or `-2` on error.
///
/// # Safety
/// `out_neighbors` must be writable for `out_cap` elements when `out_cap > 0`.
#[no_mangle]
pub unsafe extern "C" fn gl_index_locate_knn_raw_rat(
    handle: *const GlIndex,
    x_num: i64,
    x_den: i64,
    y_num: i64,
    y_den: i64,
    k: usize,
    out_neighbors: *mut GlRawNeighbor,
    out_cap: usize,
    out_regime_id: *mut i32,
) -> i32 {
    guard_i32(|| {
        let idx = index_ref(handle)?;
        let qx = rat_from_i64(x_num, x_den, "x")?;
        let qy = rat_from_i64(y_num, y_den, "y")?;
        if k > 0 && out_cap == 0 {
            return Err("out_cap must be > 0 when k > 0".to_string());
        }
        let out_slice = raw_slice_mut(out_neighbors, out_cap, "out_neighbors")?;
        KNN_SCRATCH.with(|cell| {
            let mut buf = cell.borrow_mut();
            match idx.locate_knn_raw(qx, qy, k, &mut buf) {
                None => {
                    if !out_regime_id.is_null() {
                        *out_regime_id = -1;
                    }
                    Ok(-1)
                }
                Some(r_idx) => {
                    let rid =
                        i32::try_from(r_idx).map_err(|_| "regime id overflowed i32".to_string())?;
                    if !out_regime_id.is_null() {
                        *out_regime_id = rid;
                    }
                    let n_write = buf.len().min(out_cap);
                    for (dst, &(dist_sq, rec_idx)) in
                        out_slice[..n_write].iter_mut().zip(buf[..n_write].iter())
                    {
                        *dst = GlRawNeighbor {
                            dist_sq,
                            rec_idx,
                            _pad: 0,
                        };
                    }
                    i32::try_from(n_write).map_err(|_| "neighbor count overflowed i32".to_string())
                }
            }
        })
    })
}

/// Batch exact classification + same-regime `k`-NN over `n_queries`.
/// Writes `n_queries` regime IDs (`-1` if outside scope), `n_queries` counts, and up to `k`
/// `GlRawNeighbor` records per query into `out_neighbors[i * k ..]`. Returns `0` or `-2` on error.
///
/// # Safety
/// Input and output slices must cover `n_queries` (and `n_queries * k` for `out_neighbors`).
#[no_mangle]
pub unsafe extern "C" fn gl_index_batch_locate_knn_raw_rat(
    handle: *const GlIndex,
    x_num: *const i64,
    x_den: *const i64,
    y_num: *const i64,
    y_den: *const i64,
    n_queries: usize,
    k: usize,
    out_regime_ids: *mut i32,
    out_counts: *mut u32,
    out_neighbors: *mut GlRawNeighbor,
) -> i32 {
    guard_i32(|| {
        let idx = index_ref(handle)?;
        if n_queries == 0 {
            return Ok(0);
        }
        let xn = raw_slice(x_num, n_queries, "x_num")?;
        let xd = raw_slice(x_den, n_queries, "x_den")?;
        let yn = raw_slice(y_num, n_queries, "y_num")?;
        let yd = raw_slice(y_den, n_queries, "y_den")?;
        let total_out = n_queries
            .checked_mul(k)
            .ok_or_else(|| "n_queries * k overflowed usize".to_string())?;
        let reg_out = raw_slice_mut(out_regime_ids, n_queries, "out_regime_ids")?;
        let cnt_out = raw_slice_mut(out_counts, n_queries, "out_counts")?;
        let nbr_out = raw_slice_mut(out_neighbors, total_out, "out_neighbors")?;

        // Fail closed on invalid denominators before running any query.
        for i in 0..n_queries {
            if xd[i] <= 0 {
                return Err(format!("queries[{}] x_den must be > 0, got {}", i, xd[i]));
            }
            if yd[i] <= 0 {
                return Err(format!("queries[{}] y_den must be > 0, got {}", i, yd[i]));
            }
        }

        KNN_SCRATCH.with(|cell| {
            let mut buf = cell.borrow_mut();
            for i in 0..n_queries {
                let qx = Rat::new(xn[i] as i128, xd[i] as i128).map_err(|e| e.to_string())?;
                let qy = Rat::new(yn[i] as i128, yd[i] as i128).map_err(|e| e.to_string())?;
                match idx.locate_knn_raw(qx, qy, k, &mut buf) {
                    None => {
                        reg_out[i] = -1;
                        cnt_out[i] = 0;
                    }
                    Some(r_idx) => {
                        reg_out[i] = i32::try_from(r_idx)
                            .map_err(|_| "regime id overflowed i32".to_string())?;
                        let n_write = buf.len().min(k);
                        cnt_out[i] = u32::try_from(n_write)
                            .map_err(|_| "neighbor count overflowed u32".to_string())?;
                        let base = i * k;
                        for (dst, &(dist_sq, rec_idx)) in nbr_out[base..base + n_write]
                            .iter_mut()
                            .zip(buf[..n_write].iter())
                        {
                            *dst = GlRawNeighbor {
                                dist_sq,
                                rec_idx,
                                _pad: 0,
                            };
                        }
                    }
                }
            }
            Ok(0)
        })
    })
}

/// Full JSON locate query. Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Pointers with non-zero length must be valid UTF-8 byte slices.
#[no_mangle]
pub unsafe extern "C" fn gl_index_locate_json(
    handle: *const GlIndex,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    k: usize,
    tag_ptr: *const u8,
    tag_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        let xs = utf8_from_raw(x_ptr, x_len, "x")?;
        let ys = utf8_from_raw(y_ptr, y_len, "y")?;
        let qx = Rat::parse(xs).map_err(|e| e.to_string())?;
        let qy = Rat::parse(ys).map_err(|e| e.to_string())?;
        let tag = if tag_len == 0 {
            None
        } else {
            let t = utf8_from_raw(tag_ptr, tag_len, "tag")?;
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        };
        string_to_c_char(idx.locate(qx, qy, k, tag).to_json().to_json_string())
    })
}

/// Full JSON partial-slice query (`axis`: `0` = x, `1` = y). Free return with `gl_string_free`.
///
/// # Safety
/// `val_ptr` must be readable for `val_len` bytes when `val_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn gl_index_partial_json(
    handle: *const GlIndex,
    axis: u8,
    val_ptr: *const u8,
    val_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        let p_axis = match axis {
            0 => PartialAxis::X,
            1 => PartialAxis::Y,
            _ => return Err(format!("axis must be 0 (x) or 1 (y), got {}", axis)),
        };
        let vs = utf8_from_raw(val_ptr, val_len, "val")?;
        let val = Rat::parse(vs).map_err(|e| e.to_string())?;
        let rep = idx.partial(p_axis, val).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Full JSON cliff-band query. Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// `eps_ptr` must be readable for `eps_len` bytes when `eps_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn gl_index_cliff_band_json(
    handle: *const GlIndex,
    eps_ptr: *const u8,
    eps_len: usize,
    limit: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        let es = utf8_from_raw(eps_ptr, eps_len, "eps")?;
        let eps = Rat::parse(es).map_err(|e| e.to_string())?;
        let rep = idx.cliff_band(eps, limit).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json_string_direct())
    })
}

/// Full JSON certified counterfactual query. Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_index_counterfactual_json(
    handle: *const GlIndex,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    target_ptr: *const u8,
    target_len: usize,
    k: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        let xs = utf8_from_raw(x_ptr, x_len, "x")?;
        let ys = utf8_from_raw(y_ptr, y_len, "y")?;
        let target = utf8_from_raw(target_ptr, target_len, "target")?;
        let qx = Rat::parse(xs).map_err(|e| e.to_string())?;
        let qy = Rat::parse(ys).map_err(|e| e.to_string())?;
        let rep = idx
            .counterfactual(qx, qy, target, k)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Full JSON index statistics summary. Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// `handle` must be null or a valid `GlIndex` pointer.
#[no_mangle]
pub unsafe extern "C" fn gl_index_stats_json(handle: *const GlIndex) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        string_to_c_char(idx.stats().to_json().to_json_string())
    })
}

/// Incrementally update a live 2D `GlIndex` to a new `graphula/v1` atlas JSON payload.
/// On error the existing index remains unchanged. Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be valid or null; non-zero byte slices must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_index_update_atlas_json(
    handle: *mut GlIndex,
    atlas_ptr: *const u8,
    atlas_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_mut(handle)?;
        if atlas_len == 0 {
            return Err("atlas payload must be non-empty".to_string());
        }
        let atlas_str = utf8_from_raw(atlas_ptr, atlas_len, "atlas")?;
        let new_atlas = Atlas2D::from_json_str(atlas_str).map_err(|e| e.to_string())?;
        let rep = idx.update_atlas(new_atlas).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Exact 2D box-through-cliff uncertainty query on a live `GlIndex`.
/// Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be valid or null; non-zero byte slices must be valid UTF-8.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gl_index_box_query_json(
    handle: *const GlIndex,
    x_min_ptr: *const u8,
    x_min_len: usize,
    x_max_ptr: *const u8,
    x_max_len: usize,
    y_min_ptr: *const u8,
    y_min_len: usize,
    y_max_ptr: *const u8,
    y_max_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        let x_lo =
            Rat::parse(utf8_from_raw(x_min_ptr, x_min_len, "x_min")?).map_err(|e| e.to_string())?;
        let x_hi =
            Rat::parse(utf8_from_raw(x_max_ptr, x_max_len, "x_max")?).map_err(|e| e.to_string())?;
        let y_lo =
            Rat::parse(utf8_from_raw(y_min_ptr, y_min_len, "y_min")?).map_err(|e| e.to_string())?;
        let y_hi =
            Rat::parse(utf8_from_raw(y_max_ptr, y_max_len, "y_max")?).map_err(|e| e.to_string())?;
        let rep = idx
            .box_query(x_lo, x_hi, y_lo, y_hi)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Full JSON blast-radius diff comparing two compiled atlases across JSONL records.
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_diff_atlases_json(
    old_atlas_ptr: *const u8,
    old_atlas_len: usize,
    new_atlas_ptr: *const u8,
    new_atlas_len: usize,
    records_ptr: *const u8,
    records_len: usize,
    eps_ptr: *const u8,
    eps_len: usize,
    limit: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if old_atlas_len == 0 || new_atlas_len == 0 {
            return Err("old and new atlas payloads must be non-empty".to_string());
        }
        let old_str = utf8_from_raw(old_atlas_ptr, old_atlas_len, "old_atlas")?;
        let new_str = utf8_from_raw(new_atlas_ptr, new_atlas_len, "new_atlas")?;
        let rec_str = utf8_from_raw(records_ptr, records_len, "records")?;
        let eps_str = utf8_from_raw(eps_ptr, eps_len, "eps")?;

        let old_atlas = Atlas2D::from_json_str(old_str).map_err(|e| e.to_string())?;
        let new_atlas = Atlas2D::from_json_str(new_str).map_err(|e| e.to_string())?;
        let records = if records_len == 0 {
            Vec::new()
        } else {
            parse_records_jsonl_for_atlas(rec_str, &old_atlas).map_err(|e| e.to_string())?
        };
        let eps = Rat::parse(eps_str).map_err(|e| e.to_string())?;
        let rep = diff_atlases(&old_atlas, &new_atlas, &records, eps, limit)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Full JSON boundary-mining bridge report (`graphula-lookup.boundary/v1`).
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_index_mine_boundary_json(
    handle: *const GlIndex,
    eps_ptr: *const u8,
    eps_len: usize,
    limit: usize,
    target_ptr: *const u8,
    target_len: usize,
    k_context: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        let es = utf8_from_raw(eps_ptr, eps_len, "eps")?;
        let eps = Rat::parse(es).map_err(|e| e.to_string())?;
        let target = if target_len == 0 {
            None
        } else {
            let t = utf8_from_raw(target_ptr, target_len, "target")?;
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        };
        let rep = mine_boundary(idx, eps, limit, target, k_context).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Compile a linear decision-rule JSON/CSV specification into canonical `graphula/v1` `atlas2d` JSON.
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_compile_rules_json(
    rules_ptr: *const u8,
    rules_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if rules_len == 0 {
            return Err("rules payload must be non-empty".to_string());
        }
        let raw = utf8_from_raw(rules_ptr, rules_len, "rules")?;
        let spec = RuleSpec2D::from_auto_str(raw).map_err(|e| e.to_string())?;
        let atlas = spec.compile_atlas2d().map_err(|e| e.to_string())?;
        string_to_c_char(atlas.to_graphula_json().to_json_string())
    })
}

/// Derive a conditional 2D slice (`axis`: `0=x`, `1=y`, `2=z`) plus critical `z` breakpoints.
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_slice_json(
    spec_ptr: *const u8,
    spec_len: usize,
    axis: u8,
    val_ptr: *const u8,
    val_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if spec_len == 0 || val_len == 0 {
            return Err("cond3d spec and slice value must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let val_str = utf8_from_raw(val_ptr, val_len, "val")?;
        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let val = Rat::parse(val_str).map_err(|e| e.to_string())?;
        let atlas = match axis {
            0 => spec.slice_at_x(val),
            1 => spec.slice_at_y(val),
            2 => spec.slice_at_z(val),
            other => return Err(format!("invalid axis {} (expected 0=x, 1=y, 2=z)", other)),
        }
        .map_err(|e| e.to_string())?;
        let bps = spec.critical_z_breakpoints().map_err(|e| e.to_string())?;
        let mut m = BTreeMap::new();
        m.insert(
            "schema".to_string(),
            JsonValue::Str(LOOKUP_SCHEMA_V1.to_string()),
        );
        m.insert(
            "kind".to_string(),
            JsonValue::Str("cond3d_slice".to_string()),
        );
        m.insert("graph_id".to_string(), JsonValue::Str(spec.graph_id));
        m.insert(
            "critical_z".to_string(),
            JsonValue::Array(
                bps.into_iter()
                    .map(|r| JsonValue::Str(rat_to_string(r)))
                    .collect(),
            ),
        );
        m.insert("atlas".to_string(), atlas.to_graphula_json());
        string_to_c_char(JsonValue::Object(m).to_json_string())
    })
}

/// Evaluate exact conditional 3D point localization and zero-violation 3D `k`-NN.
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_locate_json(
    spec_ptr: *const u8,
    spec_len: usize,
    records_ptr: *const u8,
    records_len: usize,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    z_ptr: *const u8,
    z_len: usize,
    k: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if spec_len == 0 || x_len == 0 || y_len == 0 || z_len == 0 {
            return Err("cond3d spec and x/y/z coordinates must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let rec_str = utf8_from_raw(records_ptr, records_len, "records")?;
        let xs = utf8_from_raw(x_ptr, x_len, "x")?;
        let ys = utf8_from_raw(y_ptr, y_len, "y")?;
        let zs = utf8_from_raw(z_ptr, z_len, "z")?;

        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let records = if records_len == 0 {
            Vec::new()
        } else {
            parse_records_3d_jsonl(rec_str, &spec).map_err(|e| e.to_string())?
        };
        let idx = Cond3DIndex::build(spec, &records).map_err(|e| e.to_string())?;
        let x = Rat::parse(xs).map_err(|e| e.to_string())?;
        let y = Rat::parse(ys).map_err(|e| e.to_string())?;
        let z = Rat::parse(zs).map_err(|e| e.to_string())?;
        let rep = idx.locate3d(x, y, z, k).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

unsafe fn parse_opt_rat(p: *const u8, l: usize, name: &str) -> Result<Option<Rat>, String> {
    if l == 0 {
        Ok(None)
    } else {
        let s = utf8_from_raw(p, l, name)?;
        if s.is_empty() {
            Ok(None)
        } else {
            Rat::parse(s).map(Some).map_err(|e| e.to_string())
        }
    }
}

/// Evaluate conditional 3D partial-query reachability and cross-axis early-exit.
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_partial_json(
    spec_ptr: *const u8,
    spec_len: usize,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    z_ptr: *const u8,
    z_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if spec_len == 0 {
            return Err("cond3d spec must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let x = parse_opt_rat(x_ptr, x_len, "x")?;
        let y = parse_opt_rat(y_ptr, y_len, "y")?;
        let z = parse_opt_rat(z_ptr, z_len, "z")?;
        let idx = Cond3DIndex::build(spec, &[]).map_err(|e| e.to_string())?;
        let rep = idx.partial3d(x, y, z).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Build an in-memory conditional 3D index from UTF-8 `Cond3DSpec` JSON and optional JSONL records
/// (`records_len == 0` builds an empty-records index). Caller must free non-null return via
/// `gl_cond3d_index_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_new(
    spec_ptr: *const u8,
    spec_len: usize,
    records_ptr: *const u8,
    records_len: usize,
) -> *mut GlCond3DIndex {
    guard_ptr(|| {
        if spec_len == 0 {
            return Err("cond3d spec payload must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let rec_str = utf8_from_raw(records_ptr, records_len, "records")?;
        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let records = if records_len == 0 {
            Vec::new()
        } else {
            parse_records_3d_jsonl(rec_str, &spec).map_err(|e| e.to_string())?
        };
        let inner = Cond3DIndex::build(spec, &records).map_err(|e| e.to_string())?;
        Ok(Box::into_raw(Box::new(GlCond3DIndex { inner })))
    })
}

/// Stateful exact 3D locate + k-NN JSON on `GlCond3DIndex`. Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be a live pointer from `gl_cond3d_index_new*`, and x/y/z slices valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_locate_json(
    handle: *const GlCond3DIndex,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    z_ptr: *const u8,
    z_len: usize,
    k: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = cond3d_ref(handle)?;
        if x_len == 0 || y_len == 0 || z_len == 0 {
            return Err("cond3d x/y/z coordinates must be non-empty".to_string());
        }
        let xs = utf8_from_raw(x_ptr, x_len, "x")?;
        let ys = utf8_from_raw(y_ptr, y_len, "y")?;
        let zs = utf8_from_raw(z_ptr, z_len, "z")?;
        let x = Rat::parse(xs).map_err(|e| e.to_string())?;
        let y = Rat::parse(ys).map_err(|e| e.to_string())?;
        let z = Rat::parse(zs).map_err(|e| e.to_string())?;
        let rep = idx.locate3d(x, y, z, k).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Stateful 3D partial-query reachability JSON on `GlCond3DIndex`. Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be a live pointer from `gl_cond3d_index_new*`, and non-zero slices valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_partial_json(
    handle: *const GlCond3DIndex,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    z_ptr: *const u8,
    z_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = cond3d_ref(handle)?;
        let x = parse_opt_rat(x_ptr, x_len, "x")?;
        let y = parse_opt_rat(y_ptr, y_len, "y")?;
        let z = parse_opt_rat(z_ptr, z_len, "z")?;
        let rep = idx.partial3d(x, y, z).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Stateful certified 3D counterfactual JSON on `GlCond3DIndex`. Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be a live pointer from `gl_cond3d_index_new*`, and x/y/z/target slices valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_counterfactual_json(
    handle: *const GlCond3DIndex,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    z_ptr: *const u8,
    z_len: usize,
    target_ptr: *const u8,
    target_len: usize,
    k: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = cond3d_ref(handle)?;
        if x_len == 0 || y_len == 0 || z_len == 0 || target_len == 0 {
            return Err("cond3d x/y/z and target verdict must be non-empty".to_string());
        }
        let xs = utf8_from_raw(x_ptr, x_len, "x")?;
        let ys = utf8_from_raw(y_ptr, y_len, "y")?;
        let zs = utf8_from_raw(z_ptr, z_len, "z")?;
        let target = utf8_from_raw(target_ptr, target_len, "target")?;
        let x = Rat::parse(xs).map_err(|e| e.to_string())?;
        let y = Rat::parse(ys).map_err(|e| e.to_string())?;
        let z = Rat::parse(zs).map_err(|e| e.to_string())?;
        let rep = idx
            .counterfactual3d(x, y, z, target, k)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Incrementally update a live `GlCond3DIndex` to a new `cond3d/v1` JSON spec payload.
/// On error the existing index remains unchanged. Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be valid or null; non-zero byte slices must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_update_spec_json(
    handle: *mut GlCond3DIndex,
    spec_ptr: *const u8,
    spec_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = cond3d_mut(handle)?;
        if spec_len == 0 {
            return Err("cond3d spec payload must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let new_spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let rep = idx.update_spec(new_spec).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Exact 3D box-through-cliff uncertainty query on a live `GlCond3DIndex`.
/// Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be valid or null; non-zero byte slices must be valid UTF-8.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gl_cond3d_index_box_query_json(
    handle: *const GlCond3DIndex,
    x_min_ptr: *const u8,
    x_min_len: usize,
    x_max_ptr: *const u8,
    x_max_len: usize,
    y_min_ptr: *const u8,
    y_min_len: usize,
    y_max_ptr: *const u8,
    y_max_len: usize,
    z_min_ptr: *const u8,
    z_min_len: usize,
    z_max_ptr: *const u8,
    z_max_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = cond3d_ref(handle)?;
        let x_lo =
            Rat::parse(utf8_from_raw(x_min_ptr, x_min_len, "x_min")?).map_err(|e| e.to_string())?;
        let x_hi =
            Rat::parse(utf8_from_raw(x_max_ptr, x_max_len, "x_max")?).map_err(|e| e.to_string())?;
        let y_lo =
            Rat::parse(utf8_from_raw(y_min_ptr, y_min_len, "y_min")?).map_err(|e| e.to_string())?;
        let y_hi =
            Rat::parse(utf8_from_raw(y_max_ptr, y_max_len, "y_max")?).map_err(|e| e.to_string())?;
        let z_lo =
            Rat::parse(utf8_from_raw(z_min_ptr, z_min_len, "z_min")?).map_err(|e| e.to_string())?;
        let z_hi =
            Rat::parse(utf8_from_raw(z_max_ptr, z_max_len, "z_max")?).map_err(|e| e.to_string())?;
        let rep = idx
            .box_query3d(x_lo, x_hi, y_lo, y_hi, z_lo, z_hi)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Build an in-memory conditional 3D index from contiguous rational `(x, y, z)` arrays.
///
/// # Safety
/// All non-zero array pointers must be valid aligned `int64_t` slices of length `n_records`.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_new_rational_arrays(
    spec_ptr: *const u8,
    spec_len: usize,
    x_num: *const i64,
    x_den: *const i64,
    y_num: *const i64,
    y_den: *const i64,
    z_num: *const i64,
    z_den: *const i64,
    n_records: usize,
) -> *mut GlCond3DIndex {
    guard_ptr(|| {
        if spec_len == 0 {
            return Err("cond3d spec payload must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let xn = raw_slice(x_num, n_records, "x_num")?;
        let xd = raw_slice(x_den, n_records, "x_den")?;
        let yn = raw_slice(y_num, n_records, "y_num")?;
        let yd = raw_slice(y_den, n_records, "y_den")?;
        let zn = raw_slice(z_num, n_records, "z_num")?;
        let zd = raw_slice(z_den, n_records, "z_den")?;
        let mut coords = Vec::with_capacity(n_records);
        for i in 0..n_records {
            coords.push((
                rat_from_i64(xn[i], xd[i], "x")?,
                rat_from_i64(yn[i], yd[i], "y")?,
                rat_from_i64(zn[i], zd[i], "z")?,
            ));
        }
        let inner = Cond3DIndex::build_from_coords(spec, &coords).map_err(|e| e.to_string())?;
        Ok(Box::into_raw(Box::new(GlCond3DIndex { inner })))
    })
}

/// Destroy a `GlCond3DIndex` created by `gl_cond3d_index_new_rational_arrays`.
///
/// # Safety
/// `handle` must be null or a pointer returned by `gl_cond3d_index_new_rational_arrays`.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_free(handle: *mut GlCond3DIndex) {
    if !handle.is_null() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(Box::from_raw(handle));
        }));
    }
}

/// Zero-allocation batch conditional 3D exact classification + 3D CSR `k`-NN.
///
/// # Safety
/// Input arrays must have length `n_queries`, `out_verdict_ids`/`out_counts` length `n_queries`,
/// and `out_neighbors` length `n_queries * k`.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_index_batch_locate_knn_raw_rat(
    handle: *const GlCond3DIndex,
    x_num: *const i64,
    x_den: *const i64,
    y_num: *const i64,
    y_den: *const i64,
    z_num: *const i64,
    z_den: *const i64,
    n_queries: usize,
    k: usize,
    out_verdict_ids: *mut i32,
    out_counts: *mut u32,
    out_neighbors: *mut GlRawNeighbor,
) -> i32 {
    guard_i32(|| {
        let idx = cond3d_ref(handle)?;
        if n_queries == 0 {
            return Ok(0);
        }
        let xn = raw_slice(x_num, n_queries, "x_num")?;
        let xd = raw_slice(x_den, n_queries, "x_den")?;
        let yn = raw_slice(y_num, n_queries, "y_num")?;
        let yd = raw_slice(y_den, n_queries, "y_den")?;
        let zn = raw_slice(z_num, n_queries, "z_num")?;
        let zd = raw_slice(z_den, n_queries, "z_den")?;
        let out_v = raw_slice_mut(out_verdict_ids, n_queries, "out_verdict_ids")?;
        let out_c = raw_slice_mut(out_counts, n_queries, "out_counts")?;
        let total_nbrs = n_queries
            .checked_mul(k)
            .ok_or_else(|| "n_queries * k overflow".to_string())?;
        let out_n = raw_slice_mut(out_neighbors, total_nbrs, "out_neighbors")?;

        // Fail closed upfront on any invalid denominator before mutating caller output buffers.
        for qi in 0..n_queries {
            if xd[qi] <= 0 {
                return Err(format!("x denominator must be > 0, got {}", xd[qi]));
            }
            if yd[qi] <= 0 {
                return Err(format!("y denominator must be > 0, got {}", yd[qi]));
            }
            if zd[qi] <= 0 {
                return Err(format!("z denominator must be > 0, got {}", zd[qi]));
            }
        }

        let eff_k = k.min(idx.in_domain_count());
        KNN_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            if scratch.len() < eff_k {
                scratch.resize(eff_k, (0.0, 0));
            }
            for qi in 0..n_queries {
                let qx = rat_from_i64(xn[qi], xd[qi], "x")?;
                let qy = rat_from_i64(yn[qi], yd[qi], "y")?;
                let qz = rat_from_i64(zn[qi], zd[qi], "z")?;
                match idx.locate3d_knn_raw(qx, qy, qz, eff_k, &mut scratch[..eff_k]) {
                    Some((v_idx, written)) => {
                        out_v[qi] = i32::try_from(v_idx)
                            .map_err(|_| "verdict index overflows i32".to_string())?;
                        out_c[qi] = u32::try_from(written)
                            .map_err(|_| "written count overflows u32".to_string())?;
                        let base = qi * k;
                        for (slot, &(dist_sq, rec_idx)) in scratch[..written].iter().enumerate() {
                            out_n[base + slot] = GlRawNeighbor {
                                dist_sq,
                                rec_idx,
                                _pad: 0,
                            };
                        }
                    }
                    None => {
                        out_v[qi] = -1;
                        out_c[qi] = 0;
                    }
                }
            }
            Ok(0)
        })
    })
}

/// Full JSON conditional 3D blast-radius diff comparing `old_spec` vs `new_spec` across 3D JSONL records.
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_diff_json(
    old_spec_ptr: *const u8,
    old_spec_len: usize,
    new_spec_ptr: *const u8,
    new_spec_len: usize,
    records_ptr: *const u8,
    records_len: usize,
    eps_ptr: *const u8,
    eps_len: usize,
    limit: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if old_spec_len == 0 || new_spec_len == 0 {
            return Err("old and new cond3d specs must be non-empty".to_string());
        }
        let old_str = utf8_from_raw(old_spec_ptr, old_spec_len, "old_spec")?;
        let new_str = utf8_from_raw(new_spec_ptr, new_spec_len, "new_spec")?;
        let rec_str = utf8_from_raw(records_ptr, records_len, "records")?;
        let eps_str = utf8_from_raw(eps_ptr, eps_len, "eps")?;

        let old_spec = Cond3DSpec::from_json_str(old_str).map_err(|e| e.to_string())?;
        let new_spec = Cond3DSpec::from_json_str(new_str).map_err(|e| e.to_string())?;
        let eps = Rat::parse(eps_str).map_err(|e| e.to_string())?;
        let rep = diff_cond3d_jsonl(&old_spec, &new_spec, rec_str, eps, limit)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Columnar exact conditional 3D rollout diff comparing `old_spec` vs `new_spec` over parallel
/// `int64_t` rational coordinate arrays (synthetic IDs `r_<idx>`). Caller frees return via `gl_string_free`.
///
/// # Safety
/// Spec and eps slices must be valid UTF-8; coordinate pointers must point to `n_records` valid `i64` elements.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_diff_rational_arrays(
    old_spec_ptr: *const u8,
    old_spec_len: usize,
    new_spec_ptr: *const u8,
    new_spec_len: usize,
    x_num: *const i64,
    x_den: *const i64,
    y_num: *const i64,
    y_den: *const i64,
    z_num: *const i64,
    z_den: *const i64,
    n_records: usize,
    eps_ptr: *const u8,
    eps_len: usize,
    limit: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if old_spec_len == 0 || new_spec_len == 0 {
            return Err("old and new cond3d specs must be non-empty".to_string());
        }
        let old_str = utf8_from_raw(old_spec_ptr, old_spec_len, "old_spec")?;
        let new_str = utf8_from_raw(new_spec_ptr, new_spec_len, "new_spec")?;
        let eps_str = utf8_from_raw(eps_ptr, eps_len, "eps")?;

        let old_spec = Cond3DSpec::from_json_str(old_str).map_err(|e| e.to_string())?;
        let new_spec = Cond3DSpec::from_json_str(new_str).map_err(|e| e.to_string())?;
        let eps = Rat::parse(eps_str).map_err(|e| e.to_string())?;

        let xn = raw_slice(x_num, n_records, "x_num")?;
        let xd = raw_slice(x_den, n_records, "x_den")?;
        let yn = raw_slice(y_num, n_records, "y_num")?;
        let yd = raw_slice(y_den, n_records, "y_den")?;
        let zn = raw_slice(z_num, n_records, "z_num")?;
        let zd = raw_slice(z_den, n_records, "z_den")?;

        let mut xs = Vec::with_capacity(n_records);
        let mut ys = Vec::with_capacity(n_records);
        let mut zs = Vec::with_capacity(n_records);
        for i in 0..n_records {
            xs.push(rat_from_i64(xn[i], xd[i], "x")?);
            ys.push(rat_from_i64(yn[i], yd[i], "y")?);
            zs.push(rat_from_i64(zn[i], zd[i], "z")?);
        }

        let rep = diff_cond3d_coords(&old_spec, &new_spec, &xs, &ys, &zs, eps, limit)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Full JSON certified 3D counterfactual query (`smallest L2 flip` into target verdict).
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_counterfactual_json(
    spec_ptr: *const u8,
    spec_len: usize,
    records_ptr: *const u8,
    records_len: usize,
    x_ptr: *const u8,
    x_len: usize,
    y_ptr: *const u8,
    y_len: usize,
    z_ptr: *const u8,
    z_len: usize,
    target_ptr: *const u8,
    target_len: usize,
    k: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if spec_len == 0 || x_len == 0 || y_len == 0 || z_len == 0 || target_len == 0 {
            return Err("cond3d spec, x/y/z, and target verdict must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let rec_str = utf8_from_raw(records_ptr, records_len, "records")?;
        let xs = utf8_from_raw(x_ptr, x_len, "x")?;
        let ys = utf8_from_raw(y_ptr, y_len, "y")?;
        let zs = utf8_from_raw(z_ptr, z_len, "z")?;
        let target = utf8_from_raw(target_ptr, target_len, "target")?;

        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let records = if records_len == 0 {
            Vec::new()
        } else {
            parse_records_3d_jsonl(rec_str, &spec).map_err(|e| e.to_string())?
        };
        let idx = Cond3DIndex::build(spec, &records).map_err(|e| e.to_string())?;
        let x = Rat::parse(xs).map_err(|e| e.to_string())?;
        let y = Rat::parse(ys).map_err(|e| e.to_string())?;
        let z = Rat::parse(zs).map_err(|e| e.to_string())?;
        let rep = idx
            .counterfactual3d(x, y, z, target, k)
            .map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Batch-evaluate nested `{id, circumstances?, params, uncertainty?}` JSONL feature rows
/// against a 2D `graphula/v1` atlas (and optional comparison atlas).
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_atlas_batch_eval_json(
    atlas_ptr: *const u8,
    atlas_len: usize,
    compare_ptr: *const u8,
    compare_len: usize,
    rows_ptr: *const u8,
    rows_len: usize,
    drifted_only: u8,
) -> *mut c_char {
    guard_ptr(|| {
        if atlas_len == 0 {
            return Err("atlas payload must be non-empty".to_string());
        }
        let atlas_str = utf8_from_raw(atlas_ptr, atlas_len, "atlas")?;
        let atlas = Atlas2D::from_json_str(atlas_str).map_err(|e| e.to_string())?;
        let rows_str = if rows_len == 0 {
            ""
        } else {
            utf8_from_raw(rows_ptr, rows_len, "rows")?
        };
        let rows = parse_feature_rows_jsonl(rows_str).map_err(|e| e.to_string())?;
        if compare_len > 0 {
            let cmp_str = utf8_from_raw(compare_ptr, compare_len, "compare_atlas")?;
            let cmp_atlas = Atlas2D::from_json_str(cmp_str).map_err(|e| e.to_string())?;
            let rep = compare_feature_rows_2d(&atlas, &cmp_atlas, &rows, drifted_only != 0)
                .map_err(|e| e.to_string())?;
            string_to_c_char(rep.to_json().to_json_string())
        } else {
            let rep = eval_feature_rows_2d(&atlas, &rows).map_err(|e| e.to_string())?;
            string_to_c_char(rep.to_json().to_json_string())
        }
    })
}

/// Batch-evaluate nested `{id, circumstances?, params, uncertainty?}` JSONL feature rows
/// against a conditional 3D spec (and optional comparison spec).
/// Caller must free non-null return with `gl_string_free`.
///
/// # Safety
/// Non-zero length byte pointers must be valid UTF-8 slices.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_batch_eval_json(
    spec_ptr: *const u8,
    spec_len: usize,
    compare_ptr: *const u8,
    compare_len: usize,
    rows_ptr: *const u8,
    rows_len: usize,
    drifted_only: u8,
) -> *mut c_char {
    guard_ptr(|| {
        if spec_len == 0 {
            return Err("cond3d spec payload must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let rows_str = if rows_len == 0 {
            ""
        } else {
            utf8_from_raw(rows_ptr, rows_len, "rows")?
        };
        let rows = parse_feature_rows_jsonl(rows_str).map_err(|e| e.to_string())?;
        if compare_len > 0 {
            let cmp_str = utf8_from_raw(compare_ptr, compare_len, "compare_spec")?;
            let cmp_spec = Cond3DSpec::from_json_str(cmp_str).map_err(|e| e.to_string())?;
            let rep = compare_feature_rows_3d(&spec, &cmp_spec, &rows, drifted_only != 0)
                .map_err(|e| e.to_string())?;
            string_to_c_char(rep.to_json().to_json_string())
        } else {
            let rep = eval_feature_rows_3d(&spec, &rows).map_err(|e| e.to_string())?;
            string_to_c_char(rep.to_json().to_json_string())
        }
    })
}

/// Exact 2D convex-polygon-through-cliff uncertainty query on a live `GlIndex`.
/// Caller frees return with `gl_string_free`.
///
/// # Safety
/// `handle` must be valid or null; non-zero byte slices must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_index_convex_query_json(
    handle: *const GlIndex,
    poly_ptr: *const u8,
    poly_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        let idx = index_ref(handle)?;
        if poly_len == 0 {
            return Err("polygon payload must be non-empty".to_string());
        }
        let poly_str = utf8_from_raw(poly_ptr, poly_len, "polygon")?;
        let verts = parse_polygon_json(poly_str).map_err(|e| e.to_string())?;
        let rep = idx.convex_query(&verts).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Split-conformal 2D uncertainty region calibration (`shape_code`: `0=box, 1=diamond, 2=hull`).
/// Caller frees return with `gl_string_free`.
///
/// # Safety
/// Non-zero byte slices must be valid UTF-8.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn gl_calibrate_2d_json(
    pairs_ptr: *const u8,
    pairs_len: usize,
    ax_ptr: *const u8,
    ax_len: usize,
    ay_ptr: *const u8,
    ay_len: usize,
    alpha_ptr: *const u8,
    alpha_len: usize,
    shape_code: u8,
) -> *mut c_char {
    guard_ptr(|| {
        if pairs_len == 0 || ax_len == 0 || ay_len == 0 || alpha_len == 0 {
            return Err("pairs, axes, and alpha must be non-empty".to_string());
        }
        let pairs_str = utf8_from_raw(pairs_ptr, pairs_len, "pairs")?;
        let ax = utf8_from_raw(ax_ptr, ax_len, "axis_x")?;
        let ay = utf8_from_raw(ay_ptr, ay_len, "axis_y")?;
        let alpha_str = utf8_from_raw(alpha_ptr, alpha_len, "alpha")?;
        let alpha = parse_alpha(alpha_str).map_err(|e| e.to_string())?;
        let shape = match shape_code {
            0 => CalShape::Box,
            1 => CalShape::Diamond,
            2 => CalShape::Hull,
            other => {
                return Err(format!(
                    "invalid shape_code {} (expected 0=box, 1=diamond, 2=hull)",
                    other
                ))
            }
        };
        let pairs = parse_cal_pairs_jsonl(pairs_str).map_err(|e| e.to_string())?;
        let rep = calibrate_2d(&pairs, ax, ay, alpha, shape).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Coarse-to-fine discrete tier evaluation over a conditional 3D spec.
/// Caller frees return with `gl_string_free`.
///
/// # Safety
/// Non-zero byte slices must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_cond3d_tier_eval_json(
    spec_ptr: *const u8,
    spec_len: usize,
    tiers_ptr: *const u8,
    tiers_len: usize,
    rows_ptr: *const u8,
    rows_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if spec_len == 0 || tiers_len == 0 {
            return Err("spec and tiers payloads must be non-empty".to_string());
        }
        let spec_str = utf8_from_raw(spec_ptr, spec_len, "spec")?;
        let tiers_str = utf8_from_raw(tiers_ptr, tiers_len, "tiers")?;
        let rows_str = if rows_len == 0 {
            ""
        } else {
            utf8_from_raw(rows_ptr, rows_len, "rows")?
        };
        let spec = Cond3DSpec::from_json_str(spec_str).map_err(|e| e.to_string())?;
        let cb = TierCodebook::from_json_str(tiers_str).map_err(|e| e.to_string())?;
        let rows = parse_tier_rows_jsonl(rows_str).map_err(|e| e.to_string())?;
        let rep = eval_tier_rows_3d(&spec, &cb, &rows).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

/// Deterministic text facet extraction with verbatim byte-offset provenance verification.
/// Caller frees return with `gl_string_free`.
///
/// # Safety
/// Non-zero byte slices must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn gl_extract_facets_json(
    schema_ptr: *const u8,
    schema_len: usize,
    text_ptr: *const u8,
    text_len: usize,
    id_ptr: *const u8,
    id_len: usize,
) -> *mut c_char {
    guard_ptr(|| {
        if schema_len == 0 {
            return Err("extract schema payload must be non-empty".to_string());
        }
        let schema_str = utf8_from_raw(schema_ptr, schema_len, "schema")?;
        let text_str = if text_len == 0 {
            ""
        } else {
            utf8_from_raw(text_ptr, text_len, "text")?
        };
        let doc_id = if id_len == 0 {
            "doc_1"
        } else {
            utf8_from_raw(id_ptr, id_len, "id")?
        };
        let schema = ExtractSchema::from_json_str(schema_str).map_err(|e| e.to_string())?;
        let rep = extract_facets_from_text(doc_id, text_str, &schema).map_err(|e| e.to_string())?;
        string_to_c_char(rep.to_json().to_json_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_bytes(name: &str) -> Vec<u8> {
        let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        p.pop();
        p.pop();
        p.push("fixtures");
        p.push(name);
        std::fs::read(p).unwrap()
    }

    unsafe fn take_cstr(ptr: *mut c_char) -> String {
        assert!(!ptr.is_null());
        let len = gl_cstr_len(ptr);
        let s = CStr::from_ptr(ptr).to_str().unwrap().to_string();
        assert_eq!(s.len(), len);
        gl_string_free(ptr);
        s
    }

    #[test]
    fn ffi_lifecycle_raw_knn_json_ops_and_fail_closed() {
        let atlas = fixture_bytes("tiered-slo-atlas2d.json");
        let records = fixture_bytes("sample-records.jsonl");

        unsafe {
            let idx = gl_index_new(atlas.as_ptr(), atlas.len(), records.as_ptr(), records.len());
            assert!(!idx.is_null());
            assert_eq!(gl_last_error_len(), 0);

            assert_eq!(gl_index_locate_regime_rat(idx, 10, 1, 10, 1), 0);
            assert_eq!(gl_index_locate_regime_rat(idx, 150, 1, 10, 1), -1);
            assert_eq!(gl_index_locate_regime_rat(idx, 10, 0, 10, 1), -2);
            assert!(gl_last_error_len() > 0);
            let err_msg = CStr::from_ptr(gl_last_error_ptr()).to_str().unwrap();
            assert!(err_msg.contains("denominator"));

            let mut out = [GlRawNeighbor {
                dist_sq: 0.0,
                rec_idx: 0,
                _pad: 0,
            }; 5];
            let mut rid = -99;
            let n = gl_index_locate_knn_raw_rat(
                idx,
                10,
                1,
                10,
                1,
                5,
                out.as_mut_ptr(),
                out.len(),
                &mut rid,
            );
            assert!(n >= 1);
            assert_eq!(rid, 0);

            let loc = take_cstr(gl_index_locate_json(
                idx,
                b"10".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                5,
                ptr::null(),
                0,
            ));
            assert!(loc.contains("\"verdict\":\"healthy\""));
            assert!(loc.contains("\"cliff_violations\":0"));

            let part = take_cstr(gl_index_partial_json(idx, 1, b"80".as_ptr(), 2));
            assert!(part.contains("\"early_exit\":true"));
            assert!(part.contains("\"verdict\":\"shed\""));

            let cb = take_cstr(gl_index_cliff_band_json(idx, b"5".as_ptr(), 1, 10));
            assert!(cb.contains("\"kind\":\"cliff_band\""));

            let cf = take_cstr(gl_index_counterfactual_json(
                idx,
                b"5".as_ptr(),
                1,
                b"5".as_ptr(),
                1,
                b"shed".as_ptr(),
                4,
                3,
            ));
            assert!(cf.contains("\"certified_target_regime\":true"));

            let st = take_cstr(gl_index_stats_json(idx));
            assert!(st.contains("\"n_regimes\":6"));

            // Batch locate across in-domain and out-of-scope
            let xn = [10i64, 95, 150];
            let xd = [1i64, 1, 1];
            let yn = [10i64, 10, 50];
            let yd = [1i64, 1, 1];
            let mut rids = [0i32; 3];
            let mut cnts = [0u32; 3];
            let mut bnbrs = vec![
                GlRawNeighbor {
                    dist_sq: 0.0,
                    rec_idx: 0,
                    _pad: 0,
                };
                3 * 3
            ];
            let brc = gl_index_batch_locate_knn_raw_rat(
                idx,
                xn.as_ptr(),
                xd.as_ptr(),
                yn.as_ptr(),
                yd.as_ptr(),
                3,
                3,
                rids.as_mut_ptr(),
                cnts.as_mut_ptr(),
                bnbrs.as_mut_ptr(),
            );
            assert_eq!(brc, 0);
            assert_eq!(rids[0], 0);
            assert_eq!(rids[1], 5);
            assert_eq!(rids[2], -1);
            assert_eq!(cnts[2], 0);

            gl_index_free(idx);
            gl_index_free(ptr::null_mut());
            gl_string_free(ptr::null_mut());
        }
    }

    #[test]
    fn ffi_alloc_rational_arrays_and_reject_raw_float_jsonl() {
        let atlas = fixture_bytes("tiered-slo-atlas2d.json");
        unsafe {
            let p = gl_alloc(64);
            assert!(!p.is_null());
            gl_dealloc(p, 64);
            gl_dealloc(ptr::null_mut(), 0);

            let bad_jsonl = br#"{"id":"bad","x":12.5,"y":"10"}"#;
            let bad = gl_index_new(
                atlas.as_ptr(),
                atlas.len(),
                bad_jsonl.as_ptr(),
                bad_jsonl.len(),
            );
            assert!(bad.is_null());
            assert!(gl_last_error_len() > 0);

            let xn = [10i64, 95, 52];
            let xd = [1i64, 1, 1];
            let yn = [10i64, 10, 174];
            let yd = [1i64, 1, 7];
            let ridx = gl_index_new_rational_arrays(
                atlas.as_ptr(),
                atlas.len(),
                xn.as_ptr(),
                xd.as_ptr(),
                yn.as_ptr(),
                yd.as_ptr(),
                3,
            );
            assert!(!ridx.is_null());
            assert_eq!(gl_index_locate_regime_rat(ridx, 52, 1, 174, 7), 3);
            gl_index_free(ridx);

            let bad_den = gl_index_new_rational_arrays(
                atlas.as_ptr(),
                atlas.len(),
                xn.as_ptr(),
                [1, 0, 1].as_ptr(),
                yn.as_ptr(),
                yd.as_ptr(),
                3,
            );
            assert!(bad_den.is_null());
            assert!(gl_last_error_len() > 0);
        }
    }

    #[test]
    fn ffi_diff_atlases_and_mine_boundary_work_and_fail_closed() {
        let v1 = fixture_bytes("tiered-slo-atlas2d.json");
        let v2 = fixture_bytes("tiered-slo-v2-atlas2d.json");
        let records = fixture_bytes("sample-records.jsonl");

        unsafe {
            let diff = take_cstr(gl_diff_atlases_json(
                v1.as_ptr(),
                v1.len(),
                v2.as_ptr(),
                v2.len(),
                records.as_ptr(),
                records.len(),
                b"5".as_ptr(),
                1,
                10,
            ));
            assert!(diff.contains("\"kind\":\"diff_atlas\""));
            assert!(diff.contains("\"flipped_count\":6"));

            let idx = gl_index_new(v1.as_ptr(), v1.len(), records.as_ptr(), records.len());
            assert!(!idx.is_null());
            let mined = take_cstr(gl_index_mine_boundary_json(
                idx,
                b"5".as_ptr(),
                1,
                5,
                ptr::null(),
                0,
                2,
            ));
            assert!(mined.contains("\"kind\":\"mine_boundary\""));
            assert!(mined.contains("\"certified_count\":5"));

            assert!(gl_index_mine_boundary_json(
                idx,
                b"5".as_ptr(),
                1,
                5,
                b"unknown_verdict".as_ptr(),
                15,
                2,
            )
            .is_null());
            assert!(gl_last_error_len() > 0);
            gl_index_free(idx);
        }
    }

    #[test]
    fn ffi_rules_and_cond3d_work_and_fail_closed() {
        let rules_csv = fixture_bytes("tiered-slo-rules.csv");
        let spec3d = fixture_bytes("fleet-3d-policy.json");
        let recs3d = fixture_bytes("fleet-3d-records.jsonl");

        unsafe {
            let compiled = take_cstr(gl_compile_rules_json(rules_csv.as_ptr(), rules_csv.len()));
            assert!(compiled.contains("\"graph_id\":\"tiered-slo-csv-v1\""));
            assert!(compiled.contains("\"regimes\""));
            assert!(gl_compile_rules_json(b"bad rule".as_ptr(), 8).is_null());
            assert!(gl_last_error_len() > 0);

            let sliced = take_cstr(gl_cond3d_slice_json(
                spec3d.as_ptr(),
                spec3d.len(),
                2,
                b"50".as_ptr(),
                2,
            ));
            assert!(sliced.contains("\"kind\":\"cond3d_slice\""));
            assert!(sliced.contains("\"critical_z\""));
            assert!(
                gl_cond3d_slice_json(spec3d.as_ptr(), spec3d.len(), 9, b"50".as_ptr(), 2).is_null()
            );

            let loc = take_cstr(gl_cond3d_locate_json(
                spec3d.as_ptr(),
                spec3d.len(),
                recs3d.as_ptr(),
                recs3d.len(),
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                3,
            ));
            assert!(loc.contains("\"verdict\":\"healthy\""));
            assert!(loc.contains("\"cliff_violations\":0"));

            let part = take_cstr(gl_cond3d_partial_json(
                spec3d.as_ptr(),
                spec3d.len(),
                ptr::null(),
                0,
                ptr::null(),
                0,
                b"90".as_ptr(),
                2,
            ));
            assert!(part.contains("\"early_exit\":true"));
            assert!(part.contains("\"verdict\":\"shed\""));
        }
    }

    #[test]
    fn ffi_cond3d_stateful_batch_diff_and_counterfactual() {
        let v1 = fixture_bytes("fleet-3d-policy.json");
        let v2 = fixture_bytes("fleet-3d-v2-policy.json");
        let recs = fixture_bytes("fleet-3d-records.jsonl");

        unsafe {
            let xn = [20i64, 92, 150];
            let xd = [1i64, 1, 1];
            let yn = [20i64, 15, 20];
            let yd = [1i64, 1, 1];
            let zn = [10i64, 20, 10];
            let zd = [1i64, 1, 1];

            let h = gl_cond3d_index_new_rational_arrays(
                v1.as_ptr(),
                v1.len(),
                xn.as_ptr(),
                xd.as_ptr(),
                yn.as_ptr(),
                yd.as_ptr(),
                zn.as_ptr(),
                zd.as_ptr(),
                2,
            );
            assert!(!h.is_null());

            let mut vids = [0i32; 3];
            let mut cnts = [0u32; 3];
            let mut nbrs = [GlRawNeighbor {
                dist_sq: 0.0,
                rec_idx: 0,
                _pad: 0,
            }; 6];
            let rc = gl_cond3d_index_batch_locate_knn_raw_rat(
                h,
                xn.as_ptr(),
                xd.as_ptr(),
                yn.as_ptr(),
                yd.as_ptr(),
                zn.as_ptr(),
                zd.as_ptr(),
                3,
                2,
                vids.as_mut_ptr(),
                cnts.as_mut_ptr(),
                nbrs.as_mut_ptr(),
            );
            assert_eq!(rc, 0);
            assert!(vids[0] >= 0 && vids[1] >= 0 && vids[0] != vids[1]);
            assert_eq!(vids[2], -1);
            assert_eq!(cnts[0], 1);
            assert_eq!(cnts[2], 0);
            gl_cond3d_index_free(h);

            let diff = take_cstr(gl_cond3d_diff_json(
                v1.as_ptr(),
                v1.len(),
                v2.as_ptr(),
                v2.len(),
                recs.as_ptr(),
                recs.len(),
                b"5".as_ptr(),
                1,
                10,
            ));
            assert!(diff.contains("\"kind\":\"cond3d_diff\""));
            assert!(diff.contains("\"flipped_count\":5"));

            let cf = take_cstr(gl_cond3d_counterfactual_json(
                v1.as_ptr(),
                v1.len(),
                recs.as_ptr(),
                recs.len(),
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                b"shed".as_ptr(),
                4,
                3,
            ));
            assert!(cf.contains("\"kind\":\"cond3d_counterfactual\""));
            assert!(cf.contains("\"certified_target_regime\":true"));

            assert!(gl_cond3d_counterfactual_json(
                v1.as_ptr(),
                v1.len(),
                ptr::null(),
                0,
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                b"bad_verdict".as_ptr(),
                11,
                1,
            )
            .is_null());
            assert!(gl_last_error_len() > 0);

            // Caller rec_idx alignment + fail-closed mid-batch non-mutation + n_queries=0 safety
            let ax = [999i64, 20, 92];
            let ad = [1i64, 1, 1];
            let ay = [999i64, 20, 15];
            let az = [999i64, 10, 20];
            let h2 = gl_cond3d_index_new_rational_arrays(
                v1.as_ptr(),
                v1.len(),
                ax.as_ptr(),
                ad.as_ptr(),
                ay.as_ptr(),
                ad.as_ptr(),
                az.as_ptr(),
                ad.as_ptr(),
                3,
            );
            assert!(!h2.is_null());
            let qx_ok = [20i64, 92];
            let qd_ok = [1i64, 1];
            let qy_ok = [20i64, 15];
            let qz_ok = [10i64, 20];
            let mut ov = [-9i32; 2];
            let mut oc = [99u32; 2];
            let mut onbr = [GlRawNeighbor {
                dist_sq: -1.0,
                rec_idx: 777,
                _pad: 0,
            }; 2];
            let rc_ok = gl_cond3d_index_batch_locate_knn_raw_rat(
                h2,
                qx_ok.as_ptr(),
                qd_ok.as_ptr(),
                qy_ok.as_ptr(),
                qd_ok.as_ptr(),
                qz_ok.as_ptr(),
                qd_ok.as_ptr(),
                2,
                1,
                ov.as_mut_ptr(),
                oc.as_mut_ptr(),
                onbr.as_mut_ptr(),
            );
            assert_eq!(rc_ok, 0);
            assert_eq!(onbr[0].rec_idx, 1);
            assert_eq!(onbr[1].rec_idx, 2);

            let qd_bad = [1i64, 0];
            let mut ov_keep = [-77i32; 2];
            let mut oc_keep = [99u32; 2];
            let mut onbr_keep = [GlRawNeighbor {
                dist_sq: 0.0,
                rec_idx: 12345,
                _pad: 0,
            }; 2];
            let rc_bad = gl_cond3d_index_batch_locate_knn_raw_rat(
                h2,
                qx_ok.as_ptr(),
                qd_bad.as_ptr(),
                qy_ok.as_ptr(),
                qd_ok.as_ptr(),
                qz_ok.as_ptr(),
                qd_ok.as_ptr(),
                2,
                1,
                ov_keep.as_mut_ptr(),
                oc_keep.as_mut_ptr(),
                onbr_keep.as_mut_ptr(),
            );
            assert_eq!(rc_bad, -2);
            assert_eq!(ov_keep, [-77, -77]);
            assert_eq!(oc_keep, [99, 99]);
            assert_eq!(onbr_keep[0].rec_idx, 12345);

            assert_eq!(
                gl_cond3d_index_batch_locate_knn_raw_rat(
                    h2,
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    0,
                    5_000_000,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ),
                0
            );
            gl_cond3d_index_free(h2);

            // Columnar array diff parity + den == 0 fail-closed
            let rec_str = std::str::from_utf8(&recs).unwrap();
            let spec_v1 = Cond3DSpec::from_json_str(std::str::from_utf8(&v1).unwrap()).unwrap();
            let parsed_recs = parse_records_3d_jsonl(rec_str, &spec_v1).unwrap();
            let axn: Vec<i64> = parsed_recs.iter().map(|r| r.x.num as i64).collect();
            let axd: Vec<i64> = parsed_recs.iter().map(|r| r.x.den as i64).collect();
            let ayn: Vec<i64> = parsed_recs.iter().map(|r| r.y.num as i64).collect();
            let ayd: Vec<i64> = parsed_recs.iter().map(|r| r.y.den as i64).collect();
            let azn: Vec<i64> = parsed_recs.iter().map(|r| r.z.num as i64).collect();
            let azd: Vec<i64> = parsed_recs.iter().map(|r| r.z.den as i64).collect();
            let diff_jsonl = take_cstr(gl_cond3d_diff_json(
                v1.as_ptr(),
                v1.len(),
                v2.as_ptr(),
                v2.len(),
                recs.as_ptr(),
                recs.len(),
                b"5".as_ptr(),
                1,
                10,
            ));
            let diff_arr = take_cstr(gl_cond3d_diff_rational_arrays(
                v1.as_ptr(),
                v1.len(),
                v2.as_ptr(),
                v2.len(),
                axn.as_ptr(),
                axd.as_ptr(),
                ayn.as_ptr(),
                ayd.as_ptr(),
                azn.as_ptr(),
                azd.as_ptr(),
                parsed_recs.len(),
                b"5".as_ptr(),
                1,
                10,
            ));
            assert!(diff_jsonl.contains("\"flipped_count\":5"));
            assert!(diff_arr.contains("\"flipped_count\":5"));

            let bad_d = [0i64];
            let ok_1 = [1i64];
            assert!(gl_cond3d_diff_rational_arrays(
                v1.as_ptr(),
                v1.len(),
                v2.as_ptr(),
                v2.len(),
                ok_1.as_ptr(),
                bad_d.as_ptr(),
                ok_1.as_ptr(),
                ok_1.as_ptr(),
                ok_1.as_ptr(),
                ok_1.as_ptr(),
                1,
                b"5".as_ptr(),
                1,
                5,
            )
            .is_null());
            assert!(gl_last_error_len() > 0);

            // Stateful GlCond3DIndex JSON handle (including empty records_len == 0)
            let h_empty = gl_cond3d_index_new(v1.as_ptr(), v1.len(), ptr::null(), 0);
            assert!(!h_empty.is_null());
            let empty_loc = take_cstr(gl_cond3d_index_locate_json(
                h_empty,
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                5,
            ));
            assert!(empty_loc.contains("\"verdict\":\"healthy\""));
            gl_cond3d_index_free(h_empty);

            let h_state = gl_cond3d_index_new(v1.as_ptr(), v1.len(), recs.as_ptr(), recs.len());
            assert!(!h_state.is_null());
            let loc_st = take_cstr(gl_cond3d_index_locate_json(
                h_state,
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                3,
            ));
            assert!(loc_st.contains("\"verdict\":\"healthy\""));
            assert!(loc_st.contains("\"cliff_violations\":0"));

            let part_st = take_cstr(gl_cond3d_index_partial_json(
                h_state,
                ptr::null(),
                0,
                ptr::null(),
                0,
                b"90".as_ptr(),
                2,
            ));
            assert!(part_st.contains("\"early_exit\":true"));
            assert!(part_st.contains("\"verdict\":\"shed\""));

            let cf_st = take_cstr(gl_cond3d_index_counterfactual_json(
                h_state,
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                b"shed".as_ptr(),
                4,
                3,
            ));
            assert!(cf_st.contains("\"certified_target_regime\":true"));
            gl_cond3d_index_free(h_state);
        }
    }

    #[test]
    fn ffi_m7_live_policy_updates_and_box_queries() {
        let a_v1 = fixture_bytes("tiered-slo-atlas2d.json");
        let a_v2 = fixture_bytes("tiered-slo-v2-atlas2d.json");
        let recs2d = fixture_bytes("sample-records.jsonl");
        let s_v1 = fixture_bytes("fleet-3d-policy.json");
        let s_v2 = fixture_bytes("fleet-3d-v2-policy.json");
        let recs3d = fixture_bytes("fleet-3d-records.jsonl");

        unsafe {
            // 2D live update + box query + fail-closed rollback
            let h2 = gl_index_new(a_v1.as_ptr(), a_v1.len(), recs2d.as_ptr(), recs2d.len());
            assert!(!h2.is_null());
            let b2_inv = take_cstr(gl_index_box_query_json(
                h2,
                b"5".as_ptr(),
                1,
                b"15".as_ptr(),
                2,
                b"5".as_ptr(),
                1,
                b"15".as_ptr(),
                2,
            ));
            assert!(b2_inv.contains("\"invariant\":true"));
            assert!(b2_inv.contains("\"escalate\":false"));

            let b2_strad = take_cstr(gl_index_box_query_json(
                h2,
                b"85".as_ptr(),
                2,
                b"95".as_ptr(),
                2,
                b"5".as_ptr(),
                1,
                b"15".as_ptr(),
                2,
            ));
            assert!(b2_strad.contains("\"invariant\":false"));
            assert!(b2_strad.contains("\"escalate\":true"));

            assert!(gl_index_update_atlas_json(h2, b"bad json".as_ptr(), 8).is_null());
            assert!(gl_last_error_len() > 0);
            let up2 = take_cstr(gl_index_update_atlas_json(h2, a_v2.as_ptr(), a_v2.len()));
            assert!(up2.contains("\"kind\":\"policy_update\""));
            let st2 = take_cstr(gl_index_stats_json(h2));
            assert!(st2.contains("tiered-slo-policy-v2"));
            gl_index_free(h2);

            // 3D live update + box query + fail-closed rollback
            let h3 = gl_cond3d_index_new(s_v1.as_ptr(), s_v1.len(), recs3d.as_ptr(), recs3d.len());
            assert!(!h3.is_null());
            let b3_inv = take_cstr(gl_cond3d_index_box_query_json(
                h3,
                b"10".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"5".as_ptr(),
                1,
                b"15".as_ptr(),
                2,
            ));
            assert!(b3_inv.contains("\"invariant\":true"));

            assert!(gl_cond3d_index_update_spec_json(h3, b"{}".as_ptr(), 2).is_null());
            assert!(gl_last_error_len() > 0);
            let up3 = take_cstr(gl_cond3d_index_update_spec_json(
                h3,
                s_v2.as_ptr(),
                s_v2.len(),
            ));
            assert!(up3.contains("\"kind\":\"cond3d_policy_update\""));
            let loc3 = take_cstr(gl_cond3d_index_locate_json(
                h3,
                b"20".as_ptr(),
                2,
                b"20".as_ptr(),
                2,
                b"10".as_ptr(),
                2,
                3,
            ));
            assert!(loc3.contains("fleet-3d-slo-v2"));
            gl_cond3d_index_free(h3);
        }
    }

    #[test]
    fn ffi_m8_batch_eval_and_2d_named_axes() {
        let a_v1 = fixture_bytes("tiered-slo-atlas2d.json");
        let a_v2 = fixture_bytes("tiered-slo-v2-atlas2d.json");
        let s_v1 = fixture_bytes("fleet-3d-policy.json");
        let s_v2 = fixture_bytes("fleet-3d-v2-policy.json");
        let named = br#"{"id":"n1","load_pct":"10","error_rate_bps":"20"}
"#;
        let rows2 = br#"{"id":"r1","params":{"load_pct":"10","error_rate_bps":"10"}}
{"id":"r2","params":{"load_pct":null,"error_rate_bps":"80"}}
{"id":"r3","params":{"load_pct":"90","error_rate_bps":"10"},"uncertainty":{"load_pct":"5","error_rate_bps":"5"}}
"#;
        let rows3 = br#"{"id":"q1","params":{"error_rate":null,"latency":null,"queue_depth":"90"}}
{"id":"q2","params":{"error_rate":"20","latency":"20","queue_depth":"10"},"uncertainty":{"error_rate":"5","latency":"5","queue_depth":"5"}}
"#;

        unsafe {
            let h2 = gl_index_new(a_v1.as_ptr(), a_v1.len(), named.as_ptr(), named.len());
            assert!(!h2.is_null());
            gl_index_free(h2);

            let out2 = take_cstr(gl_atlas_batch_eval_json(
                a_v1.as_ptr(),
                a_v1.len(),
                ptr::null(),
                0,
                rows2.as_ptr(),
                rows2.len(),
                0,
            ));
            assert!(out2.contains("\"kind\":\"batch_eval\""));
            assert!(out2.contains("\"early_exit_count\":1"));

            let cmp2 = take_cstr(gl_atlas_batch_eval_json(
                a_v1.as_ptr(),
                a_v1.len(),
                a_v2.as_ptr(),
                a_v2.len(),
                rows2.as_ptr(),
                rows2.len(),
                1,
            ));
            assert!(cmp2.contains("\"kind\":\"batch_eval_compare\""));

            let out3 = take_cstr(gl_cond3d_batch_eval_json(
                s_v1.as_ptr(),
                s_v1.len(),
                ptr::null(),
                0,
                rows3.as_ptr(),
                rows3.len(),
                0,
            ));
            assert!(out3.contains("\"kind\":\"batch_eval\""));
            assert!(out3.contains("\"determined_count\":2"));

            let cmp3 = take_cstr(gl_cond3d_batch_eval_json(
                s_v1.as_ptr(),
                s_v1.len(),
                s_v2.as_ptr(),
                s_v2.len(),
                rows3.as_ptr(),
                rows3.len(),
                0,
            ));
            assert!(cmp3.contains("\"kind\":\"batch_eval_compare\""));

            let bad = br#"{"id":"bad","params":{"load_pct":1.25}}
"#;
            assert!(gl_atlas_batch_eval_json(
                a_v1.as_ptr(),
                a_v1.len(),
                ptr::null(),
                0,
                bad.as_ptr(),
                bad.len(),
                0,
            )
            .is_null());
            assert!(gl_last_error_len() > 0);
        }
    }

    #[test]
    fn ffi_m10_convex_calibrate_tiers_and_extract() {
        let ob = fixture_bytes("oblique-risk-atlas2d.json");
        let n1 = fixture_bytes("news-triage-3d-v1.json");
        let tiers = fixture_bytes("news-triage-3d-tiers.json");
        let schema = fixture_bytes("news-triage-extract-schema.json");
        let empty = b"";

        unsafe {
            let h = gl_index_new(ob.as_ptr(), ob.len(), empty.as_ptr(), 0);
            assert!(!h.is_null());
            let poly = br#"[["40","15"],["44","19"],["20","41"],["16","37"]]"#;
            let cq = take_cstr(gl_index_convex_query_json(h, poly.as_ptr(), poly.len()));
            assert!(cq.contains("\"invariant\":true"));
            assert!(cq.contains("\"verdict\":\"clear\""));
            let bad_poly = br#"[["0","0"],["10","0"],["5","3"],["10","10"],["0","10"]]"#;
            assert!(gl_index_convex_query_json(h, bad_poly.as_ptr(), bad_poly.len()).is_null());
            assert!(gl_last_error_len() > 0);
            gl_index_free(h);

            let mut pairs = String::new();
            for i in 0..24 {
                let t = (i % 12) - 6;
                let n = (i % 3) - 1;
                pairs.push_str(&format!(
                    r#"{{"id":"c{}","actual":{{"signal_a":"{}","signal_b":"{}"}},"predicted":{{"signal_a":"0","signal_b":"0"}}}}"#,
                    i,
                    t * 2,
                    -t * 2 + n
                ));
                pairs.push('\n');
            }
            let pb = pairs.as_bytes();
            let cal = take_cstr(gl_calibrate_2d_json(
                pb.as_ptr(),
                pb.len(),
                b"signal_a".as_ptr(),
                8,
                b"signal_b".as_ptr(),
                8,
                b"0.10".as_ptr(),
                4,
                2,
            ));
            assert!(cal.contains("\"kind\":\"calibrate_2d\""));
            assert!(cal.contains("\"shape\":\"hull\""));
            let cal_rat = take_cstr(gl_calibrate_2d_json(
                pb.as_ptr(),
                pb.len(),
                b"signal_a".as_ptr(),
                8,
                b"signal_b".as_ptr(),
                8,
                b"1/10".as_ptr(),
                4,
                2,
            ));
            assert_eq!(cal_rat, cal);
            assert!(gl_calibrate_2d_json(
                pb.as_ptr(),
                pb.len(),
                b"signal_a".as_ptr(),
                8,
                b"signal_b".as_ptr(),
                8,
                b"1/0".as_ptr(),
                3,
                2,
            )
            .is_null());
            assert!(gl_calibrate_2d_json(
                pb.as_ptr(),
                pb.len(),
                b"signal_a".as_ptr(),
                8,
                b"signal_b".as_ptr(),
                8,
                b"0".as_ptr(),
                1,
                2,
            )
            .is_null());

            let trows = br#"{"id":"e1","tiers":{"source_trust":"untrusted","velocity":null,"age_hours":null}}
"#;
            let te = take_cstr(gl_cond3d_tier_eval_json(
                n1.as_ptr(),
                n1.len(),
                tiers.as_ptr(),
                tiers.len(),
                trows.as_ptr(),
                trows.len(),
            ));
            assert!(te.contains("\"coarse_early_exit_count\":1"));

            let doc = b"trust: 75 pts, velocity: n/a, age: 12h\n";
            let ex = take_cstr(gl_extract_facets_json(
                schema.as_ptr(),
                schema.len(),
                doc.as_ptr(),
                doc.len(),
                b"d1".as_ptr(),
                2,
            ));
            assert!(ex.contains("\"kind\":\"extract\""));
            assert!(ex.contains("\"extracted_count\":2"));
            assert!(ex.contains("\"missing_count\":1"));
        }
    }
}
