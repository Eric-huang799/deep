//! Run with cargo run --example embed -- .\deep.exe new-directory
use deep::Repository;
use std::path::Path;
fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 {
        return Err("usage: embed DEEP_EXE NEW_DIRECTORY".into());
    }
    let worker = Path::new(&args[1]);
    let dir = Path::new(&args[2]);
    let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    std::fs::create_dir(dir).map_err(|e| e.to_string())?;
    for name in ["app.deep", "billing.deep", "checks.deep"] {
        std::fs::copy(files.join("orders").join(name), dir.join(name))
            .map_err(|e| e.to_string())?;
    }
    let mut repo = Repository::init(dir, worker, "1.2.1", None)?;
    repo.compact(true);
    println!("{}", repo.run(None)?);
    println!(
        "{}",
        repo.patch(
            "1.2.1",
            "1.2.2",
            "billing.pages",
            &files.join("patch/front.body")
        )?
    );
    println!(
        "{}",
        repo.patch(
            "1.2.2",
            "1.2.3",
            "billing.refund",
            &files.join("patch/back.body")
        )?
    );
    println!(
        "{}",
        repo.rollback("1.2.3", "1.2.4", "1.2.1", Some("billing.pages"))?
    );
    Ok(())
}
