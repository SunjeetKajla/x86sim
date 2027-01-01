//! `xcrun simctl` on Linux, for the scripts and tools that call it (fastlane, CI lanes, Expo, `xcodebuild`'s front
//! end): `list` from x86Sim's devices, runtimes, models and pairs, and the verbs x86sim has as its own commands handed
//! to it with the device they name. Only what the two command lines do differently is here: the device lookup and its
//! errors, `create` / `delete` / `boot` / `shutdown`, whose x86sim commands have other names and arguments.
//! Formats, exit statuses and texts: Xcode 27.3's simctl on the Mac mini, 2027-01-01.
use crate::exit::fail;
use crate::instance::Instance;
use crate::simdevice::{self, runtime_id, Scan, State};
use anyhow::{bail, Context, Result};
use indexmap::IndexMap;
use serde::Serialize;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Verbs x86sim has under the same name with the same arguments after the device
const SAME: &[&str] = &[
    "install", "uninstall", "launch", "terminate", "get_app_container", "listapps", "openurl", "addmedia", "push", "privacy", "location", "spawn", "io", "ui", "status_bar", "pbcopy", "pbpaste",
    "keychain",
];
/// ... that want the device as their first argument, where simctl has it
const DEVICE_FIRST: &[&str] = &["appinfo", "getenv", "install_app_data", "icloud_sync", "upgrade"];
/// ... whose whole command line is simctl's
const WHOLE: &[&str] = &["pair", "unpair", "pair_activate", "logverbose", "diagnose"];

pub fn run(args: &[String]) -> Result<i32> {
    let Some((verb, rest)) = args.split_first() else { return Err(usage("<subcommand> ...")) };
    match verb.as_str() {
        "list" => list(rest),
        "create" => create(rest),
        "boot" => {
            let (key, _) = device_arg(verb, rest).ok_or_else(|| usage("boot <device>"))?;
            let devices = match crate::pairs::find(&key) {
                Some(p) => vec![device(&p.watch)?, device(&p.phone)?],
                None => vec![simdevice::find(&key, &Scan::now()).ok_or_else(|| fail(148, format!("Invalid device or device pair: {key}")))?],
            };
            devices.iter().try_for_each(boot)?;
            Ok(0)
        }
        "bootstatus" => {
            let (key, opts) = device_arg(verb, rest).ok_or_else(|| usage("bootstatus <device> [-b]"))?;
            let d = device(&key)?;
            if opts.iter().any(|o| o == "-b") {
                boot(&d)?;
            }
            x86sim(&d, &["wait", "home"], &[])
        }
        "shutdown" | "reboot" | "erase" | "delete" => {
            let names: Vec<&String> = rest.iter().filter(|a| !a.starts_with('-')).collect();
            if names.is_empty() {
                return Err(usage(&format!("{verb} <device> ...")));
            }
            if names == ["all"] && verb == "shutdown" {
                let scan = Scan::now();
                simdevice::devices().iter().filter(|d| scan.state(&d.dir) != State::Shutdown).try_for_each(|d| crate::sim::stop(&d.dir))?;
                return Ok(0);
            }
            if verb == "delete" && names == ["unavailable"] {
                // CI lanes run it to tidy up. A device whose runtime is gone is kept here: the runtime can be fetched again
                let kept: Vec<String> = simdevice::devices().into_iter().filter(|d| crate::sim::device_unavailable(&d.dir).is_some()).map(|d| d.name).collect();
                if !kept.is_empty() {
                    eprintln!("x86Sim keeps unavailable devices; delete them by name: {}", kept.join(", "));
                }
                return Ok(0);
            }
            if names == ["all"] {
                bail!(fail(2, format!("xcrun simctl {verb} all: name the devices (x86sim device list)")));
            }
            // all of them exist before the first is touched
            let devices = names.iter().map(|n| device(n)).collect::<Result<Vec<_>>>()?;
            for d in &devices {
                match verb.as_str() {
                    "shutdown" if Scan::now().state(&d.dir) == State::Shutdown => {}
                    "shutdown" => crate::sim::stop(&d.dir)?,
                    "reboot" => crate::instance::wait_launched(d, crate::sim::restart(&d.dir)?, 150)?,
                    "erase" => {
                        let s = Command::new(crate::aot::bin()).arg("erase").arg(&d.dir).status().context("x86sim erase")?;
                        if !s.success() {
                            return Ok(s.code().unwrap_or(1));
                        }
                    }
                    _ => {
                        let gone = crate::devdelete::delete(d, true, false)?;
                        if !gone.left.is_empty() {
                            eprint!("{}", gone.text());
                            return Ok(3);
                        }
                    }
                }
            }
            Ok(0)
        }
        "clone" => match rest {
            [d, name] => {
                let o = Command::new(crate::aot::bin()).arg("clone").arg(&device(d)?.dir).arg(name).output().context("x86sim clone")?;
                if !o.status.success() {
                    eprint!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                    return Ok(o.status.code().unwrap_or(1));
                }
                // simctl answers the new device's UDID
                println!("{}", udid(&device(name)?));
                Ok(0)
            }
            _ => Err(usage("clone <device> <new name>")),
        },
        "rename" => match rest {
            [d, name] => crate::instance::rename(&device(d)?, name).map(|_| 0),
            _ => Err(usage("rename <device> <name>")),
        },
        v if SAME.contains(&v) => {
            let (key, rest) = device_arg(v, rest).ok_or_else(|| usage(&format!("{v} <device> ...")))?;
            x86sim(&device(&key)?, &[v], &rest)
        }
        v if DEVICE_FIRST.contains(&v) => {
            let (key, rest) = device_arg(v, rest).ok_or_else(|| usage(&format!("{v} <device> ...")))?;
            let d = device(&key)?;
            Err(Command::new(crate::aot::bin()).arg(v).arg(&d.dir).args(rest).exec().into())
        }
        v if WHOLE.contains(&v) => Err(Command::new(crate::aot::bin()).args(args).exec().into()),
        v => Err(fail(1, format!("xcrun simctl {v}: not on Linux (x86sim help lists what the devices can do)"))),
    }
}

/// simctl's answer to a call without its arguments
fn usage(call: &str) -> anyhow::Error {
    fail(117, format!("Usage: simctl {call}"))
}

/// The device of a verb's arguments, and the arguments without it: the first that is no option (`launch --console DEVICE
/// BUNDLE`, `spawn -a arm64 DEVICE PATH`)
fn device_arg(verb: &str, args: &[String]) -> Option<(String, Vec<String>)> {
    let mut i = 0;
    while args.get(i)?.starts_with('-') {
        i += if verb == "spawn" && args[i] == "-a" { 2 } else { 1 };
    }
    let mut rest = args.to_vec();
    let d = rest.remove(i);
    Some((d, rest))
}

fn device(key: &str) -> Result<Instance> {
    simdevice::find(key, &Scan::now()).ok_or_else(|| fail(148, if key == "booted" { "No devices are booted.".into() } else { format!("Invalid device: {key}") }))
}

/// This process becomes `x86sim --phone DEVICE CMD... REST...`: its output as it comes, its signals, its exit status
fn x86sim(d: &Instance, cmd: &[&str], rest: &[String]) -> Result<i32> {
    Err(Command::new(crate::aot::bin()).arg("--phone").arg(&d.dir).args(cmd).args(rest).exec().into())
}

/// Returns once the device's launchd runs, as simctl's does; one that is on already is left alone
fn boot(d: &Instance) -> Result<()> {
    if Scan::now().state(&d.dir) != State::Shutdown {
        return Ok(());
    }
    crate::instance::wait_launched(d, crate::sim::start_wait(&d.dir, 0)?, 150)
}

/// A device's UDID, its folder's name when it has none yet
fn udid(d: &Instance) -> String {
    if d.udid.is_empty() { d.id.clone() } else { d.udid.clone() }
}

/// `create NAME DEVICETYPE [RUNTIME]`: answers the new device's UDID
fn create(args: &[String]) -> Result<i32> {
    let (name, kind, rt) = match args {
        [n, k] => (n, k, None),
        [n, k, r] => (n, k, Some(r)),
        _ => return Err(usage("create <name> <device type id> [<runtime id>]")),
    };
    let models = crate::devices::models()?;
    let m = models.iter().find(|m| [&m.name, &m.model].contains(&kind) || simdevice::device_type_id(&m.name) == *kind).ok_or_else(|| fail(146, format!("Invalid device type: {kind}")))?;
    let version = match rt {
        None => None,
        Some(r) => Some(crate::devices::runtimes(&m.platform).into_iter().find(|x| names_runtime(r, &m.platform, &x.version, &x.build)).ok_or_else(|| fail(145, format!("Invalid runtime: {r}")))?.version),
    };
    let dir = crate::devices::create(&m.name, version.as_deref(), Some(name), &mut std::io::stderr())?;
    println!("{}", udid(&crate::instance::load(&dir)));
    Ok(0)
}

/// Whether R names this runtime: its identifier, build, "iOS 27.2", "iOS27.2" or "27.2"
fn names_runtime(r: &str, platform: &str, version: &str, build: &str) -> bool {
    let os = crate::sim::platform_name(platform);
    r == runtime_id(platform, version) || r == build || r == version || r.strip_prefix(os).is_some_and(|v| v.trim_start() == version)
}

// ------------------------------------------------------------------------------------------------------------- list

/// A device as Apple's simctl lists it (its keys, Xcode 27.2; not dataPathSize / logPathSize)
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SimDevice {
    /// the device's data folder; its parent holds device.plist (simdevice::sync_device_plist), as on a Mac
    data_path: String,
    log_path: String,
    udid: String,
    is_available: bool,
    device_type_identifier: String,
    state: &'static str,
    name: String,
}

#[derive(Serialize)]
struct SimRuntime {
    name: String,
    version: String,
    buildversion: String,
    platform: String,
    #[serde(rename = "isAvailable")]
    is_available: bool,
    identifier: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SimType {
    product_family: &'static str,
    identifier: String,
    model_identifier: String,
    min_runtime_version_string: String,
    min_runtime_version: u32,
    name: String,
}

#[derive(Serialize)]
struct Side {
    name: String,
    udid: String,
    state: &'static str,
}

#[derive(Serialize)]
struct SimPair {
    watch: Side,
    phone: Side,
    state: String,
}

#[derive(Serialize, Default)]
struct SimList {
    #[serde(skip_serializing_if = "Option::is_none")]
    devicetypes: Option<Vec<SimType>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtimes: Option<Vec<SimRuntime>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    devices: Option<IndexMap<String, Vec<SimDevice>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pairs: Option<IndexMap<String, SimPair>>,
}

/// A runtime section: its title ("iOS 27.2"), version, build and identifier
#[derive(Clone, Debug, PartialEq)]
struct Runtime {
    title: String,
    version: String,
    build: String,
    id: String,
}

/// A listed device's `x86sim device list` row: name, folder, model, platform name, version
type Row = [String; 5];

fn rows(devices: Vec<[String; 6]>) -> Vec<Row> {
    // every row with a known runtime and screen
    devices
        .into_iter()
        .filter(|[_, _, screen, _, ver, name]| !name.trim().is_empty() && ver != "?" && screen.split_once('x').is_some_and(|(w, h)| !w.is_empty() && !h.is_empty()))
        .map(|[d, model, _, plat, ver, name]| [name, d, model, plat, ver])
        .collect()
}

/// The section of a platform (its name, "visionOS") and version; simctl's identifier has the platform's own name (xrOS)
fn section(platform: &str, version: &str, build: &str) -> Runtime {
    let p = crate::sim::PLATFORMS.iter().find(|p| crate::sim::platform_name(p) == platform);
    let id = p.map_or_else(|| format!("com.apple.CoreSimulator.SimRuntime.{platform}-{}", version.replace('.', "-")), |p| runtime_id(p, version));
    Runtime { title: format!("{platform} {version}"), version: version.into(), build: build.into(), id }
}

/// Every installed runtime, and those of devices whose runtime is not (a retail device's firmware)
fn runtimes(rows: &[Row]) -> Vec<Runtime> {
    let mut v: Vec<Runtime> = vec![];
    for p in crate::sim::PLATFORMS {
        let mut r = crate::devices::runtimes(p);
        r.sort_by_key(|r| crate::devices::vkey(&r.version));
        v.extend(r.iter().map(|r| section(crate::sim::platform_name(p), &r.version, &r.build)));
    }
    for r in rows {
        let s = section(&r[3], &r[4], "");
        if !v.iter().any(|x| x.id == s.id) {
            v.push(s);
        }
    }
    v
}

/// simctl's search term: a case-insensitive "contains" in any of these; none, or "available" (all of x86Sim's are)
fn matches(term: Option<&str>, texts: &[&str]) -> bool {
    term.is_none_or(|t| t == "available" || texts.iter().any(|x| x.to_lowercase().contains(&t.to_lowercase())))
}

fn family(model: &str) -> &'static str {
    ["iPhone", "iPad", "Apple TV", "Apple Watch", "Apple Vision"].into_iter().find(|f| model.starts_with(f)).unwrap_or("iPhone")
}

/// A version as simctl's JSON numbers it: 27.2 is 0x1b0200
fn version_number(v: &str) -> u32 {
    let n = crate::devices::vkey(v);
    let at = |i: usize| n.get(i).copied().unwrap_or(0);
    at(0) << 16 | at(1) << 8 | at(2)
}

/// `list [-j] [devices|devicetypes|runtimes|pairs] [<search term>|available]`: x86Sim's devices as simulators, each with
/// its UDID (its folder when it has none), state, data and log folders; its device.plist brought up to date
fn list(args: &[String]) -> Result<i32> {
    let json = args.iter().any(|a| a == "-j" || a == "--json");
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-')).collect();
    const KINDS: [&str; 4] = ["devicetypes", "runtimes", "devices", "pairs"];
    // (`list available`: every kind)
    let (kind, term) = match words[..] {
        [] | ["available"] => (None, None),
        [k] if KINDS.contains(&k) => (Some(k), None),
        [k, ref t @ ..] if KINDS.contains(&k) => (Some(k), Some(t.join(" "))),
        _ => return Err(usage("list [-j | --json] [devices|devicetypes|runtimes|pairs] [<search term>|available]")),
    };
    let term = term.as_deref();
    let on = |k: &str| kind.is_none_or(|x| x == k);
    let rows = rows(crate::devices::list());
    let sections = if on("runtimes") || on("devices") { runtimes(&rows) } else { vec![] };
    let mut out = SimList::default();
    if on("devicetypes") {
        let all = crate::devices::models()?.into_iter().filter(|m| matches(term, &[&m.name, &simdevice::device_type_id(&m.name)]));
        out.devicetypes = Some(
            all.map(|m| SimType {
                product_family: family(&m.name),
                identifier: simdevice::device_type_id(&m.name),
                model_identifier: m.model,
                min_runtime_version: version_number(&m.min),
                // (Apple's has three parts)
                min_runtime_version_string: { let n = version_number(&m.min); format!("{}.{}.{}", n >> 16, n >> 8 & 0xff, n & 0xff) },
                name: m.name,
            })
            .collect(),
        );
    }
    if on("runtimes") {
        let all = sections.iter().filter(|r| matches(term, &[&r.title, &r.id, &r.build]));
        out.runtimes = Some(
            all.map(|r| SimRuntime {
                name: r.title.clone(),
                version: r.version.clone(),
                buildversion: r.build.clone(),
                platform: r.title.trim_end_matches(&r.version).trim_end().into(),
                is_available: true,
                identifier: r.id.clone(),
            })
            .collect(),
        );
    }
    let scan = Scan::now();
    if on("devices") {
        let mut by: IndexMap<String, Vec<SimDevice>> = sections.iter().map(|r| (r.id.clone(), vec![])).collect();
        for [name, dir, model, plat, ver] in &rows {
            let s = section(plat, ver, "");
            let inst = crate::instance::by_id(dir);
            let state = inst.as_ref().map_or(State::Shutdown, |i| scan.state(&i.dir));
            if let Some(i) = &inst {
                let _ = simdevice::sync_device_plist(i, state);
            }
            let udid = inst.as_ref().map_or_else(|| dir.clone(), udid);
            // (simctl looks in the type, runtime and state, not in the device's name)
            if !matches(term, &[model, &s.title, state.name(), &udid]) {
                continue;
            }
            let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string();
            by.entry(s.id).or_default().push(SimDevice {
                data_path: inst.as_ref().map(|i| abs(&i.dir.join("data"))).unwrap_or_default(),
                log_path: inst.as_ref().map(|i| abs(&i.log_dir)).unwrap_or_default(),
                udid,
                is_available: true,
                device_type_identifier: simdevice::device_type_id(model),
                state: state.name(),
                name: name.clone(),
            });
        }
        out.devices = Some(by);
    }
    if on("pairs") {
        let side = |s: &crate::pairs::Side| {
            let state = s.id.as_deref().and_then(crate::instance::by_id).map_or(State::Shutdown, |i| scan.state(&i.dir));
            Side { name: s.name.clone(), udid: s.udid.clone(), state: state.name() }
        };
        let all = crate::pairs::info().into_iter().filter(|p| matches(term, &[&p.pair, &p.watch.name, &p.phone.name]));
        out.pairs = Some(
            all.map(|p| {
                let state = format!("({}, {})", if p.active { "active" } else { "inactive" }, if p.connected { "connected" } else { "disconnected" });
                (p.pair.clone(), SimPair { watch: side(&p.watch), phone: side(&p.phone), state })
            })
            .collect(),
        );
    }
    if json {
        println!("{}", crate::dev::py::json(&out, Some(2)));
    } else {
        print!("{}", text(&out, &sections));
    }
    Ok(0)
}

fn text(l: &SimList, sections: &[Runtime]) -> String {
    let mut t = String::new();
    let mut add = |s: String| {
        t.push_str(&s);
        t.push('\n');
    };
    if let Some(v) = &l.devicetypes {
        add("== Device Types ==".into());
        v.iter().for_each(|d| add(format!("{} ({})", d.name, d.identifier)));
    }
    if let Some(v) = &l.runtimes {
        add("== Runtimes ==".into());
        v.iter().for_each(|r| add(format!("{} ({} - {}) - {}", r.name, r.version, r.buildversion, r.identifier)));
    }
    if let Some(m) = &l.devices {
        add("== Devices ==".into());
        for (id, v) in m {
            add(format!("-- {} --", sections.iter().find(|s| s.id == *id).map_or(id.as_str(), |s| &s.title)));
            // (the space at the end is Apple's)
            v.iter().for_each(|d| add(format!("    {} ({}) ({}) ", d.name, d.udid, d.state)));
        }
    }
    if let Some(m) = &l.pairs {
        add("== Device Pairs ==".into());
        for (id, p) in m {
            add(format!("{id} {}", p.state));
            for (k, s) in [("Watch", &p.watch), ("Phone", &p.phone)] {
                add(format!("    {k}: {} ({}) ({})", s.name, s.udid, s.state));
            }
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_after_options() {
        let d = |verb: &str, a: &str| device_arg(verb, &a.split_whitespace().map(String::from).collect::<Vec<_>>()).map(|(d, r)| (d, r.join(" ")));
        let is = |d: &str, r: &str| Some((d.to_string(), r.to_string()));
        assert_eq!(d("install", "booted My.app"), is("booted", "My.app"));
        assert_eq!(d("launch", "--console --terminate-running-process U com.x -flag v"), is("U", "--console --terminate-running-process com.x -flag v"));
        assert_eq!(d("spawn", "-s -a arm64 U log stream"), is("U", "-s -a arm64 log stream"));
        assert_eq!(d("listapps", ""), None);
        assert_eq!(d("spawn", "-a"), None);
    }

    #[test]
    fn runtime_names() {
        let n = |r: &str| names_runtime(r, "xros", "27.2", "24N120");
        assert!(["com.apple.CoreSimulator.SimRuntime.xrOS-27-2", "visionOS 27.2", "visionOS27.2", "27.2", "24N120"].into_iter().all(n));
        assert!(!["com.apple.CoreSimulator.SimRuntime.iOS-27-2", "visionOS 27", "27", "iOS 27.2"].into_iter().any(n));
        assert_eq!(version_number("27.0"), 1769472); // (what simctl list devicetypes -j has for the iPhone 18 Pro)
    }

    #[test]
    fn rows_keep_multi_word_names() {
        let r = rows(vec![
            ["device-a64-ph1", "iPhone 17", "1179x2556", "iOS", "27.2", "phone1"].map(String::from),
            ["device-a64-ph2", "iPhone 17 Pro", "1179x2556", "iOS", "27.2", "iPhone 17 Pro"].map(String::from),
            ["device-a64-bad", "iPhone 17", "1179x2556", "iOS", "?", "no runtime"].map(String::from),
        ]);
        assert_eq!(r, [["phone1", "device-a64-ph1", "iPhone 17", "iOS", "27.2"], ["iPhone 17 Pro", "device-a64-ph2", "iPhone 17 Pro", "iOS", "27.2"]].map(|r| r.map(String::from)));
    }

    /// Apple's lines, letter for letter
    #[test]
    fn list_text() {
        let s = section("visionOS", "27.2", "24N120");
        let dev = SimDevice { data_path: String::new(), log_path: String::new(), udid: "U".into(), is_available: true, device_type_identifier: String::new(), state: "Shutdown", name: "my vision".into() };
        let side = |n: &str| Side { name: n.into(), udid: n.to_uppercase(), state: "Shutdown" };
        let l = SimList {
            runtimes: Some(vec![SimRuntime { name: s.title.clone(), version: s.version.clone(), buildversion: s.build.clone(), platform: "visionOS".into(), is_available: true, identifier: s.id.clone() }]),
            devices: Some([(s.id.clone(), vec![dev])].into_iter().collect()),
            pairs: Some([("P".to_string(), SimPair { watch: side("w"), phone: side("p"), state: "(active, disconnected)".into() })].into_iter().collect()),
            ..Default::default()
        };
        assert_eq!(
            text(&l, &[s]),
            "== Runtimes ==\nvisionOS 27.2 (27.2 - 24N120) - com.apple.CoreSimulator.SimRuntime.xrOS-27-2\n== Devices ==\n-- visionOS 27.2 --\n    my vision (U) (Shutdown) \n\
             == Device Pairs ==\nP (active, disconnected)\n    Watch: w (W) (Shutdown)\n    Phone: p (P) (Shutdown)\n"
        );
        assert!(matches(Some("ios 27"), &["iPhone 17", "iOS 27.2"]) && !matches(Some("booted"), &["iPhone 17", "Shutdown"]) && matches(Some("available"), &[]));
    }
}
