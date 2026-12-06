//! Deterministic, self-contained SVG Gantt timeline export.
//!
//! Renders one lane per resource (the drum first, then downstream resources in
//! name order) over the site's local wall clock. Each lane shows the shift
//! windows, downtime blocks, changeover setup segments (with post-shift
//! spillover distinguished), and product run bars. The chart is a pure string
//! projection of the schedule output: no dependency, no external reference, and
//! the same input always produces byte-identical SVG.
//!
//! Bars are positioned by real UTC instants (so elapsed time is exact across a
//! daylight-saving transition) and labelled in the site zone. A run or setup
//! that tails past the resource's final shift end is drawn with a lighter,
//! dashed segment so spillover is never mistaken for in-shift work.

use std::collections::BTreeSet;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;

use crate::model::ResolvedDowntime;
use crate::schedule::{ResourceTimeline, ScheduleOutput};

/// Deterministic product palette; colors cycle in first-appearance order.
const PALETTE: [&str; 8] = [
    "#2563eb", "#16a34a", "#9333ea", "#dc2626", "#0891b2", "#ca8a04", "#db2777", "#475569",
];
const SETUP_FILL: &str = "#f59e0b";
const SPILLOVER_FILL: &str = "#fcd34d";
const DOWNTIME_FILL: &str = "#ef4444";
const SHIFT_FILL: &str = "#eef2f7";
const GRID_STROKE: &str = "#cbd5e1";

const LEFT: f64 = 130.0;
const PLOT_WIDTH: f64 = 960.0;
const RIGHT: f64 = 30.0;
const LANE_HEIGHT: f64 = 46.0;
const BAR_HEIGHT: f64 = 30.0;
const BOTTOM: f64 = 56.0;

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 §2.2 forbids C0 controls other than TAB/LF/CR and U+FFFE/U+FFFF.
            '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{FFFE}'
            | '\u{FFFF}' => out.push('\u{FFFD}'),
            _ => out.push(c),
        }
    }
    out
}

fn local(zone: &Tz, t: DateTime<Utc>, fmt: &str) -> String {
    zone.from_utc_datetime(&t.naive_utc())
        .format(fmt)
        .to_string()
}

/// Render the schedule as a standalone SVG document.
pub fn svg(output: &ScheduleOutput, downtime: &[ResolvedDowntime]) -> String {
    let zone: Tz = output.zone.parse().unwrap_or(chrono_tz::UTC);

    // Lanes: drum first, then downstream (already in resource-name order).
    let mut lanes: Vec<&ResourceTimeline> = Vec::with_capacity(1 + output.downstream.len());
    lanes.push(&output.drum);
    for t in &output.downstream {
        lanes.push(t);
    }

    // Products in first-appearance order for a stable color legend.
    let mut products: Vec<String> = Vec::new();
    for lane in &lanes {
        for op in &lane.operations {
            if !products.iter().any(|p| p == &op.product) {
                products.push(op.product.clone());
            }
        }
    }
    let color_of = |name: &str| -> &'static str {
        let idx = products.iter().position(|p| p == name).unwrap_or(0);
        PALETTE[idx % PALETTE.len()]
    };

    // Time span across shifts and every run/setup segment (including tails).
    let mut t_min: Option<DateTime<Utc>> = None;
    let mut t_max: Option<DateTime<Utc>> = None;
    let mut observe = |t: DateTime<Utc>| {
        t_min = Some(match t_min {
            Some(m) if m <= t => m,
            _ => t,
        });
        t_max = Some(match t_max {
            Some(m) if m >= t => m,
            _ => t,
        });
    };
    for s in &output.shifts {
        observe(s.start);
        observe(s.end);
    }
    for lane in &lanes {
        for op in &lane.operations {
            for seg in &op.segments {
                observe(seg.start);
                observe(seg.end);
            }
        }
        for st in &lane.setups {
            for seg in &st.segments {
                observe(seg.start);
                observe(seg.end);
            }
        }
    }
    let t_min = t_min.unwrap_or_else(Utc::now);
    let t_max = t_max.unwrap_or(t_min);
    let span = (t_max - t_min).num_seconds().max(1) as f64;
    let x =
        |t: DateTime<Utc>| -> f64 { LEFT + (t - t_min).num_seconds() as f64 / span * PLOT_WIDTH };

    // Legend layout: product swatches wrap into rows; a fixed row explains
    // setup, spillover, downtime, and shift.
    let per_row = std::cmp::max(1, (PLOT_WIDTH / 130.0) as usize);
    let product_rows = products.len().div_ceil(per_row);
    let product_legend_y = 50.0;
    let fixed_legend_y = product_legend_y + product_rows as f64 * 18.0 + 6.0;
    let top = fixed_legend_y + 26.0;

    let lanes_height = lanes.len() as f64 * LANE_HEIGHT;
    let width = LEFT + PLOT_WIDTH + RIGHT;
    let height = top + lanes_height + BOTTOM;
    let multi_day = output.production_dates.len() > 1;

    let mut s = String::new();
    s.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.0}\" height=\"{:.0}\" viewBox=\"0 0 {:.0} {:.0}\" font-family=\"Helvetica, Arial, sans-serif\">\n",
        width, height, width, height
    ));
    s.push_str(&format!(
        "<rect x=\"0\" y=\"0\" width=\"{:.0}\" height=\"{:.0}\" fill=\"#ffffff\"/>\n",
        width, height
    ));
    s.push_str(&format!(
        "<text x=\"{:.0}\" y=\"26\" font-size=\"16\" font-weight=\"bold\" fill=\"#0f172a\">Bobbin Works — {} ({})</text>\n",
        LEFT, escape(&output.site), escape(&output.zone)
    ));

    // Product legend.
    for (i, p) in products.iter().enumerate() {
        let row = i / per_row;
        let col = i % per_row;
        let lx = LEFT + col as f64 * 130.0;
        let ly = product_legend_y + row as f64 * 18.0;
        s.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"12\" height=\"12\" fill=\"{}\"/>\n",
            lx,
            ly - 10.0,
            color_of(p)
        ));
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"12\" fill=\"#334155\">{}</text>\n",
            lx + 16.0,
            ly,
            escape(p)
        ));
    }
    // Fixed legend: setup, setup spillover, downtime, shift.
    let fixed = [
        (SETUP_FILL, "setup", false),
        (SPILLOVER_FILL, "setup spillover", true),
        (DOWNTIME_FILL, "downtime", false),
        (SHIFT_FILL, "shift", false),
    ];
    let mut fx = LEFT;
    for (fill, label, dashed) in fixed {
        let dash = if dashed {
            " stroke=\"#b45309\" stroke-width=\"1\" stroke-dasharray=\"3,2\""
        } else {
            ""
        };
        s.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"12\" height=\"12\" fill=\"{}\"{}/>\n",
            fx,
            fixed_legend_y - 10.0,
            fill,
            dash
        ));
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"12\" fill=\"#334155\">{}</text>\n",
            fx + 16.0,
            fixed_legend_y,
            label
        ));
        fx += 16.0 + (label.len() as f64) * 7.0 + 24.0;
    }

    // Vertical gridlines and local-time labels at every shift boundary.
    let mut boundaries: Vec<DateTime<Utc>> = Vec::new();
    for sh in &output.shifts {
        boundaries.push(sh.start);
        boundaries.push(sh.end);
    }
    boundaries.sort();
    boundaries.dedup();
    let plot_bottom = top + lanes_height;
    for t in &boundaries {
        let gx = x(*t);
        s.push_str(&format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{}\" stroke-width=\"1\"/>\n",
            gx, top, gx, plot_bottom, GRID_STROKE
        ));
        let label = if multi_day {
            local(&zone, *t, "%m-%d %H:%M")
        } else {
            local(&zone, *t, "%H:%M")
        };
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" fill=\"#64748b\" text-anchor=\"middle\">{}</text>\n",
            gx,
            plot_bottom + 18.0,
            escape(&label)
        ));
    }

    // Lanes.
    for (i, lane) in lanes.iter().enumerate() {
        let y_top = top + i as f64 * LANE_HEIGHT;
        let bar_y = y_top + (LANE_HEIGHT - BAR_HEIGHT) / 2.0;
        // Lane separator.
        s.push_str(&format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n",
            LEFT, y_top, LEFT + PLOT_WIDTH, y_top
        ));
        // Resource label.
        s.push_str(&format!(
            "<text x=\"10\" y=\"{:.1}\" font-size=\"13\" font-weight=\"bold\" fill=\"#0f172a\">{}</text>\n",
            y_top + LANE_HEIGHT / 2.0 + 4.0,
            escape(&lane.resource)
        ));
        // Shift windows for this resource.
        for sh in &output.shifts {
            if sh.resources.iter().any(|r| r == &lane.resource) {
                let sx = x(sh.start);
                let ex = x(sh.end);
                s.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\"/>\n",
                    sx,
                    y_top + 2.0,
                    (ex - sx).max(0.0),
                    LANE_HEIGHT - 4.0,
                    SHIFT_FILL
                ));
            }
        }
        // Downtime blocks for this resource.
        for d in downtime {
            if d.resource == lane.resource {
                let sx = x(d.interval.start);
                let ex = x(d.interval.end);
                s.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\" fill-opacity=\"0.55\"/>\n",
                    sx,
                    bar_y,
                    (ex - sx).max(0.0),
                    BAR_HEIGHT,
                    DOWNTIME_FILL
                ));
            }
        }
        // Setup segments; the tail (last segment when tail) is spillover.
        for st in &lane.setups {
            let n = st.segments.len();
            for (k, seg) in st.segments.iter().enumerate() {
                let spillover = st.tail && k + 1 == n;
                let fill = if spillover {
                    SPILLOVER_FILL
                } else {
                    SETUP_FILL
                };
                let dash = if spillover {
                    " stroke=\"#b45309\" stroke-width=\"1\" stroke-dasharray=\"3,2\""
                } else {
                    ""
                };
                let sx = x(seg.start);
                let ex = x(seg.end);
                s.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\"{}/>\n",
                    sx,
                    bar_y,
                    (ex - sx).max(0.5),
                    BAR_HEIGHT,
                    fill,
                    dash
                ));
            }
        }
        // Run bars; the tail (last segment when tail) is spillover.
        for op in &lane.operations {
            let fill = color_of(&op.product);
            let n = op.segments.len();
            for (k, seg) in op.segments.iter().enumerate() {
                let spillover = op.tail && k + 1 == n;
                let extra = if spillover {
                    " fill-opacity=\"0.45\" stroke=\"#0f172a\" stroke-width=\"1\" stroke-dasharray=\"3,2\""
                } else {
                    ""
                };
                let sx = x(seg.start);
                let ex = x(seg.end);
                s.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\"{}/>\n",
                    sx,
                    bar_y,
                    (ex - sx).max(0.5),
                    BAR_HEIGHT,
                    fill,
                    extra
                ));
            }
        }
    }

    // Plot border and axis baseline.
    s.push_str(&format!(
        "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"none\" stroke=\"#94a3b8\" stroke-width=\"1\"/>\n",
        LEFT, top, PLOT_WIDTH, lanes_height
    ));
    s.push_str(&format!(
        "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" fill=\"#64748b\">local time ({})</text>\n",
        LEFT,
        height - 12.0,
        escape(&output.zone)
    ));
    s.push_str("</svg>\n");
    s
}

/// The set of resource lanes rendered, for tests and diagnostics.
pub fn lane_resources(output: &ScheduleOutput) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    set.insert(output.drum.resource.clone());
    for t in &output.downstream {
        set.insert(t.resource.clone());
    }
    set
}
