//! How a database would run a statement (EXPLAIN), or did run it (EXPLAIN ANALYZE), read into
//! one tree of steps whatever the database, with what in it is worth a look. A warning says
//! only what the plan itself says.

use crate::meta::cell;
use crate::{table_name, Connection, Driver, Row};
use serde_json::Value;

/// A scan of fewer rows than this is not worth a warning.
const BIG: f64 = 10_000.0;
/// How far an estimate may be off before it is one.
const FAR: f64 = 10.0;
/// Results read while a statement is measured; only the plan is shown.
const KEEP: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub depth: usize,
    /// `Seq Scan`, `Hash Join`: the database's own word.
    pub what: String,
    /// The table or index it works on.
    pub on: String,
    pub detail: String,
    /// With the steps below it, in the database's unit.
    pub cost: Option<f64>,
    /// The rows expected.
    pub rows: Option<f64>,
    /// The rows there were, and the milliseconds with the steps below it, when it ran.
    pub actual: Option<f64>,
    pub ms: Option<f64>,
    /// Its own part of the whole, 0 to 1, by time when measured, else by cost.
    pub share: f64,
    pub warnings: Vec<Warning>,
}

impl Step {
    /// Takes a big part of the whole.
    pub fn expensive(&self) -> bool {
        self.share >= 0.25
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// Reads a whole table of this many rows (as known to the database, or counted up to here).
    FullScan { table: String, rows: f64 },
    /// Reads a whole table, and the plan does not say how big it is.
    ScanOfUnknown { table: String },
    /// The rows expected and the rows there were, each time the step ran.
    Estimate { expected: f64, actual: f64 },
    /// Read rows only to throw them away.
    Discards { removed: f64, kept: f64 },
    /// Did not fit in memory.
    OnDisk,
    /// Rows are sorted or grouped apart, for no index gives them in this order.
    Sorts,
    /// The server itself says this index would help, by about so many percent.
    MissingIndex { table: String, columns: String, percent: f64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// The statement was run.
    pub analyzed: bool,
    /// What the database gave.
    pub raw: String,
}

/// Asks for the plan of one statement. `analyze` runs it: the caller has asked the user when it
/// can change data ([`crate::safe_to_rerun`]).
pub fn explain(c: &mut dyn Connection, sql: &str, analyze: bool) -> Result<Plan, String> {
    let spec = c.driver().spec();
    if !spec.plan || (analyze && !spec.analyze) {
        return Err(format!("{} does not explain statements this way", spec.title));
    }
    let sql = sql.trim().trim_end_matches(';');
    let mut p = match c.driver() {
        Driver::Postgres => {
            let options = if analyze { "FORMAT JSON, ANALYZE, BUFFERS" } else { "FORMAT JSON" };
            let raw = text(&ask(c, &format!("EXPLAIN ({options}) {sql}"))?, 0);
            Plan { steps: postgres(&raw)?, raw, ..Default::default() }
        }
        Driver::Mysql => mysql(c, sql, analyze)?,
        Driver::Sqlite => sqlite(c, sql)?,
        Driver::DuckDb => {
            let options = if analyze { "ANALYZE, FORMAT JSON" } else { "FORMAT JSON" };
            let raw = text(&ask(c, &format!("EXPLAIN ({options}) {sql}"))?, 1);
            Plan { steps: duckdb(&raw)?, raw, ..Default::default() }
        }
        Driver::Clickhouse => clickhouse(c, sql)?,
        Driver::SqlServer => sql_server(c, sql, analyze)?,
        Driver::Redis | Driver::MongoDb | Driver::Odbc(_) => return Err("No plans here".into()),
    };
    p.analyzed = analyze;
    finish(&mut p.steps);
    Ok(p)
}

fn ask(c: &mut dyn Connection, sql: &str) -> Result<Vec<Row>, String> {
    // The position of an error is in the user's statement, not in what was put before it.
    let r = c.run(sql, usize::MAX);
    r.map(|o| o.rows).map_err(|e| e.lines().filter(|l| !l.starts_with("Position: ")).collect::<Vec<_>>().join("\n"))
}

fn text(rows: &[Row], column: usize) -> String {
    rows.iter().map(|r| cell(r, column)).collect::<Vec<_>>().join("\n")
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim_start_matches('~').split_whitespace().next()?.replace(',', "").parse().ok())
}

fn string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(string).collect::<Vec<_>>().join(", "),
        v => v.to_string(),
    }
}

fn wrong(what: &str) -> String {
    format!("The plan came in a form not known here ({what})")
}

/// The share of each step and the warnings any database's numbers allow.
fn finish(steps: &mut [Step]) {
    let by_time = steps.iter().any(|s| s.ms.is_some());
    let total = |s: &Step| if by_time { s.ms } else { s.cost }.unwrap_or(0.0);
    let own: Vec<f64> = (0..steps.len())
        .map(|i| {
            let depth = steps[i].depth;
            let below = steps[i + 1..].iter().take_while(|s| s.depth > depth).filter(|s| s.depth == depth + 1).map(total).sum::<f64>();
            (total(&steps[i]) - below).max(0.0)
        })
        .collect();
    let sum: f64 = own.iter().sum();
    for (s, own) in steps.iter_mut().zip(own) {
        s.share = if sum > 0.0 { own / sum } else { 0.0 };
        if let (Some(expected), Some(actual)) = (s.rows, s.actual) {
            let (low, high) = (expected.min(actual).max(1.0), expected.max(actual));
            if high >= 1000.0 && high / low >= FAR {
                s.warnings.push(Warning::Estimate { expected, actual });
            }
        }
    }
}

fn full_scan(table: &str, rows: Option<f64>) -> Option<Warning> {
    rows.filter(|r| *r >= BIG).map(|rows| Warning::FullScan { table: table.to_string(), rows })
}

// ---- PostgreSQL ----

fn postgres(raw: &str) -> Result<Vec<Step>, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| wrong(&e.to_string()))?;
    let mut out = Vec::new();
    postgres_node(&v[0]["Plan"], 0, &mut out);
    if out.is_empty() { Err(wrong("no Plan")) } else { Ok(out) }
}

fn postgres_node(n: &Value, depth: usize, out: &mut Vec<Step>) {
    let Some(what) = n["Node Type"].as_str() else { return };
    let loops = number(&n["Actual Loops"]).unwrap_or(1.0).max(1.0);
    let table = string(&n["Relation Name"]);
    let on = [table.clone(), string(&n["Index Name"])].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let detail = ["Index Cond", "Hash Cond", "Merge Cond", "Join Filter", "Filter", "Sort Key", "Group Key"];
    let mut s = Step {
        depth,
        what: match n["Join Type"].as_str() {
            Some(j) if j != "Inner" => format!("{what} ({j})"),
            _ => what.to_string(),
        },
        on,
        detail: detail.iter().map(|k| string(&n[*k])).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("; "),
        cost: number(&n["Total Cost"]),
        rows: number(&n["Plan Rows"]),
        actual: number(&n["Actual Rows"]),
        ms: number(&n["Actual Total Time"]).map(|ms| ms * loops),
        ..Default::default()
    };
    let removed = number(&n["Rows Removed by Filter"]).unwrap_or(0.0);
    if what == "Seq Scan" {
        // The rows expected are those left by the filter; those read are known once it ran.
        let read = s.actual.map(|a| a + removed).or_else(|| s.rows.filter(|_| n["Filter"].is_null()));
        s.warnings.extend(match read {
            Some(_) => full_scan(&table, read),
            None => Some(Warning::ScanOfUnknown { table }),
        });
    } else if let Some(kept) = s.actual.filter(|k| removed >= BIG && removed / k.max(1.0) >= FAR) {
        s.warnings.push(Warning::Discards { removed, kept });
    }
    if n["Sort Space Type"] == "Disk" || number(&n["Hash Batches"]).is_some_and(|b| b > 1.0) {
        s.warnings.push(Warning::OnDisk);
    }
    out.push(s);
    for c in n["Plans"].as_array().into_iter().flatten() {
        postgres_node(c, depth + 1, out);
    }
}

// ---- MySQL and MariaDB ----

fn mysql(c: &mut dyn Connection, sql: &str, analyze: bool) -> Result<Plan, String> {
    let maria = c.server_version().starts_with("MariaDB");
    if !maria {
        let raw = ask(c, &if analyze { format!("EXPLAIN ANALYZE {sql}") } else { format!("EXPLAIN FORMAT=TREE {sql}") });
        match raw {
            Ok(rows) => {
                let raw = text(&rows, 0);
                let steps = mysql_tree(&raw);
                // `<not executable by iterator executor>`: only the old form knows it.
                if !steps.is_empty() {
                    return Ok(Plan { steps, raw, ..Default::default() });
                }
            }
            // Before 8.0.16 there is no tree. A measurement is not tried in another way: the
            // statement may have run.
            Err(e) if analyze => return Err(e),
            Err(_) => {}
        }
        if analyze {
            return Err("MySQL does not measure this statement".into());
        }
    }
    let o = c.run(&format!("{} {sql}", if analyze { "ANALYZE" } else { "EXPLAIN" }), usize::MAX)?;
    let steps = mysql_table(&o.columns, &o.rows);
    Ok(Plan { steps, raw: crate::to_tsv(&o), ..Default::default() })
}

/// `    -> Table scan on t  (cost=10.2 rows=100) (actual time=0.05..0.1 rows=100 loops=1)`.
fn mysql_tree(raw: &str) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    for l in raw.lines() {
        let Some((indent, rest)) = l.split_once("-> ") else { continue };
        let mark = rest.find("  (").unwrap_or(rest.len());
        let (what, numbers) = rest.split_at(mark);
        let (estimated, actual) = numbers.split_once("(actual ").unwrap_or((numbers, ""));
        let after = |s: &str, key: &str| {
            let r = s.split_once(key)?.1;
            r[..r.find([' ', ')']).unwrap_or(r.len())].to_string().into()
        };
        let n = |s: Option<String>| s.and_then(|s: String| s.rsplit("..").next()?.parse::<f64>().ok());
        let loops = n(after(actual, "loops=")).unwrap_or(1.0);
        let mut s = Step {
            depth: indent.len() / 4,
            cost: n(after(estimated, "cost=")),
            rows: n(after(estimated, "rows=")),
            actual: n(after(actual, "rows=")),
            ms: n(after(actual, "time=")).map(|t| t * loops),
            ..Default::default()
        };
        let (name, detail) = what.split_once(": ").unwrap_or((what, ""));
        let (name, on) = name.split_once(" on ").unwrap_or((name, ""));
        (s.what, s.on, s.detail) = (name.trim().to_string(), on.trim().replace(" using ", " · "), detail.trim().to_string());
        if s.what == "Table scan" && !s.on.starts_with('<') {
            s.warnings.extend(full_scan(&s.on, s.actual.or(s.rows)));
        }
        if s.what.starts_with("Sort") {
            s.warnings.push(Warning::Sorts);
        }
        out.push(s);
    }
    out
}

fn mysql_table(columns: &[String], rows: &[Row]) -> Vec<Step> {
    let at = |name: &str| columns.iter().position(|c| c.eq_ignore_ascii_case(name));
    let get = |r: &Row, name: &str| at(name).map(|i| cell(r, i)).unwrap_or_default();
    let step = |r: &Row| {
        let (table, key, extra) = (get(r, "table"), get(r, "key"), get(r, "Extra"));
        let kind = get(r, "type");
        let what = match kind.as_str() {
            "ALL" => "Table scan".to_string(),
            "index" => "Whole index scan".to_string(),
            "" => get(r, "select_type"),
            k => format!("Index lookup ({k})"),
        };
        let rows = get(r, "rows").parse::<f64>().ok();
        let actual = get(r, "r_rows").parse::<f64>().ok();
        let mut s = Step { what, on: [table.clone(), key].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "), detail: extra.clone(), rows, actual, ..Default::default() };
        if kind == "ALL" && !table.starts_with('<') {
            s.warnings.extend(full_scan(&table, actual.or(rows)));
        }
        if extra.contains("Using filesort") || extra.contains("Using temporary") {
            s.warnings.push(Warning::Sorts);
        }
        s
    };
    rows.iter().map(step).collect()
}

// ---- SQLite ----

fn sqlite(c: &mut dyn Connection, sql: &str) -> Result<Plan, String> {
    let rows = ask(c, &format!("EXPLAIN QUERY PLAN {sql}"))?;
    let mut steps = sqlite_steps(&rows);
    for s in &mut steps {
        for w in &mut s.warnings {
            let Warning::ScanOfUnknown { table } = w else { continue };
            // Counted only as far as it matters. The plan may name an alias: then it stays unknown.
            let q = format!("SELECT count(*) FROM (SELECT 1 FROM {} LIMIT {BIG})", table_name(Driver::Sqlite, "", table));
            if let Some(n) = c.run(&q, 1).ok().and_then(|o| cell(o.rows.first()?, 0).parse::<f64>().ok()) {
                *w = Warning::FullScan { table: table.clone(), rows: n };
            }
        }
        s.warnings.retain(|w| !matches!(w, Warning::FullScan { rows, .. } if *rows < BIG));
    }
    let raw = steps.iter().map(|s| format!("{}{} {} {}", "  ".repeat(s.depth), s.what, s.on, s.detail).trim_end().to_string()).collect::<Vec<_>>().join("\n");
    Ok(Plan { steps, raw, ..Default::default() })
}

/// Rows of id, parent, -, detail.
fn sqlite_steps(rows: &[Row]) -> Vec<Step> {
    let mut depth_of = std::collections::HashMap::new();
    let step = |r: &Row| {
        let depth = depth_of.get(&cell(r, 1)).map_or(0, |d| d + 1);
        depth_of.insert(cell(r, 0), depth);
        let text = cell(r, 3);
        let mut s = Step { depth, what: text.clone(), ..Default::default() };
        for word in ["SCAN ", "SEARCH "] {
            let Some(rest) = text.strip_prefix(word) else { continue };
            // Before 3.36: `SCAN TABLE t AS o`.
            let rest = rest.strip_prefix("TABLE ").unwrap_or(rest);
            let end = [" USING ", " AS ", " VIRTUAL "].iter().filter_map(|w| rest.find(w)).min().unwrap_or(rest.len());
            (s.what, s.on, s.detail) = (word.trim().to_string(), rest[..end].to_string(), rest[end..].trim().to_string());
            let table = !["CONSTANT ROW", "SUBQUERY"].iter().any(|n| s.on.starts_with(n)) && !s.on.starts_with('(');
            if word == "SCAN " && table && !s.detail.contains("INDEX") && !s.detail.contains("VIRTUAL") {
                s.warnings.push(Warning::ScanOfUnknown { table: s.on.clone() });
            }
        }
        if text.starts_with("USE TEMP B-TREE") {
            s.warnings.push(Warning::Sorts);
        }
        s
    };
    rows.iter().map(step).collect()
}

// ---- DuckDB ----

fn duckdb(raw: &str) -> Result<Vec<Step>, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| wrong(&e.to_string()))?;
    let mut out = Vec::new();
    match &v {
        Value::Array(a) => a.iter().for_each(|n| duckdb_node(n, 0, &mut out)),
        // A measured plan has the whole query at its root.
        v => v["children"].as_array().into_iter().flatten().for_each(|n| duckdb_node(n, 0, &mut out)),
    }
    if out.is_empty() { Err(wrong("no steps")) } else { Ok(out) }
}

fn duckdb_node(n: &Value, depth: usize, out: &mut Vec<Step>) {
    let name = [&n["operator_name"], &n["operator_type"], &n["name"]].into_iter().map(string).find(|s| !s.is_empty()).unwrap_or_default();
    let name = name.trim().to_string();
    let info = &n["extra_info"];
    let below = n["children"].as_array().into_iter().flatten();
    // The EXPLAIN itself is a step of what was measured.
    if name == "EXPLAIN_ANALYZE" {
        return below.for_each(|c| duckdb_node(c, depth, out));
    }
    let table = string(&info["Table"]);
    let detail = ["Conditions", "Join Type", "Filters", "Expression", "Groups", "Order By"].iter().map(|k| string(&info[*k])).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("; ");
    let own = number(&n["operator_timing"]).map(|s| s * 1000.0);
    let mut s = Step { depth, what: name, on: table.clone(), detail, rows: number(&info["Estimated Cardinality"]), actual: number(&n["operator_cardinality"]), ..Default::default() };
    if string(&info["Type"]) == "Sequential Scan" || s.what == "SEQ_SCAN" {
        // With a filter the numbers are those of the rows left.
        let filtered = !info["Filters"].is_null();
        s.warnings.extend(if filtered { None } else { full_scan(&table, s.actual.or(s.rows)) });
    }
    let at = out.len();
    out.push(s);
    below.for_each(|c| duckdb_node(c, depth + 1, out));
    // DuckDB gives each step its own time: the others' is with the steps below.
    if let Some(own) = own {
        out[at].ms = Some(own + out[at + 1..].iter().filter(|s| s.depth == depth + 1).filter_map(|s| s.ms).sum::<f64>());
    }
}

// ---- ClickHouse ----

fn clickhouse(c: &mut dyn Connection, sql: &str) -> Result<Plan, String> {
    let raw = text(&ask(c, &format!("EXPLAIN json = 1, indexes = 1 {sql}"))?, 0);
    // The rows it will read: database, table, parts, rows, marks. Only for its own tables.
    let rows = c.run(&format!("EXPLAIN ESTIMATE {sql}"), 1000).map(|o| o.rows).unwrap_or_default();
    Ok(Plan { steps: clickhouse_steps(&raw, &rows)?, raw, ..Default::default() })
}

fn clickhouse_steps(raw: &str, estimate: &[Row]) -> Result<Vec<Step>, String> {
    fn node(n: &Value, depth: usize, estimate: &[Row], out: &mut Vec<Step>) {
        let Some(what) = n["Node Type"].as_str() else { return };
        let on = string(&n["Description"]);
        let mut s = Step { depth, what: what.to_string(), ..Default::default() };
        if what.starts_with("ReadFrom") {
            s.rows = estimate.iter().find(|r| format!("{}.{}", cell(r, 0), cell(r, 1)) == on).and_then(|r| cell(r, 3).parse().ok());
            let indexes = n["Indexes"].as_array().map(Vec::as_slice).unwrap_or_default();
            let granules = |i: &Value| Some((number(&i["Initial Granules"])?, number(&i["Selected Granules"])?));
            s.detail = indexes.iter().filter_map(|i| granules(i).map(|(a, b)| format!("{}: {b} of {a} granules", string(&i["Type"])))).collect::<Vec<_>>().join("; ");
            // Some part was left out by an index, or it is a read of everything.
            if !indexes.iter().filter_map(granules).any(|(a, b)| b < a) {
                s.warnings.extend(full_scan(&on, s.rows));
            }
            s.on = on;
        } else {
            s.detail = on;
        }
        out.push(s);
        for c in n["Plans"].as_array().into_iter().flatten() {
            node(c, depth + 1, estimate, out);
        }
    }
    let v: Value = serde_json::from_str(raw).map_err(|e| wrong(&e.to_string()))?;
    let mut out = Vec::new();
    node(&v[0]["Plan"], 0, estimate, &mut out);
    if out.is_empty() { Err(wrong("no Plan")) } else { Ok(out) }
}

// ---- SQL Server ----

fn sql_server(c: &mut dyn Connection, sql: &str, analyze: bool) -> Result<Plan, String> {
    let mode = if analyze { "STATISTICS XML" } else { "SHOWPLAN_XML" };
    c.run(&format!("SET {mode} ON"), 1)?;
    let r = c.results(sql, KEEP);
    // Left on, every statement after this one would only be explained.
    c.run(&format!("SET {mode} OFF"), 1)?;
    let raw = r?.into_iter().rev().find_map(|rows| Some(cell(rows.first()?, 0)).filter(|t| t.trim_start().starts_with("<ShowPlanXML"))).ok_or_else(|| wrong("no ShowPlanXML"))?;
    Ok(Plan { steps: show_plan(&raw)?, raw, ..Default::default() })
}

/// `name="value"` of an opening tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
    let v = &rest[..rest.find('"')?];
    Some(v.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

fn unbracket(s: &str) -> String {
    s.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(s).replace("]]", "]")
}

fn show_plan(xml: &str) -> Result<Vec<Step>, String> {
    let mut out: Vec<Step> = Vec::new();
    // The steps being read, innermost last.
    let mut open: Vec<usize> = Vec::new();
    let mut missing: Option<(String, Vec<String>, f64)> = None;
    let mut impact = 0.0;
    let mut suggested = Vec::new();
    for tag in xml.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or(tag);
        let number = |name: &str| attribute(tag, name).and_then(|v| v.parse::<f64>().ok());
        let name = tag.split([' ', '/', '\n', '\r']).next().unwrap_or_default();
        match name {
            "RelOp" => {
                let physical = attribute(tag, "PhysicalOp").unwrap_or_default();
                let logical = attribute(tag, "LogicalOp").unwrap_or_default();
                let detail = if logical == physical { String::new() } else { logical };
                out.push(Step { depth: open.len(), what: physical, detail, cost: number("EstimatedTotalSubtreeCost"), rows: number("EstimateRows"), ..Default::default() });
                open.push(out.len() - 1);
                if let Some(read) = number("EstimatedRowsRead").or_else(|| number("TableCardinality")) {
                    if let Some(s) = out.last_mut().filter(|s| matches!(s.what.as_str(), "Table Scan" | "Clustered Index Scan")) {
                        s.warnings.extend(full_scan("", Some(read)));
                    }
                }
            }
            "Object" => {
                if let Some(s) = open.last().map(|&i| &mut out[i]).filter(|s| s.on.is_empty()) {
                    let part = |n: &str| attribute(tag, n).map(|v| unbracket(&v));
                    let table = [part("Schema"), part("Table")].into_iter().flatten().collect::<Vec<_>>().join(".");
                    if let Some(Warning::FullScan { table: t, .. }) = s.warnings.first_mut() {
                        *t = table.clone();
                    }
                    s.on = [Some(table), part("Index")].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                }
            }
            "RunTimeCountersPerThread" => {
                if let Some(s) = open.last().map(|&i| &mut out[i]) {
                    let rows = number("ActualRows").unwrap_or(0.0) / number("ActualExecutions").unwrap_or(1.0).max(1.0);
                    s.actual = Some(s.actual.unwrap_or(0.0) + rows);
                    // Threads work side by side: the longest is the time it took.
                    s.ms = number("ActualElapsedms").map(|ms| s.ms.unwrap_or(0.0).max(ms)).or(s.ms);
                }
            }
            "SpillToTempDb" | "SortSpillDetails" | "HashSpillDetails" => {
                if let Some(s) = open.last().map(|&i| &mut out[i]).filter(|s| !s.warnings.contains(&Warning::OnDisk)) {
                    s.warnings.push(Warning::OnDisk);
                }
            }
            "MissingIndexGroup" => impact = number("Impact").unwrap_or(0.0),
            "MissingIndex" => {
                let part = |n: &str| attribute(tag, n).map(|v| unbracket(&v)).unwrap_or_default();
                missing = Some((format!("{}.{}", part("Schema"), part("Table")), Vec::new(), impact));
            }
            "Column" => {
                if let Some(m) = &mut missing {
                    m.1.extend(attribute(tag, "Name").map(|n| unbracket(&n)));
                }
            }
            "" if tag == "/RelOp" => {
                open.pop();
            }
            "" if tag == "/MissingIndex" => suggested.extend(missing.take()),
            _ => {}
        }
    }
    let first = out.first_mut().ok_or_else(|| wrong("no RelOp"))?;
    first.warnings.extend(suggested.into_iter().map(|(table, columns, percent)| Warning::MissingIndex { table, columns: columns.join(", "), percent }));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(mut s: Vec<Step>) -> Vec<Step> {
        finish(&mut s);
        s
    }

    #[test]
    fn postgres_measured() {
        let raw = r#"[{"Plan": {"Node Type": "Hash Join", "Join Type": "Left", "Total Cost": 300.0, "Plan Rows": 10, "Actual Rows": 50000, "Actual Loops": 1, "Actual Total Time": 100.0, "Hash Batches": 4,
          "Plans": [{"Node Type": "Seq Scan", "Relation Name": "orders", "Total Cost": 250.0, "Plan Rows": 40, "Actual Rows": 50, "Actual Loops": 1, "Actual Total Time": 80.0, "Filter": "(a > 1)", "Rows Removed by Filter": 99950},
                    {"Node Type": "Index Scan", "Relation Name": "users", "Index Name": "users_pk", "Total Cost": 5.0, "Plan Rows": 1, "Actual Rows": 1, "Actual Loops": 10, "Actual Total Time": 0.5}]}}]"#;
        let s = done(postgres(raw).unwrap());
        assert_eq!(s.iter().map(|s| (s.depth, s.what.as_str(), s.on.as_str())).collect::<Vec<_>>(), [(0, "Hash Join (Left)", ""), (1, "Seq Scan", "orders"), (1, "Index Scan", "users · users_pk")]);
        assert_eq!(s[0].warnings, [Warning::OnDisk, Warning::Estimate { expected: 10.0, actual: 50000.0 }]);
        assert_eq!(s[1].warnings, [Warning::FullScan { table: "orders".into(), rows: 100_000.0 }]);
        assert!(s[1].expensive() && !s[2].expensive() && (s[0].share - 0.15).abs() < 1e-9);
        // Only planned: with a filter the size of the table is not in the plan.
        let raw = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "t", "Total Cost": 2.0, "Plan Rows": 50000, "Filter": "x"}}]"#;
        assert_eq!(postgres(raw).unwrap()[0].warnings, [Warning::ScanOfUnknown { table: "t".into() }]);
        assert!(postgres("[]").is_err() && postgres("x").is_err());
    }

    #[test]
    fn mysql_forms() {
        let raw = "-> Sort: o.total  (cost=5000 rows=40000) (actual time=90..95 rows=39000 loops=1)\n    -> Nested loop inner join  (cost=4000 rows=40000) (actual time=1..60 rows=39000 loops=1)\n        \
                   -> Table scan on o  (cost=3000 rows=40000) (actual time=0.1..20 rows=39000 loops=1)\n        -> Single-row index lookup on c using PRIMARY (id=o.c)  (cost=0.25 rows=1) (actual time=0.001..0.001 rows=1 loops=39000)\n";
        let s = done(mysql_tree(raw));
        assert_eq!(s.iter().map(|s| (s.depth, s.what.as_str(), s.on.as_str())).collect::<Vec<_>>(), [(0, "Sort", ""), (1, "Nested loop inner join", ""), (2, "Table scan", "o"), (2, "Single-row index lookup", "c · PRIMARY (id=o.c)")]);
        assert_eq!(s[2].warnings, [Warning::FullScan { table: "o".into(), rows: 39000.0 }]);
        assert_eq!((s[3].ms, s[0].warnings.clone()), (Some(39.0), vec![Warning::Sorts]));
        let columns = ["id", "select_type", "table", "type", "key", "rows", "r_rows", "Extra"].map(String::from);
        let row = ["1", "SIMPLE", "t", "ALL", "", "20000", "5", "Using where; Using filesort"].map(|s| (!s.is_empty()).then(|| s.to_string())).to_vec();
        let s = done(mysql_table(&columns, &[row]));
        assert_eq!(s[0].warnings, [Warning::Sorts, Warning::Estimate { expected: 20000.0, actual: 5.0 }]);
    }

    #[test]
    fn sqlite_real() {
        let dir = std::env::temp_dir().join(format!("litebrisk-plan-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = crate::sqlite::connect(&dir.join("a.db"), false).unwrap();
        for q in ["create table big(id integer primary key, a int)", "create table small(id integer primary key, a int)", "insert into small values (1, 1)",
            "with recursive n(i) as (select 1 union all select i + 1 from n where i < 20000) insert into big select i, i from n"] {
            c.run(q, 1).unwrap();
        }
        let p = explain(&mut c, "select * from big where a = 5 order by a;", false).unwrap();
        assert_eq!(p.steps[0].warnings, [Warning::FullScan { table: "big".into(), rows: BIG }]);
        assert!(p.steps.iter().any(|s| s.warnings == [Warning::Sorts]) || p.steps.len() == 1, "{p:?}");
        assert!(explain(&mut c, "select * from small", false).unwrap().steps[0].warnings.is_empty());
        let p = explain(&mut c, "select * from big where id = 5", false).unwrap();
        assert_eq!((p.steps[0].what.as_str(), p.steps[0].on.as_str(), p.steps[0].warnings.len()), ("SEARCH", "big", 0));
        assert!(explain(&mut c, "select 1", true).is_err());
        assert!(explain(&mut c, "selekt", false).unwrap_err().contains("syntax error"));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duckdb_forms() {
        let planned = r#"[{"name": "PROJECTION", "children": [{"name": "SEQ_SCAN ", "children": [], "extra_info": {"Table": "t", "Type": "Sequential Scan", "Estimated Cardinality": "~50000 rows"}}], "extra_info": {}}]"#;
        let s = done(duckdb(planned).unwrap());
        assert_eq!((s[1].depth, s[1].rows, s[1].warnings.len()), (1, Some(50000.0), 1));
        let measured = r#"{"latency": 0.02, "children": [{"operator_name": "EXPLAIN_ANALYZE", "children": [{"operator_name": "HASH_JOIN", "operator_timing": 0.001, "operator_cardinality": 5, "extra_info": {},
            "children": [{"operator_name": "TABLE_SCAN", "operator_timing": 0.009, "operator_cardinality": 5, "extra_info": {"Table": "t", "Filters": "a>1"}, "children": []}]}]}]}"#;
        let s = done(duckdb(measured).unwrap());
        assert_eq!((s.len(), s[0].ms.map(f64::round), s[1].expensive()), (2, Some(10.0), true));
    }

    #[test]
    fn clickhouse_reads() {
        let plan = |selected: u32| {
            format!(r#"[{{"Plan": {{"Node Type": "Expression", "Description": "x", "Plans": [{{"Node Type": "ReadFromMergeTree", "Description": "d.t", "Indexes": [{{"Type": "PrimaryKey", "Initial Granules": 100, "Selected Granules": {selected}}}]}}]}}}}]"#)
        };
        let estimate = [["d", "t", "1", "800000", "100"].map(|s| Some(s.to_string())).to_vec()];
        assert_eq!(clickhouse_steps(&plan(100), &estimate).unwrap()[1].warnings, [Warning::FullScan { table: "d.t".into(), rows: 800000.0 }]);
        assert!(clickhouse_steps(&plan(3), &estimate).unwrap()[1].warnings.is_empty());
    }

    #[test]
    fn sql_server_xml() {
        let xml = r#"<ShowPlanXML><MissingIndexes><MissingIndexGroup Impact="92.5"><MissingIndex Database="[d]" Schema="[dbo]" Table="[t]"><ColumnGroup Usage="EQUALITY"><Column Name="[a]" ColumnId="2"/></ColumnGroup></MissingIndex></MissingIndexGroup></MissingIndexes>
<RelOp NodeId="0" PhysicalOp="Nested Loops" LogicalOp="Inner Join" EstimateRows="1" EstimatedTotalSubtreeCost="10"><NestedLoops>
<RelOp NodeId="1" PhysicalOp="Clustered Index Scan" LogicalOp="Clustered Index Scan" EstimateRows="1" EstimatedRowsRead="250000" EstimatedTotalSubtreeCost="9"><RunTimeInformation><RunTimeCountersPerThread ActualRows="5000" ActualExecutions="1" ActualElapsedms="40"/></RunTimeInformation><IndexScan><Object Schema="[dbo]" Table="[t]" Index="[PK_t]"/></IndexScan></RelOp>
<RelOp NodeId="2" PhysicalOp="Index Seek" LogicalOp="Index Seek" EstimateRows="1" EstimatedTotalSubtreeCost="0.1"><Object Schema="[dbo]" Table="[u]" Index="[i&amp;x]"/></RelOp></NestedLoops></RelOp></ShowPlanXML>"#;
        let s = done(show_plan(xml).unwrap());
        assert_eq!(s.iter().map(|s| (s.depth, s.on.as_str())).collect::<Vec<_>>(), [(0, ""), (1, "dbo.t · PK_t"), (1, "dbo.u · i&x")]);
        assert_eq!(s[0].warnings, [Warning::MissingIndex { table: "dbo.t".into(), columns: "a".into(), percent: 92.5 }]);
        assert_eq!(s[1].warnings, [Warning::FullScan { table: "dbo.t".into(), rows: 250000.0 }, Warning::Estimate { expected: 1.0, actual: 5000.0 }]);
        assert!(show_plan("<x/>").is_err());
    }
}
