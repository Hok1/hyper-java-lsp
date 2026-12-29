//! Offline Java navigation. Host-authorized sources are consumed one at a time.
//! JavaProvider is the shared Core entry. Provider retains standalone JSON compatibility.
mod java;
mod mybatis;
use java::parse;
use mybatis::mapper;
mod config;
pub use config::supported as is_application_config;
mod adapter;
mod maven;
pub use adapter::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};
#[derive(Clone, Serialize, Deserialize)]
struct Site {
    #[serde(deserialize_with = "java_kind")]
    kind: SiteKind,
    name: String,
    owner: std::sync::Arc<str>,
    line: u32,
    col: u32,
    end: u32,
    call: bool,
    args: Box<[String]>,
}
#[derive(Serialize, Deserialize)]
struct Span {
    line: u32,
    col: u32,
    end: u32,
}
#[derive(Serialize, Deserialize)]
struct ChainStep {
    name: String,
    arity: usize,
    argument: Option<String>,
}
#[derive(Default, Serialize, Deserialize)]
struct Unit {
    // XML units bypass the shared Java source codec.
    #[serde(skip)]
    xml_selects: Vec<(usize, bool)>,
    #[serde(skip)]
    xml_aliases: Option<Box<mybatis::Aliases>>,
    // Site, first cursor byte, exclusive end, argument ordinal.
    arguments: Vec<(usize, usize, usize, usize)>,
    top_level: Vec<(usize, bool)>,
    self_calls: Vec<usize>,
    inheritable: Vec<usize>,
    syntax_gap: bool,
    // Negative evidence only. An erased argument spelling cannot prove
    // widening if a type variable or conflicting import can mask its name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    conflicting_imports: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    masked_args: Vec<(u32, u32)>,
    competing_imports: std::collections::BTreeMap<usize, Vec<String>>,
    uses: std::collections::BTreeMap<String, Vec<Span>>,
    builders: Vec<String>,
    nested: Vec<(usize, usize, String, String)>,
    base: std::collections::BTreeMap<String, String>,
    chains: std::collections::BTreeMap<usize, Vec<ChainStep>>,
    types: Vec<(usize, String)>,
    // Sorted scoped site indices and whether the written owner is unmasked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    qualified_generic_sites: Vec<(usize, bool)>,
    // Only present on units with scoped generic declarations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wildcard_scopes: Vec<String>,
    beans: std::collections::BTreeMap<usize, Bean>,
    injections: std::collections::BTreeMap<usize, (String, Option<String>)>,
    #[serde(with = "accessor_map")]
    accessors: std::collections::BTreeMap<(String, String, usize), String>,
    routes: Vec<Route>,
    sites: Vec<Site>,
    parents: std::collections::BTreeMap<String, Vec<String>>,
}
#[derive(Serialize, Deserialize)]
struct Route {
    dynamic: bool,
    method: String,
    path: String,
    line: usize,
    col: usize,
    end: usize,
}
fn children(n: Node) -> Vec<Node> {
    n.named_children(&mut n.walk()).collect()
}
fn field<'a>(n: Node<'a>, key: &str) -> Option<Node<'a>> {
    n.child_by_field_name(key)
}
impl Unit {
    // Sorted by site index during extraction; avoid per-file hash table allocation.
    fn type_at(&self, index: usize) -> Option<&String> {
        self.types
            .binary_search_by_key(&index, |(i, _)| *i)
            .ok()
            .map(|i| &self.types[i].1)
    }
}
#[derive(Serialize, Deserialize)]
struct Bean {
    name: String,
    primary: bool,
    ty: String,
}
fn annotation_string(n: Node, s: &str, keys: &[&str]) -> Option<String> {
    let modifiers = n.named_child(0).filter(|m| m.kind() == "modifiers")?;
    for a in children(modifiers) {
        if field(a, "name")
            .is_some_and(|v| keys.contains(&s[v.byte_range()].rsplit('.').next().unwrap()))
            && let Some(args) = field(a, "arguments")
        {
            for arg in children(args) {
                let value = if arg.kind() == "element_value_pair" {
                    if !field(arg, "key")
                        .is_some_and(|v| matches!(&s[v.byte_range()], "value" | "name" | "prefix"))
                    {
                        continue;
                    }
                    field(arg, "value").unwrap_or(arg)
                } else {
                    arg
                };
                if value.kind() == "string_literal" {
                    return Some(s[value.byte_range()].trim_matches('"').into());
                }
            }
        }
    }
    None
}
fn annotated(n: Node, s: &str, keys: &[&str]) -> bool {
    n.named_child(0)
        .filter(|m| m.kind() == "modifiers")
        .is_some_and(|m| {
            children(m).into_iter().any(|a| {
                field(a, "name")
                    .is_some_and(|v| keys.contains(&s[v.byte_range()].rsplit('.').next().unwrap()))
            })
        })
}
impl Site {
    fn accepts(&self, call: &Site, siblings: &[Site]) -> bool {
        if self.args.len() != call.args.len() {
            return false;
        }
        let mut boxed = false;
        for (param, arg) in self.args.iter().zip(&call.args) {
            if param == arg || param == "?" || arg == "?" {
                continue;
            }
            let pair = |a: &str, b: &str| {
                matches!(
                    (a, b),
                    ("Long", "long")
                        | ("Integer", "int")
                        | ("Boolean", "boolean")
                        | ("Double", "double")
                        | ("Float", "float")
                        | ("Short", "short")
                        | ("Byte", "byte")
                        | ("Character", "char")
                )
            };
            if !pair(param, arg) && !pair(arg, param) {
                return false;
            }
            boxed = true;
        }
        !boxed
            || !siblings.iter().any(|m| {
                !m.call && m.owner == self.owner && m.name == self.name && m.args == call.args
            })
    }
}

impl Unit {
    fn type_hit(&self, line: usize, col: usize) -> Option<Site> {
        for (ty, spans) in &self.uses {
            if let Some(span) = spans.iter().find(|v| {
                v.line as usize == line && (v.col as usize..v.end as usize).contains(&col)
            }) {
                return Some(Site {
                    kind: "type",
                    owner: ty.as_str().into(),
                    name: ty.rsplit('.').next()?.into(),
                    line: span.line,
                    col: span.col,
                    end: span.end,
                    call: true,
                    args: Box::default(),
                });
            }
        }
        None
    }
}

impl Unit {
    // Keep repeated qualified names shared only inside their owning file.
    fn compact(&mut self) {
        let mut owners = std::collections::HashSet::new();
        for site in &mut self.sites {
            if let Some(existing) = owners.get(&site.owner) {
                site.owner = std::sync::Arc::clone(existing);
            } else {
                owners.insert(site.owner.clone());
            }

            site.name.shrink_to_fit();
        }
        for (_, name) in &mut self.types {
            name.shrink_to_fit()
        }
        self.self_calls.shrink_to_fit();
        self.inheritable.shrink_to_fit();
        self.sites.shrink_to_fit();
        self.types.shrink_to_fit();
    }
}

// Only decode known Java and MyBatis site kinds. Never intern arbitrary strings.
type SiteKind = &'static str;
// Append only: section v1 stores the position in this table.
const SITE_KINDS: &[SiteKind] = &[
    "class",
    "interface",
    "record",
    "enum",
    "field",
    "parameter",
    "constructor",
    "method",
    "type",
    "property",
    "sql",
    "statement",
    "resultMap",
];
fn java_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    let k = String::deserialize(d)?;
    SITE_KINDS
        .iter()
        .copied()
        .find(|s| *s == k)
        .ok_or_else(|| serde::de::Error::custom("unknown site kind"))
}
mod accessor_map {
    use super::*;
    type Key = (String, String, usize);
    type Map = std::collections::BTreeMap<Key, String>;
    pub fn serialize<S: serde::Serializer>(v: &Map, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(v.iter())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Map, D::Error> {
        Ok(Vec::<(Key, String)>::deserialize(d)?.into_iter().collect())
    }
}
#[cfg(test)]
mod route_probe;

#[link(name="kernel32")]
unsafe extern "system" {
 fn K32GetProcessMemoryInfo(p:isize,b:*mut u64,n:u32)->i32;
}
pub fn meter(tag:&str){
 let mut b=[0u64;12]; b[0]=96;
 assert_ne!(unsafe{K32GetProcessMemoryInfo(-1,b.as_mut_ptr(),96)},0);
 println!("STAGE {tag} private_ws={} ws={} private_bytes={} peak_ws={}",b[10],b[2],b[9],b[1]);
}
