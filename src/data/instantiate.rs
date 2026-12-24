//! Expand a finite set of named generic records before assigning type IDs.
//! The frozen input still contains the templates and the exact arguments.
use super::*;
use std::collections::BTreeSet;

pub(super) fn expand<'a>(decls: &'a [Decl], inputs: &Sources) -> DResult<Cow<'a, [Decl]>> {
    if !decls
        .iter()
        .any(|d| matches!(d.def, Def::Template(..) | Def::Instance(..)))
    {
        return Ok(Cow::Borrowed(decls));
    }
    let mut templates = Map::new();
    let mut concrete = BTreeSet::new();
    for d in decls {
        match &d.def {
            Def::Template(params, fields) => {
                if matches!(
                    d.name.as_str(),
                    "Text" | "Pair" | "native" | "Option" | "Result" | "Map" | "List"
                ) || inputs.contains_key(&d.name)
                    || templates
                        .insert(d.name.as_str(), (params, fields))
                        .is_some()
                {
                    return Err(
                        bad(format!("duplicate or reserved template '{}'", d.name)).at(&d.module)
                    );
                }
            }
            _ => {
                concrete.insert(d.name.as_str());
            }
        }
    }
    let valid =
        |name: &str| matches!(name, "I64" | "Bool" | "Pair" | "Text") || concrete.contains(name);
    let mut output = Vec::with_capacity(decls.len());
    for d in decls {
        let fail = |msg: &str| bad(format!("{}: {msg}", d.name)).at(&d.module);
        match &d.def {
            Def::Template(params, fields) => {
                if concrete.contains(d.name.as_str()) {
                    return Err(fail("a template cannot also be a concrete type"));
                }
                let mut names = BTreeSet::new();
                for (field, ty) in fields {
                    if !names.insert(field) {
                        return Err(fail("duplicate template field"));
                    }
                    if !params.contains(ty) && !valid(ty) {
                        return Err(fail("unknown field type in template"));
                    }
                }
                if params.iter().any(|p| !fields.iter().any(|(_, t)| t == p)) {
                    return Err(fail("unused template type parameter"));
                }
            }
            Def::Instance(name, args) => {
                let (params, fields) = templates
                    .get(name.as_str())
                    .ok_or_else(|| fail("unknown record template"))?;
                if params.len() != args.len() {
                    return Err(fail("wrong number of template arguments"));
                }
                if !args.iter().all(|arg| valid(arg)) {
                    return Err(fail("expected named, concrete type arguments"));
                }
                let fields = fields
                    .iter()
                    .map(|(field, ty)| {
                        let value = params.iter().position(|p| p == ty).map_or(ty, |i| &args[i]);
                        (field.clone(), value.clone())
                    })
                    .collect();
                output.push(Decl {
                    def: Def::Record(fields),
                    ..d.clone()
                });
            }
            _ => output.push(d.clone()),
        }
    }
    Ok(Cow::Owned(output))
}
