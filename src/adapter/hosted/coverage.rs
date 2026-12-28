//! Contract tests for a future Core-owned, verified method candidate row.
//! This module has no production storage, protocol or authorization role.
use super::{Operation, Unit, method_target};
use std::collections::{BTreeMap, BTreeSet};

#[derive(serde::Serialize, serde::Deserialize)]
struct Proof {
    declarations: BTreeSet<String>,
    references: BTreeSet<String>,
    types: BTreeSet<String>,
    syntax_gap: bool,
    parents: BTreeMap<String, Vec<String>>,
    base: BTreeMap<String, String>,
}

impl Proof {
    fn extract(unit: &Unit) -> Self {
        let mut row = Self {
            declarations: BTreeSet::new(),
            references: BTreeSet::new(),
            types: BTreeSet::new(),
            syntax_gap: unit.syntax_gap,
            parents: unit.parents.clone(),
            base: unit.base.clone(),
        };
        for site in &unit.sites {
            if !site.call {
                row.declarations.insert(site.name.clone());
            }
            row.references.insert(site.name.clone());
            if matches!(site.kind, "class" | "interface" | "record" | "enum") {
                row.types.insert(site.owner.to_string());
            }
        }
        row.declarations
            .extend(unit.accessors.keys().map(|(_, key, _)| key.clone()));
        row
    }

    // None requests the full authorized row, not a negative answer.
    fn negative(&self, name: &str, owner: &str, op: Operation) -> Option<Unit> {
        let possible = match op {
            Operation::Definition | Operation::Implementation => self.declarations.contains(name),
            Operation::References => self.references.contains(name) || self.types.contains(owner),
            _ => true,
        };
        if possible {
            return None;
        }
        let mut out = Unit {
            syntax_gap: self.syntax_gap,
            ..Unit::default()
        };
        if op == Operation::Implementation {
            out.parents.clone_from(&self.parents);
            out.base.clone_from(&self.base);
        }
        Some(out)
    }
}

#[test]
fn every_negative_matches_the_full_solver_input() {
    use Operation::*;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .unwrap();
    for (source, name, owner, op, need_full) in [
        (
            "package p; @lombok.Data class Clock {long time;}",
            "getTime",
            "p.Clock",
            Definition,
            true,
        ),
        (
            "package p; class Clock {}",
            "getTime",
            "p.Clock",
            References,
            true,
        ),
        (
            "package q; class Clock {}",
            "getTime",
            "p.Clock",
            References,
            false,
        ),
        (
            "package p; interface Bridge<T> extends Base<T> {}",
            "getTime",
            "p.Clock",
            Implementation,
            false,
        ),
        (
            "class A {void go(){c.getTime();}}",
            "getTime",
            "p.Clock",
            References,
            true,
        ),
        (
            "class A {void go(){c.getTime();}}",
            "getTime",
            "p.Clock",
            Definition,
            false,
        ),
        ("class Broken {", "getTime", "p.Clock", Definition, false),
        (
            "class A {long getTime(long i){return i;}}",
            "getTime",
            "p.Clock",
            Implementation,
            true,
        ),
        (
            "import static a.Clock.getTime; import static b.Clock.getTime; class A {long f(){return getTime();}}",
            "getTime",
            "a.Clock",
            References,
            true,
        ),
        ("class A {}", "other", "p.Clock", WorkspaceSymbol, true),
    ] {
        let unit = crate::java::parse(&mut parser, source);
        let row: Proof =
            serde_json::from_slice(&serde_json::to_vec(&Proof::extract(&unit)).unwrap()).unwrap();
        let negative = row.negative(name, owner, op);
        assert_eq!(negative.is_none(), need_full, "{source} {op:?}");
        if let Some(projected) = negative {
            let target = |u| serde_json::to_vec(&method_target(u, name, owner, op)).unwrap();
            assert_eq!(target(unit), target(projected), "{source} {op:?}");
        }
    }
}
