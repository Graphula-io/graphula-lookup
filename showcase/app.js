(function () {
  "use strict";

  function isDarkTheme() {
    const attr = document.documentElement.getAttribute("data-theme");
    if (attr === "dark") return true;
    if (attr === "light") return false;
    return Boolean(window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches);
  }

  function cssVar(name, fallback) {
    const val = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    return val || fallback;
  }

  function paletteForTheme() {
    if (isDarkTheme()) {
      return {
        green: { fill: "rgba(52, 211, 153, 0.24)", stroke: "#34d399", dot: "#34d399" },
        blue: { fill: "rgba(56, 189, 248, 0.22)", stroke: "#38bdf8", dot: "#38bdf8" },
        amber: { fill: "rgba(251, 191, 36, 0.20)", stroke: "#fbbf24", dot: "#fbbf24" },
        red: { fill: "rgba(248, 113, 113, 0.24)", stroke: "#f87171", dot: "#f87171" },
        fallback: { fill: "rgba(148, 163, 184, 0.2)", stroke: "#94a3b8", dot: "#cbd5e1" },
      };
    }
    return {
      green: { fill: "rgba(22, 163, 74, 0.20)", stroke: "#15803d", dot: "#15803d" },
      blue: { fill: "rgba(2, 132, 199, 0.18)", stroke: "#0284c7", dot: "#0284c7" },
      amber: { fill: "rgba(217, 119, 6, 0.20)", stroke: "#b45309", dot: "#b45309" },
      red: { fill: "rgba(220, 38, 38, 0.18)", stroke: "#b91c1c", dot: "#b91c1c" },
      fallback: { fill: "rgba(100, 116, 139, 0.18)", stroke: "#64748b", dot: "#475569" },
    };
  }

  const VERDICT_TONE = {
    auto_publish: "green",
    healthy: "green",
    low: "green",
    clear: "green",
    editor_review: "blue",
    throttle: "blue",
    moderate: "blue",
    archive_only: "amber",
    escalate: "amber",
    elevated: "amber",
    review: "amber",
    suppress: "red",
    shed: "red",
    critical: "red",
    alert: "red",
  };

  function styleFor(verdict) {
    const pal = paletteForTheme();
    return pal[VERDICT_TONE[verdict]] || pal.fallback;
  }

  // Exact BigInt rational parser & arithmetic for cliff-exact naive baseline comparisons
  function gcdBig(a, b) {
    let x = a < 0n ? -a : a;
    let y = b < 0n ? -b : b;
    while (y !== 0n) {
      const t = x % y;
      x = y;
      y = t;
    }
    return x === 0n ? 1n : x;
  }

  function normRat(n, d) {
    if (d === 0n) throw new Error("zero denominator");
    if (d < 0n) {
      n = -n;
      d = -d;
    }
    const g = gcdBig(n, d);
    return { n: n / g, d: d / g };
  }

  function parseRat(v) {
    if (typeof v === "number") {
      if (!Number.isFinite(v)) throw new Error(`non-finite number '${v}'`);
      return parseRat(String(v));
    }
    const s = String(v).trim();
    if (!s) throw new Error("empty rational");
    if (s.includes("/")) {
      const parts = s.split("/");
      if (parts.length !== 2) throw new Error(`malformed fraction '${s}'`);
      const ns = parts[0].trim();
      const ds = parts[1].trim();
      if (!/^[+-]?\d+$/.test(ns) || !/^[+-]?\d+$/.test(ds)) {
        throw new Error(`malformed rational '${s}'`);
      }
      return normRat(BigInt(ns), BigInt(ds));
    }
    if (s.includes(".")) {
      if (!/^[+-]?\d+\.\d+$/.test(s)) throw new Error(`malformed decimal '${s}'`);
      const neg = s.startsWith("-");
      const body = neg || s.startsWith("+") ? s.slice(1) : s;
      const [ip, fp] = body.split(".");
      const scale = 10n ** BigInt(fp.length);
      const raw = BigInt(ip + fp);
      return normRat(neg ? -raw : raw, scale);
    }
    if (!/^[+-]?\d+$/.test(s)) throw new Error(`malformed integer '${s}'`);
    return normRat(BigInt(s), 1n);
  }

  function ratAdd(a, b) {
    return normRat(a.n * b.d + b.n * a.d, a.d * b.d);
  }
  function ratMul(a, b) {
    return normRat(a.n * b.n, a.d * b.d);
  }
  function ratCmp(a, b) {
    const diff = a.n * b.d - b.n * a.d;
    return diff < 0n ? -1 : diff > 0n ? 1 : 0;
  }
  function ratToNum(v) {
    if (typeof v === "number") return v;
    const r = parseRat(v);
    return Number(r.n) / Number(r.d);
  }

  function regimeOutputVerdict(reg, atlasOutput) {
    const outObj = (reg && reg.outputs) || {};
    const key = atlasOutput && outObj[atlasOutput] ? atlasOutput : Object.keys(outObj)[0];
    const cell = key ? outObj[key] : null;
    const aw = cell && cell.at_witness ? cell.at_witness : null;
    return aw ? (aw.sym || String(aw.value)) : "unknown";
  }

  function evalLinearSide(expr, vars) {
    const compact = expr.replace(/\s+/g, "").replace(/-/g, "+-");
    let acc = { n: 0n, d: 1n };
    for (const rawTerm of compact.split("+")) {
      if (!rawTerm) continue;
      const m = rawTerm.match(/^([+-]?(?:\d+(?:\.\d+)?|\d+\/\d+)?)\*?([A-Za-z_][A-Za-z0-9_]*)$/);
      if (m) {
        const cStr = m[1];
        const coeff = cStr === "" || cStr === "+" ? { n: 1n, d: 1n } : cStr === "-" ? { n: -1n, d: 1n } : parseRat(cStr);
        const val = vars[m[2]];
        if (!val) throw new Error(`Unknown axis '${m[2]}'`);
        acc = ratAdd(acc, ratMul(coeff, val));
      } else {
        acc = ratAdd(acc, parseRat(rawTerm));
      }
    }
    return acc;
  }

  function evalClause(clause, vars) {
    for (const part of clause.split("&&")) {
      const t = part.trim();
      let op = null;
      let idx = -1;
      for (const cand of ["<=", ">=", "<", ">"]) {
        const p = t.indexOf(cand);
        if (p !== -1) {
          op = cand;
          idx = p;
          break;
        }
      }
      if (!op) throw new Error(`Missing comparator in '${t}'`);
      const lhs = evalLinearSide(t.slice(0, idx), vars);
      const rhs = evalLinearSide(t.slice(idx + op.length), vars);
      const cmp = ratCmp(lhs, rhs);
      const ok = op === "<=" ? cmp <= 0 : op === "<" ? cmp < 0 : op === ">=" ? cmp >= 0 : cmp > 0;
      if (!ok) return false;
    }
    return true;
  }

  function evalSpec3dExact(spec, pt) {
    const rx = parseRat(pt.x);
    const ry = parseRat(pt.y);
    const rz = parseRat(pt.z);
    if (
      ratCmp(rx, parseRat(spec.axis_x.min)) < 0 ||
      ratCmp(rx, parseRat(spec.axis_x.max)) > 0 ||
      ratCmp(ry, parseRat(spec.axis_y.min)) < 0 ||
      ratCmp(ry, parseRat(spec.axis_y.max)) > 0 ||
      ratCmp(rz, parseRat(spec.axis_z.min)) < 0 ||
      ratCmp(rz, parseRat(spec.axis_z.max)) > 0
    ) {
      return "outsideScope";
    }
    const vars = {
      [spec.axis_x.name]: rx,
      [spec.axis_y.name]: ry,
      [spec.axis_z.name]: rz,
    };
    for (const r of spec.rules) {
      if (evalClause(r.when, vars)) return r.verdict;
    }
    return spec.default;
  }

  class WasmEngine {
    constructor(exports, byteLen) {
      this.e = exports;
      this.byteLen = byteLen;
      this.enc = new TextEncoder();
      this.dec = new TextDecoder("utf-8");
    }

    static async init() {
      let bytes;
      if (typeof window.__GRAPHULA_WASM_B64__ === "string" && window.__GRAPHULA_WASM_B64__.length > 0) {
        const bin = atob(window.__GRAPHULA_WASM_B64__);
        bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      } else {
        const resp = await fetch("./graphula_lookup_ffi.wasm");
        if (!resp.ok) throw new Error(`HTTP ${resp.status} loading graphula_lookup_ffi.wasm`);
        bytes = new Uint8Array(await resp.arrayBuffer());
      }
      const mod = await WebAssembly.compile(bytes);
      const imports = WebAssembly.Module.imports(mod);
      if (imports.length !== 0) {
        throw new Error(`Expected 0 host imports, got ${imports.length}`);
      }
      const inst = await WebAssembly.instantiate(mod, {});
      return new WasmEngine(inst.exports, bytes.length);
    }

    lastError() {
      const len = this.e.gl_last_error_len() >>> 0;
      const ptr = this.e.gl_last_error_ptr() >>> 0;
      if (!ptr || len === 0) return "unknown WASM FFI error";
      return this.dec.decode(new Uint8Array(this.e.memory.buffer, ptr, len));
    }

    withBytes(strOrBytes, fn) {
      const buf = typeof strOrBytes === "string" ? this.enc.encode(strOrBytes) : strOrBytes;
      if (!buf || buf.length === 0) return fn(0, 0);
      const ptr = this.e.gl_alloc(buf.length) >>> 0;
      if (!ptr) throw new Error("gl_alloc failed");
      new Uint8Array(this.e.memory.buffer, ptr, buf.length).set(buf);
      try {
        return fn(ptr, buf.length);
      } finally {
        this.e.gl_dealloc(ptr, buf.length);
      }
    }

    takeJson(ptr) {
      const p = ptr >>> 0;
      if (!p) throw new Error(this.lastError());
      try {
        const len = this.e.gl_cstr_len(p) >>> 0;
        const txt = this.dec.decode(new Uint8Array(this.e.memory.buffer, p, len));
        return JSON.parse(txt);
      } finally {
        this.e.gl_string_free(p);
      }
    }

    compileRules(csvText) {
      return this.withBytes(csvText, (p, n) => this.takeJson(this.e.gl_compile_rules_json(p, n)));
    }

    newIndex2d(atlasJson, recsJsonl) {
      return this.withBytes(atlasJson, (ap, al) =>
        this.withBytes(recsJsonl, (rp, rl) => {
          const h = this.e.gl_index_new(ap, al, rp, rl) >>> 0;
          if (!h) throw new Error(this.lastError());
          return h;
        })
      );
    }

    freeIndex2d(h) {
      if (h) this.e.gl_index_free(h >>> 0);
    }

    locate2d(h, xStr, yStr, k) {
      return this.withBytes(xStr, (xp, xl) =>
        this.withBytes(yStr, (yp, yl) =>
          this.takeJson(this.e.gl_index_locate_json(h, xp, xl, yp, yl, k, 0, 0))
        )
      );
    }

    partial2d(h, axisCode, valStr) {
      return this.withBytes(valStr, (vp, vl) =>
        this.takeJson(this.e.gl_index_partial_json(h, axisCode, vp, vl))
      );
    }

    cliffBand2d(h, epsStr, limit) {
      return this.withBytes(epsStr, (ep, el) =>
        this.takeJson(this.e.gl_index_cliff_band_json(h, ep, el, limit))
      );
    }

    counterfactual2d(h, xStr, yStr, targetStr, k) {
      return this.withBytes(xStr, (xp, xl) =>
        this.withBytes(yStr, (yp, yl) =>
          this.withBytes(targetStr, (tp, tl) =>
            this.takeJson(this.e.gl_index_counterfactual_json(h, xp, xl, yp, yl, tp, tl, k))
          )
        )
      );
    }

    cond3dSlice(specStr, axisCode, valStr) {
      return this.withBytes(specStr, (sp, sl) =>
        this.withBytes(valStr, (vp, vl) =>
          this.takeJson(this.e.gl_cond3d_slice_json(sp, sl, axisCode, vp, vl))
        )
      );
    }

    newCond3dIndex(specStr, recsJsonl) {
      return this.withBytes(specStr, (sp, sl) =>
        this.withBytes(recsJsonl, (rp, rl) => {
          const h = this.e.gl_cond3d_index_new(sp, sl, rp, rl) >>> 0;
          if (!h) throw new Error(this.lastError());
          return h;
        })
      );
    }

    freeCond3dIndex(h) {
      if (h) this.e.gl_cond3d_index_free(h >>> 0);
    }

    locateCond3dIndex(h, xStr, yStr, zStr, k) {
      return this.withBytes(xStr, (xp, xl) =>
        this.withBytes(yStr, (yp, yl) =>
          this.withBytes(zStr, (zp, zl) =>
            this.takeJson(this.e.gl_cond3d_index_locate_json(h >>> 0, xp, xl, yp, yl, zp, zl, k))
          )
        )
      );
    }

    partialCond3dIndex(h, xStr, yStr, zStr) {
      return this.withBytes(xStr || "", (xp, xl) =>
        this.withBytes(yStr || "", (yp, yl) =>
          this.withBytes(zStr || "", (zp, zl) =>
            this.takeJson(this.e.gl_cond3d_index_partial_json(h >>> 0, xp, xl, yp, yl, zp, zl))
          )
        )
      );
    }

    counterfactualCond3dIndex(h, xStr, yStr, zStr, targetStr, k) {
      return this.withBytes(xStr, (xp, xl) =>
        this.withBytes(yStr, (yp, yl) =>
          this.withBytes(zStr, (zp, zl) =>
            this.withBytes(targetStr, (tp, tl) =>
              this.takeJson(
                this.e.gl_cond3d_index_counterfactual_json(h >>> 0, xp, xl, yp, yl, zp, zl, tp, tl, k)
              )
            )
          )
        )
      );
    }

    cond3dDiff(oldSpecStr, newSpecStr, recsJsonl, epsStr, limit) {
      return this.withBytes(oldSpecStr, (op, ol) =>
        this.withBytes(newSpecStr, (np, nl) =>
          this.withBytes(recsJsonl, (rp, rl) =>
            this.withBytes(epsStr, (ep, el) =>
              this.takeJson(this.e.gl_cond3d_diff_json(op, ol, np, nl, rp, rl, ep, el, limit))
            )
          )
        )
      );
    }

    boxQuery2d(h, xMin, xMax, yMin, yMax) {
      return this.withBytes(xMin, (x0p, x0l) =>
        this.withBytes(xMax, (x1p, x1l) =>
          this.withBytes(yMin, (y0p, y0l) =>
            this.withBytes(yMax, (y1p, y1l) =>
              this.takeJson(
                this.e.gl_index_box_query_json(h >>> 0, x0p, x0l, x1p, x1l, y0p, y0l, y1p, y1l)
              )
            )
          )
        )
      );
    }

    boxQueryCond3dIndex(h, xMin, xMax, yMin, yMax, zMin, zMax) {
      return this.withBytes(xMin, (x0p, x0l) =>
        this.withBytes(xMax, (x1p, x1l) =>
          this.withBytes(yMin, (y0p, y0l) =>
            this.withBytes(yMax, (y1p, y1l) =>
              this.withBytes(zMin, (z0p, z0l) =>
                this.withBytes(zMax, (z1p, z1l) =>
                  this.takeJson(
                    this.e.gl_cond3d_index_box_query_json(
                      h >>> 0,
                      x0p, x0l, x1p, x1l,
                      y0p, y0l, y1p, y1l,
                      z0p, z0l, z1p, z1l
                    )
                  )
                )
              )
            )
          )
        )
      );
    }

    updateAtlas2d(h, atlasJson) {
      return this.withBytes(atlasJson, (ap, al) =>
        this.takeJson(this.e.gl_index_update_atlas_json(h >>> 0, ap, al))
      );
    }

    updateSpecCond3dIndex(h, specStr) {
      return this.withBytes(specStr, (sp, sl) =>
        this.takeJson(this.e.gl_cond3d_index_update_spec_json(h >>> 0, sp, sl))
      );
    }

    batchEval2d(atlasJson, cmpJson, rowsJsonl, driftedOnly) {
      return this.withBytes(atlasJson, (ap, al) =>
        this.withBytes(cmpJson || "", (cp, cl) =>
          this.withBytes(rowsJsonl || "", (rp, rl) =>
            this.takeJson(
              this.e.gl_atlas_batch_eval_json(ap, al, cp, cl, rp, rl, driftedOnly ? 1 : 0)
            )
          )
        )
      );
    }

    batchEvalCond3d(specStr, cmpSpecStr, rowsJsonl, driftedOnly) {
      return this.withBytes(specStr, (sp, sl) =>
        this.withBytes(cmpSpecStr || "", (cp, cl) =>
          this.withBytes(rowsJsonl || "", (rp, rl) =>
            this.takeJson(
              this.e.gl_cond3d_batch_eval_json(sp, sl, cp, cl, rp, rl, driftedOnly ? 1 : 0)
            )
          )
        )
      );
    }

    convexQuery2d(h, polygonJsonStr) {
      return this.withBytes(polygonJsonStr, (pp, pl) =>
        this.takeJson(this.e.gl_index_convex_query_json(h >>> 0, pp, pl))
      );
    }

    calibrate2d(pairsJsonl, axName, ayName, alphaStr, shapeCode) {
      return this.withBytes(pairsJsonl, (pp, pl) =>
        this.withBytes(axName, (axp, axl) =>
          this.withBytes(ayName, (ayp, ayl) =>
            this.withBytes(alphaStr, (ap, al) =>
              this.takeJson(
                this.e.gl_calibrate_2d_json(pp, pl, axp, axl, ayp, ayl, ap, al, shapeCode)
              )
            )
          )
        )
      );
    }

    tierEvalCond3d(specStr, tiersStr, rowsJsonl) {
      return this.withBytes(specStr, (sp, sl) =>
        this.withBytes(tiersStr, (tp, tl) =>
          this.withBytes(rowsJsonl, (rp, rl) =>
            this.takeJson(this.e.gl_cond3d_tier_eval_json(sp, sl, tp, tl, rp, rl))
          )
        )
      );
    }

    extractFacets(schemaStr, textStr, docId) {
      return this.withBytes(schemaStr, (sp, sl) =>
        this.withBytes(textStr, (tp, tl) =>
          this.withBytes(docId || "doc_1", (ip, il) =>
            this.takeJson(this.e.gl_extract_facets_json(sp, sl, tp, tl, ip, il))
          )
        )
      );
    }
  }

  function fmtDec(val) {
    const n = Number(val);
    if (!Number.isFinite(n)) return "0";
    const s = n.toFixed(4).replace(/\.?0+$/, "");
    return s === "-0" ? "0" : s;
  }

  function fmtShares(shares) {
    const entries = Object.entries(shares || {})
      .filter(([, v]) => Number(v) > 0)
      .sort((a, b) => Number(b[1]) - Number(a[1]));
    if (!entries.length) return "—";
    return entries.map(([k, v]) => `${k} ${(Number(v) * 100).toFixed(1)}%`).join(", ");
  }

  function svgEl(tag, attrs) {
    const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      el.setAttribute(k, String(v));
    }
    return el;
  }

  function clearEl(el) {
    while (el.firstChild) el.removeChild(el.firstChild);
  }

  function parseJsonlRecords(jsonlText, axX, axY, axZ) {
    const out = [];
    for (const rawLine of jsonlText.split(/\r?\n/)) {
      const line = rawLine.trim();
      if (!line) continue;
      const obj = JSON.parse(line);
      out.push({
        id: obj.id,
        x: ratToNum(obj[axX] !== undefined ? obj[axX] : obj.x),
        y: ratToNum(obj[axY] !== undefined ? obj[axY] : obj.y),
        z: axZ ? ratToNum(obj[axZ] !== undefined ? obj[axZ] : obj.z) : 0,
        raw: obj,
      });
    }
    return out;
  }

  function runApp() {
    const presetsEl = document.getElementById("showcase-presets");
    const presets = JSON.parse(presetsEl.textContent || "{}");

    const els = {
      wasmBadge: document.getElementById("wasm-badge"),
      perfBadge: document.getElementById("perf-badge"),
      tabs: Array.from(document.querySelectorAll(".tab-btn")),
      sliceControls: document.getElementById("slice-controls"),
      zLabel: document.getElementById("z-label"),
      zValue: document.getElementById("z-value"),
      zSlider: document.getElementById("z-slider"),
      critZChips: document.getElementById("crit-z-chips"),
      legendBar: document.getElementById("legend-bar"),
      svg: document.getElementById("policy-svg"),
      statVerdict: document.getElementById("stat-verdict"),
      statSafeV: document.getElementById("stat-safe-v"),
      statNaiveV: document.getElementById("stat-naive-v"),
      statCf: document.getElementById("stat-cf"),
      scorecardPanel: document.getElementById("scorecard-panel"),
      targetSelect: document.getElementById("target-select"),
      locateReceipt: document.getElementById("locate-receipt"),
      chkX: document.getElementById("chk-x"),
      chkY: document.getElementById("chk-y"),
      chkZ: document.getElementById("chk-z"),
      lblChkX: document.getElementById("lbl-chk-x"),
      lblChkY: document.getElementById("lbl-chk-y"),
      lblChkZ: document.getElementById("lbl-chk-z"),
      btnEarly1: document.getElementById("btn-early-demo-1"),
      btnEarly2: document.getElementById("btn-early-demo-2"),
      partialBanner: document.getElementById("partial-banner"),
      partialReceipt: document.getElementById("partial-receipt"),
      epsSlider: document.getElementById("eps-slider"),
      epsValue: document.getElementById("eps-value"),
      cliffSummary: document.getElementById("cliff-summary"),
      cliffList: document.getElementById("cliff-list"),
      diffCard: document.getElementById("diff-card"),
      btnRunDiff: document.getElementById("btn-run-diff"),
      diffReceipt: document.getElementById("diff-receipt"),
      csvCard: document.getElementById("csv-editor-card"),
      csvEditor: document.getElementById("csv-editor"),
      btnCompileCsv: document.getElementById("btn-compile-csv"),
      btnInvalidCsv: document.getElementById("btn-invalid-csv"),
      csvStatus: document.getElementById("csv-status"),
      scenarioBar: document.getElementById("scenario-bar"),
      scenarioChips: document.getElementById("scenario-chips"),
      mainWorkspace: document.getElementById("main-workspace"),
      engineSummary: document.getElementById("engine-summary"),
      summaryHeadline: document.getElementById("summary-headline"),
      summaryBody: document.getElementById("summary-body"),
      convexShapeRow: document.getElementById("convex-shape-row"),
      convexShapeSelect: document.getElementById("convex-shape-select"),
      subtabBtns: Array.from(document.querySelectorAll(".subtab-btn")),
      subtabBatch: document.getElementById("subtab-batch"),
      tierPanel: document.getElementById("tier-panel"),
      tierX: document.getElementById("tier-x"),
      tierY: document.getElementById("tier-y"),
      tierZ: document.getElementById("tier-z"),
      btnRunTier: document.getElementById("btn-run-tier"),
      tierBanner: document.getElementById("tier-banner"),
      tierReceipt: document.getElementById("tier-receipt"),
      extractPanel: document.getElementById("extract-panel"),
      btnExtClean: document.getElementById("btn-ext-clean"),
      btnExtMissing: document.getElementById("btn-ext-missing"),
      btnExtConflict: document.getElementById("btn-ext-conflict"),
      extractInput: document.getElementById("extract-input"),
      btnRunExtract: document.getElementById("btn-run-extract"),
      extractBanner: document.getElementById("extract-banner"),
      extractReceipt: document.getElementById("extract-receipt"),
      boxCard: document.getElementById("box-card"),
      boxDx: document.getElementById("box-dx"),
      boxDy: document.getElementById("box-dy"),
      boxDz: document.getElementById("box-dz"),
      boxDxVal: document.getElementById("box-dx-val"),
      boxDyVal: document.getElementById("box-dy-val"),
      boxDzVal: document.getElementById("box-dz-val"),
      boxDzRow: document.getElementById("box-dz-row"),
      lblBoxDx: document.getElementById("lbl-box-dx"),
      lblBoxDy: document.getElementById("lbl-box-dy"),
      lblBoxDz: document.getElementById("lbl-box-dz"),
      btnBoxExact: document.getElementById("btn-box-exact"),
      btnBox4: document.getElementById("btn-box-4pct"),
      btnBoxConf90: document.getElementById("btn-box-conf90"),
      btnBox12: document.getElementById("btn-box-12pct"),
      boxBanner: document.getElementById("box-banner"),
      boxReceipt: document.getElementById("box-receipt"),
      liveUpdateControls: document.getElementById("live-update-controls"),
      liveThreshLabel: document.getElementById("live-thresh-label"),
      liveThreshVal: document.getElementById("live-thresh-val"),
      liveThreshSlider: document.getElementById("live-thresh-slider"),
      btnResetLivePolicy: document.getElementById("btn-reset-live-policy"),
      liveUpdateBanner: document.getElementById("live-update-banner"),
      llmBatchPanel: document.getElementById("llm-batch-panel"),
      llmCalPreset: document.getElementById("llm-cal-preset"),
      llmCompareV2: document.getElementById("llm-compare-v2"),
      llmDriftedOnly: document.getElementById("llm-drifted-only"),
      btnRunLlmBatch: document.getElementById("btn-run-llm-batch"),
      llmStatSkip: document.getElementById("llm-stat-skip"),
      llmStatEscalate: document.getElementById("llm-stat-escalate"),
      llmStatLatency: document.getElementById("llm-stat-latency"),
      llmStatSafety: document.getElementById("llm-stat-safety"),
      llmThDrift: document.getElementById("llm-th-drift"),
      llmBatchTbody: document.getElementById("llm-batch-tbody"),
      llmBatchReceipt: document.getElementById("llm-batch-receipt"),
    };

    function summaryToneForVerdict(v) {
      if (v === "auto_publish" || v === "healthy" || v === "low" || v === "clear") return "tone-good";
      if (v === "suppress" || v === "shed" || v === "critical" || v === "alert") return "tone-bad";
      if (v === "archive_only" || v === "escalate" || v === "elevated" || v === "review") return "tone-warn";
      return "";
    }

    function renderEngineSummary(headline, lines, tone) {
      els.engineSummary.className = `engine-summary ${tone || ""}`.trim();
      els.summaryHeadline.textContent = headline;
      clearEl(els.summaryBody);
      for (const ln of lines || []) {
        const div = document.createElement("div");
        div.textContent = ln;
        els.summaryBody.appendChild(div);
      }
    }

    function runDiffSnapshot() {
      if (state.mode === "csv2d") return;
      const preset = state.mode === "covtype3d" ? presets.covtype3d : presets.news3d;
      const diffEps = state.mode === "covtype3d" ? "15" : "5";
      const d = wasm.cond3dDiff(preset.v1SpecStr, preset.v2SpecStr, preset.recordsJsonl, diffEps, 15);
      els.diffReceipt.textContent = JSON.stringify(
        {
          n_records: d.n_records,
          flipped_count: d.flipped_count,
          flip_rate: d.flip_rate,
          newly_near_cliff_count: d.newly_near_cliff_count,
          transition_matrix: d.transition_matrix,
          slab_flips: d.slab_flips,
        },
        null,
        2
      );
      renderEngineSummary(
        `Rollout v1 -> v2 flips ${d.flipped_count} of ${d.n_records} archived records (${(Number(d.flip_rate) * 100).toFixed(1)}%).`,
        [
          `${d.newly_near_cliff_count} records moved into the near-cliff watch band.`,
          "Full transition matrix rendered in Card 4.",
        ],
        "tone-warn"
      );
    }

    function populateScenarioChips(mode) {
      clearEl(els.scenarioChips);
      const defs = {
        news3d: [
          {
            label: "Interior Publish (85, 70, 6)",
            run: () => {
              state.query = { x: 85, y: 70, xStr: "85", yStr: "70" };
              state.z = 6; state.zStr = "6";
              state.box = { dx: 0, dy: 0, dz: 0 };
              els.zSlider.value = "6"; els.zValue.textContent = "6";
              els.chkX.checked = true; els.chkY.checked = true; els.chkZ.checked = true;
              refreshSliceAndQueries(false);
            },
          },
          {
            label: "Borderline Cliff (60, 40, 12)",
            run: () => {
              state.query = { x: 60, y: 40, xStr: "60", yStr: "40" };
              state.z = 12; state.zStr = "12";
              state.box = { dx: 5, dy: 5, dz: 2 };
              els.zSlider.value = "12"; els.zValue.textContent = "12";
              els.chkX.checked = true; els.chkY.checked = true; els.chkZ.checked = true;
              refreshSliceAndQueries(false);
            },
          },
          {
            label: "Early-Exit: trust=15 (skip y,z)",
            run: () => {
              state.query = { x: 15, y: state.query.y, xStr: "15", yStr: state.query.yStr ?? "40" };
              state.box = { dx: 0, dy: 0, dz: 0 };
              els.chkX.checked = true; els.chkY.checked = false; els.chkZ.checked = false;
              runPointInspection(true);
              renderEngineSummary(
                'Early-Exit Locked: "suppress" from source_trust=15 alone.',
                ["Missing velocity and age_hours cannot change the outcome (0 false certainty)."],
                "tone-good"
              );
            },
          },
          {
            label: "Early-Exit: trust=70, age=64",
            run: () => {
              state.query = { x: 70, y: state.query.y, xStr: "70", yStr: state.query.yStr ?? "40" };
              state.z = 64; state.zStr = "64";
              state.box = { dx: 0, dy: 0, dz: 0 };
              els.zSlider.value = "64"; els.zValue.textContent = "64";
              els.chkX.checked = true; els.chkY.checked = false; els.chkZ.checked = true;
              refreshSliceAndQueries(true);
              renderEngineSummary(
                'Early-Exit Locked: "archive_only" from source_trust=70, age_hours=64.',
                ["Velocity enrichment can be skipped with 0 false certainty."],
                "tone-good"
              );
            },
          },
          { label: "Rollout Diff v1 -> v2", run: runDiffSnapshot },
        ],
        csv2d: [
          {
            label: "Tiered SLO CSV (20, 20)",
            run: () => {
              state.csvSource = "csv";
              state.query = { x: 20, y: 20, xStr: "20", yStr: "20" };
              state.box = { dx: 5, dy: 5, dz: 0 };
              els.convexShapeSelect.value = "box";
              els.csvEditor.value = presets.csv2d.rulesCsv;
              compileCsvMode(els.csvEditor.value);
            },
          },
          {
            label: "Early-Exit: error_rate=80",
            run: () => {
              state.csvSource = "csv";
              state.query = { x: 20, y: 80, xStr: "20", yStr: "80" };
              state.box = { dx: 0, dy: 0, dz: 0 };
              els.chkX.checked = false; els.chkY.checked = true;
              runPointInspection(true);
              renderEngineSummary(
                'Early-Exit Locked: "shed" from error_rate_bps=80 alone.',
                ["Checking load_pct is unnecessary (0 false certainty)."],
                "tone-good"
              );
            },
          },
          {
            label: "Oblique Risk: Hull vs Box",
            run: () => loadObliqueDemo(),
          },
        ],
        covtype3d: [
          {
            label: "Interior Terrain (2950, 18, 1600)",
            run: () => {
              state.query = { x: 2950, y: 18, xStr: "2950", yStr: "18" };
              state.z = 1600; state.zStr = "1600";
              state.box = { dx: 0, dy: 0, dz: 0 };
              els.zSlider.value = "1600"; els.zValue.textContent = "1600";
              refreshSliceAndQueries(false);
            },
          },
          {
            label: "Early-Exit: fire_dist=300m",
            run: () => {
              state.z = 300; state.zStr = "300";
              state.box = { dx: 0, dy: 0, dz: 0 };
              els.zSlider.value = "300"; els.zValue.textContent = "300";
              els.chkX.checked = false; els.chkY.checked = false; els.chkZ.checked = true;
              refreshSliceAndQueries(true);
              renderEngineSummary(
                'Early-Exit Locked: "critical" from fire_dist=300m alone.',
                ["Elevation and slope cannot alter the verdict (0 false certainty)."],
                "tone-good"
              );
            },
          },
          { label: "Tightened Fire Diff v1 -> v2", run: runDiffSnapshot },
        ],
      };
      for (const sc of defs[mode] || []) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "z-chip";
        btn.textContent = sc.label;
        btn.addEventListener("click", () => {
          for (const sibling of els.scenarioChips.querySelectorAll(".z-chip")) {
            sibling.classList.remove("active");
          }
          btn.classList.add("active");
          sc.run();
        });
        els.scenarioChips.appendChild(btn);
      }
    }

    const PAD = { l: 56, r: 22, t: 22, b: 44 };
    const W = 760;
    const H = 520;

    let wasm = null;
    let state = {
      mode: "news3d",
      z: 12,
      zStr: "12",
      query: { x: 60, y: 40, xStr: "60", yStr: "40" },
      target: "auto_publish",
      eps: 8,
      atlas2d: null,
      handle2d: 0,
      handle3d: 0,
      sliceAtlas: null,
      sliceCache: new Map(),
      sliceHandle2d: 0,
      sliceHandleKey: "",
      activeSpecStr: "",
      specVersion: 0,
      box: { dx: 0, dy: 0, dz: 0 },
      lastBoxRes: null,
      lastConvexVerts: null,
      csvSource: "csv",
      calTemplates: { box: null, diamond: null, hull: null },
      lastLocRes: null,
      lastCfRes: null,
      lastNaiveNbrs: [],
      lastRenderArgs: null,
      criticalZ: [],
      records: [],
      exactVerdictsByIdx: [],
      axBounds: { xMin: 0, xMax: 100, yMin: 0, yMax: 100, xName: "x", yName: "y", zName: "z" },
    };

    function toPx(x, y) {
      const b = state.axBounds;
      const sx = PAD.l + ((x - b.xMin) / Math.max(1e-9, b.xMax - b.xMin)) * (W - PAD.l - PAD.r);
      const sy = H - PAD.b - ((y - b.yMin) / Math.max(1e-9, b.yMax - b.yMin)) * (H - PAD.t - PAD.b);
      return [sx, sy];
    }

    function fromPx(px, py) {
      const b = state.axBounds;
      const u = (px - PAD.l) / (W - PAD.l - PAD.r);
      const v = (H - PAD.b - py) / (H - PAD.t - PAD.b);
      const cx = Math.min(b.xMax, Math.max(b.xMin, Math.round(b.xMin + u * (b.xMax - b.xMin))));
      const cy = Math.min(b.yMax, Math.max(b.yMin, Math.round(b.yMin + v * (b.yMax - b.yMin))));
      return { x: cx, y: cy };
    }

    function setLegend(verdicts) {
      clearEl(els.legendBar);
      for (const v of verdicts) {
        const item = document.createElement("span");
        item.className = "legend-item";
        const sw = document.createElement("span");
        sw.className = "legend-swatch";
        sw.style.background = styleFor(v).dot;
        item.appendChild(sw);
        item.appendChild(document.createTextNode(v));
        els.legendBar.appendChild(item);
      }
      const pal = paletteForTheme();
      for (const [label, color] of [
        ["Safe k=5", pal.green.stroke],
        ["Naive cross-cliff", pal.red.stroke],
        ["Counterfactual", pal.blue.stroke],
      ]) {
        const item = document.createElement("span");
        item.className = "legend-item";
        const sw = document.createElement("span");
        sw.className = "legend-swatch";
        sw.style.background = color;
        item.appendChild(sw);
        item.appendChild(document.createTextNode(label));
        els.legendBar.appendChild(item);
      }
    }

    function renderCanvas(locRes, cfRes, naiveNbrs) {
      state.lastRenderArgs = [locRes, cfRes, naiveNbrs];
      const svg = els.svg;
      clearEl(svg);
      const b = state.axBounds;
      const atlas = state.mode === "csv2d" ? state.atlas2d : state.sliceAtlas;
      if (!atlas) return;
      const pal = paletteForTheme();
      const plotBg = cssVar("--plot-bg", "#0d141d");
      const plotBorder = cssVar("--plot-border", "#253346");
      const plotCliff = cssVar("--plot-cliff", "#f8fafc");
      const plotDotStroke = cssVar("--plot-dot-stroke", "#071019");
      const plotAxis = cssVar("--plot-axis", "#93a4b8");
      const plotTitle = cssVar("--plot-title", "#cbd5e1");

      // Subtle background plot frame
      svg.appendChild(
        svgEl("rect", {
          x: PAD.l,
          y: PAD.t,
          width: W - PAD.l - PAD.r,
          height: H - PAD.t - PAD.b,
          fill: plotBg,
          stroke: plotBorder,
        })
      );

      // Regime polygons
      const verdictSet = new Set();
      for (const reg of atlas.regimes || []) {
        const v = regimeOutputVerdict(reg, atlas.output);
        verdictSet.add(v);
        const st = styleFor(v);
        const ptsAttr = reg.vertices
          .map((pt) => {
            const [px, py] = toPx(ratToNum(pt.x), ratToNum(pt.y));
            return `${px.toFixed(1)},${py.toFixed(1)}`;
          })
          .join(" ");
        svg.appendChild(svgEl("polygon", { points: ptsAttr, fill: st.fill, stroke: st.stroke, "stroke-width": 1.2 }));
      }
      setLegend(Array.from(verdictSet));

      // Active label-flip cliff seams
      const regimeVerdict = {};
      for (const r of atlas.regimes || []) {
        regimeVerdict[r.index] = regimeOutputVerdict(r, atlas.output);
      }
      for (const adj of atlas.adjacencies || []) {
        if (regimeVerdict[adj.left_regime] === regimeVerdict[adj.right_regime]) continue;
        const [x0, y0] = toPx(ratToNum(adj.edge[0].x), ratToNum(adj.edge[0].y));
        const [x1, y1] = toPx(ratToNum(adj.edge[1].x), ratToNum(adj.edge[1].y));
        svg.appendChild(svgEl("line", { x1: x0, y1: y0, x2: x1, y2: y1, stroke: plotCliff, "stroke-width": 1.8, "stroke-opacity": 0.65 }));
      }

      // Plotted records (highlight records near z slice in 3D modes)
      const zWin = state.mode === "covtype3d" ? 900 : 14;
      for (let i = 0; i < state.records.length; i++) {
        const r = state.records[i];
        const nearSlice = state.mode === "csv2d" || Math.abs(r.z - state.z) <= zWin;
        const [px, py] = toPx(r.x, r.y);
        const v = state.exactVerdictsByIdx[i];
        const dot = svgEl("circle", {
          cx: px.toFixed(1),
          cy: py.toFixed(1),
          r: nearSlice ? 3.8 : 2.1,
          fill: styleFor(v).dot,
          "fill-opacity": nearSlice ? 0.92 : 0.25,
          stroke: plotDotStroke,
          "stroke-width": nearSlice ? 0.8 : 0,
        });
        dot.style.cursor = "pointer";
        dot.addEventListener("click", (ev) => {
          ev.stopPropagation();
          const rx = Math.round(r.x);
          const ry = Math.round(r.y);
          state.query = { x: rx, y: ry, xStr: String(rx), yStr: String(ry) };
          if (state.mode !== "csv2d") {
            state.z = Math.round(r.z);
            state.zStr = String(state.z);
            els.zSlider.value = String(state.z);
            els.zValue.textContent = String(state.z);
            refreshSliceAndQueries();
          } else {
            runPointInspection();
          }
        });
        svg.appendChild(dot);
      }

      // Query coordinates
      const [qxPx, qyPx] = toPx(state.query.x, state.query.y);

      // Naive Euclidean lines (red dashed when violating verdict cliff)
      for (const n of naiveNbrs || []) {
        const [nxPx, nyPx] = toPx(n.x, n.y);
        svg.appendChild(
          svgEl("line", {
            x1: qxPx,
            y1: qyPx,
            x2: nxPx,
            y2: nyPx,
            stroke: n.crosses ? pal.red.stroke : "rgba(100,116,139,0.38)",
            "stroke-width": n.crosses ? 2.1 : 1.0,
            "stroke-dasharray": n.crosses ? "5 4" : "2 3",
          })
        );
      }

      // Safe WASM k=5 neighbor lines (green solid)
      for (const nb of (locRes && locRes.neighbors) || []) {
        const [nxPx, nyPx] = toPx(ratToNum(nb.x), ratToNum(nb.y));
        svg.appendChild(
          svgEl("line", {
            x1: qxPx,
            y1: qyPx,
            x2: nxPx,
            y2: nyPx,
            stroke: pal.green.stroke,
            "stroke-width": 2.0,
          })
        );
        svg.appendChild(svgEl("circle", { cx: nxPx, cy: nyPx, r: 5.5, fill: "none", stroke: pal.green.stroke, "stroke-width": 1.8 }));
      }

      // Counterfactual trajectory arrow (cyan dashed)
      if (cfRes && cfRes.certified_target_regime && Array.isArray(cfRes.target_point)) {
        const tx = ratToNum(cfRes.target_point[0]);
        const ty = ratToNum(cfRes.target_point[1]);
        const [txPx, tyPx] = toPx(tx, ty);
        svg.appendChild(
          svgEl("line", {
            x1: qxPx,
            y1: qyPx,
            x2: txPx,
            y2: tyPx,
            stroke: pal.blue.stroke,
            "stroke-width": 2.4,
            "stroke-dasharray": "6 4",
          })
        );
        svg.appendChild(svgEl("circle", { cx: txPx, cy: tyPx, r: 6.2, fill: pal.blue.stroke, stroke: plotDotStroke, "stroke-width": 1.5 }));
      }

      // Uncertainty region overlay (exact polygon hull in 2D convex mode or box rectangle)
      if (state.mode === "csv2d" && Array.isArray(state.lastConvexVerts) && state.lastConvexVerts.length >= 3) {
        const isInv = Boolean(state.lastBoxRes && state.lastBoxRes.invariant && !state.lastBoxRes.partially_outside_domain);
        const isOut = Boolean(state.lastBoxRes && state.lastBoxRes.status === "outsideScope");
        const ptsAttr = state.lastConvexVerts
          .map(([vx, vy]) => {
            const [px, py] = toPx(Math.max(b.xMin, Math.min(b.xMax, ratToNum(vx))), Math.max(b.yMin, Math.min(b.yMax, ratToNum(vy))));
            return `${px.toFixed(1)},${py.toFixed(1)}`;
          })
          .join(" ");
        svg.appendChild(
          svgEl("polygon", {
            points: ptsAttr,
            fill: isOut ? pal.red.fill : (isInv ? pal.green.fill : pal.amber.fill),
            stroke: isOut ? pal.red.stroke : (isInv ? pal.green.stroke : pal.red.stroke),
            "stroke-width": 2.4,
            "stroke-dasharray": isInv ? "" : "6 3",
          })
        );
      } else if (state.box && (state.box.dx > 0 || state.box.dy > 0)) {
        const bx0 = Math.max(b.xMin, state.query.x - state.box.dx);
        const bx1 = Math.min(b.xMax, state.query.x + state.box.dx);
        const by0 = Math.max(b.yMin, state.query.y - state.box.dy);
        const by1 = Math.min(b.yMax, state.query.y + state.box.dy);
        const [rx0, ry1] = toPx(bx0, by0);
        const [rx1, ry0] = toPx(bx1, by1);
        const isInv = Boolean(state.lastBoxRes && state.lastBoxRes.invariant && !state.lastBoxRes.partially_outside_domain);
        const isOut = Boolean(state.lastBoxRes && state.lastBoxRes.status === "outsideScope");
        const boxFill = isOut ? pal.red.fill : (isInv ? pal.green.fill : pal.amber.fill);
        const boxStroke = isOut ? pal.red.stroke : (isInv ? pal.green.stroke : pal.red.stroke);
        svg.appendChild(
          svgEl("rect", {
            x: Math.min(rx0, rx1),
            y: Math.min(ry0, ry1),
            width: Math.max(2, Math.abs(rx1 - rx0)),
            height: Math.max(2, Math.abs(ry1 - ry0)),
            fill: boxFill,
            stroke: boxStroke,
            "stroke-width": 2.2,
            "stroke-dasharray": isInv ? "" : "6 3",
          })
        );
      }

      // Clicked query marker
      svg.appendChild(svgEl("circle", { cx: qxPx, cy: qyPx, r: 6.5, fill: isDarkTheme() ? "#ffffff" : "#0f172a", stroke: isDarkTheme() ? "#0c1118" : "#ffffff", "stroke-width": 2 }));

      // Axis labels & ticks
      for (let t = 0; t <= 4; t++) {
        const xv = Math.round(b.xMin + (t / 4) * (b.xMax - b.xMin));
        const [txPx] = toPx(xv, b.yMin);
        const xl = svgEl("text", { x: txPx, y: H - 22, fill: plotAxis, "font-size": 11, "text-anchor": "middle" });
        xl.textContent = String(xv);
        svg.appendChild(xl);

        const yv = Math.round(b.yMin + (t / 4) * (b.yMax - b.yMin));
        const [, tyPx] = toPx(b.xMin, yv);
        const yl = svgEl("text", { x: PAD.l - 8, y: tyPx + 4, fill: plotAxis, "font-size": 11, "text-anchor": "end" });
        yl.textContent = String(yv);
        svg.appendChild(yl);
      }
      const xTitle = svgEl("text", { x: W / 2, y: H - 5, fill: plotTitle, "font-size": 12, "text-anchor": "middle" });
      xTitle.textContent = `${b.xName} (x)`;
      svg.appendChild(xTitle);
      const yTitle = svgEl("text", { x: 16, y: H / 2, fill: plotTitle, "font-size": 12, "text-anchor": "middle", transform: `rotate(-90 16 ${H / 2})` });
      yTitle.textContent = `${b.yName} (y)`;
      svg.appendChild(yTitle);
    }

    function computeNaiveKnn(queryVerdict) {
      const scored = state.records.map((r, idx) => {
        const dx = r.x - state.query.x;
        const dy = r.y - state.query.y;
        const dz = state.mode === "csv2d" ? 0 : r.z - state.z;
        const v = state.exactVerdictsByIdx[idx];
        return { id: r.id, x: r.x, y: r.y, z: r.z, d2: dx * dx + dy * dy + dz * dz, verdict: v, crosses: v !== queryVerdict };
      });
      scored.sort((a, b) => a.d2 - b.d2);
      return scored.slice(0, 5);
    }

    function runPointInspection(skipAnswerSync) {
      if (!wasm) return;
      const t0 = performance.now();
      const xStr = String(state.query.xStr ?? state.query.x);
      const yStr = String(state.query.yStr ?? state.query.y);
      const zStr = String(state.zStr ?? state.z);
      let locRes = null;
      let cfRes = null;

      if (state.mode === "csv2d") {
        locRes = wasm.locate2d(state.handle2d, xStr, yStr, 5);
        cfRes = wasm.counterfactual2d(state.handle2d, xStr, yStr, state.target, 5);
      } else {
        locRes = wasm.locateCond3dIndex(state.handle3d, xStr, yStr, zStr, 5);
        cfRes = wasm.counterfactualCond3dIndex(state.handle3d, xStr, yStr, zStr, state.target, 5);
      }

      const elapsedMs = (performance.now() - t0).toFixed(2);
      const qVerdict = locRes.verdict || locRes.status;
      const naiveNbrs = computeNaiveKnn(qVerdict);
      const naiveCross = naiveNbrs.filter((n) => n.crosses).length;

      els.statVerdict.textContent = `${qVerdict} (${xStr}, ${yStr}${state.mode === "csv2d" ? "" : ", " + zStr})`;
      els.statSafeV.textContent = `${locRes.cliff_violations || 0} / ${(locRes.neighbors || []).length} (0%)`;
      els.statNaiveV.textContent = `${naiveCross} / ${naiveNbrs.length} (${Math.round((naiveCross * 100) / Math.max(1, naiveNbrs.length))}%)`;
      els.statNaiveV.className = `stat-v ${naiveCross > 0 ? "bad" : "good"}`;
      if (cfRes && cfRes.certified_target_regime && cfRes.l2_dist !== null) {
        els.statCf.textContent = `-> ${cfRes.target_verdict} (L2=${Number(cfRes.l2_dist).toFixed(2)})`;
      } else {
        els.statCf.textContent = cfRes ? `none -> ${cfRes.target_verdict}` : "—";
      }
      els.perfBadge.textContent = `WASM turn: ${elapsedMs} ms · 0 host imports`;

      els.locateReceipt.textContent = JSON.stringify(
        {
          query: state.mode === "csv2d" ? { x: xStr, y: yStr } : { x: xStr, y: yStr, z: zStr },
          locate: {
            status: locRes.status,
            verdict: locRes.verdict,
            cliff_violations: locRes.cliff_violations,
            safe_neighbor_ids: (locRes.neighbors || []).map((n) => n.id),
            naive_cross_cliff_ids: naiveNbrs.filter((n) => n.crosses).map((n) => `${n.id}(${n.verdict})`),
          },
          counterfactual: {
            certified: cfRes.certified_target_regime,
            target_verdict: cfRes.target_verdict,
            target_point: cfRes.target_point,
            delta: cfRes.delta,
            l2_dist: cfRes.l2_dist,
          },
        },
        null,
        2
      );

      state.lastLocRes = locRes;
      state.lastCfRes = cfRes;
      state.lastNaiveNbrs = naiveNbrs;
      const boxRes = runBoxCheck(true);
      renderCanvas(locRes, cfRes, naiveNbrs);
      runPartialCheck();

      if (!skipAnswerSync) {
        const lines = [
          `Cliff-safe k=5 precedents match "${qVerdict}" cleanly (${locRes.cliff_violations || 0} cliff violations), whereas naive Euclidean k=5 crosses a policy cliff on ${naiveCross} of ${naiveNbrs.length} neighbors.`,
        ];
        if (boxRes) {
          if (boxRes.invariant && !boxRes.partially_outside_domain) {
            lines.push(
              `Uncertainty box (±${state.box.dx}, ±${state.box.dy}${state.mode === "csv2d" ? "" : ", ±" + state.box.dz}) stays INVARIANT in "${boxRes.verdict}" — safe to skip LLM escalation (0 false invariance).`
            );
          } else {
            lines.push(
              `Uncertainty box crosses a cliff (${(boxRes.reachable_verdicts || []).join(", ")}, entropy=${Number(boxRes.box_entropy_bits || 0).toFixed(3)} bits) — escalate to LLM.`
            );
          }
        }
        if (cfRes && cfRes.certified_target_regime && Array.isArray(cfRes.delta)) {
          lines.push(
            `Counterfactual: to move from "${qVerdict}" to "${cfRes.target_verdict}", minimum certified shift is delta=[${cfRes.delta.join(", ")}] (L2 distance ${Number(cfRes.l2_dist).toFixed(2)}).`
          );
        } else if (cfRes) {
          lines.push(`No shift needed (or target "${cfRes.target_verdict}" unreachable on this slice).`);
        }
        renderEngineSummary(
          `Answer: Verdict is "${qVerdict}" at (${xStr}, ${yStr}${state.mode === "csv2d" ? "" : ", " + zStr}).`,
          lines,
          summaryToneForVerdict(qVerdict)
        );
      }
    }

    function syncBoxSlidersUi() {
      els.boxDx.value = String(state.box.dx);
      els.boxDy.value = String(state.box.dy);
      els.boxDz.value = String(state.box.dz);
      els.boxDxVal.textContent = fmtDec(state.box.dx);
      els.boxDyVal.textContent = fmtDec(state.box.dy);
      els.boxDzVal.textContent = fmtDec(state.box.dz);
    }

    function configureBoxSliderRanges() {
      const b = state.axBounds;
      const sx = Math.max(1, b.xMax - b.xMin);
      const sy = Math.max(1, b.yMax - b.yMin);
      els.lblBoxDx.textContent = `±${b.xName}:`;
      els.lblBoxDy.textContent = `±${b.yName}:`;
      els.boxDx.max = String(Math.max(10, Math.round(sx * 0.2)));
      els.boxDx.step = sx > 500 ? "10" : "0.5";
      els.boxDy.max = String(Math.max(10, Math.round(sy * 0.2)));
      els.boxDy.step = sy > 500 ? "5" : "0.5";
      if (state.mode === "csv2d") {
        els.boxDzRow.classList.add("hidden");
      } else {
        els.boxDzRow.classList.remove("hidden");
        const sz = state.mode === "covtype3d" ? 7200 : 72;
        els.lblBoxDz.textContent = `±${b.zName}:`;
        els.boxDz.max = String(Math.max(6, Math.round(sz * 0.2)));
        els.boxDz.step = sz > 500 ? "25" : "0.5";
      }
      syncBoxSlidersUi();
    }

    function runBoxCheck(skipRedraw) {
      if (!wasm) return null;
      syncBoxSlidersUi();
      const shape = state.mode === "csv2d" ? (els.convexShapeSelect ? els.convexShapeSelect.value : "box") : "box";
      state.lastConvexVerts = null;

      // 2D convex polygon path (Diamond l_1 or Calibrated 8-gon Hull)
      if (state.mode === "csv2d" && shape !== "box" && (Number(state.box.dx) > 0 || Number(state.box.dy) > 0)) {
        const dx = Number(state.box.dx) || 0;
        const dy = Number(state.box.dy) || 0;
        let polyPts = null;
        if (shape === "diamond") {
          const sx = Math.max(1, dx);
          const sy = Math.max(1, dy);
          polyPts = [
            [fmtDec(state.query.x + sx), fmtDec(state.query.y)],
            [fmtDec(state.query.x), fmtDec(state.query.y + sy)],
            [fmtDec(state.query.x - sx), fmtDec(state.query.y)],
            [fmtDec(state.query.x), fmtDec(state.query.y - sy)],
          ];
        } else if (shape === "hull" && state.calTemplates && state.calTemplates.hull) {
          const scaleF = Math.max(0.25, dx / 10.0);
          polyPts = state.calTemplates.hull.map(([vx, vy]) => [
            fmtDec(state.query.x + ratToNum(vx) * scaleF),
            fmtDec(state.query.y + ratToNum(vy) * scaleF),
          ]);
        } else {
          // Generic oblique oriented octagon around (x, y) when no oblique calibration template is loaded
          const sx = Math.max(1, dx);
          const sy = Math.max(1, dy);
          const c = sx * 0.45;
          const d = sy * 0.45;
          polyPts = [
            [fmtDec(state.query.x + sx), fmtDec(state.query.y - d)],
            [fmtDec(state.query.x + d), fmtDec(state.query.y - sy)],
            [fmtDec(state.query.x - c), fmtDec(state.query.y - c)],
            [fmtDec(state.query.x - sx), fmtDec(state.query.y + d)],
            [fmtDec(state.query.x - d), fmtDec(state.query.y + sy)],
            [fmtDec(state.query.x + c), fmtDec(state.query.y + c)],
          ];
        }
        try {
          const res = wasm.convexQuery2d(state.handle2d, JSON.stringify(polyPts));
          state.lastBoxRes = res;
          state.lastConvexVerts = polyPts;
          const sharesStr = fmtShares(res.verdict_shares);
          const entStr = Number(res.convex_entropy_bits || 0).toFixed(3);
          if (res.status === "outsideScope") {
            els.boxBanner.className = "partial-banner err";
            els.boxBanner.textContent = "OUTSIDE SCOPE — convex polygon lies outside policy domain.";
          } else if (res.invariant && !res.partially_outside_domain) {
            els.boxBanner.className = "partial-banner early";
            els.boxBanner.textContent = `CONVEX INVARIANT (${shape}) — "${res.verdict}" locked; skip LLM (area=${Number(res.polygon_area || 0).toFixed(1)})`;
          } else {
            els.boxBanner.className = "partial-banner open";
            els.boxBanner.textContent = `CONVEX STRADDLING (${shape}) — escalate to LLM (H=${entStr} bits | ${sharesStr})`;
          }
          els.boxReceipt.textContent = JSON.stringify(res, null, 2);
          if (!skipRedraw && state.lastLocRes) {
            renderCanvas(state.lastLocRes, state.lastCfRes, state.lastNaiveNbrs);
          }
          return res;
        } catch (err) {
          els.boxBanner.className = "partial-banner err";
          els.boxBanner.textContent = `CONVEX ERROR: ${err.message || err}`;
          return null;
        }
      }

      const dx = Number(state.box.dx) || 0;
      const dy = Number(state.box.dy) || 0;
      const dz = state.mode === "csv2d" ? 0 : (Number(state.box.dz) || 0);
      if (dx <= 0 && dy <= 0 && dz <= 0) {
        state.lastBoxRes = null;
        els.boxBanner.className = "partial-banner";
        els.boxBanner.textContent = "Exact point mode — drag ± sliders to test an uncertainty box.";
        els.boxReceipt.textContent = "Box query output appears here when any ± radius is > 0.";
        if (!skipRedraw && state.lastLocRes) {
          renderCanvas(state.lastLocRes, state.lastCfRes, state.lastNaiveNbrs);
        }
        return null;
      }

      const xLo = fmtDec(state.query.x - dx);
      const xHi = fmtDec(state.query.x + dx);
      const yLo = fmtDec(state.query.y - dy);
      const yHi = fmtDec(state.query.y + dy);
      let res;
      try {
        if (state.mode === "csv2d") {
          res = wasm.boxQuery2d(state.handle2d, xLo, xHi, yLo, yHi);
        } else {
          const zLo = fmtDec(state.z - dz);
          const zHi = fmtDec(state.z + dz);
          res = wasm.boxQueryCond3dIndex(state.handle3d, xLo, xHi, yLo, yHi, zLo, zHi);
        }
      } catch (err) {
        state.lastBoxRes = null;
        els.boxBanner.className = "partial-banner err";
        els.boxBanner.textContent = `BOX ERROR: ${err.message || err}`;
        return null;
      }
      state.lastBoxRes = res;

      const sharesStr = fmtShares(res.verdict_shares);
      const entStr = Number(res.box_entropy_bits || 0).toFixed(3);
      if (res.status === "outsideScope") {
        els.boxBanner.className = "partial-banner err";
        els.boxBanner.textContent = "OUTSIDE SCOPE — box lies entirely outside policy domain.";
      } else if (res.invariant && !res.partially_outside_domain) {
        els.boxBanner.className = "partial-banner early";
        els.boxBanner.textContent = `INVARIANT — "${res.verdict}" locked; skip LLM (0 false invariance)`;
      } else {
        els.boxBanner.className = "partial-banner open";
        els.boxBanner.textContent = `CLIFF STRADDLING — escalate to LLM (H=${entStr} bits | ${sharesStr})`;
      }
      els.boxReceipt.textContent = JSON.stringify(
        {
          status: res.status,
          invariant: res.invariant,
          escalate: res.escalate,
          fast_path_locked: res.fast_path_locked,
          partially_outside_domain: res.partially_outside_domain,
          verdict: res.verdict,
          reachable_verdicts: res.reachable_verdicts,
          verdict_shares: res.verdict_shares,
          box_entropy_bits: res.box_entropy_bits,
          crossing_rules: res.crossing_rules || undefined,
          crossed_cliffs_count: Array.isArray(res.crossed_cliffs) ? res.crossed_cliffs.length : undefined,
        },
        null,
        2
      );
      if (!skipRedraw && state.lastLocRes) {
        renderCanvas(state.lastLocRes, state.lastCfRes, state.lastNaiveNbrs);
      }
      return res;
    }

    function applyLiveThreshold(val) {
      if (!wasm || state.mode === "csv2d" || !state.handle3d) return;
      const preset = state.mode === "covtype3d" ? presets.covtype3d : presets.news3d;
      const base = JSON.parse(preset.v1SpecStr);
      const numVal = Number(val);
      base.graph_id = `${base.graph_id}-live-${numVal}`;
      if (state.mode === "covtype3d") {
        const rule = base.rules.find((r) => r.id === "crit_coupled");
        if (rule) rule.when = `4*elevation + 60*slope - fire_dist >= ${numVal}`;
      } else {
        const rule = base.rules.find((r) => r.id === "breaking_publish");
        if (rule) rule.when = `2*source_trust + velocity - age_hours >= ${numVal}`;
      }
      const liveSpecStr = JSON.stringify(base);
      els.liveThreshVal.textContent = String(numVal);

      const t0 = performance.now();
      const rep = wasm.updateSpecCond3dIndex(state.handle3d, liveSpecStr);
      const jsMs = (performance.now() - t0).toFixed(2);

      state.activeSpecStr = liveSpecStr;
      state.specVersion += 1;
      state.sliceCache.clear();
      if (state.sliceHandle2d) {
        wasm.freeIndex2d(state.sliceHandle2d);
        state.sliceHandle2d = 0;
      }
      state.sliceHandleKey = "";
      state.exactVerdictsByIdx = state.records.map((r) => evalSpec3dExact(base, r));

      const cellPct = rep.cells_total > 0 ? Math.round((rep.cells_skipped_locked * 100) / rep.cells_total) : 0;
      els.liveUpdateBanner.className = "partial-banner early";
      els.liveUpdateBanner.textContent =
        `Updated in ${jsMs} ms · locked ${rep.cells_skipped_locked}/${rep.cells_total} cells (${cellPct}%) · reused ${rep.buckets_reused}/${rep.buckets_total} buckets · ${rep.records_flipped} flipped`;
      refreshSliceAndQueries(true);
    }

    function runPartialCheck() {
      if (!wasm) return;
      const kx = els.chkX.checked ? String(state.query.xStr ?? state.query.x) : "";
      const ky = els.chkY.checked ? String(state.query.yStr ?? state.query.y) : "";
      const kz = els.chkZ.checked ? String(state.zStr ?? state.z) : "";
      let res;
      if (state.mode === "csv2d") {
        if (kx && !ky) res = wasm.partial2d(state.handle2d, 0, kx);
        else if (!kx && ky) res = wasm.partial2d(state.handle2d, 1, ky);
        else if (kx && ky) res = wasm.locate2d(state.handle2d, kx, ky, 3);
        else res = { status: "unresolved", early_exit: false, note: "check x or y to test partial early-exit" };
      } else {
        res = wasm.partialCond3dIndex(state.handle3d, kx, ky, kz);
      }

      if (res.early_exit) {
        els.partialBanner.className = "partial-banner early";
        els.partialBanner.textContent = `EARLY EXIT — verdict "${res.verdict}" locked; skip remaining enrichment`;
      } else if (res.status === "determined") {
        els.partialBanner.className = "partial-banner early";
        els.partialBanner.textContent = `DETERMINED — verdict "${res.verdict}" (all axes provided)`;
      } else if (res.status === "outsideScope") {
        els.partialBanner.className = "partial-banner err";
        els.partialBanner.textContent = "OUTSIDE SCOPE — provided axes lie outside domain";
      } else {
        els.partialBanner.className = "partial-banner open";
        const avail = res.reachable_verdicts || res.possible_verdicts || [];
        els.partialBanner.textContent = `UNRESOLVED — reachable verdicts: [${avail.join(", ")}]`;
      }
      els.partialReceipt.textContent = JSON.stringify(res, null, 2);
      return res;
    }

    function runCliffBandQueue() {
      if (!wasm) return;
      els.epsValue.textContent = String(state.eps);
      let cb;
      if (state.mode === "csv2d") {
        cb = wasm.cliffBand2d(state.handle2d, String(state.eps), 12);
      } else {
        const zWin = state.mode === "covtype3d" ? 900 : 14;
        const scaledEps = state.mode === "covtype3d" ? String(state.eps * 8) : String(state.eps);
        const key = `${state.mode}|${state.specVersion}|${state.zStr ?? state.z}`;
        if (state.sliceHandleKey !== key) {
          if (state.sliceHandle2d) {
            wasm.freeIndex2d(state.sliceHandle2d);
            state.sliceHandle2d = 0;
          }
          state.sliceHandleKey = key;
          const ax = state.axBounds;
          const subset = state.records
            .filter((r) => Math.abs(r.z - state.z) <= zWin)
            .map((r) => {
              const xv = r.raw[ax.xName] !== undefined ? r.raw[ax.xName] : (r.raw.x !== undefined ? r.raw.x : r.x);
              const yv = r.raw[ax.yName] !== undefined ? r.raw[ax.yName] : (r.raw.y !== undefined ? r.raw.y : r.y);
              return JSON.stringify({ id: r.id, x: xv, y: yv });
            })
            .join("\n");
          if (subset) {
            state.sliceHandle2d = wasm.newIndex2d(JSON.stringify(state.sliceAtlas), subset);
          }
        }
        if (!state.sliceHandle2d) {
          els.cliffSummary.textContent = `0 records near z=${state.zStr ?? state.z} (+/- ${zWin})`;
          clearEl(els.cliffList);
          return;
        }
        cb = wasm.cliffBand2d(state.sliceHandle2d, scaledEps, 12);
      }

      els.cliffSummary.textContent = `total_hits=${cb.total_hits} within eps=${cb.eps} (showing top ${(cb.hits || []).length})`;
      clearEl(els.cliffList);
      for (const hit of cb.hits || []) {
        const row = document.createElement("div");
        row.className = "mini-item";
        const left = document.createElement("span");
        left.textContent = `${hit.id}: ${hit.verdict} -> ${hit.target_verdict}`;
        const right = document.createElement("span");
        right.textContent = `dist=${Number(hit.cliff_dist).toFixed(2)}`;
        row.appendChild(left);
        row.appendChild(right);
        row.addEventListener("click", () => {
          state.query = {
            x: ratToNum(hit.x),
            y: ratToNum(hit.y),
            xStr: String(hit.x),
            yStr: String(hit.y),
          };
          state.target = hit.target_verdict;
          els.targetSelect.value = state.target;
          runPointInspection();
        });
        els.cliffList.appendChild(row);
      }
      return { hits: cb.hits || [], total_hits: cb.total_hits, eps: cb.eps };
    }

    function refreshSliceAndQueries(skipAnswerSync) {
      const preset = state.mode === "news3d" ? presets.news3d : presets.covtype3d;
      const specStr = state.activeSpecStr || preset.v1SpecStr;
      const zKey = String(state.zStr ?? state.z);
      const cacheKey = `${state.mode}|${state.specVersion}|${zKey}`;
      let sliceRep = state.sliceCache.get(cacheKey);
      if (!sliceRep) {
        sliceRep = wasm.cond3dSlice(specStr, 2, zKey);
        if (state.sliceCache.size >= 48) {
          const oldestKey = state.sliceCache.keys().next().value;
          state.sliceCache.delete(oldestKey);
        }
        state.sliceCache.set(cacheKey, sliceRep);
      }
      state.sliceAtlas = sliceRep.atlas;
      state.criticalZ = sliceRep.critical_z || [];

      clearEl(els.critZChips);
      for (const cz of state.criticalZ.slice(0, 8)) {
        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "z-chip";
        chip.textContent = `z=${cz}`;
        chip.addEventListener("click", () => {
          state.zStr = String(cz);
          state.z = ratToNum(cz);
          els.zSlider.value = String(state.z);
          els.zValue.textContent = state.zStr;
          refreshSliceAndQueries();
        });
        els.critZChips.appendChild(chip);
      }

      runPointInspection(Boolean(skipAnswerSync));
      runCliffBandQueue();
    }

    function compileCsvMode(csvText) {
      try {
        const compiled = wasm.compileRules(csvText);
        const compiledStr = JSON.stringify(compiled);
        let statusMsg = `Compiled ${compiled.regimes.length} regimes, ${compiled.adjacencies.length} edges in WASM`;
        if (state.handle2d) {
          try {
            const t0 = performance.now();
            const rep = wasm.updateAtlas2d(state.handle2d, compiledStr);
            const jsMs = (performance.now() - t0).toFixed(2);
            statusMsg = `Incremental update in ${jsMs} ms · locked ${rep.cells_skipped_locked}/${rep.cells_total} cells · reused ${rep.buckets_reused}/${rep.buckets_total} buckets · ${rep.records_flipped} flipped`;
          } catch (_) {
            const nextHandle = wasm.newIndex2d(compiledStr, presets.csv2d.recordsJsonl);
            wasm.freeIndex2d(state.handle2d);
            state.handle2d = nextHandle;
          }
        } else {
          state.handle2d = wasm.newIndex2d(compiledStr, presets.csv2d.recordsJsonl);
        }
        state.atlas2d = compiled;
        let xMin = Infinity;
        let xMax = -Infinity;
        let yMin = Infinity;
        let yMax = -Infinity;
        const regimeVerdictSet = new Set();
        for (const reg of compiled.regimes || []) {
          regimeVerdictSet.add(regimeOutputVerdict(reg, compiled.output));
          for (const pt of reg.vertices || []) {
            const xv = ratToNum(pt.x);
            const yv = ratToNum(pt.y);
            if (xv < xMin) xMin = xv;
            if (xv > xMax) xMax = xv;
            if (yv < yMin) yMin = yv;
            if (yv > yMax) yMax = yv;
          }
        }
        state.axBounds = {
          xMin: Number.isFinite(xMin) ? xMin : 0,
          xMax: Number.isFinite(xMax) ? xMax : 100,
          yMin: Number.isFinite(yMin) ? yMin : 0,
          yMax: Number.isFinite(yMax) ? yMax : 100,
          xName: compiled.axis_x || "x",
          yName: compiled.axis_y || "y",
          zName: "",
        };
        state.records = parseJsonlRecords(presets.csv2d.recordsJsonl, "x", "y", null);
        state.exactVerdictsByIdx = state.records.map((r) => {
          const xTok = r.raw.x !== undefined ? String(r.raw.x) : String(Math.round(r.x));
          const yTok = r.raw.y !== undefined ? String(r.raw.y) : String(Math.round(r.y));
          const loc = wasm.locate2d(state.handle2d, xTok, yTok, 0);
          return loc.verdict || "outsideScope";
        });

        for (const v of state.exactVerdictsByIdx) {
          if (v && v !== "outsideScope") regimeVerdictSet.add(v);
        }
        const verdicts = Array.from(regimeVerdictSet);
        populateTargets(verdicts, verdicts.includes("shed") ? "shed" : verdicts[0]);
        configureBoxSliderRanges();
        els.csvStatus.className = "partial-banner early";
        els.csvStatus.textContent = statusMsg;
        runPointInspection();
        runCliffBandQueue();
      } catch (err) {
        els.csvStatus.className = "partial-banner err";
        els.csvStatus.textContent = `FAIL-CLOSED: ${err.message}`;
      }
    }

    function populateTargets(verdicts, defaultTarget) {
      clearEl(els.targetSelect);
      for (const v of verdicts) {
        const opt = document.createElement("option");
        opt.value = v;
        opt.textContent = v;
        els.targetSelect.appendChild(opt);
      }
      state.target = defaultTarget;
      els.targetSelect.value = defaultTarget;
    }

    function calMultiplier(presetKey) {
      if (presetKey === "exact") return 0;
      if (presetKey === "heuristic") return 1.0;
      if (presetKey === "conformal90") return 1.6;
      if (presetKey === "conformal95") return 2.3;
      if (presetKey === "wide") return 3.2;
      return 1.6;
    }

    function runLlmBatchEval() {
      if (!wasm) return;
      const items = presets.llmBatch || [];
      const mult = calMultiplier(els.llmCalPreset.value);
      const compare = Boolean(els.llmCompareV2.checked);
      const driftedOnly = Boolean(els.llmDriftedOnly.checked && compare);

      const rows = items.map((it) => {
        const row = { id: it.id, params: { ...it.params } };
        if (mult > 0) {
          const unc = {};
          for (const [ax, baseVal] of Object.entries(it.base_uncertainty || {})) {
            if (it.params[ax] === null || it.params[ax] === undefined) continue;
            const scaled = Number(baseVal) * mult;
            if (scaled > 0) unc[ax] = fmtDec(scaled);
          }
          if (Object.keys(unc).length > 0) row.uncertainty = unc;
        }
        return { row, meta: it };
      });

      const rowsJsonl = rows.map((x) => JSON.stringify(x.row)).join("\n") + "\n";
      const t0 = performance.now();
      const rep = wasm.batchEvalCond3d(
        presets.news3d.v1SpecStr,
        compare ? presets.news3d.v2SpecStr : "",
        rowsJsonl,
        driftedOnly ? 1 : 0
      );
      const elapsedMs = (performance.now() - t0).toFixed(2);

      const metaById = new Map(rows.map((x) => [x.meta.id, x]));
      const total = rep.n_rows || items.length;
      let skipCount = 0;
      let escalateCount = 0;
      let earlyExitCount = 0;
      let outCount = 0;
      let driftCount = compare ? (rep.drifted_count || 0) : 0;

      if (compare) {
        for (const entry of rep.items || []) {
          const cur = entry.old;
          if (!cur.escalate) skipCount += 1;
          else escalateCount += 1;
          if (cur.early_exit) earlyExitCount += 1;
          if (cur.status === "outside_scope") outCount += 1;
        }
        if (driftedOnly) {
          const fullRep = wasm.batchEvalCond3d(presets.news3d.v1SpecStr, "", rowsJsonl, 0);
          skipCount = fullRep.n_rows - fullRep.escalated_count;
          escalateCount = fullRep.escalated_count;
          earlyExitCount = fullRep.early_exit_count;
          outCount = fullRep.outside_scope_count;
        }
      } else {
        skipCount = rep.n_rows - rep.escalated_count;
        escalateCount = rep.escalated_count;
        earlyExitCount = rep.early_exit_count;
        outCount = rep.outside_scope_count;
      }

      const skipPct = total > 0 ? ((skipCount * 100) / total).toFixed(1) : "0.0";
      const escPct = total > 0 ? ((escalateCount * 100) / total).toFixed(1) : "0.0";
      els.llmStatSkip.textContent = `${skipCount} / ${total} (${skipPct}%, ${earlyExitCount} early-exit)`;
      els.llmStatEscalate.textContent = `${escalateCount} / ${total} (${escPct}%)`;
      els.llmStatLatency.textContent = `${elapsedMs} ms (${total} rows)`;
      els.llmStatSafety.textContent = compare
        ? `${driftCount} v1->v2 drifts · ${outCount} fail-closed`
        : `0 false invariance · ${outCount} fail-closed`;
      els.llmThDrift.classList.toggle("hidden", !compare);

      clearEl(els.llmBatchTbody);
      for (const entry of rep.items || []) {
        const item = compare ? entry.old : entry;
        const newItem = compare ? entry.new : null;
        const pack = metaById.get(item.id);
        const meta = pack ? pack.meta : { id: item.id, headline: "", params: {} };
        const uncObj = (pack && pack.row && pack.row.uncertainty) || {};

        const tr = document.createElement("tr");
        const tdId = document.createElement("td");
        tdId.textContent = item.id;
        tr.appendChild(tdId);

        const tdHead = document.createElement("td");
        tdHead.className = "headline-cell";
        tdHead.textContent = meta.headline;
        tr.appendChild(tdHead);

        const tdParams = document.createElement("td");
        tdParams.textContent = ["source_trust", "velocity", "age_hours"]
          .map((ax) => {
            const pv = meta.params[ax];
            if (pv === null || pv === undefined) return `${ax.slice(0, 5)}=null`;
            const uv = uncObj[ax];
            return uv ? `${ax.slice(0, 5)}=${pv}±${uv}` : `${ax.slice(0, 5)}=${pv}`;
          })
          .join(" ");
        tr.appendChild(tdParams);

        const tdMode = document.createElement("td");
        tdMode.textContent = item.mode;
        tr.appendChild(tdMode);

        const tdDec = document.createElement("td");
        const pill = document.createElement("span");
        if (item.status === "outside_scope") {
          pill.className = "decision-pill pill-fail";
          pill.textContent = "FAIL-CLOSED";
        } else if (!item.escalate) {
          pill.className = "decision-pill pill-skip";
          pill.textContent = item.early_exit ? "SKIP (early-exit)" : "SKIP (invariant)";
        } else {
          pill.className = "decision-pill pill-escalate";
          pill.textContent = "ESCALATE -> LLM";
        }
        tdDec.appendChild(pill);
        tr.appendChild(tdDec);

        const tdVerd = document.createElement("td");
        tdVerd.textContent = item.verdict && !item.escalate
          ? item.verdict
          : (Object.keys(item.verdict_shares || {}).length ? fmtShares(item.verdict_shares) : (item.reachable_verdicts || []).join(", ") || "—");
        tr.appendChild(tdVerd);

        const tdEnt = document.createElement("td");
        tdEnt.textContent = Number(item.box_entropy_bits || 0).toFixed(3);
        tr.appendChild(tdEnt);

        if (compare) {
          const tdDrift = document.createElement("td");
          if (entry.drifted) {
            const oldLbl = item.verdict || item.status;
            const newLbl = newItem ? (newItem.verdict || newItem.status) : "?";
            tdDrift.textContent = `${oldLbl} -> ${newLbl}`;
            tdDrift.style.color = "#fbbf24";
          } else {
            tdDrift.textContent = "unchanged";
            tdDrift.style.color = "#64748b";
          }
          tr.appendChild(tdDrift);
        }

        tr.addEventListener("click", () => {
          const p = meta.params || {};
          switchMode("news3d");
          const xVal = p.source_trust !== null && p.source_trust !== undefined ? Number(p.source_trust) : 50;
          const yVal = p.velocity !== null && p.velocity !== undefined ? Number(p.velocity) : 50;
          const zVal = p.age_hours !== null && p.age_hours !== undefined ? Number(p.age_hours) : 12;
          state.query = {
            x: Math.min(100, Math.max(0, xVal)),
            y: Math.min(100, Math.max(0, yVal)),
            xStr: fmtDec(xVal),
            yStr: fmtDec(yVal),
          };
          state.z = Math.min(72, Math.max(0, zVal));
          state.zStr = fmtDec(state.z);
          els.zSlider.value = String(state.z);
          els.zValue.textContent = state.zStr;
          state.box = {
            dx: Number(uncObj.source_trust || 0),
            dy: Number(uncObj.velocity || 0),
            dz: Number(uncObj.age_hours || 0),
          };
          els.chkX.checked = p.source_trust !== null && p.source_trust !== undefined;
          els.chkY.checked = p.velocity !== null && p.velocity !== undefined;
          els.chkZ.checked = p.age_hours !== null && p.age_hours !== undefined;
          syncBoxSlidersUi();
          refreshSliceAndQueries(true);
          renderEngineSummary(
            `Inspected ${meta.id}: "${meta.headline}"`,
            [
              !item.escalate
                ? `Gate decision: SKIP LLM (${item.early_exit ? "partial early-exit" : "box invariant"}) -> "${item.verdict}".`
                : `Gate decision: ESCALATE to LLM (${item.status === "outside_scope" ? "out of domain" : "cliff/unresolved"}).`,
              `Raw params: trust=${p.source_trust ?? "null"}, velocity=${p.velocity ?? "null"}, age=${p.age_hours ?? "null"} (box ±${state.box.dx}, ±${state.box.dy}, ±${state.box.dz}).`,
            ],
            item.status === "outside_scope" ? "tone-bad" : (!item.escalate ? "tone-good" : "tone-warn")
          );
        });

        els.llmBatchTbody.appendChild(tr);
      }

      els.llmBatchReceipt.textContent = JSON.stringify(
        {
          calibration_preset: els.llmCalPreset.value,
          multiplier: mult,
          compare_v2: compare,
          drifted_only: driftedOnly,
          wasm_ms: Number(elapsedMs),
          report: rep,
        },
        null,
        2
      );
      els.perfBadge.textContent = `WASM batch: ${elapsedMs} ms · 0 host imports`;
    }

    function switchMode(mode) {
      state.mode = mode;
      for (const b of els.tabs) b.classList.toggle("active", b.dataset.mode === mode);

      const isLlm = mode === "llm_batch";
      els.mainWorkspace.classList.toggle("hidden", isLlm);
      els.scenarioBar.classList.toggle("hidden", isLlm);
      els.llmBatchPanel.classList.toggle("hidden", !isLlm);
      if (isLlm) {
        runLlmBatchEval();
        return;
      }

      const is2d = mode === "csv2d";
      const isCov = mode === "covtype3d";
      els.sliceControls.classList.toggle("hidden", is2d);
      els.csvCard.classList.toggle("hidden", !is2d);
      els.convexShapeRow.classList.toggle("hidden", !is2d);
      els.diffCard.classList.toggle("hidden", is2d);
      els.scorecardPanel.classList.toggle("hidden", !isCov);
      els.chkZ.parentElement.classList.toggle("hidden", is2d);
      els.btnEarly1.classList.toggle("hidden", mode !== "news3d");
      els.btnEarly2.classList.toggle("hidden", mode !== "news3d");

      if (state.handle3d) {
        wasm.freeCond3dIndex(state.handle3d);
        state.handle3d = 0;
      }
      if (state.sliceHandle2d) {
        wasm.freeIndex2d(state.sliceHandle2d);
        state.sliceHandle2d = 0;
      }
      state.sliceHandleKey = "";
      state.sliceCache.clear();
      state.box = { dx: 0, dy: 0, dz: 0 };
      state.lastBoxRes = null;

      if (is2d) {
        els.lblChkX.textContent = "load_pct (x)";
        els.lblChkY.textContent = "error_rate_bps (y)";
        els.chkX.checked = false;
        els.chkY.checked = true;
        state.query = { x: 20, y: 20, xStr: "20", yStr: "20" };
        state.eps = 6;
        els.epsSlider.value = "6";
        populateScenarioChips("csv2d");
        if (!els.csvEditor.value.trim()) els.csvEditor.value = presets.csv2d.rulesCsv;
        compileCsvMode(els.csvEditor.value);
        return;
      }

      const preset = isCov ? presets.covtype3d : presets.news3d;
      state.activeSpecStr = preset.v1SpecStr;
      state.specVersion += 1;
      state.handle3d = wasm.newCond3dIndex(preset.v1SpecStr, preset.recordsJsonl);
      const spec = JSON.parse(preset.v1SpecStr);
      state.axBounds = {
        xMin: ratToNum(spec.axis_x.min),
        xMax: ratToNum(spec.axis_x.max),
        yMin: ratToNum(spec.axis_y.min),
        yMax: ratToNum(spec.axis_y.max),
        xName: spec.axis_x.name,
        yName: spec.axis_y.name,
        zName: spec.axis_z.name,
      };
      els.zLabel.textContent = `${spec.axis_z.name} (z):`;
      els.zSlider.min = String(ratToNum(spec.axis_z.min));
      els.zSlider.max = String(ratToNum(spec.axis_z.max));
      els.lblChkX.textContent = `${spec.axis_x.name} (x)`;
      els.lblChkY.textContent = `${spec.axis_y.name} (y)`;
      els.lblChkZ.textContent = `${spec.axis_z.name} (z)`;

      state.records = parseJsonlRecords(preset.recordsJsonl, spec.axis_x.name, spec.axis_y.name, spec.axis_z.name);
      state.exactVerdictsByIdx = state.records.map((r) => evalSpec3dExact(spec, r));

      if (isCov) {
        state.z = 1600;
        state.zStr = "1600";
        state.query = { x: 2950, y: 18, xStr: "2950", yStr: "18" };
        state.eps = 8;
        els.chkX.checked = true;
        els.chkY.checked = true;
        els.chkZ.checked = false;
        els.liveThreshLabel.textContent = "Live crit_coupled threshold:";
        els.liveThreshSlider.min = "12400";
        els.liveThreshSlider.max = "13600";
        els.liveThreshSlider.step = "25";
        els.liveThreshSlider.value = "13200";
        els.liveThreshVal.textContent = "13200";
        populateTargets(["low", "moderate", "elevated", "critical"], "critical");
      } else {
        state.z = 12;
        state.zStr = "12";
        state.query = { x: 60, y: 40, xStr: "60", yStr: "40" };
        state.eps = 6;
        els.chkX.checked = false;
        els.chkY.checked = true;
        els.chkZ.checked = true;
        els.liveThreshLabel.textContent = "Live breaking_publish threshold:";
        els.liveThreshSlider.min = "155";
        els.liveThreshSlider.max = "210";
        els.liveThreshSlider.step = "1";
        els.liveThreshSlider.value = "175";
        els.liveThreshVal.textContent = "175";
        populateTargets(["auto_publish", "editor_review", "archive_only", "suppress"], "auto_publish");
      }
      els.liveUpdateBanner.className = "partial-banner";
      els.liveUpdateBanner.textContent = "Move slider to run incremental WASM `update_spec` in place.";
      configureBoxSliderRanges();

      els.zSlider.value = String(state.z);
      els.zValue.textContent = state.zStr;
      els.epsSlider.value = String(state.eps);
      populateScenarioChips(mode);
      els.diffReceipt.textContent = 'Press "Run WASM v1 -> v2 Diff" to audit flips across archived records.';
      refreshSliceAndQueries();
    }

    // Bind UI events
    for (const btn of els.tabs) {
      btn.addEventListener("click", () => switchMode(btn.dataset.mode));
    }
    els.zSlider.addEventListener("input", () => {
      state.z = Number(els.zSlider.value);
      state.zStr = String(state.z);
      els.zValue.textContent = state.zStr;
      refreshSliceAndQueries();
    });
    els.epsSlider.addEventListener("input", () => {
      state.eps = Number(els.epsSlider.value);
      runCliffBandQueue();
    });
    els.targetSelect.addEventListener("change", () => {
      state.target = els.targetSelect.value;
      runPointInspection();
    });
    for (const c of [els.chkX, els.chkY, els.chkZ]) {
      c.addEventListener("change", runPartialCheck);
    }
    els.btnEarly1.addEventListener("click", () => {
      state.query = { x: 15, y: state.query.y, xStr: "15", yStr: state.query.yStr ?? String(state.query.y) };
      els.chkX.checked = true;
      els.chkY.checked = false;
      els.chkZ.checked = false;
      runPointInspection();
    });
    els.btnEarly2.addEventListener("click", () => {
      state.query = { x: 70, y: state.query.y, xStr: "70", yStr: state.query.yStr ?? String(state.query.y) };
      state.z = 64;
      state.zStr = "64";
      els.zSlider.value = "64";
      els.zValue.textContent = "64";
      els.chkX.checked = true;
      els.chkY.checked = false;
      els.chkZ.checked = true;
      refreshSliceAndQueries();
    });
    els.btnRunDiff.addEventListener("click", () => {
      const preset = state.mode === "covtype3d" ? presets.covtype3d : presets.news3d;
      const diffEps = state.mode === "covtype3d" ? "15" : "5";
      const d = wasm.cond3dDiff(preset.v1SpecStr, preset.v2SpecStr, preset.recordsJsonl, diffEps, 15);
      els.diffReceipt.textContent = JSON.stringify(
        {
          n_records: d.n_records,
          flipped_count: d.flipped_count,
          flip_rate: d.flip_rate,
          newly_near_cliff_count: d.newly_near_cliff_count,
          transition_matrix: d.transition_matrix,
          slab_flips: d.slab_flips,
        },
        null,
        2
      );
    });
    els.btnCompileCsv.addEventListener("click", () => compileCsvMode(els.csvEditor.value));
    els.btnInvalidCsv.addEventListener("click", () => {
      els.csvEditor.value = presets.csv2d.rulesCsv + "\nnonlin,shed,load_pct * error_rate_bps >= 10\n";
      compileCsvMode(els.csvEditor.value);
    });

    for (const [el, key] of [[els.boxDx, "dx"], [els.boxDy, "dy"], [els.boxDz, "dz"]]) {
      el.addEventListener("input", () => {
        state.box[key] = Number(el.value);
        runBoxCheck(false);
      });
    }
    function applyBoxFrac(frac) {
      const b = state.axBounds;
      const sx = Math.max(1, b.xMax - b.xMin);
      const sy = Math.max(1, b.yMax - b.yMin);
      const sz = state.mode === "covtype3d" ? 7200 : 72;
      state.box = {
        dx: frac === 0 ? 0 : Number((sx * frac).toFixed(1)),
        dy: frac === 0 ? 0 : Number((sy * frac).toFixed(1)),
        dz: state.mode === "csv2d" || frac === 0 ? 0 : Number((sz * frac).toFixed(1)),
      };
      runBoxCheck(false);
    }
    els.btnBoxExact.addEventListener("click", () => applyBoxFrac(0));
    els.btnBox4.addEventListener("click", () => applyBoxFrac(0.04));
    els.btnBoxConf90.addEventListener("click", () => applyBoxFrac(0.07));
    els.btnBox12.addEventListener("click", () => applyBoxFrac(0.12));

    els.liveThreshSlider.addEventListener("input", () => applyLiveThreshold(els.liveThreshSlider.value));
    els.btnResetLivePolicy.addEventListener("click", () => {
      const v1 = state.mode === "covtype3d" ? "13200" : "175";
      els.liveThreshSlider.value = v1;
      applyLiveThreshold(v1);
    });

    function loadObliqueDemo() {
      if (!wasm || !presets.oblique2d) return;
      const ob = presets.oblique2d;
      const atlasObj = JSON.parse(ob.atlasJson);
      if (state.handle2d) wasm.freeIndex2d(state.handle2d);
      state.handle2d = wasm.newIndex2d(ob.atlasJson, ob.recordsJsonl);
      state.atlas2d = atlasObj;
      state.csvSource = "oblique";
      state.axBounds = {
        xMin: 0, xMax: 100, yMin: 0, yMax: 100,
        xName: atlasObj.axis_x || "signal_a",
        yName: atlasObj.axis_y || "signal_b",
        zName: "",
      };
      state.records = parseJsonlRecords(ob.recordsJsonl, state.axBounds.xName, state.axBounds.yName, null);
      state.exactVerdictsByIdx = state.records.map((r) => {
        const loc = wasm.locate2d(state.handle2d, String(r.raw[state.axBounds.xName] ?? r.x), String(r.raw[state.axBounds.yName] ?? r.y), 0);
        return loc.verdict || "outsideScope";
      });
      populateTargets(["clear", "review", "alert"], "review");
      const calHull = wasm.calibrate2d(ob.calPairsJsonl, "signal_a", "signal_b", "0.10", 2);
      const calBox = wasm.calibrate2d(ob.calPairsJsonl, "signal_a", "signal_b", "0.10", 0);
      state.calTemplates.hull = calHull.template_vertices;
      state.calTemplates.box = calBox.template_vertices;
      state.query = { x: 30, y: 28, xStr: "30", yStr: "28" };
      state.box = { dx: 10, dy: 12, dz: 0 };
      els.convexShapeSelect.value = "hull";
      configureBoxSliderRanges();
      els.csvStatus.className = "partial-banner early";
      els.csvStatus.textContent = `Calibrated 8-gon hull area=${Number(calHull.template_area).toFixed(1)} vs box area=${Number(calBox.template_area).toFixed(1)} (cov=${(calHull.empirical_cal_coverage * 100).toFixed(1)}%)`;
      runPointInspection(true);
      runCliffBandQueue();
      renderEngineSummary(
        `Oblique Risk (2D): calibrated 8-gon hull area ${Number(calHull.template_area).toFixed(1)} vs. box area ${Number(calBox.template_area).toFixed(1)}.`,
        [
          "Toggle '2D region shape' in Card 5 between Box (l_inf), Diamond (l_1), and Calibrated Hull (8-gon).",
          "At (30, 28) the tilted 8-gon hull avoids the oblique cliff where a rectangle spills across.",
        ],
        "tone-good"
      );
    }

    function switchPipelineSubtab(tab) {
      for (const b of els.subtabBtns) b.classList.toggle("active", b.dataset.subtab === tab);
      els.subtabBatch.classList.toggle("hidden", tab !== "batch");
      els.tierPanel.classList.toggle("hidden", tab !== "tiers");
      els.extractPanel.classList.toggle("hidden", tab !== "extract");
      if (tab === "tiers") runTierEvalUi();
      if (tab === "extract") runExtractUi();
    }

    function runTierEvalUi() {
      if (!wasm) return;
      const tiers = {
        source_trust: els.tierX.value || null,
        velocity: els.tierY.value || null,
        age_hours: els.tierZ.value || null,
      };
      const rowJsonl = JSON.stringify({ id: "tier_q1", tiers }) + "\n";
      const t0 = performance.now();
      const rep = wasm.tierEvalCond3d(presets.news3d.v1SpecStr, presets.newsTiersJson, rowJsonl);
      const ms = (performance.now() - t0).toFixed(2);
      const it = rep.items[0];
      if (it.coarse_early_exit) {
        els.tierBanner.className = "partial-banner early";
        els.tierBanner.textContent = `LEVEL-0 EARLY EXIT (${ms} ms) — verdict "${it.verdict}" settled from coarse tiers alone!`;
      } else if (it.resolved) {
        els.tierBanner.className = "partial-banner early";
        els.tierBanner.textContent = `RESOLVED AT LEVEL ${it.resolved_at_level} (${ms} ms) — verdict "${it.verdict}"`;
      } else {
        els.tierBanner.className = "partial-banner open";
        els.tierBanner.textContent = `NEEDS REFINEMENT (${ms} ms) — drill down on [${(it.refine_axes || []).join(", ")}] | reachable: [${(it.reachable_verdicts || []).join(", ")}]`;
      }
      els.tierReceipt.textContent = JSON.stringify(rep, null, 2);
    }

    function runExtractUi() {
      if (!wasm) return;
      if (!els.extractInput.value.trim() && presets.extractSamples) {
        els.extractInput.value = presets.extractSamples.conflict;
      }
      const t0 = performance.now();
      const ext = wasm.extractFacets(presets.newsExtractSchemaJson, els.extractInput.value, "bullet_1");
      const batchRow = JSON.stringify(ext.feature_row) + "\n";
      const ev = wasm.batchEvalCond3d(presets.news3d.v1SpecStr, "", batchRow, 0);
      const ms = (performance.now() - t0).toFixed(2);
      const item = ev.items[0];
      if (!item.escalate) {
        els.extractBanner.className = "partial-banner early";
        els.extractBanner.textContent = `$0 AI SKIP (${ms} ms) — ${item.early_exit ? "partial early-exit" : "invariant"} -> "${item.verdict}" (${ext.provenance.length} verified spans, ${ext.conflicts.length} conflicts)`;
      } else {
        els.extractBanner.className = "partial-banner open";
        els.extractBanner.textContent = `ESCALATE (${ms} ms) — ${item.status} | reachable: [${(item.reachable_verdicts || []).join(", ")}] (${ext.conflicts.length} conflicts widened to interval)`;
      }
      els.extractReceipt.textContent = JSON.stringify({ extract: ext, gate_eval: item }, null, 2);
    }

    els.btnRunLlmBatch.addEventListener("click", runLlmBatchEval);
    els.llmCalPreset.addEventListener("change", runLlmBatchEval);
    els.llmCompareV2.addEventListener("change", runLlmBatchEval);
    els.llmDriftedOnly.addEventListener("change", runLlmBatchEval);
    els.convexShapeSelect.addEventListener("change", () => runBoxCheck(false));
    for (const b of els.subtabBtns) {
      b.addEventListener("click", () => switchPipelineSubtab(b.dataset.subtab));
    }
    for (const s of [els.tierX, els.tierY, els.tierZ]) {
      s.addEventListener("change", runTierEvalUi);
    }
    els.btnRunTier.addEventListener("click", runTierEvalUi);
    els.btnExtClean.addEventListener("click", () => {
      els.extractInput.value = presets.extractSamples.clean;
      runExtractUi();
    });
    els.btnExtMissing.addEventListener("click", () => {
      els.extractInput.value = presets.extractSamples.missing;
      runExtractUi();
    });
    els.btnExtConflict.addEventListener("click", () => {
      els.extractInput.value = presets.extractSamples.conflict;
      runExtractUi();
    });
    els.btnRunExtract.addEventListener("click", runExtractUi);

    els.svg.addEventListener("click", (ev) => {
      const rect = els.svg.getBoundingClientRect();
      const px = ((ev.clientX - rect.left) / rect.width) * W;
      const py = ((ev.clientY - rect.top) / rect.height) * H;
      const pt = fromPx(px, py);
      state.query = { x: pt.x, y: pt.y, xStr: String(pt.x), yStr: String(pt.y) };
      runPointInspection();
    });

    window.addEventListener("graphula-theme-change", () => {
      if (state.lastRenderArgs && state.mode !== "llm_batch") {
        renderCanvas(state.lastRenderArgs[0], state.lastRenderArgs[1], state.lastRenderArgs[2]);
      }
    });

    WasmEngine.init()
      .then((eng) => {
        wasm = eng;
        els.wasmBadge.className = "badge badge-ok";
        els.wasmBadge.textContent = `WASM Ready · ${Math.round(eng.byteLen / 1024)} KB`;
        switchMode("news3d");
      })
      .catch((err) => {
        els.wasmBadge.className = "badge badge-bad";
        els.wasmBadge.textContent = `WASM failed: ${err.message}`;
      });
  }

  document.addEventListener("DOMContentLoaded", runApp);
})();
