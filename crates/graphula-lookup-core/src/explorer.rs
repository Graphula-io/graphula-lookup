use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::atlas::{Atlas2D, PartialAxis};
use crate::cond3d::{Cond3DSpec, Record3DInput};
use crate::diff::{diff_atlases, evaluate_point_cliff, CliffBandWindow};
use crate::error::LookupError;
use crate::index::{RecordInput, RegimeIndex};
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

/// Renders a standalone zero-dependency offline HTML+SVG blast-radius diff view
/// comparing `old_atlas` and `new_atlas` across `records`.
pub fn export_diff_html(
    old_atlas: &Atlas2D,
    new_atlas: &Atlas2D,
    records: &[RecordInput],
    eps: Rat,
    max_points: usize,
) -> Result<String, LookupError> {
    if eps < Rat::ZERO {
        return Err(LookupError("export-diff --eps must be >= 0".to_string()));
    }
    let report = diff_atlases(old_atlas, new_atlas, records, eps, 50)?;
    let tf = PlotTransform {
        x_min: new_atlas.x_min_f.min(old_atlas.x_min_f),
        x_span: (new_atlas.x_max_f.max(old_atlas.x_max_f)
            - new_atlas.x_min_f.min(old_atlas.x_min_f))
        .abs()
        .max(1e-12),
        y_min: new_atlas.y_min_f.min(old_atlas.y_min_f),
        y_span: (new_atlas.y_max_f.max(old_atlas.y_max_f)
            - new_atlas.y_min_f.min(old_atlas.y_min_f))
        .abs()
        .max(1e-12),
    };

    let mut verdict_colors: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    for r in new_atlas.regimes.iter().chain(old_atlas.regimes.iter()) {
        if !verdict_colors.contains_key(&r.verdict) {
            let ci = verdict_colors.len() % VERDICT_PALETTE.len();
            verdict_colors.insert(r.verdict.clone(), VERDICT_PALETTE[ci]);
        }
    }

    let old_win = CliffBandWindow::new(old_atlas, eps);
    let new_win = CliffBandWindow::new(new_atlas, eps);

    let mut flipped_dots = Vec::new();
    let mut fragile_dots = Vec::new();
    let mut unchanged_dots = Vec::new();
    for (rec_idx, rec) in records.iter().enumerate() {
        let xf = rec.x.to_f64();
        let yf = rec.y.to_f64();
        let old_e = evaluate_point_cliff(old_atlas, rec.x, rec.y, xf, yf, &old_win);
        let new_e = evaluate_point_cliff(new_atlas, rec.x, rec.y, xf, yf, &new_win);
        let is_flip = old_e.verdict != new_e.verdict;
        let is_fragile = !is_flip && !old_e.in_band && new_e.in_band;
        let item = (rec_idx, old_e, new_e);
        if is_flip {
            flipped_dots.push(item);
        } else if is_fragile {
            fragile_dots.push(item);
        } else {
            unchanged_dots.push(item);
        }
    }

    let cap = max_points.max(1);
    let mut plotted_count = 0usize;
    let mut svg = String::with_capacity(32_768);
    let _ = writeln!(
        svg,
        r##"<svg id="diff-svg" viewBox="0 0 {SVG_W:.0} {SVG_H:.0}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="Graphula-Lookup policy blast-radius diff">"##
    );
    svg.push_str(
        r##"<defs>
  <clipPath id="diff-clip">
    <rect x="72" y="36" width="756" height="566"/>
  </clipPath>
</defs>
<rect x="0" y="0" width="860" height="660" rx="12" fill="#0b1120"/>
<rect x="72" y="36" width="756" height="566" fill="#0f172a" stroke="#334155" stroke-width="1"/>"##,
    );

    let ticks = 5usize;
    let _ = writeln!(svg, r##"<g id="layer-grid">"##);
    for ti in 0..=ticks {
        let frac = (ti as f64) / (ticks as f64);
        let x_val = tf.x_min + frac * tf.x_span;
        let sx = tf.sx(x_val);
        let y_val = tf.y_min + frac * tf.y_span;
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
        escape_html(&new_atlas.axis_x)
    );
    let _ = writeln!(
        svg,
        r##"<text x="18" y="{:.2}" fill="#cbd5e1" font-size="12" font-weight="600" text-anchor="middle" transform="rotate(-90 18 {:.2})">{}</text>"##,
        PAD_T + PLOT_H * 0.5,
        PAD_T + PLOT_H * 0.5,
        escape_html(&new_atlas.axis_y)
    );
    let _ = writeln!(svg, r##"</g>"##);

    let _ = writeln!(
        svg,
        r##"<g id="layer-new-polygons" clip-path="url(#diff-clip)">"##
    );
    for (r_idx, r) in new_atlas.regimes.iter().enumerate() {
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
        let label = format!("v2 R{} · {}", r_idx, r.verdict);
        let _ = writeln!(
            svg,
            r##"<polygon points="{pts_attr}" fill="{fill_c}" stroke="{stroke_c}" stroke-width="1.1" stroke-opacity="0.7"><title>{}</title></polygon>"##,
            escape_html(&label)
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="{stroke_c}" font-size="11" font-weight="700" text-anchor="middle" opacity="0.9">{}</text>"##,
            cx / vn,
            cy / vn,
            escape_html(&label)
        );
    }
    let _ = writeln!(svg, r##"</g>"##);

    let _ = writeln!(
        svg,
        r##"<g id="layer-old-cliffs" clip-path="url(#diff-clip)">"##
    );
    for ce in &old_atlas.cliffs {
        let _ = writeln!(
            svg,
            r##"<line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="#94a3b8" stroke-width="2" stroke-dasharray="6,4"><title>{}</title></line>"##,
            tf.sx(ce.p0f[0]),
            tf.sy(ce.p0f[1]),
            tf.sx(ce.p1f[0]),
            tf.sy(ce.p1f[1]),
            escape_html(&format!(
                "Old cliff: {} <-> {}",
                ce.left_verdict, ce.right_verdict
            ))
        );
    }
    let _ = writeln!(svg, r##"</g>"##);

    let _ = writeln!(
        svg,
        r##"<g id="layer-new-cliffs" clip-path="url(#diff-clip)">"##
    );
    for ce in &new_atlas.cliffs {
        let _ = writeln!(
            svg,
            r##"<line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="#f43f5e" stroke-width="2.5" stroke-linecap="round"><title>{}</title></line>"##,
            tf.sx(ce.p0f[0]),
            tf.sy(ce.p0f[1]),
            tf.sx(ce.p1f[0]),
            tf.sy(ce.p1f[1]),
            escape_html(&format!(
                "New cliff: {} <-> {}",
                ce.left_verdict, ce.right_verdict
            ))
        );
    }
    let _ = writeln!(svg, r##"</g>"##);

    let emit_dot = |svg: &mut String,
                    rec: &RecordInput,
                    old_e: &crate::diff::PointCliffEval,
                    new_e: &crate::diff::PointCliffEval,
                    radius: &str,
                    fill: &str,
                    stroke: &str,
                    stroke_w: &str,
                    opacity: &str| {
        let sx = tf.sx(rec.x.to_f64());
        let sy = tf.sy(rec.y.to_f64());
        let old_d = if old_e.cliff_dist.is_finite() {
            format!("{:.4}", old_e.cliff_dist)
        } else {
            "inf".to_string()
        };
        let new_d = if new_e.cliff_dist.is_finite() {
            format!("{:.4}", new_e.cliff_dist)
        } else {
            "inf".to_string()
        };
        let tip = format!(
            "{} ({}, {}) {} -> {} (old_d={}, new_d={})",
            rec.id, rec.x, rec.y, old_e.verdict, new_e.verdict, old_d, new_d
        );
        let _ = writeln!(
            svg,
            r##"<circle class="diff-dot" cx="{sx:.2}" cy="{sy:.2}" r="{radius}" fill="{fill}" fill-opacity="{opacity}" stroke="{stroke}" stroke-width="{stroke_w}" data-id="{}" data-x="{}" data-y="{}" data-old="{}" data-new="{}" data-old-d="{}" data-new-d="{}" tabindex="0"><title>{}</title></circle>"##,
            escape_html(&rec.id),
            escape_html(&rat_to_string(rec.x)),
            escape_html(&rat_to_string(rec.y)),
            escape_html(&old_e.verdict),
            escape_html(&new_e.verdict),
            escape_html(&old_d),
            escape_html(&new_d),
            escape_html(&tip)
        );
    };

    let _ = writeln!(
        svg,
        r##"<g id="layer-unchanged" clip-path="url(#diff-clip)">"##
    );
    let rem_after_priority = cap.saturating_sub(flipped_dots.len() + fragile_dots.len());
    if rem_after_priority > 0 && !unchanged_dots.is_empty() {
        let stride = (unchanged_dots.len() / rem_after_priority).max(1);
        for (ri, old_e, new_e) in unchanged_dots
            .iter()
            .step_by(stride)
            .take(rem_after_priority)
        {
            emit_dot(
                &mut svg,
                &records[*ri],
                old_e,
                new_e,
                "2.4",
                "#64748b",
                "none",
                "0",
                "0.55",
            );
            plotted_count += 1;
        }
    }
    let _ = writeln!(svg, r##"</g>"##);

    let _ = writeln!(
        svg,
        r##"<g id="layer-newly-fragile" clip-path="url(#diff-clip)">"##
    );
    let frag_budget = cap.saturating_sub(flipped_dots.len().min(cap));
    for (ri, old_e, new_e) in fragile_dots.iter().take(frag_budget) {
        emit_dot(
            &mut svg,
            &records[*ri],
            old_e,
            new_e,
            "4.2",
            "#fbbf24",
            "#0b1120",
            "1.2",
            "0.92",
        );
        plotted_count += 1;
    }
    let _ = writeln!(svg, r##"</g>"##);

    let _ = writeln!(
        svg,
        r##"<g id="layer-flipped" clip-path="url(#diff-clip)">"##
    );
    for (ri, old_e, new_e) in flipped_dots.iter().take(cap) {
        emit_dot(
            &mut svg,
            &records[*ri],
            old_e,
            new_e,
            "4.8",
            "#f43f5e",
            "#f8fafc",
            "1.5",
            "0.96",
        );
        plotted_count += 1;
    }
    let _ = writeln!(svg, r##"</g>"##);
    let _ = writeln!(svg, r##"</svg>"##);

    let mut tm_rows = String::new();
    if report.transition_matrix.is_empty() {
        tm_rows.push_str("<tr><td colspan=\"2\">No transitions</td></tr>");
    } else {
        for (k, v) in &report.transition_matrix {
            let _ = writeln!(
                tm_rows,
                "<tr><td>{}</td><td style=\"text-align:right;font-weight:700\">{}</td></tr>",
                escape_html(k),
                v
            );
        }
    }

    let meta_json = escape_json_for_script(&report.to_json().to_json_string());
    let html = format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>{old_id} -> {new_id} — Blast-Radius Diff</title>
<style>
  :root {{ color-scheme: dark; --bg: #020617; --card: #0f172a; --border: #1e293b; --text: #e2e8f0; --muted: #94a3b8; }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; padding: 20px; background: var(--bg); color: var(--text); font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; line-height: 1.45; }}
  .header {{ display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; gap: 12px; margin-bottom: 16px; }}
  .header h1 {{ margin: 0; font-size: 20px; font-weight: 700; }}
  .subtitle {{ color: var(--muted); font-size: 13px; }}
  .grid {{ display: grid; grid-template-columns: minmax(0, 1fr) 340px; gap: 16px; align-items: start; }}
  @media (max-width: 980px) {{ .grid {{ grid-template-columns: 1fr; }} }}
  .panel {{ background: var(--card); border: 1px solid var(--border); border-radius: 12px; padding: 14px; }}
  #diff-svg {{ width: 100%; height: auto; display: block; border-radius: 8px; }}
  .kpi-row {{ display: grid; grid-template-columns: 1fr 1fr; gap: 8px; margin-bottom: 12px; }}
  .kpi {{ background: #0b1120; border: 1px solid var(--border); border-radius: 8px; padding: 8px 10px; }}
  .kpi-label {{ font-size: 11px; color: var(--muted); text-transform: uppercase; letter-spacing: 0.04em; }}
  .kpi-val {{ font-size: 16px; font-weight: 700; margin-top: 2px; }}
  .section-title {{ font-size: 12px; font-weight: 700; color: var(--muted); text-transform: uppercase; letter-spacing: 0.05em; margin: 14px 0 8px; }}
  table.tm {{ width: 100%; border-collapse: collapse; font-size: 12px; }}
  table.tm td {{ padding: 4px 6px; border-bottom: 1px solid var(--border); }}
  .toggles label {{ display: flex; align-items: center; gap: 8px; font-size: 13px; margin: 5px 0; cursor: pointer; }}
  pre#inspector {{ margin: 0; background: #0b1120; border: 1px solid var(--border); border-radius: 8px; padding: 10px; font-size: 12px; color: #cbd5e1; white-space: pre-wrap; }}
  circle.diff-dot {{ cursor: pointer; }}
</style>
</head>
<body>
<div class="header">
  <h1>Policy Blast-Radius Diff: {old_id} &rarr; {new_id}</h1>
  <div class="subtitle">Total: {n_rec} · Plotted: {plotted} · eps={eps_s}</div>
</div>
<div class="grid">
  <div class="panel">{svg}</div>
  <div class="panel">
    <div class="kpi-row">
      <div class="kpi"><div class="kpi-label">Flipped Verdicts</div><div class="kpi-val" style="color:#fb7185">{flips} ({rate:.2}%)</div></div>
      <div class="kpi"><div class="kpi-label">Newly Near Cliff</div><div class="kpi-val" style="color:#fbbf24">{frag}</div></div>
      <div class="kpi"><div class="kpi-label">Left Cliff-Band</div><div class="kpi-val" style="color:#2dd4bf">{left_b}</div></div>
      <div class="kpi"><div class="kpi-label">Unchanged</div><div class="kpi-val">{unchanged}</div></div>
    </div>
    <div class="section-title">Transition Matrix</div>
    <table class="tm">{tm_rows}</table>
    <div class="section-title">Layers</div>
    <div class="toggles">
      <label><input type="checkbox" data-layer="layer-new-polygons" checked/> v2 Regime Polygons</label>
      <label><input type="checkbox" data-layer="layer-old-cliffs" checked/> Old Cliff Walls (dashed)</label>
      <label><input type="checkbox" data-layer="layer-new-cliffs" checked/> New Cliff Walls (solid)</label>
      <label><input type="checkbox" data-layer="layer-flipped" checked/> Flipped Verdicts (crimson)</label>
      <label><input type="checkbox" data-layer="layer-newly-fragile" checked/> Newly Near Cliff (gold)</label>
      <label><input type="checkbox" data-layer="layer-unchanged" checked/> Unchanged Records (slate)</label>
    </div>
    <div class="section-title">Record Inspector</div>
    <pre id="inspector">Hover or click any record dot to inspect verdict transitions and cliff-distance shift.</pre>
  </div>
</div>
<script type="application/json" id="diff-meta">{meta_json}</script>
<script>
(function() {{
  document.querySelectorAll('input[data-layer]').forEach(function(cb) {{
    cb.addEventListener('change', function() {{
      var el = document.getElementById(cb.getAttribute('data-layer'));
      if (el) el.style.display = cb.checked ? '' : 'none';
    }});
  }});
  var insp = document.getElementById('inspector');
  document.querySelectorAll('circle.diff-dot').forEach(function(dot) {{
    var show = function() {{
      insp.textContent =
        'id: ' + dot.getAttribute('data-id') + '\n' +
        'x: ' + dot.getAttribute('data-x') + ', y: ' + dot.getAttribute('data-y') + '\n' +
        'verdict: ' + dot.getAttribute('data-old') + ' -> ' + dot.getAttribute('data-new') + '\n' +
        'cliff_dist: ' + dot.getAttribute('data-old-d') + ' -> ' + dot.getAttribute('data-new-d');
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
        old_id = escape_html(&old_atlas.graph_id),
        new_id = escape_html(&new_atlas.graph_id),
        n_rec = report.n_records,
        plotted = plotted_count,
        eps_s = escape_html(&rat_to_string(eps)),
        svg = svg,
        flips = report.flipped_count,
        rate = report.flip_rate * 100.0,
        frag = report.newly_near_cliff_count,
        left_b = report.left_cliff_band_count,
        unchanged = report.unchanged_count,
        tm_rows = tm_rows,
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

    #[test]
    fn diff_html_renders_layers_and_escapes_xss() {
        let p2 = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures")
            .join("tiered-slo-v2-atlas2d.json");
        let v1 = load_tiered_atlas();
        let v2 =
            crate::atlas::Atlas2D::from_json_str(&std::fs::read_to_string(p2).unwrap()).unwrap();
        let records = vec![
            RecordInput {
                id: "<img src=x onerror=alert(1)>".to_string(),
                x: Rat::from_int(87),
                y: Rat::from_int(10),
                tags: vec![],
            },
            RecordInput {
                id: "frag".to_string(),
                x: Rat::from_int(81),
                y: Rat::from_int(10),
                tags: vec![],
            },
        ];
        let html = export_diff_html(&v1, &v2, &records, Rat::from_int(5), 500).unwrap();
        assert!(html.contains("<svg id=\"diff-svg\""));
        for layer in [
            "layer-new-polygons",
            "layer-old-cliffs",
            "layer-new-cliffs",
            "layer-flipped",
            "layer-newly-fragile",
            "layer-unchanged",
        ] {
            assert!(html.contains(layer));
        }
        assert!(!html.contains("<img src=x"));
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
        let stripped = html.replace("xmlns=\"http://www.w3.org/2000/svg\"", "");
        assert!(!stripped.contains("http://") && !stripped.contains("https://"));
    }
}

/// Renders a standalone zero-dependency offline HTML+SVG conditional 3D `z`-slider explorer.
pub fn export_cond3d_html(
    spec: &Cond3DSpec,
    records: &[Record3DInput],
    n_steps: usize,
) -> Result<String, LookupError> {
    let bps = spec.critical_z_breakpoints()?;
    let target_steps = n_steps.clamp(3, 48);
    let tf = PlotTransform {
        x_min: spec.min_x.to_f64(),
        x_span: (spec.max_x.to_f64() - spec.min_x.to_f64()).abs().max(1e-12),
        y_min: spec.min_y.to_f64(),
        y_span: (spec.max_y.to_f64() - spec.min_y.to_f64()).abs().max(1e-12),
    };

    // Build ordered z stops combining critical breakpoints + slab midpoints + uniform stops.
    let mut stop_map: BTreeMap<(i128, i128), (Rat, bool)> = BTreeMap::new();
    fn push_stop(map: &mut BTreeMap<(i128, i128), (Rat, bool)>, r: Rat, is_crit: bool) {
        map.entry((r.num, r.den))
            .and_modify(|e| {
                if is_crit {
                    e.1 = true;
                }
            })
            .or_insert((r, is_crit));
    }
    for &b in &bps {
        push_stop(&mut stop_map, b, true);
    }
    let span_z = spec.max_z.checked_sub(spec.min_z)?;
    if stop_map.len() < target_steps {
        for s in 0..target_steps {
            let frac = Rat::new(s as i128, (target_steps - 1) as i128)?;
            let zv = spec.min_z.checked_add(span_z.checked_mul(frac)?)?;
            push_stop(&mut stop_map, zv, false);
        }
    }
    let mut stops: Vec<(Rat, bool)> = stop_map.into_values().collect();
    stops.sort_by_key(|a| a.0);
    if stops.len() > 48 {
        let mut kept: Vec<(Rat, bool)> = stops.iter().copied().filter(|(_, c)| *c).collect();
        if kept.len() > 48 {
            kept.truncate(48);
        }
        stops = kept;
    }

    let mut verdict_colors: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    for v in std::iter::once(spec.default_verdict.as_str())
        .chain(spec.rules.iter().map(|r| r.verdict.as_str()))
    {
        let palette = match v {
            "healthy" | "allow" | "clear" => ("#10b981", "rgba(16, 185, 129, 0.24)"),
            "throttle" | "review" | "warn" => ("#f59e0b", "rgba(245, 158, 11, 0.24)"),
            "escalate" | "alert" => ("#3b82f6", "rgba(59, 130, 246, 0.24)"),
            "shed" | "block" | "deny" | "crit" => ("#ef4444", "rgba(239, 68, 68, 0.28)"),
            _ => {
                let ci = verdict_colors.len() % VERDICT_PALETTE.len();
                VERDICT_PALETTE[ci]
            }
        };
        verdict_colors.entry(v.to_string()).or_insert(palette);
    }

    let mut j_slices = Vec::with_capacity(stops.len());
    for (z_val, is_crit) in &stops {
        let slice = spec.slice_at_z(*z_val)?;
        let slab = spec
            .z_slab_for(&bps, *z_val)
            .unwrap_or((0, spec.min_z, spec.max_z));
        let mut sm = BTreeMap::new();
        sm.insert("z_str".to_string(), JsonValue::Str(rat_to_string(*z_val)));
        sm.insert(
            "z_f".to_string(),
            JsonValue::RawFloat(format!("{:.6}", z_val.to_f64())),
        );
        sm.insert("is_critical".to_string(), JsonValue::Bool(*is_crit));
        sm.insert("slab_idx".to_string(), JsonValue::Int(slab.0 as i128));
        sm.insert(
            "slab_min".to_string(),
            JsonValue::Str(rat_to_string(slab.1)),
        );
        sm.insert(
            "slab_max".to_string(),
            JsonValue::Str(rat_to_string(slab.2)),
        );

        let mut j_polys = Vec::with_capacity(slice.regimes.len());
        for r in &slice.regimes {
            let mut pm = BTreeMap::new();
            pm.insert("verdict".to_string(), JsonValue::Str(r.verdict.clone()));
            let pts: String = r
                .vertices
                .iter()
                .map(|v| format!("{:.2},{:.2}", tf.sx(v[0].to_f64()), tf.sy(v[1].to_f64())))
                .collect::<Vec<_>>()
                .join(" ");
            pm.insert("points".to_string(), JsonValue::Str(pts));
            j_polys.push(JsonValue::Object(pm));
        }
        sm.insert("polygons".to_string(), JsonValue::Array(j_polys));

        let mut j_cliffs = Vec::with_capacity(slice.cliffs.len());
        for c in &slice.cliffs {
            let mut cm = BTreeMap::new();
            cm.insert(
                "x1".to_string(),
                JsonValue::RawFloat(format!("{:.2}", tf.sx(c.p0f[0]))),
            );
            cm.insert(
                "y1".to_string(),
                JsonValue::RawFloat(format!("{:.2}", tf.sy(c.p0f[1]))),
            );
            cm.insert(
                "x2".to_string(),
                JsonValue::RawFloat(format!("{:.2}", tf.sx(c.p1f[0]))),
            );
            cm.insert(
                "y2".to_string(),
                JsonValue::RawFloat(format!("{:.2}", tf.sy(c.p1f[1]))),
            );
            cm.insert(
                "label".to_string(),
                JsonValue::Str(format!("{} / {}", c.left_verdict, c.right_verdict)),
            );
            j_cliffs.push(JsonValue::Object(cm));
        }
        sm.insert("cliffs".to_string(), JsonValue::Array(j_cliffs));
        j_slices.push(JsonValue::Object(sm));
    }

    let mut j_records = Vec::new();
    for rec in records {
        let Some((_, verdict)) = spec.eval_point_exact(rec.x, rec.y, rec.z) else {
            continue;
        };
        let mut rm = BTreeMap::new();
        rm.insert("id".to_string(), JsonValue::Str(rec.id.clone()));
        rm.insert("x_str".to_string(), JsonValue::Str(rat_to_string(rec.x)));
        rm.insert("y_str".to_string(), JsonValue::Str(rat_to_string(rec.y)));
        rm.insert("z_str".to_string(), JsonValue::Str(rat_to_string(rec.z)));
        rm.insert(
            "z_f".to_string(),
            JsonValue::RawFloat(format!("{:.6}", rec.z.to_f64())),
        );
        rm.insert(
            "sx".to_string(),
            JsonValue::RawFloat(format!("{:.2}", tf.sx(rec.x.to_f64()))),
        );
        rm.insert(
            "sy".to_string(),
            JsonValue::RawFloat(format!("{:.2}", tf.sy(rec.y.to_f64()))),
        );
        rm.insert("verdict".to_string(), JsonValue::Str(verdict.to_string()));
        j_records.push(JsonValue::Object(rm));
    }

    let mut j_colors = BTreeMap::new();
    for (v, (stroke, fill)) in &verdict_colors {
        let mut cobj = BTreeMap::new();
        cobj.insert("stroke".to_string(), JsonValue::Str((*stroke).to_string()));
        cobj.insert("fill".to_string(), JsonValue::Str((*fill).to_string()));
        j_colors.insert(v.clone(), JsonValue::Object(cobj));
    }

    let mut payload = BTreeMap::new();
    payload.insert(
        "graph_id".to_string(),
        JsonValue::Str(spec.graph_id.clone()),
    );
    payload.insert("axis_x".to_string(), JsonValue::Str(spec.axis_x.clone()));
    payload.insert("axis_y".to_string(), JsonValue::Str(spec.axis_y.clone()));
    payload.insert("axis_z".to_string(), JsonValue::Str(spec.axis_z.clone()));
    payload.insert(
        "z_min_f".to_string(),
        JsonValue::RawFloat(format!("{:.6}", spec.min_z.to_f64())),
    );
    payload.insert(
        "z_max_f".to_string(),
        JsonValue::RawFloat(format!("{:.6}", spec.max_z.to_f64())),
    );
    payload.insert("colors".to_string(), JsonValue::Object(j_colors));
    payload.insert("slices".to_string(), JsonValue::Array(j_slices));
    payload.insert("records".to_string(), JsonValue::Array(j_records));
    let safe_json = escape_json_for_script(&JsonValue::Object(payload).to_json_string());

    let mut grid_svg = String::new();
    for ti in 0..=5usize {
        let frac = (ti as f64) / 5.0;
        let xv = tf.x_min + frac * tf.x_span;
        let yv = tf.y_min + frac * tf.y_span;
        let sx = tf.sx(xv);
        let sy = tf.sy(yv);
        let _ = writeln!(
            grid_svg,
            r##"<line x1="{sx:.2}" y1="{PAD_T:.2}" x2="{sx:.2}" y2="{:.2}" stroke="#1e293b" stroke-width="1"/>"##,
            PAD_T + PLOT_H
        );
        let _ = writeln!(
            grid_svg,
            r##"<line x1="{PAD_L:.2}" y1="{sy:.2}" x2="{:.2}" y2="{sy:.2}" stroke="#1e293b" stroke-width="1"/>"##,
            PAD_L + PLOT_W
        );
        let _ = writeln!(
            grid_svg,
            r##"<text x="{sx:.2}" y="{:.2}" text-anchor="middle" fill="#94a3b8" font-size="11">{xv:.0}</text>"##,
            PAD_T + PLOT_H + 18.0
        );
        let _ = writeln!(
            grid_svg,
            r##"<text x="{:.2}" y="{:.2}" text-anchor="end" fill="#94a3b8" font-size="11">{yv:.0}</text>"##,
            PAD_L - 8.0,
            sy + 4.0
        );
    }

    let mut legend_html = String::new();
    for (v, (stroke, fill)) in &verdict_colors {
        let _ = write!(
            legend_html,
            r##"<span class="legend-chip"><span class="swatch" style="background:{};border-color:{}"></span>{}</span>"##,
            fill,
            stroke,
            escape_html(v)
        );
    }

    let max_idx = stops.len().saturating_sub(1);
    let init_idx = max_idx / 2;
    let max_dz_default = ((spec.max_z.to_f64() - spec.min_z.to_f64()).abs() * 0.2)
        .max(1.0)
        .round() as i64;

    Ok(format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>{title} — Conditional 3D Slice Workbench</title>
<style>
  body {{ margin: 0; padding: 20px; background: #020617; color: #e2e8f0; font-family: ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }}
  .wrap {{ max-width: 1180px; margin: 0 auto; display: grid; grid-template-columns: 1fr 340px; gap: 18px; }}
  .header {{ grid-column: 1 / -1; background: #0f172a; border: 1px solid #1e293b; border-radius: 12px; padding: 16px 20px; }}
  h1 {{ margin: 0 0 6px 0; font-size: 20px; }}
  .sub {{ color: #94a3b8; font-size: 13px; }}
  .controls {{ margin-top: 14px; display: flex; flex-wrap: wrap; align-items: center; gap: 12px; }}
  input[type=range] {{ flex: 1; min-width: 240px; accent-color: #38bdf8; }}
  button {{ background: #1e293b; color: #e2e8f0; border: 1px solid #334155; border-radius: 8px; padding: 6px 12px; cursor: pointer; font-size: 12px; }}
  button.active {{ background: #0284c7; border-color: #38bdf8; color: #fff; }}
  .pills {{ margin-top: 10px; display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }}
  .panel {{ background: #0f172a; border: 1px solid #1e293b; border-radius: 12px; padding: 14px; }}
  .card {{ background: #020617; border: 1px solid #1e293b; border-radius: 8px; padding: 10px 12px; margin-bottom: 12px; font-size: 13px; }}
  .legend-chip {{ display: inline-flex; align-items: center; gap: 6px; margin-right: 10px; font-size: 12px; }}
  .swatch {{ width: 12px; height: 12px; border: 2px solid; border-radius: 3px; display: inline-block; }}
  svg {{ width: 100%; height: auto; display: block; border-radius: 8px; }}
  .mono {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; color: #38bdf8; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="header">
    <h1>Conditional 3D Slice Explorer — {title}</h1>
    <div class="sub" id="summary-line"></div>
    <div class="controls">
      <button id="play-btn" type="button">Play</button>
      <label class="mono">{az}: <span id="z-readout"></span></label>
      <input id="z-slider" type="range" min="0" max="{max_idx}" value="{init_idx}"/>
      <label class="mono">±d{az}: <input id="dz-input" type="number" min="0" step="1" value="{max_dz_default}" style="width:64px;background:#020617;color:#e2e8f0;border:1px solid #334155;border-radius:6px;padding:4px 6px;"/></label>
    </div>
    <div class="pills" id="crit-pills"><span class="sub">Critical {az} breakpoints:</span></div>
  </div>
  <div class="panel">
    <svg id="cond3d-svg" viewBox="0 0 {SVG_W:.0} {SVG_H:.0}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="Conditional 3D 2D cross-section">
      <defs><clipPath id="c3d-clip"><rect x="72" y="36" width="756" height="566"/></clipPath></defs>
      <rect x="0" y="0" width="860" height="660" rx="12" fill="#0b1120"/>
      <rect x="72" y="36" width="756" height="566" fill="#0f172a" stroke="#334155" stroke-width="1"/>
      <g id="layer-grid">{grid_svg}</g>
      <g id="layer-polygons" clip-path="url(#c3d-clip)"></g>
      <g id="layer-cliffs" clip-path="url(#c3d-clip)"></g>
      <g id="layer-records" clip-path="url(#c3d-clip)"></g>
      <text x="450" y="646" text-anchor="middle" fill="#cbd5e1" font-size="13">{ax}</text>
      <text x="20" y="319" text-anchor="middle" fill="#cbd5e1" font-size="13" transform="rotate(-90 20 319)">{ay}</text>
    </svg>
  </div>
  <div class="panel">
    <div class="card"><strong>Verdicts</strong><div style="margin-top:8px">{legend_html}</div></div>
    <div class="card"><strong>Active Slab</strong><div id="slab-info" style="margin-top:6px" class="mono"></div></div>
    <div class="card"><strong>Selected Record</strong><div id="rec-info" style="margin-top:6px;color:#cbd5e1">Click any nearby dot on the map to inspect exact coordinates and distance to this {az} slice.</div></div>
  </div>
</div>
<script type="application/json" id="cond3d-data">{safe_json}</script>
<script>
(function() {{
  const data = JSON.parse(document.getElementById("cond3d-data").textContent);
  const NS = document.getElementById("cond3d-svg").namespaceURI;
  const slider = document.getElementById("z-slider");
  const dzInput = document.getElementById("dz-input");
  const playBtn = document.getElementById("play-btn");
  const zReadout = document.getElementById("z-readout");
  const summary = document.getElementById("summary-line");
  const slabInfo = document.getElementById("slab-info");
  const recInfo = document.getElementById("rec-info");
  const polyLayer = document.getElementById("layer-polygons");
  const cliffLayer = document.getElementById("layer-cliffs");
  const recLayer = document.getElementById("layer-records");
  const pillsWrap = document.getElementById("crit-pills");

  const critButtons = [];
  data.slices.forEach((s, idx) => {{
    if (s.is_critical) {{
      const btn = document.createElement("button");
      btn.type = "button";
      btn.textContent = s.z_str;
      btn.addEventListener("click", () => {{ slider.value = String(idx); render(idx); }});
      critButtons.push({{ idx, btn }});
      pillsWrap.appendChild(btn);
    }}
  }});

  function clearNode(n) {{ while (n.firstChild) n.removeChild(n.firstChild); }}

  function render(idx) {{
    const s = data.slices[idx];
    if (!s) return;
    zReadout.textContent = s.z_str;
    summary.textContent = "At " + data.axis_z + " = " + s.z_str + ", showing how " + data.axis_x + " and " + data.axis_y + " divide into exact convex regimes.";
    slabInfo.textContent = "slab #" + s.slab_idx + ": [" + s.slab_min + ", " + s.slab_max + "]" + (s.is_critical ? " (critical breakpoint)" : "");
    critButtons.forEach((c) => c.btn.classList.toggle("active", c.idx === idx));

    clearNode(polyLayer);
    s.polygons.forEach((p) => {{
      const col = data.colors[p.verdict] || {{ stroke: "#94a3b8", fill: "rgba(148,163,184,0.2)" }};
      const el = document.createElementNS(NS, "polygon");
      el.setAttribute("points", p.points);
      el.setAttribute("fill", col.fill);
      el.setAttribute("stroke", col.stroke);
      el.setAttribute("stroke-width", "1.2");
      polyLayer.appendChild(el);
    }});

    clearNode(cliffLayer);
    s.cliffs.forEach((c) => {{
      const line = document.createElementNS(NS, "line");
      line.setAttribute("x1", c.x1);
      line.setAttribute("y1", c.y1);
      line.setAttribute("x2", c.x2);
      line.setAttribute("y2", c.y2);
      line.setAttribute("stroke", "#f8fafc");
      line.setAttribute("stroke-width", "2.2");
      line.setAttribute("stroke-dasharray", "5 4");
      cliffLayer.appendChild(line);
    }});

    clearNode(recLayer);
    const dz = Math.max(0, Number(dzInput.value) || 0);
    data.records.forEach((r) => {{
      const diff = Math.abs(r.z_f - s.z_f);
      if (diff > dz) return;
      const col = (data.colors[r.verdict] || {{ stroke: "#e2e8f0" }}).stroke;
      const c = document.createElementNS(NS, "circle");
      c.setAttribute("cx", r.sx);
      c.setAttribute("cy", r.sy);
      c.setAttribute("r", diff < 1e-6 ? "6" : "4.5");
      c.setAttribute("fill", col);
      c.setAttribute("stroke", "#020617");
      c.setAttribute("stroke-width", "1.4");
      c.setAttribute("opacity", (1 - (dz > 0 ? (diff / dz) * 0.65 : 0)).toFixed(2));
      c.style.cursor = "pointer";
      c.addEventListener("click", () => {{
        recInfo.textContent = r.id + " (" + r.verdict + ") — " + data.axis_x + "=" + r.x_str + ", " + data.axis_y + "=" + r.y_str + ", " + data.axis_z + "=" + r.z_str + " (|dz|=" + diff.toFixed(2) + ")";
      }});
      recLayer.appendChild(c);
    }});
  }}

  slider.addEventListener("input", () => render(Number(slider.value)));
  dzInput.addEventListener("input", () => render(Number(slider.value)));

  let timer = null;
  playBtn.addEventListener("click", () => {{
    if (timer) {{
      clearInterval(timer);
      timer = null;
      playBtn.textContent = "Play";
      return;
    }}
    playBtn.textContent = "Pause";
    timer = setInterval(() => {{
      const next = (Number(slider.value) + 1) % data.slices.length;
      slider.value = String(next);
      render(next);
    }}, 450);
  }});

  render(Number(slider.value));
}})();
</script>
</body>
</html>
"##,
        title = escape_html(&spec.graph_id),
        ax = escape_html(&spec.axis_x),
        ay = escape_html(&spec.axis_y),
        az = escape_html(&spec.axis_z),
    ))
}

#[cfg(test)]
mod cond3d_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn cond3d_html_renders_slider_and_escapes_xss() {
        let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        p.pop();
        p.pop();
        p.push("fixtures");
        p.push("fleet-3d-policy.json");
        let mut spec = Cond3DSpec::from_json_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        spec.graph_id = "<script>alert(1)</script>".to_string();
        let records = vec![Record3DInput {
            id: "<img src=x>".to_string(),
            x: Rat::from_int(20),
            y: Rat::from_int(20),
            z: Rat::from_int(45),
            tags: vec![],
        }];
        let html = export_cond3d_html(&spec, &records, 11).unwrap();
        assert!(html.contains(r#"<input id="z-slider" type="range""#));
        assert!(html.contains(r#"id="cond3d-svg""#));
        assert!(html.contains(r#"id="cond3d-data""#));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(!html.contains("<img src=x>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        let stripped = html.replace("xmlns=\"http://www.w3.org/2000/svg\"", "");
        assert!(!stripped.contains("http://") && !stripped.contains("https://"));
    }
}
