//! Rules: what must hold all through a flow (`[[rules]]` in its file, `x86sim flow run --rules FILE`, MCP flow_run
//! `rules`), looked at after every step of [`crate::flow`] and [`crate::maestro`].
//!
//! ```toml
//! [[rules]]
//! name = "the cart shows a total"
//! when = "heading:Cart"                     # only on a screen that shows this
//! always = { target = "id:total", min = 0 } # or never = ...
//!
//! [[rules]]
//! name = "saving says so"
//! after = { tap = "Save" }                  # a step, or a condition that came true
//! expect = { target = "Saved", timeout = 2 }
//!
//! [[rules]]
//! name = "one charge per tap"
//! at_most = 1
//! of = { request = "POST /charge" }         # net_log's filter
//! per = { tap = "Pay" }
//! ```
//!
//! A condition is `expect`'s ([`crate::axact::Expect`]), or only its target. `always` and `never` hold from the start,
//! or from `after` on, and end when `until` shows: "never X before Y" is `never = X, until = Y`.
use crate::ax::{self, Snapshot, Target};
use crate::axact::{expect_once, Expect};
use crate::flow::Step;
use crate::instance::Instance;
use crate::net;
use anyhow::{anyhow, bail, ensure, Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

/// How often a screen that is not right yet, or the requests after the last step, are looked at again
const AGAIN: Duration = Duration::from_millis(200);

/// A rule as it is written
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Written {
    name: Option<String>,
    when: Option<Value>,
    after: Option<Value>,
    until: Option<Value>,
    always: Option<Value>,
    never: Option<Value>,
    expect: Option<Value>,
    at_most: Option<usize>,
    of: Option<Value>,
    per: Option<Value>,
    timeout: Option<f64>,
}

/// What is on the screen: expect's target and conditions
#[derive(Debug, Clone)]
struct Cond(String, Expect);

/// Something done: a step's tool and its main argument (tap's target, type's text)
#[derive(Debug, Clone, PartialEq)]
pub struct Act {
    tool: String,
    arg: Option<String>,
}

#[derive(Debug, Clone)]
enum Trigger {
    Act(Act),
    Shows(Cond),
}

#[derive(Debug, Clone)]
enum Body {
    Always(Cond),
    Never(Cond),
    Expect(Cond),
    AtMost { n: usize, request: String, per: Option<Act> },
}

#[derive(Debug, Clone)]
pub struct Rule {
    name: String,
    when: Option<Cond>,
    after: Option<Trigger>,
    until: Option<Cond>,
    body: Body,
    timeout: Duration,
}

impl Cond {
    /// The condition, and its `timeout` if it has one
    fn of(v: &Value) -> Result<(Cond, Option<f64>)> {
        const KEYS: &[&str] = &["target", "exists", "label", "value", "contains", "enabled", "selected", "focused", "count", "min", "max", "timeout"];
        if let Some(t) = v.as_str().filter(|t| !t.trim().is_empty()) {
            return Ok((Cond(t.into(), Expect::default()), None));
        }
        let o = v.as_object().with_context(|| format!("a condition is a target or a table with one, not {v}"))?;
        if let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str())) {
            bail!("{k}: not part of a condition ({})", KEYS.join(", "));
        }
        let t = v["target"].as_str().filter(|t| !t.trim().is_empty()).with_context(|| format!("a condition needs a target: {v}"))?;
        Ok((Cond(t.into(), Expect::of(v)), v["timeout"].as_f64()))
    }

    fn see(&self, s: &Snapshot) -> (bool, String) {
        expect_once(s, &self.0, &self.1)
    }
}

/// A target's or text's words alone: `button:Save` and `save` name the same tap
fn plain(s: &str) -> String {
    let t = match ax::parse_target(s) {
        Target::Role(_, t) => t,
        _ => s.into(),
    };
    ax::fold(&t).trim().to_string()
}

impl Act {
    pub fn new(tool: &str, arg: &str) -> Act {
        Act { tool: tool.into(), arg: Some(arg.into()) }
    }

    pub fn of(s: &Step) -> Act {
        Act { tool: s.tool.clone(), arg: s.main().map(str::to_string) }
    }

    fn written(v: &Value) -> Result<Act> {
        Ok(Act::of(&Step::of(v)?))
    }

    /// Whether `did` is this (without an argument: any use of the tool)
    fn is(&self, did: Option<&Act>) -> bool {
        did.is_some_and(|d| d.tool == self.tool && self.arg.as_ref().is_none_or(|a| d.arg.as_ref().is_some_and(|b| plain(a) == plain(b))))
    }
}

impl Trigger {
    fn of(v: &Value) -> Result<Trigger> {
        let act = v.as_object().is_some_and(|o| o.contains_key("tool") || !o.contains_key("target"));
        Ok(if act { Trigger::Act(Act::written(v)?) } else { Trigger::Shows(Cond::of(v)?.0) })
    }
}

impl Rule {
    fn of(v: &Value) -> Result<Rule> {
        let w: Written = serde_json::from_value(v.clone())?;
        let cond = |v: &Option<Value>| v.as_ref().map(Cond::of).transpose();
        let (always, never, expect) = (cond(&w.always)?, cond(&w.never)?, cond(&w.expect)?);
        let bodies = [always.is_some(), never.is_some(), expect.is_some(), w.at_most.is_some()];
        ensure!(bodies.iter().filter(|b| **b).count() == 1, "a rule has one of always, never, expect and at_most");
        ensure!(w.at_most.is_some() || (w.of.is_none() && w.per.is_none()), "of, per: only with at_most");
        let (body, own, dflt) = if let Some((c, t)) = always {
            (Body::Always(c), t, 1.0)
        } else if let Some((c, t)) = never {
            (Body::Never(c), t, 0.0)
        } else if let Some((c, t)) = expect {
            ensure!(w.after.is_some() && w.until.is_none(), "expect: needs after (what it follows), and takes no until");
            (Body::Expect(c), t, 2.0)
        } else {
            ensure!(w.when.is_none() && w.after.is_none() && w.until.is_none(), "at_most: takes of and per, not when, after or until");
            let request = w.of.as_ref().and_then(|o| o.as_object()).filter(|o| o.len() == 1).and_then(|o| o.get("request")?.as_str()).context("at_most: of = { request = \"POST /path\" }, the requests it counts (net_log's filter)")?;
            (Body::AtMost { n: w.at_most.unwrap_or(0), request: request.into(), per: w.per.as_ref().map(Act::written).transpose()? }, None, 2.0)
        };
        let timeout = Duration::try_from_secs_f64(own.or(w.timeout).unwrap_or(dflt)).map_err(|_| anyhow!("timeout: seconds"))?;
        Ok(Rule { name: w.name.unwrap_or_else(|| v.to_string()), when: cond(&w.when)?.map(|c| c.0), after: w.after.as_ref().map(Trigger::of).transpose()?, until: cond(&w.until)?.map(|c| c.0), body, timeout })
    }

    /// What is wrong on this screen; None: nothing, or the rule says nothing of it (`checked` counts those it does)
    fn wrong(&self, s: &Snapshot, checked: &mut usize) -> Option<String> {
        if self.when.as_ref().is_some_and(|w| !w.see(s).0) {
            return None;
        }
        let (good, c) = match &self.body {
            Body::Always(c) | Body::Expect(c) => (true, c),
            Body::Never(c) => (false, c),
            Body::AtMost { .. } => return None, // (not of the screen: Watch::requests)
        };
        let (ok, what) = c.see(s);
        // scrolled out of sight is not gone
        if good && !ok && matches!(self.body, Body::Always(_)) {
            let all = ax::find_all(s, &ax::parse_target(&c.0));
            if !all.is_empty() && all.iter().all(|e| e.offscreen) {
                return None;
            }
        }
        *checked += 1;
        (ok != good).then(|| format!("{}{what}", c.1.describe(&c.0) + ": "))
    }
}

/// The rules of a file: its `[[rules]]` (TOML, or JSON by the extension)
pub fn load(path: &Path) -> Result<Vec<Value>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        rules: Vec<Value>,
    }
    let read = || -> Result<Vec<Value>> {
        let text = std::fs::read_to_string(path)?;
        let f: File = if crate::flow::is_toml(path) { toml::from_str(&text).map_err(|e| anyhow!("{e}"))? } else { serde_json::from_str(&text)? };
        parse(&f.rules)?;
        Ok(f.rules)
    };
    read().with_context(|| format!("rules: {}", path.display()))
}

pub fn parse(rules: &[Value]) -> Result<Vec<Rule>> {
    rules.iter().enumerate().map(|(i, v)| Rule::of(v).with_context(|| format!("rule {}", v["name"].as_str().map_or_else(|| (i + 1).to_string(), |n| format!("{n:?}"))))).collect()
}

/// What rules need of a device
pub trait Eyes {
    /// The screen's elements
    fn look(&mut self) -> Result<Snapshot>;
    /// The app's recorded requests since a time that `filter` (net_log's) matches, a line each, those in flight too
    fn requests(&mut self, app: &str, filter: &str, since: f64) -> Vec<String>;
    /// Now, by the device's clock (the requests' times are its own)
    fn now(&self) -> f64 {
        crate::now()
    }
    /// Records the app's requests from its next launch on, or stops that; answers whether it did already
    fn capture(&mut self, app: &str, on: bool) -> Result<bool>;
}

impl<T: AsRef<Instance>> Eyes for T {
    fn now(&self) -> f64 {
        crate::clock::date(&self.as_ref().dir)
    }

    fn look(&mut self) -> Result<Snapshot> {
        ax::snapshot(self.as_ref(), ax::SnapOpts::default())
    }

    fn requests(&mut self, app: &str, filter: &str, since: f64) -> Vec<String> {
        let q = net::Query { app: Some(app.into()), filter: filter.into(), since_ts: Some(since) };
        net::log(self.as_ref(), &q, None).iter().filter(|e| e.ts >= since).map(net::Entry::line).collect()
    }

    fn capture(&mut self, app: &str, on: bool) -> Result<bool> {
        let was = net::captures(self.as_ref()).iter().any(|c| c.app == app);
        if was != on {
            net::set_capture(self.as_ref(), app, on, None, false)?;
        }
        Ok(was)
    }
}

/// How a rule came out
#[derive(Debug, Clone, Serialize, Default, JsonSchema, PartialEq)]
pub struct RuleResult {
    pub name: String,
    /// held, broken, or unchecked (nothing it speaks of came up: its `when` or `after` never did)
    pub status: String,
    /// how often it was looked at
    pub checked: usize,
}

struct State {
    rule: Rule,
    /// `always` and `never` are on (after `after`, before `until`)
    on: bool,
    /// `after`'s condition showed at the last look
    shown: bool,
    /// at_most: how often `per` was done
    acts: usize,
    checked: usize,
    broken: bool,
}

/// The rules of one run
#[derive(Default)]
pub struct Watch {
    rules: Vec<State>,
    app: String,
    /// when the run began (Unix seconds)
    since: f64,
    /// the app's requests were not recorded before: turned off again at the end
    captured: bool,
}

impl Watch {
    /// Before the app's launch: requests are only recorded from one
    pub fn start(rules: Vec<Rule>, app: &str, phone: &mut dyn Eyes) -> Result<Watch> {
        let counts = rules.iter().any(|r| matches!(r.body, Body::AtMost { .. }));
        ensure!(!counts || !app.is_empty(), "at_most: counts an app's requests, and the flow names no app ([setup] app)");
        let captured = counts && !phone.capture(app, true)?;
        let rules = rules.into_iter().map(|rule| State { on: rule.after.is_none(), rule, shown: false, acts: 0, checked: 0, broken: false }).collect();
        Ok(Watch { rules, app: app.into(), since: phone.now(), captured })
    }

    /// The app starts again: what came `after` something is over, and what goes on `until` something begins anew
    pub fn restart(&mut self) {
        for r in &mut self.rules {
            (r.on, r.shown) = (r.rule.after.is_none(), false);
        }
    }

    /// Whether `act` is one that requests are counted `per`: they may still be on their way
    pub fn counts(&self, act: &Act) -> bool {
        self.rules.iter().any(|r| !r.broken && matches!(&r.rule.body, Body::AtMost { per: Some(p), .. } if p.is(Some(act))))
    }

    /// After a step (`act`: what it did): the rules it broke, each with how
    pub fn step(&mut self, act: Option<&Act>, phone: &mut dyn Eyes) -> Vec<(String, String)> {
        let mut out = vec![];
        if self.rules.is_empty() {
            return out;
        }
        // (a screen that cannot be read says nothing; nor does another app's)
        let app = self.app.clone();
        let mut look = || phone.look().ok().filter(|s| app.is_empty() || s.front.contains(&app));
        let first = look();
        for r in self.rules.iter_mut().filter(|r| !r.broken) {
            if let Body::AtMost { per, .. } = &r.rule.body {
                r.acts += usize::from(per.as_ref().is_some_and(|p| p.is(act)));
                continue;
            }
            let now = match &r.rule.after {
                Some(Trigger::Act(a)) => a.is(act),
                Some(Trigger::Shows(c)) => {
                    let shows = first.as_ref().map_or(r.shown, |s| c.see(s).0);
                    !std::mem::replace(&mut r.shown, shows) && shows
                }
                None => false,
            };
            r.on |= now;
            let Some(mut s) = first.clone() else { continue };
            if r.rule.until.as_ref().is_some_and(|u| u.see(&s).0) {
                r.on = false;
            }
            if !(if matches!(r.rule.body, Body::Expect(_)) { now } else { r.on }) {
                continue;
            }
            let end = Instant::now() + r.rule.timeout;
            let mut wrong = r.rule.wrong(&s, &mut r.checked);
            // a screen may still be on its way
            while wrong.is_some() && Instant::now() < end {
                std::thread::sleep(AGAIN);
                let Some(again) = look() else { break };
                s = again;
                wrong = r.rule.wrong(&s, &mut 0);
            }
            if let Some(w) = wrong {
                r.broken = true;
                out.push((r.rule.name.clone(), w));
            }
        }
        out.extend(self.requests(phone));
        out
    }

    /// After the last step: a request too many may come late
    pub fn end(&mut self, phone: &mut dyn Eyes) -> Vec<(String, String)> {
        let Some(wait) = self.rules.iter().filter(|r| !r.broken && matches!(&r.rule.body, Body::AtMost { per, .. } if per.is_none() || r.acts > 0)).map(|r| r.rule.timeout).max() else { return vec![] };
        let end = Instant::now() + wait;
        loop {
            let broken = self.requests(phone);
            if !broken.is_empty() || Instant::now() >= end {
                return broken;
            }
            std::thread::sleep(AGAIN);
        }
    }

    fn requests(&mut self, phone: &mut dyn Eyes) -> Vec<(String, String)> {
        let mut out = vec![];
        for r in self.rules.iter_mut().filter(|r| !r.broken) {
            let Body::AtMost { n, request, per } = &r.rule.body else { continue };
            let may = n * per.as_ref().map_or(1, |_| r.acts);
            let got = phone.requests(&self.app, request, self.since);
            r.checked += usize::from(r.acts > 0 || !got.is_empty());
            if got.len() > may {
                r.broken = true;
                out.push((r.rule.name.clone(), format!("{} request(s), at most {may} allowed:\n{}", got.len(), got.join("\n"))));
            }
        }
        out
    }

    /// At the end of the run, whatever it came to
    pub fn finish(self, phone: &mut dyn Eyes) -> Vec<RuleResult> {
        if self.captured {
            let _ = phone.capture(&self.app, false);
        }
        let status = |r: &State| if r.broken { "broken" } else if r.checked > 0 { "held" } else { "unchecked" };
        self.rules.iter().map(|r| RuleResult { name: r.rule.name.clone(), status: status(r).into(), checked: r.checked }).collect()
    }
}

/// The same rules' results from several devices as one's
pub fn together(all: Vec<Vec<RuleResult>>) -> Vec<RuleResult> {
    let mut all = all.into_iter();
    let mut out = all.next().unwrap_or_default();
    for (a, b) in all.flat_map(|v| v.into_iter().enumerate().collect::<Vec<_>>()) {
        let to = &mut out[a];
        to.checked += b.checked;
        if b.status == "broken" || to.status == "unchecked" {
            to.status = b.status;
        }
    }
    out
}

/// A broken rule as a step's error
pub fn broken(name: &str, what: &str) -> String {
    format!("rule {name:?} is broken: {what}")
}

/// The rules' line of a report
pub fn line(rules: &[RuleResult]) -> String {
    let of = |s: &str| rules.iter().filter(|r| r.status == s).map(|r| format!("{:?}", r.name)).collect::<Vec<_>>();
    let (held, broken, un) = (of("held"), of("broken"), of("unchecked"));
    let mut v = vec![format!("{} held", held.len())];
    for (names, what) in [(broken, "broken"), (un, "never checked (nothing they speak of came up)")] {
        if !names.is_empty() {
            v.push(format!("{} {what}: {}", names.len(), names.join(", ")));
        }
    }
    format!("rules: {}\n", v.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax::El;
    use crate::flow::{run, Flow, Phone, Report, Setup};
    use serde_json::json;

    /// A shop: each tap shows the page of its name; `bad` pages lack the total; Pay sends `charges` requests
    #[derive(Default)]
    struct Shop {
        page: String,
        charges: usize,
        sent: Vec<String>,
        capture: Vec<bool>,
    }

    impl Eyes for Shop {
        fn look(&mut self) -> Result<Snapshot> {
            let el = |role: &str, label: &str| El { r: "e1".into(), role: role.into(), label: Some(label.into()), layer: "app".into(), enabled: true, ..Default::default() };
            let total = if self.page == "Bad Cart" { "Total: $-5.00" } else { "Total: $1,205.50" };
            Ok(Snapshot { front: vec!["com.x".into()], elements: vec![el("heading", &self.page), el("text", total)], screen: (400.0, 800.0), ..Default::default() })
        }
        fn requests(&mut self, _: &str, filter: &str, _: f64) -> Vec<String> {
            self.sent.iter().filter(|l| filter.split(' ').all(|w| l.contains(w))).cloned().collect()
        }
        fn capture(&mut self, _: &str, on: bool) -> Result<bool> {
            self.capture.push(on);
            Ok(false)
        }
    }

    impl Phone for Shop {
        fn taps(&mut self, _: (f64, f64), _: u32, _: std::time::Duration) -> Result<()> {
            bail!("no")
        }
        fn name(&self) -> String {
            "shop".into()
        }
        fn check(&self, _: &str, _: &Value) -> Result<()> {
            Ok(())
        }
        fn call(&mut self, tool: &str, args: &Value) -> Result<String> {
            if tool == "tap" {
                self.page = args["target"].as_str().unwrap_or("").into();
                if self.page == "Pay" {
                    self.sent.extend((0..self.charges).map(|i| format!("#{i} POST 200 /charge")));
                }
            }
            Ok("done".into())
        }
        fn screen(&mut self) -> String {
            self.page.clone()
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

    fn play(shop: &mut Shop, rule: Value, taps: &[&str]) -> Report {
        let f = Flow { name: "t".into(), setup: Setup { app: Some("com.x".into()), ..Default::default() }, steps: taps.iter().map(|t| json!({"tap": t})).collect(), rules: vec![rule] };
        run(&f, None, shop)
    }

    /// The step a rule broke at (None: it did not), and its status
    fn at(rule: Value, taps: &[&str]) -> (Option<usize>, String) {
        let r = play(&mut Shop { charges: 1, ..Default::default() }, rule, taps);
        assert!(r.failure.as_ref().is_none_or(|f| f.kind == "rule"), "{}", r.text());
        (r.failure.map(|f| f.step), r.rules[0].status.clone())
    }

    #[test]
    fn screens() {
        let total = json!({"name": "total", "when": "heading:Bad Cart", "always": {"target": "Total", "min": 0}, "timeout": 0});
        assert_eq!(at(total.clone(), &["Home", "Bad Cart", "Home"]), (Some(2), "broken".into()));
        assert_eq!(at(total, &["Home", "Cart"]), (None, "unchecked".into()));
        assert_eq!(at(json!({"always": {"target": "Total", "min": 1205, "max": 1206}}), &["Home", "Cart"]), (None, "held".into()));
        assert_eq!(at(json!({"never": "heading:Admin"}), &["Home", "Admin"]), (Some(2), "broken".into()));
    }

    #[test]
    fn over_time() {
        // never X before Y
        let login = json!({"never": "heading:Inbox", "until": "heading:Login"});
        assert_eq!(at(login.clone(), &["Home", "Inbox"]), (Some(2), "broken".into()));
        assert_eq!(at(login, &["Home", "Login", "Inbox"]), (None, "held".into()));
        // after a tap (by role or not), and after a screen
        let saved = |after: Value| json!({"after": after, "expect": {"target": "heading:Saved", "timeout": 0}});
        assert_eq!(at(saved(json!({"tap": "Save"})), &["Home", "button:Save"]), (Some(2), "broken".into()));
        assert_eq!(at(saved(json!({"tap": "Save"})), &["Home", "Saved"]), (None, "unchecked".into()));
        assert_eq!(at(saved(json!("heading:Saved")), &["Home", "Saved", "Home"]), (None, "held".into()));
        // X stays from one thing until another
        let stays = json!({"after": {"tap": "Lock"}, "always": {"target": "heading:Lock", "timeout": 0}, "until": "heading:Open"});
        assert_eq!(at(stays.clone(), &["Home", "Lock", "Open", "Home"]), (None, "held".into()));
        assert_eq!(at(stays, &["Lock", "Home"]), (Some(2), "broken".into()));
    }

    #[test]
    fn requests_per_tap() {
        let once = json!({"name": "one charge", "at_most": 1, "of": {"request": "POST /charge"}, "per": {"tap": "Pay"}, "timeout": 0});
        let mut good = Shop { charges: 1, ..Default::default() };
        let r = play(&mut good, once.clone(), &["Pay", "Home", "Pay"]);
        assert!(r.ok && good.capture == [true, false], "{}", r.text());
        assert_eq!(play(&mut Shop::default(), once.clone(), &["Home"]).rules[0].status, "unchecked");
        let r = play(&mut Shop { charges: 2, ..Default::default() }, once, &["Home", "Pay", "Home"]);
        let f = r.failure.clone().unwrap();
        assert_eq!((f.step, f.tool.as_str(), f.kind.as_str()), (2, "one charge", "rule"));
        assert!(r.text().contains("rules: 0 held; 1 broken: \"one charge\""), "{}", r.text());
    }

    #[test]
    fn a_rule_that_makes_no_sense_runs_nothing() {
        for bad in [json!({"always": "A", "never": "B"}), json!({"expect": "A"}), json!({"at_most": 1}), json!({"never": {"target": "A", "colour": "red"}}), json!({"name": "x"}), json!({"whenever": "A", "never": "B"})] {
            let r = play(&mut Shop::default(), bad.clone(), &["Home"]);
            assert_eq!(r.failure.map(|f| f.kind), Some("invalid".into()), "{bad}");
        }
    }
}
