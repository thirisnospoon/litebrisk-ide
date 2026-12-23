//! A small load check of one's own server: a request sent many times, several at once, with
//! the time and result of each. It is no stress tool: the numbers are capped, a server that is
//! not on this computer or its private network needs the user's word for that check and gets
//! lower caps, and the addresses are looked up once, so the name cannot lead elsewhere later.

use crate::client::{exchange, resolve, Cancel, Options, Prepared, Url, DEFAULTS};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Requests in all, and at once: to one's own servers, and to others.
pub const OWN_LIMITS: Plan = Plan { total: 10_000, parallel: 50 };
pub const OTHER_LIMITS: Plan = Plan { total: 500, parallel: 5 };
const MAX_TIMEOUT: Duration = Duration::from_secs(30);
/// A longer body is not read further.
const MAX_BODY: usize = 8 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub total: usize,
    pub parallel: usize,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan { total: 100, parallel: 10 }
    }
}

/// Where the requests of a check go.
#[derive(Clone, Debug)]
pub struct Target {
    url: Url,
    addrs: Vec<SocketAddr>,
    /// On this computer or in its private network.
    pub own: bool,
}

impl Target {
    /// Look the server of a request up (this may take a while).
    pub fn find(req: &Prepared) -> Result<Target, String> {
        let url = Url::parse(&req.url)?;
        let addrs = resolve(&url)?;
        if addrs.is_empty() {
            return Err(format!("{} has no address", url.host));
        }
        let own = addrs.iter().all(|a| is_own(a.ip()));
        Ok(Target { url, addrs, own })
    }

    pub fn host(&self) -> &str {
        &self.url.host
    }

    pub fn limits(&self) -> Plan {
        if self.own {
            OWN_LIMITS
        } else {
            OTHER_LIMITS
        }
    }
}

/// Loopback and private addresses.
fn is_own(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(a) => is_own(IpAddr::V4(a)),
            None => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    /// When it was answered, from the start of the check.
    pub at: Duration,
    pub took: Duration,
    /// The status, or why there is none.
    pub result: Result<u16, String>,
}

impl Sample {
    pub fn failed(&self) -> bool {
        !matches!(self.result, Ok(s) if s < 400)
    }
}

#[derive(Default)]
struct Shared {
    samples: Vec<Sample>,
    /// Set when the last request is done or the check was stopped.
    finished: Option<Duration>,
}

/// A running or finished check. Dropping it stops it.
pub struct Check {
    shared: Arc<Mutex<Shared>>,
    cancels: Vec<Cancel>,
    started: Instant,
    pub plan: Plan,
}

impl Check {
    /// Start sending. `confirmed`: the user agreed to load a server that is not their own.
    pub fn start(req: Prepared, target: Target, plan: Plan, confirmed: bool) -> Result<Check, String> {
        if !target.own && !confirmed {
            return Err(format!("{} is not on this computer or its private network", target.host()));
        }
        let max = target.limits();
        let total = plan.total.clamp(1, max.total);
        let plan = Plan { total, parallel: plan.parallel.clamp(1, max.parallel.min(total)) };
        let req = Arc::new(Prepared { timeout: req.timeout.min(MAX_TIMEOUT), connect_timeout: req.connect_timeout.min(MAX_TIMEOUT), ..req });
        let target = Arc::new(target);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (next, running) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(plan.parallel)));
        let started = Instant::now();
        let cancels: Vec<Cancel> = (0..plan.parallel).map(|_| Cancel::default()).collect();
        for cancel in &cancels {
            let (cancel, shared, req, target) = (cancel.clone(), shared.clone(), req.clone(), target.clone());
            let (next, running) = (next.clone(), running.clone());
            std::thread::spawn(move || {
                while !cancel.is_cancelled() && next.fetch_add(1, Ordering::Relaxed) < plan.total {
                    let sent = Instant::now();
                    let r = exchange(&target.url, &req, &cancel, &Options { addrs: Some(&target.addrs), max_body: MAX_BODY, ..DEFAULTS });
                    if cancel.is_cancelled() {
                        break;
                    }
                    let sample = Sample { at: started.elapsed(), took: sent.elapsed(), result: r.map(|r| r.status) };
                    if let Ok(mut s) = shared.lock() {
                        s.samples.push(sample);
                    }
                }
                if running.fetch_sub(1, Ordering::SeqCst) == 1 {
                    if let Ok(mut s) = shared.lock() {
                        s.finished = Some(started.elapsed());
                    }
                }
            });
        }
        Ok(Check { shared, cancels, started, plan })
    }

    pub fn stop(&self) {
        self.cancels.iter().for_each(Cancel::cancel);
    }

    pub fn stopped(&self) -> bool {
        self.cancels.iter().any(Cancel::is_cancelled)
    }

    /// The samples past the first `have`, how long the check took so far, and whether it is over.
    pub fn since(&self, have: usize) -> (Vec<Sample>, Duration, bool) {
        let Ok(s) = self.shared.lock() else { return (Vec::new(), self.started.elapsed(), true) };
        (s.samples.get(have..).unwrap_or(&[]).to_vec(), s.finished.unwrap_or_else(|| self.started.elapsed()), s.finished.is_some())
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub done: usize,
    pub failed: usize,
    /// The times half, 90%, 95% and 99% of the requests were answered within, and the longest.
    pub percentiles: [(&'static str, Duration); 5],
    pub per_second: f64,
    /// How often each status or error came, the most frequent first.
    pub results: Vec<(String, usize, bool)>,
}

pub fn summary(samples: &[Sample], elapsed: Duration) -> Summary {
    let mut times: Vec<Duration> = samples.iter().filter(|s| s.result.is_ok()).map(|s| s.took).collect();
    times.sort_unstable();
    // The nearest rank: the smallest time at least `p` percent are not over.
    let rank = |p: usize| times.get((times.len() * p).div_ceil(100).saturating_sub(1)).copied().unwrap_or_default();
    let mut results: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for s in samples {
        let name = s.result.as_ref().map_or_else(Clone::clone, |c| c.to_string());
        results.entry(name).or_insert((0, s.failed())).0 += 1;
    }
    let mut results: Vec<_> = results.into_iter().map(|(k, (n, bad))| (k, n, bad)).collect();
    results.sort_by_key(|r| std::cmp::Reverse(r.1));
    Summary {
        done: samples.len(),
        failed: samples.iter().filter(|s| s.failed()).count(),
        percentiles: [("p50", rank(50)), ("p90", rank(90)), ("p95", rank(95)), ("p99", rank(99)), ("max", rank(100))],
        per_second: if elapsed.is_zero() { 0.0 } else { samples.len() as f64 / elapsed.as_secs_f64() },
        results,
    }
}

/// One step of the time chart: the requests answered in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bucket {
    pub answered: usize,
    pub failed: usize,
    /// Half of them took no longer.
    pub median: Duration,
    pub longest: Duration,
}

/// The samples cut into `n` equal steps of `elapsed`.
pub fn buckets(samples: &[Sample], elapsed: Duration, n: usize) -> Vec<Bucket> {
    let step = elapsed.as_secs_f64() / n.max(1) as f64;
    let mut times = vec![Vec::new(); n];
    let mut out = vec![Bucket::default(); n];
    if step <= 0.0 || n == 0 {
        return out;
    }
    for s in samples {
        let i = ((s.at.as_secs_f64() / step) as usize).min(n - 1);
        out[i].answered += 1;
        out[i].failed += usize::from(s.failed());
        times[i].push(s.took);
    }
    for (b, t) in out.iter_mut().zip(&mut times) {
        t.sort_unstable();
        b.median = t.get(t.len().saturating_sub(1) / 2).copied().unwrap_or_default();
        b.longest = t.last().copied().unwrap_or_default();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn req(url: &str) -> Prepared {
        Prepared {
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            follow_redirects: true,
            timeout: Duration::from_secs(60),
            connect_timeout: Duration::from_secs(5),
        }
    }

    fn server(delay: u64) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", l.local_addr().unwrap());
        let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (n, m) = (now.clone(), most.clone());
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let (mut s, now, most, i) = (s.unwrap(), n.clone(), m.clone(), c.fetch_add(1, Ordering::SeqCst));
                std::thread::spawn(move || {
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    let _ = s.read(&mut [0; 2048]);
                    std::thread::sleep(Duration::from_millis(delay));
                    now.fetch_sub(1, Ordering::SeqCst);
                    let status = if i % 4 == 3 { "500 Oops" } else { "302 Found\r\nLocation: http://127.0.0.1:1/" };
                    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n");
                });
            }
        });
        (url, count, most)
    }

    fn wait(c: &Check) -> (Vec<Sample>, Duration) {
        loop {
            let (s, t, over) = c.since(0);
            if over {
                return (s, t);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn sends_all_with_the_given_parallelism() {
        let (url, count, most) = server(5);
        let r = req(&url);
        let t = Target::find(&r).unwrap();
        assert!(t.own);
        let c = Check::start(r, t, Plan { total: 40, parallel: 4 }, false).unwrap();
        let (samples, took) = wait(&c);
        let s = summary(&samples, took);
        assert_eq!((s.done, s.failed, count.load(Ordering::SeqCst)), (40, 10, 40));
        assert_eq!(s.results, [("302".to_string(), 30, false), ("500".to_string(), 10, true)], "redirects are not followed");
        assert!((2..=4).contains(&most.load(Ordering::SeqCst)));
        assert!(s.percentiles[0].1 >= Duration::from_millis(5) && s.per_second > 0.0);
    }

    #[test]
    fn stops_at_once() {
        let (url, count, _) = server(200);
        let r = req(&url);
        let t = Target::find(&r).unwrap();
        let c = Check::start(r, t, Plan { total: 1_000_000, parallel: 1_000 }, false).unwrap();
        assert_eq!(c.plan, OWN_LIMITS);
        std::thread::sleep(Duration::from_millis(300));
        c.stop();
        let begun = Instant::now();
        wait(&c);
        assert!(begun.elapsed() < Duration::from_secs(2));
        assert!(count.load(Ordering::SeqCst) < 500);
    }

    #[test]
    fn other_servers_need_a_word_and_get_less() {
        let r = req("http://198.51.100.7/");
        let t = Target::find(&r).unwrap();
        assert!(!t.own);
        assert_eq!(t.limits(), OTHER_LIMITS);
        assert!(Check::start(r, t, Plan::default(), false).is_err());
        for (ip, own) in [
            ("127.0.0.9", true),
            ("10.1.2.3", true),
            ("172.31.0.1", true),
            ("172.32.0.1", false),
            ("192.168.1.1", true),
            ("169.254.1.1", true),
            ("8.8.8.8", false),
            ("0.0.0.0", false),
            ("::1", true),
            ("fd00::1", true),
            ("fe80::1", true),
            ("::ffff:8.8.8.8", false),
            ("::ffff:127.0.0.1", true),
            ("2001:db8::1", false),
        ] {
            assert_eq!(is_own(ip.parse().unwrap()), own, "{ip}");
        }
        assert!(Target::find(&req("ftp://x")).is_err());
    }

    #[test]
    fn no_server_is_an_error_for_each() {
        let r = req("http://127.0.0.1:1/");
        let t = Target::find(&r).unwrap();
        let c = Check::start(Prepared { connect_timeout: Duration::from_millis(300), ..r }, t, Plan { total: 3, parallel: 3 }, false).unwrap();
        let (samples, took) = wait(&c);
        let s = summary(&samples, took);
        assert_eq!((s.done, s.failed), (3, 3));
        assert_eq!(s.percentiles[4].1, Duration::ZERO);
    }

    #[test]
    fn percentiles_and_buckets() {
        let ms = Duration::from_millis;
        let samples: Vec<Sample> = (1..=100).map(|i| Sample { at: ms(i * 10), took: ms(i), result: if i > 98 { Err("x".into()) } else { Ok(200) } }).collect();
        let s = summary(&samples, ms(1000));
        assert_eq!(s.percentiles.map(|p| p.1.as_millis()), [49, 89, 94, 98, 98]);
        assert_eq!(s.per_second, 100.0);
        let b = buckets(&samples, ms(1000), 4);
        assert_eq!(b.iter().map(|b| b.answered).sum::<usize>(), 100);
        assert_eq!((b[3].failed, b[0].longest, b[0].median), (2, ms(24), ms(12)));
        assert_eq!(summary(&[], Duration::ZERO), Summary { percentiles: s.percentiles.map(|p| (p.0, Duration::ZERO)), ..Default::default() });
        assert_eq!(buckets(&[], Duration::ZERO, 3), vec![Bucket::default(); 3]);
    }
}
