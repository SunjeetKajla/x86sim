//! `x86sim flow run F --disturb leave,rotate` (MCP flow_run `disturb`): the same flow again with something happening
//! after every step that should change nothing (the app left and opened again, the phone turned and turned back). It
//! has to pass and to end on the same screen; if it does not, the step is found where the disturbance does it.
//!
//! Two plain runs come first: what differs between them changes by itself (a clock, an advertisement) and is left out.
//! So is what another plain run shows after the first difference: a slow change (the space left on the phone).
use crate::ax::{self, El, Snapshot};
use crate::ddmin;
use crate::flow::{Phone, Report};
use crate::json::Schema;
use crate::rules::Watch;
use crate::walk::digits;
use anyhow::{bail, ensure, Context, Result};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// How long a screen may take to be the expected one
const SAME: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 3 });
/// The most runs that look for the step
const TRIES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Leave,
    Lock,
    Rotate,
    TextSize,
    Dark,
    Memory,
    DoubleTap,
    Reopen,
}

type Calls = Vec<(&'static str, Value)>;

impl Kind {
    /// Every kind by its name; the last two change what many apps show, so `all` leaves them out
    pub const ALL: [(&'static str, Kind); 8] = [
        ("leave", Kind::Leave),
        ("lock", Kind::Lock),
        ("rotate", Kind::Rotate),
        ("text-size", Kind::TextSize),
        ("dark", Kind::Dark),
        ("memory", Kind::Memory),
        ("double-tap", Kind::DoubleTap),
        ("reopen", Kind::Reopen),
    ];

    /// Names with commas between them, or `all`
    pub fn list(s: &str) -> Result<Vec<Kind>> {
        let names = || Self::ALL.iter().map(|k| k.0).collect::<Vec<_>>().join(", ");
        let mut out = vec![];
        for n in s.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match Self::ALL.iter().find(|k| k.0 == n) {
                Some(k) => out.push(k.1),
                None if n == "all" => out.extend(Self::ALL[..6].iter().map(|k| k.1)),
                None => bail!("disturb: all or some of {}, not {n:?}", names()),
            }
        }
        ensure!(!out.is_empty(), "disturb: all or some of {}", names());
        Ok(out)
    }

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|k| k.1 == self).map_or("", |k| k.0)
    }

    /// The sim_ui setting it changes
    fn setting(self) -> Option<&'static str> {
        match self {
            Kind::TextSize => Some("content_size"),
            Kind::Dark => Some("appearance"),
            _ => None,
        }
    }

    /// That setting now ("": it changes none), by the tool `call`
    pub fn was(self, call: &mut dyn FnMut(&str, &Value) -> Result<String>) -> Result<String> {
        let Some(s) = self.setting() else { return Ok(String::new()) };
        let v: Value = serde_json::from_str(&call("sim_ui", &json!({"setting": s}))?)?;
        Ok(v["ui"].as_str().with_context(|| format!("sim_ui: no {s}"))?.to_string())
    }

    /// The tool calls that do it, and those that undo it. `was`: the setting before
    pub fn calls(self, app: &str, was: &str) -> (Calls, Calls) {
        let set = |v: &str| vec![("sim_ui", json!({"setting": self.setting(), "value": v}))];
        let turn = |to: &str| vec![("sim_orientation", json!({"set": to}))];
        let open = vec![("app_launch", json!({"bundle_id": app, "watch_s": 0}))];
        match self {
            Kind::Leave => (vec![("press", json!({"button": "home"}))], open),
            Kind::Lock => (vec![("sim_system", json!({"action": "lock"}))], vec![("sim_system", json!({"action": "unlock"}))]),
            Kind::Rotate => (turn("landscapeLeft"), turn("portrait")),
            Kind::TextSize => (set(if was == "accessibility-extra-large" { "large" } else { "accessibility-extra-large" }), set(was)),
            Kind::Dark => (set(if was == "dark" { "light" } else { "dark" }), set(was)),
            Kind::Memory => (vec![("sim_memory_warning", json!({}))], vec![]),
            Kind::DoubleTap => (vec![], vec![]),
            Kind::Reopen => (vec![("app_terminate", json!({"bundle_id": app, "after": "none"}))], open),
        }
    }
}

/// Until nothing moves
pub fn still() -> (&'static str, Value) {
    ("wait", json!({"still": true, "seconds": 3, "after": "none"}))
}

/// A disturbance of one run
pub struct Twist {
    pub kind: Kind,
    /// only after these steps (their numbers in the report); none: after every one
    pub at: Option<Vec<usize>>,
    /// the setting it changes, as it was
    was: String,
}

impl Twist {
    pub fn new(kind: Kind, phone: &mut (impl Phone + ?Sized)) -> Result<Twist> {
        Ok(Twist { kind, at: None, was: kind.was(&mut |tool, a| phone.call(tool, a))? })
    }

    fn at(&self, step: usize) -> bool {
        self.at.as_ref().is_none_or(|a| a.contains(&step))
    }

    /// Whether the tap of this step is made twice
    pub fn doubles(&self, step: usize) -> bool {
        self.kind == Kind::DoubleTap && self.at(step)
    }

    /// Does it after a step, and undoes it. The rules are looked at in between and after it. Answers the kind of
    /// failure, whose (a rule's or the disturbance's name) and what
    pub fn after(&self, step: usize, app: &str, phone: &mut dyn Phone, watch: &mut Watch) -> Option<(&'static str, String, String)> {
        if !self.at(step) || self.kind == Kind::DoubleTap {
            return None;
        }
        let (there, back) = self.kind.calls(app, &self.was);
        let mut go = |calls: &Calls| calls.iter().chain([&still()]).find_map(|(tool, a)| Some(("disturb", self.kind.name().to_string(), format!("{tool}: {:#}", phone.call(tool, a).err()?))));
        if let Some(e) = go(&there) {
            go(&back);
            return Some(e);
        }
        let wrong = watch.step(None, phone).into_iter().next();
        let mut go = |calls: &Calls| calls.iter().chain([&still()]).find_map(|(tool, a)| Some(("disturb", self.kind.name().to_string(), format!("{tool}: {:#}", phone.call(tool, a).err()?))));
        let failed = if back.is_empty() { None } else { go(&back) };
        let broken = |(rule, what): (String, String), when: &str| ("rule", rule.clone(), crate::rules::broken(&rule, &format!("{what} ({when} {})", self.kind.name())));
        wrong.map(|w| broken(w, "during")).or(failed).or_else(|| watch.step(None, phone).into_iter().next().map(|w| broken(w, "after")))
    }
}

/// A tap made twice in quick succession, as an impatient finger does
pub fn tap_twice(args: &Value, phone: &mut dyn Phone) -> Result<String> {
    let at = match args["target"].as_str() {
        Some(t) => {
            let s = phone.look()?;
            let e = ax::find(&s, t)?;
            if e.offscreen {
                return phone.call("tap", args);
            }
            e.center(s.screen)
        }
        None => (args["x"].as_f64().context("tap: a target, or x and y")?, args["y"].as_f64().unwrap_or(0.0)),
    };
    phone.taps(at, 2, Duration::from_millis(80))?;
    let (tool, a) = still();
    phone.call(tool, &a)
}

/// What a screen shows: on it, and also what is scrolled away
#[derive(Debug, Clone, Default)]
pub struct Seen {
    on: BTreeSet<String>,
    all: BTreeSet<String>,
}

impl Seen {
    pub fn of(s: &Snapshot) -> Seen {
        let text = |e: &El| {
            let q = |t: &Option<String>| t.as_deref().filter(|t| !t.trim().is_empty()).map(|t| format!(" {}", ax::quote(t))).unwrap_or_default();
            format!("{}{}{}{}", e.role, q(&e.label), q(&e.value), if e.selected { " [selected]" } else { "" })
        };
        // (not the keyboard: it goes when the app is left; nor what another process draws, as iOS's widget renderer)
        let its = || s.elements.iter().filter(|e| e.layer == "app" && s.front.first() == Some(&e.app) && !e.of_keyboard() && !e.ocr && (e.label.is_some() || e.value.is_some()));
        Seen { on: its().filter(|e| !e.offscreen).map(text).collect(), all: its().map(text).collect() }
    }

    /// What `now` lacks of this, and what it has besides
    pub fn against(&self, now: &Seen) -> (Vec<String>, Vec<String>) {
        (self.on.difference(&now.all).cloned().collect(), now.on.difference(&self.all).cloned().collect())
    }
}

/// How one disturbance went
#[derive(Debug, Clone, Default, Serialize, JsonSchema, PartialEq)]
pub struct Disturbance {
    /// leave, lock, rotate, text-size, dark, memory, double-tap or reopen
    pub kind: String,
    /// it made no difference
    pub ok: bool,
    /// the steps it has to come after to make the difference
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<usize>,
    /// how the flow failed, when it did not get to its end
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// on the last screen of the plain run only
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<String>,
    /// on the last screen of the disturbed run only
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub came: Vec<String>,
    pub runs: usize,
}

/// `x86sim flow run F --disturb KINDS --json`, MCP flow_run with `disturb`: whether each disturbance made a difference
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct Disturbed {
    pub schema: Schema<1>,
    pub flow: String,
    pub phone: String,
    /// the flow passes, and nothing made a difference
    pub ok: bool,
    pub ms: u64,
    /// how the plain run failed: then nothing else ran
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// what was different between the two plain runs: left out
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes_by_itself: Vec<String>,
    pub disturbances: Vec<Disturbance>,
}

/// Runs a flow (`run`) plainly twice, then once per kind with the disturbance after every step, and looks for the step
/// when that makes a difference. `say` hears each result
pub fn disturb<P: Phone + ?Sized>(kinds: &[Kind], phone: &mut P, run: &dyn Fn(Option<&Twist>, &mut P) -> Report, say: &mut dyn FnMut(&str)) -> Result<Disturbed> {
    let t0 = Instant::now();
    let first = run(None, phone);
    let mut out = Disturbed { flow: first.flow.clone(), phone: first.phone.clone(), ..Default::default() };
    let plain = if first.ok { Seen::of(&phone.look()?) } else { Seen::default() };
    let second = if first.ok { run(None, phone) } else { first };
    if !second.ok {
        out.failure = Some(how(&second));
        say(&format!("the flow fails without any disturbance: {}", how(&second)));
        out.ms = t0.elapsed().as_millis() as u64;
        return Ok(out);
    }
    let (lost, came) = plain.against(&Seen::of(&phone.look()?));
    let own: BTreeSet<String> = lost.into_iter().chain(came).collect();
    // (a clock shows yet another time in the next run)
    let alike: RefCell<BTreeSet<String>> = RefCell::new(own.iter().map(|o| digits(o)).collect());
    let by_itself = |l: &String| alike.borrow().contains(&digits(l));
    say(&format!("two plain runs pass ({:.1} s each){}", second.ms as f64 / 1000.0, if own.is_empty() { String::new() } else { format!("; changes by itself: {}", own.iter().cloned().collect::<Vec<_>>().join(", ")) }));
    out.changes_by_itself = own.into_iter().collect();
    // (a command that runs others has no number of its own to disturb: they have)
    let steps: Vec<usize> = second.steps.iter().filter(|s| s.status == "passed").map(|s| s.n).collect();
    for kind in kinds {
        let mut twist = Twist::new(*kind, phone)?;
        let mut runs = 0;
        // the difference a run with this disturbance ends with
        let mut trial = |at: Option<Vec<usize>>, phone: &mut P| -> Result<Option<Disturbance>> {
            twist.at = at;
            runs += 1;
            let r = run(Some(&twist), phone);
            if !r.ok {
                return Ok(Some(Disturbance { failure: Some(how(&r)), ..Default::default() }));
            }
            let end = Instant::now() + SAME;
            loop {
                let (mut lost, mut came) = plain.against(&Seen::of(&phone.look()?));
                lost.retain(|l| !by_itself(l));
                came.retain(|l| !by_itself(l));
                if lost.is_empty() && came.is_empty() {
                    return Ok(None);
                }
                if Instant::now() >= end {
                    return Ok(Some(Disturbance { lost, came, ..Default::default() }));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        };
        let mut first = trial(None, phone)?;
        if let Some(d) = first.as_mut().filter(|d| d.failure.is_none()) {
            if run(None, phone).ok {
                let (lost, came) = plain.against(&Seen::of(&phone.look()?));
                for l in lost.into_iter().chain(came).filter(|l| !by_itself(l)) {
                    alike.borrow_mut().insert(digits(&l));
                    out.changes_by_itself.push(l);
                }
            }
            d.lost.retain(|l| !by_itself(l));
            d.came.retain(|l| !by_itself(l));
        }
        let mut d = match first.filter(|d| d.failure.is_some() || !d.lost.is_empty() || !d.came.is_empty()) {
            None => Disturbance { ok: true, ..Default::default() },
            Some(all) => {
                let mut by: BTreeMap<Vec<usize>, Disturbance> = BTreeMap::new();
                let small = ddmin::ddmin(steps.len(), TRIES, |s| {
                    let at: Vec<usize> = s.iter().map(|i| steps[*i]).collect();
                    let d = trial(Some(at.clone()), phone)?;
                    let differs = d.is_some();
                    by.extend(d.map(|d| (at, d)));
                    Ok(differs)
                })?;
                let at: Vec<usize> = small.keep.iter().map(|i| steps[*i]).collect();
                Disturbance { steps: at.clone(), ..by.remove(&at).unwrap_or(all) }
            }
        };
        (d.kind, d.runs) = (kind.name().into(), runs);
        say(&d.line());
        out.disturbances.push(d);
    }
    out.ok = out.disturbances.iter().all(|d| d.ok);
    out.ms = t0.elapsed().as_millis() as u64;
    Ok(out)
}

/// How a run failed, in a line
fn how(r: &Report) -> String {
    r.failure.as_ref().map_or(String::new(), |f| f.line())
}

impl Disturbance {
    fn line(&self) -> String {
        if self.ok {
            return format!("  ok    {}", self.kind);
        }
        let nums = self.steps.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
        let list = |what: &str, v: &[String]| if v.is_empty() { String::new() } else { format!("\n          {what} {}", v.iter().take(6).cloned().collect::<Vec<_>>().join(", ")) };
        format!(
            "  DIFF  {} after step{} {nums} ({} run(s)){}{}{}",
            self.kind,
            if self.steps.len() == 1 { "" } else { "s" },
            self.runs,
            self.failure.as_ref().map(|f| format!("\n          fails at {f}")).unwrap_or_default(),
            list("lost:", &self.lost),
            list("came:", &self.came)
        )
    }
}

impl Disturbed {
    /// The reports of several devices, each with some of the kinds, as one
    pub fn together(all: Vec<Disturbed>, order: &[Kind]) -> Disturbed {
        let mut out = Disturbed { ok: all.iter().all(|d| d.ok), ms: all.iter().map(|d| d.ms).max().unwrap_or(0), failure: all.iter().find_map(|d| d.failure.clone()), ..Default::default() };
        let own: BTreeSet<String> = all.iter().flat_map(|d| d.changes_by_itself.clone()).collect();
        out.changes_by_itself = own.into_iter().collect();
        for d in all {
            out.phone += &format!("{}{}", if out.phone.is_empty() { "" } else { ", " }, d.phone);
            out.flow = d.flow;
            out.disturbances.extend(d.disturbances);
        }
        out.disturbances.sort_by_key(|d| order.iter().position(|k| k.name() == d.kind));
        out
    }

    /// The last line for people
    pub fn summary(&self) -> String {
        let bad = self.disturbances.iter().filter(|d| !d.ok).count();
        match &self.failure {
            Some(_) => "nothing was disturbed\n".into(),
            None if bad == 0 => format!("passed: {} disturbance(s) made no difference ({:.1} s)\n", self.disturbances.len(), self.ms as f64 / 1000.0),
            None => format!("FAILED: {bad} of {} disturbance(s) made a difference ({:.1} s)\n", self.disturbances.len(), self.ms as f64 / 1000.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{self, Flow, Setup};
    use crate::rules::Eyes;

    /// A note that is gone when the app was left, a counter each tap adds to, a clock that runs, a version that does not
    /// show in landscape, and space that is less from the third run on
    #[derive(Default)]
    struct Notes {
        note: String,
        count: usize,
        looks: usize,
        wide: bool,
        away: bool,
        runs: usize,
    }

    impl Eyes for Notes {
        fn look(&mut self) -> Result<Snapshot> {
            self.looks += 1;
            let el = |role: &str, label: String| El { role: role.into(), label: Some(label), layer: "app".into(), app: "com.x".into(), enabled: true, frame: [0.0, 0.0, 10.0, 10.0], ..Default::default() };
            let mut elements = vec![el("text", format!("Note: {}", self.note)), el("text", format!("Count {}", self.count)), el("text", format!("Time {}", self.looks)), el("button", "Add".into()), el("text", if self.runs < 3 { "Space 777.2 GB" } else { "Space 777.1 GB" }.into())];
            elements.extend((!self.wide).then(|| el("text", "Version 1".into())));
            Ok(Snapshot { front: vec![if self.away { "home" } else { "com.x" }.into()], elements, screen: (400.0, 800.0), ..Default::default() })
        }
        fn requests(&mut self, _: &str, _: &str, _: f64) -> Vec<String> {
            vec![]
        }
        fn capture(&mut self, _: &str, _: bool) -> Result<bool> {
            Ok(true)
        }
    }

    impl Phone for Notes {
        fn name(&self) -> String {
            "notes".into()
        }
        fn check(&self, _: &str, _: &Value) -> Result<()> {
            Ok(())
        }
        fn call(&mut self, tool: &str, a: &Value) -> Result<String> {
            match tool {
                "app_terminate" => *self = Notes { looks: self.looks, runs: self.runs + 1, ..Default::default() },
                "app_launch" => self.away = false,
                "press" => (self.note, self.away) = (String::new(), true),
                "type" => self.note = a["text"].as_str().unwrap_or("").into(),
                "tap" => self.count += 1,
                "sim_orientation" => self.wide = a["set"] != "portrait",
                "expect" => ensure!(self.note == "milk", "FAIL: no milk"),
                "sim_ui" => return Ok(json!({"ui": "large"}).to_string()),
                _ => {}
            }
            Ok("ok".into())
        }
        fn taps(&mut self, _: (f64, f64), n: u32, _: Duration) -> Result<()> {
            self.count += n as usize;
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

    fn of(steps: Vec<Value>, rules: Vec<Value>, kinds: &str) -> Disturbed {
        let f = Flow { name: "t".into(), setup: Setup { app: Some("com.x".into()), ..Default::default() }, steps, rules };
        disturb(&Kind::list(kinds).unwrap(), &mut Notes::default(), &|t, p| flow::run_with(&f, None, t, p), &mut |_| {}).unwrap()
    }

    #[test]
    fn finds_the_step_a_disturbance_spoils() {
        let steps = vec![json!({"tap": "Add"}), json!({"type": "milk"}), json!({"tap": "Add"})];
        let d = of(steps, vec![], "leave,text-size,double-tap");
        assert!(!d.ok && !d.changes_by_itself.is_empty() && d.failure.is_none());
        let [leave, size, twice] = &d.disturbances[..] else { panic!() };
        // (after the last step it is enough, but so it is after the second: one of them)
        assert!(!leave.ok && leave.steps.len() == 1 && leave.steps[0] >= 2, "{leave:?}");
        assert_eq!((leave.lost.as_slice(), leave.came.as_slice()), (&["text \"Note: milk\"".to_string()][..], &["text \"Note: \"".to_string()][..]));
        assert!(size.ok && size.runs == 1);
        assert!(d.changes_by_itself.iter().any(|c| c.contains("777")), "{:?}", d.changes_by_itself);
        assert!(!twice.ok && twice.came == ["text \"Count 3\""], "{twice:?}");
    }

    #[test]
    fn a_later_step_that_fails_is_a_difference() {
        let d = of(vec![json!({"type": "milk"}), json!({"expect": "milk"})], vec![], "leave");
        assert_eq!(d.disturbances[0].steps, [1]);
        assert!(d.disturbances[0].failure.as_ref().unwrap().contains("no milk"));
        // one that fails anyway is not disturbed
        assert!(of(vec![json!({"expect": "milk"})], vec![], "leave").failure.is_some());
    }

    #[test]
    fn rules_hold_during_it() {
        // in landscape the version is missing; afterwards all is as before
        let steps = || vec![json!({"tap": "Add"})];
        // (the space that is less by now is no difference either)
        assert!(of(steps(), vec![], "rotate").ok);
        let d = of(steps(), vec![json!({"name": "version", "always": {"target": "Version", "timeout": 0}})], "rotate,leave");
        assert!(d.disturbances[0].failure.as_ref().unwrap().contains("during rotate"), "{d:?}");
        assert!(d.disturbances[1].ok, "another app in front is not the app's screen");
    }
}
