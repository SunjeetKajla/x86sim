//! x86sim flow (`x86sim flow run|shrink|record`), MCP flow_run, flow_shrink, flow_record: x86sim_core::flow on one
//! phone, its steps run by this binary's tool dispatch (mcp.rs `call`, as batch's steps are), in this process.
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::collections::BTreeMap;
use x86sim_core::{apps, ax, axtree, devctl, devlife, disturb, flow, instance, maestro, net, pool, replies, rules, saved, sim};

/// A flow's phone: one device's MCP tools, and the boot steps its setup takes
pub struct Phone(pub instance::Instance);

impl Phone {
    /// After a boot: back at its home screen (the pool's wait: SpringBoard answering, its icons named)
    fn home(&mut self, did: String) -> Result<String> {
        let t0 = std::time::Instant::now();
        pool::wait_home(&self.0.id, 600, &mut |l: &str| tracing::info!(component = "flow", "{l}"))?;
        self.0 = instance::load(&self.0.dir);
        Ok(format!("{did}; at its home screen after {:.1} s", t0.elapsed().as_secs_f64()))
    }

    fn stop(&self) -> Result<()> {
        if devlife::running(&self.0.dir) {
            sim::stop(&self.0.dir)?;
        }
        Ok(())
    }
}

impl AsRef<instance::Instance> for Phone {
    fn as_ref(&self) -> &instance::Instance {
        &self.0
    }
}

impl flow::Phone for Phone {
    fn name(&self) -> String {
        self.0.name.clone()
    }

    fn check(&self, tool: &str, args: &Value) -> Result<()> {
        anyhow::ensure!(super::all_tools().as_array().is_some_and(|v| v.iter().any(|t| t["name"] == tool)), "{tool}: no such tool");
        match super::unknown_args(tool, args) {
            Some(e) => bail!(e),
            None => Ok(()),
        }
    }

    fn call(&mut self, tool: &str, args: &Value) -> Result<String> {
        super::call_on(&self.0, tool, args)
    }

    fn taps(&mut self, (x, y): (f64, f64), n: u32, delay: std::time::Duration) -> Result<()> {
        let sp = ax::front_space(&self.0);
        for i in 0..n {
            if i > 0 {
                std::thread::sleep(delay);
            }
            ax::touch_at(&self.0, sp, x, y, 60);
        }
        Ok(())
    }

    fn screen(&mut self) -> String {
        match ax::snapshot(&self.0, ax::SnapOpts::default()) {
            Ok(s) => s.text(),
            Err(e) => format!("(no snapshot: {e:#})"),
        }
    }

    fn vary(&mut self, replies: &[replies::Reply]) -> Result<()> {
        net::vary(&self.0, replies)
    }

    fn crash_mark(&mut self, app: &str) -> Option<String> {
        devctl::crash_mark(&self.0.dir, app).map(|p| p.display().to_string())
    }

    fn restore(&mut self, name: &str) -> Result<String> {
        self.stop()?;
        let (dir, did) = saved::restore(name, &self.0.name, true)?;
        sim::start_wait(&dir, 300)?;
        self.0 = instance::load(&dir);
        self.home(did)
    }

    fn restart(&mut self) -> Result<String> {
        sim::restart(&self.0.dir)?;
        self.home("restarted".into())
    }

    fn erase(&mut self) -> Result<String> {
        self.stop()?;
        let did = flow::Phone::call(self, "sim_erase", &json!({}))?;
        sim::start_wait(&self.0.dir, 300)?;
        self.home(flow::step_line(&did))
    }
}

impl maestro::Phone for Phone {
    fn tree(&mut self, modal: bool) -> Result<axtree::Tree> {
        axtree::tree(&self.0, modal)
    }

    fn swipe(&mut self, from: (f64, f64), to: (f64, f64), ms: u64) -> Result<()> {
        ax::swipe_as_xctest(&self.0, from, to, ms);
        Ok(())
    }

    fn clear_app(&mut self, app: &str) -> Result<()> {
        apps::clear(&self.0, app)
    }
}

pub fn tools(phone: &Value) -> Vec<Value> {
    let file = json!({"type": "string", "description": "the flow file (TOML or JSON) on this machine"});
    let run_file = json!({"type": "string", "description": "the flow file (TOML or JSON) on this machine, a Maestro flow (.yaml) or a folder of Maestro flows"});
    let env = json!({"type": "object", "additionalProperties": {"type": "string"}, "description": "Maestro flows: their variables (maestro test -e)"});
    let tags = json!({"type": "array", "items": {"type": "string"}, "description": "a folder of Maestro flows: only those with one of these tags (include_tags), none with one of these (exclude_tags)"});
    let inline = json!({"type": "object", "description": "the flow itself, as its JSON file has it: {name, setup: {app, reset, from_saved, env}, steps: [{\"tap\": \"General\"}, ...], rules}"});
    let disturb = json!({"type": "string", "description": "run the flow (one, not a folder) twice as it is, then once per kind with this happening after every step, and say whether it still passes and ends on the same screen, else after which step it makes the difference: all, or some of leave (home and back), lock, rotate, text-size, dark, memory; double-tap (each tap twice) and reopen (the app ended and started) only when named. Commas between them. Answers a flow-disturb report instead. Takes a run per kind and more to find a step: minutes."});
    let vary = json!({"type": "integer", "minimum": 1, "description": "run the flow (one, not a folder) this many times with the app's requests (URLSession, third-party apps) answered 0 to 3 s later, another way each time, to find what only shows with some timing: a payment sent twice. A broken rule, a crash or a failed step is run again 10 times to say how often it comes. seed: the same one gives the same delays (answered when none is given); vary_run: only the run of this number; fail_replies: some requests fail as well (a step that fails then is only counted). Answers a flow-replies report. A run each: minutes."});
    let rules = json!({"type": "array", "items": {"type": "object"}, "description": "what must hold after every step, besides the flow's own rules: {name, always | never: CONDITION} (when: only on a screen that shows this; after: from then on; until: no longer once this shows), {after: {tap: \"Save\"}, expect: {target: \"Saved\", timeout: 2}}, {at_most: 1, of: {request: \"POST /charge\"}, per: {tap: \"Pay\"}}. A condition is a target, or expect's arguments."});
    vec![
        json!({"name": "flow_run", "description": "Run a flow: a test as a file of steps (TOML or JSON; docs/AGENT-TOOLS.md \"Flows\"). Its setup first (from_saved: the phone made again from a saved state; reset: none / app / restart / erase; env: sim_env's settings; app: terminated, then launched), then each step, one action each with the same arguments as its tool here (tap = \"General\", expect = {target = \"About\", timeout = 5}), until one fails. Every step is checked before the first one runs. Answers each step's result and time; for the failed one its error, the kind of failure (expect, timeout, not-found, crash: the setup app's new crash record, rule: one of the rules was broken, error) and the screen as text then. junit: also write a JUnit XML report to that file.",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "file": run_file, "flow": inline, "junit": {"type": "string"}, "env": env, "include_tags": tags, "exclude_tags": tags, "rules": rules, "disturb": disturb, "vary_replies": vary, "seed": {"type": "integer"}, "vary_run": {"type": "integer"}, "fail_replies": {"type": "boolean"}}}}),
        json!({"name": "flow_shrink", "description": "Shrink a failing flow to the fewest steps that still fail (delta debugging, ddmin: 1-minimal, removing any one more step makes it pass). Each try runs the flow's setup first, so give it one that resets what the steps change. Still fails: the same kind of failure at the same step (a crash of the app at any step); check: a shell command run after each try instead (the try's report as JSON in $X86SIM_FLOW_REPORT; exit 0: still fails). Results are cached by subset; max_tries (default 200) caps the tries. Writes the shrunk flow to out (default: FILE.min.toml beside the file) and answers which steps it kept, the tries and the time.",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "file": file, "flow": inline, "out": {"type": "string"}, "check": {"type": "string"}, "max_tries": {"type": "integer", "minimum": 1}, "rules": rules}}}),
        json!({"name": "flow_record", "description": "Record a flow: start: from now on every action, wait_for, expect, wait and screenshot done on the phone (these tools, batch steps and the CLI's agent commands, by anyone) that succeeds becomes a step; app names the setup's app. stop: the recording written to out (TOML or JSON by its extension) and ended. status: the steps so far.",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "action": {"type": "string", "enum": ["start", "stop", "status"]}, "out": {"type": "string"}, "app": {"type": "string"}}, "required": ["action"]}}),
    ]
}

/// The flow a call names: `file`, or the flow inline (`flow`)
fn flow_of(a: &Value) -> Result<(flow::Flow, Option<PathBuf>)> {
    match (a["file"].as_str().filter(|f| !f.is_empty()), a.get("flow").filter(|f| !f.is_null())) {
        (Some(f), None) => Ok((flow::Flow::load(&flow::named(f))?, Some(flow::named(f)))),
        (None, Some(v)) => Ok((flow::Flow::parse(&v.to_string(), false)?, None)),
        _ => bail!("file (a flow file) or flow (the flow itself), one of them"),
    }
}

fn rules_of(a: &Value) -> Vec<Value> {
    a["rules"].as_array().cloned().unwrap_or_default()
}

/// A call of one of its tools (mod.rs FAMILIES asks it for no other)
pub fn call(name: &str, a: &Value, phone: &dyn Fn() -> Result<instance::Instance>) -> Option<Result<Value>> {
    Some((|| -> Result<Value> {
        let inst = phone()?;
        match name {
            "flow_run" if a["disturb"].as_str().is_some_and(|d| !d.is_empty()) || a["vary_replies"].as_u64().is_some() => {
                let env = a["env"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
                let it = match a["file"].as_str().map(flow::named) {
                    Some(f) => runner(&f, &env, rules_of(a))?,
                    None => runner_of(flow_of(a)?.0, rules_of(a)),
                };
                let say = &|l: &str| tracing::info!(component = "flow", "{l}");
                if let Some(runs) = a["vary_replies"].as_u64() {
                    let plan = replies::Plan { runs: runs as usize, seed: a["seed"].as_u64().unwrap_or_else(any_seed), only: a["vary_run"].as_u64().map(|n| vec![n as usize]), fail: a["fail_replies"] == true };
                    return x86sim_core::json::value(&varied(it, &plan, vec![inst], say)?);
                }
                x86sim_core::json::value(&disturbed(it, a["disturb"].as_str().unwrap_or(""), vec![inst], say)?)
            }
            "flow_run" if a["file"].as_str().is_some_and(|f| maestro::is_maestro(&flow::named(f))) => {
                let list = |k: &str| a[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
                let path = flow::named(a["file"].as_str().unwrap_or(""));
                let env = a["env"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
                maestro_run(&path, (&list("include_tags"), &list("exclude_tags")), &env, &rules_of(a), a["junit"].as_str(), inst, &mut |_| {})
            }
            "flow_run" => {
                let (mut f, _) = flow_of(a)?;
                f.rules.extend(rules_of(a));
                let r = flow::run(&f, None, &mut Phone(inst));
                if let Some(j) = a["junit"].as_str().filter(|j| !j.is_empty()) {
                    std::fs::write(j, r.junit())?;
                }
                x86sim_core::json::value(&r)
            }
            "flow_shrink" => {
                let (mut f, file) = flow_of(a)?;
                f.rules.extend(rules_of(a));
                let (s, _) = shrink(&f, file.as_deref(), a["out"].as_str(), a["check"].as_str(), a["max_tries"].as_u64().unwrap_or(200) as usize, &mut Phone(inst), &mut |l: &str| tracing::info!(component = "flow", "{l}"))?;
                x86sim_core::json::value(&s)
            }
            _ => record(&inst, a["action"].as_str().unwrap_or(""), a["out"].as_str(), a["app"].as_str()),
        }
    })())
}

/// A flow as something to run again and again, and the app it is about
type Runner = (String, Box<dyn Fn(Option<&disturb::Twist>, &mut Phone) -> flow::Report + Send + Sync>);

/// The flow at `path`, ours or Maestro's
fn runner(path: &Path, env: &BTreeMap<String, String>, rules: Vec<Value>) -> Result<Runner> {
    if !maestro::is_maestro(path) {
        return Ok(runner_of(flow::Flow::load(path)?, rules));
    }
    anyhow::ensure!(!path.is_dir(), "one flow, not a folder");
    let (f, env) = (maestro::Flow::load(path)?, env.clone());
    Ok((f.app(), Box::new(move |t, p| maestro::run(&f, &env, &rules, t, p))))
}

fn runner_of(mut f: flow::Flow, rules: Vec<Value>) -> Runner {
    f.rules.extend(rules);
    (f.setup.app.clone().unwrap_or_default(), Box::new(move |t, p| flow::run_with(&f, None, t, p)))
}

/// `share` on each of the devices at once with its part, and all the answers
fn at_once<P: Send, T: Send>(parts: Vec<P>, devs: Vec<instance::Instance>, share: impl Fn(P, Phone) -> Result<T> + Sync) -> Result<Vec<T>> {
    std::thread::scope(|s| {
        let all: Vec<_> = parts.into_iter().zip(devs).map(|(p, d)| s.spawn(|| share(p, Phone(d)))).collect();
        all.into_iter().map(|t| t.join().unwrap_or_else(|_| bail!("a device's share stopped"))).collect()
    })
}

/// The flow with each disturbance, the kinds dealt to the devices
fn disturbed((app, run): Runner, kinds: &str, devs: Vec<instance::Instance>, say: &(dyn Fn(&str) + Sync)) -> Result<disturb::Disturbed> {
    anyhow::ensure!(!app.is_empty(), "disturb: the flow names no app ([setup] app)");
    let kinds = disturb::Kind::list(kinds)?;
    let parts = (0..devs.len().min(kinds.len())).map(|i| kinds.iter().skip(i).step_by(devs.len()).copied().collect::<Vec<_>>()).collect();
    let all = at_once(parts, devs, |k, mut p| disturb::disturb(&k, &mut p, &*run, &mut |l| say(l)))?;
    Ok(disturb::Disturbed::together(all, &kinds))
}

/// The flow with varied replies, the runs dealt to the devices
fn varied((app, run): Runner, plan: &replies::Plan, devs: Vec<instance::Instance>, say: &(dyn Fn(&str) + Sync)) -> Result<replies::Varied> {
    let all = at_once(plan.deal(devs.len()), devs, |plan, mut p| replies::vary(&app, &plan, &mut p, &|p| run(None, p), &mut |l| say(l)))?;
    Ok(replies::Varied::together(all))
}

/// A seed nobody chose: small enough to type
fn any_seed() -> u64 {
    (x86sim_core::now() * 1000.0) as u64 % 100_000
}

/// Runs the Maestro flow or folder at `path`: its report (a folder: every flow's) as JSON; `say` hears each flow's
fn maestro_run(path: &Path, (include, exclude): (&[String], &[String]), env: &BTreeMap<String, String>, rules: &[Value], junit: Option<&str>, inst: instance::Instance, say: &mut dyn FnMut(&flow::Report)) -> Result<Value> {
    let s = maestro::run_all(maestro::plan(path, include, exclude)?, env, rules, &mut Phone(inst), say);
    if let Some(j) = junit.filter(|j| !j.is_empty()) {
        std::fs::write(j, flow::junit(&s.flows))?;
    }
    if path.is_dir() {
        x86sim_core::json::value(&s)
    } else {
        x86sim_core::json::value(&s.flows[0])
    }
}

/// Shrinks `f` (from `file`, if it came from one) and writes the result to `out`, else beside the file
fn shrink(f: &flow::Flow, file: Option<&Path>, out: Option<&str>, check: Option<&str>, max_tries: usize, phone: &mut Phone, say: &mut dyn FnMut(&str)) -> Result<(flow::Shrunk, flow::Flow)> {
    let out = match (out.filter(|o| !o.is_empty()), file) {
        (Some(o), _) => PathBuf::from(o),
        (None, Some(p)) => flow::shrunk_path(p),
        (None, None) => bail!("out: where to write the shrunk flow (a flow given inline has no file to put it beside)"),
    };
    let dir = x86sim_core::aot::scratch();
    let _ = std::fs::create_dir_all(&dir);
    let check_fn = check.map(|c| move |r: &flow::Report| flow::check_command(c, r, &dir));
    let (mut s, min) = flow::shrink(f, phone, max_tries, check_fn.as_ref().map(|c| c as &dyn Fn(&flow::Report) -> Result<bool>), say)?;
    s.check = check.map(str::to_string);
    min.write(&out)?;
    s.out = Some(out.display().to_string());
    Ok((s, min))
}

fn record(inst: &instance::Instance, action: &str, out: Option<&str>, app: Option<&str>) -> Result<Value> {
    match action {
        "start" => {
            flow::record_start(&inst.dir, app)?;
            Ok(json!({"phone": inst.name, "recording": true}))
        }
        "stop" => {
            let out = out.filter(|o| !o.is_empty()).ok_or_else(|| anyhow!("stop: out, the flow file to write (.toml or .json)"))?;
            let path = flow::named(out);
            let f = flow::record_stop(&inst.dir, &path)?;
            Ok(json!({"phone": inst.name, "recording": false, "out": path, "steps": f.steps.len(), "flow": f.text(true)?}))
        }
        "status" => {
            let on = flow::recording(&inst.dir);
            let steps = if on { flow::record_flow(&inst.dir, "recording")?.steps } else { vec![] };
            Ok(json!({"phone": inst.name, "recording": on, "steps": steps}))
        }
        o => bail!("action: start, stop or status, not {o:?}"),
    }
}

/// `x86sim flow run FILE [--rules FILE]... [-e K=V]... [--include-tags T,...] [--exclude-tags T,...] [--junit F] [--json] | shrink FILE [--rules FILE]... [-o OUT] [--check CMD] [--max-tries N] [--json] |
/// record start [--app BUNDLEID] | stop OUT | status`
pub fn main(mut a: Vec<String>) -> Result<i32> {
    use crate::x86sim_parts::args::{flag, opt};
    let json = flag(&mut a, "--json");
    let junit = opt(&mut a, "--junit");
    let out = opt(&mut a, "-o").or_else(|| opt(&mut a, "--out"));
    let check = opt(&mut a, "--check");
    let max_tries = opt(&mut a, "--max-tries").map(|n| n.parse::<usize>().map_err(|_| anyhow!("--max-tries: a number, not {n:?}"))).transpose()?.unwrap_or(200);
    let app = opt(&mut a, "--app");
    let mut more = vec![];
    while let Some(f) = opt(&mut a, "--rules") {
        more.extend(rules::load(Path::new(&f))?);
    }
    let kinds = opt(&mut a, "--disturb");
    let mut number = |o: &str| opt(&mut a, o).map(|n| n.parse::<u64>().map_err(|_| x86sim_core::exit::fail(2, format!("{o}: a number, not {n:?}")))).transpose();
    let (vary, seed, only) = (number("--vary-replies")?, number("--seed")?, number("--vary-run")?);
    let plan = vary.map(|n| replies::Plan { runs: n as usize, seed: seed.unwrap_or_else(any_seed), only: only.map(|n| vec![n as usize]), fail: false });
    let plan = plan.map(|p| replies::Plan { fail: flag(&mut a, "--fail-replies"), ..p });
    let shards = crate::x86sim_parts::args::Shards::of(&mut a)?;
    let mut env = BTreeMap::new();
    while let Some(kv) = opt(&mut a, "-e").or_else(|| opt(&mut a, "--env")) {
        let (k, v) = kv.split_once('=').ok_or_else(|| x86sim_core::exit::fail(2, format!("-e: NAME=VALUE, not {kv:?}")))?;
        env.insert(k.to_string(), v.to_string());
    }
    let mut tags = |o: &str| opt(&mut a, o).map(|t| t.split(',').map(|t| t.trim().to_string()).collect::<Vec<_>>()).unwrap_or_default();
    let (include, exclude) = (tags("--include-tags"), tags("--exclude-tags"));
    if let Some(x) = a.iter().find(|x| x.starts_with('-')) {
        bail!(x86sim_core::exit::fail(2, format!("flow: unknown option {x} (x86sim flow --help)")));
    }
    let inst = instance::load(&devlife::configured_device());
    let usage = "x86sim flow run FILE|FOLDER [--rules FILE]... [--disturb all|KIND,...] [--vary-replies N [--seed S] [--vary-run K] [--fail-replies]] [--shards N [--shard-pool POOL] | --shard-on PHONE... [--install APP]] [-e NAME=VALUE]... [--include-tags T,...] [--exclude-tags T,...] [--junit F] [--json] | shrink FILE [--rules FILE]... [-o OUT] [--check CMD] [--max-tries N] [--json] | record start [--app BUNDLEID] | record stop OUT | record status";
    match (a.first().map(String::as_str), a.get(1)) {
        (Some("run"), Some(file)) if kinds.is_some() || plan.is_some() => {
            anyhow::ensure!(kinds.is_none() || plan.is_none(), x86sim_core::exit::fail(2, "--disturb or --vary-replies, one at a time"));
            let it = runner(&flow::named(file), &env, more)?;
            let lease = shards.as_ref().map(|s| s.take("x86sim flow run", &it.0)).transpose()?;
            let devs = lease.as_ref().map_or_else(|| vec![inst], |l| l.devs.clone());
            let say = &|l: &str| {
                if !json {
                    println!("{l}");
                }
            };
            let (ok, v, text) = match &plan {
                Some(plan) => varied(it, plan, devs, say).and_then(|v| Ok((v.ok, x86sim_core::json::value(&v)?, v.summary())))?,
                None => disturbed(it, &kinds.unwrap_or_default(), devs, say).and_then(|d| Ok((d.ok, x86sim_core::json::value(&d)?, d.summary())))?,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                print!("{text}");
            }
            Ok(i32::from(!ok))
        }
        (Some("run"), Some(file)) if maestro::is_maestro(&flow::named(file)) => {
            let v = maestro_run(&flow::named(file), (&include, &exclude), &env, &more, junit.as_deref(), inst, &mut |r| {
                if !json {
                    print!("{}", r.text());
                }
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else if let Some(all) = v["flows"].as_array() {
                let not_run = v["not_run"].as_array().map_or(0, Vec::len);
                println!("{} of {} flow(s) passed{}", all.iter().filter(|r| r["ok"] == true).count(), all.len() + not_run, if not_run > 0 { format!(", {not_run} not run") } else { String::new() });
            }
            Ok(i32::from(v["ok"] != true))
        }
        (Some("run"), Some(file)) => {
            let mut f = flow::Flow::load(&flow::named(file))?;
            f.rules.extend(more);
            let r = flow::run(&f, None, &mut Phone(inst));
            if let Some(j) = junit {
                std::fs::write(&j, r.junit())?;
            }
            if json {
                x86sim_core::json::print(&r)?;
            } else {
                print!("{}", r.text());
            }
            Ok(i32::from(!r.ok))
        }
        (Some("shrink"), Some(file)) => {
            let file = flow::named(file);
            let mut f = flow::Flow::load(&file)?;
            f.rules.extend(more);
            let (s, min) = shrink(&f, Some(&file), out.as_deref(), check.as_deref(), max_tries, &mut Phone(inst), &mut |l: &str| eprintln!("{l}"))?;
            if json {
                x86sim_core::json::print(&s)?;
            } else {
                print!("{}\n{}", s.text(), min.text(true)?);
            }
            Ok(0)
        }
        (Some("record"), _) => {
            let what = a.get(1).map_or("status", String::as_str);
            let v = record(&inst, what, a.get(2).map(String::as_str), app.as_deref())?;
            match what {
                "stop" if !json => print!("{} step(s) written to {}\n\n{}", v["steps"], v["out"].as_str().unwrap_or(""), v["flow"].as_str().unwrap_or("")),
                "start" if !json => println!("recording on {}: x86sim flow record stop OUT.toml writes the flow", inst.name),
                _ => println!("{}", serde_json::to_string_pretty(&v)?),
            }
            Ok(0)
        }
        _ => bail!(x86sim_core::exit::fail(2, format!("usage: {usage}"))),
    }
}
