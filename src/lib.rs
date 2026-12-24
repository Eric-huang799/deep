//! Deep 0.12.0 — command-line controller. The guest has no filesystem opcodes.
mod api;
mod assurance;
mod bytecode;
mod coverage;
mod data;
mod digest;
mod engine;
mod history_index;
mod inspect;
mod model;
mod owner;
mod patch;
mod proof;
pub use api::{Job, Reply, Repository};
mod parser;
mod sandbox;
mod store;
mod worker;
use std::{
    collections::BTreeMap,
    env,
    io::{self, BufRead, Read, Write},
    path::Path,
    time::Instant,
};
type Sources = BTreeMap<String, String>;
type Res<T> = Result<T, String>;
const MAX_FILE: usize = 256 * 1024;
const MAX_INPUT: usize = 512 * 1024;
const MAX_MODULES: usize = 64;
static BACKEND: std::sync::OnceLock<engine::Backend> = std::sync::OnceLock::new();
thread_local! { static COMPACT:std::cell::Cell<bool> = const {std::cell::Cell::new(false)}; }
thread_local! {
    static SELECTED: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
    static ADVISORY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn compact() -> bool {
    COMPACT.get()
}
pub(crate) fn selected() -> Option<Vec<String>> {
    SELECTED.with(|s| s.borrow().clone())
}
// One --select value: comma-separated package names. Shared by the CLI and
// by workspace sessions, which accept --select on every input line.
pub(crate) fn selection(value: &str) -> Option<Vec<String>> {
    let list: Vec<String> = value.split(',').map(str::to_owned).collect();
    if list.is_empty()
        || list.iter().any(|p| {
            p.is_empty()
                || p.len() > 128
                || p.as_bytes()[0].is_ascii_digit()
                || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    {
        return None;
    }
    let mut unique: Vec<String> = Vec::new();
    for p in list {
        if !unique.contains(&p) {
            unique.push(p)
        }
    }
    Some(unique)
}
pub(crate) fn with_selection<T>(list: Option<Vec<String>>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Vec<String>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SELECTED.with(|s| *s.borrow_mut() = self.0.take());
        }
    }
    let previous = SELECTED.with(|s| s.replace(list));
    let _restore = Restore(previous);
    f()
}
// Receipt projection: --select limits package maps to the named packages.
// Counts, the root value and every diagnostic stay complete.
pub(crate) fn is_selected(package: &str) -> bool {
    SELECTED.with(|s| match &*s.borrow() {
        Some(list) => list.iter().any(|p| p == package),
        None => true,
    })
}
fn with_format<T>(compact: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            COMPACT.set(self.0);
        }
    }
    let _restore = Restore(COMPACT.replace(compact));
    f()
}
const HELP: &str = "Deep 0.12.0 | versioned pure functions, acceptance checks and signed baselines
  deep [--compact] [--backend verify|native|vm] [--select PKG[,PKG]] [--advisory] COMMAND ...  (default: verify)
  --compact replaces success details with counts, preserving full diagnostics
  --select limits workspace outputs/values/validated to the named packages
  --advisory keeps exit 0 for an unproved 'prove'; the receipt still says proved:false
  deep sandbox                         Inspect the restricted worker
  deep guarantees                      Machine-readable no-interference guarantees
  deep run FILE.deep                  Execute MODULE.main()
  deep call FILE.deep FUNC [ARGS...]  Call a function with I64, Bool, Pair (a,b) or text:VALUE
  deep prove FILE.deep FN            Static contract obligations (exit 1 unless proved; --advisory queries)
  deep prove DIR MOD.FN [VERSION]
  deep invoke DIR VERSION MOD.FN [ARG...]  Evaluate a release, use text: for Text input
  deep pkg lock|check|tree DIR       Offline source packages
  deep pkg build DIR NEW_DIR VERSION [--owner PUB]
  deep task DIR VERSION MOD.FN INPUT NEW_OUTPUT [JOBS]    Parallel Text -> JSONL
  deep fold DIR VERSION MOD.FN INPUT NEW_STATE [PREVIOUS_STATE]
  deep stream DIR VERSION MOD.FN      One UTF-8 input line per call, one JSON reply
  deep context DIR MOD.FN [VERSION]   Compact signature, body, dependencies and checks
  deep ws context DIR PKG.MOD.FN [VERSION]
  deep ws policy DIR [VERSION]
  deep ws propose DIR SIGNER.pub PROPOSAL OP BASE NEW ...
  deep ws apply DIR SIGNER.pub SIGNATURE OP BASE NEW ...
  deep check FILE.deep                Compile without executing
  deep demo NEW_DIR                   Create and verify four sample releases
  deep init DIR LABEL [--owner PUB]   Freeze checks and optionally pin an owner key
  deep run DIR [VERSION]              Execute a released snapshot
  deep show DIR MODULE [VERSION]      Read an exact module from a release
  deep try DIR BASE PATCH.deep ...    Validate without publishing
  deep commit DIR BASE NEW PATCH.deep ...
  deep rollback DIR BASE NEW OLD [MODULE|MODULE.FUNCTION]
  deep body DIR MODULE.FUNCTION [VERSION]
  deep try-patch DIR BASE MODULE.FUNCTION BODY_FILE
  deep patch DIR BASE NEW MODULE.FUNCTION BODY_FILE
  deep merge DIR BASE NEW MODULE.FUNCTION BODY_FILE
  deep [ws] checkpoint DIR
  deep [ws] index-info DIR [--full]
  deep ws [--no-cache|--disk-cache] COMMAND ...
  deep ws task DIR VERSION PKG.MOD.FN INPUT NEW_OUTPUT [JOBS]
  deep ws fold DIR VERSION PKG.MOD.FN INPUT NEW_STATE [PREVIOUS_STATE]
  deep ws serve DIR                  Persistent workspace session
  deep ws batch DIR BASE NEW PLAN    Publish a set of function bodies together
  deep ws lock|check-lock DIR\n  deep ws init DIR LABEL [--locked] [--owner PUB]\n  deep ws upgrade DIR BASE NEW [--owner PUB]         Recheck a 0.4.1, 0.5.0 or 0.6.0 workspace
  deep ws run|audit|status|rebuild DIR [VERSION]
  deep ws impact DIR PACKAGE[.MODULE.FUNCTION]
  deep ws evidence DIR PACKAGE [VERSION]
  deep ws show|body DIR PACKAGE.MODULE[.FUNCTION] [VERSION]
  deep ws try-patch DIR BASE PACKAGE.MODULE.FUNCTION FILE
  deep ws patch|merge|replace DIR BASE NEW PACKAGE.MODULE[.FUNCTION] FILE
  deep ws rollback DIR BASE NEW OLD [PACKAGE[.MODULE[.FUNCTION]]]
  deep ws export DIR VERSION NEW_DIR
  deep ws log DIR
  deep policy DIR [VERSION]           Inspect the applicable baseline and owner
  deep propose DIR BASE NEW SOURCE_DIR PROPOSAL
  deep rebaseline DIR BASE NEW SOURCE_DIR SIGNATURE
  deep propose-lift DIR BASE NEW OLD MODULE PROPOSAL
  deep unrevoke DIR BASE NEW OLD MODULE SIGNATURE
  deep evidence DIR [VERSION]          Release checks, coverage and proof status
  deep audit DIR [VERSION]             Replay and compare the recorded evidence
  deep impact DIR MODULE.FUNCTION [VERSION]
  deep probe DIR MODULE.FUNCTION MIN MAX [MIN2 MAX2]
  deep log DIR
  deep export DIR VERSION NEW_DIR
  deep revoke DIR VERSION MODULE      Revoke an inactive module's exact source hash
  deep serve DIR                      Warm session, one command per line, omit DIR
  serve accepts --compact or --full before each command\n  deep --version
Project files use app.main() and checks.test_*() -> Bool. Run 'quit' to end a session.";
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c < ' ' || matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}') => {
                out += &format!("\\u{:04x}", c as u32)
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
// Text leaves use one token per value. Percent bytes keep whitespace and the
// field separator out of the token, so state lines and wire values stay
// unambiguous for any UTF-8 text.
pub(crate) fn pct_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}
pub(crate) fn pct_decode(text: &str) -> Option<String> {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'A'..=b'F' => Some(b - b'A' + 10),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex(*bytes.get(i + 1)?)?;
            let lo = hex(*bytes.get(i + 2)?)?;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
fn list(s: &[String]) -> String {
    format!(
        "[{}]",
        s.iter().map(|n| quoted(n)).collect::<Vec<_>>().join(",")
    )
}
fn fault(code: &str, msg: impl AsRef<str>) -> String {
    format!(
        "{{\"ok\":false,\"code\":{},\"message\":{}}}",
        quoted(code),
        quoted(msg.as_ref())
    )
}
fn usage() -> String {
    fault(
        "E_USAGE",
        "check argument count and command; see deep --help",
    )
}
fn require_dual() -> Res<()> {
    if BACKEND.get().copied().unwrap_or_default() != engine::Backend::Verify {
        return Err(fault("E_POLICY", "publishing requires --backend verify"));
    }
    Ok(())
}
fn ioerr(e: io::Error) -> String {
    fault("E_IO", e.to_string())
}
fn diagnostic(e: model::Error) -> String {
    fn arguments(values: &[model::Value]) -> String {
        values
            .iter()
            .map(model::Value::json)
            .collect::<Vec<_>>()
            .join(",")
    }
    let mut out = format!(
        r#"{{"ok":false,"code":{},"context":{},"line":{},"column":{},"message":{}"#,
        quoted(e.code),
        quoted(&e.context),
        e.pos.line,
        e.pos.col,
        quoted(&e.message)
    );
    if let Some(w) = e.witness {
        out += &format!(
            r#","counterexample":{{"function":{},"args":[{}],"result":{}}}"#,
            quoted(&e.context),
            arguments(&w.args),
            w.result.map(|v| v.json()).unwrap_or_else(|| "null".into())
        );
    }
    if let Some((name, args)) = e.probe {
        out += &format!(
            r#","probe":{{"function":{},"args":[{}]}}"#,
            quoted(&name),
            arguments(&args)
        );
    }
    if let Some(hint) = e.hint {
        out += &format!(r#","hint":{}"#, quoted(&hint));
    }
    out.push('}');
    out
}
fn show(r: Res<String>, start: Instant) -> bool {
    // An unproved 'prove' receipt remains fully readable, but it is not a
    // success: scripts and agents must not infer a proof from exit status or
    // from the top-level "ok". --advisory is the explicit query mode.
    let failed_proof = r
        .as_ref()
        .ok()
        .is_some_and(|fields| fields.contains("\"proved\":false"));
    let ok = r.is_ok() && !(failed_proof && !ADVISORY.get());
    let s = match r {
        Ok(fields) if compact() => format!("{{\"ok\":{ok},{fields}}}"),
        Ok(fields) => format!(
            "{{\"ok\":{ok},{fields},\"elapsed_us\":{}}}",
            start.elapsed().as_micros()
        ),
        Err(e) => e,
    };
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{s}");
    let _ = out.flush();
    ok
}
fn words(line: &str) -> Res<Vec<String>> {
    let mut parts = Vec::new();
    let mut s = String::new();
    let mut quote = false;
    for c in line.chars() {
        if c == '"' {
            quote = !quote
        } else if c.is_whitespace() && !quote {
            if !s.is_empty() {
                parts.push(std::mem::take(&mut s))
            }
        } else {
            s.push(c)
        }
    }
    if !s.is_empty() {
        parts.push(s)
    }
    if quote {
        return Err(usage());
    }
    Ok(parts)
}
// Incoming text is always an argument. It never enters the command parser.
fn stream(path: &Path, v: &str, f: &str) -> Res<String> {
    let mut repo = store::Repo::open(path)?;
    let mut input = io::stdin().lock();
    let mut count = 0;
    let mut rejected = 0;
    loop {
        let mut line = String::new();
        let read = input
            .by_ref()
            .take(4099)
            .read_line(&mut line)
            .map_err(ioerr)?;
        if read == 0 {
            break;
        }
        if read > 4098 {
            return Err(fault("E_LIMIT", "stream line exceeds 4096 UTF-8 bytes"));
        }
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        let start = Instant::now();
        let result = repo.command("invoke", &[v.into(), f.into(), format!("text:{line}")]);
        count += 1;
        let stop = result
            .as_ref()
            .err()
            .is_some_and(|s| s.contains("\"code\":\"E_STALE\""));
        if !show(result, start) {
            rejected += 1;
        }
        if stop {
            break;
        }
    }
    Ok(format!(
        r#""session":"closed","rows":{count},"rejected":{rejected}"#
    ))
}
fn serve(path: &Path) -> Res<String> {
    let mut repo = store::Repo::open(path)?;
    let mut input = io::stdin().lock();
    loop {
        let mut line = String::new();
        let n = input
            .by_ref()
            .take(65537)
            .read_line(&mut line)
            .map_err(ioerr)?;
        if n > 65536 {
            return Err(fault("E_LIMIT", "session line exceeds 64 KiB"));
        }
        if n == 0 || line.trim() == "quit" {
            return Ok("\"session\":\"closed\"".into());
        }
        if line.trim().is_empty() {
            continue;
        }
        let start = Instant::now();
        let mut style = compact();
        let mut quit = false;
        let result = words(line.trim()).and_then(|mut args| {
            match args.first().map(String::as_str) {
                Some("--compact") => {
                    style = true;
                    args.remove(0);
                }
                Some("--full") => {
                    style = false;
                    args.remove(0);
                }
                _ => (),
            }
            let (op, rest) = args.split_first().ok_or_else(usage)?;
            with_format(style, || match op.as_str() {
                "quit" if rest.is_empty() => {
                    quit = true;
                    Ok(String::from("\"session\":\"closed\""))
                }
                "reload" if rest.is_empty() => {
                    let next = store::Repo::open(path)?;
                    if next.project_id() != repo.project_id() {
                        return Err(fault("E_OWNER", "project identity mismatch"));
                    }
                    repo = next;
                    if compact() {
                        Ok(repo.summary())
                    } else {
                        repo.command("log", &[])
                    }
                }
                "run" | "try" | "commit" | "rollback" | "log" | "show" | "body" | "patch"
                | "merge" | "try-patch" | "policy" | "evidence" | "audit" | "impact" | "probe"
                | "context" | "prove" | "invoke" => repo.command(op, rest),
                _ => Err(usage()),
            })
        });
        if quit {
            COMPACT.set(style);
            return result;
        }
        with_format(style, || show(result, start));
    }
}
// The promises Deep makes to its caller. No network, telemetry or remote
// policy path exists in the binary; tests/guarantees.rs scans the source and
// the dependency list so these statements cannot silently become false.
fn guarantees() -> String {
    format!(
        r#""version":{},"platform":{},"network":false,"telemetry":false,"remote_policy":false,"content_refusal":false,"deterministic":true,"environment_controls":false,"eval":false,"plugins":false,"ffi":false,"shell":false,"code_from_data":false,"child_processes":["self"],"file_writes":"only inside the repository or target directory named by the command","formats":["deep-1","deep-2","deep-3","deep-4","deep-w1","deep-w2","deep-w3","deep-w4","deep-w5","deep-w6"],"evidence_marker":1,"secrets":"read locally, never sent","input":"typed arguments and project files only; values are never interpreted as code""#,
        quoted(env!("CARGO_PKG_VERSION")),
        quoted(std::env::consts::OS)
    )
}
fn cli(a: &[String]) -> Res<String> {
    if a.first().is_some_and(|x| x == "ws") {
        return store::workspace::cli(&a[1..]);
    }
    if a.first().is_some_and(|x| x == "pkg") {
        return store::package(&a[1..]);
    }
    if a == ["guarantees"] {
        return Ok(guarantees());
    }
    if a == ["sandbox"] {
        return Ok(worker::Worker::new()?.info.clone());
    }
    let [cmd, target, args @ ..] = a else {
        return Err(usage());
    };
    let path = Path::new(target);
    if matches!(cmd.as_str(), "init" | "commit" | "rollback" | "demo") {
        require_dual()?
    }
    if (matches!(cmd.as_str(), "run" | "check") && args.is_empty()
        || cmd == "call" && !args.is_empty())
        && !path.try_exists().map_err(ioerr)?
    {
        return Err(fault("E_IO", "input path does not exist"));
    }
    match cmd.as_str() {
        "demo" if args.is_empty() => demo::create(path),
        "prove" if path.is_file() && args.len() == 1 => {
            let (name, s) = store::input(path)?;
            let mut w = worker::Worker::new()?;
            let target = format!("{name}.{}", args[0]);
            w.request(b'F', &Sources::from([(name, s)]), &[target])
        }
        "call" if !args.is_empty() => {
            let (name, s) = store::input(path)?;
            let mut w = worker::Worker::new()?;
            w.request(b'A', &Sources::from([(name, s)]), args)
        }
        "run" | "check" if path.is_file() && args.is_empty() => {
            let (name, s) = store::input(path)?;
            let mut w = worker::Worker::new()?;
            w.ask(
                if cmd == "run" { b'R' } else { b'C' },
                &Sources::from([(name, s)]),
            )
        }
        "init" if args.len() == 1 => store::Repo::init(path, &args[0]),
        "init" if args.len() == 3 && args[1] == "--owner" => store::Repo::init_with(
            path,
            &args[0],
            Some(Path::new(&args[2])),
            &env::current_exe().map_err(ioerr)?,
        ),
        "checkpoint" | "index-info" => store::Repo::index(path, cmd, args),
        "task" | "fold" => store::Repo::open(path)?.file_task(
            cmd,
            args,
            &std::sync::atomic::AtomicBool::new(false),
        ),
        "stream" if args.len() == 2 => stream(path, &args[0], &args[1]),
        "serve" if args.is_empty() => serve(path),
        "run" | "commit" | "try" | "rollback" | "revoke" | "log" | "export" | "show" | "body"
        | "patch" | "merge" | "try-patch" | "propose" | "rebaseline" | "policy"
        | "propose-lift" | "unrevoke" | "evidence" | "audit" | "impact" | "probe" | "context"
        | "prove" | "invoke" => store::Repo::open(path)?.command(cmd, args),
        _ => Err(usage()),
    }
}
mod demo;
#[doc(hidden)]
pub fn cli_entry() {
    let mut a: Vec<String> = env::args().skip(1).collect();
    while a.first().is_some_and(|x| {
        x == "--backend" || x == "--compact" || x == "--select" || x == "--advisory"
    }) {
        if a[0] == "--compact" {
            COMPACT.set(true);
            a.remove(0);
            continue;
        }
        if a[0] == "--advisory" {
            ADVISORY.set(true);
            a.remove(0);
            continue;
        }
        if a[0] == "--select" {
            let value = match a.get(1) {
                Some(value) => value,
                None => {
                    println!("{}", usage());
                    std::process::exit(1)
                }
            };
            let Some(list) = selection(value) else {
                println!("{}", usage());
                std::process::exit(1)
            };
            SELECTED.with(|s| *s.borrow_mut() = Some(list));
            a.drain(..2);
            continue;
        }
        let b = match a.get(1).map(String::as_str) {
            Some("vm") => engine::Backend::Vm,
            Some("native") => engine::Backend::Native,
            Some("verify") => engine::Backend::Verify,
            _ => {
                println!("{}", usage());
                std::process::exit(1)
            }
        };
        if BACKEND.set(b).is_err() {
            println!("{}", usage());
            std::process::exit(1)
        }
        a.drain(..2);
    }
    if a.is_empty() || a == ["-h"] || a == ["--help"] {
        println!("{HELP}");
        return;
    }
    if a == ["--version"] || a == ["-V"] {
        println!("Deep {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if a == ["__worker"] {
        let result = std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(worker::child_loop)
            .expect("worker thread")
            .join();
        if !matches!(result, Ok(Ok(()))) {
            std::process::exit(2)
        }
        return;
    }
    let start = Instant::now();
    if !show(cli(&a), start) {
        std::process::exit(1)
    }
}
