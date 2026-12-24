//! Observe only successful checks in the reference VM. Publication requires
//! matching native execution. Reset observation on every evaluation, including
//! failed previews. Source positions are from the remapped active variant.
use crate::{bytecode::Code, list, model::Pos, quoted};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};
type Hits = BTreeMap<String, BTreeSet<(&'static str, usize, usize)>>;
thread_local! {static OBSERVED:RefCell<Option<Hits>>=const{RefCell::new(None)};}
pub struct Scope;
impl Scope {
    pub fn start(active: bool) -> Self {
        OBSERVED.with(|h| *h.borrow_mut() = active.then(BTreeMap::new));
        Scope
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        OBSERVED.with(|h| *h.borrow_mut() = None);
    }
}
pub fn hit(name: &str, code: &'static str, pos: Pos) {
    OBSERVED.with(|h| {
        if let Some(map) = h.borrow_mut().as_mut() {
            let key = (code, pos.line, pos.col);
            if let Some(sites) = map.get_mut(name) {
                sites.insert(key);
            } else {
                map.insert(name.to_string(), BTreeSet::from([key]));
            }
        }
    });
}
pub fn record(
    program: &BTreeMap<String, &Code>,
    tests: &[String],
    ranges: &[String],
    fuel: u64,
) -> String {
    OBSERVED.with(|state|{
        let state=state.borrow();
        let hits=state.as_ref().expect("only verified projects produce release records");
        let(mut total,mut seen,mut edges)=(0,0,0);
        let mut groups=vec![];
        for(name,code)in program{
            edges+=code.deps.len();
            let mut sites=vec![];
            for(kind,p)in code.checks(){
                total+=1;
                let observed=hits.get(name).is_some_and(|s|s.contains(&(kind,p.line,p.col)));
                if observed{seen+=1}
                let status=if observed{"passed_on_input"}else{"not_observed"};
                let k=match kind{"E_REQUIRES"=>"requires","E_ENSURES"=>"ensures",_=>"assert"};
                sites.push(format!(r#"{{"kind":"{k}","line":{},"column":{},"status":"{status}"}}"#,p.line,p.col));
            }
            if !sites.is_empty(){
                groups.push(format!(r#"{{"function":{},"sites":[{}]}}"#,quoted(name),sites.join(",")))
            }
        }
        // Evidence describes what was verified, not which release built the
        // verifier. The format marker changes only when this record's fields
        // or their meaning change, so later compilers with the same semantics
        // can reproduce and audit it. Bytecode caches key on compiler sources
        // and still invalidate across releases independently.
        let summary=format!(r#""evidence":{},"backend":"verify","type_check":"passed","tests_status":"passed","proof":"not_proven","functions":{},"edges":{},"test_count":{},"site_count":{total},"observed":{seen},"not_observed":{},"sweep_count":{},"fuel_used":{fuel}"#,
            1,program.len(),edges,tests.len(),total-seen,ranges.len());
        let details=format!(r#""tests":{},"sweeps":[{}],"obligations":[{}]"#,list(tests),ranges.join(","),groups.join(","));
        format!("{summary}\n{details}")
    })
}
