//! Devices: search, running-only filter, device type (with counts), sort and list / table view over every device.
//! What is on shows its live screen (Preview); what is off is a line.
//! List view groups devices by pool (pools.rs), Standalone (running, in no pool) and Offline (off, in no pool);
//! table view shows every matching device in a compact table with state, model, OS, memory, CPU, uptime and actions.
//! An .app / .ipa / .xcarchive dropped on a running device installs it. A link viewer (no pools) sees Running
//! and Offline in list view. Controls name their device ("Start f-iphone"), so assistive technology and agents can
//! tell them apart.
use crate::api::{self, Phone};
use crate::fmt;
use crate::pages::dialogs;
use crate::pages::pools::Group;
use crate::ui::*;
use crate::{go, hub, Route};
use dioxus::prelude::*;
use serde_json::json;

const KINDS: [(&str, &str); 6] = [("all", "All"), ("iphone", "iPhone"), ("ipad", "iPad"), ("tv", "TV"), ("watch", "Watch"), ("vision", "Vision")];
const SORTS: [(&str, &str); 7] = [("name", "Name"), ("kind", "Device type"), ("newest", "Newest first"), ("oldest", "Oldest first"), ("memory", "Memory"), ("cpu", "CPU"), ("uptime", "Recently started")];
const VIEWS: [(&str, &str); 2] = [("list", "List"), ("table", "Table")];

fn kind_rank(k: &str) -> usize {
    ["iphone", "ipad", "tv", "watch", "vision"].iter().position(|x| *x == k).unwrap_or(9)
}

fn by_name(a: &Phone, b: &Phone) -> std::cmp::Ordering {
    a.name.to_lowercase().cmp(&b.name.to_lowercase())
}

fn sorter(s: &str) -> fn(&Phone, &Phone) -> std::cmp::Ordering {
    match s {
        "kind" => |a, b| kind_rank(a.kind()).cmp(&kind_rank(b.kind())).then(by_name(a, b)),
        "newest" => |a, b| b.created.cmp(&a.created).then(by_name(a, b)),
        "oldest" => |a, b| a.created.cmp(&b.created).then(by_name(a, b)),
        "memory" => |a, b| b.memory_mb.unwrap_or(0.0).total_cmp(&a.memory_mb.unwrap_or(0.0)).then(by_name(a, b)),
        "cpu" => |a, b| b.cpu_pct.unwrap_or(0.0).total_cmp(&a.cpu_pct.unwrap_or(0.0)).then(by_name(a, b)),
        "uptime" => |a, b| a.uptime_ms.unwrap_or(u64::MAX).cmp(&b.uptime_ms.unwrap_or(u64::MAX)).then(by_name(a, b)),
        _ => by_name,
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Pref {
    q: String,
    kind: String,
    sort: String,
    running: bool,
    view: String,
}

impl Default for Pref {
    fn default() -> Pref {
        Pref { q: String::new(), kind: "all".into(), sort: "name".into(), running: false, view: "list".into() }
    }
}

fn load_pref() -> Pref {
    api::window().local_storage().ok().flatten().and_then(|s| s.get_item("x86sim.dash").ok().flatten()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub async fn power(p: Phone, what: &'static str) {
    match api::post(&api::phone_path(&p.id, what), json!({})).await {
        Ok(_) => toast(format!(
            "{} {}",
            match what {
                "start" => "Starting",
                "stop" => "Stopping",
                "park" => "Parked",
                "unpark" => "Took back",
                "keep" => "Keeping",
                "pause" => "Paused",
                "resume" => "Resumed",
                "unkeep" => "No longer keeping",
                "take-over" => "Took over",
                "hand-back" => "Handed back",
                _ => "Restarting",
            },
            p.name
        )),
        Err(e) => toast_err(e),
    }
    hub().reload();
}

/// Downloads a device's version (its build) onto this computer
pub async fn fetch_version(build: String, label: String) {
    match api::post("/api/hub/runtimes/fetch", json!({"build": build, "label": label})).await {
        Ok(_) => toast(format!("Downloading {label}")),
        Err(e) => toast_err(e),
    }
    hub().reload();
}

#[component]
pub fn Devices() -> Element {
    let h = hub();
    let owner = h.owner();
    let mut pref = use_signal(load_pref);
    let mut set = move |f: &dyn Fn(&mut Pref)| {
        let mut p = pref.write();
        f(&mut p);
        if let Some(s) = api::window().local_storage().ok().flatten() {
            let _ = s.set_item("x86sim.dash", &serde_json::to_string(&*p).unwrap_or_default());
        }
    };
    let pools = crate::pages::pools::use_pools();
    let pool_list = if owner { pools.get().unwrap_or_default() } else { vec![] };
    let pooled = crate::pages::pools::pooled(&pool_list);
    let phones = h.phones.read().clone();
    let loaded = (h.loaded)();
    let pr = pref();
    // search first, then optional running-only filter: the type counts are of what they leave, across every group
    let q = pr.q.trim().to_lowercase();
    let searched: Vec<Phone> = phones.iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q) || p.model.to_lowercase().contains(&q)).cloned().collect();
    let n_running = searched.iter().filter(|p| p.state != "off").count();
    let found: Vec<Phone> = if pr.running { searched.iter().filter(|p| p.state != "off").cloned().collect() } else { searched };
    let count = |k: &str| if k == "all" { found.len() } else { found.iter().filter(|p| p.kind() == k).count() };
    let kind = if pr.kind != "all" && count(&pr.kind) == 0 { "all".to_string() } else { pr.kind.clone() };
    let mut shown: Vec<Phone> = found.iter().filter(|p| kind == "all" || p.kind() == kind).cloned().collect();
    shown.sort_by(sorter(&pr.sort));
    let view = if pr.view == "table" { "table" } else { "list" };
    let filtering = !q.is_empty() || kind != "all" || pr.running;
    let visible: std::collections::HashSet<String> = shown.iter().map(|p| p.id.clone()).collect();
    let order: Vec<String> = shown.iter().map(|p| p.id.clone()).collect();
    let pool_rows = pool_list.iter().filter(|s| s["members"].as_array().into_iter().flatten().any(|m| [m["id"].as_str(), m["watch"]["id"].as_str()].into_iter().flatten().any(|id| visible.contains(id)))).count();
    let shown_pools = if filtering { pool_rows } else { pool_list.len() };
    let on: Vec<Phone> = shown.iter().filter(|p| p.state != "off" && !pooled.contains(&p.id)).cloned().collect();
    let off: Vec<Phone> = shown.iter().filter(|p| p.state == "off" && !pooled.contains(&p.id)).cloned().collect();
    let kinds: Vec<(String, String, String)> = KINDS.iter().filter(|(k, _)| *k == "all" || count(k) > 0).map(|(k, t)| (k.to_string(), format!("{t} {}", count(k)), String::new())).collect();
    let kind_items: Vec<PickItem> = KINDS.iter().filter(|(k, _)| *k == "all" || count(k) > 0).map(|(k, t)| PickItem::new(*k, format!("{t} ({})", count(k)))).collect();
    let nothing = !phones.is_empty() && if view == "table" { shown.is_empty() } else { on.is_empty() && off.is_empty() && shown_pools == 0 };
    // versions some devices need and this computer hasn't got: one line each, with its download
    let mut missing: Vec<(String, String, usize)> = vec![];
    for p in phones.iter().filter(|p| !p.installed && p.fetch.is_none() && !p.build.is_empty()) {
        match missing.iter_mut().find(|m| m.0 == p.build) {
            Some(m) => m.2 += 1,
            None => missing.push((p.build.clone(), format!("{} ({})", p.os, p.build), 1)),
        }
    }
    let n_shown = shown.len();
    rsx! {
        Page { wide: true,
            PageHeader { title: "Devices",
                if h.control() { crate::pages::limits::LimitsBadge {} }
                if owner {
                    Tip { text: "Add an iPhone, iPad, Apple TV, Apple Watch or Vision Pro", side: "bottom",
                        button { class: "btn", r#type: "button", "aria-haspopup": "dialog", onclick: move |_| dialogs::open("add", None), Icon { name: "plus" } "Add device" }
                    }
                }
            }
            if owner {
                for (build, os, n) in missing {
                    div { key: "{build}", class: "mb-3",
                        Notice { tone: "warning", text: format!("{os} is missing · {n} {} it", if n == 1 { "device needs" } else { "devices need" }),
                            action: rsx! {
                                button { class: "btn outline sm", r#type: "button",
                                    onclick: { let (b, o) = (build.clone(), os.clone()); move |_| { spawn(fetch_version(b.clone(), o.clone())); } },
                                    Icon { name: "download" } "Download {os}"
                                }
                            }
                        }
                    }
                }
            }
            if !phones.is_empty() || !pool_list.is_empty() {
                div { class: "mb-5 flex flex-wrap items-center gap-2", role: "search", "aria-label": "Devices",
                    div { class: "relative min-w-0 flex-1 sm:w-56 sm:flex-none",
                        Icon { name: "search", class: "pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-zinc-600 dark:text-zinc-400" }
                        input { class: "input ps-8", r#type: "search", placeholder: "Search devices…", "aria-label": "Search devices", autocomplete: "off", spellcheck: "false", value: "{pr.q}", oninput: move |e| set(&|p| p.q = e.value()) }
                    }
                    Tip { text: "Show only running devices",
                        button {
                            class: if pr.running { "btn" } else { "btn outline" },
                            r#type: "button",
                            "aria-pressed": "{pr.running}",
                            "data-filter-running": "1",
                            onclick: move |_| set(&|p| p.running = !p.running),
                            Dot { state: "running" }
                            "Running"
                            span { class: "font-normal tabular-nums", "aria-hidden": "true", "{n_running}" }
                            span { class: "sr-only", ", {n_running}" }
                        }
                    }
                    // the device type: a segmented choice, a drop-down on a phone's width
                    div { class: "hidden sm:block", Seg { items: kinds, value: kind.clone(), label: "Device type", onchange: move |k: String| set(&|p| p.kind = k.clone()) } }
                    // (on a phone's width the two choices share the next line)
                    div { class: "basis-full sm:hidden" }
                    div { class: "min-w-0 flex-1 sm:hidden", Pick { items: kind_items, value: kind.clone(), label: "Device type", class: "w-full min-w-0", onchange: move |k: String| set(&|p| p.kind = k.clone()) } }
                    // (the two views are the same few facts on a phone's width: no choice there)
                    div { class: "flex min-w-0 flex-1 items-center gap-2 sm:ms-auto sm:flex-none",
                        div { class: "min-w-0 flex-1 sm:flex-none", Pick { items: SORTS.iter().map(|(v, l)| PickItem::new(*v, format!("Sort: {l}"))).collect(), value: pr.sort.clone(), label: "Sort", class: "w-full min-w-0 sm:w-auto", onchange: move |s: String| set(&|p| p.sort = s.clone()) } }
                        div { class: "hidden sm:block", Seg { items: seg_items(&VIEWS), value: view.to_string(), label: "View", onchange: move |v: String| set(&|p| p.view = v.clone()) } }
                    }
                    if filtering { SrOnly { text: format!("{n_shown} {}", if n_shown == 1 { "device" } else { "devices" }), live: true } }
                }
            }
            if !loaded {
                Skeleton { rows: 4 }
            } else if phones.is_empty() {
                section { class: "card", "aria-label": "Devices",
                    Empty { text: "No devices",
                        action: (if owner { rsx! { button { class: "btn", r#type: "button", onclick: move |_| dialogs::open("add", None), Icon { name: "plus" } "Add device" } } } else { rsx! {} })
                    }
                }
            }
            if nothing {
                div { class: "flex flex-col items-center gap-2 py-16 text-sm text-zinc-600 dark:text-zinc-400", "data-empty": "1",
                    Icon { name: "search", class: "size-6" }
                    "No matches"
                }
            }
            div { "data-groups": "1",
                if h.control() { crate::pages::limits::Waiting {} }
                if view == "table" {
                    if !shown.is_empty() {
                        DeviceTable { phones: shown, pools: pool_list.clone() }
                    }
                } else {
                    if owner {
                        crate::pages::pools::PoolGroups { list: pool_list.clone(), visible: visible.clone(), filtering, order: order.clone(), acted: move |_| pools.reload() }
                    }
                    if !on.is_empty() {
                        // (without a pool there is nothing to stand apart from)
                        Group { title: if pool_list.is_empty() { "Running" } else { "Standalone" }, count: on.len(), look: "tiles",
                            for p in on { DeviceTile { key: "{p.id}", p: p.clone() } }
                        }
                    }
                    if !off.is_empty() {
                        Group { title: "Offline", count: off.len(), look: "quiet",
                            for p in off { DeviceRow { key: "{p.id}", p: p.clone() } }
                        }
                    }
                }
            }
        }
    }
}

/// Compact table view of every matching device: dense fleet overview with state, model, OS, memory, CPU, uptime and actions
#[component]
fn DeviceTable(phones: Vec<Phone>, pools: Vec<serde_json::Value>) -> Element {
    let member = crate::pages::pools::members(&pools);
    rsx! {
        div { class: "card mb-6 overflow-x-auto",
            table { class: "w-full table-fixed border-collapse text-left text-sm sm:table-auto", "data-device-table": "1",
                caption { class: "sr-only", "Devices" }
                thead { class: "text-xs font-medium text-zinc-600 dark:text-zinc-400",
                    tr {
                        th { scope: "col", class: "px-4 py-2 font-medium", "Device" }
                        th { scope: "col", class: "hidden px-3 py-2 font-medium sm:table-cell", "State" }
                        th { scope: "col", class: "hidden px-3 py-2 font-medium md:table-cell", "Model" }
                        th { scope: "col", class: "hidden px-3 py-2 font-medium xl:table-cell", "OS" }
                        th { scope: "col", class: "hidden px-3 py-2 text-right font-medium md:table-cell", "Memory" }
                        th { scope: "col", class: "hidden px-3 py-2 text-right font-medium lg:table-cell", "CPU" }
                        th { scope: "col", class: "hidden px-3 py-2 text-right font-medium xl:table-cell", "Uptime" }
                        th { scope: "col", class: "w-40 ps-2 pe-4 py-2 text-right font-medium sm:w-auto sm:px-4", "Actions" }
                    }
                }
                tbody {
                    for p in phones {
                        DeviceTableRow { key: "{p.id}", member: member.get(&p.id).cloned(), p }
                    }
                }
            }
        }
    }
}

/// A device's row; a pool's member keeps to Open (the pool's own controls are in the list view, as for its row there)
#[component]
fn DeviceTableRow(p: Phone, member: Option<(String, serde_json::Value)>) -> Element {
    let target = use_drop_install();
    let running = p.state == "running";
    let mem = p.memory_mb.unwrap_or(0.0);
    let ring = target.ring();
    let pd = p.clone();
    let gpu_tip = p.gpu.as_ref().map(|g| format!("GPU {}", g.name)).unwrap_or_default();
    let shown_state = p.shown_state();
    let state = fmt::state_label(&shown_state);
    let mem_txt = if mem > 0.0 { fmt::mem(mem) } else { "–".into() };
    let cpu_txt = if running { format!("{}%", p.cpu_pct.unwrap_or(0.0).round()) } else { "–".into() };
    let up_txt = fmt::up(p.uptime_ms.map(|ms| ms as f64 / 1000.0));
    rsx! {
        tr { class: "hover:bg-zinc-200/50 dark:hover:bg-zinc-800/60 {ring}", "data-device": "{p.id}",
            ondragover: move |e| target.over(e),
            ondragleave: move |_| target.leave(),
            ondrop: move |e| target.on(pd.clone(), e),
            td { class: "px-4 py-2",
                div { class: "flex items-center gap-2",
                    Dot { state: shown_state.clone(), class: "sm:hidden" }
                    div { class: "min-w-0 flex-1",
                        div { class: "flex flex-wrap items-center gap-x-2 gap-y-1",
                            Tip { text: format!("{} · {} · {}", p.name, p.model, p.os), class: "max-w-full truncate",
                                Link { to: Route::phone(&p.id), class: "font-medium hover:underline", "{p.name}" }
                            }
                            if let Some((pool, m)) = &member {
                                Badge { tone: "secondary", tip: format!("Pool {pool}"), "{pool}" }
                                {
                                    let (l, tone) = crate::pages::pools::look(m);
                                    let tip = match m["holder"].as_str() {
                                        Some(h) => format!("By {h}{}", crate::pages::pools::left(m).map(|l| format!(" · {l}")).unwrap_or_default()),
                                        None => m["note"].as_str().unwrap_or("").to_string(),
                                    };
                                    rsx! { if l != "Off" && l != "Ready" { Badge { tone, tip, "{l}" } } }
                                }
                            }
                            Badges { p: p.clone() }
                        }
                        div { class: "truncate text-xs text-zinc-600 md:hidden dark:text-zinc-400", span { class: "sm:hidden", "{state} · " } "{p.model}" }
                    }
                }
            }
            td { class: "hidden whitespace-nowrap px-3 py-2 sm:table-cell",
                DeviceState { state: shown_state }
            }
            td { class: "hidden max-w-44 truncate px-3 py-2 text-xs text-zinc-600 md:table-cell dark:text-zinc-400", "{p.model}" }
            td { class: "hidden whitespace-nowrap px-3 py-2 text-xs text-zinc-600 xl:table-cell dark:text-zinc-400", "{p.os}" }
            td { class: "hidden whitespace-nowrap px-3 py-2 text-right text-xs tabular-nums text-zinc-600 md:table-cell dark:text-zinc-400",
                if !gpu_tip.is_empty() { Tip { text: gpu_tip, "{mem_txt}" } } else { "{mem_txt}" }
            }
            td { class: "hidden whitespace-nowrap px-3 py-2 text-right text-xs tabular-nums text-zinc-600 lg:table-cell dark:text-zinc-400", "{cpu_txt}" }
            td { class: "hidden whitespace-nowrap px-3 py-2 text-right text-xs tabular-nums text-zinc-600 xl:table-cell dark:text-zinc-400", "{up_txt}" }
            td { class: "whitespace-nowrap ps-2 pe-4 py-1.5 text-right sm:px-4",
                if member.is_none() {
                    Actions { p: p.clone() }
                } else if p.live() {
                    Tip { text: "Open its screen", Link { to: Route::phone(&p.id), class: "btn outline xs", "aria-label": "Open {p.name}", "Open" } }
                }
            }
        }
    }
}

/// How often a live screen is asked for again (ms)
const PREVIEW_MS: u32 = 2000;

/// A device's live screen as a small picture (the server's thumb.jpg), in its own shape: as tall as what it is in, a
/// wide one (TV, Vision Pro, a device turned on its side) as wide. Renewed while it runs and can be seen: not in a hidden
/// tab, not scrolled away, once while it is paused, one request at a time. The eye's only: the device's name and state are text beside it.
#[component]
pub fn Preview(p: Phone, #[props(default)] small: bool) -> Element {
    // the picture's number (a new address each time; the browser keeps the last one until the next is there)
    let mut n = use_signal(|| 0u64);
    let mut waiting = use_signal(|| false);
    // width / height of the last picture: it comes upright, so a turned device's is the other way round
    let mut ratio = use_signal(|| None::<f64>);
    let mut me = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let running = use_memo(use_reactive!(|p| p.state == "running"));
    let paused = use_memo(use_reactive!(|p| p.paused));
    use_future(move || async move {
        // a picture that never came (the device stopped meanwhile) holds the next one back this many turns
        let mut held = 0;
        loop {
            gloo_timers::future::TimeoutFuture::new(if n.peek().eq(&0) { 50 } else { PREVIEW_MS }).await;
            let w = api::window();
            if !running() || (paused() && ratio.peek().is_some()) || w.document().is_some_and(|d| d.hidden()) {
                continue;
            }
            if *waiting.peek() && held < 5 {
                held += 1;
                continue;
            }
            let Some(m) = me.peek().clone() else { continue };
            let Ok(r) = m.get_client_rect().await else { continue };
            let vh = w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
            if r.origin.y > vh || r.origin.y + r.size.height < 0.0 {
                continue;
            }
            held = 0;
            waiting.set(true);
            n += 1;
        }
    });
    let (sw, sh) = match p.screen.as_slice() { [w, h, ..] if *w > 0.0 && *h > 0.0 => (*w, *h), _ => (9.0, 19.5) };
    let ar = ratio().unwrap_or(sw / sh);
    let wide = ar > 1.1;
    // the corner is a part of the short side: as percentages of the width and of the height
    let c = match p.kind() { "tv" | "vision" => 0.02, _ => p.corner.unwrap_or(0.1) };
    let (rx, ry) = (c * (1.0 / ar).min(1.0) * 100.0, c * ar.min(1.0) * 100.0);
    // twice the size it is shown at, for a sharp one on a dense screen
    let px = match (small, wide, p.kind()) { (true, ..) => 120, (_, true, _) => 480, (_, _, "iphone") => 260, _ => 400 };
    let src = (n() > 0 && running()).then(|| api::with_token(&format!("{}?w={px}&n={n}", api::phone_path(&p.id, "thumb.jpg"))));
    let size = match (wide, p.kind()) { (true, _) => "w-full", (_, "watch") if !small => "h-3/5", _ => "h-full" };
    let rim = if small { "ring-1 ring-zinc-900 dark:ring-zinc-600" } else { "shadow-[0_0_0_4px_var(--color-zinc-900)] dark:shadow-[0_0_0_4px_black,0_0_0_5px_var(--color-zinc-700)]" };
    rsx! {
        span { class: "relative block max-h-full max-w-full overflow-hidden bg-black {size} {rim}", "aria-hidden": "true", "data-preview": "{p.id}",
            aspect_ratio: "{ar:.4}", border_radius: "{rx:.2}% / {ry:.2}%",
            onmounted: move |e| me.set(Some(e.data())),
            if let Some(src) = src {
                img { src, alt: "", draggable: "false", class: "absolute inset-0 size-full object-cover",
                    onload: move |_| {
                        use dioxus::web::WebEventExt;
                        waiting.set(false);
                        // (the element's own size: Dioxus' load event doesn't carry it)
                        let img = me.peek().as_ref().and_then(|m| m.as_web_event().query_selector("img").ok().flatten()).and_then(|i| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlImageElement>(i).ok());
                        if let Some(im) = img.filter(|i| i.natural_height() > 0) {
                            let r = im.natural_width() as f64 / im.natural_height() as f64;
                            if ratio.peek().is_none_or(|o| (o - r).abs() > 0.01) { ratio.set(Some(r)) }
                        }
                    },
                    onerror: move |_| waiting.set(false),
                }
            }
        }
    }
}

/// A device that is on, in no pool: its live screen, its name over model and version, its numbers, its actions. All of
/// it opens the device (its name's link, stretched over the tile; the buttons lie above it). An app file dropped on it
/// installs it (owner).
#[component]
fn DeviceTile(p: Phone) -> Element {
    let target = use_drop_install();
    let running = p.state == "running";
    let ring = target.ring();
    let pd = p.clone();
    let state = fmt::state_label(&p.shown_state());
    let mut facts = vec![];
    if let Some(m) = p.memory_mb.filter(|m| *m > 0.0) { facts.push(fmt::mem(m)) }
    if running {
        facts.push(format!("{}% CPU", p.cpu_pct.unwrap_or(0.0).round()));
        facts.push(format!("up {}", fmt::up(p.uptime_ms.map(|ms| ms as f64 / 1000.0))));
    }
    let gpu_tip = p.gpu.as_ref().map(|g| format!("GPU {}", g.name)).unwrap_or_default();
    rsx! {
        li { class: "group relative flex min-w-0 flex-col gap-2.5 rounded-xl text-sm {ring}", "data-device": "{p.id}",
            ondragover: move |e| target.over(e),
            ondragleave: move |_| target.leave(),
            ondrop: move |e| target.on(pd.clone(), e),
            div { class: "card flex h-56 items-center justify-center p-5 group-hover:bg-zinc-200/70 motion-safe:transition-[background-color] sm:h-72 dark:group-hover:bg-zinc-800", Preview { p: p.clone() } }
            div { class: "flex flex-wrap items-start gap-x-2 gap-y-2",
                div { class: "min-w-0 flex-[1_1_8rem]",
                    div { class: "flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1",
                        Tip { text: format!("{} · {} · {}", p.name, p.model, p.os), class: "max-w-full min-w-0 truncate",
                            Link { to: Route::phone(&p.id), class: "font-semibold after:absolute after:inset-0", "{p.name}" }
                        }
                        // its state in words where it is not what the group says
                        if state != "Running" { DeviceState { state: p.shown_state() } } else { SrOnly { text: ", {state}" } }
                        span { class: "relative z-10 inline-flex flex-wrap items-center gap-1.5 empty:hidden", Badges { p: p.clone() } }
                    }
                    div { class: "truncate text-xs text-zinc-600 dark:text-zinc-400", "{p.model} · {p.os}" }
                }
                // its numbers: under both from sm up; on a phone's width, where the actions wrap, right under the name
                if !facts.is_empty() {
                    Tip { text: gpu_tip, class: "-mt-1.5 block basis-full truncate text-xs text-zinc-600 tabular-nums sm:order-last dark:text-zinc-400", {facts.join(" · ")} }
                }
                Actions { p: p.clone() }
            }
        }
    }
}

/// A device that is off, in no pool: one line with its outline, name, model and version, and Start. The line opens it,
/// as a tile does.
#[component]
fn DeviceRow(p: Phone) -> Element {
    let target = use_drop_install();
    let ring = target.ring();
    let pd = p.clone();
    rsx! {
        li { class: "relative flex min-h-12 items-center gap-3 rounded-lg px-4 py-1.5 text-sm hover:bg-zinc-200/50 dark:hover:bg-zinc-800/60 {ring}", "data-device": "{p.id}",
            ondragover: move |e| target.over(e),
            ondragleave: move |_| target.leave(),
            ondrop: move |e| target.on(pd.clone(), e),
            Shape { p: p.clone() }
            div { class: "flex min-w-0 flex-1 flex-wrap items-center gap-x-3 sm:flex-nowrap",
                div { class: "flex max-w-full min-w-0 shrink-0 items-center gap-2",
                    Tip { text: format!("{} · {} · {}", p.name, p.model, p.os), class: "min-w-0 truncate",
                        Link { to: Route::phone(&p.id), class: "font-medium after:absolute after:inset-0", "{p.name}" }
                    }
                    SrOnly { text: ", Off" }
                    span { class: "relative z-10 inline-flex flex-wrap items-center gap-1.5 empty:hidden", Badges { p: p.clone() } }
                }
                // gives way first; on a phone's width a line of its own under the name
                div { class: "min-w-0 basis-full truncate text-xs text-zinc-600 sm:basis-auto dark:text-zinc-400", "{p.model} · {p.os}" }
            }
            Actions { p: p.clone() }
        }
    }
}

#[component]
fn Badges(p: Phone) -> Element {
    let fetch = p.fetch.clone().map(|f| match (f.phase.as_str(), f.pct) {
        ("downloading", Some(x)) => format!("Downloading · {}%", x.round()),
        ("decrypting", _) => "Decrypting…".into(),
        ("unpacking", _) => "Unpacking…".into(),
        _ => "Downloading…".into(),
    });
    rsx! {
        if let Some(pr) = &p.pair {
            Badge { tone: "outline", tip: format!("Paired with {}{}", pr.peer_name, if p.pair_pending { " · restart pending" } else { "" }),
                Icon { name: "arrow-left-right", class: "size-3" }
                span { class: "sr-only", "Paired with " }
                // the name beside the icon from sm up (a phone's width keeps the device's own name)
                span { class: "sr-only sm:not-sr-only", "{pr.peer_name}" }
            }
        } else if !p.pairs.is_empty() {
            Badge { tone: "outline", tip: "Paired, not active", Icon { name: "arrow-left-right", class: "size-3" } "Inactive" }
        }
        if p.taken_over { Badge { tone: "info", tip: "Agents can only look at it", "Taken over" } }
        if p.needs_restart { Badge { tone: "warning", tip: "Settings changed: restart to apply", "Restart to apply" } }
        if let Some(h) = &p.hold {
            match h.state.as_str() {
                "parked" => rsx! { Badge { tone: "warning", tip: format!("By {} · Stopped when a boot waits for room", h.holder), "Parked" } },
                "kept" => rsx! { Badge { tone: "outline", tip: format!("By {} · Never stopped for a boot that waits", h.holder), "Kept" } },
                _ => rsx! { Badge { tone: "outline", tip: format!("By {}", h.holder), "Held" } },
            }
        }
        if let Some(f) = fetch { Badge { tone: "info", "{f}" } }
    }
}

#[component]
fn Actions(p: Phone) -> Element {
    let h = hub();
    let control = h.control();
    let owner = h.owner();
    let (p1, p2, p4, p5, p6, p7, p8) = (p.clone(), p.clone(), p.clone(), p.clone(), p.clone(), p.clone(), p.clone());
    let (p9, p10) = (p.clone(), p.clone());
    let hold = p.hold.as_ref().map(|h| h.state.clone());
    let off = p.state == "off";
    let name = p.name.clone();
    let id = p.id.clone();
    let stop_first = if off { "" } else { "Stop it first" };
    rsx! {
        div { class: "relative z-10 flex shrink-0 items-center justify-end gap-1", onclick: move |e| e.stop_propagation(),
            if control && off && p.installed {
                Tip { text: "Start this device", button { class: "btn outline xs", r#type: "button", "aria-label": "Start {name}", onclick: move |_| { spawn(power(p1.clone(), "start")); }, Icon { name: "play" } "Start" } }
            }
            if owner && off && !p.installed && p.fetch.is_none() && !p.build.is_empty() {
                Tip { text: "Download {p.os} onto this computer",
                    button { class: "btn outline xs", r#type: "button", "aria-label": "Get {p.os} for {name}",
                        onclick: { let (b, o) = (p.build.clone(), p.os.clone()); move |_| { spawn(fetch_version(b.clone(), o.clone())); } },
                        Icon { name: "download" } "Get {p.os}"
                    }
                }
            }
            if control && p.live() {
                Tip { text: "Shut this device down; its apps and data are kept", button { class: "btn outline xs", r#type: "button", "aria-label": "Stop {name}", disabled: p.state == "stopping", onclick: move |_| { spawn(power(p2.clone(), "stop")); }, Icon { name: "square" } "Stop" } }
            }
            if owner {
                MenuButton { label: "More for {name}",
                    MenuItem { onclick: move |_| go(Route::phone(&id)), "Open" }
                    if p.state == "running" { MenuItem { onclick: move |_| { spawn(power(p4.clone(), "restart")); }, "Restart" } }
                    if p.state == "running" {
                        MenuItem { tip: if p.paused { "Let it run on where it was" } else { "Freeze it: no CPU, its memory kept" },
                            onclick: { let p = p.clone(); move |_| { spawn(power(p.clone(), if p.paused { "resume" } else { "pause" })); } },
                            if p.paused { "Resume" } else { "Pause" }
                        }
                    }
                    if crate::float::can_detach() { MenuItem { onclick: { let p = p.clone(); move |_| { crate::float::pop_out(&p); } }, "Open in own window" } }
                    if let Some(st) = hold {
                        MenuSep {}
                        if st == "held" {
                            MenuItem { tip: "Stopped when a boot waits for room", onclick: move |_| { spawn(power(p9.clone(), "park")); }, "Park" }
                        } else if st == "parked" {
                            MenuItem { onclick: move |_| { spawn(power(p9.clone(), "unpark")); }, "Take back" }
                        }
                        if st == "kept" {
                            MenuItem { onclick: move |_| { spawn(power(p10.clone(), "unkeep")); }, "Stop keeping" }
                        } else {
                            MenuItem { tip: "Never stopped for a boot that waits", onclick: move |_| { spawn(power(p10.clone(), "keep")); }, "Keep" }
                        }
                    }
                    MenuSep {}
                    MenuItem { onclick: move |_| dialogs::open("rename", Some(p5.clone())), "Rename…" }
                    MenuItem { disabled: !off, tip: stop_first, onclick: move |_| dialogs::open("clone", Some(p6.clone())), "Clone…" }
                    MenuItem { disabled: !off, tip: stop_first, onclick: move |_| dialogs::open("erase", Some(p8.clone())), "Erase…" }
                    MenuItem { danger: true, disabled: !off || p.default, tip: if p.default { "The main device stays" } else { stop_first }, onclick: move |_| dialogs::open("remove", Some(p7.clone())), "Remove…" }
                }
            }
        }
    }
}

/// A device row as a drop target: an app file dropped on it installs it (owner only), the row ringed while one is over it
#[derive(Clone, Copy)]
struct DropInstall {
    owner: bool,
    hovered: Signal<bool>,
}

fn use_drop_install() -> DropInstall {
    DropInstall { owner: hub().owner(), hovered: use_signal(|| false) }
}

impl DropInstall {
    fn ring(&self) -> &'static str {
        if (self.hovered)() {
            "ring-2 ring-inset ring-blue-600 dark:ring-blue-500"
        } else {
            ""
        }
    }
    fn over(mut self, e: DragEvent) {
        if self.owner {
            e.prevent_default();
            self.hovered.set(true);
        }
    }
    fn leave(mut self) {
        self.hovered.set(false);
    }
    fn on(mut self, p: Phone, e: DragEvent) {
        if self.owner {
            e.prevent_default();
            self.hovered.set(false);
            drop_install(p, e);
        }
    }
}

/// Dropping an app file on a running device installs it (owner only)
fn drop_install(p: Phone, e: DragEvent) {
    use dioxus::html::HasFileData;
    use dioxus::web::WebFileExt;
    // the browser's File behind the drop
    let Some(wf) = e.files().first().and_then(|f| f.get_web_file()) else { return };
    let name = wf.name();
    if p.state != "running" {
        return toast_kind(format!("Start {} first", p.name), "warning");
    }
    let lower = name.to_lowercase();
    if ![".ipa", ".zip", ".app", ".xcarchive"].iter().any(|x| lower.ends_with(x)) {
        return toast_kind(format!("{name} is not an .app, .ipa or .xcarchive"), "warning");
    }
    toast(format!("Installing {name} on {}…", p.name));
    spawn(async move {
        match api::upload(&api::phone_path(&p.id, "install"), wf, |_| {}).await {
            Ok(r) => toast_kind(r["message"].as_str().unwrap_or("Installed").to_string(), "success"),
            Err(e) => toast_err(e),
        }
    });
}
