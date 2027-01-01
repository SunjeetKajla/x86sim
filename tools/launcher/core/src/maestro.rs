//! Maestro flows (`x86sim flow run login.yaml`, a folder of them; MCP flow_run): the YAML tests of maestro.dev, run with
//! the calls our own flows make ([`crate::flow`]) and reported the same way.
//!
//! What a command means follows Maestro's own source (mobile-dev-inc/Maestro: YamlFluentCommand, Orchestra, Filters,
//! IOSDriver): a selector's text and id are regular expressions that must match the whole text, an element is looked
//! for for 17 s since the last action (7 s when optional or a condition), `launchApp` stops the app first and grants
//! every permission. Where x86Sim differs: docs/reference/TESTING.md "Maestro flows".
//!
//! `${...}`: a plain variable is looked up here; anything else is JavaScript, which Node runs (maestro.js).
use crate::ax::El;
use crate::axtree::{Node, Tree};
use crate::flow::{self, Failure, Report, StepResult};
use crate::disturb::Twist;
use crate::rules::{self, Act, Watch};
use crate::json::Schema;
use anyhow::{anyhow, bail, ensure, Context, Result};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

type Args = Map<String, Value>;

/// How long an element is looked for, from the last action on (Orchestra's lookupTimeoutMs, optionalLookupTimeoutMs)
const LOOKUP: Duration = Duration::from_secs(17);
const LOOKUP_OPTIONAL: Duration = Duration::from_secs(7);

/// A selector's fields (YamlElementSelector)
const SELECTOR: &[&str] = &[
    "text", "id", "width", "height", "tolerance", "below", "above", "leftOf", "rightOf", "containsChild", "containsDescendants", "childOf", "traits", "index", "enabled", "selected", "checked", "focused", "css",
];
/// What a command's selector may carry besides
const TAP: &[&str] = &["retryTapIfNoChange", "waitUntilVisible", "point", "repeat", "delay", "waitToSettleTimeoutMs"];

/// Maestro's commands: the field a plain value is ("": none), the other fields. The first five take a selector.
const COMMANDS: &[(&str, &str, &[&str])] = &[
    ("tapOn", "text", TAP),
    ("doubleTapOn", "text", TAP),
    ("longPressOn", "text", TAP),
    ("assertVisible", "text", TAP),
    ("assertNotVisible", "text", TAP),
    ("copyTextFrom", "text", TAP),
    ("assertTrue", "condition", &[]),
    ("assertScreenshot", "path", &["thresholdPercentage", "cropOn"]),
    ("assertDarkMode", "", &[]),
    ("assertLightMode", "", &[]),
    ("back", "", &[]),
    ("clearKeychain", "", &[]),
    ("hideKeyboard", "", &[]),
    ("pasteText", "", &[]),
    ("scroll", "", &[]),
    ("inputText", "text", &[]),
    ("inputRandomText", "length", &[]),
    ("inputRandomNumber", "length", &[]),
    ("inputRandomEmail", "", &[]),
    ("inputRandomPersonName", "", &[]),
    ("inputRandomCityName", "", &[]),
    ("inputRandomCountryName", "", &[]),
    ("inputRandomColorName", "", &[]),
    ("launchApp", "appId", &["clearState", "clearKeychain", "stopApp", "permissions", "arguments"]),
    ("setPermissions", "", &["appId", "permissions"]),
    ("swipe", "", &["start", "end", "direction", "from", "duration", "waitToSettleTimeoutMs"]),
    ("openLink", "link", &["autoVerify", "browser"]),
    ("pressKey", "key", &[]),
    ("eraseText", "charactersToErase", &[]),
    ("takeScreenshot", "path", &["cropOn"]),
    ("startRecording", "path", &[]),
    ("stopRecording", "", &[]),
    ("extendedWaitUntil", "", &["visible", "notVisible", "timeout"]),
    ("stopApp", "appId", &[]),
    ("killApp", "appId", &[]),
    ("clearState", "appId", &[]),
    ("runFlow", "file", &["when", "commands", "env"]),
    ("retry", "file", &["maxRetries", "commands", "env"]),
    ("repeat", "", &["times", "while", "commands"]),
    ("setLocation", "", &["latitude", "longitude"]),
    ("travel", "", &["points", "speed"]),
    ("setOrientation", "orientation", &[]),
    ("setClipboard", "text", &[]),
    ("runScript", "file", &["env", "when"]),
    ("evalScript", "script", &[]),
    ("waitForAnimationToEnd", "", &["timeout"]),
    ("scrollUntilVisible", "", &["element", "direction", "timeout", "speed", "visibilityPercentage", "centerElement", "waitToSettleTimeoutMs"]),
    ("addMedia", "files", &[]),
    ("setAirplaneMode", "value", &[]),
    ("toggleAirplaneMode", "", &[]),
    ("setDarkMode", "value", &[]),
    ("toggleDarkMode", "", &[]),
    ("assertWithAI", "assertion", &[]),
    ("assertNoDefectsWithAI", "", &[]),
    ("extractTextWithAI", "query", &["outputVariable"]),
];

// ---------------------------------------------------------------------------------------------------------------------
// The files

/// The YAML documents of a file as JSON values. A plain scalar stays the text it was written as (`inputText: 0612` is
/// "0612", as Maestro reads it), but for true, false, null and a number that reads back the same (3, not 1.10).
fn documents(text: &str) -> Result<Vec<Value>> {
    #[derive(Default)]
    struct Load {
        docs: Vec<Value>,
        /// open collections: the value so far, a mapping's key that waits for its value, its anchor
        open: Vec<(Value, Option<String>, usize)>,
        anchors: HashMap<usize, Value>,
    }
    impl Load {
        fn add(&mut self, v: Value, anchor: usize) {
            if anchor > 0 {
                self.anchors.insert(anchor, v.clone());
            }
            match self.open.last_mut() {
                None => self.docs.push(v),
                Some((Value::Array(a), ..)) => a.push(v),
                Some((Value::Object(o), key, _)) => match key.take() {
                    Some(k) => drop(o.insert(k, v)),
                    None => *key = Some(txt(&v)),
                },
                _ => {}
            }
        }
    }
    impl MarkedEventReceiver for Load {
        fn on_event(&mut self, ev: Event, _: Marker) {
            match ev {
                Event::Scalar(s, style, anchor, _) => {
                    let v = match (style, s.as_str()) {
                        (TScalarStyle::Plain, "true" | "True" | "TRUE") => json!(true),
                        (TScalarStyle::Plain, "false" | "False" | "FALSE") => json!(false),
                        (TScalarStyle::Plain, "" | "~" | "null" | "Null" | "NULL") => Value::Null,
                        (TScalarStyle::Plain, _) => serde_json::from_str::<serde_json::Number>(&s).ok().filter(|n| n.to_string() == s).map_or(Value::String(s), Value::Number),
                        _ => Value::String(s),
                    };
                    self.add(v, anchor);
                }
                Event::SequenceStart(a, _) => self.open.push((json!([]), None, a)),
                Event::MappingStart(a, _) => self.open.push((json!({}), None, a)),
                Event::SequenceEnd | Event::MappingEnd => {
                    if let Some((v, _, a)) = self.open.pop() {
                        self.add(v, a);
                    }
                }
                Event::Alias(a) => {
                    let v = self.anchors.get(&a).cloned().unwrap_or_default();
                    self.add(v, 0);
                }
                _ => {}
            }
        }
    }
    let mut l = Load::default();
    Parser::new_from_str(text).load(&mut l, true)?;
    Ok(l.docs)
}

/// A scalar as text (Maestro's fields are text before they are numbers)
fn txt(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// One command: its name, its arguments (a plain value under the command's main field) and, for runFlow, retry and
/// repeat, the commands in it
#[derive(Debug, Clone)]
struct Cmd {
    name: &'static str,
    args: Args,
    /// the file it is written in: the paths it names start there
    file: PathBuf,
    body: Option<Box<Flow>>,
}

/// A flow file, or the commands in a command
#[derive(Debug, Clone, Default)]
pub struct Flow {
    pub name: String,
    path: PathBuf,
    config: Args,
    start: Vec<Cmd>,
    cmds: Vec<Cmd>,
    complete: Vec<Cmd>,
    /// config.yaml's platform.ios.snapshotKeyHonorModalViews is false: what is behind a modal view is looked at too
    behind: bool,
}

impl Flow {
    pub fn load(path: &Path) -> Result<Flow> {
        Flow::load_in(path, &[])
    }

    /// `from`: the files that led here (one that runs itself would never end)
    fn load_in(path: &Path, from: &[PathBuf]) -> Result<Flow> {
        let path = path.canonicalize().with_context(|| format!("flow: {}", path.display()))?;
        ensure!(!from.contains(&path), "{}: runs itself", path.display());
        let from = [from, std::slice::from_ref(&path)].concat();
        let text = std::fs::read_to_string(&path).with_context(|| format!("flow: {}", path.display()))?;
        Flow::parse(&text, &path, &from).with_context(|| format!("flow: {}", path.display()))
    }

    fn parse(text: &str, path: &Path, from: &[PathBuf]) -> Result<Flow> {
        let mut docs = documents(text)?.into_iter();
        let (config, list) = match (docs.next(), docs.next()) {
            (Some(Value::Object(c)), Some(l)) => (c, l),
            (Some(l @ Value::Array(_)), None) => (Args::new(), l),
            _ => bail!("not a Maestro flow: its settings (appId: ...), a line \"---\", then the list of commands"),
        };
        ensure!(!config.contains_key("url"), "a web flow (url): x86Sim runs apps (appId)");
        let hook = |k: &str| config.get(k).map_or(Ok(vec![]), |v| commands(v, path, from).with_context(|| k.to_string()));
        Ok(Flow {
            name: config.get("name").map(txt).unwrap_or_else(|| stem(path)),
            path: path.to_path_buf(),
            start: hook("onFlowStart")?,
            complete: hook("onFlowComplete")?,
            cmds: commands(&list, path, from)?,
            config,
            behind: false,
        })
    }

    /// The app it names, unless a variable does
    pub fn app(&self) -> String {
        self.config.get("appId").map(txt).filter(|a| !a.contains("${")).unwrap_or_default()
    }

    fn tags(&self) -> Vec<String> {
        texts(self.config.get("tags"))
    }

    /// Every command that could run on an iPhone, looked at before the first one runs: what x86Sim cannot do, regular
    /// expressions it cannot read; whether a script needs Node
    fn check(&self, node: &mut bool) -> Result<()> {
        scripts(&Value::Object(self.config.clone()), node);
        for c in self.start.iter().chain(&self.cmds).chain(&self.complete) {
            if c.args.get("when").and_then(|w| w.get("platform")).is_some_and(|p| !txt(p).eq_ignore_ascii_case("ios") && !txt(p).contains("${")) {
                continue;
            }
            c.check(node).with_context(|| c.line())?;
        }
        Ok(())
    }
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A list of texts, or one text
fn texts(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().map(txt).collect(),
        None | Some(Value::Null) => vec![],
        Some(v) => vec![txt(v)],
    }
}

fn commands(v: &Value, path: &Path, from: &[PathBuf]) -> Result<Vec<Cmd>> {
    match v {
        Value::Array(a) => a.iter().enumerate().map(|(i, c)| Cmd::of(c, path, from).with_context(|| format!("command {}", i + 1))).collect(),
        Value::Null => Ok(vec![]),
        one => Ok(vec![Cmd::of(one, path, from)?]),
    }
}

impl Cmd {
    fn of(v: &Value, path: &Path, from: &[PathBuf]) -> Result<Cmd> {
        let (name, val) = match v {
            Value::String(s) => (s.as_str(), &Value::Null),
            Value::Object(o) if o.len() == 1 => o.iter().next().map(|(k, v)| (k.as_str(), v)).unwrap_or(("", &Value::Null)),
            v => bail!("a command is a name or one \"name: ...\", not {v}"),
        };
        // the older form of the commands without arguments (`- action: back`)
        let (name, val) = if name == "action" { (val.as_str().unwrap_or(""), &Value::Null) } else { (name, val) };
        let &(name, main, more) = COMMANDS.iter().find(|(n, ..)| *n == name).ok_or_else(|| anyhow!("{name:?}: no such Maestro command"))?;
        let args = match val {
            Value::Null => Args::new(),
            Value::Object(o) => o.clone(),
            v if !main.is_empty() && (!v.is_array() || name == "addMedia") => Args::from_iter([(main.to_string(), v.clone())]),
            v => bail!("{name}: takes its arguments by name, not {v}"),
        };
        let selector = main == "text" && more == TAP;
        for k in args.keys() {
            let known = k == main || more.contains(&k.as_str()) || ["label", "optional"].contains(&k.as_str()) || (selector && SELECTOR.contains(&k.as_str()));
            ensure!(known, "{name}: no argument {k:?}");
        }
        let body = match (args.get("file"), args.get("commands")) {
            _ if !matches!(name, "runFlow" | "retry" | "repeat") => None,
            (Some(f), None) => Some(Flow::load_in(&beside(path, &txt(f)), from)?),
            (None, Some(c)) => Some(Flow { path: path.to_path_buf(), cmds: commands(c, path, from).with_context(|| name.to_string())?, ..Default::default() }),
            _ => bail!("{name}: a file or commands, one of them"),
        };
        Ok(Cmd { name, args, file: path.to_path_buf(), body: body.map(Box::new) })
    }

    fn check(&self, node: &mut bool) -> Result<()> {
        ensure!(!self.name.ends_with("AI"), "Maestro's AI checks are not available in x86Sim");
        let args = Value::Object(self.args.iter().filter(|(k, _)| *k != "commands").map(|(k, v)| (k.clone(), v.clone())).collect());
        scripts(&args, node);
        *node |= self.name == "runScript";
        let cond = |k: &str| [self.args.get(k).and_then(|w| w.get("visible")), self.args.get(k).and_then(|w| w.get("notVisible"))];
        let own = (COMMANDS.iter().any(|(n, _, m)| *n == self.name && *m == TAP)).then_some(&args);
        let others = ["visible", "notVisible", "element", "from", "cropOn"].map(|k| self.args.get(k));
        for s in [own].into_iter().chain(others).chain(cond("when")).chain(cond("while")).flatten() {
            select(s, &[], &[])?;
        }
        self.body.as_ref().map_or(Ok(()), |b| b.check(node))
    }

    /// The command in one line, as written (a variable's value may be a password)
    fn line(&self) -> String {
        let shown: Args = self.args.iter().filter(|(k, _)| !["label", "optional", "commands"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        let main = COMMANDS.iter().find(|(n, ..)| *n == self.name).map_or("", |(_, m, _)| m);
        match shown.len() {
            0 => self.name.to_string(),
            1 if shown.contains_key(main) => format!("{} {}", self.name, shown[main]),
            _ => format!("{} {}", self.name, Value::Object(shown)),
        }
    }
}

/// A path a flow file names, from its own folder
fn beside(flow: &Path, p: &str) -> PathBuf {
    flow.parent().unwrap_or(Path::new(".")).join(p)
}

/// The flows at `path`: a flow file, or a folder's, chosen and ordered by its config.yaml (flows, includeTags,
/// excludeTags, executionOrder) and the tags asked for. Second: how many of them, from the first on, stop the run when
/// one fails (executionOrder with continueOnFailure: false)
pub fn plan(path: &Path, include: &[String], exclude: &[String]) -> Result<(Vec<Flow>, usize)> {
    if !path.is_dir() {
        return Ok((vec![Flow::load(path)?], 0));
    }
    let config = ["config.yaml", "config.yml"].iter().map(|f| path.join(f)).find(|f| f.is_file());
    let c = match &config {
        Some(f) => documents(&std::fs::read_to_string(f)?).with_context(|| f.display().to_string())?.into_iter().next().unwrap_or_default(),
        None => Value::Null,
    };
    let mut globs = texts(c.get("flows"));
    if globs.is_empty() {
        globs.push("*".into());
    }
    let mut files = vec![];
    yaml_files(path, &mut files)?;
    files.sort();
    let chosen = |f: &Path| {
        let rel: Vec<String> = f.strip_prefix(path).unwrap_or(f).iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let rel: Vec<&str> = rel.iter().map(String::as_str).collect();
        let hit = |g: &str| crate::dev::glob::path_matches(g.trim_start_matches("./"), &rel);
        globs.iter().any(|g| !g.starts_with('!') && hit(g)) && !globs.iter().any(|g| g.strip_prefix('!').is_some_and(hit))
    };
    let mut flows = files.iter().filter(|f| Some(*f) != config.as_ref() && chosen(f)).map(|f| Flow::load(f)).collect::<Result<Vec<_>>>()?;
    let (inc, exc) = ([include, &texts(c.get("includeTags"))].concat(), [exclude, &texts(c.get("excludeTags"))].concat());
    flows.retain(|f| {
        let t = f.tags();
        (inc.is_empty() || t.iter().any(|t| inc.contains(t))) && !t.iter().any(|t| exc.contains(t))
    });
    ensure!(!flows.is_empty(), "{}: no flows (its config.yaml's flows, or the tags, leave none)", path.display());
    let order = texts(c["executionOrder"].get("flowsOrder"));
    let place = |f: &Flow| order.iter().position(|o| *o == f.name || *o == stem(&f.path)).unwrap_or(order.len());
    flows.sort_by_key(place);
    let behind = c["platform"]["ios"]["snapshotKeyHonorModalViews"] == json!(false);
    flows.iter_mut().for_each(|f| f.behind = behind);
    let strict = c["executionOrder"]["continueOnFailure"] == json!(false);
    let first = if strict { flows.iter().filter(|f| place(f) < order.len()).count() } else { 0 };
    Ok((flows, first))
}

fn yaml_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in std::fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let (p, t) = e.and_then(|e| Ok((e.path(), e.file_type()?)))?;
        if t.is_dir() {
            yaml_files(&p, out)?;
        } else if is_yaml(&p) {
            out.push(p);
        }
    }
    Ok(())
}

fn is_yaml(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "yaml" || e == "yml")
}

/// Whether `flow run`'s argument is a Maestro flow or a folder of them
pub fn is_maestro(p: &Path) -> bool {
    is_yaml(p) || p.is_dir()
}

// ---------------------------------------------------------------------------------------------------------------------
// ${...}

/// `s` cut into text and the scripts of its `${...}` (`\${` is text)
fn pieces(s: &str) -> Vec<std::result::Result<String, String>> {
    let (mut out, mut text, mut rest) = (vec![], String::new(), s);
    while let Some(i) = rest.find("${") {
        if let Some(t) = rest[..i].strip_suffix('\\') {
            text += t;
            text += "${";
            rest = &rest[i + 2..];
            continue;
        }
        text += &rest[..i];
        let body = &rest[i + 2..];
        let (mut depth, mut quote) = (1, None);
        let end = body.char_indices().find_map(|(j, c)| {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'' | '`') => quote = Some(c),
                (None, '{') => depth += 1,
                (None, '}') => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(j)
        });
        let Some(j) = end else {
            text += "${";
            rest = body;
            continue;
        };
        if !text.is_empty() {
            out.push(Ok(std::mem::take(&mut text)));
        }
        out.push(Err(body[..j].trim().to_string()));
        rest = &body[j + 1..];
    }
    text += rest;
    if !text.is_empty() {
        out.push(Ok(text));
    }
    out
}

/// A script that is only a variable's name: no Node needed
fn is_name(s: &str) -> bool {
    !matches!(s, "output" | "maestro" | "http" | "json" | "true" | "false" | "null") && !s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Sets `node` when a text in `v` has a script that is more than a name
fn scripts(v: &Value, node: &mut bool) {
    match v {
        Value::String(s) => *node |= pieces(s).iter().any(|p| matches!(p, Err(s) if !is_name(s))),
        Value::Array(a) => a.iter().for_each(|v| scripts(v, node)),
        Value::Object(o) => o.values().for_each(|v| scripts(v, node)),
        _ => {}
    }
}

/// The flow's variables and the Node that runs its scripts (started by the first one)
#[derive(Default)]
struct Js {
    env: BTreeMap<String, String>,
    copied: Option<String>,
    node: Option<Engine>,
}

struct Engine {
    child: std::process::Child,
    answers: std::sync::mpsc::Receiver<String>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Engine {
    fn start() -> Result<Engine> {
        let node = crate::dev::which("node").context(NO_NODE)?;
        let mut child = std::process::Command::new(node).args(["-e", include_str!("maestro.js")]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn()?;
        let out = child.stdout.take().context("node's output")?;
        let (tx, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || BufReader::new(out).lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        Ok(Engine { child, answers })
    }

    fn ask(&mut self, q: &Value) -> Result<Value> {
        writeln!(self.child.stdin.as_mut().context("node's input")?, "{q}")?;
        // longer than an http call may take (maestro.js)
        let a = self.answers.recv_timeout(Duration::from_secs(330)).map_err(|_| anyhow!("no answer from Node: it ended, or the script never does"))?;
        Ok(serde_json::from_str(&a)?)
    }
}

const NO_NODE: &str = "the flow has JavaScript, which x86Sim runs with Node: install Node (node in PATH)";

impl Js {
    /// A script's value as text, and what it printed
    fn eval(&mut self, script: &str, file: Option<&Path>) -> Result<(String, String)> {
        if is_name(script) {
            return Ok((self.env.get(script).cloned().unwrap_or_else(|| if script.is_empty() { "" } else { "undefined" }.into()), String::new()));
        }
        if self.node.is_none() {
            self.node = Some(Engine::start()?);
        }
        let q = json!({"script": script, "dir": file.and_then(Path::parent), "env": self.env, "copied": self.copied});
        let r = self.node.as_mut().context("node")?.ask(&q);
        let a = r.inspect_err(|_| self.node = None)?;
        let log = texts(a.get("log")).join("\n");
        match a["error"].as_str() {
            Some(e) => bail!("{}: {e}{}", file.map_or("script".into(), |f| f.display().to_string()), if log.is_empty() { log } else { format!("\n{log}") }),
            None => Ok((txt(&a["value"]), log)),
        }
    }

    fn fill(&mut self, s: &str) -> Result<String> {
        pieces(s).into_iter().map(|p| p.or_else(|script| self.eval(&script, None).map(|(v, _)| v))).collect()
    }

    /// `v` with every `${...}` in it replaced
    fn fill_in(&mut self, v: &Value) -> Result<Value> {
        Ok(match v {
            Value::String(s) if s.contains("${") => Value::String(self.fill(s)?),
            Value::Array(a) => Value::Array(a.iter().map(|v| self.fill_in(v)).collect::<Result<_>>()?),
            Value::Object(o) => Value::Object(o.iter().map(|(k, v)| Ok((k.clone(), self.fill_in(v)?))).collect::<Result<_>>()?),
            v => v.clone(),
        })
    }

    /// Adds variables; their values may use the ones before (`USER: ${USER || "guest"}`)
    fn define(&mut self, vars: Option<&Value>) -> Result<()> {
        let Some(Value::Object(o)) = vars else { return Ok(()) };
        if let Some((k, _)) = o.iter().find(|(_, v)| v.is_null()) {
            bail!("env {k}: has no value (\"\" for an empty one)");
        }
        let new = o.iter().map(|(k, v)| Ok((k.clone(), self.fill(&txt(v))?))).collect::<Result<Vec<_>>>()?;
        self.env.extend(new);
        Ok(())
    }
}

/// Whether a script's value is true, as Maestro's conditions take it
fn truthy(s: &str) -> bool {
    let s = s.trim();
    !(s.is_empty() || s.eq_ignore_ascii_case("false") || s == "undefined" || s == "null" || s.parse() == Ok(0.0))
}

// ---------------------------------------------------------------------------------------------------------------------
// Finding elements

/// A regular expression that must match a whole text (any case, `.` also a newline), or the text itself
struct Pattern {
    re: Option<regex_lite::Regex>,
    plain: String,
}

/// Letters beyond ASCII in lower case: this engine's any-case matching knows only ASCII's, Kotlin's all
fn lower(s: &str) -> String {
    s.chars().flat_map(|c| if c.is_ascii() { vec![c] } else { c.to_lowercase().collect() }).collect()
}

impl Pattern {
    fn of(s: &str) -> Result<Pattern> {
        let re = regex_lite::Regex::new(&format!(r"(?ism)\A(?:{})\z", lower(s)));
        // Maestro takes what is no regular expression as plain text; one that only this engine cannot read is an error
        if re.is_err() && ["(?=", "(?!", "(?<=", "(?<!", "\\p{", "\\P{"].iter().any(|x| s.contains(x)) {
            bail!("{s:?}: lookahead, lookbehind and \\p{{...}} are not supported in a selector");
        }
        Ok(Pattern { re: re.ok(), plain: s.into() })
    }

    fn is(&self, t: &str) -> bool {
        let line = t.replace('\n', " ");
        // (a label's line breaks are spaces already in the app's own tree, not in the one XCTest gives Maestro)
        self.plain == t || self.plain == line || self.plain.replace('\n', " ") == line || self.re.as_ref().is_some_and(|r| r.is_match(&lower(t)) || r.is_match(&lower(&line)))
    }
}

fn inside(all: &[Node], mut e: usize, of: usize) -> bool {
    while let Some(p) = all[e].parent {
        if p == of {
            return true;
        }
        e = p;
    }
    false
}

/// The elements a selector (a text, or its fields) matches among `scope` (places in `all`, in the tree's order), best
/// first: Orchestra's buildFilter and its Filters
fn select(sel: &Value, all: &[Node], scope: &[usize]) -> Result<Vec<usize>> {
    let plain;
    let o = match sel {
        Value::Object(o) => o,
        v => {
            plain = Args::from_iter([("text".to_string(), v.clone())]);
            &plain
        }
    };
    ensure!(!o.contains_key("css"), "css: for web flows only");
    let mut els = scope.to_vec();
    if let Some(p) = o.get("childOf") {
        let parent = select(p, all, scope)?.first().copied();
        els.retain(|e| parent.is_some_and(|p| p == *e || inside(all, *e, p)));
    }
    let scope = els.clone();
    let mut basic = false;
    for (k, v) in o {
        let yes = || v.as_bool().unwrap_or_else(|| truthy(&txt(v)));
        let want = match k.as_str() {
            "text" | "id" => Some(Pattern::of(&txt(v))?),
            _ => None,
        };
        let near = num(o, "tolerance")?.unwrap_or(0.0);
        let size = if matches!(k.as_str(), "width" | "height") { num(o, k)? } else { None };
        let is: Box<dyn Fn(&Node) -> bool> = match (k.as_str(), want) {
            ("text", Some(p)) => Box::new(move |e| [&e.value, &e.hint, &e.label].into_iter().flatten().any(|t| p.is(t))),
            ("id", Some(p)) => Box::new(move |e| e.id.as_deref().is_some_and(|i| p.is(i) || i.rsplit('/').next().is_some_and(|i| p.is(i)))),
            ("width", _) => Box::new(move |e| size.is_none_or(|s| (e.size().0 as f64 - s).abs() <= near)),
            ("height", _) => Box::new(move |e| size.is_none_or(|s| (e.size().1 as f64 - s).abs() <= near)),
            ("traits", _) => {
                let names: Vec<String> = txt(v).split_whitespace().map(str::to_string).collect();
                if let Some(t) = names.iter().find(|t| !["text", "long-text", "square"].contains(&t.as_str()) && !t.contains("${")) {
                    bail!("traits: text, long-text or square, not {t:?}");
                }
                // ("text" is every element: Maestro's iOS driver gives each one a text, if an empty one)
                Box::new(move |e| {
                    names.iter().all(|t| match t.as_str() {
                        "long-text" => e.value.as_ref().is_some_and(|v| v.chars().count() > 200),
                        "square" => (1.0 - e.size().0 as f64 / e.size().1 as f64).abs() < 0.03,
                        _ => true,
                    })
                })
            }
            ("enabled", _) => Box::new(move |e| e.enabled == yes()),
            ("selected", _) => Box::new(move |e| e.selected == yes()),
            ("focused", _) => Box::new(move |e| e.focused == yes()),
            ("checked", _) => Box::new(move |e| e.checked == yes()),
            _ => continue,
        };
        basic = true;
        els.retain(|e| is(&all[*e]));
    }
    // of matches inside one another (a button and its text) the innermost
    if basic {
        let found = els.clone();
        els.retain(|a| !found.iter().any(|b| inside(all, *b, *a)));
    }
    for (k, v) in o {
        let at: fn(&[Node], usize, usize) -> bool = match k.as_str() {
            "below" => |a, e, o| a[e].at[1] > a[o].at[1],
            "above" => |a, e, o| a[e].at[1] < a[o].at[1],
            "leftOf" => |a, e, o| a[e].at[0] < a[o].at[0],
            "rightOf" => |a, e, o| a[e].at[0] > a[o].at[0],
            "containsChild" => |a, e, o| a[o].parent == Some(e),
            "containsDescendants" => |a, e, o| inside(a, o, e),
            _ => continue,
        };
        for s in v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice) {
            // a descendant is asked by itself, the others as a selector of their own
            let others = if k == "containsDescendants" { scope.iter().map(|e| select(s, all, &[*e])).collect::<Result<Vec<_>>>()?.concat() } else { select(s, all, &scope)? };
            els.retain(|e| others.iter().any(|x| at(all, *e, *x)));
        }
    }
    if let Some(i) = num(o, "index")? {
        els.sort_by_key(|e| (all[*e].at[1], all[*e].at[0]));
        let i = if i < 0.0 { els.len() as i64 + i as i64 } else { i as i64 };
        els = usize::try_from(i).ok().and_then(|i| els.get(i).copied()).into_iter().collect();
    }
    Ok(els)
}

/// The first element of the tree a selector matches
fn first(sel: &Value, t: &Tree) -> Result<Option<Node>> {
    let all: Vec<usize> = (0..t.nodes.len()).collect();
    Ok(select(sel, &t.nodes, &all)?.first().map(|e| t.nodes[*e].clone()))
}

/// A number field (still text, maybe a script's value); a text with `${` in it is no number yet (Cmd::check)
fn num(o: &Args, k: &str) -> Result<Option<f64>> {
    match o.get(k).map(txt) {
        None => Ok(None),
        Some(s) if s.contains("${") => Ok(None),
        Some(s) => s.trim().trim_end_matches('%').replace('_', "").parse().map(Some).map_err(|_| anyhow!("{k}: a number, not {s:?}")),
    }
}

fn millis(o: &Args, k: &str, default: u64) -> Result<Duration> {
    Ok(num(o, k)?.map_or(Duration::from_millis(default), |n| Duration::from_secs_f64(n.max(0.0) / 1000.0)))
}

/// "x, y" in a box: percent of it ("50%, 85%"), or points from its corner
fn point(s: &str, [x, y, w, h]: [f64; 4]) -> Result<(f64, f64)> {
    let part = |t: &str, size: f64| -> Option<f64> {
        let t = t.trim();
        t.strip_suffix('%').map_or_else(|| t.parse().ok(), |p| p.trim().parse::<f64>().ok().map(|p| p / 100.0 * size))
    };
    s.split_once(',').and_then(|(a, b)| Some((x + part(a, w)?, y + part(b, h)?))).ok_or_else(|| anyhow!("{s:?}: a point is \"x, y\" or \"x%, y%\""))
}

/// An element's x, y, width, height
fn frame(e: &Node) -> [f64; 4] {
    [e.at[0] as f64, e.at[1] as f64, e.size().0 as f64, e.size().1 as f64]
}

fn describe(sel: &Value) -> String {
    let plain = match sel {
        Value::Object(o) if o.len() == 1 => o.get("text"),
        Value::Object(_) => None,
        v => Some(v),
    };
    plain.map_or_else(|| sel.to_string(), |t| format!("{:?}", txt(t)))
}

// ---------------------------------------------------------------------------------------------------------------------
// Running

/// What a Maestro flow needs of a phone besides its tools
pub trait Phone: flow::Phone {
    /// The screen as XCUITest sees it ([`crate::axtree::tree`])
    fn tree(&mut self, modal: bool) -> Result<Tree>;
    /// A finger from one point to another, as Maestro's driver moves it
    fn swipe(&mut self, from: (f64, f64), to: (f64, f64), ms: u64) -> Result<()>;
    /// The app as if newly installed: its data gone
    fn clear_app(&mut self, app: &str) -> Result<()>;
}

/// A failure of a kind [`Failure::kind`] names (others: [`flow::kind_of`])
#[derive(Debug)]
struct Fail(&'static str, String);

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Fail {}

enum Did {
    /// done: a line about it ("" when there is nothing to say)
    It(String),
    Skipped(String),
}

fn done(s: impl Into<String>) -> Result<Did> {
    Ok(Did::It(s.into()))
}

struct Run<'a> {
    phone: &'a mut dyn Phone,
    js: Js,
    steps: Vec<StepResult>,
    depth: usize,
    /// when the last action ended: lookups count from there
    acted: Instant,
    /// what to answer an app's question about notifications with (launchApp's permissions)
    notify: Option<bool>,
    /// what is behind a modal view counts ([`Flow::behind`])
    behind: bool,
    failure: Option<Failure>,
    watch: Watch,
    twist: Option<&'a Twist>,
    /// what the command being run did, for the rules
    act: Option<Act>,
}

/// Runs a flow: its onFlowStart, its commands until one fails or breaks one of the `rules`, its onFlowComplete in any case
pub fn run(f: &Flow, env: &BTreeMap<String, String>, rules: &[Value], twist: Option<&Twist>, phone: &mut dyn Phone) -> Report {
    let t0 = Instant::now();
    let mut rep = Report { flow: f.name.clone(), phone: phone.name(), ..Default::default() };
    let mut node = false;
    let ready = f.check(&mut node).and_then(|()| {
        ensure!(!node || crate::dev::which("node").is_some(), NO_NODE);
        rules::parse(rules)
    });
    let rules = match ready {
        Ok(r) => r,
        Err(e) => {
            rep.failure = Some(Failure { step: 0, tool: "flow".into(), kind: "invalid".into(), error: format!("{e:#}; nothing ran (every command is checked first)") });
            return rep;
        }
    };
    let mut js = Js { env: std::env::vars().filter(|(k, _)| k.starts_with("MAESTRO_")).collect(), ..Default::default() };
    js.env.insert("MAESTRO_FILENAME".into(), stem(&f.path));
    js.env.extend(env.clone());
    let mut r = Run { phone, js, steps: vec![], depth: 0, acted: Instant::now(), notify: None, behind: f.behind, failure: None, watch: Watch::default(), twist, act: None };
    let mut app = String::new();
    let res = r.js.define(f.config.get("env")).and_then(|()| {
        app = r.js.fill(&f.config.get("appId").map(txt).unwrap_or_default())?;
        r.watch = Watch::start(rules, &app, r.phone)?;
        Ok(())
    });
    let mark = (!app.is_empty()).then(|| r.phone.crash_mark(&app)).flatten();
    let res = res.and_then(|()| r.flow(f, &app));
    if let Err(e) = res {
        let fail = r.failure.get_or_insert_with(|| Failure { step: 0, tool: "flow".into(), kind: "setup".into(), error: format!("{e:#}") });
        // a failed flow whose app crashed failed because of that
        if let Some(m) = Some(&app).filter(|a| !a.is_empty()).and_then(|a| r.phone.crash_mark(a)).filter(|m| Some(m) != mark.as_ref()) {
            fail.kind = "crash".into();
            fail.error = format!("{app} crashed (new crash record {m}); the step: {}", fail.error);
        }
    }
    let late = if r.failure.is_none() { r.watch.end(r.phone).into_iter().next() } else { None };
    if let (Some((name, what)), Some(s)) = (late, r.steps.last_mut()) {
        let error = rules::broken(&name, &what);
        (s.status, s.error, s.screen) = ("failed".into(), Some(error.clone()), Some(r.phone.screen()));
        r.failure = Some(Failure { step: s.n, tool: name, kind: "rule".into(), error });
    }
    rep.rules = r.watch.finish(r.phone);
    rep.failure = r.failure;
    rep.steps = r.steps;
    rep.ok = rep.failure.is_none();
    rep.ms = t0.elapsed().as_millis() as u64;
    rep
}

impl Run<'_> {
    /// onFlowStart, the commands, and onFlowComplete also after a failure (the first failure is the flow's)
    fn flow(&mut self, f: &Flow, app: &str) -> Result<()> {
        let r = self.all(&f.start, app).and_then(|()| self.all(&f.cmds, app));
        let c = self.all(&f.complete, app);
        r.and(c)
    }

    fn all(&mut self, cmds: &[Cmd], app: &str) -> Result<()> {
        for (i, c) in cmds.iter().enumerate() {
            if let Err(e) = self.step(c, app) {
                let rest: Vec<StepResult> = cmds[i + 1..].iter().enumerate().map(|(k, c)| StepResult { status: "skipped".into(), ..self.line(c, k) }).collect();
                self.steps.extend(rest);
                return Err(e);
            }
        }
        Ok(())
    }

    /// The report's line of a command, `ahead` lines after the last
    fn line(&self, c: &Cmd, ahead: usize) -> StepResult {
        let what = c.args.get("label").map(txt).unwrap_or_else(|| c.line());
        StepResult { n: self.steps.len() + ahead + 1, step: format!("{}{what}", "  ".repeat(self.depth)), ..Default::default() }
    }

    fn step(&mut self, c: &Cmd, app: &str) -> Result<()> {
        let (at, t) = (self.steps.len(), Instant::now());
        self.steps.push(self.line(c, 0));
        self.act = None;
        let mut r = self.run(c, app);
        let ms = t.elapsed().as_millis() as u64;
        // (the commands inside one had their own look at the rules)
        if matches!(r, Ok(Did::It(_))) && c.body.is_none() && self.failure.is_none() {
            let wrong = self.watch.step(self.act.as_ref(), self.phone).into_iter().next().map(|(name, what)| ("rule", name.clone(), rules::broken(&name, &what)));
            if let Some((kind, tool, error)) = wrong.or_else(|| self.twist?.after(at + 1, app, self.phone, &mut self.watch)) {
                self.failure = Some(Failure { step: at + 1, tool, kind: kind.into(), error: error.clone() });
                self.steps[at].screen = Some(self.phone.screen());
                r = Err(anyhow!(error));
            }
        }
        let some = |s: &str| Some(s.lines().next().unwrap_or("").to_string()).filter(|s| !s.is_empty());
        let (status, output, error) = match r {
            Ok(Did::It(s)) => ("passed", some(&s), None),
            Ok(Did::Skipped(s)) => ("skipped", some(&s), None),
            Err(e) if c.args.get("optional").is_some_and(|o| truthy(&txt(o))) && !self.ruled() => {
                self.forgive(at + 1);
                ("warned", some(&format!("optional: {e:#}")), None)
            }
            Err(e) => ("failed", None, Some(e)),
        };
        // the innermost failed step has the screen
        let screen = self.steps[at].screen.take().or_else(|| (error.is_some() && self.failure.is_none()).then(|| self.phone.screen()));
        if let (Some(e), None) = (&error, &self.failure) {
            let text = format!("{e:#}");
            let kind = e.downcast_ref::<Fail>().map_or_else(|| flow::kind_of(c.name, &text), |f| f.0);
            self.failure = Some(Failure { step: at + 1, tool: c.name.into(), kind: kind.into(), error: text });
        }
        let s = &mut self.steps[at];
        (s.status, s.ms, s.output, s.screen, s.error) = (status.into(), ms, output, screen, error.as_ref().map(|e| format!("{e:#}")));
        error.map_or(Ok(()), Err)
    }

    /// A rule was broken: `optional` and `retry` do not make that good
    fn ruled(&self) -> bool {
        self.failure.as_ref().is_some_and(|f| f.kind == "rule")
    }

    /// The failures from line `from` on did not fail the flow (an optional command, one tried again)
    fn forgive(&mut self, from: usize) {
        self.failure = None;
        for s in self.steps.iter_mut().skip(from).filter(|s| s.status == "failed") {
            s.status = "warned".into();
            s.screen = None;
        }
    }

    /// The commands in a command, with variables of their own
    fn body(&mut self, c: &Cmd, app: &str) -> Result<()> {
        let Some(f) = &c.body else { return Ok(()) };
        let before = self.js.env.clone();
        self.depth += 1;
        let r = (|| {
            self.js.define(c.args.get("env"))?;
            self.js.define(f.config.get("env"))?;
            let own = self.js.fill(&f.config.get("appId").map(txt).unwrap_or_default())?;
            self.flow(f, if own.is_empty() { app } else { &own })
        })();
        self.depth -= 1;
        self.js.env = before;
        r
    }

    fn call(&mut self, tool: &str, args: Value) -> Result<String> {
        let r = self.phone.call(tool, &args);
        self.acted = Instant::now();
        r
    }

    /// The screen; an app's question about notifications is answered as launchApp's permissions say, as Maestro's
    /// driver does (no simctl privacy service covers it)
    fn look(&mut self) -> Result<Tree> {
        let s = self.phone.tree(!self.behind)?;
        let Some(allow) = self.notify else { return Ok(s) };
        let label = |e: &&El, t: &str| e.layer == "system" && e.label.as_deref().is_some_and(|l| crate::ax::canon(l).contains(t));
        if !s.snap.elements.iter().any(|e| label(&e, "Would Like to Send You Notifications")) {
            return Ok(s);
        }
        let want = if allow { "Allow" } else { "Don't Allow" };
        match s.snap.elements.iter().find(|e| e.role == "button" && e.label.as_deref().is_some_and(|l| crate::ax::canon(l) == want)) {
            Some(b) => {
                self.call("tap", json!({"target": format!("@{}", b.r)}))?;
                self.phone.tree(!self.behind)
            }
            None => Ok(s),
        }
    }

    /// Waits until the screen stands still, 3 s at most, as Maestro does after an action
    fn settle(&mut self) -> Result<Did> {
        self.call("wait", json!({"still": true, "seconds": 3, "after": "none"}))?;
        done("")
    }

    /// What is left of `t`, counted from the last action
    fn left(&self, t: Duration) -> Duration {
        t.saturating_sub(self.acted.elapsed())
    }

    fn find(&mut self, sel: &Value, within: Duration) -> Result<(Node, Tree)> {
        let t0 = Instant::now();
        loop {
            let s = self.look();
            if let Ok(s) = &s {
                if let Some(e) = first(sel, s)? {
                    return Ok((e, s.clone()));
                }
            }
            if t0.elapsed() >= within {
                s?;
                bail!(Fail("not-found", format!("element not found: {}", describe(sel))));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// [`Run::find`], once the element stands still (a page coming in, a list that scrolls on): at most 3 s
    fn still(&mut self, sel: &Value, within: Duration) -> Result<(Node, Tree)> {
        let (mut e, mut s) = self.find(sel, self.left(within))?;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(60));
            let Ok((e2, s2)) = self.find(sel, Duration::ZERO) else { break };
            let same = e2.at == e.at && !s2.snap.animating;
            (e, s) = (e2, s2);
            if same {
                break;
            }
        }
        Ok((e, s))
    }

    /// Whether the element is gone within `t`: not there for half a second, with every app answering
    fn gone(&mut self, sel: &Value, within: Duration) -> Result<bool> {
        let t0 = Instant::now();
        let mut since: Option<Instant> = None;
        loop {
            let s = self.look()?;
            if first(sel, &s)?.is_some() {
                since = None;
            } else if s.snap.busy_apps.is_empty() && since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(500) {
                return Ok(true);
            }
            if since.is_none() && t0.elapsed() >= within {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// A condition (when, while, extendedWaitUntil, the asserts), its scripts filled in: None when it holds, else why not
    fn unmet(&mut self, c: &Value, t: Duration) -> Result<Option<String>> {
        let c = match c {
            Value::Object(o) => o,
            _ => bail!("a condition is visible, notVisible, platform or true, not {c}"),
        };
        for (k, v) in c {
            let why = match k.as_str() {
                "platform" => (!txt(v).eq_ignore_ascii_case("ios")).then(|| format!("the platform is iOS, not {}", txt(v))),
                "true" => (!truthy(&txt(v))).then(|| format!("{} is not true", txt(v))),
                "visible" => match self.find(v, self.left(t)) {
                    Ok(_) => None,
                    Err(e) if e.is::<Fail>() => Some(format!("{} is not visible", describe(v))),
                    Err(e) => return Err(e),
                },
                "notVisible" => (!self.gone(v, self.left(t))?).then(|| format!("{} is visible", describe(v))),
                "label" | "optional" | "timeout" => None,
                o => bail!("a condition is visible, notVisible, platform or true, not {o:?}"),
            };
            if why.is_some() {
                return Ok(why);
            }
        }
        Ok(None)
    }

    fn assert(&mut self, c: Value, t: Duration) -> Result<Did> {
        match self.unmet(&c, t)? {
            Some(why) => bail!(Fail("expect", why)),
            None => done(""),
        }
    }

    fn run(&mut self, c: &Cmd, app: &str) -> Result<Did> {
        // a loop's condition is filled in on each round; a body's variables where they are defined
        let (later, now): (Args, Args) = c.args.clone().into_iter().partition(|(k, _)| matches!(k.as_str(), "while" | "commands" | "env"));
        let Value::Object(a) = self.js.fill_in(&Value::Object(now))? else { bail!("{}: no arguments", c.name) };
        let optional = a.get("optional").is_some_and(|o| truthy(&txt(o)));
        let wait = if optional { LOOKUP_OPTIONAL } else { LOOKUP };
        let s = |k: &str| a.get(k).map(txt).unwrap_or_default();
        let sel = || Value::Object(a.iter().filter(|(k, _)| SELECTOR.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect());
        let id = || -> Result<String> {
            let id = a.get("appId").map(txt).unwrap_or_else(|| app.to_string());
            ensure!(!id.is_empty(), "{}: no appId (the flow's settings, or the command's own)", c.name);
            Ok(id)
        };
        if let Some(w) = a.get("when") {
            if let Some(why) = self.unmet(w, LOOKUP_OPTIONAL)? {
                return Ok(Did::Skipped(why));
            }
        }
        match c.name {
            "tapOn" => self.tap(&a, sel(), wait, None),
            "doubleTapOn" => self.tap(&a, sel(), wait, Some(2)),
            "longPressOn" => self.tap(&a, sel(), wait, Some(0)),
            "assertVisible" => self.assert(json!({"visible": sel()}), wait),
            "assertNotVisible" => self.assert(json!({"notVisible": sel()}), wait),
            "assertTrue" => self.assert(json!({"true": s("condition")}), wait),
            "extendedWaitUntil" => {
                ensure!(a.contains_key("visible") || a.contains_key("notVisible"), "extendedWaitUntil: visible or notVisible");
                let t = millis(&a, "timeout", wait.as_millis() as u64)?;
                self.assert(Value::Object(a.clone()), t)
            }
            "assertDarkMode" | "assertLightMode" => {
                let now = self.call("sim_ui", json!({"setting": "appearance"}))?;
                ensure!(now.contains("dark") == (c.name == "assertDarkMode"), Fail("expect", format!("the appearance is {}", now.trim())));
                done("")
            }
            "assertScreenshot" => {
                let p = beside(&c.file, &png(&s("path")));
                let off = 100.0 - num(&a, "thresholdPercentage")?.unwrap_or(95.0);
                let mut q = json!({"baseline": p, "threshold": format!("{off}%")});
                let shot = crate::aot::scratch().join(format!("maestro-{}.png", std::process::id()));
                if let Some(crop) = a.get("cropOn") {
                    self.shot(&shot, Some(crop), wait)?;
                    q["image"] = json!(shot);
                }
                let r = self.call("screen_compare", q);
                let _ = std::fs::remove_file(&shot);
                let r = r.map_err(|e| anyhow!(Fail("expect", format!("{e:#}"))))?;
                let v: Value = serde_json::from_str(&r).unwrap_or_default();
                ensure!(v["pass"] != json!(false), Fail("expect", format!("the screen differs from {}: {}", p.display(), flow::step_line(&r))));
                done(flow::step_line(&r))
            }
            "takeScreenshot" => {
                let p = std::env::current_dir()?.join(png(&s("path")));
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)?;
                }
                self.shot(&p, a.get("cropOn"), wait)?;
                done(p.display().to_string())
            }
            "startRecording" => {
                let p = std::env::current_dir()?.join(format!("{}.mp4", s("path").trim_end_matches(".mp4")));
                self.call("sim_record_video", json!({"action": "start", "path": p})).map(|_| Did::It(p.display().to_string()))
            }
            "stopRecording" => self.call("sim_record_video", json!({"action": "stop"})).map(|r| Did::It(flow::step_line(&r))),
            "back" => done("no such thing on iOS: nothing done, as in Maestro"),
            "setAirplaneMode" | "toggleAirplaneMode" => done("iOS simulators have none: nothing done, as in Maestro"),
            "clearKeychain" => self.call("sim_keychain_reset", json!({})).and_then(|_| done("")),
            "hideKeyboard" => self.hide_keyboard(),
            "scroll" => self.swipe_by((0.5, 0.5), (0.5, 0.1), 333),
            "inputText" => self.input(&s("text")),
            "pasteText" => match self.js.copied.clone() {
                Some(t) => self.input(&t),
                None => done("nothing was copied"),
            },
            "setClipboard" => {
                self.js.copied = Some(s("text"));
                done("")
            }
            "copyTextFrom" => {
                let (e, _) = self.find(&sel(), self.left(wait))?;
                let t = [e.value, e.hint, e.label].into_iter().flatten().find(|t| !t.is_empty());
                self.js.copied = Some(t.ok_or_else(|| anyhow!("{}: has no text to copy", describe(&sel())))?);
                done("")
            }
            "eraseText" => self.erase(num(&a, "charactersToErase")?.unwrap_or(50.0) as usize),
            "launchApp" => self.launch(&a, &id()?),
            "setPermissions" => self.permissions(&id()?, a.get("permissions")).and_then(|()| done("")),
            "stopApp" | "killApp" => self.call("app_terminate", json!({"bundle_id": id()?})).map(|r| Did::It(flow::step_line(&r))),
            "clearState" => self.phone.clear_app(&id()?).and_then(|()| done("")),
            "openLink" => self.call("open_url", json!({"url": s("link")})).and_then(|_| done("")),
            "pressKey" => self.key(&s("key")),
            "swipe" => self.swipe(&a, wait),
            "scrollUntilVisible" => self.scroll_to(&a),
            "waitForAnimationToEnd" => self.call("wait", json!({"still": true, "seconds": millis(&a, "timeout", 15000)?.as_secs_f64(), "after": "none"})).map(|r| Did::It(flow::step_line(&r))),
            "setLocation" => self.call("sim_location", json!({"action": "set", "lat": num(&a, "latitude")?, "lon": num(&a, "longitude")?})).and_then(|_| done("")),
            "travel" => {
                let at = |p: &Value| Some(point(&txt(p), [0.0; 4]).ok().map(|(a, b)| json!([a, b]))?);
                let points: Option<Vec<Value>> = a.get("points").and_then(Value::as_array).and_then(|p| p.iter().map(at).collect());
                let mut q = json!({"action": "route", "points": points.context("travel: points, each \"latitude,longitude\"")?});
                if let Some(v) = num(&a, "speed")? {
                    q["speed"] = json!(v);
                }
                self.call("sim_location", q).and_then(|_| done(""))
            }
            "setOrientation" => {
                let o = match s("orientation").to_uppercase().as_str() {
                    "PORTRAIT" => "portrait",
                    "UPSIDE_DOWN" => "portraitUpsideDown",
                    "LANDSCAPE_LEFT" => "landscapeLeft",
                    "LANDSCAPE_RIGHT" => "landscapeRight",
                    o => bail!("setOrientation: PORTRAIT, UPSIDE_DOWN, LANDSCAPE_LEFT or LANDSCAPE_RIGHT, not {o:?}"),
                };
                self.call("sim_orientation", json!({"set": o}))?;
                self.settle()
            }
            "setDarkMode" | "toggleDarkMode" => {
                let dark = match s("value").to_lowercase().as_str() {
                    "" => !self.call("sim_ui", json!({"setting": "appearance"}))?.contains("dark"),
                    "enabled" | "true" => true,
                    "disabled" | "false" => false,
                    o => bail!("setDarkMode: enabled or disabled, not {o:?}"),
                };
                self.call("sim_ui", json!({"setting": "appearance", "value": if dark { "dark" } else { "light" }})).and_then(|_| done(""))
            }
            "addMedia" => {
                let files: Vec<PathBuf> = texts(a.get("files")).iter().map(|f| beside(&c.file, f)).collect();
                self.call("sim_addmedia", json!({"paths": files})).and_then(|_| done(""))
            }
            "evalScript" => done(""),
            "runScript" => {
                let p = beside(&c.file, &s("file"));
                let script = std::fs::read_to_string(&p).with_context(|| format!("runScript: {}", p.display()))?;
                let before = self.js.env.clone();
                let r = self.js.define(later.get("env")).and_then(|()| self.js.eval(&script, Some(&p)));
                self.js.env = before;
                done(r?.1)
            }
            "runFlow" => self.body(c, app).and_then(|()| done("")),
            "retry" => {
                let more = (num(&a, "maxRetries")?.unwrap_or(1.0) as usize).min(3);
                for k in 0.. {
                    let from = self.steps.len();
                    match self.body(c, app) {
                        Err(_) if k < more && !self.ruled() => self.forgive(from),
                        r => return r.and_then(|()| done(if k > 0 { format!("passed on try {}", k + 1) } else { String::new() })),
                    }
                }
                done("")
            }
            "repeat" => {
                let times = num(&a, "times")?.map_or(u64::MAX, |n| n as u64);
                ensure!(times < u64::MAX || later.contains_key("while"), "repeat: times or while");
                let mut k = 0;
                while k < times {
                    if let Some(w) = later.get("while") {
                        let w = self.js.fill_in(w)?;
                        if self.unmet(&w, LOOKUP_OPTIONAL)?.is_some() {
                            break;
                        }
                    }
                    self.body(c, app)?;
                    k += 1;
                }
                if k == 0 {
                    return Ok(Did::Skipped("its condition was not met".into()));
                }
                done(format!("{k} time(s)"))
            }
            n if n.starts_with("inputRandom") => self.input(&random(&n["inputRandom".len()..], num(&a, "length")?.unwrap_or(8.0) as usize)),
            n => bail!("{n}: not available in x86Sim"),
        }
    }

    /// tapOn; `times`: 2 for a double tap, 0 for a long press
    fn tap(&mut self, a: &Args, sel: Value, wait: Duration, times: Option<u32>) -> Result<Did> {
        self.act = sel.as_str().map(str::to_string).or_else(|| Some(txt(sel.get("text")?))).or_else(|| Some(format!("id:{}", txt(sel.get("id")?)))).map(|t| Act::new("tap", &t));
        let at = a.get("point").map(txt);
        let anywhere = sel.as_object().is_none_or(Map::is_empty);
        ensure!(!anywhere || at.is_some(), "a selector (text, id, ...) or a point");
        let n = match times {
            Some(n) => n,
            None => num(a, "repeat")?.map_or(1, |n| n.max(1.0) as u32),
        };
        let n = if n == 1 && self.twist.is_some_and(|t| t.doubles(self.steps.len())) { 2 } else { n };
        for retry in [a.get("retryTapIfNoChange").is_some_and(|v| truthy(&txt(v))), false] {
            let (s, p) = if anywhere {
                let s = self.look()?;
                let p = point(at.as_deref().unwrap_or(""), [0.0, 0.0, s.snap.screen.0, s.snap.screen.1])?;
                (s, p)
            } else {
                let (e, s) = self.still(&sel, wait)?;
                let p = at.as_deref().map(|p| point(p, frame(&e))).transpose()?.unwrap_or_else(|| e.center());
                (s, p)
            };
            let was = s.signature();
            // where no finger reaches the screen (a TV's remote, a Vision Pro) the element there is named instead
            let named = s.snap.elements.iter().filter(|_| matches!(s.snap.platform.as_str(), "tvos" | "xros")).find(|e| {
                let [x, y, w, h] = e.frame;
                e.layer != "status" && p.0 >= x && p.0 <= x + w && p.1 >= y && p.1 <= y + h
            });
            let mut q = named.map_or_else(|| json!({"x": p.0, "y": p.1}), |e| json!({"target": format!("@{}", e.r)}));
            match n {
                0 => {
                    q["ms"] = json!(3000);
                    self.call("long_press", q)?;
                }
                1 => drop(self.call("tap", q)?),
                n => {
                    self.phone.taps(p, n, millis(a, "delay", 100)?)?;
                    self.settle()?;
                }
            }
            if !retry || self.look()?.signature() != was {
                break;
            }
        }
        done("")
    }

    fn launch(&mut self, a: &Args, id: &str) -> Result<Did> {
        let on = |k: &str| a.get(k).is_some_and(|v| truthy(&txt(v)));
        if on("clearKeychain") {
            self.call("sim_keychain_reset", json!({}))?;
        }
        if on("clearState") {
            self.phone.clear_app(id)?;
        }
        let stop = a.get("stopApp").is_none_or(|v| truthy(&txt(v)));
        match a.get("permissions") {
            Some(p) => self.permissions(id, Some(p))?,
            // all of them unless the flow says otherwise; an app that is not installed is the launch's error. Not when
            // the app is to go on: a permission granted ends a running app (Apple's simctl privacy does too)
            None if stop => drop(self.permissions(id, Some(&json!({"all": "allow"})))),
            None => {}
        }
        if stop {
            self.call("app_terminate", json!({"bundle_id": id, "after": "none"}))?;
        }
        // as Maestro passes them: a text as UserDefaults reads it (-key value), true, false and numbers without the dash
        let args: Vec<String> = a.get("arguments").and_then(Value::as_object).into_iter().flatten().flat_map(|(k, v)| [if v.is_string() { format!("-{k}") } else { k.clone() }, txt(v)]).collect();
        self.call("app_launch", json!({"bundle_id": id, "args": args, "watch_s": 0}))?;
        self.act = Some(Act::new("app_launch", id));
        done("")
    }

    /// Maestro's permissions as simctl privacy's services; notifications: asked by the app, answered in [`Run::look`]
    fn permissions(&mut self, id: &str, p: Option<&Value>) -> Result<()> {
        for (name, v) in p.and_then(Value::as_object).into_iter().flatten() {
            let v = txt(v).to_lowercase();
            let action = match v.as_str() {
                "allow" | "always" | "inuse" | "limited" => "grant",
                "deny" | "never" => "revoke",
                "unset" => "reset",
                o => bail!("permissions: {name}: allow, deny or unset, not {o:?}"),
            };
            if matches!(name.as_str(), "all" | "notifications") {
                self.notify = (action != "reset").then_some(action == "grant");
            }
            let service = match name.as_str() {
                "location" if v == "always" => "location-always",
                "medialibrary" => "media-library",
                "contacts" if v == "limited" => "contacts-limited",
                n if crate::simctl::PRIVACY_SERVICES.contains(&n) => n,
                // Android's, and what has no simctl service (notifications, usertracking, faceid, speech)
                _ => continue,
            };
            self.call("sim_privacy", json!({"action": action, "service": service, "bundle_id": id}))?;
        }
        Ok(())
    }

    fn input(&mut self, text: &str) -> Result<Did> {
        self.call("type", json!({"text": text}))?;
        self.act = Some(Act::new("type", text));
        done("")
    }

    /// The last `n` letters of the field with the focus taken out, as the software keyboard would: a press on a hardware
    /// key makes iOS take a hardware keyboard as in use, and the software one stays away from then on
    fn erase(&mut self, n: usize) -> Result<Did> {
        let s = self.look()?;
        let field = s.snap.focused_el().filter(|e| e.role != "securefield").and_then(|e| e.value.clone());
        match field.map(|v| v.chars().collect::<Vec<_>>()) {
            Some(v) => {
                let left: String = v[..v.len().saturating_sub(n)].iter().collect();
                self.call("type", json!({"text": left, "clear": true}))?;
            }
            None => {
                for _ in 0..n {
                    self.call("key", json!({"key": "delete", "after": "none"}))?;
                }
            }
        }
        done("")
    }

    fn key(&mut self, name: &str) -> Result<Did> {
        let (tool, q) = match name.to_lowercase().as_str() {
            // into the field with the focus; without one, the key
            "enter" if self.call("type", json!({"text": "\n"})).is_ok() => return done(""),
            "enter" => ("key", json!({"key": "return"})),
            "backspace" => return self.erase(1),
            k @ ("tab" | "escape") => ("key", json!({"key": k})),
            k @ ("home" | "lock") => ("press", json!({"button": k})),
            "volume up" => ("press", json!({"button": "volup"})),
            "volume down" => ("press", json!({"button": "voldown"})),
            "remote dpad up" => ("key", json!({"key": "up"})),
            "remote dpad down" => ("key", json!({"key": "down"})),
            "remote dpad left" => ("key", json!({"key": "left"})),
            "remote dpad right" => ("key", json!({"key": "right"})),
            "remote dpad center" => ("press", json!({"button": "select"})),
            "remote media play pause" => ("press", json!({"button": "playpause"})),
            "remote menu" => ("press", json!({"button": "menu"})),
            // as in Maestro, whose iOS driver passes over the keys an iPhone has not
            _ => return done(format!("no {name} key on iOS: nothing done")),
        };
        self.call(tool, q)?;
        done("")
    }

    /// A keyboard on screen: its delete key, as Maestro's driver looks for it
    fn keyboard(&mut self) -> Result<bool> {
        Ok(self.look()?.nodes.iter().any(|e| e.id.as_deref() == Some("delete")))
    }

    fn hide_keyboard(&mut self) -> Result<Did> {
        // Maestro's two short swipes: one down the screen's middle, one across it
        for to in [(0.5, 0.47), (0.47, 0.5)] {
            if !self.keyboard()? {
                return done("");
            }
            self.swipe_by((0.5, 0.5), to, 50)?;
        }
        ensure!(!self.keyboard()?, "the keyboard did not go: tap something that is not a control instead");
        done("")
    }

    /// A swipe between two points given as parts of the screen
    fn swipe_by(&mut self, from: (f64, f64), to: (f64, f64), ms: u64) -> Result<Did> {
        let (w, h) = self.look()?.snap.screen;
        self.swipe_at((from.0 * w, from.1 * h), (to.0 * w, to.1 * h), ms)
    }

    fn swipe_at(&mut self, from: (f64, f64), to: (f64, f64), ms: u64) -> Result<Did> {
        self.phone.swipe(from, to, ms)?;
        self.settle()
    }

    fn swipe(&mut self, a: &Args, wait: Duration) -> Result<Did> {
        let ms = millis(a, "duration", 400)?.as_millis() as u64;
        let dir = a.get("direction").map(|d| txt(d).to_uppercase());
        if let (Some(f), Some(d)) = (a.get("from"), &dir) {
            let (e, s) = self.find(f, self.left(wait))?;
            let p = f.get("point").map(|p| point(&txt(p), frame(&e))).transpose()?.unwrap_or_else(|| e.center());
            return self.swipe_at(p, edge(d, p, s.snap.screen)?, ms);
        }
        if let Some(d) = dir {
            let (from, to) = match d.as_str() {
                "UP" => ((0.5, 0.9), (0.5, 0.1)),
                "DOWN" => ((0.5, 0.2), (0.5, 0.9)),
                "LEFT" => ((0.9, 0.5), (0.1, 0.5)),
                "RIGHT" => ((0.1, 0.5), (0.9, 0.5)),
                o => bail!("direction: UP, DOWN, LEFT or RIGHT, not {o:?}"),
            };
            return self.swipe_by(from, to, ms);
        }
        let (Some(from), Some(to)) = (a.get("start"), a.get("end")) else { bail!("swipe: a direction, or start and end") };
        let (w, h) = self.look()?.snap.screen;
        self.swipe_at(point(&txt(from), [0.0, 0.0, w, h])?, point(&txt(to), [0.0, 0.0, w, h])?, ms)
    }

    fn scroll_to(&mut self, a: &Args) -> Result<Did> {
        let sel = a.get("element").context("scrollUntilVisible: element")?;
        let dir = a.get("direction").map_or("DOWN".into(), |d| txt(d).to_uppercase());
        // the way the finger goes
        let finger = match dir.as_str() {
            "DOWN" => "UP",
            "UP" => "DOWN",
            "RIGHT" => "LEFT",
            "LEFT" => "RIGHT",
            o => bail!("direction: UP, DOWN, LEFT or RIGHT, not {o:?}"),
        };
        let ms = (1000.0 * (100.0 - num(a, "speed")?.unwrap_or(40.0).clamp(0.0, 100.0)) / 100.0) as u64 + 1;
        let part = num(a, "visibilityPercentage")?.unwrap_or(100.0) / 100.0;
        let center = a.get("centerElement").is_some_and(|v| truthy(&txt(v)));
        let (t0, within, mut tries) = (Instant::now(), millis(a, "timeout", 20000)?, 0);
        loop {
            let s = self.look()?;
            let (w, h) = s.snap.screen;
            if let Some(e) = first(sel, &s)? {
                let [x, y, ew, eh] = frame(&e);
                let seen = e.shown((w, h));
                let mid = match dir.as_str() {
                    "DOWN" => y + eh / 2.0 < 0.7 * h,
                    "UP" => y + eh / 2.0 > 0.3 * h,
                    "RIGHT" => x + ew / 2.0 < 0.7 * w,
                    _ => x + ew / 2.0 > 0.3 * w,
                };
                // the last rows never reach the middle: after a few tries being seen is enough
                if seen + 0.005 >= part && (!center || mid || tries > 4) {
                    return done("");
                }
                tries += 1;
            }
            if t0.elapsed() >= within {
                bail!(Fail("not-found", format!("{} did not come into view within {} s", describe(sel), within.as_secs_f64())));
            }
            let c = (w / 2.0, h / 2.0);
            self.swipe_at(c, edge(finger, c, (w, h))?, ms)?;
        }
    }

    fn shot(&mut self, path: &Path, crop: Option<&Value>, wait: Duration) -> Result<()> {
        let mut q = json!({"path": path, "scale": 1});
        if let Some(c) = crop {
            q["region"] = json!(frame(&self.find(c, self.left(wait))?.0));
        }
        self.phone.call("screenshot", &q).map(drop)
    }
}

/// Where a swipe from `p` in a direction ends: a tenth of the screen before its edge
fn edge(dir: &str, p: (f64, f64), (w, h): (f64, f64)) -> Result<(f64, f64)> {
    Ok(match dir {
        "UP" => (p.0, 0.1 * h),
        "DOWN" => (p.0, 0.9 * h),
        "LEFT" => (0.1 * w, p.1),
        "RIGHT" => (0.9 * w, p.1),
        o => bail!("direction: UP, DOWN, LEFT or RIGHT, not {o:?}"),
    })
}

fn png(p: &str) -> String {
    format!("{}.png", p.strip_suffix(".png").unwrap_or(p))
}

/// inputRandom...'s text
fn random(kind: &str, len: usize) -> String {
    use std::hash::{BuildHasher, Hasher};
    let roll = |n: usize| std::collections::hash_map::RandomState::new().build_hasher().finish() as usize % n.max(1);
    let of = |set: &[&str]| set[roll(set.len())].to_string();
    let chars = |set: &str, n: usize| (0..n).map(|_| set.as_bytes()[roll(set.len())] as char).collect::<String>();
    const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";
    match kind {
        "Number" => chars("123456789", len.min(1)) + &chars("0123456789", len.saturating_sub(1)),
        "Email" => format!("{}@example.com", chars(LETTERS, 10)),
        "PersonName" => format!("{} {}", of(&["Ada", "Alan", "Grace", "Linus", "Maria", "Noor"]), of(&["Berg", "Costa", "Khan", "Novak", "Okafor", "Silva"])),
        "CityName" => of(&["Accra", "Lima", "Oslo", "Osaka", "Porto", "Quito"]),
        "CountryName" => of(&["Brazil", "Ghana", "Japan", "Norway", "Peru", "Portugal"]),
        "ColorName" => of(&["blue", "green", "orange", "purple", "red", "yellow"]),
        _ => chars(LETTERS, len),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// A folder's report

/// `x86sim flow run FOLDER --json`, MCP flow_run with a folder: the reports of its flows
#[derive(Debug, Clone, Serialize, Default, JsonSchema)]
pub struct Suite {
    pub schema: Schema<1>,
    /// every flow ran and passed
    pub ok: bool,
    pub ms: u64,
    pub flows: Vec<Report>,
    /// flows not run: one of the executionOrder failed and its continueOnFailure is false
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_run: Vec<String>,
}

/// Runs the flows of a [`plan`] one after another; `say` hears each report
pub fn run_all((flows, strict): (Vec<Flow>, usize), env: &BTreeMap<String, String>, rules: &[Value], phone: &mut dyn Phone, say: &mut dyn FnMut(&Report)) -> Suite {
    let t0 = Instant::now();
    let mut s = Suite::default();
    for (i, f) in flows.iter().enumerate() {
        let r = run(f, env, rules, None, phone);
        say(&r);
        let stop = !r.ok && i < strict;
        s.flows.push(r);
        if stop {
            s.not_run = flows[i + 1..].iter().map(|f| f.name.clone()).collect();
            break;
        }
    }
    s.ok = s.flows.iter().all(|r| r.ok);
    s.ms = t0.elapsed().as_millis() as u64;
    s
}

#[cfg(test)]
#[path = "maestro_tests.rs"]
mod tests;
