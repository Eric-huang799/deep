//! One immutable package graph, one atomic HEAD. Every upstream hand-off is
//! a verified set of typed outputs, represented as a generated module in the downstream unit.
use super::*;
mod authority;
mod context;
mod ports;
mod session;
mod transaction;
use crate::usage;
use ports::bridge;
use session::Session;
use std::time::{Duration, Instant};
const PACKAGES: usize = 4096;
const LIMIT: usize = 150_000;
const META: usize = 2 * 1024 * 1024;
const RECORD: usize = 4 * 1024 * 1024 + 4096;
const STATE_LIMIT: usize = 8 * 1024 * 1024;
fn graph_error(msg: &str) -> String {
    fault("E_GRAPH", msg)
}
fn unknown() -> String {
    fault("E_MODULE", "unknown package or module")
}
struct Graph {
    schema: ports::Schema,
    deps: BTreeMap<String, Vec<String>>,
    order: Vec<String>,
    root: String,
}
impl Graph {
    fn parse(raw: &str) -> Res<Self> {
        let mut deps = BTreeMap::new();
        let mut root = None;
        let mut names = BTreeSet::new();
        for line in raw.trim_start_matches('\u{feff}').lines() {
            let row = line.split_ascii_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                [] | ["output", ..] | ["record", ..] | ["type", ..] => continue,
                ["root", r] if root.is_none() => root = Some(r.to_string()),
                ["package", name, links @ ..]
                    if module(name) && names.insert(name.to_ascii_lowercase()) =>
                {
                    if names.len() > PACKAGES
                        || links.len() > 512
                        || links.iter().collect::<BTreeSet<_>>().len() != links.len()
                    {
                        return Err(graph_error(
                            "duplicate edge or package graph limit exceeded",
                        ));
                    }
                    deps.insert(
                        name.to_string(),
                        links.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                    );
                }
                _ => return Err(graph_error("expected unique package names and one root")),
            }
        }
        let root = root.ok_or_else(|| graph_error("missing root"))?;
        let mut required = BTreeSet::new();
        let mut stack = vec![root.clone()];
        while let Some(name) = stack.pop() {
            if required.insert(name.clone()) {
                let links = deps
                    .get(&name)
                    .ok_or_else(|| graph_error("missing dependency or root"))?;
                stack.extend(links.iter().cloned());
            }
        }
        if required.len() != deps.len() {
            return Err(graph_error("unreachable package"));
        }
        let mut counts = BTreeMap::new();
        let mut users = BTreeMap::<&str, Vec<&str>>::new();
        let mut ready = BTreeSet::new();
        for (name, links) in &deps {
            counts.insert(name.as_str(), links.len());
            if links.is_empty() {
                ready.insert(name.as_str());
            }
            for dep in links {
                users.entry(dep).or_default().push(name);
            }
        }
        let mut order = Vec::new();
        while let Some(name) = ready.pop_first() {
            order.push(name.to_string());
            for user in users.get(name).into_iter().flatten() {
                let n = counts.get_mut(user).ok_or_else(corrupted)?;
                *n -= 1;
                if *n == 0 {
                    ready.insert(*user);
                }
            }
        }
        if order.len() != deps.len() {
            return Err(graph_error("package dependency cycle"));
        }
        Ok(Self {
            schema: ports::Schema::parse(raw, &deps)?,
            deps,
            order,
            root,
        })
    }
    fn closure(&self, start: Option<&str>) -> Res<Vec<String>> {
        let Some(name) = start else {
            return Ok(self.order.clone());
        };
        if !self.deps.contains_key(name) {
            return Err(unknown());
        }
        Ok(self.affected(&BTreeSet::from([name.to_owned()])))
    }
    fn affected(&self, roots: &BTreeSet<String>) -> Vec<String> {
        if roots.is_empty() {
            return self.order.clone();
        }
        let mut seen = roots.clone();
        let mut out = Vec::new();
        for p in &self.order {
            if seen.contains(p) || self.deps[p].iter().any(|d| seen.contains(d)) {
                seen.insert(p.clone());
                out.push(p.clone());
            }
        }
        out
    }
}
#[derive(Clone)]
struct Unit {
    src: String,
    value: ports::Wire,
    record: String,
}
type State = BTreeMap<String, Unit>;
fn pack(base: &Path, files: &Sources) -> Res<String> {
    put(base, &packed(files)?)
}
fn packed(files: &Sources) -> Res<String> {
    if files.is_empty()
        || files.len() > MAX_MODULES
        || files.values().map(String::len).sum::<usize>() > MAX_INPUT
    {
        return Err(fault("E_LIMIT", "invalid package size"));
    }
    let mut s = String::new();
    for (m, t) in files {
        if m.eq_ignore_ascii_case("deps") {
            return Err(fault("E_FROZEN", "deps is generated"));
        }
        s += &format!("{m} {}\n", t.len());
        s += t;
    }
    Ok(s)
}
fn unpack(base: &Path, id: &str) -> Res<Sources> {
    let data = sized_object(base, id, MAX_INPUT + 16384)?;
    let mut tail = data.as_str();
    let mut files = Sources::new();
    while !tail.is_empty() {
        let (header, body) = tail.split_once('\n').ok_or_else(corrupted)?;
        let (name, size) = header.split_once(' ').ok_or_else(corrupted)?;
        let n = size.parse::<usize>().map_err(|_| corrupted())?;
        if !module(name)
            || name.eq_ignore_ascii_case("deps")
            || n > MAX_FILE
            || files.len() >= MAX_MODULES
            || files.contains_key(name)
        {
            return Err(corrupted());
        }
        files.insert(
            name.to_string(),
            body.get(..n).ok_or_else(corrupted)?.to_owned(),
        );
        tail = &body[n..];
    }
    Ok(files)
}
// deep-w5 and later length-prefix every value. Earlier records are still decoded
// below without the prefix, so history from older releases stays readable.
fn encode(state: &State) -> String {
    let mut s = String::new();
    for (p, u) in state {
        let value = u.value.encode();
        s += &format!("{p} {} {}:{} {}\n", u.src, value.len(), value, u.record)
    }
    s
}
fn decode(base: &Path, id: &str, g: &Graph) -> Res<State> {
    let text = sized_object(base, id, STATE_LIMIT)?;
    let mut state = State::new();
    for line in text.lines() {
        let parts = line.split_ascii_whitespace().collect::<Vec<_>>();
        let [p, src, value, record] = parts.as_slice() else {
            return Err(corrupted());
        };
        // Current structured workspaces length-prefix the value; earlier
        // releases wrote the value directly. Both forms are still verified.
        let value = match value.split_once(':') {
            Some((len, body)) if !len.is_empty() && len.bytes().all(|b| b.is_ascii_digit()) => {
                if len.parse::<usize>().ok() != Some(body.len()) {
                    return Err(corrupted());
                }
                body
            }
            _ => *value,
        };
        if !g.deps.contains_key(*p) || !valid_id(src) || !valid_id(record) || state.contains_key(*p)
        {
            return Err(corrupted());
        }
        state.insert(
            p.to_string(),
            Unit {
                src: src.to_string(),
                value: g.schema.wire(p, value).map_err(|_| corrupted())?,
                record: record.to_string(),
            },
        );
    }
    if state.len() != g.deps.len() {
        return Err(corrupted());
    }
    Ok(state)
}
// A single bounded copy of the last published package in a live session.
// Never an acceptance cache. Only used during a parallel on-disk recheck.
#[derive(Clone)]
struct Snapshot {
    package: String,
    id: String,
    files: Sources,
}
struct Project {
    snapshot: Option<Snapshot>,
    policy: authority::Policy,
    legacy: BTreeSet<String>,
    approvals_start: usize,
    base: PathBuf,
    chain: Chain,
    graph: Graph,
    digest: String,
    version: String,
    releases: BTreeMap<String, String>,
}
impl Project {
    fn source(&self, id: &str) -> Res<Sources> {
        if let Some(last) = self.snapshot.as_ref().filter(|s| s.id == id) {
            return Ok(last.files.clone());
        }
        unpack(&self.base, id)
    }
    fn open(base: PathBuf, full: bool) -> Res<Self> {
        let chain = Chain::open(&base, full, LIMIT)?;
        let mut digest = "-";
        let mut version = "-";
        let mut prev = "-";
        let mut releases = BTreeMap::new();
        let mut legacy = BTreeSet::new();
        let mut format = "deep-w1";
        for (id, text) in &chain.raw {
            let cols = text.split_ascii_whitespace().collect::<Vec<_>>();
            let [kind @ ("deep-w1" | "deep-w2" | "deep-w3" | "deep-w4" | "deep-w5" | "deep-w6"), v, parent, op, graph, key, _target, _base, _origin, extra @ ..] =
                cols.as_slice()
            else {
                return Err(corrupted());
            };
            if *kind < format
                || ((*op == "upgrade") != (prev != "-" && format < *kind))
                || (*kind >= "deep-w3" && (extra.len() != 1 || *text != cols.join(" ") + "\n"))
                || (*kind < "deep-w3" && (!extra.is_empty() || matches!(*op, "grant" | "revoke")))
            {
                return Err(corrupted());
            }
            format = kind;
            if *kind != "deep-w6" {
                legacy.insert(v.to_string());
            }
            if !label(v)
                || *parent != prev
                || !valid_id(key)
                || !valid_id(graph)
                || !(matches!(
                    *op,
                    "init"
                        | "merge"
                        | "rollback"
                        | "patch"
                        | "replace"
                        | "batch"
                        | "upgrade"
                        | "grant"
                        | "revoke"
                ))
                || (*op == "init") != (prev == "-")
                || (prev != "-" && digest != *graph)
                || releases.insert(v.to_string(), key.to_string()).is_some()
            {
                return Err(corrupted());
            }
            digest = graph;
            version = v;
            prev = id;
        }
        let graph = Graph::parse(&sized_object(&base, digest, META)?)?;
        if let Some(list) = crate::selected() {
            for package in &list {
                if !graph.deps.contains_key(package) {
                    return Err(graph_error(
                        "selected package is not in the workspace graph",
                    ));
                }
            }
        }
        // Verify the signed w3 prefix as well. An unsigned predecessor can
        // enroll a new owner at upgrade, never drop a previous signature.
        let mut approvals_start = chain
            .raw
            .iter()
            .take_while(|(_, row)| {
                matches!(
                    row.split_ascii_whitespace().next(),
                    Some("deep-w1" | "deep-w2")
                )
            })
            .count();
        if approvals_start < legacy.len() {
            let prior = authority::Policy::replay(
                &base,
                &graph,
                &chain.raw[approvals_start..legacy.len()],
            )?;
            if !prior.owned() {
                approvals_start = legacy.len();
            }
        }
        let policy = authority::Policy::replay(&base, &graph, &chain.raw[approvals_start..])?;
        Ok(Self {
            snapshot: None,
            approvals_start,
            policy,
            base,
            digest: digest.into(),
            legacy,
            version: version.into(),
            chain,
            graph,
            releases,
        })
    }
    fn key(&self, v: &str) -> Res<&str> {
        self.releases
            .get(v)
            .map(String::as_str)
            .ok_or_else(|| fault("E_VERSION", "unknown workspace version"))
    }
    fn state(&self, v: &str) -> Res<State> {
        decode(&self.base, self.key(v)?, &self.graph)
    }
    fn check(&self, v: &str) -> Res<()> {
        if self.chain.raw.len() >= LIMIT {
            return Err(fault("E_LIMIT", "workspace version limit reached"));
        }
        if !label(v) || self.releases.contains_key(v) {
            return Err(fault("E_LABEL", "invalid or duplicate version"));
        }
        Ok(())
    }
    fn publish(
        &mut self,
        v: &str,
        op: &str,
        target: &str,
        base: &str,
        origin: &str,
        state: &State,
        auth: &str,
        staged: &[String],
    ) -> Res<String> {
        self.check(v)?;
        if self.policy.owned() != auth.starts_with("sig.") {
            return Err(fault(
                "E_OWNER",
                "this workspace requires a signed transition",
            ));
        }
        let parent = self.chain.raw.last().map_or("-", |x| x.0.as_str());
        if head(&self.base)? != parent {
            return Err(stale());
        }
        let data = encode(state);
        if data.len() > STATE_LIMIT {
            return Err(fault("E_LIMIT", "workspace state exceeds 8 MiB"));
        }
        let key = hash(data.as_bytes());
        let kind = "deep-w6";
        let text = format!(
            "{kind} {v} {parent} {op} {} {key} {target} {base} {origin} {auth}\n",
            self.digest
        );
        if text.len() > MAX_FILE
            || self.chain.raw.iter().map(|x| x.1.len()).sum::<usize>() + text.len()
                > crate::history_index::MAX_TOTAL
        {
            return Err(fault("E_LIMIT", "history budget exhausted"));
        }
        // Independent content objects can flush concurrently. HEAD is only
        // replaced after every object and the temporary pointer are durable.
        let id = hash(text.as_bytes());
        let tmp = self.base.join(format!("HEAD-{}-{id}", std::process::id()));
        let written = std::thread::scope(|scope| -> Res<()> {
            let jobs: Vec<_> = staged
                .iter()
                .chain([&data, &text])
                .map(|body| scope.spawn(|| put(&self.base, body)))
                .collect();
            let head_result = write_new(&tmp, &id);
            for job in jobs {
                job.join()
                    .map_err(|_| fault("E_WORKER", "object persistence failed"))??;
            }
            head_result
        });
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }

        fs::rename(tmp, self.base.join("HEAD")).map_err(ioerr)?;
        self.chain.push(&self.base, id, text);
        Ok(key)
    }
}
fn measure<T: std::str::FromStr>(s: &str, k: &str) -> Res<T> {
    let (_, tail) = s.split_once(&format!("\"{k}\":")).ok_or_else(corrupted)?;
    tail.split([',', '\n'])
        .next()
        .and_then(|x| x.parse().ok())
        .ok_or_else(corrupted)
}
#[derive(Default, Clone)]
struct Stats {
    carried: usize,
    staged: Vec<String>,
    snapshot: Option<Snapshot>,
    pending: Option<String>,
    workers: usize,
    names: Vec<String>,
    cached: usize,
    compiled: usize,
    total: usize,
    fuel: u64,
    tests: usize,
    edges: usize,
    observed: usize,
    sites: usize,
}
impl Stats {
    fn render(&self, g: &Graph, state: &State) -> String {
        let mut report = format!(
            r#""verified":{},"reused_packages":{},"cache_hits":{},"compiled":{},"memory_hits":{},"functions":{},"fuel":{},"tests":{},"proof":"not_proven""#,
            self.names.len(),
            state.len() - self.names.len(),
            self.cached,
            self.compiled,
            self.total - self.cached - self.compiled,
            self.total,
            self.fuel,
            self.tests
        );
        if !crate::compact() {
            let values = state
                .iter()
                .filter(|(p, _)| crate::is_selected(p))
                .map(|(p, u)| format!("{}:{}", quoted(p), u.value))
                .collect::<Vec<_>>();
            let names = self
                .names
                .iter()
                .filter(|p| crate::is_selected(p))
                .map(|p| quoted(p))
                .collect::<Vec<_>>();
            report += &format!(
                r#","workers":{},"root":{},"validated":{},"values":{{{}}},"edges":{},"observed":{},"sites":{}"#,
                self.workers,
                quoted(&g.root),
                format!("[{}]", names.join(",")),
                values.join(","),
                self.edges,
                self.observed,
                self.sites
            );
        }
        report
    }
}
fn attach(err: String, p: &str) -> String {
    match err.strip_prefix('{') {
        Some(rest) => format!(r#"{{"package":{},{rest}"#, quoted(p)),
        None => err,
    }
}

fn verify_one(
    repo: &Project,
    state: &State,
    prior: Option<&State>,
    p: &str,
    op: &str,
    w: &mut Worker,
    defer: bool,
    overlay: Option<&BTreeMap<String, Sources>>,
) -> Res<(Unit, Stats)> {
    let mut files = match overlay.and_then(|map| map.get(p)) {
        Some(files) => files.clone(),
        None => unpack(&repo.base, &state[p].src)?,
    };
    let links = &repo.graph.deps[p];
    let generated = bridge(links, state);
    if !links.is_empty() {
        files.insert("deps".into(), generated.clone());
    }
    let old = prior
        .filter(|s| s[p].src != state[p].src || links.iter().any(|d| s[d].value != state[d].value));
    let result = crate::with_format(true, || {
        if let Some(old) = old {
            let mut pinned = repo.source(&old[p].src)?;
            if !links.is_empty() {
                pinned.insert("deps".into(), bridge(links, old));
            }
            w.ask(b'P', &pinned)?;
            w.validate_outputs(&files, &repo.graph.schema.request(p))
        } else {
            w.validate_snapshot(&files, &repo.graph.schema.request(p))
        }
    })?;
    let value = repo.graph.schema.wire(p, &result.wire)?;
    let record = format!(
        "{} {} {} {}\n{}",
        state[p].src,
        hash(generated.as_bytes()),
        value.encode(),
        hash(repo.graph.schema.request(p).join(" ").as_bytes()),
        result.evidence
    );
    let mut u = state[p].clone();
    let mut pending = None;
    if matches!(op, "run" | "audit" | "rebuild") {
        if value != u.value
            || hash(record.as_bytes()) != u.record
            || (op == "audit" && sized_object(&repo.base, &u.record, RECORD)? != record)
        {
            return Err(fault(
                "E_INTEGRITY",
                "value or verification record mismatch",
            ));
        }
    } else {
        if op == "upgrade" && value != u.value {
            return Err(fault("E_INTEGRITY", "upgrade changed a historical output"));
        }
        if defer || op == "try-patch" {
            u.record = hash(record.as_bytes());
            if op != "try-patch" {
                pending = Some(record);
            }
        } else {
            u.record = put(&repo.base, &record)?;
        }
        u.value = value;
    }
    let (cached, compiled) = w.take_cache_stats();
    Ok((
        u,
        Stats {
            pending,
            cached,
            compiled,
            total: measure(&result.evidence, "functions")?,
            fuel: measure(&result.evidence, "fuel_used")?,
            tests: measure(&result.evidence, "test_count")?,
            edges: measure(&result.evidence, "edges")?,
            sites: measure(&result.evidence, "site_count")?,
            observed: measure(&result.evidence, "observed")?,
            ..Stats::default()
        },
    ))
}

// A level reads the immutable result of all earlier levels. Every job returns
// an independent verified value. Install in a stable order only after joining.
struct Checked {
    unit: Unit,
    inputs: String,
    stats: Stats,
}
type Proofs = BTreeMap<String, Checked>;
fn verify(
    repo: &Project,
    state: &mut State,
    prior: Option<&State>,
    order: Vec<String>,
    op: &str,
    session: &mut Session,
    previous: Option<&Proofs>,
    done: &mut Proofs,
    overlay: Option<&BTreeMap<String, Sources>>,
) -> Res<Stats> {
    crate::require_dual()?;
    let mut depths = BTreeMap::<String, usize>::new();
    let mut levels = Vec::<Vec<String>>::new();
    for p in &order {
        let d = repo.graph.deps[p]
            .iter()
            .filter_map(|k| depths.get(k))
            .max()
            .map_or(0, |n| n + 1);
        if d == levels.len() {
            levels.push(Vec::new());
        }
        levels[d].push(p.clone());
        depths.insert(p.clone(), d);
    }
    let capacity = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(12);
    let parallel = if order.len() < 16 {
        1
    } else {
        levels.iter().map(Vec::len).max().unwrap_or(1).min(capacity)
    };
    let persistent =
        session.live && order.len() <= 6 && !matches!(op, "audit" | "rebuild" | "upgrade");
    if !persistent {
        session.clear()
    }
    let defer = order.len() <= 6;
    let mut writes = Vec::new();
    let mut pool = Vec::new();
    let mut stats = Stats {
        workers: parallel,
        ..Stats::default()
    };
    for level in levels {
        let view = &*state;
        // A competing publication may have advanced HEAD. Reuse an in-flight
        // verification only for the same package, source hash, graph, frozen
        // schema and byte-exact generated inputs. All other jobs run again.
        let mut todo = Vec::new();
        let mut completed = BTreeMap::new();
        for p in &level {
            if let Some(saved) = previous.and_then(|m| m.get(p)) {
                if saved.unit.src == view[p].src
                    && saved.inputs == bridge(&repo.graph.deps[p], view)
                {
                    completed.insert(p.clone(), (saved.unit.clone(), saved.stats.clone()));
                    stats.carried += 1;
                    continue;
                }
            }
            todo.push(p.clone())
        }
        if persistent {
            for p in &todo {
                let mut worker = session.worker(repo, p)?;
                let value = verify_one(repo, view, prior, p, op, &mut worker, defer, overlay);
                // A rejected candidate does not poison a complete worker exchange.
                // The next request always repins the accepted source snapshot.
                if worker.usable() {
                    session.retain(p, worker);
                }
                completed.insert(p.clone(), value.map_err(|e| attach(e, p))?);
            }
        } else if !todo.is_empty() {
            let need = parallel.min(todo.len());
            let new = need.saturating_sub(pool.len());
            let read_cache = !matches!(op, "audit" | "rebuild" | "upgrade");
            if new == 1 {
                pool.push(session.fresh(repo, read_cache)?);
            } else if new > 1 {
                let disk = read_cache && session.use_disk(repo);
                std::thread::scope(|scope| -> Res<()> {
                    let jobs = (0..new)
                        .map(|_| {
                            scope.spawn(|| {
                                let mut w = Worker::new()?;
                                if disk {
                                    w.enable_bundle(&repo.base.join("cache"));
                                }
                                Ok::<_, String>(w)
                            })
                        })
                        .collect::<Vec<_>>();
                    for job in jobs {
                        pool.push(
                            job.join()
                                .map_err(|_| fault("E_WORKER", "worker start failed"))??,
                        );
                    }
                    Ok(())
                })?;
            }
            let group = |names: &[String], worker: &mut Worker| -> Res<Vec<_>> {
                names
                    .iter()
                    .map(|p| {
                        verify_one(repo, view, prior, p, op, worker, defer, overlay)
                            .map_err(|e| attach(e, p))
                    })
                    .collect()
            };
            let results = if need == 1 {
                group(&todo, &mut pool[0])?
            } else {
                std::thread::scope(|scope| -> Res<Vec<_>> {
                    let mut jobs = Vec::new();
                    for (names, worker) in
                        todo.chunks(todo.len().div_ceil(need)).zip(pool.iter_mut())
                    {
                        jobs.push(scope.spawn(move || group(names, worker)));
                    }
                    let mut out = Vec::new();
                    for job in jobs {
                        out.extend(
                            job.join()
                                .map_err(|_| fault("E_WORKER", "verification thread failed"))??,
                        );
                    }
                    Ok(out)
                })?
            };
            completed.extend(todo.into_iter().zip(results));
        }
        for p in level {
            let (unit, mut s) = completed.remove(&p).ok_or_else(corrupted)?;
            if let Some(data) = s.pending.take() {
                writes.push(data)
            }
            if op == "merge" && previous.is_none() {
                done.insert(
                    p.clone(),
                    Checked {
                        unit: unit.clone(),
                        inputs: bridge(&repo.graph.deps[&p], state),
                        stats: s.clone(),
                    },
                );
            }
            state.insert(p.clone(), unit);
            stats.names.push(p);
            stats.total += s.total;
            stats.cached += s.cached;
            stats.compiled += s.compiled;
            stats.fuel += s.fuel;
            stats.tests += s.tests;
            stats.edges += s.edges;
            stats.sites += s.sites;
            stats.observed += s.observed;
        }
    }
    if persistent {
        stats.workers = stats.names.len()
    }
    // Small strict edits have no speculative merge reuse. The cumulative
    // write fanout is bounded by six source objects and six evidence records.
    // A failed check or stale candidate never publishes the staged bytes.
    if overlay.is_some() {
        stats.staged = writes;
    } else if !writes.is_empty() {
        std::thread::scope(|scope| -> Res<()> {
            let tasks = writes
                .iter()
                .map(|data| scope.spawn(move || put(&repo.base, data)))
                .collect::<Vec<_>>();
            for t in tasks {
                t.join()
                    .map_err(|_| fault("E_WORKER", "record persistence failed"))??;
            }
            Ok(())
        })?;
    }
    if stats.compiled + stats.cached > stats.total {
        return Err(corrupted());
    }
    Ok(stats)
}

fn summary(v: &str, key: &str, repo: &Project, state: &State) -> String {
    let mut out = format!(
        r#""version":{},"state":{},"value":{},"packages":{}"#,
        quoted(v),
        quoted(key),
        state[&repo.graph.root].value,
        state.len()
    );
    if state
        .iter()
        .any(|(p, u)| crate::is_selected(p) && u.value.has_fields())
    {
        out += &format!(r#","outputs":{}"#, ports::outputs(state));
    }
    out
}
fn lock_text(digest: &str, keys: impl Iterator<Item = (String, String)>) -> String {
    let mut text = format!("deep-workspace-lock-v1 {digest}\n");
    for (name, key) in keys {
        text += &format!("{name} {key}\n")
    }
    text
}
fn check_lock(dir: &Path, text: &str) -> Res<()> {
    if read(&dir.join("deep.ws.lock"), META).as_deref() != Ok(text) {
        return Err(fault(
            "E_LOCKFILE",
            "graph or package sources differ from deep.ws.lock",
        ));
    }
    Ok(())
}
fn work_lock(dir: &Path, update: bool) -> Res<String> {
    let raw = read(&dir.join("deep.ws"), META)?;
    let graph = Graph::parse(&raw)?;
    let mut keys = BTreeMap::new();
    for p in graph.deps.keys() {
        let files = source_dir(&dir.join("packages").join(p)).map_err(|e| attach(e, p))?;
        keys.insert(p.clone(), hash(packed(&files)?.as_bytes()));
    }
    let text = lock_text(&hash(raw.as_bytes()), keys.into_iter());
    if update {
        let dst = dir.join("deep.ws.lock");
        if dst.try_exists().map_err(ioerr)?
            && !read(&dst, META)?.starts_with("deep-workspace-lock-v1 ")
        {
            return Err(fault(
                "E_LOCKFILE",
                "refuse to replace an unrelated workspace lock",
            ));
        }
        let temp = dir.join(format!(".deep-ws-lock-{}.tmp", std::process::id()));
        write_new(&temp, &text)?;
        if let Err(e) = fs::rename(&temp, &dst) {
            let _ = fs::remove_file(&temp);
            return Err(ioerr(e));
        }
    } else {
        check_lock(dir, &text)?;
    }
    Ok(format!(
        r#""packages":{},"lock_sha256":{}"#,
        graph.deps.len(),
        quoted(&hash(text.as_bytes()))
    ))
}

fn init(
    dir: &Path,
    base: PathBuf,
    v: &str,
    session: &mut Session,
    owner: Option<&Path>,
    locked: bool,
) -> Res<String> {
    crate::require_dual()?;
    let auth = authority::enroll(owner)?;
    let text = read(&dir.join("deep.ws"), META)?;
    let graph = Graph::parse(&text)?;
    fs::create_dir_all(base.join("objects")).map_err(ioerr)?;
    let _guard = lock(&base)?;
    if head(&base)? != "-" {
        return Err(fault("E_EXISTS", "workspace already initialized"));
    }
    let digest = put(&base, &text)?;
    let mut repo = Project {
        snapshot: None,
        policy: authority::Policy::default(),
        base,
        graph,
        digest,
        chain: Chain::default(),
        version: "-".into(),
        releases: BTreeMap::new(),
        legacy: BTreeSet::new(),
        approvals_start: 0,
    };
    repo.check(v)?;
    let mut state = State::new();
    // Import disjoint package directories in parallel while preserving the
    // canonical order of the state and of any diagnostics.
    let width = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(6);
    let base = &repo.base;
    std::thread::scope(|scope| -> Res<()> {
        let mut jobs = Vec::new();
        for chunk in repo
            .graph
            .order
            .chunks(repo.graph.order.len().div_ceil(width))
        {
            jobs.push(scope.spawn(move || -> Res<Vec<_>> {
                let mut rows = Vec::new();
                for p in chunk {
                    let files =
                        source_dir(&dir.join("packages").join(p)).map_err(|e| attach(e, p))?;
                    let src = pack(base, &files).map_err(|e| attach(e, p))?;
                    rows.push((
                        p.clone(),
                        Unit {
                            src,
                            value: ports::Wire::default(),
                            record: String::new(),
                        },
                    ));
                }
                Ok(rows)
            }));
        }
        for j in jobs {
            state.extend(
                j.join()
                    .map_err(|_| fault("E_WORKER", "import thread failed"))??,
            )
        }
        Ok(())
    })?;
    // Compare exactly what was imported into content-addressed storage.
    // Reopening the original package directories would create a race.
    let locked_hash = if locked {
        let text = lock_text(
            &repo.digest,
            state.iter().map(|(p, u)| (p.clone(), u.src.clone())),
        );
        check_lock(dir, &text)?;
        Some(hash(text.as_bytes()))
    } else {
        None
    };
    let stats = verify(
        &repo,
        &mut state,
        None,
        repo.graph.order.clone(),
        "init",
        session,
        None,
        &mut Proofs::new(),
        None,
    )?;
    let key = repo.publish(v, "init", "-", "-", "-", &state, &auth, &[])?;
    let mut out = format!(
        "{},{}",
        summary(v, &key, &repo, &state),
        stats.render(&repo.graph, &state)
    );
    if let Some(id) = locked_hash {
        out += &format!(r#","lock_sha256":{}"#, quoted(&id));
    }
    if owner.is_some() {
        out += &format!(r#","workspace_id":{}"#, quoted(&repo.chain.raw[0].0));
    }
    Ok(out)
}
fn acquire(base: &Path) -> Res<File> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match lock(base) {
            Err(e) if e.contains("\"E_BUSY\"") && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(3));
            }
            result => return result,
        }
    }
}
fn sources(repo: &Project, state: &State, p: &str) -> Res<Sources> {
    repo.source(&state.get(p).ok_or_else(unknown)?.src)
}
// Call one function of a released package with arguments. The package is
// fully re-verified first, then the requested function runs with its exact
// upstream outputs injected, so parameterised package functions are usable
// without changing the frozen zero-argument export surface.
fn invoke_package(repo: &Project, args: &[String]) -> Res<String> {
    let [v, qualified, rest @ ..] = args else {
        return Err(usage());
    };
    if repo.legacy.contains(v) {
        return Err(fault(
            "E_POLICY",
            "use a current workspace release for invoke",
        ));
    }
    let (package, function) = qualified.split_once('.').ok_or_else(usage)?;
    let (module, name) = function.split_once('.').ok_or_else(usage)?;
    if module.is_empty() || name.is_empty() || name.contains('.') {
        return Err(usage());
    }
    let state = repo.state(v)?;
    let unit = state.get(package).ok_or_else(unknown)?;
    if !repo.graph.deps.contains_key(package) {
        return Err(unknown());
    }
    let mut worker = Worker::new()?;
    verify_one(repo, &state, None, package, "audit", &mut worker, false, None)
        .map_err(|e| attach(e, package))?;
    let mut files = repo.source(&unit.src)?;
    let links = &repo.graph.deps[package];
    if !links.is_empty() {
        files.insert("deps".into(), bridge(links, &state));
    }
    let mut request = vec![function.to_string()];
    request.extend(rest.iter().cloned());
    let result = worker.request(b'U', &files, &request)?;
    Ok(format!(
        r#""package":{},"state":{},"entry":{},{result}"#,
        quoted(package),
        quoted(repo.key(v)?),
        quoted(function)
    ))
}

// Execute one released package against its exact generated upstream values.
// A full graph audit remains a separate operation.
fn file_task(repo: &Project, op: &str, args: &[String]) -> Res<String> {
    let [v, qualified, ..] = args else {
        return Err(usage());
    };
    if repo.legacy.contains(v) {
        return Err(fault(
            "E_POLICY",
            "use a current workspace release for file tasks",
        ));
    }
    let (package, entry) = qualified.split_once('.').ok_or_else(usage)?;
    let mut local = args.to_vec();
    local[1] = entry.to_string();
    let state = repo.state(v)?;
    let unit = state.get(package).ok_or_else(unknown)?;
    let release = &repo
        .chain
        .raw
        .iter()
        .find(|(_, raw)| raw.split_ascii_whitespace().nth(1) == Some(v))
        .ok_or_else(unknown)?
        .0;
    let pinned = &repo.chain.raw.last().ok_or_else(corrupted)?.0;
    let prepare = || {
        let mut worker = Worker::new()?;
        verify_one(
            repo,
            &state,
            None,
            package,
            "audit",
            &mut worker,
            false,
            None,
        )
        .map_err(|e| attach(e, package))?;
        Ok(worker)
    };
    let result = super::tasks::run_file_task(
        op,
        &local,
        &std::sync::atomic::AtomicBool::new(false),
        &repo.base,
        pinned,
        release,
        prepare,
        || {
            let live = Project::open(repo.base.clone(), false)?;
            if live.chain.raw.last().map(|r| &r.0) != Some(pinned) || live.key(v)? != repo.key(v)? {
                return Err(stale());
            }
            live.state(v)?;
            unpack(&repo.base, &unit.src)?;
            sized_object(&repo.base, &unit.record, RECORD)?;
            Ok(())
        },
    )?;
    Ok(format!(
        r#""package":{},"state":{},{result}"#,
        quoted(package),
        quoted(repo.key(v)?)
    ))
}

pub(crate) fn cli(a: &[String]) -> Res<String> {
    let (disk, rest) = match a.first().map(String::as_str) {
        Some("--no-cache") => (Some(false), &a[1..]),
        Some("--disk-cache") => (Some(true), &a[1..]),
        _ => (None, a),
    };
    let [op, path, args @ ..] = rest else {
        return Err(usage());
    };
    let mut s = Session::default();
    s.disk = disk;
    dispatch(&mut s, op, path, args)
}
fn dispatch(session: &mut Session, op: &str, path: &str, args: &[String]) -> Res<String> {
    let dir = Path::new(path);
    let base = dir.join(".deep-work");
    if matches!(op, "lock" | "check-lock") && args.is_empty() && !session.live {
        return work_lock(dir, op == "lock");
    }
    if op == "serve" && args.is_empty() {
        return session::serve(path, &base, session.disk);
    }
    if matches!(op, "task" | "fold") {
        let repo = session.open(&base)?;
        return file_task(&repo, op, args);
    }
    if op == "invoke" {
        let repo = session.open(&base)?;
        return invoke_package(&repo, args);
    }
    if op == "init" {
        return match args {
            [v] => init(dir, base, v, session, None, false),
            [v, flag] if flag == "--locked" => init(dir, base, v, session, None, true),
            [v, flag, own, key] if flag == "--locked" && own == "--owner" => {
                init(dir, base, v, session, Some(Path::new(key)), true)
            }
            [v, flag, key] if flag == "--owner" => {
                init(dir, base, v, session, Some(Path::new(key)), false)
            }
            _ => Err(usage()),
        };
    }
    if matches!(op, "propose" | "apply") {
        return transaction::signed(base, op, args, session);
    }
    if matches!(
        op,
        "patch" | "merge" | "replace" | "batch" | "upgrade" | "rollback"
    ) {
        if !base.is_dir() {
            return Err(fault("E_PROJECT", "uninitialized workspace"));
        }
        return transaction::edit(base, op, args, session);
    }
    if matches!(op, "index-info" | "checkpoint") {
        let repo = Project::open(base, full_scan(op, args)?)?;
        session.check(&repo)?;
        return repo
            .chain
            .report(&repo.base, &repo.version, op == "checkpoint");
    }
    let repo = if op == "audit" {
        // A valid history checkpoint does not excuse damage to a loose
        // approval, including one created long before the audited snapshot.
        let repo = Project::open(base.clone(), true)?;
        session.check(&repo)?;
        repo
    } else {
        session.open(&base)?
    };
    if op == "try-patch" {
        return transaction::preview(&repo, args, session);
    }
    if op == "policy" && args.len() <= 1 {
        return repo.policy.report(&repo, args.first().map(String::as_str));
    }
    if let ("context", [name, ..]) = (op, args) {
        if args.len() <= 2 {
            return context::context(&repo, name, args.get(1).map(String::as_str));
        }
    }
    if let ("export", [v, dest]) = (op, args) {
        let state = repo.state(v)?;
        let root = Path::new(dest);
        fs::create_dir(root).map_err(ioerr)?;
        let packages = root.join("packages");
        fs::create_dir(&packages).map_err(ioerr)?;
        let mut count = 0;
        for (p, u) in &state {
            let path = packages.join(p);
            fs::create_dir(&path).map_err(ioerr)?;
            for (name, text) in unpack(&repo.base, &u.src)? {
                write_new(&path.join(format!("{name}.deep")), &text)?;
                count += 1;
            }
        }
        // Write the entry point last. Never export a worker cache or repository metadata.
        write_new(
            &root.join("deep.ws"),
            &sized_object(&repo.base, &repo.digest, META)?,
        )?;
        return Ok(format!(
            r#""version":{},"modules":{count},"packages":{},"state":{}"#,
            quoted(v),
            state.len(),
            quoted(repo.key(v)?)
        ));
    }
    if op == "log" && args.is_empty() {
        let rows=repo.chain.raw.iter().rev().map(|(id,text)|{
            let cols=text.split_ascii_whitespace().collect::<Vec<_>>();
            format!(r#"{{"version":{},"action":{},"release":{},"state":{},"target":{},"base":{},"origin":{}}}"#,quoted(cols[1]),quoted(cols[3]),quoted(id),quoted(cols[5]),quoted(cols[6]),quoted(cols[7]),quoted(cols[8]))
        }).collect::<Vec<_>>();
        return Ok(format!(
            r#""head":{},"history":[{}]"#,
            quoted(&repo.version),
            rows.join(",")
        ));
    }
    match (op, args) {
        ("run" | "audit" | "rebuild" | "status", [] | [_]) => {
            let v = args.first().unwrap_or(&repo.version);
            let mut state = repo.state(v)?;
            let mut out = summary(v, repo.key(v)?, &repo, &state);
            if op != "status" {
                if repo.legacy.contains(v) {
                    return Err(fault("E_POLICY","use the original compiler for historical verification or ws upgrade DIR BASE NEW for a new release"));
                }
                let stats = verify(
                    &repo,
                    &mut state,
                    None,
                    repo.graph.order.clone(),
                    op,
                    session,
                    None,
                    &mut Proofs::new(),
                    None,
                )?;
                out += &format!(",{}", stats.render(&repo.graph, &state));
                if op == "audit" {
                    out += r#","evidence_match":true"#;
                    if repo.policy.owned() {
                        out += r#","signatures_verified":true"#;
                    }
                }
            }
            Ok(out)
        }
        ("body" | "show" | "evidence" | "impact", [name, ..]) if args.len() <= 2 => {
            let v = args.get(1).unwrap_or(&repo.version);
            let state = repo.state(v)?;
            let parts = name.split('.').collect::<Vec<_>>();
            let p = parts[0];
            let u = state.get(p).ok_or_else(unknown)?;
            let ver = quoted(v);
            if op == "evidence" && parts.len() == 1 {
                let record = sized_object(&repo.base, &u.record, RECORD)?;
                let (_, rest) = record.split_once('\n').ok_or_else(corrupted)?;
                let (meta, details) = rest.split_once('\n').ok_or_else(corrupted)?;
                let mut out = format!(
                    r#""version":{ver},"package":{},"evidence_id":{},"value":{},{meta}"#,
                    quoted(p),
                    quoted(&u.record),
                    u.value
                );
                if u.value.has_fields() {
                    out += &format!(r#","outputs":{}"#, u.value.outputs())
                }
                if !crate::compact() {
                    out += &format!(",{details}")
                }
                return Ok(out);
            }
            let local = sources(&repo, &state, p)?;
            let src = parts
                .get(1)
                .map(|m| local.get(*m).ok_or_else(unknown))
                .transpose()?;
            let body = parts
                .get(2)
                .map(|f| crate::patch::read_body(src.ok_or_else(unknown)?, f))
                .transpose()?;
            match (op, parts.len()) {
                ("show", 2) => Ok(format!(
                    r#""version":{ver},"module":{},"source":{}"#,
                    quoted(name),
                    quoted(src.ok_or_else(unknown)?)
                )),
                ("body", 3) => Ok(format!(
                    r#""version":{ver},"function":{},"body":{}"#,
                    quoted(name),
                    quoted(body.ok_or_else(unknown)?)
                )),
                ("impact", 1..=3) => {
                    let touched = repo.graph.closure(Some(p))?;
                    Ok(format!(
                        r#""version":{ver},"packages":{},"affected":{}"#,
                        touched.len(),
                        list(&touched)
                    ))
                }
                _ => Err(usage()),
            }
        }
        _ => Err(usage()),
    }
}
