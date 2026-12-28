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

#[test]
#[ignore = "requires the authorized Hadoop manifest from docs/hadoop-replay.md"]
fn hadoop_method_coverage() {
    use Operation::*;
    let root = std::fs::canonicalize("target/real/hadoop").unwrap();
    let manifest = std::fs::read_to_string("target/real/hadoop.txt").unwrap();
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .unwrap();
    let mut inputs = BTreeSet::new();
    let mut needed = [0usize; 3];
    let mut sizes = [0usize; 3];
    let mut gaps = 0;
    let mut edges = 0;
    let mut candidates = 0;
    let mut peak = 0;
    for rel in manifest.lines().filter(|p| p.ends_with(".java")) {
        let path = root.join(rel).canonicalize().unwrap();
        assert!(path.starts_with(&root) && inputs.insert(path.clone()));
        let text = std::fs::read_to_string(path).unwrap();
        let unit = crate::java::parse(&mut parser, &text);
        let bytes = serde_json::to_vec(&Proof::extract(&unit)).unwrap();
        let row: Proof = serde_json::from_slice(&bytes).unwrap();
        candidates += bytes.len();
        peak = peak.max(bytes.len());
        gaps += usize::from(row.syntax_gap);
        edges += usize::from(!row.parents.is_empty() || !row.base.is_empty());
        let name = "getTime";
        let owner = "org.apache.hadoop.yarn.util.Clock";
        let full = serde_json::to_vec(&unit).unwrap();
        for (i, op) in [Definition, Implementation, References]
            .into_iter()
            .enumerate()
        {
            match row.negative(name, owner, op) {
                None => {
                    needed[i] += 1;
                    sizes[i] += text.len();
                }
                Some(projected) => {
                    let baseline = serde_json::from_slice(&full).unwrap();
                    let target =
                        |u| serde_json::to_vec(&method_target(u, name, owner, op)).unwrap();
                    assert!(target(baseline) == target(projected), "{rel} {op:?}");
                }
            }
        }
    }
    println!(
        "COVERAGE java={} needed={needed:?} source_bytes={sizes:?} gap_files={gaps} edge_files={edges} json_bytes={candidates} max_row={peak}",
        inputs.len()
    );
    assert_eq!(inputs.len(), 11992);
    assert!(needed.iter().all(|&n| n > 0 && n < inputs.len()));
}
