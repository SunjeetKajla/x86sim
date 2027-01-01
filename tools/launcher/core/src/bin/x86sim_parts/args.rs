//! Taking a command's options out of its arguments

/// `name` and the value after it, taken out; None (both left) when it is missing or has no value
pub fn opt(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    if i + 1 >= args.len() {
        return None;
    }
    let v = args.remove(i + 1);
    args.remove(i);
    Some(v)
}

/// `name` and the value after it, taken out; `name` alone at the end is taken out too (None)
pub fn opt_drop(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

/// `name` and the value after it, taken out; an error when the value is missing
pub fn need(args: &mut Vec<String>, name: &str) -> anyhow::Result<Option<String>> {
    let Some(i) = args.iter().position(|a| a == name) else { return Ok(None) };
    anyhow::ensure!(i + 1 < args.len(), "{name} needs a value");
    let v = args.remove(i + 1);
    args.remove(i);
    Ok(Some(v))
}

/// The first `name` taken out: whether it was there
pub fn flag(args: &mut Vec<String>, name: &str) -> bool {
    args.iter().position(|a| a == name).map(|i| args.remove(i)).is_some()
}

/// Every `name` taken out: whether there was one
pub fn flag_all(args: &mut Vec<String>, name: &str) -> bool {
    let n = args.len();
    args.retain(|a| a != name);
    args.len() != n
}

/// Several devices at once: `--shards N` [`--shard-pool POOL`] or `--shard-on PHONE`..., and the app for them (`--install`)
pub struct Shards {
    n: Option<usize>,
    on: Vec<String>,
    pool: String,
    install: Option<String>,
}

impl Shards {
    /// None: the command line asks for one device
    pub fn of(a: &mut Vec<String>) -> anyhow::Result<Option<Shards>> {
        let n = need(a, "--shards")?.map(|n| n.parse().map_err(|_| x86sim_core::exit::fail(2, format!("--shards: a number, not {n:?}")))).transpose()?;
        let mut on = vec![];
        while let Some(p) = need(a, "--shard-on")? {
            on.push(p);
        }
        let (pool, install) = (need(a, "--shard-pool")?.unwrap_or_else(|| "pool".into()), need(a, "--install")?);
        Ok((n.is_some() || !on.is_empty()).then_some(Shards { n, on, pool, install }))
    }

    /// The devices, with the app on them
    pub fn take(&self, what: &str, app: &str) -> anyhow::Result<x86sim_core::xctest::shard::Lease> {
        let l = x86sim_core::xctest::shard::Lease::take(what, &self.on, self.n, &self.pool)?;
        l.install(app, self.install.as_deref().map(std::path::Path::new))?;
        Ok(l)
    }
}
