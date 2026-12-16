use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::atlas::PartialAxis;
use crate::error::LookupError;
use crate::index::RegimeIndex;
use crate::json::JsonValue;
use crate::rational::{rat_to_string, Rat};

const SVG_W: f64 = 860.0;
const SVG_H: f64 = 660.0;
const PAD_L: f64 = 72.0;
const PAD_R: f64 = 32.0;
const PAD_T: f64 = 36.0;
const PAD_B: f64 = 58.0;
const PLOT_W: f64 = SVG_W - PAD_L - PAD_R;
const PLOT_H: f64 = SVG_H - PAD_T - PAD_B;

const VERDICT_PALETTE: &[(&str, &str)] = &[
    ("#14b8a6", "rgba(20, 184, 166, 0.20)"),
    ("#f59e0b", "rgba(245, 158, 11, 0.20)"),
    ("#3b82f6", "rgba(59, 130, 246, 0.20)"),
    ("#ef4444", "rgba(239, 68, 68, 0.22)"),
    ("#a855f7", "rgba(168, 85, 247, 0.20)"),
    ("#10b981", "rgba(16, 185, 129, 0.20)"),
    ("#06b6d4", "rgba(6, 182, 212, 0.20)"),
    ("#f97316", "rgba(249, 115, 22, 0.20)"),
];

#[derive(Debug, Clone)]
pub struct ExplorerOptions {
    pub eps: Rat,
    pub query: Option<(Rat, Rat)>,
    pub k: usize,
    pub partial: Option<(PartialAxis, Rat)>,
    pub target_verdict: Option<String>,
    pub max_points: usize,
}

impl Default for ExplorerOptions {
    fn default() -> Self {
        Self {
            eps: Rat::from_int(5),
            query: None,
            k: 5,
            partial: None,
            target_verdict: None,
            max_points: 1500,
        }
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_json_for_script(raw_json: &str) -> String {
    raw_json
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

struct PlotTransform {
    x_min: f64,
    x_span: f64,
    y_min: f64,
    y_span: f64,
}

impl PlotTransform {
    fn sx(&self, x: f64) -> f64 {
        PAD_L + ((x - self.x_min) / self.x_span) * PLOT_W
    }

    fn sy(&self, y: f64) -> f64 {
        PAD_T + PLOT_H - ((y - self.y_min) / self.y_span) * PLOT_H
    }
}

/// Renders a standalone zero-dependency offline HTML+SVG explorer for an indexed 2D atlas.
pub fn export_explorer_html(
    idx: &RegimeIndex,
    opts: &ExplorerOptions,
) -> Result<String, LookupError> {
    if opts.eps < Rat::ZERO {
        return Err(LookupError("export-html --eps must be >= 0".to_string()));
    }
    let atlas = &idx.atlas;
    let tf = PlotTransform {
        x_min: atlas.x_min_f,
        x_span: (atlas.x_max_f - atlas.x_min_f).abs().max(1e-12),
        y_min: atlas.y_min_f,
        y_span: (atlas.y_max_f - atlas.y_min_f).abs().max(1e-12),
    };

    let (qx_r, qy_r) = opts.query.unwrap_or_else(|| idx.suggest_near_cliff_query());
    let qx_f = qx_r.to_f64();
    let qy_f = qy_r.to_f64();

    let stats = idx.stats();
    let locate_rep = idx.locate(qx_r, qy_r, opts.k, None);
    let cliff_band_rep = idx.cliff_band(opts.eps, 25)?;
    let blind_knn = if opts.k > 0 {
        idx.unconstrained_knn_preview(qx_f, qy_f, opts.k)
    } else {
        Vec::new()
    };
    let blind_violations = if let Some(ref qv) = locate_rep.verdict {
        blind_knn.iter().filter(|n| &n.verdict != qv).count()
    } else {
        0
    };

    let partial_rep = match opts.partial {
        Some((ax, val)) => Some(idx.partial(ax, val)?),
        None => None,
    };
    let cf_rep = match opts.target_verdict.as_deref() {
        Some(tgt) if !tgt.is_empty() => Some(idx.counterfactual(qx_r, qy_r, tgt, opts.k)?),
        _ => None,
    };

    // Deterministic verdict color mapping sorted alphabetically.
    let mut verdict_colors: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    for r in &atlas.regimes {
        if !verdict_colors.contains_key(&r.verdict) {
            let ci = verdict_colors.len() % VERDICT_PALETTE.len();
            verdict_colors.insert(r.verdict.clone(), VERDICT_PALETTE[ci]);
        }
    }

    let mut svg = String::with_capacity(32_768);
    let _ = writeln!(
        svg,
        r##"<svg id="atlas-svg" viewBox="0 0 {SVG_W:.0} {SVG_H:.0}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="Graphula-Lookup 2D regime and cliff explorer">"##
    );
    svg.push_str(
        r##"<defs>
  <marker id="cf-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
    <path d="M 0 1 L 10 5 L 0 9 z" fill="#a78bfa"/>
  </marker>
  <clipPath id="plot-clip">
    <rect x="72" y="36" width="756" height="566"/>
  </clipPath>
</defs>
<rect x="0" y="0" width="860" height="660" rx="12" fill="#0b1120"/>
<rect x="72" y="36" width="756" height="566" fill="#0f172a" stroke="#334155" stroke-width="1"/>"##,
    );

    // Subtle gridlines and axis ticks
    let ticks = 5usize;
    let _ = writeln!(svg, r##"<g id="layer-grid">"##);
    for ti in 0..=ticks {
        let frac = (ti as f64) / (ticks as f64);
        let x_val = atlas.x_min_f + frac * tf.x_span;
        let sx = tf.sx(x_val);
        let y_val = atlas.y_min_f + frac * tf.y_span;
        let sy = tf.sy(y_val);
        let _ = writeln!(
            svg,
            r##"<line x1="{sx:.2}" y1="{PAD_T:.2}" x2="{sx:.2}" y2="{:.2}" stroke="#1e293b" stroke-width="1"/>"##,
            PAD_T + PLOT_H
        );
        let _ = writeln!(
            svg,
            r##"<line x1="{PAD_L:.2}" y1="{sy:.2}" x2="{:.2}" y2="{sy:.2}" stroke="#1e293b" stroke-width="1"/>"##,
            PAD_L + PLOT_W
        );
        let _ = writeln!(
            svg,
            r##"<text x="{sx:.2}" y="{:.2}" fill="#94a3b8" font-size="11" text-anchor="middle">{x_val:.1}</text>"##,
            PAD_T + PLOT_H + 18.0
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="#94a3b8" font-size="11" text-anchor="end">{y_val:.1}</text>"##,
            PAD_L - 8.0,
            sy + 4.0
        );
    }
    let _ = writeln!(
        svg,
        r##"<text x="{:.2}" y="{:.2}" fill="#cbd5e1" font-size="12" font-weight="600" text-anchor="middle">{}</text>"##,
        PAD_L + PLOT_W * 0.5,
        SVG_H - 12.0,
        escape_html(&atlas.axis_x)
    );
    let _ = writeln!(
        svg,
        r##"<text x="18" y="{:.2}" fill="#cbd5e1" font-size="12" font-weight="600" text-anchor="middle" transform="rotate(-90 18 {:.2})">{}</text>"##,
        PAD_T + PLOT_H * 0.5,
        PAD_T + PLOT_H * 0.5,
        escape_html(&atlas.axis_y)
    );
    let _ = writeln!(svg, r##"</g>"##);

    // 1. Regime Polygons
    let _ = writeln!(
        svg,
        r##"<g id="layer-polygons" clip-path="url(#plot-clip)">"##
    );
    for (r_idx, r) in atlas.regimes.iter().enumerate() {
        let (stroke_c, fill_c) = verdict_colors
            .get(&r.verdict)
            .copied()
            .unwrap_or(VERDICT_PALETTE[0]);
        let mut pts_attr = String::new();
        let mut cx = 0.0f64;
        let mut cy = 0.0f64;
        for (vi, v) in r.vertices.iter().enumerate() {
            let px = tf.sx(v[0].to_f64());
            let py = tf.sy(v[1].to_f64());
            cx += px;
            cy += py;
            if vi > 0 {
                pts_attr.push(' ');
            }
            let _ = write!(pts_attr, "{px:.2},{py:.2}");
        }
        let vn = r.vertices.len().max(1) as f64;
        cx /= vn;
        cy /= vn;
        let label = format!("R{} · {}", r_idx, r.verdict);
        let _ = writeln!(
            svg,
            r##"<polygon points="{pts_attr}" fill="{fill_c}" stroke="{stroke_c}" stroke-width="1.2" stroke-opacity="0.7"><title>{}</title></polygon>"##,
            escape_html(&label)
        );
        let _ = writeln!(
            svg,
            r##"<text x="{cx:.2}" y="{cy:.2}" fill="{stroke_c}" font-size="12" font-weight="700" text-anchor="middle" opacity="0.92">{}</text>"##,
            escape_html(&label)
        );
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 2. Cliff-Band Ribbon (+- eps envelope scaled into SVG space)
    let px_per_unit_x = PLOT_W / tf.x_span;
    let px_per_unit_y = PLOT_H / tf.y_span;
    let avg_px_per_unit = 0.5 * (px_per_unit_x + px_per_unit_y);
    let band_stroke_px = (2.0 * opts.eps.to_f64() * avg_px_per_unit).clamp(4.0, 140.0);
    let _ = writeln!(
        svg,
        r##"<g id="layer-cliff-band" clip-path="url(#plot-clip)">"##
    );
    if opts.eps.to_f64() > 0.0 {
        for ce in &atlas.cliffs {
            let x0 = tf.sx(ce.p0f[0]);
            let y0 = tf.sy(ce.p0f[1]);
            let x1 = tf.sx(ce.p1f[0]);
            let y1 = tf.sy(ce.p1f[1]);
            let _ = writeln!(
                svg,
                r##"<line x1="{x0:.2}" y1="{y0:.2}" x2="{x1:.2}" y2="{y1:.2}" stroke="rgba(244, 63, 94, 0.16)" stroke-width="{band_stroke_px:.2}" stroke-linecap="round"/>"##
            );
        }
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 3. Verdict Cliff Walls
    let _ = writeln!(
        svg,
        r##"<g id="layer-cliffs" clip-path="url(#plot-clip)">"##
    );
    for ce in &atlas.cliffs {
        let x0 = tf.sx(ce.p0f[0]);
        let y0 = tf.sy(ce.p0f[1]);
        let x1 = tf.sx(ce.p1f[0]);
        let y1 = tf.sy(ce.p1f[1]);
        let title = format!("Cliff: {} <-> {}", ce.left_verdict, ce.right_verdict);
        let _ = writeln!(
            svg,
            r##"<line x1="{x0:.2}" y1="{y0:.2}" x2="{x1:.2}" y2="{y1:.2}" stroke="#f43f5e" stroke-width="2.5" stroke-linecap="round"><title>{}</title></line>"##,
            escape_html(&title)
        );
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 4. Sampled Records
    let sampled = idx.sample_explorer_record_indices(opts.eps, opts.max_points);
    let eps_f = opts.eps.to_f64();
    let _ = writeln!(
        svg,
        r##"<g id="layer-records" clip-path="url(#plot-clip)">"##
    );
    for &ri_u32 in &sampled {
        let info = idx.record_info(ri_u32 as usize);
        let (dot_c, _) = verdict_colors
            .get(&info.verdict)
            .copied()
            .unwrap_or(("#94a3b8", ""));
        let sx = tf.sx(info.xf);
        let sy = tf.sy(info.yf);
        let near_cliff = info.cliff_dist.is_finite() && info.cliff_dist <= eps_f;
        let ring = if near_cliff {
            r##" stroke="#f8fafc" stroke-width="1.1""##
        } else {
            ""
        };
        let radius = if near_cliff { "3.6" } else { "2.7" };
        let cd_str = if info.cliff_dist.is_finite() {
            format!("{:.4}", info.cliff_dist)
        } else {
            "inf".to_string()
        };
        let tip = format!(
            "{} ({}, {}) verdict={} cliff_dist={}",
            info.id, info.x, info.y, info.verdict, cd_str
        );
        let _ = writeln!(
            svg,
            r##"<circle class="rec-dot" cx="{sx:.2}" cy="{sy:.2}" r="{radius}" fill="{dot_c}" fill-opacity="0.86"{ring} data-id="{}" data-x="{}" data-y="{}" data-verdict="{}" data-cliff="{}" tabindex="0"><title>{}</title></circle>"##,
            escape_html(&info.id),
            escape_html(&rat_to_string(info.x)),
            escape_html(&rat_to_string(info.y)),
            escape_html(&info.verdict),
            escape_html(&cd_str),
            escape_html(&tip)
        );
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 5. Partial Slice Overlay (optional)
    let _ = writeln!(
        svg,
        r##"<g id="layer-partial" clip-path="url(#plot-clip)">"##
    );
    if let Some(ref prep) = partial_rep {
        let val_f = opts.partial.map(|(_, v)| v.to_f64()).unwrap_or(0.0);
        match opts.partial.map(|(a, _)| a) {
            Some(PartialAxis::X) => {
                let sx = tf.sx(val_f);
                let _ = writeln!(
                    svg,
                    r##"<line x1="{sx:.2}" y1="{PAD_T:.2}" x2="{sx:.2}" y2="{:.2}" stroke="#fbbf24" stroke-width="2" stroke-dasharray="6,4"/>"##,
                    PAD_T + PLOT_H
                );
                for th in &prep.cliff_thresholds {
                    if let Ok(tr) = Rat::parse(&th.at) {
                        let ty = tf.sy(tr.to_f64());
                        let _ = writeln!(
                            svg,
                            r##"<circle cx="{sx:.2}" cy="{ty:.2}" r="4.5" fill="#fbbf24" stroke="#0b1120" stroke-width="1.2"><title>{}</title></circle>"##,
                            escape_html(&format!(
                                "{} threshold y={}: {} -> {}",
                                prep.known_value, th.at, th.from_verdict, th.to_verdict
                            ))
                        );
                    }
                }
            }
            Some(PartialAxis::Y) => {
                let sy = tf.sy(val_f);
                let _ = writeln!(
                    svg,
                    r##"<line x1="{PAD_L:.2}" y1="{sy:.2}" x2="{:.2}" y2="{sy:.2}" stroke="#fbbf24" stroke-width="2" stroke-dasharray="6,4"/>"##,
                    PAD_L + PLOT_W
                );
                for th in &prep.cliff_thresholds {
                    if let Ok(tr) = Rat::parse(&th.at) {
                        let tx = tf.sx(tr.to_f64());
                        let _ = writeln!(
                            svg,
                            r##"<circle cx="{tx:.2}" cy="{sy:.2}" r="4.5" fill="#fbbf24" stroke="#0b1120" stroke-width="1.2"><title>{}</title></circle>"##,
                            escape_html(&format!(
                                "{} threshold x={}: {} -> {}",
                                prep.known_value, th.at, th.from_verdict, th.to_verdict
                            ))
                        );
                    }
                }
            }
            None => {}
        }
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 6. Unconstrained Blind-KNN Overlay (shows cross-cliff leaks in dashed coral/red)
    let qsx = tf.sx(qx_f);
    let qsy = tf.sy(qy_f);
    let _ = writeln!(
        svg,
        r##"<g id="layer-blind-knn" clip-path="url(#plot-clip)">"##
    );
    for bn in &blind_knn {
        if let (Ok(nx), Ok(ny)) = (Rat::parse(&bn.x), Rat::parse(&bn.y)) {
            let is_leak = locate_rep
                .verdict
                .as_ref()
                .map(|qv| qv != &bn.verdict)
                .unwrap_or(false);
            if !is_leak {
                continue;
            }
            let bsx = tf.sx(nx.to_f64());
            let bsy = tf.sy(ny.to_f64());
            let _ = writeln!(
                svg,
                r##"<line x1="{qsx:.2}" y1="{qsy:.2}" x2="{bsx:.2}" y2="{bsy:.2}" stroke="#fb7185" stroke-width="2" stroke-dasharray="4,3"/>"##
            );
            let _ = writeln!(
                svg,
                r##"<path d="M {:.2} {:.2} L {:.2} {:.2} M {:.2} {:.2} L {:.2} {:.2}" stroke="#fb7185" stroke-width="2"><title>{}</title></path>"##,
                bsx - 4.0,
                bsy - 4.0,
                bsx + 4.0,
                bsy + 4.0,
                bsx - 4.0,
                bsy + 4.0,
                bsx + 4.0,
                bsy - 4.0,
                escape_html(&format!(
                    "Blind KNN leak: {} (verdict={})",
                    bn.id, bn.verdict
                ))
            );
        }
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 7. Cliff-Safe KNN Overlay
    let _ = writeln!(
        svg,
        r##"<g id="layer-safe-knn" clip-path="url(#plot-clip)">"##
    );
    for sn in &locate_rep.neighbors {
        if let (Ok(nx), Ok(ny)) = (Rat::parse(&sn.x), Rat::parse(&sn.y)) {
            let nsx = tf.sx(nx.to_f64());
            let nsy = tf.sy(ny.to_f64());
            let _ = writeln!(
                svg,
                r##"<line x1="{qsx:.2}" y1="{qsy:.2}" x2="{nsx:.2}" y2="{nsy:.2}" stroke="#2dd4bf" stroke-width="2"/>"##
            );
            let _ = writeln!(
                svg,
                r##"<circle cx="{nsx:.2}" cy="{nsy:.2}" r="5.5" fill="none" stroke="#2dd4bf" stroke-width="2"><title>{}</title></circle>"##,
                escape_html(&format!(
                    "Safe neighbor {} ({}, {}) l2={:.4}",
                    sn.id, sn.x, sn.y, sn.dist_l2
                ))
            );
        }
    }
    let _ = writeln!(svg, r##"</g>"##);

    // 8. Counterfactual Projection Arrow + Query Crosshair
    let _ = writeln!(
        svg,
        r##"<g id="layer-counterfactual" clip-path="url(#plot-clip)">"##
    );
    if let Some(ref cf) = cf_rep {
        if cf.certified_target_regime {
            if let Some(ref tp) = cf.target_point {
                if let (Ok(tx), Ok(ty)) = (Rat::parse(&tp[0]), Rat::parse(&tp[1])) {
                    let tsx = tf.sx(tx.to_f64());
                    let tsy = tf.sy(ty.to_f64());
                    let _ = writeln!(
                        svg,
                        r##"<line x1="{qsx:.2}" y1="{qsy:.2}" x2="{tsx:.2}" y2="{tsy:.2}" stroke="#a78bfa" stroke-width="2.4" marker-end="url(#cf-arrow)"/>"##
                    );
                    let _ = writeln!(
                        svg,
                        r##"<circle cx="{tsx:.2}" cy="{tsy:.2}" r="5.5" fill="#a78bfa" stroke="#f8fafc" stroke-width="1.3"><title>{}</title></circle>"##,
                        escape_html(&format!(
                            "Certified counterfactual -> {} ({}, {})",
                            cf.target_verdict, tp[0], tp[1]
                        ))
                    );
                }
            }
        }
    }
    // Query crosshair on top
    let _ = writeln!(
        svg,
        r##"<circle cx="{qsx:.2}" cy="{qsy:.2}" r="6.5" fill="#f8fafc" stroke="#0b1120" stroke-width="2"><title>{}</title></circle>"##,
        escape_html(&format!(
            "Query ({}, {}) verdict={:?}",
            qx_r, qy_r, locate_rep.verdict
        ))
    );
    let _ = writeln!(svg, r##"</g>"##);
    let _ = writeln!(svg, r##"</svg>"##);

    // Build structured payload for client-side inspection (strictly offline, sanitized JSON)
    let mut meta = BTreeMap::new();
    meta.insert(
        "graph_id".to_string(),
        JsonValue::Str(atlas.graph_id.clone()),
    );
    meta.insert("stats".to_string(), stats.to_json());
    meta.insert("locate".to_string(), locate_rep.to_json());
    meta.insert(
        "blind_knn_violations".to_string(),
        JsonValue::Int(blind_violations as i128),
    );
    meta.insert(
        "cliff_band_hits".to_string(),
        JsonValue::Int(cliff_band_rep.total_hits as i128),
    );
    if let Some(ref p) = partial_rep {
        meta.insert("partial".to_string(), p.to_json());
    }
    if let Some(ref c) = cf_rep {
        meta.insert("counterfactual".to_string(), c.to_json());
    }
    let meta_json = escape_json_for_script(&JsonValue::Object(meta).to_json_string());

    let query_verdict_display = locate_rep.verdict.as_deref().unwrap_or("outsideScope");
    let partial_summary = match partial_rep {
        Some(ref p) => format!(
            "{}={} -> {} (early_exit={}, entropy={:.2} bits)",
            escape_html(&p.known_axis),
            escape_html(&p.known_value),
            escape_html(&p.status),
            p.early_exit,
            p.conditional_entropy_bits
        ),
        None => "none configured (--partial-x / --partial-y)".to_string(),
    };
    let cf_summary = match cf_rep {
        Some(ref c) if c.certified_target_regime => format!(
            "{} -> ({}, {}) [certified, l2={:.3}]",
            escape_html(&c.target_verdict),
            escape_html(
                c.target_point
                    .as_ref()
                    .map(|tp| tp[0].as_str())
                    .unwrap_or("?")
            ),
            escape_html(
                c.target_point
                    .as_ref()
                    .map(|tp| tp[1].as_str())
                    .unwrap_or("?")
            ),
            c.l2_dist.unwrap_or(0.0)
        ),
        Some(ref c) => format!(
            "{} ({})",
            escape_html(&c.target_verdict),
            escape_html(&c.status)
        ),
        None => "none configured (--target <verdict>)".to_string(),
    };

    let mut legend_items = String::new();
    for (verdict, (stroke_c, _)) in &verdict_colors {
        let _ = writeln!(
            legend_items,
            r##"<span class="legend-chip"><span class="swatch" style="background:{stroke_c}"></span>{}</span>"##,
            escape_html(verdict)
        );
    }

    let html = format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>{title} — Graphula-Lookup Explorer</title>
<style>
  :root {{
    color-scheme: dark;
    --bg: #020617;
    --card: #0f172a;
    --border: #1e293b;
    --text: #e2e8f0;
    --muted: #94a3b8;
    --teal: #2dd4bf;
    --rose: #fb7185;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    padding: 20px;
    background: var(--bg);
    color: var(--text);
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    line-height: 1.45;
  }}
  .header {{
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 16px;
  }}
  .header h1 {{ margin: 0; font-size: 20px; font-weight: 700; }}
  .subtitle {{ color: var(--muted); font-size: 13px; }}
  .grid {{
    display: grid;
    grid-template-columns: minmax(0, 1fr) 330px;
    gap: 16px;
    align-items: start;
  }}
  @media (max-width: 980px) {{
    .grid {{ grid-template-columns: 1fr; }}
  }}
  .panel {{
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 14px;
  }}
  #atlas-svg {{
    width: 100%;
    height: auto;
    display: block;
    border-radius: 8px;
  }}
  .kpi-row {{
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    margin-bottom: 12px;
  }}
  .kpi {{
    background: #0b1120;
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 8px 10px;
  }}
  .kpi-label {{ font-size: 11px; color: var(--muted); text-transform: uppercase; letter-spacing: 0.04em; }}
  .kpi-val {{ font-size: 16px; font-weight: 700; margin-top: 2px; }}
  .good {{ color: var(--teal); }}
  .warn {{ color: var(--rose); }}
  .section-title {{
    font-size: 12px;
    font-weight: 700;
    color: var(--muted);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    margin: 14px 0 8px;
  }}
  .toggles label {{
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    margin: 5px 0;
    cursor: pointer;
  }}
  .legend {{ display: flex; flex-wrap: wrap; gap: 8px; margin-top: 8px; }}
  .legend-chip {{
    display: inline-flex;
    align-items: center;
    gap: 6px;
    background: #0b1120;
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 3px 9px;
    font-size: 12px;
  }}
  .swatch {{ width: 9px; height: 9px; border-radius: 50%; display: inline-block; }}
  pre#inspector {{
    margin: 0;
    background: #0b1120;
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 10px;
    font-size: 12px;
    color: #cbd5e1;
    overflow-x: auto;
    white-space: pre-wrap;
  }}
  circle.rec-dot {{ cursor: pointer; }}
  circle.rec-dot:hover {{ stroke: #ffffff; stroke-width: 2; }}
</style>
</head>
<body>
<div class="header">
  <h1>{title} — Offline Regime &amp; Cliff Explorer</h1>
  <div class="subtitle">Regimes: {n_regimes} · Active Cliffs: {n_cliffs} · Indexed: {in_dom}/{n_rec} (plotted {plotted})</div>
</div>
<div class="grid">
  <div class="panel">
    {svg}
    <div class="legend">{legend_items}</div>
  </div>
  <div class="panel">
    <div class="kpi-row">
      <div class="kpi">
        <div class="kpi-label">Query Verdict</div>
        <div class="kpi-val">{q_verdict}</div>
      </div>
      <div class="kpi">
        <div class="kpi-label">Cliff Violations</div>
        <div class="kpi-val"><span class="good">0</span> vs <span class="warn">{blind_v} blind</span></div>
      </div>
      <div class="kpi">
        <div class="kpi-label">Cliff-Band (eps={eps_s})</div>
        <div class="kpi-val">{cb_hits} hits</div>
      </div>
      <div class="kpi">
        <div class="kpi-label">Safe Neighbors (k={k})</div>
        <div class="kpi-val">{safe_cnt}</div>
      </div>
    </div>
    <div class="section-title">Query Context</div>
    <div style="font-size:12px; color:#cbd5e1;">
      <div><strong>Query:</strong> ({qx_s}, {qy_s})</div>
      <div><strong>Partial:</strong> {partial_summary}</div>
      <div><strong>Counterfactual:</strong> {cf_summary}</div>
    </div>
    <div class="section-title">Layers</div>
    <div class="toggles">
      <label><input type="checkbox" data-layer="layer-polygons" checked/> Regime Polygons</label>
      <label><input type="checkbox" data-layer="layer-cliff-band" checked/> Cliff-Band Envelope (±{eps_s})</label>
      <label><input type="checkbox" data-layer="layer-cliffs" checked/> Verdict Cliff Walls</label>
      <label><input type="checkbox" data-layer="layer-records" checked/> Sampled Records</label>
      <label><input type="checkbox" data-layer="layer-safe-knn" checked/> Cliff-Safe k-NN (0 leaks)</label>
      <label><input type="checkbox" data-layer="layer-blind-knn" checked/> Blind Euclidean Leaks (dashed)</label>
      <label><input type="checkbox" data-layer="layer-partial" checked/> Partial Axis Slice</label>
      <label><input type="checkbox" data-layer="layer-counterfactual" checked/> Counterfactual Projection</label>
    </div>
    <div class="section-title">Record Inspector</div>
    <pre id="inspector">Hover or click any record dot to inspect exact rational coordinates and cliff distance.</pre>
  </div>
</div>
<script type="application/json" id="explorer-meta">{meta_json}</script>
<script>
(function() {{
  document.querySelectorAll('input[data-layer]').forEach(function(cb) {{
    cb.addEventListener('change', function() {{
      var el = document.getElementById(cb.getAttribute('data-layer'));
      if (el) el.style.display = cb.checked ? '' : 'none';
    }});
  }});
  var insp = document.getElementById('inspector');
  document.querySelectorAll('circle.rec-dot').forEach(function(dot) {{
    var show = function() {{
      insp.textContent =
        'id: ' + dot.getAttribute('data-id') + '\n' +
        'x: ' + dot.getAttribute('data-x') + '\n' +
        'y: ' + dot.getAttribute('data-y') + '\n' +
        'verdict: ' + dot.getAttribute('data-verdict') + '\n' +
        'cliff_dist: ' + dot.getAttribute('data-cliff');
    }};
    dot.addEventListener('mouseenter', show);
    dot.addEventListener('click', show);
    dot.addEventListener('focus', show);
  }});
}})();
</script>
</body>
</html>
"##,
        title = escape_html(&atlas.graph_id),
        n_regimes = atlas.regimes.len(),
        n_cliffs = atlas.cliffs.len(),
        in_dom = stats.in_domain_records,
        n_rec = stats.n_records,
        plotted = sampled.len(),
        svg = svg,
        legend_items = legend_items,
        q_verdict = escape_html(query_verdict_display),
        blind_v = blind_violations,
        eps_s = escape_html(&rat_to_string(opts.eps)),
        cb_hits = cliff_band_rep.total_hits,
        k = opts.k,
        safe_cnt = locate_rep.neighbors.len(),
        qx_s = escape_html(&rat_to_string(qx_r)),
        qy_s = escape_html(&rat_to_string(qy_r)),
        partial_summary = partial_summary,
        cf_summary = cf_summary,
        meta_json = meta_json,
    );
    Ok(html)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::RecordInput;
    use std::path::PathBuf;

    fn load_tiered_atlas() -> crate::atlas::Atlas2D {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join("tiered-slo-atlas2d.json");
        crate::atlas::Atlas2D::from_json_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn explorer_html_is_self_contained_and_contains_layers() {
        let atlas = load_tiered_atlas();
        let records = vec![
            RecordInput {
                id: "safe_pt".to_string(),
                x: Rat::from_int(44),
                y: Rat::parse("73.5").unwrap(),
                tags: vec![],
            },
            RecordInput {
                id: "other_side".to_string(),
                x: Rat::from_int(45),
                y: Rat::parse("75.2").unwrap(),
                tags: vec![],
            },
        ];
        let idx = RegimeIndex::build(atlas, &records);
        let opts = ExplorerOptions {
            eps: Rat::from_int(5),
            query: Some((Rat::from_int(45), Rat::parse("74.8").unwrap())),
            k: 2,
            partial: Some((PartialAxis::Y, Rat::from_int(80))),
            target_verdict: Some("shed".to_string()),
            max_points: 100,
        };
        let html = export_explorer_html(&idx, &opts).unwrap();
        assert!(html.contains("<svg id=\"atlas-svg\""));
        assert!(html.contains("id=\"layer-polygons\""));
        assert!(html.contains("id=\"layer-cliffs\""));
        assert!(html.contains("id=\"layer-safe-knn\""));
        assert!(html.contains("id=\"layer-blind-knn\""));
        assert!(html.contains("id=\"layer-partial\""));
        assert!(html.contains("id=\"layer-counterfactual\""));
        let stripped = html.replace("xmlns=\"http://www.w3.org/2000/svg\"", "");
        assert!(!stripped.contains("http://"));
        assert!(!stripped.contains("https://"));
    }

    #[test]
    fn explorer_html_escapes_adversarial_ids() {
        let atlas = load_tiered_atlas();
        let records = vec![RecordInput {
            id: "<script>alert(1)</script>".to_string(),
            x: Rat::from_int(10),
            y: Rat::from_int(10),
            tags: vec![],
        }];
        let idx = RegimeIndex::build(atlas, &records);
        let html = export_explorer_html(&idx, &ExplorerOptions::default()).unwrap();
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    }
}
