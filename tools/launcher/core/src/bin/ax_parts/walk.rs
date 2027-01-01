//! x86sim walk: an app gone through by itself, the map of its screens and the ways in it (core walk.rs).
//! Exit 0 done, 1 the app crashed or broke a rule on the way (or an error).
use crate::x86sim_parts::args::{flag, need};
use anyhow::{bail, ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;
use x86sim_core::mksimdevice::read_dict;
use x86sim_core::walk::{self, Device, Limits, Map};
use x86sim_core::{instance, json};

const USAGE: &str = "usage: x86sim [--phone NAME] walk BUNDLEID [-o MAP.json] [--screens N] [--depth N] [--controls N] [--minutes N]
                                      [--deny WORD]... [--allow WORD]... [--rules FILE]... [--json]
       x86sim walk show MAP.json [--mermaid]
       x86sim walk route MAP.json NAME [--rules FILE]... [-o FLOW.toml]
  Goes through an app by itself, breadth first: taps every control of every screen once and writes the map of what
  leads where (default BUNDLEID.map.json). Given a map that is there, it goes on from it. It stops after --screens
  (default 50), --depth taps from the first screen (4), --controls per screen (40) and --minutes (10).
  Left alone: switches, fields, web pages, the system's alerts, and controls whose label has a word such as Delete,
  Buy or Sign Out (English; --deny adds one, --allow takes one off the list). Use a device whose data you can lose.
  --rules: what must hold after every tap (a flow's rules); a broken one is noted and the walk goes on. A screen that
  nothing leads out of is reported as a dead end.
  show: the map as text, or a Mermaid flowchart. route: the shortest way to a screen (its title or id), a control
  (its label) or where a rule was broken (its name), as a flow (x86sim flow run repeats it, flow shrink cuts it down).
  Exit 1 when the app crashed or broke a rule.";

pub fn run(pick: impl Fn() -> Result<instance::Instance>, mut a: Vec<String>) -> Result<()> {
    if a.is_empty() || flag(&mut a, "--help") || flag(&mut a, "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let (as_json, mermaid) = (flag(&mut a, "--json"), flag(&mut a, "--mermaid"));
    let out = need(&mut a, "-o")?.map(PathBuf::from);
    let mut lim = Limits::default();
    let mut number = |name: &str, to: &mut usize| -> Result<()> {
        if let Some(v) = need(&mut a, name)? {
            *to = v.parse().ok().filter(|n| *n > 0).with_context(|| format!("{name}: a number above 0, not {v:?}"))?;
        }
        Ok(())
    };
    let mut minutes = 10;
    number("--screens", &mut lim.screens)?;
    number("--depth", &mut lim.depth)?;
    number("--controls", &mut lim.controls)?;
    number("--minutes", &mut minutes)?;
    lim.time = Duration::from_secs(minutes as u64 * 60);
    while let Some(w) = need(&mut a, "--deny")? {
        lim.deny.push(w);
    }
    while let Some(w) = need(&mut a, "--allow")? {
        lim.allow.push(w);
    }
    let mut rules = vec![];
    while let Some(f) = need(&mut a, "--rules")? {
        rules.extend(x86sim_core::rules::load(Path::new(&f))?);
    }
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["show", file] => {
            let m = Map::load(Path::new(file))?;
            print!("{}", if mermaid { m.mermaid() } else { m.text() });
        }
        ["route", file, ref name @ ..] if !name.is_empty() => {
            let (m, name) = (Map::load(Path::new(file))?, name.join(" "));
            let mut flow = m.flow(&name, &m.route(&name)?);
            flow.rules = rules;
            match out {
                Some(o) => flow.write(&o)?,
                None => print!("{}", flow.text(true)?),
            }
        }
        [app] if !app.starts_with('-') && app != "show" && app != "route" => {
            let file = out.unwrap_or_else(|| format!("{app}.map.json").into());
            let mut m = if file.exists() { Map::load(&file)? } else { Map { app: app.into(), ..Default::default() } };
            ensure!(m.app == app, "{} is the map of {} (-o: another file)", file.display(), m.app);
            let inst = pick()?;
            let prefs = read_dict(&inst.dir.join("data/Library/Preferences/.GlobalPreferences.plist")).unwrap_or_default();
            let lang = prefs.get("AppleLanguages").and_then(|l| l.as_array()?.first()?.as_string()).unwrap_or("en");
            if lim.deny.is_empty() && !lang.starts_with("en") {
                eprintln!("x86sim walk: the words left alone (Delete, Buy, ...) are English and this device's language is {lang}: add yours with --deny");
            }
            let held = walk::walk(&mut m, &mut Device(&inst, app), &lim, &rules, &mut |m| m.write(&file), &mut |l| eprintln!("{l}"))?;
            if as_json {
                json::print(&m)?;
            } else {
                println!("{}\n{}", m.summary(), file.display());
                if !held.is_empty() {
                    print!("{}", x86sim_core::rules::line(&held));
                }
            }
            let crashes = m.crashes();
            for (s, c, record) in &crashes {
                let name = &m.screens[*s].controls[*c].target;
                eprintln!("crash: {name} on {:?} ({record}); its way: x86sim walk route {} {name:?}", m.screens[*s].title, file.display());
            }
            for s in m.screens.iter().filter(|s| s.dead_end) {
                eprintln!("dead end: nothing leads out of {:?}; its way: x86sim walk route {} {}", s.title, file.display(), s.id);
            }
            for b in &m.broken {
                eprintln!("rule {:?} is broken{}: {}; its way: x86sim walk route {} {:?} --rules ...", b.rule, b.control.as_ref().map_or(String::new(), |c| format!(" by {c}")), b.what.lines().next().unwrap_or(""), file.display(), b.rule);
            }
            ensure!(crashes.is_empty(), "{app} crashed ({} control(s))", crashes.len());
            ensure!(m.broken.is_empty(), "{} rule(s) broken", m.broken.len());
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
}
