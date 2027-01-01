//! x86sim features: the parts of iOS a device runs (core features.rs), `x86sim features` too
use anyhow::{bail, Context, Result};
use std::path::Path;
use x86sim_core::{caps, features, instance};

pub fn run(dev: &Path, mut args: Vec<String>, json: bool) -> Result<()> {
    let inst = instance::load(dev);
    // (features set|get clock: the clock's group, which every retail device has)
    if let Some(why) = caps::lacks(&inst, caps::of_command("features", &args).unwrap_or(caps::Cap::Switches)) {
        return Err(x86sim_core::exit::fail(3, format!("{}: {why}", inst.name)));
    }
    let sub = if args.is_empty() { "list".to_string() } else { args.remove(0) };
    match sub.as_str() {
        "list" if json => x86sim_core::json::print(&features::Features::of(&inst))?,
        "list" => {
            println!("device {} (preset: {}); changes apply at the next boot", dev.display(), features::preset_of(&features::load(dev)).unwrap_or("custom".into()));
            for f in features::list(dev) {
                println!(
                    "  [{}] {:11} {} ({})  {}{}",
                    if f.auto { "a" } else if f.enabled { "x" } else { " " },
                    f.id,
                    if f.cost_mb > 0 { format!("~{:4} MB", f.cost_mb) } else { " ".repeat(8) },
                    if f.auto { "when an app needs it" } else if f.when == "boot" { "every boot" } else { "when used" },
                    f.title,
                    if f.enabled != f.default { " (changed)" } else { "" }
                );
            }
        }
        "get" => {
            let id = args.first().context("features get ID")?;
            let auto = features::list(dev).iter().any(|f| f.id == *id && f.auto);
            println!("{}", if auto { "auto" } else if features::load(dev).enabled(id) { "on" } else { "off" });
        }
        "set" => {
            let [id, on] = args.as_slice() else { bail!("features set ID on|off|auto") };
            if on == "auto" {
                features::unset(dev, id)?;
                println!("{id} {} (restart the device to apply)", if features::list(dev).iter().any(|f| f.id == *id && f.auto) { "on when an app needs it" } else { "back to its default" });
                return Ok(());
            }
            let on = matches!(on.as_str(), "on" | "true" | "1" | "yes");
            features::set(dev, id, on)?;
            println!("{id} {} (restart the device to apply)", if on { "on" } else { "off" });
        }
        "preset" => {
            let name = args.first().context("features preset full|lean|minimal")?;
            features::apply_preset(dev, name)?;
            println!("preset {name} (restart the device to apply)");
        }
        _ => bail!("features [list] | get ID | set ID on|off|auto | preset full|lean|minimal"),
    }
    Ok(())
}
