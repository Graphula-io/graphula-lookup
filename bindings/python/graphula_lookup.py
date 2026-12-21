"""Thin stdlib-only Python wrapper and persistent session client for `graphula-lookup`."""

from __future__ import annotations

import ctypes
import json
import os
import subprocess
import sys
from decimal import Decimal
from pathlib import Path
from typing import Any, Dict, Optional, Sequence, Tuple


_UNSET = object()


def _exact_str(val: Any) -> str:
    if isinstance(val, bool):
        raise TypeError("boolean is not an exact rational scalar")
    if isinstance(val, int):
        return str(val)
    if isinstance(val, str):
        return val.strip()
    if isinstance(val, Decimal):
        if not val.is_finite():
            raise ValueError(f"non-finite Decimal {val!r} rejected fail-closed")
        return format(val, "f")
    raise TypeError(f"raw float {val!r} rejected fail-closed; pass int, str, or Decimal")


class GraphulaLookupSession:
    """Persistent `graphula-lookup serve --jsonl` session avoiding subprocess spawn overhead."""

    def __init__(
        self,
        binary: str,
        atlas: str | Path,
        records: Optional[str | Path] = None,
    ) -> None:
        args = [binary, "serve", "--atlas", str(atlas), "--jsonl"]
        if records is not None:
            args.extend(["--records", str(records)])
        self._proc = subprocess.Popen(
            args,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self._closed = False

    def __enter__(self) -> "GraphulaLookupSession":
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.close()

    def _call(self, payload: Dict[str, Any]) -> Dict[str, Any]:
        if self._closed or self._proc.stdin is None or self._proc.stdout is None:
            raise RuntimeError("graphula-lookup session is closed")
        try:
            self._proc.stdin.write(json.dumps(payload, separators=(",", ":")) + "\n")
            self._proc.stdin.flush()
            line = self._proc.stdout.readline()
        except OSError as exc:
            self.close()
            raise RuntimeError(f"graphula-lookup session I/O failed: {exc}") from exc
        if not line:
            err_text, rc = self._close_pipes_and_wait()
            if rc != 0:
                raise RuntimeError(f"graphula-lookup session exited {rc}: {err_text}")
            raise RuntimeError(f"graphula-lookup session closed unexpectedly: {err_text}")
        resp = json.loads(line)
        if resp.get("kind") == "error" or resp.get("status") == "error":
            raise RuntimeError(f"graphula-lookup request error: {resp.get('error', 'unknown error')}")
        return resp

    def locate(
        self,
        x: Any,
        y: Any,
        k: int = 5,
        tag: Optional[str] = None,
    ) -> Dict[str, Any]:
        req: Dict[str, Any] = {"op": "locate", "x": _exact_str(x), "y": _exact_str(y), "k": int(k)}
        if tag:
            req["tag"] = tag
        return self._call(req)

    def partial(self, axis: str, val: Any) -> Dict[str, Any]:
        if axis not in ("x", "y"):
            raise ValueError(f"axis must be 'x' or 'y', got {axis!r}")
        return self._call({"op": "partial", axis: _exact_str(val)})

    def cliff_band(self, eps: Any, limit: int = 20) -> Dict[str, Any]:
        return self._call({"op": "cliff_band", "eps": _exact_str(eps), "limit": int(limit)})

    def counterfactual(self, x: Any, y: Any, target: str, k: int = 5) -> Dict[str, Any]:
        return self._call(
            {
                "op": "counterfactual",
                "x": _exact_str(x),
                "y": _exact_str(y),
                "target": target,
                "k": int(k),
            }
        )

    def stats(self) -> Dict[str, Any]:
        return self._call({"op": "stats"})

    def box_query(self, x_min: Any, x_max: Any, y_min: Any, y_max: Any) -> Dict[str, Any]:
        return self._call(
            {
                "op": "box_query",
                "x_min": _exact_str(x_min),
                "x_max": _exact_str(x_max),
                "y_min": _exact_str(y_min),
                "y_max": _exact_str(y_max),
            }
        )

    def update_atlas(self, atlas: str | Path) -> Dict[str, Any]:
        return self._call({"op": "update_atlas", "atlas": str(atlas)})

    def batch_locate(self, queries: Sequence[Dict[str, Any]], default_k: int = 5) -> Dict[str, Any]:
        wire: list[Dict[str, Any]] = []
        for q in queries:
            item: Dict[str, Any] = {"x": _exact_str(q["x"]), "y": _exact_str(q["y"])}
            if q.get("k") is not None:
                item["k"] = int(q["k"])
            if q.get("tag"):
                item["tag"] = str(q["tag"])
            wire.append(item)
        return self._call({"op": "batch_locate", "k": int(default_k), "queries": wire})

    def batch_partial(self, queries: Sequence[tuple[str, Any]]) -> Dict[str, Any]:
        wire: list[Dict[str, Any]] = []
        for axis, val in queries:
            if axis not in ("x", "y"):
                raise ValueError(f"axis must be 'x' or 'y', got {axis!r}")
            wire.append({axis: _exact_str(val)})
        return self._call({"op": "batch_partial", "queries": wire})

    def reload(
        self,
        atlas: Optional[str | Path] = None,
        records: Any = _UNSET,
    ) -> Dict[str, Any]:
        """Atomically reload atlas and/or records inside the live worker.

        Pass `records=None` (or `""`) to clear records; omit `records` to reuse the current path.
        """
        req: Dict[str, Any] = {"op": "reload"}
        if atlas is not None:
            req["atlas"] = str(atlas)
        if records is not _UNSET:
            req["records"] = None if records in (None, "") else str(records)
        return self._call(req)

    def _close_pipes_and_wait(self) -> tuple[str, int]:
        if self._closed:
            return "", 0
        self._closed = True
        if self._proc.stdin is not None:
            try:
                self._proc.stdin.close()
            except OSError:
                pass
        rc = self._proc.wait()
        stderr_out = ""
        if self._proc.stderr is not None:
            try:
                stderr_out = self._proc.stderr.read().strip()
            finally:
                try:
                    self._proc.stderr.close()
                except OSError:
                    pass
        if self._proc.stdout is not None:
            try:
                self._proc.stdout.close()
            except OSError:
                pass
        return stderr_out, rc

    def close(self) -> None:
        if self._closed:
            return
        stderr_out, rc = self._close_pipes_and_wait()
        if rc != 0:
            raise RuntimeError(f"graphula-lookup session exited {rc}: {stderr_out}")


class GlRawNeighbor(ctypes.Structure):
    _fields_ = [
        ("dist_sq", ctypes.c_double),
        ("rec_idx", ctypes.c_uint32),
        ("_pad", ctypes.c_uint32),
    ]


_FFI_LIB_CACHE: Dict[str, ctypes.CDLL] = {}


def discover_ffi_library(lib_path: Optional[str | Path] = None) -> Path:
    if lib_path is not None:
        p = Path(lib_path)
        if not p.is_file():
            raise FileNotFoundError(f"graphula-lookup FFI library not found at {p}")
        return p
    env_p = os.environ.get("GRAPHULA_LOOKUP_FFI_LIB")
    if env_p:
        p = Path(env_p)
        if not p.is_file():
            raise FileNotFoundError(f"GRAPHULA_LOOKUP_FFI_LIB not found at {p}")
        return p
    if sys.platform == "darwin":
        names = ("libgraphula_lookup_ffi.dylib",)
    elif sys.platform == "win32":
        names = ("graphula_lookup_ffi.dll",)
    else:
        names = ("libgraphula_lookup_ffi.so",)
    root = Path(__file__).resolve().parents[2]
    for profile in ("release", "debug"):
        for name in names:
            cand = root / "target" / profile / name
            if cand.is_file():
                return cand
    raise FileNotFoundError(
        "libgraphula_lookup_ffi shared library not found; run `cargo build --release -p graphula-lookup-ffi`"
    )


def _load_ffi_cdll(lib_path: Optional[str | Path] = None) -> ctypes.CDLL:
    resolved = str(discover_ffi_library(lib_path).resolve())
    cached = _FFI_LIB_CACHE.get(resolved)
    if cached is not None:
        return cached
    lib = ctypes.CDLL(resolved)
    i64_p = ctypes.POINTER(ctypes.c_int64)
    i32_p = ctypes.POINTER(ctypes.c_int32)
    u32_p = ctypes.POINTER(ctypes.c_uint32)
    u8_p = ctypes.POINTER(ctypes.c_uint8)
    nbr_p = ctypes.POINTER(GlRawNeighbor)

    lib.gl_string_free.argtypes = [ctypes.c_void_p]
    lib.gl_string_free.restype = None

    lib.gl_cstr_len.argtypes = [ctypes.c_void_p]
    lib.gl_cstr_len.restype = ctypes.c_size_t

    lib.gl_last_error_len.argtypes = []
    lib.gl_last_error_len.restype = ctypes.c_size_t

    lib.gl_last_error_ptr.argtypes = []
    lib.gl_last_error_ptr.restype = ctypes.c_void_p

    lib.gl_index_new.argtypes = [u8_p, ctypes.c_size_t, u8_p, ctypes.c_size_t]
    lib.gl_index_new.restype = ctypes.c_void_p

    lib.gl_index_new_rational_arrays.argtypes = [
        u8_p,
        ctypes.c_size_t,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        ctypes.c_size_t,
    ]
    lib.gl_index_new_rational_arrays.restype = ctypes.c_void_p

    lib.gl_index_free.argtypes = [ctypes.c_void_p]
    lib.gl_index_free.restype = None

    lib.gl_index_locate_regime_rat.argtypes = [
        ctypes.c_void_p,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
    ]
    lib.gl_index_locate_regime_rat.restype = ctypes.c_int32

    lib.gl_index_locate_knn_raw_rat.argtypes = [
        ctypes.c_void_p,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_size_t,
        nbr_p,
        ctypes.c_size_t,
        i32_p,
    ]
    lib.gl_index_locate_knn_raw_rat.restype = ctypes.c_int32

    lib.gl_index_batch_locate_knn_raw_rat.argtypes = [
        ctypes.c_void_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
        i32_p,
        u32_p,
        nbr_p,
    ]
    lib.gl_index_batch_locate_knn_raw_rat.restype = ctypes.c_int32

    lib.gl_index_locate_json.argtypes = [
        ctypes.c_void_p,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
    ]
    lib.gl_index_locate_json.restype = ctypes.c_void_p

    lib.gl_index_partial_json.argtypes = [ctypes.c_void_p, ctypes.c_uint8, u8_p, ctypes.c_size_t]
    lib.gl_index_partial_json.restype = ctypes.c_void_p

    lib.gl_index_cliff_band_json.argtypes = [
        ctypes.c_void_p,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_index_cliff_band_json.restype = ctypes.c_void_p

    lib.gl_index_counterfactual_json.argtypes = [
        ctypes.c_void_p,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_index_counterfactual_json.restype = ctypes.c_void_p

    lib.gl_index_stats_json.argtypes = [ctypes.c_void_p]
    lib.gl_index_stats_json.restype = ctypes.c_void_p

    lib.gl_index_update_atlas_json.argtypes = [ctypes.c_void_p, u8_p, ctypes.c_size_t]
    lib.gl_index_update_atlas_json.restype = ctypes.c_void_p

    lib.gl_index_box_query_json.argtypes = [
        ctypes.c_void_p,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
    ]
    lib.gl_index_box_query_json.restype = ctypes.c_void_p

    lib.gl_index_mine_boundary_json.argtypes = [
        ctypes.c_void_p,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_index_mine_boundary_json.restype = ctypes.c_void_p

    lib.gl_compile_rules_json.argtypes = [u8_p, ctypes.c_size_t]
    lib.gl_compile_rules_json.restype = ctypes.c_void_p

    lib.gl_cond3d_slice_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        ctypes.c_uint8,
        u8_p,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_slice_json.restype = ctypes.c_void_p

    lib.gl_cond3d_locate_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_locate_json.restype = ctypes.c_void_p

    lib.gl_cond3d_partial_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_partial_json.restype = ctypes.c_void_p

    lib.gl_cond3d_index_new_rational_arrays.argtypes = [
        u8_p,
        ctypes.c_size_t,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_index_new_rational_arrays.restype = ctypes.c_void_p

    lib.gl_cond3d_index_free.argtypes = [ctypes.c_void_p]
    lib.gl_cond3d_index_free.restype = None

    lib.gl_cond3d_index_update_spec_json.argtypes = [ctypes.c_void_p, u8_p, ctypes.c_size_t]
    lib.gl_cond3d_index_update_spec_json.restype = ctypes.c_void_p

    lib.gl_cond3d_index_box_query_json.argtypes = [
        ctypes.c_void_p,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_index_box_query_json.restype = ctypes.c_void_p

    lib.gl_cond3d_index_batch_locate_knn_raw_rat.argtypes = [
        ctypes.c_void_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
        i32_p,
        u32_p,
        nbr_p,
    ]
    lib.gl_cond3d_index_batch_locate_knn_raw_rat.restype = ctypes.c_int32

    lib.gl_cond3d_diff_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_diff_json.restype = ctypes.c_void_p

    lib.gl_cond3d_diff_rational_arrays.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        i64_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_diff_rational_arrays.restype = ctypes.c_void_p

    lib.gl_cond3d_counterfactual_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_size_t,
    ]
    lib.gl_cond3d_counterfactual_json.restype = ctypes.c_void_p

    lib.gl_atlas_batch_eval_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_uint8,
    ]
    lib.gl_atlas_batch_eval_json.restype = ctypes.c_void_p

    lib.gl_cond3d_batch_eval_json.argtypes = [
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        u8_p,
        ctypes.c_size_t,
        ctypes.c_uint8,
    ]
    lib.gl_cond3d_batch_eval_json.restype = ctypes.c_void_p

    _FFI_LIB_CACHE[resolved] = lib
    return lib


def _bytes_view(data: bytes) -> Tuple[Any, int]:
    if not data:
        return None, 0
    if isinstance(data, bytes):
        return ctypes.cast(ctypes.c_char_p(data), ctypes.POINTER(ctypes.c_uint8)), len(data)
    buf = (ctypes.c_uint8 * len(data)).from_buffer_copy(data)
    return buf, len(data)


def _as_i64_array(seq: Any, name: str) -> Tuple[Any, int, Any]:
    i64_p = ctypes.POINTER(ctypes.c_int64)
    # Zero-copy path for contiguous int64 arrays (e.g., NumPy) without importing numpy.
    if hasattr(seq, "ctypes") and hasattr(seq, "dtype") and hasattr(seq, "flags"):
        if hasattr(seq, "ndim") and int(seq.ndim) != 1:
            raise ValueError(f"{name} array must be 1-dimensional, got ndim={seq.ndim}")
        if str(seq.dtype) != "int64":
            raise TypeError(f"{name} array dtype must be int64, got {seq.dtype}")
        if not bool(seq.flags["C_CONTIGUOUS"]):
            raise ValueError(f"{name} array must be C-contiguous")
        n = int(len(seq))
        if n == 0:
            return i64_p(), 0, seq
        return seq.ctypes.data_as(i64_p), n, seq
    if isinstance(seq, ctypes.Array) and getattr(seq, "_type_", None) is ctypes.c_int64:
        return seq, len(seq), seq
    vals = list(seq)
    for idx, item in enumerate(vals):
        if isinstance(item, bool) or not isinstance(item, int):
            raise TypeError(f"{name}[{idx}] exact int64 required, got {type(item).__name__}")
        if item < -(1 << 63) or item >= (1 << 63):
            raise OverflowError(f"{name}[{idx}]={item} overflows signed int64")
    arr = (ctypes.c_int64 * len(vals))(*vals)
    return arr, len(vals), arr


class NativeRegimeIndex:
    """In-process zero-copy/C-ABI binding to `graphula-lookup-ffi` via stdlib `ctypes`."""

    def __init__(self, lib: ctypes.CDLL, handle: int) -> None:
        self._lib = lib
        self._handle: Optional[int] = handle

    @classmethod
    def _read_last_error(cls, lib: ctypes.CDLL) -> str:
        n = int(lib.gl_last_error_len())
        ptr = lib.gl_last_error_ptr()
        if not ptr or n == 0:
            return "unknown native FFI error"
        return ctypes.string_at(ptr, n).decode("utf-8", errors="replace")

    @classmethod
    def from_json_bytes(
        cls,
        atlas_bytes: bytes,
        records_bytes: bytes = b"",
        lib_path: Optional[str | Path] = None,
    ) -> "NativeRegimeIndex":
        lib = _load_ffi_cdll(lib_path)
        a_buf, a_len = _bytes_view(atlas_bytes)
        r_buf, r_len = _bytes_view(records_bytes)
        handle = lib.gl_index_new(a_buf, a_len, r_buf, r_len)
        if not handle:
            raise RuntimeError(cls._read_last_error(lib))
        return cls(lib, int(handle))

    @classmethod
    def from_files(
        cls,
        atlas: str | Path,
        records: Optional[str | Path] = None,
        lib_path: Optional[str | Path] = None,
    ) -> "NativeRegimeIndex":
        atlas_bytes = Path(atlas).read_bytes()
        rec_bytes = Path(records).read_bytes() if records is not None else b""
        return cls.from_json_bytes(atlas_bytes, rec_bytes, lib_path=lib_path)

    @classmethod
    def from_rational_arrays(
        cls,
        atlas_bytes: bytes,
        x_num: Any,
        x_den: Any,
        y_num: Any,
        y_den: Any,
        lib_path: Optional[str | Path] = None,
    ) -> "NativeRegimeIndex":
        lib = _load_ffi_cdll(lib_path)
        a_buf, a_len = _bytes_view(atlas_bytes)
        xn_p, n_xn, _k0 = _as_i64_array(x_num, "x_num")
        xd_p, n_xd, _k1 = _as_i64_array(x_den, "x_den")
        yn_p, n_yn, _k2 = _as_i64_array(y_num, "y_num")
        yd_p, n_yd, _k3 = _as_i64_array(y_den, "y_den")
        if not (n_xn == n_xd == n_yn == n_yd):
            raise ValueError(
                f"coordinate arrays must share length, got {(n_xn, n_xd, n_yn, n_yd)}"
            )
        handle = lib.gl_index_new_rational_arrays(a_buf, a_len, xn_p, xd_p, yn_p, yd_p, n_xn)
        if not handle:
            raise RuntimeError(cls._read_last_error(lib))
        return cls(lib, int(handle))

    def __enter__(self) -> "NativeRegimeIndex":
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.close()

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass

    def close(self) -> None:
        if self._handle:
            self._lib.gl_index_free(self._handle)
            self._handle = None

    def _require_handle(self) -> int:
        if not self._handle:
            raise RuntimeError("NativeRegimeIndex is closed")
        return self._handle

    def _take_json(self, ptr: Any) -> Dict[str, Any]:
        if not ptr:
            raise RuntimeError(self._read_last_error(self._lib))
        try:
            n = int(self._lib.gl_cstr_len(ptr))
            raw = ctypes.string_at(ptr, n)
            return json.loads(raw.decode("utf-8"))
        finally:
            self._lib.gl_string_free(ptr)

    def locate_regime_rat(self, x_num: int, x_den: int, y_num: int, y_den: int) -> Optional[int]:
        h = self._require_handle()
        rc = int(self._lib.gl_index_locate_regime_rat(h, int(x_num), int(x_den), int(y_num), int(y_den)))
        if rc == -2:
            raise RuntimeError(self._read_last_error(self._lib))
        if rc == -1:
            return None
        return rc

    def locate_knn_raw_rat(
        self, x_num: int, x_den: int, y_num: int, y_den: int, k: int = 5
    ) -> Tuple[Optional[int], list[Tuple[float, int]]]:
        h = self._require_handle()
        k_int = int(k)
        if k_int < 0:
            raise ValueError(f"k must be >= 0, got {k_int}")
        out_buf = (GlRawNeighbor * max(1, k_int))()
        rid = ctypes.c_int32(-1)
        rc = int(
            self._lib.gl_index_locate_knn_raw_rat(
                h,
                int(x_num),
                int(x_den),
                int(y_num),
                int(y_den),
                k_int,
                out_buf,
                k_int,
                ctypes.byref(rid),
            )
        )
        if rc == -2:
            raise RuntimeError(self._read_last_error(self._lib))
        if rc == -1:
            return None, []
        return int(rid.value), [(float(out_buf[i].dist_sq), int(out_buf[i].rec_idx)) for i in range(rc)]

    def batch_locate_knn_raw_rat(
        self,
        x_num: Any,
        x_den: Any,
        y_num: Any,
        y_den: Any,
        k: int = 5,
    ) -> Tuple[Any, Any, Any]:
        h = self._require_handle()
        k_int = int(k)
        if k_int < 0:
            raise ValueError(f"k must be >= 0, got {k_int}")
        xn_p, nq, _k0 = _as_i64_array(x_num, "x_num")
        xd_p, n_xd, _k1 = _as_i64_array(x_den, "x_den")
        yn_p, n_yn, _k2 = _as_i64_array(y_num, "y_num")
        yd_p, n_yd, _k3 = _as_i64_array(y_den, "y_den")
        if not (nq == n_xd == n_yn == n_yd):
            raise ValueError(
                f"batch query arrays must share length, got {(nq, n_xd, n_yn, n_yd)}"
            )
        reg_buf = (ctypes.c_int32 * max(1, nq))()
        cnt_buf = (ctypes.c_uint32 * max(1, nq))()
        nbr_buf = (GlRawNeighbor * max(1, nq * k_int))()
        rc = int(
            self._lib.gl_index_batch_locate_knn_raw_rat(
                h,
                xn_p,
                xd_p,
                yn_p,
                yd_p,
                nq,
                k_int,
                reg_buf,
                cnt_buf,
                nbr_buf,
            )
        )
        if rc != 0:
            raise RuntimeError(self._read_last_error(self._lib))
        return reg_buf, cnt_buf, nbr_buf

    def locate(self, x: Any, y: Any, k: int = 5, tag: Optional[str] = None) -> Dict[str, Any]:
        h = self._require_handle()
        xb, xl = _bytes_view(_exact_str(x).encode("utf-8"))
        yb, yl = _bytes_view(_exact_str(y).encode("utf-8"))
        tb, tl = _bytes_view(tag.encode("utf-8") if tag else b"")
        return self._take_json(self._lib.gl_index_locate_json(h, xb, xl, yb, yl, int(k), tb, tl))

    def partial(self, axis: str, val: Any) -> Dict[str, Any]:
        h = self._require_handle()
        if axis == "x":
            axis_code = 0
        elif axis == "y":
            axis_code = 1
        else:
            raise ValueError(f"axis must be 'x' or 'y', got {axis!r}")
        vb, vl = _bytes_view(_exact_str(val).encode("utf-8"))
        return self._take_json(self._lib.gl_index_partial_json(h, axis_code, vb, vl))

    def cliff_band(self, eps: Any, limit: int = 20) -> Dict[str, Any]:
        h = self._require_handle()
        eb, el = _bytes_view(_exact_str(eps).encode("utf-8"))
        return self._take_json(self._lib.gl_index_cliff_band_json(h, eb, el, int(limit)))

    def counterfactual(self, x: Any, y: Any, target: str, k: int = 5) -> Dict[str, Any]:
        h = self._require_handle()
        xb, xl = _bytes_view(_exact_str(x).encode("utf-8"))
        yb, yl = _bytes_view(_exact_str(y).encode("utf-8"))
        tb, tl = _bytes_view(str(target).encode("utf-8"))
        return self._take_json(
            self._lib.gl_index_counterfactual_json(h, xb, xl, yb, yl, tb, tl, int(k))
        )

    def stats(self) -> Dict[str, Any]:
        h = self._require_handle()
        return self._take_json(self._lib.gl_index_stats_json(h))

    @classmethod
    def batch_eval_2d(
        cls,
        atlas_bytes: bytes,
        rows_bytes: bytes,
        compare_atlas_bytes: Optional[bytes] = None,
        drifted_only: bool = False,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        ab, al = _bytes_view(atlas_bytes)
        cb, cl = _bytes_view(compare_atlas_bytes or b"")
        rb, rl = _bytes_view(rows_bytes)
        return cls._take_json_static(
            lib,
            lib.gl_atlas_batch_eval_json(ab, al, cb, cl, rb, rl, 1 if drifted_only else 0),
        )

    def update_atlas(self, atlas_bytes: bytes) -> Dict[str, Any]:
        h = self._require_handle()
        ab, al = _bytes_view(atlas_bytes)
        return self._take_json(self._lib.gl_index_update_atlas_json(h, ab, al))

    def box_query(self, x_min: Any, x_max: Any, y_min: Any, y_max: Any) -> Dict[str, Any]:
        h = self._require_handle()
        x0b, x0l = _bytes_view(_exact_str(x_min).encode("utf-8"))
        x1b, x1l = _bytes_view(_exact_str(x_max).encode("utf-8"))
        y0b, y0l = _bytes_view(_exact_str(y_min).encode("utf-8"))
        y1b, y1l = _bytes_view(_exact_str(y_max).encode("utf-8"))
        return self._take_json(
            self._lib.gl_index_box_query_json(h, x0b, x0l, x1b, x1l, y0b, y0l, y1b, y1l)
        )

    def mine_boundary(
        self,
        eps: Any,
        limit: int = 20,
        target: Optional[str] = None,
        k: int = 3,
    ) -> Dict[str, Any]:
        h = self._require_handle()
        eb, el = _bytes_view(_exact_str(eps).encode("utf-8"))
        tb, tl = _bytes_view(target.encode("utf-8") if target else b"")
        return self._take_json(
            self._lib.gl_index_mine_boundary_json(h, eb, el, int(limit), tb, tl, int(k))
        )

    @classmethod
    def _take_json_static(cls, lib: ctypes.CDLL, ptr: Any) -> Dict[str, Any]:
        if not ptr:
            raise RuntimeError(cls._read_last_error(lib))
        try:
            n = int(lib.gl_cstr_len(ptr))
            raw = ctypes.string_at(ptr, n)
            return json.loads(raw.decode("utf-8"))
        finally:
            lib.gl_string_free(ptr)

    @classmethod
    def compile_rules_bytes(
        cls,
        rules_bytes: bytes,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        rb, rl = _bytes_view(rules_bytes)
        return cls._take_json_static(lib, lib.gl_compile_rules_json(rb, rl))

    @classmethod
    def cond3d_partial_bytes(
        cls,
        spec_bytes: bytes,
        x: Any = None,
        y: Any = None,
        z: Any = None,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        sb, sl = _bytes_view(spec_bytes)
        xb, xl = _bytes_view(_exact_str(x).encode("utf-8") if x is not None else b"")
        yb, yl = _bytes_view(_exact_str(y).encode("utf-8") if y is not None else b"")
        zb, zl = _bytes_view(_exact_str(z).encode("utf-8") if z is not None else b"")
        return cls._take_json_static(lib, lib.gl_cond3d_partial_json(sb, sl, xb, xl, yb, yl, zb, zl))


class NativeCond3DIndex:
    """In-process C-ABI binding to a stateful `GlCond3DIndex` via stdlib `ctypes`."""

    def __init__(self, lib: ctypes.CDLL, handle: int) -> None:
        self._lib = lib
        self._handle: Optional[int] = handle

    @classmethod
    def from_rational_arrays(
        cls,
        spec_bytes: bytes,
        x_num: Any,
        x_den: Any,
        y_num: Any,
        y_den: Any,
        z_num: Any,
        z_den: Any,
        lib_path: Optional[str | Path] = None,
    ) -> "NativeCond3DIndex":
        lib = _load_ffi_cdll(lib_path)
        sb, sl = _bytes_view(spec_bytes)
        xn_p, n_xn, _k0 = _as_i64_array(x_num, "x_num")
        xd_p, n_xd, _k1 = _as_i64_array(x_den, "x_den")
        yn_p, n_yn, _k2 = _as_i64_array(y_num, "y_num")
        yd_p, n_yd, _k3 = _as_i64_array(y_den, "y_den")
        zn_p, n_zn, _k4 = _as_i64_array(z_num, "z_num")
        zd_p, n_zd, _k5 = _as_i64_array(z_den, "z_den")
        if not (n_xn == n_xd == n_yn == n_yd == n_zn == n_zd):
            raise ValueError(
                f"3D coordinate arrays must share length, got {(n_xn, n_xd, n_yn, n_yd, n_zn, n_zd)}"
            )
        handle = lib.gl_cond3d_index_new_rational_arrays(
            sb, sl, xn_p, xd_p, yn_p, yd_p, zn_p, zd_p, n_xn
        )
        if not handle:
            raise RuntimeError(NativeRegimeIndex._read_last_error(lib))
        return cls(lib, int(handle))

    def __enter__(self) -> "NativeCond3DIndex":
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.close()

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass

    def close(self) -> None:
        if self._handle:
            self._lib.gl_cond3d_index_free(self._handle)
            self._handle = None

    def _require_handle(self) -> int:
        if not self._handle:
            raise RuntimeError("NativeCond3DIndex is closed")
        return self._handle

    def update_spec(self, spec_bytes: bytes) -> Dict[str, Any]:
        h = self._require_handle()
        sb, sl = _bytes_view(spec_bytes)
        return NativeRegimeIndex._take_json_static(
            self._lib, self._lib.gl_cond3d_index_update_spec_json(h, sb, sl)
        )

    def box_query(
        self,
        x_min: Any,
        x_max: Any,
        y_min: Any,
        y_max: Any,
        z_min: Any,
        z_max: Any,
    ) -> Dict[str, Any]:
        h = self._require_handle()
        x0b, x0l = _bytes_view(_exact_str(x_min).encode("utf-8"))
        x1b, x1l = _bytes_view(_exact_str(x_max).encode("utf-8"))
        y0b, y0l = _bytes_view(_exact_str(y_min).encode("utf-8"))
        y1b, y1l = _bytes_view(_exact_str(y_max).encode("utf-8"))
        z0b, z0l = _bytes_view(_exact_str(z_min).encode("utf-8"))
        z1b, z1l = _bytes_view(_exact_str(z_max).encode("utf-8"))
        return NativeRegimeIndex._take_json_static(
            self._lib,
            self._lib.gl_cond3d_index_box_query_json(
                h, x0b, x0l, x1b, x1l, y0b, y0l, y1b, y1l, z0b, z0l, z1b, z1l
            ),
        )

    def batch_locate_knn_raw_rat(
        self,
        x_num: Any,
        x_den: Any,
        y_num: Any,
        y_den: Any,
        z_num: Any,
        z_den: Any,
        k: int = 5,
    ) -> Tuple[Any, Any, Any]:
        h = self._require_handle()
        k_int = int(k)
        if k_int < 0:
            raise ValueError(f"k must be >= 0, got {k_int}")
        xn_p, nq, _k0 = _as_i64_array(x_num, "x_num")
        xd_p, n_xd, _k1 = _as_i64_array(x_den, "x_den")
        yn_p, n_yn, _k2 = _as_i64_array(y_num, "y_num")
        yd_p, n_yd, _k3 = _as_i64_array(y_den, "y_den")
        zn_p, n_zn, _k4 = _as_i64_array(z_num, "z_num")
        zd_p, n_zd, _k5 = _as_i64_array(z_den, "z_den")
        if not (nq == n_xd == n_yn == n_yd == n_zn == n_zd):
            raise ValueError(
                f"3D batch query arrays must share length, got {(nq, n_xd, n_yn, n_yd, n_zn, n_zd)}"
            )
        verdict_buf = (ctypes.c_int32 * max(1, nq))()
        cnt_buf = (ctypes.c_uint32 * max(1, nq))()
        nbr_buf = (GlRawNeighbor * max(1, nq * k_int))()
        rc = int(
            self._lib.gl_cond3d_index_batch_locate_knn_raw_rat(
                h, xn_p, xd_p, yn_p, yd_p, zn_p, zd_p, nq, k_int, verdict_buf, cnt_buf, nbr_buf
            )
        )
        if rc != 0:
            raise RuntimeError(NativeRegimeIndex._read_last_error(self._lib))
        return verdict_buf, cnt_buf, nbr_buf

    @classmethod
    def batch_eval_3d(
        cls,
        spec_bytes: bytes,
        rows_bytes: bytes,
        compare_spec_bytes: Optional[bytes] = None,
        drifted_only: bool = False,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        sb, sl = _bytes_view(spec_bytes)
        cb, cl = _bytes_view(compare_spec_bytes or b"")
        rb, rl = _bytes_view(rows_bytes)
        return NativeRegimeIndex._take_json_static(
            lib,
            lib.gl_cond3d_batch_eval_json(sb, sl, cb, cl, rb, rl, 1 if drifted_only else 0),
        )

    @classmethod
    def cond3d_diff_bytes(
        cls,
        old_spec_bytes: bytes,
        new_spec_bytes: bytes,
        records_bytes: bytes,
        eps: Any = "5",
        limit: int = 20,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        ob, ol = _bytes_view(old_spec_bytes)
        nb, nl = _bytes_view(new_spec_bytes)
        rb, rl = _bytes_view(records_bytes)
        eb, el = _bytes_view(_exact_str(eps).encode("utf-8"))
        return NativeRegimeIndex._take_json_static(
            lib, lib.gl_cond3d_diff_json(ob, ol, nb, nl, rb, rl, eb, el, int(limit))
        )

    @classmethod
    def cond3d_diff_rational_arrays(
        cls,
        old_spec_bytes: bytes,
        new_spec_bytes: bytes,
        x_num: Any,
        x_den: Any,
        y_num: Any,
        y_den: Any,
        z_num: Any,
        z_den: Any,
        eps: Any = "5",
        limit: int = 25,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        ob, ol = _bytes_view(old_spec_bytes)
        nb, nl = _bytes_view(new_spec_bytes)
        xn_p, n_xn, _k0 = _as_i64_array(x_num, "x_num")
        xd_p, n_xd, _k1 = _as_i64_array(x_den, "x_den")
        yn_p, n_yn, _k2 = _as_i64_array(y_num, "y_num")
        yd_p, n_yd, _k3 = _as_i64_array(y_den, "y_den")
        zn_p, n_zn, _k4 = _as_i64_array(z_num, "z_num")
        zd_p, n_zd, _k5 = _as_i64_array(z_den, "z_den")
        if not (n_xn == n_xd == n_yn == n_yd == n_zn == n_zd):
            raise ValueError(
                f"3D diff coordinate arrays must share length, got {(n_xn, n_xd, n_yn, n_yd, n_zn, n_zd)}"
            )
        eb, el = _bytes_view(_exact_str(eps).encode("utf-8"))
        return NativeRegimeIndex._take_json_static(
            lib,
            lib.gl_cond3d_diff_rational_arrays(
                ob, ol, nb, nl, xn_p, xd_p, yn_p, yd_p, zn_p, zd_p, n_xn, eb, el, int(limit)
            ),
        )

    @classmethod
    def cond3d_counterfactual_bytes(
        cls,
        spec_bytes: bytes,
        x: Any,
        y: Any,
        z: Any,
        target: str,
        records_bytes: bytes = b"",
        k: int = 5,
        lib_path: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        lib = _load_ffi_cdll(lib_path)
        sb, sl = _bytes_view(spec_bytes)
        rb, rl = _bytes_view(records_bytes)
        xb, xl = _bytes_view(_exact_str(x).encode("utf-8"))
        yb, yl = _bytes_view(_exact_str(y).encode("utf-8"))
        zb, zl = _bytes_view(_exact_str(z).encode("utf-8"))
        tb, tl = _bytes_view(target.encode("utf-8"))
        return NativeRegimeIndex._take_json_static(
            lib, lib.gl_cond3d_counterfactual_json(sb, sl, rb, rl, xb, xl, yb, yl, zb, zl, tb, tl, int(k))
        )


class GraphulaLookupClient:
    def __init__(self, binary: Optional[str] = None) -> None:
        self.binary = binary or os.environ.get("GRAPHULA_LOOKUP_BIN") or "graphula-lookup"

    def _run_json(self, args: Sequence[str]) -> Dict[str, Any]:
        proc = subprocess.run([self.binary, *args], capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            raise RuntimeError(f"graphula-lookup {list(args)} failed ({proc.returncode}): {proc.stderr.strip()}")
        return json.loads(proc.stdout)

    def open_session(
        self,
        atlas: str | Path,
        records: Optional[str | Path] = None,
    ) -> GraphulaLookupSession:
        return GraphulaLookupSession(self.binary, atlas, records=records)

    def locate(
        self,
        atlas: str | Path,
        x: Any,
        y: Any,
        records: Optional[str | Path] = None,
        k: int = 5,
        tag: Optional[str] = None,
    ) -> Dict[str, Any]:
        args = ["locate", "--atlas", str(atlas), "--x", _exact_str(x), "--y", _exact_str(y), "--k", str(int(k)), "--json"]
        if records is not None:
            args.extend(["--records", str(records)])
        if tag:
            args.extend(["--tag", tag])
        return self._run_json(args)

    def partial(
        self,
        atlas: str | Path,
        axis: str,
        val: Any,
        records: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        if axis not in ("x", "y"):
            raise ValueError(f"axis must be 'x' or 'y', got {axis!r}")
        args = ["partial", "--atlas", str(atlas), f"--{axis}", _exact_str(val), "--json"]
        if records is not None:
            args.extend(["--records", str(records)])
        return self._run_json(args)

    def cliff_band(
        self,
        atlas: str | Path,
        records: str | Path,
        eps: Any,
        limit: int = 20,
    ) -> Dict[str, Any]:
        return self._run_json(
            ["cliff-band", "--atlas", str(atlas), "--records", str(records), "--eps", _exact_str(eps), "--limit", str(int(limit)), "--json"]
        )

    def counterfactual(
        self,
        atlas: str | Path,
        x: Any,
        y: Any,
        target: str,
        records: Optional[str | Path] = None,
        k: int = 5,
    ) -> Dict[str, Any]:
        args = ["counterfactual", "--atlas", str(atlas), "--x", _exact_str(x), "--y", _exact_str(y), "--target", target, "--k", str(int(k)), "--json"]
        if records is not None:
            args.extend(["--records", str(records)])
        return self._run_json(args)

    def stats(
        self,
        atlas: str | Path,
        records: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        args = ["stats", "--atlas", str(atlas), "--json"]
        if records is not None:
            args.extend(["--records", str(records)])
        return self._run_json(args)

    def diff_atlas(
        self,
        old_atlas: str | Path,
        new_atlas: str | Path,
        records: str | Path,
        eps: Any = "5",
        limit: int = 25,
        out_html: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        args = [
            "diff-atlas",
            "--old-atlas",
            str(old_atlas),
            "--new-atlas",
            str(new_atlas),
            "--records",
            str(records),
            "--eps",
            _exact_str(eps),
            "--limit",
            str(int(limit)),
            "--json",
        ]
        if out_html is not None:
            args.extend(["--out-html", str(out_html)])
        return self._run_json(args)

    def multi_locate(
        self,
        manifest: str | Path,
        axes: Dict[str, Any],
        circumstances: Optional[Dict[str, str]] = None,
        records: Optional[str | Path] = None,
        k: int = 5,
    ) -> Dict[str, Any]:
        args = ["multi-locate", "--manifest", str(manifest), "--k", str(int(k)), "--json"]
        if records is not None:
            args.extend(["--records", str(records)])
        for ax_name, ax_val in sorted(axes.items()):
            args.extend(["--axis", f"{ax_name}={_exact_str(ax_val)}"])
        for ck, cv in sorted((circumstances or {}).items()):
            args.extend(["--circumstance", f"{ck}={cv}"])
        return self._run_json(args)

    def multi_partial(
        self,
        manifest: str | Path,
        axes: Dict[str, Any],
        circumstances: Optional[Dict[str, str]] = None,
    ) -> Dict[str, Any]:
        args = ["multi-partial", "--manifest", str(manifest), "--json"]
        for ax_name, ax_val in sorted(axes.items()):
            args.extend(["--axis", f"{ax_name}={_exact_str(ax_val)}"])
        for ck, cv in sorted((circumstances or {}).items()):
            args.extend(["--circumstance", f"{ck}={cv}"])
        return self._run_json(args)

    def mine_boundary(
        self,
        atlas: str | Path,
        records: str | Path,
        eps: Any = "5",
        limit: int = 20,
        target: Optional[str] = None,
        k: int = 3,
    ) -> Dict[str, Any]:
        args = [
            "mine-boundary",
            "--atlas",
            str(atlas),
            "--records",
            str(records),
            "--eps",
            _exact_str(eps),
            "--limit",
            str(int(limit)),
            "--k",
            str(int(k)),
            "--json",
        ]
        if target:
            args.extend(["--target", target])
        return self._run_json(args)

    def compile_rules(
        self,
        rules: str | Path,
        out: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        args = ["compile-rules", "--rules", str(rules)]
        if out is not None:
            args.extend(["--out", str(out), "--json"])
        return self._run_json(args)

    def cond3d_slice(
        self,
        spec: str | Path,
        axis: str,
        val: Any,
        out_atlas: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        if axis not in ("x", "y", "z"):
            raise ValueError(f"axis must be 'x', 'y', or 'z', got {axis!r}")
        args = ["cond3d-slice", "--spec", str(spec), f"--{axis}", _exact_str(val), "--json"]
        if out_atlas is not None:
            args.extend(["--out-atlas", str(out_atlas)])
        return self._run_json(args)

    def cond3d_locate(
        self,
        spec: str | Path,
        x: Any,
        y: Any,
        z: Any,
        records: Optional[str | Path] = None,
        k: int = 5,
        tag: Optional[str] = None,
    ) -> Dict[str, Any]:
        args = [
            "cond3d-locate",
            "--spec",
            str(spec),
            "--x",
            _exact_str(x),
            "--y",
            _exact_str(y),
            "--z",
            _exact_str(z),
            "--k",
            str(int(k)),
            "--json",
        ]
        if records is not None:
            args.extend(["--records", str(records)])
        if tag:
            args.extend(["--tag", tag])
        return self._run_json(args)

    def box_query(
        self,
        atlas: str | Path,
        x_min: Any,
        x_max: Any,
        y_min: Any,
        y_max: Any,
    ) -> Dict[str, Any]:
        return self._run_json(
            [
                "box-query",
                "--atlas",
                str(atlas),
                "--x-min",
                _exact_str(x_min),
                "--x-max",
                _exact_str(x_max),
                "--y-min",
                _exact_str(y_min),
                "--y-max",
                _exact_str(y_max),
                "--json",
            ]
        )

    def cond3d_box(
        self,
        spec: str | Path,
        x_min: Any,
        x_max: Any,
        y_min: Any,
        y_max: Any,
        z_min: Any,
        z_max: Any,
    ) -> Dict[str, Any]:
        return self._run_json(
            [
                "cond3d-box",
                "--spec",
                str(spec),
                "--x-min",
                _exact_str(x_min),
                "--x-max",
                _exact_str(x_max),
                "--y-min",
                _exact_str(y_min),
                "--y-max",
                _exact_str(y_max),
                "--z-min",
                _exact_str(z_min),
                "--z-max",
                _exact_str(z_max),
                "--json",
            ]
        )

    def cond3d_partial(
        self,
        spec: str | Path,
        x: Any = None,
        y: Any = None,
        z: Any = None,
    ) -> Dict[str, Any]:
        args = ["cond3d-partial", "--spec", str(spec), "--json"]
        if x is not None:
            args.extend(["--x", _exact_str(x)])
        if y is not None:
            args.extend(["--y", _exact_str(y)])
        if z is not None:
            args.extend(["--z", _exact_str(z)])
        return self._run_json(args)

    def cond3d_diff(
        self,
        old_spec: str | Path,
        new_spec: str | Path,
        records: str | Path,
        eps: Any = "5",
        limit: int = 20,
    ) -> Dict[str, Any]:
        return self._run_json(
            [
                "cond3d-diff",
                "--old-spec",
                str(old_spec),
                "--new-spec",
                str(new_spec),
                "--records",
                str(records),
                "--eps",
                _exact_str(eps),
                "--limit",
                str(int(limit)),
                "--json",
            ]
        )

    def cond3d_counterfactual(
        self,
        spec: str | Path,
        x: Any,
        y: Any,
        z: Any,
        target: str,
        records: Optional[str | Path] = None,
        k: int = 5,
    ) -> Dict[str, Any]:
        args = [
            "cond3d-counterfactual",
            "--spec",
            str(spec),
            "--x",
            _exact_str(x),
            "--y",
            _exact_str(y),
            "--z",
            _exact_str(z),
            "--target",
            target,
            "--k",
            str(int(k)),
            "--json",
        ]
        if records is not None:
            args.extend(["--records", str(records)])
        return self._run_json(args)

    def cond3d_bench(
        self,
        spec: str | Path,
        n_records: int = 100_000,
        n_queries: int = 2_000,
    ) -> Dict[str, Any]:
        return self._run_json(
            [
                "cond3d-bench",
                "--spec",
                str(spec),
                "--n-records",
                str(int(n_records)),
                "--n-queries",
                str(int(n_queries)),
                "--json",
            ]
        )

    def batch_eval_2d(
        self,
        atlas: str | Path,
        rows_jsonl: bytes,
        compare: Optional[str | Path] = None,
        drifted_only: bool = False,
    ) -> Dict[str, Any]:
        args = ["batch-eval", "--atlas", str(atlas), "--input", "-"]
        if compare is not None:
            args.extend(["--compare", str(compare)])
        if drifted_only:
            args.append("--drifted-only")
        args.append("--json")
        proc = subprocess.run(
            [self.binary, *args],
            input=rows_jsonl,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
        return json.loads(proc.stdout.decode("utf-8"))

    def batch_eval_3d(
        self,
        spec: str | Path,
        rows_jsonl: bytes,
        compare: Optional[str | Path] = None,
        drifted_only: bool = False,
    ) -> Dict[str, Any]:
        args = ["batch-eval", "--spec", str(spec), "--input", "-"]
        if compare is not None:
            args.extend(["--compare", str(compare)])
        if drifted_only:
            args.append("--drifted-only")
        args.append("--json")
        proc = subprocess.run(
            [self.binary, *args],
            input=rows_jsonl,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
        return json.loads(proc.stdout.decode("utf-8"))

    def convex_query(self, atlas: str | Path, polygon_json: bytes | str) -> Dict[str, Any]:
        payload = polygon_json.encode("utf-8") if isinstance(polygon_json, str) else polygon_json
        proc = subprocess.run(
            [self.binary, "convex-query", "--atlas", str(atlas), "--polygon-file", "-", "--json"],
            input=payload,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
        return json.loads(proc.stdout.decode("utf-8"))

    def calibrate_2d(
        self,
        axis_x: str,
        axis_y: str,
        pairs_jsonl: bytes,
        alpha: str = "0.10",
        shape: str = "hull",
    ) -> Dict[str, Any]:
        proc = subprocess.run(
            [
                self.binary,
                "calibrate",
                "--dim",
                "2",
                "--axis-x",
                axis_x,
                "--axis-y",
                axis_y,
                "--shape",
                shape,
                "--alpha",
                str(alpha),
                "--input",
                "-",
                "--json",
            ],
            input=pairs_jsonl,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
        return json.loads(proc.stdout.decode("utf-8"))

    def tier_eval_3d(
        self,
        spec: str | Path,
        tiers: str | Path,
        rows_jsonl: bytes,
    ) -> Dict[str, Any]:
        proc = subprocess.run(
            [
                self.binary,
                "tier-eval",
                "--spec",
                str(spec),
                "--tiers",
                str(tiers),
                "--input",
                "-",
                "--json",
            ],
            input=rows_jsonl,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
        return json.loads(proc.stdout.decode("utf-8"))

    def extract_facets(
        self,
        schema: str | Path,
        text: bytes | str,
        doc_id: str = "doc_1",
        spec: Optional[str | Path] = None,
    ) -> Dict[str, Any]:
        payload = text.encode("utf-8") if isinstance(text, str) else text
        args = ["extract", "--schema", str(schema), "--input", "-", "--id", doc_id]
        if spec is not None:
            args.extend(["--spec", str(spec)])
        args.append("--json")
        proc = subprocess.run(
            [self.binary, *args],
            input=payload,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
        return json.loads(proc.stdout.decode("utf-8"))

    def bench(
        self,
        atlas: str | Path,
        n_records: int = 100_000,
        n_queries: int = 2_000,
        eps: Any = "5",
    ) -> Dict[str, Any]:
        return self._run_json(
            ["bench", "--atlas", str(atlas), "--n-records", str(n_records), "--n-queries", str(n_queries), "--eps", _exact_str(eps), "--json"]
        )
