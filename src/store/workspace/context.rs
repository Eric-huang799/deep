use super::*;
pub(super) fn context(repo: &Project, target: &str, version: Option<&str>) -> Res<String> {
    let v = version.unwrap_or(&repo.version);
    let state = repo.state(v)?;
    let (package, name) = target.split_once('.').ok_or_else(usage)?;
    if !state.contains_key(package) {
        return Err(unknown());
    }
    let mut local = sources(repo, &state, package)?;
    let deps = &repo.graph.deps[package];
    if !deps.is_empty() {
        local.insert("deps".into(), bridge(deps, &state));
    }
    let touched = repo.graph.closure(Some(package))?;
    let mut w = crate::worker::Worker::new()?;
    w.ask(b'P', &local)?;
    let result = w.request(b'X', &local, &[name.into()])?;
    Ok(format!(
        r#""version":{},"package":{},"affected_packages":{},{result}"#,
        quoted(v),
        quoted(package),
        list(&touched)
    ))
}
