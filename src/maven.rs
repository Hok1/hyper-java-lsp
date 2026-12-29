use std::collections::{HashMap, HashSet};
type Id = (String, String);
#[derive(Default)]
pub(crate) struct Modules(HashMap<String, Module>, HashMap<Id, Model>);
struct Module {
    key: Id,
    compile: Vec<Id>,
    direct: Vec<Id>,
    test: Vec<Id>,
    test_artifacts: HashMap<Id, bool>,
}
type Dependency = (Id, Option<String>, Option<String>, bool);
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
                match child(d, "classifier").and_then(|n| n.text()) {
                    Some(classifier) => classifier.trim() == "tests",
                    None => child(d, "type")
                        .and_then(|n| n.text())
                        .is_some_and(|t| t.trim() == "test-jar"),
                },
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
fn context<'a>(
    models: &'a HashMap<Id, Model>,
    key: &Id,
) -> (Vec<&'a Model>, HashMap<String, String>) {
    let mut vars = HashMap::from([
        ("project.groupId".to_owned(), key.0.clone()),
        ("project.artifactId".to_owned(), key.1.clone()),
    ]);
    let mut seen = HashSet::new();
    let mut current = Some(key);
    let mut chain = vec![];
    while let Some(id) = current
        && seen.insert(id)
        && let Some(model) = models.get(id)
    {
        for (k, v) in &model.properties {
            vars.entry(k.clone()).or_insert_with(|| v.clone());
        }
        chain.push(model);
        current = model.parent.as_ref();
    }
    (chain, vars)
}

// Resolve each imported model with its own parent properties. Visit direct
// management before imports, then imports in declaration order, without recursion.
fn managed_scopes(
    models: &HashMap<Id, Model>,
    key: &Id,
    root: &[&Model],
    properties: &HashMap<String, String>,
) -> HashMap<(Id, bool), String> {
    let mut scopes = HashMap::new();
    let mut pending = vec![key.clone()];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let imported;
        let (chain, vars) = if &id == key {
            (root, properties)
        } else {
            imported = context(models, &id);
            (imported.0.as_slice(), &imported.1)
        };
        let start = pending.len();
        let mut defaults = vec![];
        for model in chain {
            for ((g, n), _, scope, tests) in &model.managed {
                let dep = (expand(g, vars), expand(n, vars));
                let Some(scope) = scope else {
                    // A version-only override still inherits the parent scope.
                    defaults.push((dep, *tests));
                    continue;
                };
                let scope = expand(scope, vars);
                if scope == "import" {
                    if models.contains_key(&dep) {
                        pending.push(dep);
                    }
                } else {
                    scopes.entry((dep, *tests)).or_insert(scope);
                }
            }
        }
        for dep in defaults {
            scopes.entry(dep).or_insert_with(|| "compile".into());
        }
        pending[start..].reverse();
    }
    scopes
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
                test_artifacts: HashMap::new(),
            },
        );
    }
    pub fn resolve(&mut self) {
        for module in self.0.values_mut() {
            let key = &module.key;
            let (chain, vars) = context(&self.1, key);
            let managed = managed_scopes(&self.1, key, &chain, &vars);
            let resolve = |(g, n): &Id| (expand(g, &vars), expand(n, &vars));
            let mut declared = HashSet::new();
            for model in chain {
                for (id, optional, scope, tests) in &model.deps {
                    let id = resolve(id);
                    let scope = scope.as_ref().map(|value| expand(value, &vars));
                    let scope = scope
                        .as_ref()
                        .or_else(|| managed.get(&(id.clone(), *tests)))
                        .map(String::as_str);
                    if *tests {
                        module
                            .test_artifacts
                            .entry(id)
                            .or_insert(matches!(scope, Some("test" | "runtime")));
                        continue;
                    }
                    if !declared.insert(id.clone()) {
                        continue;
                    }
                    match scope {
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
    // Resolved models have dropped their raw properties and input maps.
    // Charge heap capacities, including conservative space for hash buckets.
    #[cfg(all(windows, feature = "persistent"))]
    pub(crate) fn retained_bytes(&self) -> usize {
        use std::mem::size_of;
        debug_assert!(self.1.is_empty());
        let strings = |id: &Id| id.0.capacity() + id.1.capacity();
        let mut n = size_of::<Self>()
            + 2 * size_of::<usize>()
            + self.0.capacity() * 2 * (size_of::<(String, Module)>() + 1);
        for (path, m) in &self.0 {
            n += path.capacity() + strings(&m.key);
            for list in [&m.compile, &m.direct, &m.test] {
                n += list.capacity() * size_of::<Id>() + list.iter().map(strings).sum::<usize>();
            }
            n += m.test_artifacts.capacity() * 2 * (size_of::<(Id, bool)>() + 1)
                + m.test_artifacts.keys().map(strings).sum::<usize>();
        }
        n
    }
    fn locate<'a>(&self, uri: &'a str) -> Option<(&Module, &'a str)> {
        let mut path = uri;
        while let Some((parent, _)) = path.rsplit_once('/') {
            if let Some(m) = self.0.get(&path[..=parent.len()]) {
                return Some((m, &uri[parent.len() + 1..]));
            }
            path = parent;
        }
        None
    }
    pub fn both_modeled(&self, src: &str, dst: &str) -> bool {
        self.locate(src).is_some() && self.locate(dst).is_some()
    }
    // One fixed declaration per reverse query. Within a module, visibility
    // depends on the caller's test scope, not the individual source file.
    // Use the actual module root, since coordinates need not be unique.
    pub fn callers_of<'a>(&'a self, dst: &'a str) -> impl FnMut(&'a str) -> bool + 'a {
        let mut answers = HashMap::new();
        let target = self.locate(dst);
        move |src| {
            let (Some((start, caller)), Some((end, path))) = (self.locate(src), target) else {
                return true;
            };
            let root = &src[..src.len() - caller.len()];
            let testing = caller.starts_with("src/test/");
            *answers
                .entry((root, testing))
                .or_insert_with(|| self.can_reach(start, testing, end, path))
        }
    }
    pub fn visible(&self, src: &str, dst: &str) -> bool {
        let (Some((start, caller)), Some((end, target))) = (self.locate(src), self.locate(dst))
        else {
            return true;
        };
        self.can_reach(start, caller.starts_with("src/test/"), end, target)
    }
    fn can_reach(&self, start: &Module, testing: bool, end: &Module, target: &str) -> bool {
        #[cfg(test)]
        crate::route_probe::SCOPE_CHECKS.with(|n| n.set(n.get() + 1));
        if target.starts_with("src/test/java/") {
            return (std::ptr::eq(start, end) && testing)
                || start
                    .test_artifacts
                    .get(&end.key)
                    .is_some_and(|test_only| !*test_only || testing);
        }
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
                                || (testing && m.test.contains(&next.key))))
                }))
            }
        }
        false
    }
}
