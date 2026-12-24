//! A reproducible demo runs the public release workflow with bundled sources.
use crate::{ioerr, quoted, store::Repo, Res};
use std::{fs, path::Path};
pub fn create(path: &Path) -> Res<String> {
    fs::create_dir(path).map_err(ioerr)?;
    let fix = path.join("fix");
    fs::create_dir(&fix).map_err(ioerr)?;
    for (name, data) in [
        ("app.deep", include_str!("../examples/start/app.deep")),
        ("front.deep", include_str!("../examples/start/front.deep")),
        ("back.deep", include_str!("../examples/start/back.deep")),
        ("checks.deep", include_str!("../examples/start/checks.deep")),
        ("fix/front.deep", include_str!("../examples/fix/front.deep")),
        ("fix/back.deep", include_str!("../examples/fix/back.deep")),
    ] {
        fs::write(path.join(name), data).map_err(ioerr)?
    }
    Repo::init(path, "1.2.1")?;
    let mut r = Repo::open(path)?;
    let mut steps = vec![r.command("run", &[])?];
    for (base, new, name) in [
        ("1.2.1", "1.2.2", "front.deep"),
        ("1.2.2", "1.2.3", "back.deep"),
    ] {
        let file = fix.join(name).to_string_lossy().into_owned();
        steps.push(r.command("commit", &[base.into(), new.into(), file])?);
    }
    steps.push(r.command(
        "rollback",
        &[
            "1.2.3".into(),
            "1.2.4".into(),
            "1.2.1".into(),
            "front".into(),
        ],
    )?);
    let rows = steps
        .iter()
        .map(|s| format!("{{{s}}}"))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "\"project\":{},\"steps\":[{rows}]",
        quoted(&path.to_string_lossy())
    ))
}
