"""Thin stdlib-only Python wrapper for the graphula-lookup CLI (--json contract)."""

from __future__ import annotations

import json
import os
import subprocess
from decimal import Decimal
from pathlib import Path
from typing import Any, Dict, Optional, Sequence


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


class GraphulaLookupClient:
    def __init__(self, binary: Optional[str] = None) -> None:
        self.binary = binary or os.environ.get("GRAPHULA_LOOKUP_BIN") or "graphula-lookup"

    def _run_json(self, args: Sequence[str]) -> Dict[str, Any]:
        proc = subprocess.run([self.binary, *args], capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            raise RuntimeError(f"graphula-lookup {list(args)} failed ({proc.returncode}): {proc.stderr.strip()}")
        return json.loads(proc.stdout)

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
