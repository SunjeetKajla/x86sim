//! `x86sim flow run F --vary-replies 20` (MCP flow_run `vary_replies`): the same flow with the app's servers slower in
//! each run, in another way each time. What two replies in an unexpected order or a second too late do to an app (a
//! payment sent twice, an old answer over a new one) shows when the timing is right; this tries many.
//!
//! A plain run says which requests the app makes. Each run then gives every one of them a delay, drawn from the seed
//! and the run's number, so a run can be made again; how the app's threads meet the delays is the device's own. A
//! failure is therefore run again some times, to say how often it comes.
use crate::flow::{Phone, Report};
use crate::json::Schema;
use anyhow::{ensure, Result};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Instant;

/// The delays a reply can have, in ms: most apps give up, ask again or show something else after one of these
const DELAYS: &[u64] = &[0, 100, 300, 700, 1500, 3000];
/// How often a failing run is made again
const AGAIN: usize = 10;
/// Of how many different failures
const DIFFERENT: usize = 3;

/// What one of the app's requests meets in a run
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub method: String,
    /// without its query
    pub url: String,
    /// the mock rule (its id) that answers it anyway
    pub mock: Option<String>,
    pub delay_ms: u64,
    /// no answer but this failure (one of [`crate::net::FAILS`])
    pub fail: Option<&'static str>,
}

/// How many runs, and which
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub runs: usize,
    pub seed: u64,
    /// only the runs of these numbers
    pub only: Option<Vec<usize>>,
    /// some replies fail instead
    pub fail: bool,
}

/// One run with its replies
#[derive(Debug, Clone, Default, Serialize, JsonSchema, PartialEq)]
pub struct VariedRun {
    pub n: usize,
    /// passed, failed (a rule was broken, the app crashed, or a step failed), or refused (a step failed while some
    /// replies did: an app may say so instead of going on)
    pub status: String,
    /// each request and what it met
    pub replies: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// made again this often, and as often with the same failure
    #[serde(skip_serializing_if = "Option::is_none")]
    pub again: Option<(usize, usize)>,
}

/// `x86sim flow run F --vary-replies N --json`, MCP flow_run with `vary_replies`: the runs and how each ended
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct Varied {
    pub schema: Schema<1>,
    pub flow: String,
    pub phone: String,
    /// no run failed
    pub ok: bool,
    pub ms: u64,
    /// the same seed gives each run the same replies
    pub seed: u64,
    /// how the plain run failed: then nothing else ran
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub runs: Vec<VariedRun>,
}

/// The next number of a sequence (splitmix64)
fn next(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The requests in net_log's lines (`#12.1 POST 200 http://h/p?q 15ms 2 B [mock m1]`), each once
fn requests(lines: &[String]) -> Vec<Reply> {
    let mut out: BTreeMap<(String, String), Reply> = BTreeMap::new();
    for l in lines {
        let words: Vec<&str> = l.split_whitespace().collect();
        let (Some(method), Some(url)) = (words.get(1), words.iter().find(|w| w.contains("://"))) else { continue };
        let url = url.split(['?', '#']).next().unwrap_or("").to_string();
        let mock = l.split_once("[mock ").and_then(|m| Some(m.1.split(']').next()?.to_string()));
        out.entry((url.clone(), method.to_string())).or_insert(Reply { method: method.to_string(), url, mock, delay_ms: 0, fail: None });
    }
    out.into_values().collect()
}

impl Plan {
    /// The numbers of the runs to make
    fn numbers(&self) -> Vec<usize> {
        self.only.clone().unwrap_or_else(|| (1..=self.runs).collect())
    }

    /// The same runs dealt to `k` devices
    pub fn deal(&self, k: usize) -> Vec<Plan> {
        let all = self.numbers();
        (0..k.min(all.len())).map(|i| Plan { only: Some(all.iter().skip(i).step_by(k).copied().collect()), ..self.clone() }).collect()
    }

    /// What each request meets in run `n`
    fn replies(&self, n: usize, of: &[Reply]) -> Vec<Reply> {
        let mut x = self.seed ^ (n as u64).wrapping_mul(0x2545_f491_4f6c_dd1d);
        let mut pick = |k: usize| (next(&mut x) % k as u64) as usize;
        of.iter()
            .map(|r| {
                let (delay_ms, lot, how) = (DELAYS[pick(DELAYS.len())], pick(4), pick(3));
                Reply { delay_ms, fail: (self.fail && lot == 0).then(|| ["timeout", "offline", "reset"][how]), ..r.clone() }
            })
            .collect()
    }
}

impl Reply {
    fn line(&self) -> String {
        let met = self.fail.map_or_else(|| format!("{} ms later", self.delay_ms), |f| format!("{f} after {} ms", self.delay_ms));
        format!("{} {}: {met}", self.method, self.url)
    }
}

/// Runs a flow (`run`) plainly, then with other replies each time as `plan` says; `say` hears each run
pub fn vary<P: Phone + ?Sized>(app: &str, plan: &Plan, phone: &mut P, run: &dyn Fn(&mut P) -> Report, say: &mut dyn FnMut(&str)) -> Result<Varied> {
    ensure!(!app.is_empty(), "vary-replies: the flow names no app ([setup] app)");
    let was = phone.capture(app, true)?;
    let r = all(app, plan, phone, run, say);
    let restored = phone.vary(&[]);
    if !was {
        phone.capture(app, false)?;
    }
    restored.and(r)
}

fn all<P: Phone + ?Sized>(app: &str, plan: &Plan, phone: &mut P, run: &dyn Fn(&mut P) -> Report, say: &mut dyn FnMut(&str)) -> Result<Varied> {
    let t0 = Instant::now();
    phone.vary(&[])?;
    let since = crate::now();
    let first = run(phone);
    let mut out = Varied { flow: first.flow.clone(), phone: first.phone.clone(), seed: plan.seed, ..Default::default() };
    if !first.ok {
        out.failure = first.failure.as_ref().map(|f| f.line());
        say(&format!("the flow fails with the replies as they are: {}", out.failure.as_deref().unwrap_or("")));
        return Ok(out);
    }
    let of = requests(&phone.requests(app, "", since));
    ensure!(!of.is_empty(), "vary-replies: the app made no request that could be recorded (URLSession, third-party apps)");
    say(&format!("the plain run passes ({:.1} s); {} request(s) to vary, seed {}", first.ms as f64 / 1000.0, of.len(), plan.seed));
    let mut known: Vec<crate::flow::Failure> = vec![];
    for n in plan.numbers() {
        let replies = plan.replies(n, &of);
        phone.vary(&replies)?;
        let r = run(phone);
        let mut v = VariedRun { n, status: "passed".into(), replies: replies.iter().map(Reply::line).collect(), ..Default::default() };
        if let Some(f) = r.failure {
            let hard = matches!(f.kind.as_str(), "rule" | "crash") || replies.iter().all(|r| r.fail.is_none());
            (v.status, v.failure) = (if hard { "failed" } else { "refused" }.into(), Some(f.line()));
            say(&v.line());
            if hard && known.len() < DIFFERENT && !known.iter().any(|k| k.same(&f)) {
                let same = (0..AGAIN).filter(|_| run(phone).failure.is_some_and(|g| g.same(&f))).count();
                v.again = Some((AGAIN, same));
                say(&format!("          made again: {same} of {AGAIN} the same"));
                known.push(f);
            }
        } else {
            say(&v.line());
        }
        out.runs.push(v);
    }
    out.ok = out.runs.iter().all(|r| r.status != "failed");
    out.ms = t0.elapsed().as_millis() as u64;
    Ok(out)
}

impl VariedRun {
    fn line(&self) -> String {
        let Some(f) = &self.failure else { return format!("  ok    run {}", self.n) };
        format!("  {} run {}: {f}\n          {}", if self.status == "failed" { "FAIL " } else { "no   " }, self.n, self.replies.join("\n          "))
    }
}

impl Varied {
    /// The reports of several devices, each with some of the runs, as one
    pub fn together(all: Vec<Varied>) -> Varied {
        let mut out = Varied { ok: all.iter().all(|v| v.ok), ms: all.iter().map(|v| v.ms).max().unwrap_or(0), failure: all.iter().find_map(|v| v.failure.clone()), ..Default::default() };
        for v in all {
            out.phone += &format!("{}{}", if out.phone.is_empty() { "" } else { ", " }, v.phone);
            (out.flow, out.seed) = (v.flow, v.seed);
            out.runs.extend(v.runs);
        }
        out.runs.sort_by_key(|r| r.n);
        out
    }

    /// The last lines for people
    pub fn summary(&self) -> String {
        let n = |s: &str| self.runs.iter().filter(|r| r.status == s).count();
        if self.failure.is_some() {
            return "nothing was varied\n".into();
        }
        let refused = if n("refused") > 0 { format!("; in {} a step failed because a reply did", n("refused")) } else { String::new() };
        match self.runs.iter().find(|r| r.status == "failed") {
            None => format!("passed: {} run(s){refused} ({:.1} s)\n", self.runs.len(), self.ms as f64 / 1000.0),
            Some(r) => format!("FAILED: {} of {} run(s){refused} ({:.1} s)\nonly run {}: --vary-replies {} --seed {} --vary-run {}\n", n("failed"), self.runs.len(), self.ms as f64 / 1000.0, r.n, self.runs.len().max(r.n), self.seed, r.n),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax::Snapshot;
    use crate::flow::{self, Flow, Setup};
    use crate::rules::Eyes;
    use anyhow::bail;
    use serde_json::{json, Value};
    use std::time::Duration;

    /// A shop that asks the bank again when it takes over a second
    #[derive(Default)]
    struct Shop {
        bank: Vec<Reply>,
        sent: Vec<String>,
        varied: usize,
        capture: bool,
    }

    impl Eyes for Shop {
        fn look(&mut self) -> Result<Snapshot> {
            bail!("no screen")
        }
        fn requests(&mut self, _: &str, filter: &str, _: f64) -> Vec<String> {
            self.sent.iter().filter(|l| filter.split_whitespace().all(|w| l.contains(w))).cloned().collect()
        }
        fn capture(&mut self, _: &str, on: bool) -> Result<bool> {
            Ok(std::mem::replace(&mut self.capture, on))
        }
    }

    impl Phone for Shop {
        fn name(&self) -> String {
            "shop".into()
        }
        fn check(&self, _: &str, _: &Value) -> Result<()> {
            Ok(())
        }
        fn call(&mut self, tool: &str, _: &Value) -> Result<String> {
            let met = self.bank.iter().find(|r| r.url.ends_with("/charge"));
            match tool {
                "app_terminate" => self.sent.clear(),
                "tap" => {
                    let asks = 1 + met.map_or(0, |r| r.delay_ms / 1000).min(2);
                    self.sent.push("#1.9 GET 200 http://h/price?day=1 5ms 2 B".into());
                    self.sent.extend((0..asks).map(|i| format!("#1.{i} POST 200 http://h/charge 5ms 2 B [mock m1]")));
                }
                "expect" if met.is_some_and(|r| r.fail.is_some()) => bail!("FAIL: not paid"),
                _ => {}
            }
            Ok("ok".into())
        }
        fn vary(&mut self, replies: &[Reply]) -> Result<()> {
            self.bank = replies.to_vec();
            self.varied += usize::from(!replies.is_empty());
            Ok(())
        }
        fn taps(&mut self, _: (f64, f64), _: u32, _: Duration) -> Result<()> {
            Ok(())
        }
        fn screen(&mut self) -> String {
            String::new()
        }
        fn crash_mark(&mut self, _: &str) -> Option<String> {
            None
        }
        fn restore(&mut self, _: &str) -> Result<String> {
            bail!("no")
        }
        fn restart(&mut self) -> Result<String> {
            bail!("no")
        }
        fn erase(&mut self) -> Result<String> {
            bail!("no")
        }
    }

    fn of(plan: Plan, rules: Vec<Value>) -> (Varied, Shop) {
        let f = Flow { name: "t".into(), setup: Setup { app: Some("com.x".into()), ..Default::default() }, steps: vec![json!({"tap": "Pay"}), json!({"expect": "Paid"})], rules };
        let mut p = Shop::default();
        let v = vary("com.x", &plan, &mut p, &|p| flow::run(&f, None, p), &mut |_| {}).unwrap();
        (v, p)
    }

    #[test]
    fn finds_the_delay_that_charges_twice() {
        let rule = json!({"name": "one charge", "at_most": 1, "of": {"request": "POST /charge"}, "per": {"tap": "Pay"}, "timeout": 0});
        let (v, p) = of(Plan { runs: 20, seed: 7, ..Default::default() }, vec![rule.clone()]);
        let bad: Vec<&VariedRun> = v.runs.iter().filter(|r| r.status == "failed").collect();
        assert!(!v.ok && !bad.is_empty() && bad.len() < 20);
        assert!(bad.iter().all(|r| r.replies.iter().any(|l| l.starts_with("POST http://h/charge: 1500 ms") || l.starts_with("POST http://h/charge: 3000 ms"))), "{bad:?}");
        assert_eq!((bad[0].again, bad.iter().filter(|r| r.again.is_some()).count()), (Some((10, 10)), 1));
        assert!(p.bank.is_empty() && !p.capture, "as it was before");
        // that run alone is the same again
        let (w, _) = of(Plan { runs: 20, seed: 7, only: Some(vec![bad[0].n]), ..Default::default() }, vec![rule]);
        assert_eq!(w.runs, [bad[0].clone()]);
    }

    #[test]
    fn dealt_runs_are_the_same_runs() {
        let plan = Plan { runs: 7, seed: 3, ..Default::default() };
        let all = of(plan.clone(), vec![]).0;
        let dealt = plan.deal(3);
        assert_eq!(dealt.iter().map(|p| p.only.clone().unwrap()).collect::<Vec<_>>(), [vec![1, 4, 7], vec![2, 5], vec![3, 6]]);
        assert_eq!(Varied::together(dealt.into_iter().map(|p| of(p, vec![]).0).collect()).runs, all.runs);
    }

    #[test]
    fn a_reply_that_fails_may_stop_the_flow() {
        let (v, _) = of(Plan { runs: 30, seed: 1, fail: true, ..Default::default() }, vec![]);
        assert!(v.ok && v.runs.iter().any(|r| r.status == "refused") && v.runs.iter().any(|r| r.status == "passed"));
    }

    #[test]
    fn requests_from_the_log() {
        let r = requests(&["#1.1 POST 200 http://h/a?x=1 5ms 2 B [mock m3]".into(), "#1.2 POST … http://h/a?x=2".into(), "#1.c1 TCP h:443 1 B".into()]);
        assert_eq!(r, [Reply { method: "POST".into(), url: "http://h/a".into(), mock: Some("m3".into()), delay_ms: 0, fail: None }]);
    }
}
