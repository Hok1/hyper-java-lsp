from pathlib import Path
def change(path, *pairs):
    p=Path("src/"+path+".rs")
    s=p.read_text()
    for old,new in pairs:
        assert old in s,old
        s=s.replace(old,new)
    p.write_text(s)
change("lib", ("#[cfg(test)]\nmod route_probe;", "pub mod route_probe;"))
change("route_probe",("pub(crate)", "pub"),("fn walk(",'''pub fn stages()->BTreeMap<&'static str,u64> {STAGES.with(|m|std::mem::take(&mut *m.borrow_mut()))}
fn walk('''))
change("adapter/hosted/shared",("#[cfg(test)]",""),("let mut unit = crate::java::from_tree(&tree, text);",'''let mut unit = {let _timer=crate::route_probe::start("unit");crate::java::from_tree(&tree,text)};'''))
change("adapter/hosted",("#[cfg(test)]\n        ",""),("let query_timer =",'''println!("RESIDENT files={} sites={} with_sites={}", state.engine.files.len(), state.engine.files.values().map(|u|u.sites.len()).sum::<usize>(), state.engine.files.values().filter(|u|!u.sites.is_empty()).count());
let query_timer ='''))
