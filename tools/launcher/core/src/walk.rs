//! `x86sim walk`: goes through an app by itself and draws the map of its screens. Breadth first, from the app's first
//! screen: every control of a screen is tapped once, what comes up is recognised as a screen seen before or added as a
//! new one, and the way back is found. No model and no script: labels and roles from the screen reader (ax.rs) decide.
//!
//! - The map file is also the checkpoint: a control not tried yet is `todo`, it is written after every tap, and a walk
//!   given the same file goes on from there.
//! - What could change or destroy something is left alone ([`DENY`], switches, fields, the system's own alerts), and
//!   the map says why. Fields that [`Limits::inputs`] has a text for are filled in; the map never holds the text.
//! - Rules ([`crate::rules`]) are looked at after every tap; a broken one is noted with its way and the walk goes on.
//! - Several devices share one walk ([`walk`]): each works on a copy of the map and puts what it found into the shared one
//!   after every tap, where a control is taken by one device at a time.
//! - A screen nothing leads out of (no control, no back button, no swipe) is a dead end.
//! - A crash is an edge of the map as any other: the shortest way to it is a flow file ([`Map::flow`]), which
//!   `x86sim flow run` repeats and `flow shrink` cuts down.
use crate::ax::{self, After, El, Snapshot};
use crate::axact::{FillField, Submit};
use crate::disturb::{self, Kind, Seen};
use crate::flow::{Flow, Setup};
use crate::instance::Instance;
use crate::json::Schema;
use crate::rules::{self, Act, Eyes, RuleResult, Watch};
use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Words of a control's label that keep it from being tapped (whole words, any case)
pub const DENY: &[&str] = &[
    "apply", "block", "buy", "call", "checkout", "clear", "confirm", "deactivate", "delete", "dial", "disable", "discard", "donate", "download", "emergency", "erase", "forget", "format", "install", "invite", "log out",
    "order", "pay", "place", "post", "power off", "publish", "purchase", "remove", "report", "reset", "restart", "restore", "send", "shut down", "sign out", "sos", "submit", "subscribe", "transfer", "turn off", "uninstall",
    "unpair", "unsubscribe", "withdraw",
];
/// The answers to a system alert that give nothing away
const REFUSE: &[&str] = &["don’t allow", "don't allow", "not now", "cancel", "close", "later", "dismiss"];
/// Controls that lead back: they are the walk's way back, not a way to somewhere
const BACK: &[&str] = &["back", "close", "cancel"];
/// How far a new screen is scrolled to read all of it, in steps of most of a screen
const SCROLLS: usize = 6;

/// An app's screens and the ways between them (`x86sim walk --json`, the map file)
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Map {
    pub schema: Schema<1>,
    /// the app's bundle id
    pub app: String,
    /// in the order they were found; the first is the app's first screen
    pub screens: Vec<Screen>,
    /// the rules that were broken, where it showed
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken: Vec<Broken>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Broken {
    /// the rule's name; "undisturbed by leave" (rotate, ...) of a screen that was not the same after it
    pub rule: String,
    /// what was there instead
    pub what: String,
    /// the screen (its id) a control was tapped on, or that a disturbance changed; none: the app's start
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// the control's target
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Screen {
    /// s1, s2, ...
    pub id: String,
    /// its first heading, else the control that led to it
    pub title: String,
    /// taps from the first screen when it was found
    pub depth: usize,
    /// what it is recognised by: its elements' roles and labels, digits as #, no values
    pub keys: BTreeSet<String>,
    pub controls: Vec<Control>,
    /// the button or swipe that leads back, and where it did when the walk took it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Control>,
    /// nothing leads out of it but starting the app again
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dead_end: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Control {
    /// what `x86sim tap` takes: `button:General`, or `id:...` for one without a label
    pub target: String,
    /// it showed only after scrolling down
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub below: bool,
    pub result: Outcome,
}

/// What came of a control
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// not tried yet
    #[default]
    Todo,
    /// the screen (its id) that was up after the tap; its own: it stayed
    Screen(String),
    /// another app came up (its bundle id)
    App(String),
    /// a field: a text given for it is typed before another control of its screen is tapped
    Filled,
    /// the app crashed (the crash record)
    Crash(String),
    /// not tapped, and why
    Skipped(String),
    /// the tap could not be made, and why
    Failed(String),
}

/// How far a walk goes
#[derive(Debug, Clone)]
pub struct Limits {
    pub screens: usize,
    pub depth: usize,
    pub controls: usize,
    pub time: Duration,
    /// words left alone besides [`DENY`], and words of it that are allowed
    pub deny: Vec<String>,
    pub allow: Vec<String>,
    /// fields by their label (or id:...) and what to type into them; `*`: into any other
    pub inputs: Vec<(String, String)>,
    /// switches are tapped too, and back again
    pub switches: bool,
    /// done and undone on each new screen, which should be the same after it
    pub disturb: Vec<Kind>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { screens: 50, depth: 4, controls: 40, time: Duration::from_secs(600), deny: vec![], allow: vec![], inputs: vec![], switches: false, disturb: vec![] }
    }
}

/// What a walk needs of the app on its phone
pub trait App: Eyes {
    /// The app from its start: its first screen
    fn start(&mut self) -> Result<Snapshot>;
    /// A tap on exactly this control: the screen after it
    fn tap(&mut self, c: &Control) -> Result<Snapshot>;
    /// One of the agent tools on its phone ([`crate::flow::Phone::call`])
    fn call(&mut self, tool: &str, args: &Value) -> Result<String>;
    /// Types into the fields (target, text) that don't hold it yet
    fn fill(&mut self, fields: &[(String, String)]) -> Result<()>;
    /// The screen scrolled down by most of a screen; None: it was at its end
    fn scroll(&mut self) -> Result<Option<Snapshot>>;
    /// The way out of a page or sheet that no button shows: the `n`th gesture to try, its name and the screen after it
    fn leave(&mut self, n: usize) -> Option<(&'static str, Snapshot)>;
    /// The app's newest crash record
    fn crash(&mut self) -> Option<String>;
    /// An error when its device is gone: what failed on it says nothing of the app then
    fn here(&self) -> Result<()>;
}

/// An app on a device; the agent tools are the binary's
pub struct Device<'a>(pub &'a Instance, pub &'a str, pub &'a mut (dyn FnMut(&str, &Value) -> Result<String> + Send));

impl AsRef<Instance> for Device<'_> {
    fn as_ref(&self) -> &Instance {
        self.0
    }
}

impl Device<'_> {
    /// The screen with this app first of those in front (Vision Pro has several side by side)
    fn mine(&self, mut s: Snapshot) -> Snapshot {
        s.front.sort_by_key(|a| a != self.1);
        s
    }
}

impl App for Device<'_> {
    fn start(&mut self) -> Result<Snapshot> {
        ax::terminate(self.0, self.1, After::None)?;
        ax::launch_env(self.0, self.1, &[], &[], Duration::ZERO, After::Full)?.screen.map(|s| self.mine(s)).context("no screen after the launch")
    }

    fn tap(&mut self, c: &Control) -> Result<Snapshot> {
        // exactly this one, by its ref: a target's looser match ("Close" is "Close All") could be a denied control
        let find = |s: &Snapshot| s.elements.iter().find(|e| !e.offscreen && !e.covered && target(e).as_ref() == Some(&c.target)).map(|e| format!("@{}", e.r));
        let mut s = self.mine(ax::snapshot(self.0, ax::SnapOpts::default())?);
        let mut moved = false;
        for dir in if c.below { ["down", "up"] } else { ["up", "down"] } {
            for _ in 0..3 * SCROLLS {
                if find(&s).is_some() {
                    break;
                }
                let Some(next) = ax::read_on(self.0, dir)? else { break };
                s = self.mine(next);
                moved = true;
            }
        }
        // (a page read from end to end does not have it; one that did not move may be another app's view, for a finger)
        if find(&s).is_none() && !moved {
            let to = |dir| ax::scroll_to(self.0, &c.target, dir, 2, After::Full);
            s = self.mine(to("down").or_else(|_| to("up"))?.screen.context("no screen after scrolling")?);
        }
        let says = |s: &Snapshot| s.elements.iter().filter(|e| e.layer != "status").map(|e| (e.role.clone(), e.label.clone(), e.value.clone(), e.selected)).collect::<BTreeSet<_>>();
        let tap = |s: &Snapshot| ax::tap(self.0, &find(s).with_context(|| format!("{} is not on the screen", c.target))?, 0, After::Full)?.screen.map(|s| self.mine(s)).context("no screen after the tap");
        let now = tap(&s)?;
        if now.front != s.front || says(&now) != says(&s) {
            return Ok(now);
        }
        // nothing changed: a bar floating beside it may take touches beyond its edge. Once more, nearer the middle
        let low = now.elements.iter().find(|e| target(e).as_ref() == Some(&c.target)).is_some_and(|e| e.frame[1] > now.screen.1 / 2.0);
        let moved = ax::scroll(self.0, if low { "down" } else { "up" }, 0.3, None, After::Full).ok().and_then(|r| r.screen);
        moved.filter(|m| find(m).is_some()).map_or(Ok(now), |m| tap(&m))
    }

    fn call(&mut self, tool: &str, args: &Value) -> Result<String> {
        (self.2)(tool, args)
    }

    fn fill(&mut self, fields: &[(String, String)]) -> Result<()> {
        let s = ax::snapshot(self.0, ax::SnapOpts::default())?;
        // (a password shows as many dots as it has letters)
        let holds = |e: &El, t: &str| e.value.as_deref().is_some_and(|v| v == t || (e.role == "securefield" && v.chars().count() == t.chars().count()));
        let has = |to: &str, t: &str| s.elements.iter().any(|e| target(e).as_deref() == Some(to) && holds(e, t));
        let todo: Vec<FillField> = fields.iter().filter(|(to, t)| !has(to, t)).map(|(to, t)| FillField { target: to.clone(), text: t.clone(), clear: None }).collect();
        if !todo.is_empty() {
            crate::axact::fill(self.0, &todo, &Submit::None, After::None)?;
        }
        Ok(())
    }

    fn scroll(&mut self) -> Result<Option<Snapshot>> {
        let before = keys(&ax::snapshot(self.0, ax::SnapOpts::default())?);
        let s = match ax::read_on(self.0, "down")? {
            Some(s) => s,
            // a page may still be loading what makes it long
            None => {
                std::thread::sleep(Duration::from_millis(400));
                let Some(s) = ax::read_on(self.0, "down")? else { return Ok(None) };
                s
            }
        };
        if keys(&s) != before {
            return Ok(Some(self.mine(s)));
        }
        // what moved is not in sight (the list under a sheet): with a finger then
        let s = ax::scroll(self.0, "down", 1.1, None, After::Full).ok().and_then(|r| r.screen);
        Ok(s.filter(|s| keys(s) != before).map(|s| self.mine(s)))
    }

    fn leave(&mut self, n: usize) -> Option<(&'static str, Snapshot)> {
        let (w, h) = ax::snapshot(self.0, ax::SnapOpts::default()).ok()?.screen;
        let (name, from, to) = *[("swipe from the left edge", (1.0, h * 0.5), (w * 0.9, h * 0.5)), ("pull down", (w * 0.5, h * 0.15), (w * 0.5, h * 0.95))].get(n)?;
        let s = ax::swipe(self.0, from, to, 250, After::Full).ok()?.screen?;
        Some((name, self.mine(s)))
    }

    fn here(&self) -> Result<()> {
        anyhow::ensure!(crate::devlife::running(&self.0.dir), "{} stopped", self.0.name);
        Ok(())
    }

    fn crash(&mut self) -> Option<String> {
        crate::devctl::crash_mark(&self.0.dir, self.1).map(|p| p.display().to_string())
    }
}

/// The elements of the app in front, and an alert over it; not what another process shows in it, not the keyboard
fn parts(s: &Snapshot) -> impl Iterator<Item = &El> {
    s.elements.iter().filter(|e| (e.layer == "system" || (e.layer == "app" && s.front.first() == Some(&e.app))) && !e.ocr && !e.of_keyboard())
}

fn label(e: &El) -> &str {
    e.label.as_deref().map(str::trim).unwrap_or("")
}

/// How a control is named: by its role and label, else by its identifier
fn target(e: &El) -> Option<String> {
    match (label(e), e.id.as_deref()) {
        ("", None | Some("")) => None,
        ("", Some(id)) => Some(format!("id:{id}")),
        (l, _) => Some(format!("{}:{l}", e.role)),
    }
}

fn is_back(e: &El) -> bool {
    e.id.as_deref() == Some("BackButton") || BACK.contains(&label(e).to_lowercase().as_str())
}

fn title(s: &Snapshot) -> &str {
    parts(s).filter(|e| e.role == "heading").min_by(|a, b| a.frame[1].total_cmp(&b.frame[1])).map(label).unwrap_or("")
}

/// A text with each number as one #: "$1,205.50" and "$7.50" are alike
pub(crate) fn digits(s: &str) -> String {
    let num = |c: char| c.is_numeric() || c == '#';
    let (mut o, mut rest) = (String::new(), s.chars().peekable());
    while let Some(c) = rest.next() {
        if !num(c) {
            o.push(c);
            continue;
        }
        if !o.ends_with('#') {
            o.push('#');
        }
        let mut next = rest.clone();
        if next.next().is_some_and(|c| matches!(c, '.' | ',')) && next.next().is_some_and(num) {
            rest.next();
        }
    }
    o
}

fn keys(s: &Snapshot) -> BTreeSet<String> {
    let of = |e: &El| {
        let name = digits(if label(e).is_empty() { e.id.as_deref().unwrap_or("") } else { label(e) });
        (!name.is_empty()).then(|| format!("{}{} {name}", e.role, if e.selected { "*" } else { "" }))
    };
    parts(s).filter_map(of).collect()
}

/// Left alone only because it could not be tapped then
fn is_off(c: &Control) -> bool {
    matches!(&c.result, Outcome::Skipped(w) if w == "disabled")
}

/// Why a control is not tapped, if it is not
fn skip(e: &El, lim: &Limits) -> Option<String> {
    let l = label(e).to_lowercase();
    if e.layer == "system" && !REFUSE.contains(&l.as_str()) {
        return Some("the system's".into());
    }
    if !e.enabled {
        return Some("disabled".into());
    }
    if e.web {
        return Some("web page".into());
    }
    if !matches!(e.role.as_str(), "button" | "link" | "cell" | "tab" | "icon" | "node" | "element") && !(lim.switches && e.role == "switch") {
        return Some("not a button".into());
    }
    let words = format!(" {} ", l.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "));
    let own = lim.deny.iter().map(String::as_str);
    let word = DENY.iter().copied().filter(|w| !lim.allow.iter().any(|a| a.eq_ignore_ascii_case(w))).chain(own).find(|w| words.contains(&format!(" {} ", w.to_lowercase())));
    word.map(|w| format!("could change something ({w})"))
}

/// What to type into the field `to` (its target)
fn input<'a>(inputs: &'a [(String, String)], to: &str) -> Option<&'a str> {
    let name = if to.starts_with("id:") { to } else { to.split_once(':').map_or(to, |x| x.1) };
    let of = |n: &str| inputs.iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(n)).map(|x| x.1.as_str());
    of(name).or_else(|| of("*"))
}

/// The texts of an inputs file: a table (TOML, or JSON by the extension) of fields and what to type into them
pub fn inputs(path: &Path) -> Result<Vec<(String, String)>> {
    let read = || -> Result<Vec<(String, String)>> {
        let text = std::fs::read_to_string(path)?;
        let t: serde_json::Map<String, Value> = if crate::flow::is_toml(path) { toml::from_str(&text)? } else { serde_json::from_str(&text)? };
        let one = |(k, v): (String, Value)| match v {
            Value::String(s) => Ok((k, s)),
            Value::Number(n) => Ok((k, n.to_string())),
            _ => anyhow::bail!("{k}: a text, not {v}"),
        };
        t.into_iter().map(one).collect()
    };
    read().with_context(|| format!("inputs: {}", path.display()))
}

impl Screen {
    /// Its heading as [`keys`] has it; "": its title is not one
    fn heading(&self) -> String {
        let t = digits(&self.title);
        if self.keys.contains(&format!("heading {t}")) { t } else { String::new() }
    }

    /// How much a screen with the heading `t` and the keys `k` is this one, if it is. One title: most of the smaller
    /// set is in the other (a list scrolled, still loading, or another item's page); else nearly everything is the same.
    fn likeness(&self, t: &str, k: &BTreeSet<String>) -> Option<f64> {
        let (both, less) = (self.keys.intersection(k).count() as f64, self.keys.len().min(k.len()).max(1));
        let mut titles = self.keys.iter().filter_map(|h| h.strip_prefix("heading ")).peekable();
        // (without a title, a few elements say too little: an empty page has a back button too)
        let same = if t.is_empty() { titles.peek().is_none() && less > 4 } else { titles.any(|h| h == t) };
        let (part, all) = (both / less as f64, both / self.keys.union(k).count().max(1) as f64);
        ((same && part >= 0.7) || all >= 0.85).then_some(all)
    }

    /// What says that this screen is up, and not `other`: its heading, else an element only it has
    fn sign(&self, other: Option<&Screen>) -> Option<String> {
        if !self.heading().is_empty() {
            return Some(format!("heading:{}", self.title));
        }
        let own = |k: &&String| !k.contains('#') && other.is_none_or(|o| !o.keys.contains(*k));
        let (role, label) = self.keys.iter().find(own)?.split_once(' ')?;
        Some(format!("{}:{label}", role.trim_end_matches('*')))
    }
}

impl Map {
    pub fn load(path: &Path) -> Result<Map> {
        let read = || -> Result<Map> { Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?) };
        let mut m = read().with_context(|| format!("map: {}", path.display()))?;
        // (an older map has a # per digit)
        for s in &mut m.screens {
            s.keys = s.keys.iter().map(|k| digits(k)).collect();
        }
        Ok(m)
    }

    /// Written beside and moved into place: a walk stopped meanwhile leaves the last one whole
    pub fn write(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)? + "\n").and_then(|()| std::fs::rename(&tmp, path)).with_context(|| format!("map: {}", path.display()))
    }

    /// The screen this is, if it was seen before
    fn known(&self, s: &Snapshot) -> Option<usize> {
        self.like(&digits(title(s)), &keys(s))
    }

    /// The screen most like one with the heading `t` and the keys `k`
    fn like(&self, t: &str, k: &BTreeSet<String>) -> Option<usize> {
        self.screens.iter().enumerate().filter_map(|(i, x)| Some((i, x.likeness(t, k)?))).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
    }

    /// What another copy of this map, made when it had `base` screens, has found since: its new screens (one that is
    /// here by now is that one), what came of controls, ways back and broken rules. Answers where its screens are here
    fn take_in(&mut self, from: &Map, base: usize) -> Vec<usize> {
        let at: Vec<usize> = from.screens.iter().enumerate().map(|(i, s)| {
            if i < base {
                return i;
            }
            self.like(&s.heading(), &s.keys).unwrap_or_else(|| {
                let id = format!("s{}", self.screens.len() + 1);
                self.screens.push(Screen { id, controls: s.controls.iter().map(|c| Control { result: if matches!(c.result, Outcome::Filled | Outcome::Skipped(_)) { c.result.clone() } else { Outcome::Todo }, ..c.clone() }).collect(), back: None, ..s.clone() });
                self.screens.len() - 1
            })
        }).collect();
        let ids: HashMap<&str, String> = from.screens.iter().zip(&at).map(|(s, i)| (s.id.as_str(), self.screens[*i].id.clone())).collect();
        let here = |o: &Outcome| match o {
            Outcome::Screen(id) => Outcome::Screen(ids.get(id.as_str()).unwrap_or(id).clone()),
            o => o.clone(),
        };
        for (s, i) in from.screens.iter().zip(&at) {
            let to = &mut self.screens[*i];
            to.dead_end |= s.dead_end;
            let led = |b: &Option<Control>| b.as_ref().is_some_and(|b| b.result != Outcome::Todo);
            if let Some(b) = s.back.as_ref().filter(|_| to.back.is_none() || (led(&s.back) && !led(&to.back))) {
                to.back = Some(Control { result: here(&b.result), ..b.clone() });
            }
            for c in s.controls.iter().filter(|c| c.result != Outcome::Todo) {
                if let Some(t) = to.controls.iter_mut().find(|t| t.target == c.target && t.result == Outcome::Todo) {
                    t.result = here(&c.result);
                }
            }
        }
        for b in &from.broken {
            let b = Broken { screen: b.screen.as_ref().map(|s| ids.get(s.as_str()).unwrap_or(s).clone()), ..b.clone() };
            if !self.broken.iter().any(|x| (&x.rule, &x.screen, &x.control) == (&b.rule, &b.screen, &b.control)) {
                self.broken.push(b);
            }
        }
        at
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.screens.iter().position(|s| s.id == id)
    }

    /// The shortest way from one screen to another: (screen, control) pairs
    fn way(&self, from: usize, to: usize) -> Option<Vec<(usize, usize)>> {
        let mut came: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut q = VecDeque::from([from]);
        while let Some(s) = q.pop_front().filter(|_| from != to && !came.contains_key(&to)) {
            for (c, x) in self.screens[s].controls.iter().enumerate() {
                let Outcome::Screen(id) = &x.result else { continue };
                if let Some(n) = self.index(id).filter(|n| *n != from && !came.contains_key(n)) {
                    came.insert(n, (s, c));
                    q.push_back(n);
                }
            }
        }
        let (mut at, mut way) = (to, vec![]);
        while at != from {
            let step = *came.get(&at)?;
            way.push(step);
            at = step.0;
        }
        way.reverse();
        Some(way)
    }

    /// The shortest way from the first screen to what `name` is: a screen by its id or title, else a control by its
    /// label, or a rule to where it was broken (the last step taps the control)
    pub fn route(&self, name: &str) -> Result<Vec<(usize, usize)>> {
        let eq = |a: &str| a.to_lowercase() == name.to_lowercase();
        let screens = self.screens.iter().enumerate().filter(|(_, s)| eq(&s.id) || eq(&s.title)).filter_map(|(i, _)| self.way(0, i));
        let controls = self.screens.iter().enumerate().flat_map(|(i, s)| s.controls.iter().enumerate().map(move |(c, x)| (i, c, x)));
        let taps = controls.filter(|(_, _, x)| eq(&x.target) || x.target.split_once(':').is_some_and(|(_, l)| eq(l))).filter_map(|(i, c, _)| Some([self.way(0, i)?, vec![(i, c)]].concat()));
        let broken = self.broken.iter().filter(|b| eq(&b.rule)).filter_map(|b| {
            let Some(s) = self.index(b.screen.as_ref()?) else { return None };
            let Some(by) = &b.control else { return self.way(0, s) };
            let c = self.screens[s].controls.iter().position(|c| c.target == *by)?;
            Some([self.way(0, s)?, vec![(s, c)]].concat())
        });
        screens.min_by_key(Vec::len).or_else(|| taps.min_by_key(Vec::len)).or_else(|| broken.min_by_key(Vec::len)).with_context(|| format!("no way to {name:?} in the map of {} (x86sim walk show lists its screens)", self.app))
    }

    /// A route as a flow: the app from its start, then its taps, with the forms on the way filled in from `inputs`
    pub fn flow(&self, name: &str, route: &[(usize, usize)], inputs: &[(String, String)]) -> Result<Flow> {
        let mut steps = vec![];
        for (i, (s, c)) in route.iter().enumerate() {
            let screen = &self.screens[*s];
            let new = i == 0 || route[i - 1].0 != *s;
            let fields = screen.controls.iter().filter(|c| new && c.result == Outcome::Filled).map(|f| {
                let text = input(inputs, &f.target).with_context(|| format!("the way goes through the form {:?}: --inputs with a text for {}", screen.title, f.target))?;
                Ok(json!({"target": f.target, "text": text}))
            });
            let fields = fields.collect::<Result<Vec<_>>>()?;
            if !fields.is_empty() {
                steps.push(json!({"fill": {"fields": fields}}));
            }
            let c = &screen.controls[*c];
            steps.extend(c.below.then(|| json!({"scroll_to": c.target})));
            steps.push(json!({"tap": c.target}));
        }
        Ok(Flow { name: name.into(), setup: Setup { app: Some(self.app.clone()), ..Default::default() }, steps, ..Default::default() })
    }

    /// A flow per screen: the shortest way there, then a check that it is up. By the screens' ids
    pub fn tests(&self, inputs: &[(String, String)]) -> Result<Vec<(&str, Flow)>> {
        let mut out = vec![];
        for (i, s) in self.screens.iter().enumerate() {
            let Some(way) = self.way(0, i) else { continue };
            let Some(sign) = s.sign(way.last().map(|w| &self.screens[w.0])) else { continue };
            let mut f = self.flow(&s.title, &way, inputs)?;
            f.steps.push(json!({"expect": {"target": sign, "timeout": 5}}));
            out.push((s.id.as_str(), f));
        }
        Ok(out)
    }

    /// What is different in `new`, another build's map, a line each: screens and controls gone (-) and new (+), controls
    /// that lead elsewhere (~)
    pub fn diff(&self, new: &Map) -> Vec<String> {
        // (old, new) screens that are the same
        let pairs: Vec<(usize, usize)> = new.screens.iter().enumerate().filter_map(|(n, s)| Some((self.like(&s.heading(), &s.keys)?, n))).collect();
        let name = |s: &Screen| format!("screen {:?}", s.title);
        let gone = self.screens.iter().enumerate().filter(|(i, _)| !pairs.iter().any(|p| p.0 == *i)).map(|(_, s)| format!("- {}", name(s)));
        let come = new.screens.iter().enumerate().filter(|(i, _)| !pairs.iter().any(|p| p.1 == *i)).map(|(_, s)| format!("+ {}", name(s)));
        let mut out: Vec<String> = gone.chain(come).collect();
        for (o, n) in &pairs {
            let (a, b) = (&self.screens[*o], &new.screens[*n]);
            let of = |s: &Screen| s.controls.iter().map(|c| digits(&c.target)).collect::<BTreeSet<_>>();
            out.extend(of(a).difference(&of(b)).map(|c| format!("- {c} on {}", name(a))));
            out.extend(of(b).difference(&of(a)).map(|c| format!("+ {c} on {}", name(a))));
            for (x, y) in a.controls.iter().filter_map(|x| Some((x, b.controls.iter().find(|y| y.target == x.target)?))) {
                let (Outcome::Screen(p), Outcome::Screen(q)) = (&x.result, &y.result) else { continue };
                let (Some(p), Some(q)) = (self.index(p), new.index(q)) else { continue };
                if !pairs.contains(&(p, q)) {
                    out.push(format!("~ {} on {}: led to {:?}, now to {:?}", x.target, name(a), self.screens[p].title, new.screens[q].title));
                }
            }
        }
        out
    }

    pub fn crashes(&self) -> Vec<(usize, usize, &str)> {
        let all = self.screens.iter().enumerate().flat_map(|(i, s)| s.controls.iter().enumerate().map(move |(c, x)| (i, c, x)));
        all.filter_map(|(i, c, x)| if let Outcome::Crash(r) = &x.result { Some((i, c, r.as_str())) } else { None }).collect()
    }

    fn count(&self, of: impl Fn(&Outcome) -> bool) -> usize {
        self.screens.iter().flat_map(|s| &s.controls).filter(|c| of(&c.result)).count()
    }

    /// Every control was tried or left alone
    pub fn finished(&self) -> bool {
        self.count(|o| matches!(o, Outcome::Todo | Outcome::Failed(_))) == 0
    }

    /// One line: what was found and what is left
    pub fn summary(&self) -> String {
        let n = |of: fn(&Outcome) -> bool| self.count(of);
        let (todo, skipped, failed) = (n(|o| *o == Outcome::Todo), n(|o| matches!(o, Outcome::Skipped(_) | Outcome::Filled)), n(|o| matches!(o, Outcome::Failed(_))));
        let all: usize = self.screens.iter().map(|s| s.controls.len()).sum();
        let more = |n: usize, what: &str| if n > 0 { format!(", {n} {what}") } else { String::new() };
        let (ends, broken) = (more(self.screens.iter().filter(|s| s.dead_end).count(), "dead end(s)"), more(self.broken.len(), "broken rule(s)"));
        format!("{}: {} screen(s), {} control(s) tapped, {} crash(es){ends}{broken}; {skipped} left alone, {failed} not reached, {todo} still to do", self.app, self.screens.len(), all - todo - skipped - failed, self.crashes().len())
    }

    /// For people: each screen with its controls and where they lead
    pub fn text(&self) -> String {
        let mut o = self.summary() + "\n";
        for s in &self.screens {
            o += &format!("\n{} \"{}\"{}\n", s.id, s.title, if s.dead_end { "  DEAD END: nothing leads out of it" } else { "" });
            for b in self.broken.iter().filter(|b| b.screen.as_ref() == Some(&s.id) && b.control.is_none()) {
                o += &format!("  BROKEN {}: {}\n", b.rule, b.what);
            }
            for c in &s.controls {
                let to = match &c.result {
                    Outcome::Screen(id) if *id == s.id => "stays".into(),
                    Outcome::Screen(id) => format!("{id} \"{}\"", self.index(id).map_or("", |i| &self.screens[i].title)),
                    Outcome::App(a) => format!("app {a}"),
                    Outcome::Filled => "filled in".into(),
                    Outcome::Crash(r) => format!("CRASH {r}"),
                    Outcome::Skipped(w) => format!("left alone: {w}"),
                    Outcome::Failed(w) => format!("not reached: {w}"),
                    Outcome::Todo => "to do".into(),
                };
                o += &format!("  {} -> {to}\n", c.target);
                for b in self.broken.iter().filter(|b| b.screen.as_ref() == Some(&s.id) && b.control.as_ref() == Some(&c.target)) {
                    o += &format!("    BROKEN {}: {}\n", b.rule, b.what.lines().next().unwrap_or(""));
                }
            }
        }
        o
    }

    /// As a Mermaid flowchart (GitHub and many editors draw it)
    pub fn mermaid(&self) -> String {
        let q = |s: &str| {
            let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ").replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
            if s.chars().count() > 40 { s.chars().take(39).collect::<String>() + "…" } else { s }
        };
        let mut o = "flowchart LR\n".to_string();
        for s in &self.screens {
            o += &format!("  {}[\"{}{}\"]\n", s.id, q(&s.title), if s.dead_end { " (dead end)" } else { "" });
        }
        // one arrow for all the controls of a screen that lead to one place
        let mut ways: Vec<(&str, String, &str, usize)> = vec![];
        let (mut apps, mut n) = (Vec::<&str>::new(), 0);
        for (s, c) in self.screens.iter().flat_map(|s| s.controls.iter().map(move |c| (s, c))) {
            let to = match &c.result {
                Outcome::Screen(id) if *id != s.id => id.clone(),
                Outcome::Crash(_) => {
                    n += 1;
                    format!("x{n}((\"crash\"))")
                }
                Outcome::App(a) => {
                    let i = apps.iter().position(|x| x == a).unwrap_or(apps.len());
                    if i == apps.len() {
                        apps.push(a);
                    }
                    format!("a{i}([\"{}\"])", q(a))
                }
                _ => continue,
            };
            match ways.iter_mut().find(|w| w.0 == s.id && w.1 == to) {
                Some(w) => w.3 += 1,
                None => ways.push((&s.id, to, c.target.split_once(':').map_or(&c.target, |x| x.1), 0)),
            }
        }
        for (from, to, l, more) in ways {
            o += &format!("  {from} -->|\"{}{}\"| {to}\n", q(l), if more > 0 { format!(" +{more}") } else { String::new() });
        }
        o
    }
}

/// What the devices of a walk share
struct Shared<'a> {
    map: &'a mut Map,
    /// the control (of a screen) each device is at
    taken: Vec<Option<(usize, usize)>>,
    save: &'a mut (dyn FnMut(&Map) -> Result<()> + Send),
    say: &'a mut (dyn FnMut(&str) + Send),
}

struct Walk<'a> {
    /// this device's copy of the map, as it was when it had `base` screens and what the device found since
    map: Map,
    base: usize,
    /// which device
    me: usize,
    app: &'a mut (dyn App + Send),
    lim: &'a Limits,
    /// the control that leads back from the screen that is up now
    back: Option<Control>,
    watch: Watch,
    /// a phone or tablet: a page can be swiped away
    swipes: bool,
}

impl Walk<'_> {
    /// The app from its start
    fn start(&mut self) -> Result<Snapshot> {
        self.app.here()?;
        let s = self.app.start()?;
        self.watch.restart();
        self.rules(None, None, "");
        Ok(s)
    }

    /// A tap on a control of screen `on`
    fn tap(&mut self, on: usize, c: &Control) -> Result<Snapshot> {
        if self.map.screens[on].back.as_ref().is_none_or(|b| b.target != c.target) {
            self.fill(&self.map.screens[on].controls.clone())?;
        }
        let s = self.app.tap(c)?;
        self.rules(Some(on), Some(c), "");
        Ok(s)
    }

    /// Types into those of a screen's controls that are fields to fill in; whether there are any
    fn fill(&mut self, controls: &[Control]) -> Result<bool> {
        let fields = controls.iter().filter(|f| f.result == Outcome::Filled);
        let fields: Vec<_> = fields.filter_map(|f| Some((f.target.clone(), input(&self.lim.inputs, &f.target)?.to_string()))).collect();
        if !fields.is_empty() {
            self.app.fill(&fields)?;
        }
        Ok(!fields.is_empty())
    }

    /// Looks at the rules after the tap `by` on screen `on` (neither: the app's start), and notes those it broke
    fn rules(&mut self, on: Option<usize>, by: Option<&Control>, when: &str) {
        let act = by.map(|c| Act::new("tap", &c.target));
        let mut hit = self.watch.step(act.as_ref(), self.app);
        if act.is_some_and(|a| self.watch.counts(&a)) {
            hit.extend(self.watch.end(self.app));
        }
        for (rule, what) in hit {
            let b = Broken { rule, what: what + when, screen: on.map(|s| self.map.screens[s].id.clone()), control: by.map(|c| c.target.clone()) };
            if !self.map.broken.iter().any(|x| (&x.rule, &x.screen, &x.control) == (&b.rule, &b.screen, &b.control)) {
                self.map.broken.push(b);
            }
        }
    }

    /// Does and undoes each disturbance on screen `s`, which is up: the same has to be on it afterwards
    fn disturb(&mut self, s: usize) -> Result<()> {
        for kind in &self.lim.disturb {
            let before = Seen::of(&self.app.look()?);
            let was = kind.was(&mut |t, a| self.app.call(t, a))?;
            let (there, back) = kind.calls(&self.map.app, &was);
            let mut what = vec![];
            for (calls, when) in [(there, "during"), (back, "after")] {
                for (tool, a) in calls.iter().chain([&disturb::still()]) {
                    what.extend(self.app.call(tool, a).err().map(|e| format!("{tool}: {e:#}")));
                }
                self.rules(Some(s), None, &format!(" ({when} {})", kind.name()));
            }
            let (lost, came) = before.against(&Seen::of(&self.app.look()?));
            what.extend((!lost.is_empty()).then(|| format!("lost: {}", lost.join(", "))));
            what.extend((!came.is_empty()).then(|| format!("came: {}", came.join(", "))));
            if !what.is_empty() {
                self.map.broken.push(Broken { rule: format!("undisturbed by {}", kind.name()), what: what.join("; "), screen: Some(self.map.screens[s].id.clone()), control: None });
            }
        }
        Ok(())
    }

    /// Whether nothing leads out of a screen as far as its controls say: each was tried, or is no button
    fn closed(&self, s: usize) -> bool {
        let s = &self.map.screens[s];
        let stays = |c: &Control| match &c.result {
            Outcome::Screen(id) => *id == s.id,
            Outcome::App(_) | Outcome::Crash(_) | Outcome::Filled => true,
            Outcome::Skipped(w) => matches!(w.as_str(), "disabled" | "not a button"),
            Outcome::Todo | Outcome::Failed(_) => false,
        };
        s.depth > 0 && s.back.is_none() && !s.dead_end && s.controls.iter().all(stays)
    }

    /// Tries the swipes on a screen no control leads out of: one may, else it is a dead end
    fn leave(&mut self, at: Option<usize>, s: usize) -> Result<Option<usize>> {
        if !self.go(at, s)? {
            return Ok(None);
        }
        for n in 0.. {
            let Some((name, snap)) = self.app.leave(n) else { break };
            let to = self.arrive(snap, self.map.screens[s].depth + 1, name)?;
            if let Some(t) = to.filter(|t| *t != s) {
                self.map.screens[s].back = Some(Control { target: name.into(), result: Outcome::Screen(self.map.screens[t].id.clone()), ..Default::default() });
            }
            if to != Some(s) {
                return Ok(to);
            }
        }
        self.map.screens[s].dead_end = true;
        Ok(Some(s))
    }

    /// The screen a snapshot shows, added when it is new (then read to its end); None: the app is not in front
    fn arrive(&mut self, s: Snapshot, depth: usize, by: &str) -> Result<Option<usize>> {
        if !s.front.iter().any(|f| *f == self.map.app) {
            return Ok(None);
        }
        self.back = parts(&s).find(|e| is_back(e) && !e.covered).and_then(target).map(|target| Control { target, ..Default::default() });
        self.swipes = matches!(s.platform.as_str(), "ios" | "");
        if let Some(i) = self.map.known(&s) {
            let back = &mut self.map.screens[i].back;
            *back = back.take().or_else(|| self.back.clone());
            return Ok(Some(i));
        }
        let t = title(&s);
        let title = if t.is_empty() { by.split_once(':').map_or(by, |x| x.1) } else { t };
        let mut new = Screen { id: format!("s{}", self.map.screens.len() + 1), title: title.into(), depth, keys: keys(&s), back: self.back.clone(), ..Default::default() };
        self.controls(&mut new, &s, false);
        // (an alert is all there; so is what doesn't move)
        for _ in 0..if s.overlay { 0 } else { SCROLLS } {
            let Some(more) = self.app.scroll()?.filter(|s| s.front.contains(&self.map.app)) else { break };
            self.controls(&mut new, &more, true);
            new.keys.extend(keys(&more));
        }
        // a button may wait for the form to be filled in
        if new.controls.iter().any(is_off) && self.fill(&new.controls).unwrap_or(false) {
            let now = self.app.look()?;
            let on: BTreeSet<_> = parts(&now).filter(|e| skip(e, self.lim).is_none()).filter_map(target).collect();
            for c in new.controls.iter_mut().filter(|c| is_off(c) && on.contains(&c.target)) {
                c.result = Outcome::Todo;
            }
        }
        self.map.screens.push(new);
        let s = self.map.screens.len() - 1;
        self.disturb(s)?;
        Ok(Some(s))
    }

    fn controls(&self, to: &mut Screen, s: &Snapshot, below: bool) {
        // a watch's list rows say nothing of being buttons; elsewhere such a row is a fact ("Serial Number")
        let row = |e: &El| s.platform == "watchos" && e.key.is_some();
        for e in parts(s).filter(|e| !matches!(e.role.as_str(), "text" | "heading" | "image" | "webview" | "list") && (e.role != "element" || row(e)) && !is_back(e)) {
            let Some(target) = target(e).filter(|t| !to.controls.iter().any(|c| c.target == *t)) else { continue };
            let many = || (to.controls.len() >= self.lim.controls).then(|| format!("over {} on one screen", self.lim.controls));
            let field = matches!(e.role.as_str(), "textfield" | "securefield" | "searchfield") && e.enabled && !e.web && input(&self.lim.inputs, &target).is_some();
            let result = if field { Outcome::Filled } else { skip(e, self.lim).or_else(many).map_or(Outcome::Todo, Outcome::Skipped) };
            to.controls.push(Control { target, below, result });
        }
    }

    /// From the screen that is up to screen `to`: a control that leads there, the way back, else the app from its start
    fn go(&mut self, mut at: Option<usize>, to: usize) -> Result<bool> {
        for _ in 0..4 {
            let Some(now) = at else { break };
            if now == to {
                return Ok(true);
            }
            let step = self.map.way(now, to).filter(|w| w.len() == 1).map(|w| self.map.screens[w[0].0].controls[w[0].1].clone());
            let back = step.is_none();
            let Some(c) = step.or(self.back.clone()) else { break };
            at = match self.tap(now, &c) {
                Ok(s) => self.arrive(s, self.map.screens[now].depth + 1, &c.target)?,
                Err(_) => break,
            };
            if let Some(to) = at.filter(|_| back) {
                self.map.screens[now].back = Some(Control { result: Outcome::Screen(self.map.screens[to].id.clone()), ..c });
            }
        }
        let s = self.start()?;
        let Some(mut now) = self.arrive(s, 0, "start")? else { return Ok(false) };
        for (s, c) in self.map.way(now, to).unwrap_or_default() {
            let c = self.map.screens[s].controls[c].clone();
            let Ok(snap) = self.tap(s, &c) else { return Ok(false) };
            match self.arrive(snap, self.map.screens[s].depth + 1, &c.target)? {
                Some(n) => now = n,
                None => return Ok(false),
            }
        }
        Ok(now == to)
    }
}

/// Walks the app until everything within the limits was tried, on all the devices of `apps` at once. `save` gets the map
/// after every tap; `say` a line of what came of it. Answers how each of the `rules` came out.
pub fn walk(map: &mut Map, apps: Vec<&mut (dyn App + Send)>, lim: &Limits, rules: &[Value], save: &mut (dyn FnMut(&Map) -> Result<()> + Send), say: &mut (dyn FnMut(&str) + Send)) -> Result<Vec<RuleResult>> {
    let rules = rules::parse(rules)?;
    let (start, taken) = (map.clone(), vec![None; apps.len()]);
    let shared = Mutex::new(Shared { map, taken, save, say });
    let one = |(me, app): (usize, &mut (dyn App + Send))| -> Result<Vec<RuleResult>> {
        let watch = Watch::start(rules.clone(), &start.app, app)?;
        let mut w = Walk { map: start.clone(), base: start.screens.len(), me, app, lim, back: None, watch, swipes: false };
        let r = w.all(&shared);
        // (a control it did not finish is another device's)
        lock(&shared).taken[me] = None;
        let held = w.watch.finish(w.app);
        r.map(|()| held)
    };
    let ended: Vec<Result<Vec<RuleResult>>> = std::thread::scope(|s| {
        let all: Vec<_> = apps.into_iter().enumerate().map(|a| s.spawn(|| one(a))).collect();
        all.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(anyhow::anyhow!("the walk stopped")))).collect()
    });
    // one device's trouble is the walk's only when no other went on
    let (good, bad): (Vec<_>, Vec<_>) = ended.into_iter().partition(Result::is_ok);
    for e in bad {
        let e = e.unwrap_err();
        anyhow::ensure!(!good.is_empty(), e);
        (lock(&shared).say)(&format!("a device left the walk: {e:#}"));
    }
    Ok(rules::together(good.into_iter().flatten().collect()))
}

fn lock<'a, 'b>(s: &'a Mutex<Shared<'b>>) -> MutexGuard<'a, Shared<'b>> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared<'_> {
    /// The next control to try: what no screen has tried comes first (a sidebar or tab bar is on every page), and
    /// screens where no other device is. Taken for device `me`
    fn next(&mut self, me: usize, lim: &Limits) -> Option<(usize, usize)> {
        if self.map.screens.len() >= lim.screens {
            return None;
        }
        let tried: BTreeSet<_> = self.map.screens.iter().flat_map(|s| &s.controls).filter(|c| matches!(c.result, Outcome::Screen(_))).map(|c| &c.target).collect();
        let free = |s: usize, c: usize| !self.taken.contains(&Some((s, c)));
        let all = self.map.screens.iter().enumerate().filter(|(_, s)| s.depth < lim.depth);
        let all = all.flat_map(|(i, s)| s.controls.iter().enumerate().filter(move |(_, c)| c.result == Outcome::Todo).map(move |(k, c)| (i, k, c)));
        let busy = |s: usize| self.taken.iter().flatten().any(|t| t.0 == s);
        let next = all.filter(|(s, k, _)| free(*s, *k)).min_by_key(|(s, k, c)| (tried.contains(&c.target), busy(*s), *s, *k)).map(|(s, k, _)| (s, k));
        self.taken[me] = next;
        next
    }
}

impl Walk<'_> {
    /// Puts what this device found into the shared map, and goes on from that. Answers where screen `at` is there
    fn share(&mut self, shared: &Mutex<Shared>, at: Option<usize>) -> Result<Option<usize>> {
        let mut s = lock(shared);
        let told = s.map.broken.len();
        let to = s.map.take_in(&self.map, self.base);
        if let Some((on, c)) = s.taken[self.me].take() {
            let (screen, c) = (&s.map.screens[on], &s.map.screens[on].controls[c]);
            let led = match &c.result {
                Outcome::Screen(id) => s.map.index(id).map_or(String::new(), |i| format!("{id} \"{}\"", s.map.screens[i].title)),
                r => serde_json::to_string(r)?,
            };
            let line = format!("{} \"{}\"  {} -> {led}", screen.id, screen.title, c.target);
            (s.say)(&line);
        }
        let broken: Vec<String> = s.map.broken[told..].iter().map(|b| format!("  rule {:?} is broken: {}", b.rule, b.what.lines().next().unwrap_or(""))).collect();
        broken.iter().for_each(|b| (s.say)(b));
        let s = &mut *s;
        (s.save)(s.map)?;
        (self.map, self.base) = (s.map.clone(), s.map.screens.len());
        Ok(at.map(|i| to[i]))
    }

    fn all(&mut self, shared: &Mutex<Shared>) -> Result<()> {
        let (lim, w) = (self.lim, self);
        let end = Instant::now() + lim.time;
        let first = w.start()?;
        let at = w.arrive(first, 0, "start")?;
        anyhow::ensure!(at.is_some(), "{} is not in front after its launch", w.map.app);
        let mut at = w.share(shared, at)?;
        while Instant::now() < end {
            let (next, others) = {
                let mut s = lock(shared);
                (s.next(w.me, lim), s.taken.iter().any(Option::is_some))
            };
            let Some((s, c)) = next else {
                if !others {
                    break;
                }
                // another device may still find something
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            w.share_in(shared);
            if !w.go(at.take(), s)? {
                lock(shared).taken[w.me] = None;
                w.share(shared, None)?;
                let mut all = lock(shared);
                let taken = all.taken.clone();
                for (k, c) in all.map.screens[s].controls.iter_mut().enumerate() {
                    if c.result == Outcome::Todo && !taken.contains(&Some((s, k))) {
                        c.result = Outcome::Failed("its screen did not come up again".into());
                    }
                }
                continue;
            }
            let ctl = w.map.screens[s].controls[c].clone();
            let mark = w.app.crash();
            let r = w.tap(s, &ctl);
            if r.is_err() {
                w.app.here()?;
            }
            let crash = w.app.crash().filter(|c| mark.as_ref() != Some(c));
            let result = match (crash, r) {
                (Some(c), _) => Outcome::Crash(c),
                (None, Err(e)) => Outcome::Failed(format!("{e:#}").lines().next().unwrap_or("").into()),
                (None, Ok(snap)) => {
                    let front = snap.front.first().cloned().unwrap_or_default();
                    at = w.arrive(snap, w.map.screens[s].depth + 1, &ctl.target)?;
                    at.map_or(Outcome::App(front), |i| Outcome::Screen(w.map.screens[i].id.clone()))
                }
            };
            // a switch goes back to where it was
            if ctl.target.starts_with("switch:") && at == Some(s) {
                let _ = w.tap(s, &ctl);
            }
            w.map.screens[s].controls[c].result = result;
            at = w.share(shared, at)?;
        }
        // what is left is little: the first device does it
        for s in 0..if w.me == 0 { w.map.screens.len() } else { 0 } {
            w.share_in(shared);
            if w.swipes && w.closed(s) && Instant::now() < end {
                at = w.leave(at, s)?;
                if w.map.screens[s].dead_end {
                    (lock(shared).say)(&format!("{} \"{}\"  is a dead end: nothing leads out of it", w.map.screens[s].id, w.map.screens[s].title));
                }
                at = w.share(shared, at)?;
            }
        }
        Ok(())
    }

    /// The map as the other devices have it by now
    fn share_in(&mut self, shared: &Mutex<Shared>) {
        let s = lock(shared);
        (self.map, self.base) = (s.map.clone(), s.map.screens.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An app of screens: (name, controls as (role, label, where it leads)); the first is its start
    struct Fake {
        screens: Vec<(&'static str, Vec<(&'static str, &'static str, &'static str)>)>,
        at: usize,
        taps: Vec<String>,
        crashes: usize,
        slow: bool,
        /// it stops after this many taps
        dies: Option<usize>,
    }

    impl Fake {
        fn new() -> Fake {
            let tabs = |sel: &str| vec![("tab", if sel == "Home" { "Home*" } else { "Home" }, "Home"), ("tab", if sel == "Me" { "Me*" } else { "Me" }, "Me")];
            let home = vec![("button", "News", "News"), ("button", "Delete Account", "Gone"), ("switch", "Wi-Fi", "Home"), ("button", "Help", "app:com.other")];
            Fake {
                screens: vec![
                    ("Home", [tabs("Home"), home].concat()),
                    ("Me", [tabs("Me"), vec![("button", "About", "About")]].concat()),
                    ("News", vec![("button", "Back", "Home"), ("button", "Story 1", "Story"), ("button", "Story 2", "Story")]),
                    ("Story", vec![("button", "Back", "News"), ("button", "Share", "crash")]),
                    ("About", vec![("button", "Back", "Me"), ("button", "News", "News")]),
                ],
                at: 0,
                taps: vec![],
                crashes: 0,
                slow: false,
                dies: None,
            }
        }

        fn screen(&self) -> Snapshot {
            let el = |role: &str, l: &str| El { role: role.into(), label: Some(l.trim_end_matches('*').trim_end_matches(" (off)").into()), selected: l.ends_with('*'), enabled: !l.ends_with(" (off)"), layer: "app".into(), app: "com.fake".into(), ..Default::default() };
            let (name, controls) = &self.screens[self.at];
            Snapshot { front: vec!["com.fake".into()], elements: [el("heading", name)].into_iter().chain(controls.iter().map(|c| el(c.0, c.1))).collect(), ..Default::default() }
        }
    }

    impl Eyes for Fake {
        fn look(&mut self) -> Result<Snapshot> {
            Ok(self.screen())
        }
        fn requests(&mut self, _: &str, _: &str, _: f64) -> Vec<String> {
            vec![]
        }
        fn capture(&mut self, _: &str, _: bool) -> Result<bool> {
            Ok(true)
        }
    }

    impl App for Fake {
        fn start(&mut self) -> Result<Snapshot> {
            self.at = 0;
            Ok(self.screen())
        }
        fn tap(&mut self, c: &Control) -> Result<Snapshot> {
            self.here()?;
            self.taps.push(c.target.clone());
            std::thread::sleep(Duration::from_millis(if self.slow { 3 } else { 0 }));
            let to = self.screens[self.at].1.iter().find(|x| format!("{}:{}", x.0, x.1.trim_end_matches('*')) == c.target).context("not there")?.2;
            if to == "crash" {
                self.crashes += 1;
            }
            match self.screens.iter().position(|s| s.0 == to) {
                Some(i) => {
                    self.at = i;
                    Ok(self.screen())
                }
                None => Ok(Snapshot { front: vec![to.trim_start_matches("app:").into()], ..Default::default() }),
            }
        }
        /// Leaving the app on the page "News" loses its stories
        fn call(&mut self, tool: &str, _: &Value) -> Result<String> {
            if tool == "press" && self.screens[self.at].0 == "News" {
                self.screens[self.at].1.truncate(1);
            }
            Ok("ok".into())
        }
        /// A button "... (off)" is disabled until something is typed
        fn fill(&mut self, fields: &[(String, String)]) -> Result<()> {
            for c in &mut self.screens[self.at].1 {
                c.1 = c.1.trim_end_matches(" (off)");
            }
            self.taps.extend(fields.iter().map(|(f, t)| format!("{f}={t}")));
            Ok(())
        }
        fn scroll(&mut self) -> Result<Option<Snapshot>> {
            Ok(None)
        }
        /// Only the page "Sheet" can be pulled down
        fn leave(&mut self, n: usize) -> Option<(&'static str, Snapshot)> {
            if n == 1 && self.screens[self.at].0 == "Sheet" {
                self.at = 0;
            }
            Some((["edge", "pull down"].get(n)?, self.screen()))
        }
        fn here(&self) -> Result<()> {
            anyhow::ensure!(self.dies.is_none_or(|n| self.taps.len() < n), "the phone stopped");
            Ok(())
        }
        fn crash(&mut self) -> Option<String> {
            (self.crashes > 0).then(|| format!("crash-{}", self.crashes))
        }
    }

    fn walked(map: &mut Map, app: &mut Fake, lim: &Limits) {
        walk(map, vec![app], lim, &[], &mut |_| Ok(()), &mut |_| {}).unwrap();
    }

    fn result(m: &Map, screen: &str, target: &str) -> Outcome {
        m.screens.iter().find(|s| s.title == screen).unwrap().controls.iter().find(|c| c.target == target).unwrap().result.clone()
    }

    #[test]
    fn maps_every_screen_once_and_spares_what_changes_things() {
        let (mut m, mut app) = (Map { app: "com.fake".into(), ..Default::default() }, Fake::new());
        walked(&mut m, &mut app, &Limits::default());
        assert_eq!(m.screens.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Home", "Me", "News", "About", "Story"]);
        assert_eq!(result(&m, "Home", "button:Help"), Outcome::App("com.other".into()));
        assert!(matches!(result(&m, "Home", "button:Delete Account"), Outcome::Skipped(w) if w.contains("delete")));
        assert!(matches!(result(&m, "Home", "switch:Wi-Fi"), Outcome::Skipped(_)));
        assert!(!app.taps.iter().any(|t| t.contains("Delete") || t.contains("Wi-Fi")));
        // what another screen tried already comes last
        assert_eq!(app.taps.last().unwrap(), "button:News");
        // two stories, one screen; its crash once, with the shortest way there as a flow
        assert_eq!(result(&m, "News", "button:Story 2"), result(&m, "News", "button:Story 1"));
        assert_eq!(app.crashes, 1);
        let f = m.flow("x", &m.route("share").unwrap(), &[]).unwrap();
        assert_eq!(f.steps, [json!({"tap": "button:News"}), json!({"tap": "button:Story 1"}), json!({"tap": "button:Share"})]);
        assert_eq!(f.setup.app.as_deref(), Some("com.fake"));
        assert_eq!(m.route("About").unwrap().len(), 2);
        assert!(m.route("Nowhere").is_err());
        assert!(m.mermaid().contains("s1 -->|\"News\"| s3") && m.mermaid().contains("((\"crash\"))"));
    }

    #[test]
    fn notes_broken_rules_and_dead_ends() {
        let (mut m, mut app) = (Map { app: "com.fake".into(), ..Default::default() }, Fake::new());
        app.screens[0].1.extend([("button", "Trap", "Trap"), ("button", "Sheet", "Sheet")]);
        app.screens.extend([("Trap", vec![]), ("Sheet", vec![])]);
        let rules = [json!({"name": "no trap", "never": "heading:Trap"}), json!({"name": "no story", "never": "heading:Story"}), json!({"name": "no gold", "never": "heading:Gold"})];
        let r = walk(&mut m, vec![&mut app], &Limits::default(), &rules, &mut |_| Ok(()), &mut |_| {}).unwrap();
        assert_eq!(r.iter().map(|r| r.status.as_str()).collect::<Vec<_>>(), ["broken", "broken", "held"]);
        // each where it showed first, and the walk went on
        assert_eq!(m.broken.iter().map(|b| (b.rule.as_str(), b.control.as_deref().unwrap())).collect::<Vec<_>>(), [("no trap", "button:Trap"), ("no story", "button:Story 1")]);
        assert_eq!(m.flow("x", &m.route("no story").unwrap(), &[]).unwrap().steps, [json!({"tap": "button:News"}), json!({"tap": "button:Story 1"})]);
        assert_eq!(m.count(|o| *o == Outcome::Todo), 0);
        // a back button, a tab or a swipe is a way out
        assert_eq!(m.screens.iter().filter(|s| s.dead_end).map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Trap"]);
        let back = |t: &str| m.screens.iter().find(|s| s.title == t).unwrap().back.as_ref().map(|b| b.target.as_str());
        assert_eq!((back("Sheet"), back("Story"), back("Me")), (Some("pull down"), Some("button:Back"), None));
        assert!(m.text().contains("BROKEN no story") && m.text().contains("DEAD END") && m.mermaid().contains("Trap (dead end)"));
    }

    #[test]
    fn fills_forms_and_flips_switches_when_told() {
        let lim = Limits { inputs: vec![("email".into(), "a@b.c".into())], switches: true, ..Default::default() };
        let (mut m, mut app) = (Map { app: "com.fake".into(), ..Default::default() }, Fake::new());
        app.screens[0].1.push(("button", "Account", "Account"));
        app.screens.push(("Account", vec![("button", "Back", "Home"), ("textfield", "Email", ""), ("textfield", "Nickname", ""), ("button", "Log in (off)", "Orders")]));
        app.screens.push(("Orders", vec![("button", "Back", "Home"), ("text", "Order 12", "")]));
        walked(&mut m, &mut app, &lim);
        assert_eq!((result(&m, "Account", "textfield:Email"), result(&m, "Account", "button:Log in")), (Outcome::Filled, Outcome::Screen(m.screens.last().unwrap().id.clone())));
        assert!(matches!(result(&m, "Account", "textfield:Nickname"), Outcome::Skipped(_)));
        assert!(app.taps.windows(2).any(|t| t == ["textfield:Email=a@b.c", "button:Log in"]), "{:?}", app.taps);
        assert_eq!(app.taps.iter().filter(|t| *t == "switch:Wi-Fi").count() % 2, 0, "flipped back");
        assert!(!serde_json::to_string(&m).unwrap().contains("a@b.c"), "what is typed is not in the map");
        // the way through a form needs its texts
        assert!(m.flow("x", &m.route("Orders").unwrap(), &[]).is_err());
        let tests = m.tests(&lim.inputs).unwrap();
        assert_eq!(tests.len(), m.screens.len());
        let steps = &tests.iter().find(|t| t.1.name == "Orders").unwrap().1.steps;
        assert_eq!(steps[1..], [json!({"fill": {"fields": [{"target": "textfield:Email", "text": "a@b.c"}]}}), json!({"tap": "button:Log in"}), json!({"expect": {"target": "heading:Orders", "timeout": 5}})]);
    }

    #[test]
    fn disturbs_each_new_screen() {
        let (mut m, mut app) = (Map { app: "com.fake".into(), ..Default::default() }, Fake::new());
        let (lim, rule) = (Limits { disturb: Kind::list("leave,memory").unwrap(), ..Default::default() }, json!({"name": "stories", "when": "heading:News", "always": "button:Story 1", "timeout": 0}));
        walk(&mut m, vec![&mut app], &lim, &[rule], &mut |_| Ok(()), &mut |_| {}).unwrap();
        let [during, b] = &m.broken[..] else { panic!("{:?}", m.broken) };
        assert!(during.rule == "stories" && during.screen == b.screen && during.what.ends_with("(during leave)"), "{during:?}");
        assert_eq!((b.rule.as_str(), b.what.as_str()), ("undisturbed by leave", "lost: button \"Story 1\", button \"Story 2\""));
        assert_eq!(m.flow("x", &m.route("undisturbed by leave").unwrap(), &[]).unwrap().steps, [json!({"tap": "button:News"})]);
    }

    #[test]
    fn several_devices_make_one_map() {
        let new = || Map { app: "com.fake".into(), ..Default::default() };
        let (mut one, mut many) = (new(), new());
        walked(&mut one, &mut Fake::new(), &Limits::default());
        let mut apps = [Fake::new(), Fake::new(), Fake::new()];
        for a in &mut apps {
            a.slow = true;
        }
        // one leaves on the way: the others do what it did not finish
        apps[1].dies = Some(2);
        let rule = json!({"name": "no story", "never": "heading:Story"});
        let mut left = 0;
        let r = walk(&mut many, apps.iter_mut().map(|a| a as &mut (dyn App + Send)).collect(), &Limits::default(), &[rule], &mut |_| Ok(()), &mut |l| left += usize::from(l.contains("left the walk: the phone stopped"))).unwrap();
        assert_eq!(left, 1);
        assert_eq!((one.diff(&many), many.diff(&one)), (vec![], vec![]), "{}", many.text());
        assert!(many.finished() && many.screens.len() == 5 && many.screens.iter().enumerate().all(|(i, s)| s.id == format!("s{}", i + 1)));
        assert_eq!(apps.iter().map(|a| a.crashes).sum::<usize>(), 1, "a control is one device's");
        assert!(apps.iter().filter(|a| !a.taps.is_empty()).count() > 1);
        assert_eq!((r.len(), r[0].status.as_str()), (1, "broken"));
    }

    #[test]
    fn compares_two_builds() {
        let map = |change: fn(&mut Fake)| {
            let (mut m, mut app) = (Map { app: "com.fake".into(), ..Default::default() }, Fake::new());
            change(&mut app);
            walked(&mut m, &mut app, &Limits::default());
            m
        };
        let old = map(|_| {});
        assert!(old.diff(&map(|_| {})).is_empty());
        // About is gone from Me, which has a new page; a News row leads home
        let new = map(|a| {
            a.screens[1].1[2] = ("button", "Terms", "Terms");
            a.screens.push(("Terms", vec![("button", "Back", "Me"), ("text", "All of them", "")]));
            a.screens[2].1[2] = ("button", "Story 2", "Home");
        });
        assert_eq!(old.diff(&new), ["- screen \"About\"", "+ screen \"Terms\"", "- button:About on screen \"Me\"", "+ button:Terms on screen \"Me\"", "~ button:Story 2 on screen \"News\": led to \"Story\", now to \"Home\""]);
    }

    #[test]
    fn numbers_are_alike() {
        for (a, b) in [("$1,205.50 left", "$# left"), ("Note 12", "Note #"), ("3 of 10.", "# of #."), ("####-##", "#-#")] {
            assert_eq!(digits(a), b);
        }
    }

    #[test]
    fn goes_on_from_its_map() {
        let (mut m, mut app) = (Map { app: "com.fake".into(), ..Default::default() }, Fake::new());
        walked(&mut m, &mut app, &Limits { depth: 1, ..Default::default() });
        assert_eq!(result(&m, "News", "button:Story 1"), Outcome::Todo);
        let mut m: Map = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        app.taps.clear();
        walked(&mut m, &mut app, &Limits::default());
        assert_eq!(m.count(|o| *o == Outcome::Todo), 0);
        assert_eq!(m.screens.len(), 5);
        assert!(!app.taps.contains(&"button:Help".into()), "done before: {:?}", app.taps);
    }
}
