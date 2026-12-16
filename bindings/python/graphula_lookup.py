"""Thin stdlib-only Python wrapper and persistent session client for `graphula-lookup`."""

from __future__ import annotations

import json
import os
import subprocess
from decimal import Decimal
from pathlib import Path
from typing import Any, Dict, Optional, Sequence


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
