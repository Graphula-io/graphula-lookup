(function () {
  "use strict";

  const VERDICT_PALETTE = {
    auto_publish: { fill: "rgba(52, 211, 153, 0.24)", stroke: "#34d399", dot: "#34d399" },
    healthy: { fill: "rgba(52, 211, 153, 0.24)", stroke: "#34d399", dot: "#34d399" },
    low: { fill: "rgba(52, 211, 153, 0.24)", stroke: "#34d399", dot: "#34d399" },
    editor_review: { fill: "rgba(56, 189, 248, 0.22)", stroke: "#38bdf8", dot: "#38bdf8" },
    throttle: { fill: "rgba(56, 189, 248, 0.22)", stroke: "#38bdf8", dot: "#38bdf8" },
    moderate: { fill: "rgba(56, 189, 248, 0.22)", stroke: "#38bdf8", dot: "#38bdf8" },
    archive_only: { fill: "rgba(251, 191, 36, 0.20)", stroke: "#fbbf24", dot: "#fbbf24" },
    escalate: { fill: "rgba(251, 191, 36, 0.20)", stroke: "#fbbf24", dot: "#fbbf24" },
    elevated: { fill: "rgba(251, 191, 36, 0.20)", stroke: "#fbbf24", dot: "#fbbf24" },
    suppress: { fill: "rgba(248, 113, 113, 0.24)", stroke: "#f87171", dot: "#f87171" },
    shed: { fill: "rgba(248, 113, 113, 0.24)", stroke: "#f87171", dot: "#f87171" },
    critical: { fill: "rgba(248, 113, 113, 0.24)", stroke: "#f87171", dot: "#f87171" },
  };

  function styleFor(verdict) {
    return VERDICT_PALETTE[verdict] || { fill: "rgba(148,163,184,0.2)", stroke: "#94a3b8", dot: "#cbd5e1" };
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
      askForm: document.getElementById("ask-form"),
      askInput: document.getElementById("ask-input"),
      askExamples: document.getElementById("ask-examples"),
      answerCard: document.getElementById("answer-card"),
      answerHeadline: document.getElementById("answer-headline"),
      answerBody: document.getElementById("answer-body"),
    };

    const ASK_EXAMPLES = {
      news3d: [
        "Should I publish a story with trust 60, velocity 40, age 12?",
        "Trust is 15 — can I skip the velocity / LLM check?",
        "Trust 70 and age 64 hours — can I skip velocity?",
        "Show the top borderline stories editors need to review",
        "What flips if we tighten the editorial rules (v1 -> v2)?",
      ],
      csv2d: [
        "Load 20%, error rate 20 bps — what triggers shed?",
        "Error rate is 80 bps — can I skip checking load?",
        "Show the closest borderline traffic records",
      ],
      covtype3d: [
        "Elevation 2950, slope 18, fire 1600 — what risk tier?",
        "Fire is 300m away — can we skip elevation and slope?",
        "What flips under tightened fire rules (v1 -> v2)?",
      ],
    };

    function answerToneForVerdict(v) {
      if (v === "auto_publish" || v === "healthy" || v === "low") return "tone-good";
      if (v === "suppress" || v === "shed" || v === "critical") return "tone-bad";
      if (v === "archive_only" || v === "escalate" || v === "elevated") return "tone-warn";
      return "";
    }

    function renderPlainAnswer(headline, lines, tone) {
      els.answerCard.className = `answer-card ${tone || ""}`.trim();
      els.answerHeadline.textContent = headline;
      clearEl(els.answerBody);
      for (const ln of lines || []) {
        const div = document.createElement("div");
        div.textContent = ln;
        els.answerBody.appendChild(div);
      }
    }

    function parseQuestion(text, mode) {
      const q = String(text || "").trim();
      const targetMap = {
        publish: "auto_publish",
        auto_publish: "auto_publish",
        review: "editor_review",
        editor_review: "editor_review",
        archive: "archive_only",
        archive_only: "archive_only",
        suppress: "suppress",
        shed: "shed",
        healthy: "healthy",
        throttle: "throttle",
        escalate: "escalate",
        low: "low",
        moderate: "moderate",
        elevated: "elevated",
        critical: "critical",
      };
      let target = null;
      for (const [kw, mapped] of Object.entries(targetMap)) {
        if (new RegExp(`\\b${kw.replace("_", "[ _]")}\\b`, "i").test(q)) {
          target = mapped;
          break;
        }
      }

      if (/\b(diff|rollout|tighten|flip|flips|v1\s*->\s*v2|v2)\b/i.test(q)) {
        return { intent: "diff" };
      }
      if (/\b(borderline|queue|closest|fragile|cliff[- ]band)\b/i.test(q)) {
        return { intent: "cliff_band" };
      }

      const numTok = "([+-]?\\d+(?:\\.\\d+)?(?:/[+-]?\\d+(?:\\.\\d+)?)?)";
      const matchNamed = (pat) => {
        const m = q.match(new RegExp(`\\b(?:${pat})\\b\\s*(?:is|of|at|=|:)?\\s*${numTok}`, "i"));
        if (!m) return null;
        const tok = m[1];
        parseRat(tok);
        return tok;
      };

      let xStr = null;
      let yStr = null;
      let zStr = null;
      if (mode === "csv2d") {
        xStr = matchNamed("load_pct|load|x");
        yStr = matchNamed("error_rate_bps|error_rate|error|bps|y");
      } else if (mode === "covtype3d") {
        xStr = matchNamed("elevation|elev|x");
        yStr = matchNamed("slope|y");
        zStr = matchNamed("fire_dist|fire|dist|z");
      } else {
        xStr = matchNamed("source_trust|trust|x");
        yStr = matchNamed("velocity|speed|y");
        zStr = matchNamed("age_hours|age|hours|z");
      }

      if (xStr === null && yStr === null && zStr === null) {
        const bare = Array.from(q.matchAll(/[+-]?\d+(?:\.\d+)?(?:\/[+-]?\d+(?:\.\d+)?)?/g)).map((m) => {
          parseRat(m[0]);
          return m[0];
        });
        if (bare.length >= 1) xStr = bare[0];
        if (bare.length >= 2) yStr = bare[1];
        if (mode !== "csv2d" && bare.length >= 3) zStr = bare[2];
      }

      const provided = [xStr, yStr, ...(mode === "csv2d" ? [] : [zStr])].filter((v) => v !== null).length;
      const needed = mode === "csv2d" ? 2 : 3;
      const partialCue = /\b(skip|without|missing|early[- ]exit|partial)\b/i.test(q);
      if (provided > 0 && (provided < needed || partialCue)) {
        return { intent: "partial", xStr, yStr, zStr, target };
      }
      if (provided >= needed) {
        return { intent: "locate", xStr, yStr, zStr, target };
      }
      return { intent: "help" };
    }

    function populateAskExamples(mode) {
      clearEl(els.askExamples);
      const list = ASK_EXAMPLES[mode] || [];
      for (const sample of list) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "z-chip";
        btn.textContent = sample;
        btn.addEventListener("click", () => {
          els.askInput.value = sample;
          runQuestion(sample);
        });
        els.askExamples.appendChild(btn);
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
      for (const [label, color] of [
        ["Safe k=5", "#34d399"],
        ["Naive cross-cliff", "#f87171"],
        ["Counterfactual", "#38bdf8"],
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
      const svg = els.svg;
      clearEl(svg);
      const b = state.axBounds;
      const atlas = state.mode === "csv2d" ? state.atlas2d : state.sliceAtlas;
      if (!atlas) return;

      // Subtle background plot frame
      svg.appendChild(
        svgEl("rect", {
          x: PAD.l,
          y: PAD.t,
          width: W - PAD.l - PAD.r,
          height: H - PAD.t - PAD.b,
          fill: "#0d141d",
          stroke: "#253346",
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
        svg.appendChild(svgEl("line", { x1: x0, y1: y0, x2: x1, y2: y1, stroke: "#f8fafc", "stroke-width": 1.8, "stroke-opacity": 0.65 }));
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
          stroke: "#071019",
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
            stroke: n.crosses ? "#f87171" : "rgba(148,163,184,0.35)",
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
            stroke: "#34d399",
            "stroke-width": 2.0,
          })
        );
        svg.appendChild(svgEl("circle", { cx: nxPx, cy: nyPx, r: 5.5, fill: "none", stroke: "#34d399", "stroke-width": 1.8 }));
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
            stroke: "#38bdf8",
            "stroke-width": 2.4,
            "stroke-dasharray": "6 4",
          })
        );
        svg.appendChild(svgEl("circle", { cx: txPx, cy: tyPx, r: 6.2, fill: "#38bdf8", stroke: "#ffffff", "stroke-width": 1.5 }));
      }

      // Clicked query marker
      svg.appendChild(svgEl("circle", { cx: qxPx, cy: qyPx, r: 6.5, fill: "#ffffff", stroke: "#0c1118", "stroke-width": 2 }));

      // Axis labels & ticks
      for (let t = 0; t <= 4; t++) {
        const xv = Math.round(b.xMin + (t / 4) * (b.xMax - b.xMin));
        const [txPx] = toPx(xv, b.yMin);
        const xl = svgEl("text", { x: txPx, y: H - 22, fill: "#93a4b8", "font-size": 11, "text-anchor": "middle" });
        xl.textContent = String(xv);
        svg.appendChild(xl);

        const yv = Math.round(b.yMin + (t / 4) * (b.yMax - b.yMin));
        const [, tyPx] = toPx(b.xMin, yv);
        const yl = svgEl("text", { x: PAD.l - 8, y: tyPx + 4, fill: "#93a4b8", "font-size": 11, "text-anchor": "end" });
        yl.textContent = String(yv);
        svg.appendChild(yl);
      }
      const xTitle = svgEl("text", { x: W / 2, y: H - 5, fill: "#cbd5e1", "font-size": 12, "text-anchor": "middle" });
      xTitle.textContent = `${b.xName} (x)`;
      svg.appendChild(xTitle);
      const yTitle = svgEl("text", { x: 16, y: H / 2, fill: "#cbd5e1", "font-size": 12, "text-anchor": "middle", transform: `rotate(-90 16 ${H / 2})` });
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

      renderCanvas(locRes, cfRes, naiveNbrs);
      runPartialCheck();

      if (!skipAnswerSync) {
        const lines = [
          `Cliff-safe k=5 precedents match "${qVerdict}" cleanly (${locRes.cliff_violations || 0} cliff violations), whereas naive Euclidean k=5 crosses a policy cliff on ${naiveCross} of ${naiveNbrs.length} neighbors.`,
        ];
        if (cfRes && cfRes.certified_target_regime && Array.isArray(cfRes.delta)) {
          lines.push(
            `Counterfactual: to move from "${qVerdict}" to "${cfRes.target_verdict}", minimum certified shift is delta=[${cfRes.delta.join(", ")}] (L2 distance ${Number(cfRes.l2_dist).toFixed(2)}).`
          );
        } else if (cfRes) {
          lines.push(`No shift needed (or target "${cfRes.target_verdict}" unreachable on this slice).`);
        }
        renderPlainAnswer(
          `Answer: Verdict is "${qVerdict}" at (${xStr}, ${yStr}${state.mode === "csv2d" ? "" : ", " + zStr}).`,
          lines,
          answerToneForVerdict(qVerdict)
        );
      }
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
        const key = `${state.mode}|${state.zStr ?? state.z}`;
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

    function runQuestion(text) {
      if (!wasm) return;
      try {
        const parsed = parseQuestion(text, state.mode);
        if (parsed.intent === "help") {
          renderPlainAnswer(
            "Could not parse coordinates from that question — try naming values like:",
            [
              state.mode === "news3d"
                ? 'Example: "trust 60, velocity 40, age 12" or "trust 15 skip LLM" or "borderline queue" or "diff v1 v2".'
                : state.mode === "csv2d"
                ? 'Example: "load 20, error 20 shed" or "error 80 skip load" or "borderline".'
                : 'Example: "elevation 2950, slope 18, fire 1600" or "fire 300 skip" or "diff v1 v2".',
            ],
            "tone-warn"
          );
          return;
        }

        if (parsed.intent === "diff") {
          if (state.mode === "csv2d") {
            renderPlainAnswer(
              "Rollout diff compares 3D policies — switch to Tab 1 (News 3D) or Tab 3 (Forest Covertype).",
              ["Use the CSV editor on the right in Tab 2 to edit rules and recompile live in WASM."],
              "tone-warn"
            );
            return;
          }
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
          const topMoves = Object.entries(d.transition_matrix || {})
            .filter(([k]) => !k.startsWith("same") && k.split("->")[0] !== k.split("->")[1])
            .sort((a, b) => b[1] - a[1])
            .slice(0, 3)
            .map(([k, v]) => `${k} (${v})`)
            .join(", ");
          renderPlainAnswer(
            `Answer: Tightening v1 -> v2 flips ${d.flipped_count} of ${d.n_records} archived records (${(Number(d.flip_rate) * 100).toFixed(1)}%).`,
            [
              topMoves ? `Largest shifts: ${topMoves}.` : "Inspect full transition counts in Panel 4 on the right.",
              `${d.newly_near_cliff_count} records moved into the near-cliff watch band.`,
            ],
            "tone-warn"
          );
          return;
        }

        if (parsed.intent === "cliff_band") {
          const cb = runCliffBandQueue();
          const topPreview = (cb && cb.hits ? cb.hits : [])
            .slice(0, 3)
            .map((h) => `${h.id} (${h.verdict} -> ${h.target_verdict}, dist=${Number(h.cliff_dist).toFixed(2)})`)
            .join("; ");
          renderPlainAnswer(
            `Answer: ${cb ? cb.total_hits : 0} records sit inside borderline radius eps=${cb ? cb.eps : state.eps} on this slice.`,
            [
              topPreview ? `Closest to flipping: ${topPreview}.` : "Drag eps wider or change the z slice to inspect nearby records.",
              "Click any item in Panel 3 on the right to inspect its neighbors and counterfactual fix.",
            ],
            "tone-warn"
          );
          return;
        }

        if (parsed.xStr !== null) {
          state.query.xStr = parsed.xStr;
          state.query.x = ratToNum(parsed.xStr);
        }
        if (parsed.yStr !== null) {
          state.query.yStr = parsed.yStr;
          state.query.y = ratToNum(parsed.yStr);
        }
        if (parsed.zStr !== null && state.mode !== "csv2d") {
          state.zStr = parsed.zStr;
          state.z = ratToNum(parsed.zStr);
          els.zSlider.value = String(state.z);
          els.zValue.textContent = parsed.zStr;
        }
        if (parsed.target && Array.from(els.targetSelect.options).some((o) => o.value === parsed.target)) {
          state.target = parsed.target;
          els.targetSelect.value = state.target;
        }

        if (parsed.intent === "partial") {
          els.chkX.checked = parsed.xStr !== null;
          els.chkY.checked = parsed.yStr !== null;
          if (state.mode !== "csv2d") els.chkZ.checked = parsed.zStr !== null;
          if (state.mode !== "csv2d" && parsed.zStr !== null) {
            refreshSliceAndQueries(true);
          } else {
            runPointInspection(true);
          }
          const partRes = runPartialCheck();
          const missing = (partRes && (partRes.missing_axes || (partRes.missing_axis ? [partRes.missing_axis] : []))) || [];
          if (partRes && partRes.early_exit) {
            renderPlainAnswer(
              `Answer: YES — verdict "${partRes.verdict}" is already locked; skip ${missing.join(", ") || "remaining checks"}!`,
              [
                "With 0 false certainties, every possible value of the missing signal still lands in this exact regime.",
                "See exact partial proof in Panel 2 on the right.",
              ],
              "tone-good"
            );
          } else if (partRes && partRes.status === "determined") {
            renderPlainAnswer(
              `Answer: Verdict "${partRes.verdict}" is determined (all axes provided).`,
              ["See exact receipt in Panel 2 on the right."],
              answerToneForVerdict(partRes.verdict)
            );
          } else if (partRes && partRes.status === "outsideScope") {
            renderPlainAnswer(
              "FAIL-CLOSED: Provided axes lie outside the policy domain.",
              ["Clamp inputs inside the declared axis range."],
              "tone-bad"
            );
          } else {
            const avail = (partRes && (partRes.reachable_verdicts || partRes.possible_verdicts)) || [];
            renderPlainAnswer(
              `Answer: WAIT — missing ${missing.join(", ") || "fields"} can still change the outcome.`,
              [
                `Possible verdicts right now: [${avail.join(", ")}].`,
                partRes && partRes.intervals_1d
                  ? `Exact thresholds computed along ${partRes.intervals_1d_axis} (see Panel 2 on the right).`
                  : "Cannot safely skip downstream enrichment without risking wrong classification.",
              ],
              "tone-warn"
            );
          }
          return;
        }

        els.chkX.checked = true;
        els.chkY.checked = true;
        if (state.mode !== "csv2d") {
          els.chkZ.checked = true;
          refreshSliceAndQueries(false);
        } else {
          runPointInspection(false);
        }
      } catch (err) {
        renderPlainAnswer("FAIL-CLOSED: Query rejected", [err.message || String(err)], "tone-bad");
      }
    }

    function refreshSliceAndQueries(skipAnswerSync) {
      const preset = state.mode === "news3d" ? presets.news3d : presets.covtype3d;
      const zKey = String(state.zStr ?? state.z);
      const cacheKey = `${state.mode}|${zKey}`;
      let sliceRep = state.sliceCache.get(cacheKey);
      if (!sliceRep) {
        sliceRep = wasm.cond3dSlice(preset.v1SpecStr, 2, zKey);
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
        const nextHandle = wasm.newIndex2d(compiledStr, presets.csv2d.recordsJsonl);
        wasm.freeIndex2d(state.handle2d);
        state.handle2d = nextHandle;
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
        els.csvStatus.className = "partial-banner early";
        els.csvStatus.textContent = `Compiled ${compiled.regimes.length} regimes, ${compiled.adjacencies.length} edges in WASM`;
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

    function switchMode(mode) {
      state.mode = mode;
      for (const b of els.tabs) b.classList.toggle("active", b.dataset.mode === mode);

      const is2d = mode === "csv2d";
      const isCov = mode === "covtype3d";
      els.sliceControls.classList.toggle("hidden", is2d);
      els.csvCard.classList.toggle("hidden", !is2d);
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

      if (is2d) {
        els.lblChkX.textContent = "load_pct (x)";
        els.lblChkY.textContent = "error_rate_bps (y)";
        els.chkX.checked = false;
        els.chkY.checked = true;
        state.query = { x: 20, y: 20, xStr: "20", yStr: "20" };
        state.eps = 6;
        els.epsSlider.value = "6";
        populateAskExamples("csv2d");
        els.askInput.value = ASK_EXAMPLES.csv2d[0];
        if (!els.csvEditor.value.trim()) els.csvEditor.value = presets.csv2d.rulesCsv;
        compileCsvMode(els.csvEditor.value);
        return;
      }

      const preset = isCov ? presets.covtype3d : presets.news3d;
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
        populateTargets(["low", "moderate", "elevated", "critical"], "critical");
      } else {
        state.z = 12;
        state.zStr = "12";
        state.query = { x: 60, y: 40, xStr: "60", yStr: "40" };
        state.eps = 6;
        els.chkX.checked = false;
        els.chkY.checked = true;
        els.chkZ.checked = true;
        populateTargets(["auto_publish", "editor_review", "archive_only", "suppress"], "auto_publish");
      }

      els.zSlider.value = String(state.z);
      els.zValue.textContent = state.zStr;
      els.epsSlider.value = String(state.eps);
      populateAskExamples(mode);
      els.askInput.value = (ASK_EXAMPLES[mode] && ASK_EXAMPLES[mode][0]) || "";
      els.diffReceipt.textContent = 'Press "Run WASM v1 -> v2 Diff" to audit flips across archived records.';
      refreshSliceAndQueries();
    }

    // Bind UI events
    els.askForm.addEventListener("submit", (ev) => {
      ev.preventDefault();
      runQuestion(els.askInput.value);
    });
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

    els.svg.addEventListener("click", (ev) => {
      const rect = els.svg.getBoundingClientRect();
      const px = ((ev.clientX - rect.left) / rect.width) * W;
      const py = ((ev.clientY - rect.top) / rect.height) * H;
      const pt = fromPx(px, py);
      state.query = { x: pt.x, y: pt.y, xStr: String(pt.x), yStr: String(pt.y) };
      runPointInspection();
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
