//! `cargo xtask ci perf`: the MVP spec's performance budgets, measured on
//! release builds and reported against each budget.
//!
//! The budgets are the spec's table, word for word ([`BUDGETS`]; a unit
//! test holds them to `docs/performance.md` and to the spec). Most
//! measurements come from `crates/neno/tests/perf.rs` (gated by
//! `NENO_PERF_TESTS=1`; it needs podman and Xvfb), which writes one line
//! per measurement to the file `NENO_PERF_RESULTS` names; the binary sizes
//! are measured here. `docs/performance.md` describes the reference
//! machine and each method.
//!
//! A failed budget fails the job unless `docs/performance.md` lists it
//! under "Failed budgets" with its measurements: a budget is never
//! relaxed silently, and a known failure stays in every report.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::{cargo, run, target_dir, workspace_root};

/// One row of the spec's budget table and the measurements held to it.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    /// The spec's wording.
    pub metric: &'static str,
    /// The spec's target, such as `≤ 300 ms`.
    pub target: &'static str,
    /// The IDs of the measurements this budget judges.
    pub measurements: &'static [&'static str],
}

/// The MVP spec's performance budgets (`.scratch/neno-mvp/spec.md`).
pub const BUDGETS: &[Budget] = &[
    Budget {
        metric: "Client cold start to first frame, no network",
        target: "≤ 300 ms",
        measurements: &["cold-start"],
    },
    Budget {
        metric: "Client idle RSS, one small terminal",
        target: "≤ 80 MiB",
        measurements: &["client-idle-rss"],
    },
    Budget {
        metric: "Idle worker RSS, per Session",
        target: "≤ 10 MiB",
        measurements: &["worker-idle-rss"],
    },
    Budget {
        metric: "Idle CPU, Client and workers",
        target: "< 1% of one core",
        measurements: &["client-idle-cpu", "worker-idle-cpu"],
    },
    Budget {
        metric: "Stripped `neno-server`",
        target: "≤ 15 MiB",
        measurements: &["server-size"],
    },
    Budget {
        metric: "Stripped Client, including embedded server and fonts",
        target: "≤ 50 MiB",
        measurements: &["client-size"],
    },
    Budget {
        metric: "Local input-to-PTY overhead, p95, excluding network",
        target: "≤ 10 ms",
        measurements: &["input-to-pty"],
    },
    Budget {
        metric: "Attach to a small live Session on a LAN, after authentication",
        target: "≤ 500 ms",
        measurements: &["attach"],
    },
];

/// A target such as `≤ 300 ms` or `< 1% of one core`.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    /// `≤` rather than `<`.
    pub inclusive: bool,
    pub value: f64,
    /// `ms`, `MiB` or `%`.
    pub unit: String,
}

impl Limit {
    pub fn parse(target: &str) -> Result<Limit, String> {
        let bad = || format!("can't read the budget target {target:?}");
        let (inclusive, rest) = if let Some(rest) = target.strip_prefix('≤') {
            (true, rest)
        } else if let Some(rest) = target.strip_prefix('<') {
            (false, rest)
        } else {
            return Err(bad());
        };
        let rest = rest.trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let value = rest[..end].parse().map_err(|_| bad())?;
        let unit = rest[end..].trim();
        let unit = if unit.starts_with('%') {
            "%"
        } else {
            unit.split_whitespace().next().ok_or_else(bad)?
        };
        Ok(Limit {
            inclusive,
            value,
            unit: unit.to_owned(),
        })
    }

    pub fn met_by(&self, value: f64) -> bool {
        if self.inclusive {
            value <= self.value
        } else {
            value < self.value
        }
    }
}

/// One measured result: its value in its budget's unit, and how it was
/// obtained (every sample or trial behind it).
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    pub id: String,
    pub value: f64,
    pub detail: String,
}

/// Reads the measurement lines `perf.rs` writes: `ID<TAB>VALUE<TAB>DETAIL`.
pub fn parse_measurements(text: &str) -> Result<Vec<Measurement>, String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            let id = fields.next().unwrap_or_default();
            let value = fields.next().and_then(|v| v.parse().ok());
            match value {
                Some(value) if !id.is_empty() => Ok(Measurement {
                    id: id.to_owned(),
                    value,
                    detail: fields.next().unwrap_or_default().to_owned(),
                }),
                _ => Err(format!("can't read the measurement line {line:?}")),
            }
        })
        .collect()
}

/// The measurement IDs that `docs/performance.md` lists under "Failed
/// budgets": the first column of that section's table, in backticks.
pub fn documented_failures(doc: &str) -> Vec<String> {
    let mut in_section = false;
    let mut ids = Vec::new();
    for line in doc.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            in_section = heading.trim() == "Failed budgets";
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(first) = line
            .trim()
            .strip_prefix('|')
            .and_then(|r| r.split('|').next())
        else {
            continue;
        };
        let first = first.trim();
        if let Some(id) = first.strip_prefix('`').and_then(|r| r.strip_suffix('`')) {
            ids.push(id.to_owned());
        }
    }
    ids
}

/// The rows of the first Markdown table after the line that starts with
/// `heading`: the first two cells of each row, without the header row.
#[cfg(test)]
pub fn table_after(text: &str, heading: &str) -> Vec<(String, String)> {
    let mut lines = text.lines().skip_while(|line| !line.starts_with(heading));
    let mut rows = Vec::new();
    let mut started = false;
    for line in lines.by_ref().skip(1) {
        let line = line.trim();
        if !line.starts_with('|') {
            if started {
                break;
            }
            continue;
        }
        started = true;
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() < 2 || cells[0] == "Metric" || cells[0].starts_with("---") {
            continue;
        }
        rows.push((cells[0].to_owned(), cells[1].to_owned()));
    }
    rows
}

/// How a measurement fared against its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Met,
    Failed,
    /// Failed, and listed under "Failed budgets".
    FailedDocumented,
    /// Listed under "Failed budgets" but met now: take it off the list.
    MetButDocumentedFailed,
    Missing,
}

pub struct Row {
    pub budget: Budget,
    pub id: &'static str,
    pub measurement: Option<Measurement>,
    pub verdict: Verdict,
}

/// Judges every measurement against its budget.
pub fn judge(measurements: &[Measurement], documented: &[String]) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for budget in BUDGETS {
        let limit = Limit::parse(budget.target)?;
        for &id in budget.measurements {
            let measurement = measurements.iter().find(|m| m.id == id).cloned();
            let listed = documented.iter().any(|d| d == id);
            let verdict = match (&measurement, listed) {
                (None, _) => Verdict::Missing,
                (Some(m), false) if limit.met_by(m.value) => Verdict::Met,
                (Some(_), false) => Verdict::Failed,
                (Some(m), true) if limit.met_by(m.value) => Verdict::MetButDocumentedFailed,
                (Some(_), true) => Verdict::FailedDocumented,
            };
            rows.push(Row {
                budget: *budget,
                id,
                measurement,
                verdict,
            });
        }
    }
    Ok(rows)
}

/// The report, as a Markdown table.
pub fn report(rows: &[Row]) -> String {
    let mut out = String::from(
        "| Budget | Measurement | Measured | Target | Result | How |\n|---|---|---:|---:|---|---|\n",
    );
    for row in rows {
        let unit = Limit::parse(row.budget.target)
            .map(|l| l.unit)
            .unwrap_or_default();
        let (measured, detail) = match &row.measurement {
            Some(m) => (format_value(m.value, &unit), m.detail.as_str()),
            None => ("–".to_owned(), ""),
        };
        let result = match row.verdict {
            Verdict::Met => "met",
            Verdict::Failed => "**FAILED**",
            Verdict::FailedDocumented => "failed (documented in docs/performance.md)",
            Verdict::MetButDocumentedFailed => {
                "met: take it off \"Failed budgets\" in docs/performance.md"
            }
            Verdict::Missing => "**NOT MEASURED**",
        };
        let _ = writeln!(
            out,
            "| {} | `{}` | {} | {} | {} | {} |",
            row.budget.metric,
            row.id,
            measured,
            row.budget.target,
            result,
            detail.replace('|', "/")
        );
    }
    out
}

fn format_value(value: f64, unit: &str) -> String {
    match unit {
        "%" => format!("{value:.2}%"),
        "MiB" => format!("{value:.1} MiB"),
        _ => format!("{value:.1} {unit}"),
    }
}

/// The verdicts that fail the job.
pub fn failures(rows: &[Row]) -> Vec<&'static str> {
    rows.iter()
        .filter(|row| matches!(row.verdict, Verdict::Failed | Verdict::Missing))
        .map(|row| row.id)
        .collect()
}

const MIB: f64 = 1024.0 * 1024.0;

/// `cargo xtask ci perf`.
pub fn ci_perf(args: &[&str]) -> Result<(), String> {
    let measure_only_sizes = args.contains(&"--sizes-only");
    let perf_dir = target_dir().join("perf");
    std::fs::create_dir_all(&perf_dir).map_err(|e| format!("{}: {e}", perf_dir.display()))?;

    // The release artifacts: the static neno-server, stripped, and the
    // Client with it embedded.
    let server = crate::build_server(None)?;
    let stripped_server = strip(&server, &perf_dir.join("neno-server"))?;
    let mut client_build = cargo();
    client_build
        .args(["build", "--release", "--package", "neno", "--bin", "neno"])
        .env("NENO_EMBED_SERVER", &stripped_server);
    run(&mut client_build)?;
    let client = target_dir().join("release/neno");
    let stripped_client = strip(&client, &perf_dir.join("neno"))?;

    let mut measurements = vec![
        size_measurement("server-size", &stripped_server)?,
        size_measurement("client-size", &stripped_client)?,
    ];

    if !measure_only_sizes {
        let results = perf_dir.join("results.tsv");
        let _ = std::fs::remove_file(&results);
        let mut test = cargo();
        test.args(["test", "--release", "--package", "neno", "--test", "perf"])
            .env("NENO_EMBED_SERVER", &stripped_server)
            .env("NENO_PERF_TESTS", "1")
            .env("NENO_CONTAINER_TESTS", "1")
            // The Release the Client embeds, for the Host and local Sessions.
            .env("NENO_SERVER_BIN", &stripped_server)
            .env("NENO_PERF_RESULTS", &results);
        // Judge whatever was measured even if the harness failed part way.
        let ran = run(&mut test);
        let text = std::fs::read_to_string(&results).unwrap_or_default();
        measurements.extend(parse_measurements(&text)?);
        if let Err(error) = ran {
            eprintln!("xtask: the perf harness failed: {error}");
        }
    }

    let doc_path = workspace_root().join("docs/performance.md");
    let doc =
        std::fs::read_to_string(&doc_path).map_err(|e| format!("{}: {e}", doc_path.display()))?;
    let rows = judge(&measurements, &documented_failures(&doc))?;
    let rows: Vec<Row> = if measure_only_sizes {
        rows.into_iter()
            .filter(|row| row.id.ends_with("-size"))
            .collect()
    } else {
        rows
    };
    let table = format!("{}\n{}", machine(), report(&rows));
    let report_path = perf_dir.join("report.md");
    std::fs::write(&report_path, &table).map_err(|e| format!("{}: {e}", report_path.display()))?;
    println!("{table}");
    println!("(also in {})", report_path.display());
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        append(
            Path::new(&summary),
            &format!("## Performance budgets\n\n{table}\n"),
        )?;
    }
    let failed = failures(&rows);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "budgets failed or not measured: {}. A budget is never relaxed silently: fix the \
             regression, or record the failure with its measurements under \"Failed budgets\" \
             in docs/performance.md",
            failed.join(", ")
        ))
    }
}

/// The machine the measurements ran on, as a line of the report: its CPU,
/// memory, kernel and load (other jobs on a shared machine slow timings).
fn machine() -> String {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let cpuinfo = read("/proc/cpuinfo");
    let model = cpuinfo
        .lines()
        .find_map(|line| line.strip_prefix("model name"))
        .and_then(|rest| rest.split_once(':'))
        .map(|(_, model)| model.trim().to_owned())
        .unwrap_or_else(|| "unknown CPU".to_owned());
    let cpus = cpuinfo
        .lines()
        .filter(|line| line.starts_with("processor"))
        .count();
    let memory = read("/proc/meminfo")
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
        .map(|kb| format!("{:.1} GiB", kb / 1024.0 / 1024.0))
        .unwrap_or_default();
    let kernel = read("/proc/sys/kernel/osrelease");
    let load = read("/proc/loadavg");
    let load: Vec<&str> = load.split_whitespace().take(3).collect();
    format!(
        "Measured on {model}, {cpus} CPUs, {memory} memory, Linux {}, load average {}.\n",
        kernel.trim(),
        load.join(" ")
    )
}

fn strip(binary: &Path, to: &Path) -> Result<PathBuf, String> {
    run(std::process::Command::new("strip")
        .arg("--strip-all")
        .arg("-o")
        .arg(to)
        .arg(binary))?;
    Ok(to.to_owned())
}

fn size_measurement(id: &str, path: &Path) -> Result<Measurement, String> {
    let bytes = std::fs::metadata(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    Ok(Measurement {
        id: id.to_owned(),
        value: bytes as f64 / MIB,
        detail: format!("{bytes} bytes, release build stripped with `strip --strip-all`"),
    })
}

fn append(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(id: &str, value: f64) -> Measurement {
        Measurement {
            id: id.to_owned(),
            value,
            detail: String::new(),
        }
    }

    fn all_met() -> Vec<Measurement> {
        BUDGETS
            .iter()
            .flat_map(|b| b.measurements)
            .map(|id| measured(id, 0.5))
            .collect()
    }

    #[test]
    fn the_budgets_are_the_specs_word_for_word() {
        let spec = workspace_root().join(".scratch/neno-mvp/spec.md");
        let Ok(spec) = std::fs::read_to_string(&spec) else {
            return;
        };
        let rows = table_after(&spec, "### Performance budgets");
        assert_eq!(rows.len(), 8, "{rows:?}");
        assert_eq!(rows.len(), BUDGETS.len());
        for (metric, target) in &rows {
            let budget = BUDGETS
                .iter()
                .find(|b| b.metric == metric)
                .unwrap_or_else(|| panic!("no budget for the spec's {metric:?}"));
            assert_eq!(budget.target, target, "{metric}");
        }
    }

    #[test]
    fn docs_performance_lists_the_same_budgets() {
        let doc = std::fs::read_to_string(workspace_root().join("docs/performance.md")).unwrap();
        let rows = table_after(&doc, "## Budgets");
        let expected: Vec<(String, String)> = BUDGETS
            .iter()
            .map(|b| (b.metric.to_owned(), b.target.to_owned()))
            .collect();
        assert_eq!(rows, expected);
    }

    /// The text of the `## heading` section, up to the next `## ` heading.
    fn section<'a>(doc: &'a str, heading: &str) -> &'a str {
        let start = doc
            .find(&format!("\n{heading}\n"))
            .unwrap_or_else(|| panic!("docs/performance.md has no {heading:?}"))
            + heading.len()
            + 2;
        let rest = &doc[start..];
        &rest[..rest.find("\n## ").unwrap_or(rest.len())]
    }

    #[test]
    fn docs_performance_keeps_its_reference_machine_and_a_method_per_measurement() {
        let doc = std::fs::read_to_string(workspace_root().join("docs/performance.md")).unwrap();

        let machine = section(&doc, "## Reference machine");
        assert!(
            machine.contains("CI job `perf`") && machine.contains("ubuntu-24.04"),
            "the reference machine names the CI runner: {machine}"
        );
        assert!(
            machine.contains("CPU") && machine.contains("memory") && machine.contains("Results"),
            "the reference machine section records a run with its machine: {machine}"
        );

        let methods = section(&doc, "## How each budget is measured");
        let method_heads: Vec<&str> = methods
            .lines()
            .filter(|line| line.starts_with("- **"))
            .map(|line| {
                let head = &line[4..];
                &head[..head.find("**").unwrap_or(head.len())]
            })
            .collect();
        for id in BUDGETS.iter().flat_map(|b| b.measurements) {
            assert!(
                method_heads
                    .iter()
                    .any(|head| head.contains(&format!("`{id}`"))),
                "docs/performance.md says how `{id}` is measured: {method_heads:?}"
            );
        }
        let table = section(&doc, "## Budgets");
        for budget in BUDGETS {
            let row = table
                .lines()
                .find(|line| line.starts_with(&format!("| {} |", budget.metric)))
                .unwrap_or_else(|| panic!("no row for {}", budget.metric));
            for id in budget.measurements {
                assert!(row.contains(&format!("`{id}`")), "{row}");
            }
        }
    }

    #[test]
    fn reads_targets_with_their_units() {
        assert_eq!(
            Limit::parse("≤ 300 ms").unwrap(),
            Limit {
                inclusive: true,
                value: 300.0,
                unit: "ms".into()
            }
        );
        assert_eq!(
            Limit::parse("< 1% of one core").unwrap(),
            Limit {
                inclusive: false,
                value: 1.0,
                unit: "%".into()
            }
        );
        assert!(Limit::parse("fast").is_err());
        for budget in BUDGETS {
            Limit::parse(budget.target).unwrap();
        }
    }

    #[test]
    fn a_limit_is_met_up_to_its_bound() {
        let at_most = Limit::parse("≤ 10 MiB").unwrap();
        assert!(at_most.met_by(10.0));
        assert!(!at_most.met_by(10.01));
        let below = Limit::parse("< 1% of one core").unwrap();
        assert!(below.met_by(0.99));
        assert!(!below.met_by(1.0));
    }

    #[test]
    fn reads_measurement_lines() {
        let text = "cold-start\t41.5\tmedian of 10 runs\n\nattach\t12\t\n";
        assert_eq!(
            parse_measurements(text).unwrap(),
            vec![
                Measurement {
                    id: "cold-start".into(),
                    value: 41.5,
                    detail: "median of 10 runs".into()
                },
                measured("attach", 12.0),
            ]
        );
        assert!(parse_measurements("attach\tquick\n").is_err());
    }

    #[test]
    fn every_measurement_met_passes() {
        let rows = judge(&all_met(), &[]).unwrap();
        assert_eq!(rows.len(), 9);
        assert!(rows.iter().all(|r| r.verdict == Verdict::Met));
        assert!(failures(&rows).is_empty());
    }

    #[test]
    fn a_failed_budget_fails_the_job_and_shows_in_the_report() {
        let mut measurements = all_met();
        measurements.retain(|m| m.id != "attach");
        measurements.push(measured("attach", 501.0));
        let rows = judge(&measurements, &[]).unwrap();
        assert_eq!(failures(&rows), vec!["attach"]);
        let report = report(&rows);
        assert!(
            report.contains("| `attach` | 501.0 ms | ≤ 500 ms | **FAILED** |"),
            "{report}"
        );
    }

    #[test]
    fn a_missing_measurement_fails_the_job() {
        let mut measurements = all_met();
        measurements.retain(|m| m.id != "worker-idle-cpu");
        let rows = judge(&measurements, &[]).unwrap();
        assert_eq!(failures(&rows), vec!["worker-idle-cpu"]);
        assert!(report(&rows).contains("**NOT MEASURED**"));
    }

    #[test]
    fn a_documented_failure_is_reported_but_does_not_fail_the_job() {
        let doc = "# Performance\n\n## Failed budgets\n\n\
                   | Measurement | Measured | Notes |\n|---|---|---|\n\
                   | `client-size` | 61.2 MiB | fonts |\n\n## Other\n\n| `attach` | x |\n";
        let documented = documented_failures(doc);
        assert_eq!(documented, vec!["client-size".to_owned()]);
        let mut measurements = all_met();
        measurements.retain(|m| m.id != "client-size");
        measurements.push(measured("client-size", 61.2));
        let rows = judge(&measurements, &documented).unwrap();
        assert!(failures(&rows).is_empty());
        let report = report(&rows);
        assert!(
            report.contains("61.2 MiB | ≤ 50 MiB | failed (documented"),
            "{report}"
        );
    }

    #[test]
    fn a_documented_failure_that_is_met_again_says_so() {
        let rows = judge(&all_met(), &["attach".to_owned()]).unwrap();
        let row = rows.iter().find(|r| r.id == "attach").unwrap();
        assert_eq!(row.verdict, Verdict::MetButDocumentedFailed);
        assert!(failures(&rows).is_empty());
    }

    #[test]
    fn the_checked_in_doc_parses() {
        let doc = std::fs::read_to_string(workspace_root().join("docs/performance.md")).unwrap();
        for id in documented_failures(&doc) {
            assert!(
                BUDGETS
                    .iter()
                    .any(|b| b.measurements.contains(&id.as_str())),
                "docs/performance.md lists an unknown measurement {id:?}"
            );
        }
    }
}
