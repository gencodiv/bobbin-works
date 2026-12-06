//! Bobbin Works command-line interface.

use std::path::PathBuf;
use std::process::ExitCode;

use bobbin_works::balance::{balance, BalanceInput};
use bobbin_works::calendar::{materialize, ShiftPattern};
use bobbin_works::capacity::capacity;
use bobbin_works::model::{resolve, ScheduleInput};
use bobbin_works::report;
use bobbin_works::schedule::schedule;
use bobbin_works::zone::Fold;
use chrono::{NaiveDate, NaiveTime};
use clap::{Parser, Subcommand};
use serde::de::DeserializeOwned;

#[derive(Parser)]
#[command(name = "bobbin-works", version, about = "Finite-capacity production scheduling", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the full schedule and print a report.
    Schedule {
        /// Path to the input JSON file.
        #[arg(short, long)]
        input: PathBuf,
        /// Report format: human or json.
        #[arg(short, long, default_value = "human")]
        format: String,
        /// Optional path to write a self-contained SVG Gantt timeline.
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Compute capacity and the bottleneck only.
    Capacity {
        #[arg(short, long)]
        input: PathBuf,
        #[arg(short, long, default_value = "human")]
        format: String,
    },
    /// Validate the input file; exit 0 when valid, 1 with an error otherwise.
    Validate {
        #[arg(short, long)]
        input: PathBuf,
    },
    /// Analyze overtime cost against order late penalties.
    Overtime {
        /// Path to the schedule input JSON file (with optional `overtime`
        /// allowances and order `due_at` / `late_penalty_per_hour`).
        #[arg(short, long)]
        input: PathBuf,
        /// Report format: human or json.
        #[arg(short, long, default_value = "human")]
        format: String,
    },
    /// Balance a sewing line / multi-station operation breakdown (RPW).
    Balance {
        /// Path to the balance input JSON file.
        #[arg(short, long)]
        input: PathBuf,
        /// Report format: human or json.
        #[arg(short, long, default_value = "human")]
        format: String,
    },
    /// Materialize a single shift in a zone (for DST verification).
    Materialize {
        /// IANA zone name, e.g. Europe/Berlin.
        #[arg(long)]
        zone: String,
        /// Production date, YYYY-MM-DD.
        #[arg(long)]
        date: String,
        /// Local shift start, HH:MM.
        #[arg(long)]
        start: String,
        /// Local shift end, HH:MM.
        #[arg(long)]
        end: String,
    },
}

fn read_json<T: DeserializeOwned>(path: &PathBuf) -> Result<T, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {}", path.display(), e))
}

fn parse_format(fmt: &str) -> Result<(), String> {
    if fmt == "human" || fmt == "json" {
        Ok(())
    } else {
        Err(format!("unknown format '{}' (expected human or json)", fmt))
    }
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        Command::Schedule { input, format, svg } => {
            parse_format(&format)?;
            let input_model = read_json::<ScheduleInput>(&input)?;
            let resolved = resolve(&input_model).map_err(|e| e.to_string())?;
            let output = schedule(&resolved).map_err(|e| e.to_string())?;
            if let Some(path) = &svg {
                let chart = bobbin_works::gantt::svg(&output, &resolved.downtime);
                std::fs::write(path, chart)
                    .map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
            }
            if format == "json" {
                println!("{}", report::json(&output));
            } else {
                println!("{}", report::human(&output));
            }
        }
        Command::Capacity { input, format } => {
            parse_format(&format)?;
            let input_model = read_json::<ScheduleInput>(&input)?;
            let resolved = resolve(&input_model).map_err(|e| e.to_string())?;
            let rows = capacity(&resolved).map_err(|e| e.to_string())?;
            if format == "json" {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).expect("serializable")
                );
            } else {
                for r in &rows {
                    let mark = if r.is_bottleneck {
                        "  <-- bottleneck"
                    } else {
                        ""
                    };
                    let util = match r.demand_utilization {
                        Some(u) => format!("{:.1}%", u * 100.0),
                        None => "n/a".to_string(),
                    };
                    let setup = if r.setup_demand_minutes > 0 {
                        format!("  setup {:>5} min", r.setup_demand_minutes)
                    } else {
                        String::new()
                    };
                    println!(
                        "{:12} avail {:>5} min  demand {:>5} min{}  utilization {:>7}{}",
                        r.resource, r.available_minutes, r.demand_minutes, setup, util, mark
                    );
                }
            }
        }
        Command::Validate { input } => {
            let input_model = read_json::<ScheduleInput>(&input)?;
            let resolved = resolve(&input_model).map_err(|e| e.to_string())?;
            // A fully valid input also schedules without error.
            schedule(&resolved).map_err(|e| e.to_string())?;
            println!("valid");
        }
        Command::Overtime { input, format } => {
            parse_format(&format)?;
            let input_model = read_json::<ScheduleInput>(&input)?;
            let resolved = resolve(&input_model).map_err(|e| e.to_string())?;
            let plan =
                bobbin_works::overtime::overtime_plan(&resolved).map_err(|e| e.to_string())?;
            if format == "json" {
                println!("{}", report::overtime_json(&plan));
            } else {
                println!("{}", report::overtime_human(&plan));
            }
        }
        Command::Balance { input, format } => {
            parse_format(&format)?;
            let input_model = read_json::<BalanceInput>(&input)?;
            let output = balance(&input_model).map_err(|e| e.to_string())?;
            if format == "json" {
                println!("{}", report::balance_json(&output));
            } else {
                println!("{}", report::balance_human(&output));
            }
        }
        Command::Materialize {
            zone,
            date,
            start,
            end,
        } => {
            let tz: chrono_tz::Tz = zone
                .parse()
                .map_err(|_| format!("unknown IANA zone '{}'", zone))?;
            let date = NaiveDate::parse_from_str(&date, "%Y-%m-%d")
                .map_err(|e| format!("invalid date '{}': {}", date, e))?;
            let parse_t = |s: &str| {
                NaiveTime::parse_from_str(s, "%H:%M")
                    .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M:%S"))
                    .map_err(|e| format!("invalid time '{}': {}", s, e))
            };
            let pattern = ShiftPattern {
                name: "SHIFT".into(),
                start: parse_t(&start)?,
                end: parse_t(&end)?,
                resources: vec!["resource".into()],
            };
            let inst =
                materialize(&pattern, date, &tz, &zone, Fold::First).map_err(|e| e.to_string())?;
            println!("zone: {}", zone);
            println!("production date: {}", inst.production_date);
            println!(
                "start: {} (UTC {})",
                inst.start.with_timezone(&tz).format("%Y-%m-%dT%H:%M:%S"),
                inst.start
            );
            println!(
                "end:   {} (UTC {})",
                inst.end.with_timezone(&tz).format("%Y-%m-%dT%H:%M:%S"),
                inst.end
            );
            println!("nominal minutes: {}", inst.nominal_minutes);
            println!("actual minutes:  {}", inst.actual_minutes);
            println!("crosses DST:     {}", inst.crosses_dst);
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::FAILURE
        }
    }
}
