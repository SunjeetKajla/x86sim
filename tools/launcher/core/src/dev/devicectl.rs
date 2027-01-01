//! `xcrun devicectl` on Linux. Since Xcode 27 Apple's drives simulators as well as real devices, and so does this one:
//! x86Sim's own devices in this process, as Apple's `simulated` ones, and real iPhones, iPads, ... on USB or Wi-Fi
//! through pymobiledevice3 (`x86sim dev setup toolchain`), the tool `x86sim dev device` uses. Listing, installing,
//! launching, signals, app and process lists, screenshots, and on a real device file copies and crash logs. Anything
//! else devicectl has is refused.
//! Texts, JSON and exit statuses: devicectl 699.4 (Xcode 27.3) with a simulator on the Mac mini, 2027-01-01.
use crate::instance::Instance;
use crate::simctl::{self, Dev};
use crate::simdevice::{Scan, State};
use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The version it answers as
const VERSION: &str = "699.4";
const CORE_DEVICE: &str = "com.apple.dt.CoreDeviceError";

#[derive(Parser)]
#[command(name = "devicectl", version = VERSION)]
/// Devices: x86Sim's own (simulated) and real ones (pymobiledevice3)
struct Cli {
    #[command(flatten)]
    out: Output,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Output {
    /// (the same output)
    #[arg(short, long, global = true)]
    verbose: bool,
    /// print errors only
    #[arg(short, long, global = true)]
    quiet: bool,
    /// give up on a real device after SECONDS
    #[arg(short, long, global = true, value_name = "SECONDS")]
    timeout: Option<f64>,
    /// write the results as JSON; "-": to stdout, the text to stderr
    #[arg(short, long, global = true, value_name = "PATH")]
    json_output: Option<String>,
    #[arg(long, global = true, hide = true)]
    omit_deprecated_fields_in_json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(subcommand)]
    List(List),
    #[command(subcommand)]
    Device(Device),
}

#[derive(Subcommand)]
enum List {
    Devices(Filter),
}

#[derive(Subcommand)]
enum Device {
    #[command(subcommand)]
    Install(Install),
    #[command(subcommand)]
    Uninstall(Uninstall),
    #[command(subcommand)]
    Process(Process),
    #[command(subcommand)]
    Info(Info),
    #[command(subcommand)]
    Capture(Capture),
    #[command(subcommand)]
    Copy(Copy),
}

/// A device by UDID or name; a real one by serial number too
#[derive(Args)]
struct On {
    #[arg(short, long, value_name = "DEVICE")]
    device: String,
}

#[derive(Args)]
struct Filter {
    /// only rows with this text in them
    #[arg(short, long)]
    search: Option<String>,
    #[arg(long)]
    hide_headers: bool,
}

#[derive(Subcommand)]
enum Install {
    App {
        #[command(flatten)]
        on: On,
        path: PathBuf,
    },
}

#[derive(Subcommand)]
enum Uninstall {
    App {
        #[command(flatten)]
        on: On,
        bundle_identifier: String,
    },
}

#[derive(Subcommand)]
enum Process {
    Launch {
        #[command(flatten)]
        on: On,
        /// a JSON object of strings
        #[arg(short, long)]
        environment_variables: Option<String>,
        /// wait for a debugger
        #[arg(long)]
        start_stopped: bool,
        #[arg(long)]
        terminate_existing: bool,
        bundle_identifier: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
    Terminate {
        #[command(flatten)]
        on: On,
        #[arg(short, long)]
        pid: u32,
        /// SIGKILL instead of SIGTERM
        #[arg(long)]
        kill: bool,
    },
    Signal {
        #[command(flatten)]
        on: On,
        #[arg(short, long)]
        pid: u32,
        /// SIGTERM, TERM or 15
        #[arg(short, long)]
        signal: String,
    },
}

#[derive(Subcommand)]
enum Info {
    Details {
        #[command(flatten)]
        on: On,
    },
    Apps {
        #[command(flatten)]
        on: On,
        #[arg(long)]
        bundle_id: Option<String>,
        /// the system's too
        #[arg(long, visible_alias = "include-default-apps")]
        include_all_apps: bool,
        #[command(flatten)]
        filter: Filter,
    },
    Processes {
        #[command(flatten)]
        on: On,
        #[command(flatten)]
        filter: Filter,
    },
}

#[derive(Subcommand)]
enum Capture {
    Screenshot {
        #[command(flatten)]
        on: On,
        /// a .png file
        #[arg(long)]
        destination: PathBuf,
    },
}

#[derive(Args)]
struct Transfer {
    #[command(flatten)]
    on: On,
    #[arg(long)]
    source: String,
    #[arg(long, default_value = "/")]
    destination: String,
    /// appDataContainer; copy from: systemCrashLogs too
    #[arg(long)]
    domain_type: String,
    /// appDataContainer: the app's bundle identifier
    #[arg(long)]
    domain_identifier: Option<String>,
}

#[derive(Subcommand)]
enum Copy {
    From(Transfer),
    To(Transfer),
}

// --------------------------------------------------------------------------------------------------------- failures

/// An NSError as devicectl writes it
#[derive(Debug)]
struct Failure {
    domain: &'static str,
    code: i64,
    text: String,
    info: Vec<(&'static str, Value)>,
    underlying: Option<Box<Failure>>,
}

impl Failure {
    fn core(code: i64, text: impl Into<String>, info: &[(&'static str, Value)]) -> Failure {
        Failure { domain: CORE_DEVICE, code, text: text.into(), info: info.to_vec(), underlying: None }
    }

    fn json(&self) -> Value {
        let typed = |v: &Value| if v.is_i64() || v.is_u64() { json!({"int": v}) } else { json!({"string": v}) };
        let mut info: Map<String, Value> = self.info.iter().map(|(k, v)| (k.to_string(), typed(v))).collect();
        // (an NSError of errno has no description of its own)
        if self.domain != "NSPOSIXErrorDomain" {
            info.insert("NSLocalizedDescription".into(), typed(&json!(self.text)));
        }
        if let Some(u) = &self.underlying {
            info.insert("NSUnderlyingError".into(), json!({"error": u.json()}));
        }
        json!({"code": self.code, "domain": self.domain, "userInfo": info})
    }

    fn print(&self) -> String {
        let mut s = format!("ERROR: {} ({} error {} (0x{:X}))", self.text, self.domain, self.code, self.code as i32);
        for (k, v) in &self.info {
            s += &format!("\n       {k} = {}", v.as_str().map_or_else(|| v.to_string(), String::from));
        }
        if let Some(u) = &self.underlying {
            s += &format!("\n       {}\n           {} ({} error {} (0x{:02X}))", "-".repeat(40), u.text, u.domain, u.code, u.code as i32);
        }
        s
    }
}

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Failure {
        Failure::core(1, format!("{e:#}"), &[])
    }
}

/// What a command answers: its text and its JSON result
type Answer = std::result::Result<(String, Value), Failure>;

/// Whether a word is one of `process launch`'s options, and then whether its value is the next word. OUTPUT: the
/// options every command has
fn launch_option(a: &str) -> Option<(bool, bool)> {
    let (name, joined) = a.split_once('=').map_or((a, false), |(n, _)| (n, true));
    let (output, value) = match name {
        "-v" | "--verbose" | "-q" | "--quiet" | "--omit-deprecated-fields-in-json" => (true, false),
        "-t" | "--timeout" | "-j" | "--json-output" => (true, true),
        "-d" | "--device" | "-e" | "--environment-variables" => (false, true),
        "--start-stopped" | "--terminate-existing" | "-h" | "--help" => (false, false),
        _ => return None,
    };
    Some((output, value && !joined))
}

/// `process launch OPTIONS APP ARGUMENTS` with a `--` between devicectl's options and the app. As Apple's: from its first
/// argument on the words are the app's, except the output options (-v, -j FILE, ...), taken out wherever they are
/// before a `--`
fn app_arguments_apart(args: &[String]) -> Vec<String> {
    let mut v = vec!["devicectl".to_string()];
    let Some(at) = args.windows(2).position(|w| w == ["process", "launch"]) else {
        v.extend(args.iter().cloned());
        return v;
    };
    v.extend(args[..at + 2].iter().cloned());
    let mut app: Vec<String> = vec![];
    let mut it = args[at + 2..].iter().cloned();
    while let Some(a) = it.next() {
        match launch_option(&a) {
            _ if a == "--" => app.extend(it.by_ref()),
            // (app: the bundle identifier, then its arguments)
            Some((output, value)) if output || app.len() < 2 => {
                v.push(a);
                v.extend(value.then(|| it.next()).flatten());
            }
            // an option it doesn't know, before the app: clap says so
            None if app.is_empty() && a.starts_with('-') => v.push(a),
            _ => app.push(a),
        }
    }
    if !app.is_empty() {
        v.push("--".into());
        v.extend(app);
    }
    v
}

pub fn run(args: &[String]) -> Result<i32> {
    let cli = match Cli::try_parse_from(app_arguments_apart(args)) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return Ok(if e.use_stderr() { 64 } else { 0 });
        }
    };
    let json_on_stdout = matches!(cli.out.json_output.as_deref(), Some("-" | "/dev/stdout" | "/dev/fd/1"));
    let phone = Pmd3 { deadline: cli.out.timeout.map(|t| Instant::now() + Duration::from_secs_f64(t.max(0.0))) };
    let (kind, answer) = command(&cli.cmd, &phone);
    let mut doc = json!({"info": {
        "arguments": std::iter::once("devicectl").chain(args.iter().map(String::as_str)).collect::<Vec<_>>(),
        "commandType": format!("devicectl.{kind}"), "environment": {}, "jsonVersion": 6, "version": VERSION,
        "outcome": if answer.is_ok() { "success" } else { "failed" },
    }});
    let rc = match answer {
        Ok((text, result)) => {
            doc["result"] = result;
            match text.trim_end() {
                t if cli.out.quiet || t.is_empty() => {}
                t if json_on_stdout => eprintln!("{t}"),
                t => println!("{t}"),
            }
            0
        }
        Err(f) => {
            eprintln!("{}", f.print());
            doc["error"] = f.json();
            doc["errorSignature"] = json!(format!("({} {})", f.domain, f.code));
            1
        }
    };
    match cli.out.json_output {
        Some(_) if json_on_stdout => println!("{}", serde_json::to_string_pretty(&doc)?),
        Some(p) => std::fs::write(&p, serde_json::to_string_pretty(&doc)? + "\n").with_context(|| p.clone())?,
        None => {}
    }
    Ok(rc)
}

fn command(c: &Cmd, phone: &Pmd3) -> (&'static str, Answer) {
    // the device first: one that is not there is the same failure for each
    let on = |on: &On, f: &dyn Fn(Target) -> Answer| target(&on.device, phone).and_then(f);
    match c {
        Cmd::List(List::Devices(f)) => ("list.devices", list(phone, f)),
        Cmd::Device(d) => match d {
            Device::Install(Install::App { on: o, path }) => ("device.install.app", on(o, &|t| install(&t, path))),
            Device::Uninstall(Uninstall::App { on: o, bundle_identifier }) => ("device.uninstall.app", on(o, &|t| uninstall(&t, bundle_identifier))),
            Device::Process(Process::Launch { on: o, environment_variables, start_stopped, terminate_existing, bundle_identifier, arguments }) => (
                "device.process.launch",
                on(o, &|t| launch(&t, bundle_identifier, arguments, environment_variables.as_deref(), *start_stopped, *terminate_existing)),
            ),
            Device::Process(Process::Terminate { on: o, pid, kill }) => ("device.process.terminate", on(o, &|t| signal(&t, *pid, if *kill { 9 } else { 15 }))),
            Device::Process(Process::Signal { on: o, pid, signal: s }) => ("device.process.signal", on(o, &|t| signal(&t, *pid, number(s)?))),
            Device::Info(Info::Details { on: o }) => ("device.info.details", on(o, &|t| Ok(details(&t)))),
            Device::Info(Info::Apps { on: o, bundle_id, include_all_apps, filter }) => ("device.info.apps", on(o, &|t| apps(&t, bundle_id.as_deref(), *include_all_apps, filter))),
            Device::Info(Info::Processes { on: o, filter }) => ("device.info.processes", on(o, &|t| processes(&t, filter))),
            Device::Capture(Capture::Screenshot { on: o, destination }) => ("device.capture.screenshot", on(o, &|t| screenshot(&t, destination))),
            Device::Copy(Copy::From(x)) => ("device.copy.from", on(&x.on, &|t| copy(&t, x, true))),
            Device::Copy(Copy::To(x)) => ("device.copy.to", on(&x.on, &|t| copy(&t, x, false))),
        },
    }
}

// ----------------------------------------------------------------------------------------------------- real devices

/// pymobiledevice3, and when to stop waiting for it
#[derive(Clone)]
struct Pmd3 {
    deadline: Option<Instant>,
}

impl Pmd3 {
    /// Its output
    fn run(&self, args: &[&str]) -> Result<String> {
        let exe = super::setup::device::venv().join("bin/pymobiledevice3");
        let exe = Some(exe).filter(|e| e.is_file()).or_else(|| super::which("pymobiledevice3")).context("no pymobiledevice3: x86sim dev setup toolchain installs it")?;
        let mut c = Command::new(exe).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("pymobiledevice3")?;
        // read on threads: a full pipe would stop it
        let read = |r: Option<Box<dyn std::io::Read + Send>>| {
            std::thread::spawn(move || {
                let mut s = vec![];
                let _ = r.map(|mut r| r.read_to_end(&mut s));
                String::from_utf8_lossy(&s).into_owned()
            })
        };
        let (out, err) = (read(c.stdout.take().map(|r| Box::new(r) as _)), read(c.stderr.take().map(|r| Box::new(r) as _)));
        let status = loop {
            if let Some(s) = c.try_wait()? {
                break s;
            }
            if self.deadline.is_some_and(|d| Instant::now() > d) {
                let _ = c.kill();
                let _ = c.wait();
                anyhow::bail!("The command timed out.");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        anyhow::ensure!(status.success(), "{}", why(&err));
        Ok(out)
    }

    /// The devices on USB and Wi-Fi; none without pymobiledevice3 or usbmuxd
    fn devices(&self) -> Vec<Phone> {
        let rows = self.run(&["usbmux", "list"]).ok().and_then(|o| serde_json::from_str::<Vec<Value>>(&o).ok()).unwrap_or_default();
        let mut v: Vec<Phone> = vec![];
        for r in rows {
            let udid = ["UniqueDeviceID", "Identifier"].iter().find_map(|k| r[*k].as_str()).unwrap_or_default().to_string();
            // (one that is on USB and Wi-Fi is in the list twice)
            if !udid.is_empty() && !v.iter().any(|p| p.udid == udid) {
                v.push(Phone { udid, row: r, pmd3: self.clone() });
            }
        }
        v
    }
}

/// What pymobiledevice3 says went wrong: its last "<time> <host> <module> ERROR <why>" line (hints follow it), else its
/// last line
fn why(err: &str) -> &str {
    let last = || err.lines().rfind(|l| !l.trim().is_empty());
    err.lines().rev().find_map(|l| l.split_once(" ERROR ").map(|(_, w)| w)).or_else(last).unwrap_or("pymobiledevice3 failed").trim()
}

struct Phone {
    udid: String,
    /// its row of `usbmux list`: DeviceName, ProductType, ProductVersion, BuildVersion, DeviceClass, ConnectionType
    row: Value,
    pmd3: Pmd3,
}

impl Phone {
    fn get(&self, k: &str) -> &str {
        self.row[k].as_str().unwrap_or("")
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        self.pmd3.run(&[args, &["--udid", &self.udid]].concat())
    }

    /// A developer service: iOS 17 and later have them behind a tunnel, this one without root
    fn developer(&self, args: &[&str]) -> Result<String> {
        self.run(&[&["developer"], args, &["--userspace"]].concat())
    }
}

enum Target {
    Simulated(Box<Instance>),
    Real(Phone),
}

fn target(key: &str, phone: &Pmd3) -> std::result::Result<Target, Failure> {
    if let Some(i) = crate::simdevice::find(key, &Scan::now()) {
        return Ok(Target::Simulated(Box::new(i)));
    }
    let is = |p: &Phone| [p.udid.as_str(), p.get("DeviceName"), p.get("SerialNumber")].iter().any(|x| x.eq_ignore_ascii_case(key));
    phone.devices().into_iter().find(is).map(Target::Real).ok_or_else(|| Failure::core(1000, format!("The specified device was not found. (Name: {key})"), &[("DeviceName", json!(key))]))
}

// ------------------------------------------------------------------------------------------------------- the commands

/// A table as devicectl prints it: two-line header, columns as wide as their widest cell, three spaces between
fn table(head: &[&str], rows: &[Vec<String>], headers: bool) -> String {
    let width: Vec<usize> = head.iter().enumerate().map(|(i, h)| rows.iter().map(|r| r[i].chars().count()).chain([h.len()]).max().unwrap_or(0)).collect();
    let line = |cells: Vec<String>| cells.iter().zip(&width).map(|(c, w)| format!("{c:<w$}")).collect::<Vec<_>>().join("   ") + "\n";
    let mut t = String::new();
    if headers {
        t += &line(head.iter().map(|h| h.to_string()).collect());
        t += &line(width.iter().map(|w| "-".repeat(*w)).collect());
    }
    t + &rows.iter().map(|r| line(r.clone())).collect::<String>()
}

impl Filter {
    fn keeps(&self, cells: &[String]) -> bool {
        self.search.as_ref().is_none_or(|s| cells.iter().any(|c| c.to_lowercase().contains(&s.to_lowercase())))
    }
}

/// A device's record in `list devices` and `device info details`
fn record(t: &Target) -> Value {
    let (udid, name, product, marketing, os, version, build, state, real, transport) = match t {
        Target::Simulated(i) => {
            let on = Scan::now().state(&i.dir);
            let os = crate::sim::platform_name(&i.platform).to_string();
            let version = i.ios.rsplit(' ').next().unwrap_or("").to_string();
            (i.udid.clone(), i.name.clone(), i.model_id.clone(), i.model.clone(), os, version, i.build.clone(), if on == State::Booted { "connected" } else { "shutdown" }, "simulated", "sameMachine")
        }
        Target::Real(p) => {
            let g = |k: &str| p.get(k).to_string();
            let os = match p.get("DeviceClass") {
                "AppleTV" => "tvOS",
                "Watch" => "watchOS",
                "RealityDevice" => "visionOS",
                _ => "iOS",
            };
            let wire = if p.get("ConnectionType") == "USB" { "wired" } else { "localNetwork" };
            (p.udid.clone(), g("DeviceName"), g("ProductType"), crate::sim::model_name(p.get("ProductType")), os.into(), g("ProductVersion"), g("BuildVersion"), "available (paired)", "physical", wire)
        }
    };
    let family = product.trim_end_matches(|c: char| c.is_ascii_digit() || c == ',').to_string();
    let booted = state != "shutdown";
    json!({
        "identifier": udid,
        "visibilityClass": if real == "simulated" { "simulators" } else { "default" },
        "capabilities": [],
        "connectionProperties": {"pairingState": "paired", "transportType": transport, "tunnelState": if state == "connected" { "connected" } else { "disconnected" }, "potentialHostnames": []},
        "deviceProperties": {"name": name, "osVersionNumber": version, "osBuildUpdate": build, "bootState": if booted { "booted" } else { "shutdown" }, "ddiServicesAvailable": real == "simulated" && booted},
        "hardwareProperties": {"udid": udid, "platform": os, "osPlatform": os, "productType": product, "marketingName": marketing, "deviceType": family, "productFamily": family, "reality": real},
        // (the newer form of the same)
        "properties": {
            "connection": {"pairingState": "paired", "state": state.split(' ').next(), "transportType": transport},
            "hardware": {"udid": udid, "osPlatform": os, "productType": product, "marketingName": marketing, "productFamily": family, "fidelity": real},
            "software": {"osVersionNumber": {"stringValue": version}, "osBuildUpdate": {"name": build}},
            "state": {"name": name, "bootState": if booted { "booted" } else { "shutdown" }},
        },
    })
}

fn list(phone: &Pmd3, f: &Filter) -> Answer {
    let simulated = crate::simdevice::devices().into_iter().filter(|i| !i.udid.is_empty()).map(|i| Target::Simulated(Box::new(i)));
    let (mut rows, mut devices) = (vec![], vec![]);
    for d in simulated.chain(phone.devices().into_iter().map(Target::Real)).map(|t| record(&t)) {
        let s = |p: &str| d.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
        let real = s("/hardwareProperties/reality");
        let state = if real == "physical" { "available (paired)".into() } else { s("/properties/connection/state") };
        let model = format!("{} ({})", s("/hardwareProperties/marketingName"), s("/hardwareProperties/productType"));
        let row = vec![s("/deviceProperties/name"), String::new(), format!("{} (UDID)", s("/identifier")), state, model, real];
        if f.keeps(&row) {
            rows.push(row);
            devices.push(d);
        }
    }
    rows.sort();
    let text = if rows.is_empty() { "No devices found.".into() } else { table(&["Name", "Hostname", "Identifier", "State", "Model", "Fidelity"], &rows, !f.hide_headers) };
    Ok((text, json!({"devices": devices})))
}

fn details(t: &Target) -> (String, Value) {
    let r = record(t);
    let s = |p: &str| r.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let mut text = format!("Current device information:\n• Identifier: {}\n", s("/identifier"));
    for (title, rows) in [
        ("Connection", &[("Device State", "/properties/connection/state"), ("Pairing State", "/connectionProperties/pairingState"), ("Transport Type", "/connectionProperties/transportType")][..]),
        ("Hardware", &[("Device Fidelity", "/hardwareProperties/reality"), ("Marketing Name", "/hardwareProperties/marketingName"), ("Platform", "/hardwareProperties/platform"), ("Product Type", "/hardwareProperties/productType"), ("UDID", "/hardwareProperties/udid")]),
        ("Software", &[("OS Build Update", "/deviceProperties/osBuildUpdate"), ("OS Version Number", "/deviceProperties/osVersionNumber")]),
        ("State", &[("Boot State", "/deviceProperties/bootState"), ("Name", "/deviceProperties/name")]),
    ] {
        text += &format!("• {title}:\n{}", rows.iter().map(|(k, p)| format!("    • {k}: {}\n", s(p))).collect::<String>());
    }
    (text, r)
}

impl Target {
    fn udid(&self) -> &str {
        match self {
            Target::Simulated(i) => &i.udid,
            Target::Real(p) => &p.udid,
        }
    }
}

fn install(t: &Target, app: &Path) -> Answer {
    if !app.exists() {
        return Err(Failure::core(3002, format!("The path to the provided application does not exist: {}", app.display()), &[]));
    }
    let (id, url) = match t {
        Target::Simulated(i) => {
            let id = crate::apps::install(i, app)?.bundle_id;
            let url = simctl::container(&Dev::of(i), &id, "app")?.pop().unwrap_or_default();
            (id, simctl::file_url(&url))
        }
        Target::Real(p) => {
            p.run(&["apps", "install", &app.to_string_lossy()])?;
            (crate::apps::bundle_id(app).unwrap_or_default(), String::new())
        }
    };
    let text = format!("App installed:\n• bundleID: {id}\n• installationURL: {url}\n");
    Ok((text, json!({"deviceIdentifier": t.udid(), "installedApplications": [{"bundleID": id, "installationURL": url}]})))
}

/// LaunchServices' "no such app", which uninstall and launch end in
fn not_installed(code: i64, text: &str, id: &str) -> Failure {
    let why = format!("The requested application {id} is not installed.");
    Failure {
        underlying: Some(Box::new(Failure { domain: "NSOSStatusErrorDomain", code: -10814, text: "The operation couldn’t be completed. (OSStatus error -10814.)".into(), info: vec![], underlying: None })),
        ..Failure::core(code, text, &[("BundleIdentifier", json!(id)), ("NSLocalizedFailureReason", json!(why))])
    }
}

/// Whether an app is there (a real device says so itself)
fn has(t: &Target, id: &str) -> Result<bool> {
    match t {
        Target::Simulated(i) => Ok(simctl::listapps(&Dev::of(i))?.contains_key(id)),
        Target::Real(_) => Ok(true),
    }
}

fn uninstall(t: &Target, id: &str) -> Answer {
    if !has(t, id)? {
        return Err(not_installed(3003, "Failed to uninstall the app from the device.", id));
    }
    match t {
        Target::Simulated(i) => drop(crate::apps::uninstall(i, id)?),
        Target::Real(p) => drop(p.run(&["apps", "uninstall", id])?),
    }
    Ok(("App uninstalled.".into(), json!({"deviceIdentifier": t.udid(), "uninstalledApplications": [{"bundleID": id, "disposition": "uninstalled"}]})))
}

fn launch(t: &Target, id: &str, args: &[String], env: Option<&str>, stopped: bool, terminate: bool) -> Answer {
    let env: Map<String, Value> = match env {
        Some(e) => serde_json::from_str(e).with_context(|| format!("--environment-variables is no JSON object: {e}"))?,
        None => Map::new(),
    };
    if !has(t, id)? {
        return Err(not_installed(10002, "The application failed to launch.", id));
    }
    let pid = match t {
        Target::Simulated(i) => simctl::launch(&Dev::of(i), &simctl::Launch { bundle: id.into(), args: args.to_vec(), env: env.clone(), wait_for_debugger: stopped, terminate, ..Default::default() })?,
        Target::Real(p) => {
            // it takes the app and its arguments as one shell-quoted word
            let line = std::iter::once(id).chain(args.iter().map(String::as_str)).map(super::pypath::quote).collect::<Vec<_>>().join(" ");
            let vars: Vec<String> = env.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default())).collect();
            let mut a = vec!["dvt", "launch", if terminate { "--kill-existing" } else { "--no-kill-existing" }];
            if stopped {
                a.push("--suspended");
            }
            vars.iter().for_each(|v| a.extend(["--env", v]));
            a.push(&line);
            // "Process launched with pid N"
            p.developer(&a)?.split(|c: char| !c.is_ascii_digit()).rfind(|n| !n.is_empty()).and_then(|n| n.parse().ok()).context("no process identifier in pymobiledevice3's answer")?
        }
    };
    let options = json!({"activatedWhenStarted": true, "arguments": args, "environmentVariables": env, "startStopped": stopped, "terminateExistingInstances": terminate});
    Ok((format!("Launched application with {id} bundle identifier."), json!({"deviceIdentifier": t.udid(), "launchOptions": options, "process": {"processIdentifier": pid}})))
}

/// Darwin's signals by number: their names, and Linux's number for the same one (None: Linux has none)
const SIGNALS: [(&str, Option<i32>); 31] = [
    ("HUP", Some(libc::SIGHUP)), ("INT", Some(libc::SIGINT)), ("QUIT", Some(libc::SIGQUIT)), ("ILL", Some(libc::SIGILL)), ("TRAP", Some(libc::SIGTRAP)), ("ABRT", Some(libc::SIGABRT)),
    ("EMT", None), ("FPE", Some(libc::SIGFPE)), ("KILL", Some(libc::SIGKILL)), ("BUS", Some(libc::SIGBUS)), ("SEGV", Some(libc::SIGSEGV)), ("SYS", Some(libc::SIGSYS)), ("PIPE", Some(libc::SIGPIPE)),
    ("ALRM", Some(libc::SIGALRM)), ("TERM", Some(libc::SIGTERM)), ("URG", Some(libc::SIGURG)), ("STOP", Some(libc::SIGSTOP)), ("TSTP", Some(libc::SIGTSTP)), ("CONT", Some(libc::SIGCONT)),
    ("CHLD", Some(libc::SIGCHLD)), ("TTIN", Some(libc::SIGTTIN)), ("TTOU", Some(libc::SIGTTOU)), ("IO", Some(libc::SIGIO)), ("XCPU", Some(libc::SIGXCPU)), ("XFSZ", Some(libc::SIGXFSZ)),
    ("VTALRM", Some(libc::SIGVTALRM)), ("PROF", Some(libc::SIGPROF)), ("WINCH", Some(libc::SIGWINCH)), ("INFO", None), ("USR1", Some(libc::SIGUSR1)), ("USR2", Some(libc::SIGUSR2)),
];

/// A signal's number on the device: SIGTERM, TERM or 15
fn number(s: &str) -> std::result::Result<u32, Failure> {
    let name = s.to_uppercase();
    let name = name.strip_prefix("SIG").unwrap_or(&name);
    let n = s.parse().ok().filter(|n| (1..=31).contains(n)).or_else(|| SIGNALS.iter().position(|(k, _)| *k == name).map(|i| i as u32 + 1));
    n.ok_or_else(|| Failure::core(1, format!("Unknown signal: {s}"), &[]))
}

fn signal(t: &Target, pid: u32, sig: u32) -> Answer {
    let gone = || Failure {
        underlying: Some(Box::new(Failure { domain: "NSPOSIXErrorDomain", code: 3, text: "The operation couldn’t be completed. No such process".into(), info: vec![], underlying: None })),
        ..Failure::core(
            10014,
            format!("Failed to send signal {sig} to process {pid}."),
            &[("ProcessIdentifier", json!(pid)), ("Signal", json!(sig)), ("NSLocalizedFailureReason", json!("No such process; the process may have already terminated."))],
        )
    };
    match t {
        Target::Simulated(i) => {
            // a process of this device only
            let p = crate::procs::list(i, None, None)?.into_iter().find(|p| p.pid == pid).ok_or_else(gone)?;
            let linux = SIGNALS[sig as usize - 1].1.with_context(|| format!("Linux has no signal like SIG{}", SIGNALS[sig as usize - 1].0))?;
            if unsafe { libc::kill(p.host_pid as i32, linux) } != 0 {
                return Err(gone());
            }
        }
        Target::Real(p) => drop(p.developer(&["dvt", "signal", &pid.to_string(), &sig.to_string()])?),
    }
    Ok((format!("Sent signal {sig} to process {pid}."), json!({"deviceIdentifier": t.udid(), "process": {"processIdentifier": pid}, "signal": sig})))
}

fn apps(t: &Target, only: Option<&str>, all: bool, f: &Filter) -> Answer {
    // (each app's record has the same keys from both: CFBundle..., ApplicationType, Path)
    let found: Map<String, Value> = match t {
        Target::Simulated(i) => simctl::listapps(&Dev::of(i))?,
        Target::Real(p) => serde_json::from_str(&p.run(&["apps", "list"])?).context("pymobiledevice3's app list")?,
    };
    let (mut rows, mut list) = (vec![], vec![]);
    for (id, a) in found {
        let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
        let user = s("ApplicationType") == "User";
        if only.map_or(!(user || all), |o| o != id) {
            continue;
        }
        let name = Some(s("CFBundleDisplayName")).filter(|n| !n.is_empty()).unwrap_or_else(|| s("CFBundleName"));
        // listapps has no versions: the bundle does
        let path = match t {
            Target::Simulated(i) => crate::devlife::host_path(&i.dir, &s("Path")),
            Target::Real(_) => s("Path").into(),
        };
        let info = plist::from_file::<_, plist::Dictionary>(path.join("Info.plist")).unwrap_or_default();
        let version = |k: &str| Some(s(k)).filter(|v| !v.is_empty()).unwrap_or_else(|| info.get(k).and_then(plist::Value::as_string).unwrap_or("").into());
        let (v, b) = (version("CFBundleShortVersionString"), version("CFBundleVersion"));
        let row = vec![name.clone(), id.clone(), v.clone(), b.clone()];
        if f.keeps(&row) {
            rows.push(row);
            list.push(json!({"bundleIdentifier": id, "name": name, "version": v, "bundleVersion": b, "url": simctl::file_url(&path.to_string_lossy()), "removable": user, "defaultApp": !user, "builtByDeveloper": user}));
        }
    }
    rows.sort_by_key(|r| r[0].to_lowercase());
    let text = if rows.is_empty() { "No apps installed.".into() } else { format!("Apps installed:\n{}", table(&["Name", "Bundle Identifier", "Version", "Bundle Version"], &rows, !f.hide_headers)) };
    let mut r = json!({"apps": list, "defaultAppsIncluded": all, "removableAppsIncluded": true, "deviceIdentifier": t.udid()});
    if let Some(o) = only {
        r["matchingBundleIdentifier"] = json!(o);
    }
    Ok((text, r))
}

fn processes(t: &Target, f: &Filter) -> Answer {
    let found: Vec<(u64, String)> = match t {
        Target::Simulated(i) => crate::procs::list(i, None, None)?.into_iter().map(|p| (p.pid.into(), p.path)).collect(),
        Target::Real(p) => serde_json::from_str::<Vec<Value>>(&p.developer(&["dvt", "proclist"])?)
            .context("pymobiledevice3's process list")?
            .iter()
            .map(|p| (p["pid"].as_u64().unwrap_or(0), ["realAppName", "name"].iter().find_map(|k| p[*k].as_str()).unwrap_or("").to_string()))
            .collect(),
    };
    let mut rows: Vec<(u64, String)> = found.into_iter().filter(|(pid, path)| f.keeps(&[pid.to_string(), path.clone()])).collect();
    rows.sort();
    let text = table(&["PID", "Executable Path"], &rows.iter().map(|(p, x)| vec![p.to_string(), x.clone()]).collect::<Vec<_>>(), !f.hide_headers);
    let list: Vec<Value> = rows.iter().map(|(p, x)| if x.starts_with('/') { json!({"processIdentifier": p, "executable": simctl::file_url(x)}) } else { json!({"processIdentifier": p}) }).collect();
    Ok((text, json!({"deviceIdentifier": t.udid(), "runningProcesses": list})))
}

fn screenshot(t: &Target, to: &Path) -> Answer {
    if to.extension().is_none_or(|e| !e.eq_ignore_ascii_case("png")) {
        return Err(Failure::core(1, format!("The destination must be a .png file: {}", to.display()), &[]));
    }
    let to = std::path::absolute(to).map_err(anyhow::Error::from)?;
    match t {
        Target::Simulated(i) => simctl::screenshot(&i.ring, &to)?,
        Target::Real(p) => drop(p.developer(&["core-device", "screen-capture", "screenshot", &to.to_string_lossy()])?),
    }
    // IHDR: width and height at 16 and 20
    let b = std::fs::read(&to).with_context(|| to.display().to_string())?;
    let at = |i: usize| b.get(i..i + 4).map_or(0, |x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    let (w, h) = (at(16), at(20));
    let text = format!("Screenshot saved to: {}\nDimensions: {w}x{h} pixels", to.display());
    Ok((text, json!({"deviceIdentifier": t.udid(), "destination": simctl::file_url(&to.to_string_lossy()), "imageFormat": "png", "width": w, "height": h})))
}

fn copy(t: &Target, x: &Transfer, from: bool) -> Answer {
    let p = match t {
        // Apple's simulators can't either: their files are on this computer (simctl get_app_container)
        Target::Simulated(i) => {
            return Err(Failure::core(
                1001,
                "The capability “Transfer Files” is not supported by this device.",
                &[("CapabilityName", json!("Transfer Files")), ("CapabilityFeatureIdentifier", json!("com.apple.coredevice.feature.transferFiles")), ("DeviceIdentifier", json!(i.udid))],
            ))
        }
        Target::Real(p) => p,
    };
    match (x.domain_type.as_str(), &x.domain_identifier) {
        ("appDataContainer", Some(app)) if from => p.run(&["apps", "pull", app, &x.source, &x.destination])?,
        ("appDataContainer", Some(app)) => p.run(&["apps", "push", app, &x.source, &x.destination])?,
        ("appDataContainer", None) => return Err(Failure::core(1, "appDataContainer needs --domain-identifier, the app's bundle identifier", &[])),
        ("systemCrashLogs", _) if from => p.run(&["crash", "pull", &x.destination, &x.source])?,
        (d, _) => return Err(Failure::core(1, format!("{d} is not supported on Linux: appDataContainer{}", if from { " or systemCrashLogs" } else { "" }), &[])),
    };
    Ok((format!("Copied {} to {}.", x.source, x.destination), json!({"deviceIdentifier": t.udid(), "source": x.source, "destination": x.destination})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &str) -> std::result::Result<Cli, clap::Error> {
        Cli::try_parse_from(app_arguments_apart(&a.split_whitespace().map(String::from).collect::<Vec<_>>()))
    }

    /// As devicectl 699.4 splits them: -v and -j are its own anywhere, --device only before the app's first argument
    #[test]
    fn launch_arguments() {
        let split = |a: &str| {
            let c = parse(a).map_err(|e| e.to_string()).unwrap();
            let Cmd::Device(Device::Process(Process::Launch { on, bundle_identifier, arguments, .. })) = c.cmd else { panic!() };
            (on.device, bundle_identifier, arguments.join(" "), c.out.json_output, c.out.verbose)
        };
        let is = |d: &str, args: &str, j: Option<&str>, v: bool| (d.to_string(), "com.x".to_string(), args.to_string(), j.map(String::from), v);
        assert_eq!(split("device process launch -j l.json --device U com.x a -v --foo"), is("U", "a --foo", Some("l.json"), true));
        assert_eq!(split("device process launch --device U com.x a b -j l.json"), is("U", "a b", Some("l.json"), false));
        assert_eq!(split("device process launch com.x --device U a --device other"), is("U", "a --device other", None, false));
        assert_eq!(split("device process launch --device U com.x -- -v"), is("U", "-v", None, false));
        assert!(parse("device process launch com.x a --device U").is_err());
        // Apple's exit status for a command line it can't read
        assert_eq!(run(&["device".into(), "info".into(), "apps".into()]).unwrap(), 64);
    }

    #[test]
    fn signals_are_darwins() {
        let n = |s: &str| number(s).ok();
        assert_eq!([n("SIGCONT"), n("cont"), n("19"), n("USR1"), n("SIGPWR"), n("0"), n("32")], [Some(19), Some(19), Some(19), Some(30), None, None, None]);
        assert_eq!(SIGNALS[18].1, Some(libc::SIGCONT));
    }

    /// The NSError of `process signal` for a pid that is gone, as devicectl 699.4 prints and writes it
    #[test]
    fn failures() {
        let f = not_installed(10002, "The application failed to launch.", "oad.demo");
        assert!(f.print().starts_with("ERROR: The application failed to launch. (com.apple.dt.CoreDeviceError error 10002 (0x2712))\n       BundleIdentifier = oad.demo\n"), "{}", f.print());
        let j = f.json();
        assert_eq!(j["userInfo"]["NSLocalizedFailureReason"]["string"], "The requested application oad.demo is not installed.");
        assert_eq!(j["userInfo"]["NSUnderlyingError"]["error"]["code"], -10814);
    }

    #[test]
    fn pymobiledevice3_errors() {
        assert_eq!(why("2027-01-01 15:00:44 host pymobiledevice3.__main__[1] ERROR Failed to connect.\n2027-01-01 15:00:44 host x[1] INFO Run again with -v\n"), "Failed to connect.");
        assert_eq!(why("Traceback\nValueError: x\n\n"), "ValueError: x");
    }

    #[test]
    fn tables() {
        assert_eq!(table(&["PID", "Path"], &[vec!["1".into(), "/sbin/launchd".into()]], true), "PID   Path         \n---   -------------\n1     /sbin/launchd\n");
    }
}
