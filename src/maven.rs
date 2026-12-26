use std::collections::{HashMap, HashSet};
type Id = (String, String);
#[derive(Default)]
pub(crate) struct Modules(HashMap<String, Module>, HashMap<Id, Model>);
struct Module {
    key: Id,
    compile: Vec<Id>,
    direct: Vec<Id>,
    test: Vec<Id>,
}
type Dependency = (Id, Option<String>, Option<String>);
fn dependencies(root: roxmltree::Node) -> Vec<Dependency> {
    child(root, "dependencies")
        .into_iter()
        .flat_map(|d| d.children())
        .filter(|d| d.has_tag_name("dependency"))
        .filter_map(|d| {
            Some((
                id(d)?,
                child(d, "optional")
                    .and_then(|s| s.text())
                    .map(|s| s.trim().to_owned()),
                child(d, "scope")
                    .and_then(|s| s.text())
                    .map(|v| v.trim().to_owned()),
            ))
        })
        .collect()
}
struct Model {
    deps: Vec<Dependency>,
    managed: Vec<Dependency>,
    parent: Option<Id>,
    properties: HashMap<String, String>,
}
fn expand(raw: &str, vars: &HashMap<String, String>) -> String {
    let mut value = raw.to_owned();
    for _ in 0..16 {
        let Some((_, tail)) = value.split_once("${") else {
            break;
        };
        let Some((key, _)) = tail.split_once('}') else {
            break;
        };
        let Some(next) = vars.get(key) else { break };
        if next.len() + value.len() > 4096 {
            break;
        }
        value = value.replacen(&format!("${{{key}}}"), next, 1);
    }
    value
}
fn child<'a, 'b>(node: roxmltree::Node<'a, 'b>, tag: &str) -> Option<roxmltree::Node<'a, 'b>> {
    node.children().find(|c| c.has_tag_name(tag))
}
fn id(n: roxmltree::Node) -> Option<Id> {
    let group = child(n, "groupId")
        .or_else(|| child(child(n, "parent")?, "groupId"))
        .and_then(|v| v.text())
        .unwrap_or("");
    Some((
        group.trim().into(),
        child(n, "artifactId")?.text()?.trim().into(),
    ))
}
impl Modules {
    pub fn add(&mut self, uri: &str, s: &str) {
        let Ok(xml) = roxmltree::Document::parse(s) else {
            return;
        };
        let root = xml.root_element();
        let Some(key) = id(root) else { return };
        let properties = child(root, "properties")
            .into_iter()
            .flat_map(|p| p.children())
            .filter(|p| p.is_element())
            .filter_map(|p| Some((p.tag_name().name().into(), p.text()?.trim().to_owned())))
            .collect();
        let managed = child(root, "dependencyManagement")
            .map(dependencies)
            .unwrap_or_default();
        self.1.insert(
            key.clone(),
            Model {
                parent: child(root, "parent").and_then(id),
                properties,
                deps: dependencies(root),
                managed,
            },
        );
        self.0.insert(
            uri.trim_end_matches("pom.xml").into(),
            Module {
                key,
                compile: vec![],
                direct: vec![],
                test: vec![],
            },
        );
    }
    pub fn resolve(&mut self) {
        for module in self.0.values_mut() {
            let key = &module.key;
            let mut vars = HashMap::from([
                ("project.groupId".to_owned(), key.0.clone()),
                ("project.artifactId".to_owned(), key.1.clone()),
            ]);
            let mut seen = HashSet::new();
            let mut current = Some(key);
            let mut chain = vec![];
            while let Some(id) = current
                && seen.insert(id)
                && let Some(model) = self.1.get(id)
            {
                for (k, v) in &model.properties {
                    vars.entry(k.clone()).or_insert_with(|| v.clone());
                }
                chain.push(model);
                current = model.parent.as_ref();
            }
            let resolve = |(g, n): &Id| (expand(g, &vars), expand(n, &vars));
            let mut managed = HashMap::new();
            let mut pending = chain.clone();
            let mut imported = HashSet::new();
            while let Some(model) = pending.pop() {
                for (id, _, scope) in &model.managed {
                    let id = resolve(id);
                    if scope.as_deref() == Some("import") {
                        if imported.insert(id.clone())
                            && let Some(bom) = self.1.get(&id)
                        {
                            pending.push(bom)
                        }
                    } else if let Some(scope) = scope {
                        managed.insert(id, expand(scope, &vars));
                    }
                }
            }
            let mut declared = HashSet::new();
            for model in chain {
                for (id, optional, scope) in &model.deps {
                    let id = resolve(id);
                    if !declared.insert(id.clone()) {
                        continue;
                    }
                    let scope = scope.as_ref().map(|value| expand(value, &vars));
                    match scope
                        .as_ref()
                        .or_else(|| managed.get(&id))
                        .map(String::as_str)
                    {
                        Some("test" | "runtime") => module.test.push(id),
                        Some("import") => {}
                        Some("provided") => module.direct.push(id),
                        _ if optional
                            .as_ref()
                            .is_some_and(|s| expand(s, &vars).eq_ignore_ascii_case("true")) =>
                        {
                            module.direct.push(id)
                        }
                        _ => module.compile.push(id),
                    }
                }
            }
        }
        self.1 = HashMap::new();
    }
    fn module(&self, uri: &str) -> Option<&Module> {
        let mut path = uri;
        while let Some((parent, _)) = path.rsplit_once('/') {
            if let Some(m) = self.0.get(&path[..=parent.len()]) {
                return Some(m);
            }
            path = parent;
        }
        None
    }
    pub fn visible(&self, src: &str, dst: &str) -> bool {
        let (Some(start), Some(end)) = (self.module(src), self.module(dst)) else {
            return true;
        };
        let mut stack = vec![start];
        let mut seen = HashSet::new();
        while let Some(m) = stack.pop() {
            let key = &m.key;
            if key == &end.key {
                return true;
            }
            if seen.insert(key) {
                stack.extend(self.0.values().filter(|next| {
                    m.compile.contains(&next.key)
                        || (std::ptr::eq(m, start)
                            && (m.direct.contains(&next.key)
                                || (src.contains("/src/test/") && m.test.contains(&next.key))))
                }))
            }
        }
        false
    }
}
