//! Human- and machine-readable reports.

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;

use crate::schedule::ScheduleOutput;

fn zone_of(output: &ScheduleOutput) -> Tz {
    output.zone.parse().unwrap_or(chrono_tz::UTC)
}

/// Local wall clock in the site zone.
pub fn local(zone: &Tz, t: DateTime<Utc>) -> String {
    zone.from_utc_datetime(&t.naive_utc())
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

/// Local time-of-day in the site zone.
pub fn local_time(zone: &Tz, t: DateTime<Utc>) -> String {
    zone.from_utc_datetime(&t.naive_utc())
        .format("%H:%M")
        .to_string()
}

fn pct(x: Option<f64>) -> String {
    match x {
        None => "n/a".to_string(),
        Some(v) => format!("{:.1}%", v * 100.0),
    }
}

/// Render a human-readable report.
pub fn human(output: &ScheduleOutput) -> String {
    let zone = zone_of(output);
    let mut s = String::new();
    s.push_str("Bobbin Works schedule\n");
    s.push_str(&format!("Site: {} ({})\n", output.site, output.zone));
    s.push_str(&format!(
        "Horizon: {}\n",
        output
            .production_dates
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    s.push_str(&format!("Recurring: {}\n\n", output.recurring));

    s.push_str("Shifts\n");
    for sh in &output.shifts {
        let dst = if sh.crosses_dst {
            format!(
                " (DST: {} nominal -> {} real)",
                sh.nominal_minutes, sh.actual_minutes
            )
        } else {
            String::new()
        };
        s.push_str(&format!(
            "  {}  {}  {}-{}{}\n",
            sh.production_date,
            sh.pattern,
            local_time(&zone, sh.start),
            local_time(&zone, sh.end),
            dst
        ));
    }
    s.push('\n');

    s.push_str("Available time\n");
    for r in &output.capacity {
        s.push_str(&format!(
            "  {:12} {:>5} min\n",
            r.resource, r.available_minutes
        ));
    }
    s.push('\n');

    s.push_str("Load (demand)\n");
    for r in &output.capacity {
        s.push_str(&format!(
            "  {:12} {:>5} min\n",
            r.resource, r.demand_minutes
        ));
    }
    s.push('\n');

    s.push_str("Utilization (demand / available | actual / available)\n");
    for r in &output.capacity {
        let mark = if r.is_bottleneck {
            "  <-- bottleneck"
        } else {
            ""
        };
        s.push_str(&format!(
            "  {:12} {:>7}  |  {:>7}{}\n",
            r.resource,
            pct(r.demand_utilization),
            pct(r.actual_utilization),
            mark
        ));
    }
    s.push('\n');

    match &output.bottleneck {
        Some(b) => {
            s.push_str(&format!("Bottleneck: {}\n", b));
            s.push_str(&format!("Shortfall: {} min\n\n", output.shortfall_minutes));
        }
        None => {
            s.push_str("Bottleneck: none (protective capacity; market demand constrains)\n\n");
        }
    }

    s.push_str(&format!("Drum schedule ({})\n", output.drum.resource));
    // Summarize per product with pauses between operations.
    let mut i = 0;
    let ops = &output.drum.operations;
    while i < ops.len() {
        let product = ops[i].product.clone();
        let mut j = i;
        while j < ops.len() && ops[j].product == product {
            j += 1;
        }
        let group = &ops[i..j];
        let first = group[0].start;
        let last = group[group.len() - 1].end;
        // Pauses are the gaps between consecutive segments, so a stop that
        // splits one operation is displayed exactly like a stop between two.
        let mut pauses = Vec::new();
        let mut prev_end: Option<DateTime<Utc>> = None;
        for op in group {
            for seg in &op.segments {
                if let Some(pe) = prev_end {
                    if pe < seg.start {
                        pauses.push((pe, seg.start));
                    }
                }
                prev_end = Some(seg.end);
            }
        }
        let pause_str = if pauses.is_empty() {
            String::new()
        } else {
            format!(
                "  (pause {})",
                pauses
                    .iter()
                    .map(|(a, b)| format!("{}-{}", local_time(&zone, *a), local_time(&zone, *b)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        s.push_str(&format!(
            "  {} x{:>3}  {} -> {}{}\n",
            product,
            group.len(),
            local_time(&zone, first),
            local_time(&zone, last),
            pause_str
        ));
        i = j;
    }
    s.push('\n');

    s.push_str("Rope release\n");
    for r in &output.released {
        s.push_str(&format!(
            "  {}  {:>3} units  {} ({} min elapsed)\n",
            r.product,
            r.quantity,
            r.buffer_color.as_str(),
            r.elapsed_minutes
        ));
    }
    s.push('\n');

    if output.deferred.is_empty() {
        s.push_str("Deferred: none\n\n");
    } else {
        s.push_str("Deferred\n");
        for d in &output.deferred {
            let target = match d.next_production_date {
                Some(date) => date.to_string(),
                None => "no eligible future shift".to_string(),
            };
            s.push_str(&format!(
                "  {}  {:>3} units  {} min  -> {}\n",
                d.product, d.quantity, d.minutes, target
            ));
        }
        s.push('\n');
    }

    s.push_str("Downstream (unit transfer)\n");
    for t in &output.downstream {
        // Scheduled minutes come from the capacity table, the same value the
        // JSON report carries: working time without pauses. Summing elapsed
        // time per operation would count downtime and overnight pauses as work.
        let row = output.capacity.iter().find(|r| r.resource == t.resource);
        let avail = row.map(|r| r.available_minutes).unwrap_or(0);
        let demand = row.map(|r| r.demand_minutes).unwrap_or(0);
        let scheduled = row.map(|r| r.scheduled_minutes).unwrap_or(0);
        let fits_demand = demand <= avail;
        let fit = if fits_demand {
            "fits (not a constraint)"
        } else {
            "constrained"
        };
        let tail = t.operations.iter().filter(|o| o.tail).count();
        let tail_note = if tail > 0 {
            format!("  ({} op(s) extend past shift end)", tail)
        } else {
            String::new()
        };
        let paused = t.operations.iter().filter(|o| o.segments.len() > 1).count();
        let paused_note = if paused > 0 {
            format!("  ({} op(s) paused)", paused)
        } else {
            String::new()
        };
        s.push_str(&format!(
            "  {:12} demand {:>5} min  scheduled {:>5} min  available {:>5} min  {}{}{}\n",
            t.resource, demand, scheduled, avail, fit, tail_note, paused_note
        ));
    }
    s.push('\n');

    s.push_str(&format!("Time buffer: {} min\n", output.buffer_minutes));

    s
}

/// Render the machine-readable JSON report.
pub fn json(output: &ScheduleOutput) -> String {
    serde_json::to_string_pretty(output).expect("serialization cannot fail for owned data")
}
