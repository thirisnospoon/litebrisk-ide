//! A fair comparison of the speed of two pieces of code: many short rounds in turns in one
//! process, and a verdict only when the difference is larger than the noise.

use crate::exec::{self, Stop};
use i18n::{tr, trf};
use serde::Deserialize;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const SCRIPT: &str = include_str!("compare_speed.py");
const MARK: &str = "-- litebrisk speed --";

/// How long the rounds take together.
const SECONDS: f64 = 3.0;
/// Setup code, warm-up and slow variants included.
const LIMIT: Duration = Duration::from_secs(60);
/// A smaller difference is not worth a word, however sure it is.
const SMALL: f64 = 0.03;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub setup: String,
    pub a: String,
    pub b: String,
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    a: Vec<f64>,
    #[serde(default)]
    b: Vec<f64>,
    #[serde(default)]
    python: String,
    memory: Option<[u64; 2]>,
    error: Option<String>,
    #[serde(rename = "where")]
    place: Option<String>,
    line: Option<usize>,
}

/// One variant: seconds for one run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Side {
    pub median: f64,
    /// The quarter and three-quarter marks.
    pub low: f64,
    pub high: f64,
    pub rounds: usize,
    /// The most memory one run held, in bytes.
    pub memory: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// Not told apart from the noise, or too small to matter.
    Same,
    /// How many times faster, with the range it is in.
    Faster { b: bool, times: f64, low: f64, high: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    pub a: Side,
    pub b: Side,
    pub verdict: Verdict,
    pub python: String,
}

/// Runs both in `python`. It runs their code: only for trusted projects.
pub fn compare(python: &Path, root: &Path, job: &Job, cancel: &AtomicBool) -> Result<Comparison, String> {
    let mut c = platform::process::command(python);
    c.args(["-X", "utf8", "-c", SCRIPT]).current_dir(root);
    let input = serde_json::json!({ "setup": job.setup, "a": job.a, "b": job.b, "seconds": SECONDS, "memory": true });
    let out = exec::run(c, Some(input.to_string()), LIMIT, cancel).map_err(|e| match e {
        Stop::Cancelled => tr("Cancelled").to_string(),
        Stop::TimedOut => trf("Stopped after {n} seconds: the code takes too long", &[("n", &LIMIT.as_secs().to_string())]),
        Stop::Failed(e) => e,
    })?;
    read(&out.stdout).unwrap_or_else(|| Err(out.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(tr("Python stopped without an answer")).to_string()))
}

fn read(stdout: &str) -> Option<Result<Comparison, String>> {
    let raw: Raw = serde_json::from_str(stdout.rsplit_once(MARK)?.1.trim()).ok()?;
    if let Some(e) = raw.error {
        return Some(Err(match (raw.place, raw.line) {
            (Some(p), Some(l)) => format!("{p}:{l}: {e}"),
            (Some(p), None) => format!("{p}: {e}"),
            _ => e,
        }));
    }
    let memory = |i: usize| raw.memory.map(|m| m[i]);
    let (a, b) = (side(&raw.a, memory(0))?, side(&raw.b, memory(1))?);
    Some(Ok(Comparison { a, b, verdict: verdict(&raw.a, &raw.b), python: raw.python }))
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = q * (sorted.len() - 1) as f64;
    let (i, part) = (at.floor() as usize, at.fract());
    sorted[i] + part * (sorted[(i + 1).min(sorted.len() - 1)] - sorted[i])
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v
}

fn side(v: &[f64], memory: Option<u64>) -> Option<Side> {
    if v.is_empty() {
        return None;
    }
    let s = sorted(v);
    Some(Side { median: quantile(&s, 0.5), low: quantile(&s, 0.25), high: quantile(&s, 0.75), rounds: s.len(), memory })
}

/// A small generator with a fixed start: the same measurements give the same verdict.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// The ratio of the medians, and where it stays in 99% of redrawn measurements. Rounds are
/// redrawn in pairs, since both variants of a round ran under the same conditions.
fn verdict(a: &[f64], b: &[f64]) -> Verdict {
    let n = a.len().min(b.len());
    let median = |v: &[f64]| quantile(&sorted(v), 0.5);
    let ratio = median(a) / median(b).max(f64::MIN_POSITIVE);
    if n < 5 || !ratio.is_finite() || ratio <= 0.0 {
        return Verdict::Same;
    }
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let mut ratios: Vec<f64> = Vec::with_capacity(1000);
    let (mut x, mut y) = (vec![0.0; n], vec![0.0; n]);
    for _ in 0..1000 {
        for i in 0..n {
            let k = random.below(n);
            (x[i], y[i]) = (a[k], b[k]);
        }
        ratios.push(median(&x) / median(&y).max(f64::MIN_POSITIVE));
    }
    let ratios = sorted(&ratios);
    let (low, high) = (quantile(&ratios, 0.005), quantile(&ratios, 0.995));
    if low > 1.0 && ratio > 1.0 + SMALL {
        Verdict::Faster { b: true, times: ratio, low, high }
    } else if high < 1.0 && ratio < 1.0 / (1.0 + SMALL) {
        Verdict::Faster { b: false, times: 1.0 / ratio, low: 1.0 / high, high: 1.0 / low }
    } else {
        Verdict::Same
    }
}

/// `1.23 ms`, `45.6 ns`.
pub fn seconds(s: f64) -> String {
    let (v, unit) = match s {
        s if s >= 1.0 => (s, "s"),
        s if s >= 1e-3 => (s * 1e3, "ms"),
        s if s >= 1e-6 => (s * 1e6, "µs"),
        s => (s * 1e9, "ns"),
    };
    let digits = if v >= 100.0 { 0 } else if v >= 10.0 { 1 } else { 2 };
    format!("{v:.digits$} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(base: f64, seed: u64) -> Vec<f64> {
        let mut r = Random(seed);
        (0..40).map(|_| base * (1.0 + r.below(100) as f64 / 1000.0)).collect()
    }

    #[test]
    fn a_verdict_only_when_it_is_clear() {
        assert_eq!(verdict(&noisy(1.0, 3), &noisy(1.0, 4)), Verdict::Same);
        assert_eq!(verdict(&noisy(1.0, 3), &noisy(1.01, 4)), Verdict::Same, "too small to matter");
        let Verdict::Faster { b: true, times, low, high } = verdict(&noisy(2.0, 3), &noisy(1.0, 4)) else { panic!() };
        assert!((1.9..2.1).contains(&times) && low <= times && times <= high, "{low} {times} {high}");
        let Verdict::Faster { b: false, times, low, high } = verdict(&noisy(1.0, 3), &noisy(3.0, 4)) else { panic!() };
        assert!((2.8..3.2).contains(&times) && low <= times && times <= high);
        assert_eq!(verdict(&[1.0], &[9.0]), Verdict::Same, "one round says nothing");
        assert_eq!(verdict(&[0.0; 9], &[0.0; 9]), Verdict::Same);
    }

    #[test]
    fn answers_and_errors() {
        let ok = format!("noise\n{MARK}{{\"a\":[2.0,2.0,2.0,2.0,2.0],\"b\":[1.0,1.0,1.0,1.0,1.0],\"python\":\"3.14.0\",\"memory\":[10,20]}}\n");
        let c = read(&ok).unwrap().unwrap();
        assert_eq!((c.a.median, c.b.memory, c.b.rounds), (2.0, Some(20), 5));
        assert!(matches!(c.verdict, Verdict::Faster { b: true, .. }));
        let bad = format!("{MARK}{{\"error\":\"NameError: x\",\"where\":\"B\"}}");
        assert_eq!(read(&bad).unwrap().unwrap_err(), "B: NameError: x");
        assert!(read("").is_none());
    }

    #[test]
    fn times_for_people() {
        assert_eq!([2.0, 0.0123, 4.56e-6, 123e-9].map(seconds), ["2.00 s", "12.3 ms", "4.56 µs", "123 ns"]);
    }

    #[test]
    fn measures_in_a_real_python() {
        let Some(python) = crate::exec::python() else { return platform::skip_test("python", "measures_in_a_real_python") };
        let dir = std::env::temp_dir();
        let job = |a: &str, b: &str| Job { setup: "data = list(range(2000))\nя = 1".into(), a: a.into(), b: b.into() };
        let on = AtomicBool::new(false);
        let c = compare(&python, &dir, &job("print('x')\nsum(data)", "for x in data:\n    sum(data)"), &on).unwrap();
        assert!(matches!(c.verdict, Verdict::Faster { b: false, .. }), "{c:?}");
        assert!(c.a.memory.is_some());
        assert!(compare(&python, &dir, &job("1", "nope"), &on).unwrap_err().contains("B: NameError"));
        assert!(compare(&python, &dir, &job("1", "if:"), &on).unwrap_err().starts_with("B:1: SyntaxError"));
        assert_eq!(compare(&python, &dir, &job("1", "2"), &AtomicBool::new(true)).unwrap_err(), "Cancelled");
    }

}
