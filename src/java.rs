use super::*;

pub(super) fn parse(parser: &mut Parser, s: &str) -> Unit {
    #[cfg(test)]
    let parse_timer = crate::route_probe::start("tree");
    let tree = parser.parse(s, None).unwrap();
    #[cfg(test)]
    drop(parse_timer);
    from_tree(&tree, s)
}
pub(super) fn from_tree(tree: &tree_sitter::Tree, s: &str) -> Unit {
    extract(tree, s, false, false)
}
// The extractor recognizes only annotation names ending in Mapping.
// Do not infer relevance from file names, packages, or Controller stereotypes.
pub(super) fn may_map(s: &str) -> bool {
    s.contains("Mapping")
}
pub(super) fn routes(parser: &mut Parser, s: &str) -> Option<Unit> {
    #[cfg(test)]
    let timer = crate::route_probe::start("tree");
    let tree = parser.parse(s, None)?;
    #[cfg(test)]
    drop(timer);
    Some(extract(&tree, s, true, false))
}
// The navigation index normalizes explicit java.lang names. Only a
// diagnostic with a competing package declaration needs their spelling.
pub(super) fn explicit_types(s: &str) -> Option<Unit> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .ok()?;
    Some(extract(&parser.parse(s, None)?, s, false, true))
}
fn extract(tree: &tree_sitter::Tree, s: &str, routes_only: bool, explicit: bool) -> Unit {
    #[cfg(test)]
    let _timer = crate::route_probe::start("unit");
    let mut unit = Unit {
        syntax_gap: tree.root_node().has_error(),
        ..Default::default()
    };
    let mut vars = Vec::new();
    let mut stack = vec![(tree.root_node(), String::new(), false)];
    let text = |n: Node| &s[n.byte_range()];
    let mut loggers = std::collections::HashSet::new();
    let mut prefixes = HashMap::new();
    let mut package = "";
    let mut imports = HashMap::new();
    let mut constructors = Vec::new();
    let mut shadowed = std::collections::HashSet::new();
    let mut static_imports = HashMap::new();
    let mut wildcard_scopes = Vec::new();
    for d in children(tree.root_node()) {
        let value = text(d).trim_end_matches(';').trim();
        if let Some(p) = value.strip_prefix("package ") {
            package = p.trim()
        }
        if let Some(i) = value.strip_prefix("import ") {
            if let Some(scope) = i.strip_suffix(".*") {
                wildcard_scopes.push(scope.strip_prefix("static ").unwrap_or(scope));
            }
            if let Some((owner, name)) = i.strip_prefix("static ").and_then(|v| v.rsplit_once('.'))
            {
                static_imports
                    .entry(name)
                    .or_insert_with(std::collections::BTreeSet::new)
                    .insert(owner);
                continue;
            }
            let short = i.rsplit('.').next().unwrap();
            if imports.insert(short, i).is_some() {
                shadowed.insert(short);
            }
        }
    }
    let conflicts = shadowed.clone();
    let qualify_name = |t: &str| -> String {
        if let Some(i) = imports.get(t) {
            return i.to_string();
        }
        if let Some(name) = t.strip_prefix("java.lang.").filter(|v| !v.contains('.')) {
            return if explicit { t } else { name }.into();
        }
        if matches!(
            t,
            "?" | "int"
                | "long"
                | "short"
                | "char"
                | "boolean"
                | "byte"
                | "double"
                | "float"
                | "void"
                | "String"
                | "Long"
                | "Integer"
                | "Short"
                | "Character"
                | "Boolean"
                | "Byte"
                | "Double"
                | "Float"
                | "Object"
        ) {
            return t.into();
        }
        if package.is_empty() || t.contains('.') || t.is_empty() {
            t.into()
        } else {
            format!("{package}.{t}")
        }
    };
    let record_type = |unit: &mut Unit, node: Node, normalized: String| {
        let index = unit.sites.len();
        // Only the outer syntax can establish package qualification. The
        // normalized owner already lives in types, so store no source strings.
        if node.kind() == "generic_type"
            && let Some(outer) = node.named_child(0)
            && outer.kind() == "scoped_type_identifier"
            && let Some((head, _)) = text(outer).split_once('.')
        {
            let mut masked = imports.contains_key(head) || static_imports.contains_key(head);
            let mut scope = node.parent();
            while !masked && let Some(current) = scope {
                if let Some(params) = field(current, "type_parameters") {
                    masked = children(params).into_iter().any(|param| {
                        children(param)
                            .into_iter()
                            .find(|part| part.kind() == "type_identifier")
                            .is_some_and(|name| text(name) == head)
                    });
                }
                scope = current.parent();
            }
            let exact = !masked
                && normalized
                    .split_once('<')
                    .is_some_and(|(base, _)| base == text(outer));
            unit.qualified_generic_sites.push((index, exact));
        }
        unit.types.push((index, normalized));
    };
    while let Some((n, mut owner, anonymous)) = stack.pop() {
        let qualify = |t: &str| -> String {
            if !t.ends_with('>') || !t.contains('<') {
                return qualify_name(t);
            }
            let mut parameters = Vec::new();
            let mut scope = Some(n);
            while let Some(node) = scope {
                if let Some(params) = field(node, "type_parameters") {
                    for param in children(params) {
                        if let Some(name) = children(param)
                            .into_iter()
                            .find(|child| child.kind() == "type_identifier")
                        {
                            parameters.push(text(name));
                        }
                    }
                }
                scope = node.parent();
            }
            let mut out = String::new();
            for token in t.split_inclusive(['<', '>', ',']) {
                let raw = token.trim_end_matches(['<', '>', ',']);
                let name = raw.trim();
                if !name.is_empty() {
                    let part = if parameters.contains(&name) {
                        "?".to_owned()
                    } else {
                        qualify_name(name)
                    };
                    if out.len() + part.len() > 4096 {
                        return t.to_owned();
                    }
                    out.push_str(&part);
                }
                out.push_str(&token[raw.len()..]);
            }
            out
        };
        let anonymous = anonymous
            || (n.kind() == "class_body"
                && n.parent().is_some_and(|p| {
                    matches!(p.kind(), "object_creation_expression" | "enum_constant")
                }));
        if routes_only {
            if !may_map(text(n)) {
                continue;
            }
            if !matches!(
                n.kind(),
                "annotation"
                    | "marker_annotation"
                    | "class_declaration"
                    | "interface_declaration"
                    | "record_declaration"
                    | "enum_declaration"
            ) {
                for child in children(n).into_iter().rev() {
                    stack.push((child, owner.clone(), anonymous))
                }
                continue;
            }
        }
        #[cfg(test)]
        if n.kind() == "identifier" {
            crate::route_probe::IDENTIFIER_DISPATCH.with(|n| n.set(n.get() + 1));
        }
        let name = field(n, "name");
        if n.kind() == "type_parameter"
            && let Some(id) = n.named_child(0)
        {
            shadowed.insert(text(id));
        }
        match n.kind() {
            "class_declaration"
            | "interface_declaration"
            | "record_declaration"
            | "enum_declaration" => {
                let short = name.map(text).unwrap_or_default();
                if imports.contains_key(short) {
                    shadowed.insert(short);
                }
                owner = if owner.is_empty() {
                    if package.is_empty() {
                        short.to_owned()
                    } else {
                        format!("{package}.{short}")
                    }
                } else {
                    format!("{owner}.{short}")
                };
                if routes_only {
                    for child in children(n).into_iter().rev() {
                        stack.push((child, owner.clone(), anonymous))
                    }
                    continue;
                }
                if let Some(id) = name {
                    let col = s[..id.start_byte()]
                        .rsplit('\n')
                        .next()
                        .unwrap()
                        .encode_utf16()
                        .count();
                    let kind = match n.kind() {
                        "interface_declaration" => "interface",
                        "enum_declaration" => "enum",
                        "record_declaration" => "record",
                        _ => "class",
                    };
                    if n.parent().is_some_and(|p| p.kind() == "program") {
                        let public = n
                            .named_child(0)
                            .filter(|m| m.kind() == "modifiers")
                            .is_some_and(|m| {
                                (0..m.child_count())
                                    .any(|i| m.child(i).is_some_and(|t| t.kind() == "public"))
                            });
                        unit.top_level.push((unit.sites.len(), public));
                    }
                    unit.sites.push(Site {
                        kind,
                        name: short.into(),
                        owner: owner.as_str().into(),
                        line: id.start_position().row as u32,
                        col: col as u32,
                        end: (col + short.encode_utf16().count()) as u32,
                        call: false,
                        args: Box::default(),
                    });
                }
                if let Some(annotation) = n
                    .named_child(0)
                    .filter(|m| m.kind() == "modifiers")
                    .and_then(|m| {
                        children(m)
                            .into_iter()
                            .filter_map(|a| field(a, "name"))
                            .find(|v| {
                                imports.get(text(*v)).copied().unwrap_or(text(*v))
                                    == "lombok.extern.slf4j.Slf4j"
                            })
                    })
                {
                    loggers.insert(owner.clone());
                    unit.sites.push(logger(s, annotation, &owner, false));
                }
                if annotated(n, s, &["Builder"])
                    && (imports.get("Builder") == Some(&"lombok.Builder")
                        || n.named_child(0)
                            .is_some_and(|m| text(m).contains("@lombok.Builder")))
                {
                    unit.builders.push(owner.clone());
                }
                if annotated(
                    n,
                    s,
                    &[
                        "Service",
                        "Repository",
                        "Component",
                        "Controller",
                        "RestController",
                    ],
                ) && let Some(i) = unit
                    .sites
                    .iter()
                    .rposition(|v| v.kind == "class" && v.owner.as_ref() == owner)
                    && name.is_some()
                {
                    let name = annotation_string(
                        n,
                        s,
                        &[
                            "Service",
                            "Component",
                            "Repository",
                            "Controller",
                            "RestController",
                            "Qualifier",
                        ],
                    )
                    .unwrap_or_else(|| {
                        let mut c = short.chars();
                        format!(
                            "{}{}",
                            c.next().unwrap_or_default().to_lowercase(),
                            c.as_str()
                        )
                    });
                    unit.beans.insert(
                        i,
                        Bean {
                            name,
                            ty: owner.clone(),
                            primary: annotated(n, s, &["Primary"]),
                        },
                    );
                }
                if let Some(parent) = field(n, "superclass").and_then(|c| c.named_child(0)) {
                    unit.base.insert(owner.clone(), qualify(text(parent)));
                }
                if let Some(list) = field(n, "interfaces")
                    .or_else(|| {
                        children(n)
                            .into_iter()
                            .find(|v| v.kind() == "extends_interfaces")
                    })
                    .and_then(|i| i.named_child(0))
                {
                    unit.parents.insert(
                        owner.clone(),
                        children(list)
                            .into_iter()
                            .map(|v| qualify(text(v)))
                            .collect(),
                    );
                }
            }
            "annotation" | "marker_annotation" => {
                #[cfg(test)]
                let _annotation_timer = crate::route_probe::start("annotations");
                if name.map(text) == Some("Value")
                    && let Some(lit) = field(n, "arguments").and_then(|v| v.named_child(0))
                    && lit.kind() == "string_literal"
                    && let Some(raw) = text(lit).strip_prefix("\"${")
                {
                    let key = raw.split([':', '}']).next().unwrap_or_default();
                    if !key.is_empty()
                        && key
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
                    {
                        unit.sites
                            .push(config::reference(s, lit.start_byte() + 3, key))
                    }
                }
                let verb = match name.map(text) {
                    Some("GetMapping") => "GET",
                    Some("PostMapping") => "POST",
                    Some("PutMapping") => "PUT",
                    Some("PatchMapping") => "PATCH",
                    Some("DeleteMapping") => "DELETE",
                    Some("RequestMapping") => "ANY",
                    _ => continue,
                };
                let mut paths = Vec::new();
                let mut methods = Vec::new();
                for arg in field(n, "arguments").into_iter().flat_map(children) {
                    let key = field(arg, "key").map(text).unwrap_or("value");
                    let value = field(arg, "value").unwrap_or(arg);
                    let values = if value.kind() == "element_value_array_initializer" {
                        children(value)
                    } else {
                        vec![value]
                    };
                    for v in values {
                        if key == "method" && verb == "ANY" {
                            let m = text(v).rsplit('.').next().unwrap();
                            if matches!(
                                m,
                                "GET"
                                    | "POST"
                                    | "PUT"
                                    | "PATCH"
                                    | "DELETE"
                                    | "HEAD"
                                    | "OPTIONS"
                                    | "TRACE"
                            ) {
                                methods.push(m)
                            }
                        } else if matches!(key, "value" | "path") {
                            paths.push(v);
                        }
                    }
                }
                if methods.is_empty() {
                    methods.push(verb)
                }
                if n.parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|p| p.kind() == "class_declaration")
                {
                    prefixes.insert(
                        owner.clone(),
                        paths
                            .iter()
                            .map(|v| text(*v).trim_matches('"'))
                            .collect::<Vec<_>>(),
                    );
                    continue;
                }
                let defaults = [""];
                let roots = prefixes
                    .get(&owner)
                    .filter(|v| !v.is_empty())
                    .map_or(defaults.as_slice(), Vec::as_slice);
                if paths.is_empty() {
                    paths.push(name.unwrap())
                }
                for lit in paths {
                    let marker = Some(lit) == name;
                    let path = if marker {
                        ""
                    } else {
                        text(lit).trim_matches('"')
                    };
                    let col = s[..lit.start_byte()]
                        .rsplit('\n')
                        .next()
                        .unwrap()
                        .encode_utf16()
                        .count()
                        + usize::from(lit.kind() == "string_literal");
                    for prefix in roots {
                        let full = if prefix.is_empty() {
                            path.to_owned()
                        } else if path.is_empty() {
                            prefix.to_string()
                        } else {
                            format!(
                                "{}/{}",
                                prefix.trim_end_matches('/'),
                                path.trim_start_matches('/')
                            )
                        };
                        for method in &methods {
                            unit.routes.push(Route {
                                method: method.to_string(),
                                path: full.clone(),
                                line: lit.start_position().row,
                                // Include @ for a pathless mapping, keeping the name's end.
                                col: if marker && n.start_byte() + 1 == lit.start_byte() {
                                    col - 1
                                } else {
                                    col
                                },
                                end: col
                                    + if marker { text(lit) } else { path }.encode_utf16().count(),
                                dynamic: !marker && lit.kind() != "string_literal",
                            });
                        }
                    }
                }
            }
            "type_identifier"
                if !n.parent().is_some_and(|v| {
                    matches!(
                        v.kind(),
                        "object_creation_expression" | "scoped_type_identifier" | "type_parameter"
                    )
                }) =>
            {
                let col = s[..n.start_byte()]
                    .rsplit('\n')
                    .next()
                    .unwrap()
                    .encode_utf16()
                    .count();
                unit.uses.entry(qualify(text(n))).or_default().push(Span {
                    line: n.start_position().row as u32,
                    col: col as u32,
                    end: (col + text(n).encode_utf16().count()) as u32,
                });
            }
            "enhanced_for_statement" => {
                if let (Some(id), Some(ty)) = (name, field(n, "type")) {
                    vars.push((text(id), text(ty), n.end_byte()));
                }
            }
            "formal_parameter" | "field_declaration" | "local_variable_declaration" => {
                if let Some(t) = field(n, "type") {
                    let mut scope = n;
                    while let Some(p) = scope.parent() {
                        scope = p;
                        if matches!(
                            scope.kind(),
                            "block"
                                | "method_declaration"
                                | "constructor_declaration"
                                | "class_body"
                        ) {
                            break;
                        }
                    }
                    if n.kind() == "formal_parameter"
                        && scope.kind() == "constructor_declaration"
                        && annotated(scope, s, &["Autowired", "Inject"])
                        && let Some(id) = name
                    {
                        let col = s[..id.start_byte()]
                            .rsplit('\n')
                            .next()
                            .unwrap()
                            .encode_utf16()
                            .count();
                        unit.injections.insert(
                            unit.sites.len(),
                            (qualify(text(t)), annotation_string(n, s, &["Qualifier"])),
                        );
                        unit.sites.push(Site {
                            kind: "parameter",
                            name: text(id).into(),
                            owner: owner.as_str().into(),
                            line: id.start_position().row as u32,
                            col: col as u32,
                            end: (col + text(id).encode_utf16().count()) as u32,
                            call: false,
                            args: Box::default(),
                        });
                    }
                    for v in children(n)
                        .into_iter()
                        .filter(|v| v.kind() == "variable_declarator")
                        .chain([n])
                    {
                        if let Some(id) = field(v, "name") {
                            if n.kind() == "field_declaration" {
                                let class = scope.parent().unwrap_or(scope);
                                if let Some(prefix) =
                                    annotation_string(class, s, &["ConfigurationProperties"])
                                {
                                    let key = format!("{prefix}.{}", text(id));
                                    let mut site = config::reference(s, id.start_byte(), &key);
                                    site.end = site.col + text(id).encode_utf16().count() as u32;
                                    unit.sites.push(site);
                                }
                                let annotation = |d: Node, key: &str| {
                                    let m = d.named_child(0).filter(|m| m.kind() == "modifiers")?;
                                    children(m)
                                        .into_iter()
                                        .find(|a| {
                                            field(*a, "name").is_some_and(|v| {
                                                let name = text(v);
                                                imports
                                                    .get(name)
                                                    .copied()
                                                    .unwrap_or(name)
                                                    .strip_prefix("lombok.")
                                                    == Some(key)
                                            })
                                        })
                                        .map(text)
                                };
                                let has = |key: &str| {
                                    annotation(n, key).is_some() || annotation(class, key).is_some()
                                };
                                let modifier = |key: &str| {
                                    n.named_child(0)
                                        .filter(|m| m.kind() == "modifiers")
                                        .is_some_and(|m| {
                                            (0..m.child_count()).any(|i| {
                                                m.child(i as _).is_some_and(|x| x.kind() == key)
                                            })
                                        })
                                };
                                let enabled = |key: &str, fallback: bool| {
                                    let explicit = annotation(n, key);
                                    if explicit.is_none() && modifier("static") {
                                        return false;
                                    }
                                    explicit.or_else(|| annotation(class, key)).map_or(
                                        fallback,
                                        |a| {
                                            !a.split(|ch: char| !ch.is_alphanumeric() && ch != '_')
                                                .any(|part| part == "NONE")
                                        },
                                    )
                                };
                                let short = text(id);
                                let stem = short
                                    .strip_prefix("is")
                                    .filter(|tail| {
                                        text(t) == "boolean"
                                            && tail.starts_with(|ch: char| !ch.is_lowercase())
                                    })
                                    .unwrap_or(short);
                                let mut chars = stem.chars();
                                let suffix = format!(
                                    "{}{}",
                                    chars.next().unwrap_or_default().to_uppercase(),
                                    chars.as_str()
                                );
                                let fluent = has("experimental.Accessors")
                                    && [class, n]
                                        .iter()
                                        .filter_map(|v| v.named_child(0))
                                        .flat_map(children)
                                        .filter(|a| {
                                            field(*a, "name")
                                                .is_some_and(|k| text(k).ends_with("Accessors"))
                                        })
                                        .filter_map(|a| field(a, "arguments"))
                                        .flat_map(children)
                                        .any(|a| {
                                            field(a, "key").map(text) == Some("fluent")
                                                && field(a, "value").map(text) == Some("true")
                                        });
                                let mut register = |prefix: &str, arity| {
                                    let name = if fluent {
                                        short.into()
                                    } else {
                                        format!("{prefix}{suffix}")
                                    };
                                    // Two fields may project to one accessor. Never select by traversal order.
                                    unit.accessors
                                        .entry((owner.clone(), name, arity))
                                        .and_modify(|field| field.clear())
                                        .or_insert_with(|| short.into());
                                };
                                if enabled("Getter", has("Data") || has("Value")) {
                                    register(if text(t) == "boolean" { "is" } else { "get" }, 0);
                                }
                                if enabled("Setter", has("Data")) && !modifier("final") {
                                    register("set", 1);
                                }
                                let col = s[..id.start_byte()]
                                    .rsplit('\n')
                                    .next()
                                    .unwrap()
                                    .encode_utf16()
                                    .count();
                                record_type(&mut unit, t, qualify(text(t)));
                                if annotated(n, s, &["Autowired", "Resource", "Inject"]) {
                                    unit.injections.insert(
                                        unit.sites.len(),
                                        (
                                            qualify(text(t)),
                                            annotation_string(n, s, &["Qualifier", "Resource"]),
                                        ),
                                    );
                                }
                                unit.sites.push(Site {
                                    kind: "field",
                                    name: short.into(),
                                    owner: owner.as_str().into(),
                                    line: id.start_position().row as u32,
                                    col: col as u32,
                                    end: (col + short.encode_utf16().count()) as u32,
                                    call: false,
                                    args: Box::default(),
                                });
                            }
                            vars.push((text(id), text(t), scope.end_byte()));
                        }
                    }
                }
            }
            "method_declaration"
            | "method_invocation"
            | "object_creation_expression"
            | "constructor_declaration" => {
                let creation = n.kind() == "object_creation_expression";
                let ctor = creation || n.kind() == "constructor_declaration";
                if let Some(id) = name.or_else(|| field(n, "type").filter(|_| creation)) {
                    let call = creation || n.kind() == "method_invocation";
                    vars.retain(|(_, _, end)| *end > n.start_byte());
                    let lookup = |v: Node| {
                        vars.iter()
                            .rev()
                            .find(|(key, _, _)| *key == text(v))
                            .map(|(_, t, _)| *t)
                    };
                    let mut receiver = field(n, "object");
                    if let Some(v) = receiver
                        && text(v) == "log"
                        && lookup(v).is_none()
                        && loggers.contains(&owner)
                    {
                        unit.sites.push(logger(s, v, &owner, true));
                    }
                    let mut chain = vec![];
                    while let Some(inner) = receiver.filter(|v| v.kind() == "method_invocation") {
                        let Some(method) = field(inner, "name") else {
                            break;
                        };
                        let args = field(inner, "arguments");
                        let argument = args.and_then(|a| a.named_child(0)).and_then(|arg| {
                            if arg.kind() == "this" {
                                Some(owner.clone())
                            } else {
                                lookup(arg).map(qualify)
                            }
                        });
                        chain.push(ChainStep {
                            name: text(method).into(),
                            arity: args.map_or(0, |v| v.named_child_count()),
                            argument,
                        });
                        receiver = field(inner, "object");
                    }
                    if !chain.is_empty() {
                        unit.chains.insert(unit.sites.len(), chain);
                    }
                    if !call && let Some(t) = field(n, "type") {
                        if annotated(n, s, &["Bean"]) {
                            unit.beans.insert(
                                unit.sites.len(),
                                Bean {
                                    ty: qualify(text(t)),
                                    name: annotation_string(n, s, &["Bean"])
                                        .unwrap_or_else(|| text(id).into()),
                                    primary: annotated(n, s, &["Primary"]),
                                },
                            );
                        }
                        let identity = field(n, "type_parameters")
                            .is_some_and(|params| text(params) == format!("<{}>", text(t)))
                            && field(n, "parameters").is_some_and(|params| {
                                params.named_child_count() == 1
                                    && params
                                        .named_child(0)
                                        .and_then(|v| field(v, "type"))
                                        .is_some_and(|param| text(param) == text(t))
                            });
                        record_type(
                            &mut unit,
                            t,
                            if identity {
                                "$argument".into()
                            } else {
                                qualify(text(t))
                            },
                        );
                    }
                    let mut target = receiver
                        .filter(|v| text(*v) != "this")
                        .map(|v| qualify(lookup(v).unwrap_or(text(v))))
                        .unwrap_or_else(|| owner.clone());
                    if creation {
                        target = qualify(text(id))
                    } else if call
                        && field(n, "object").is_none()
                        && let Some(import) = static_imports.get(text(id))
                    {
                        let mut body = n;
                        while let Some(parent) = body.parent() {
                            body = parent;
                            if body.kind() == "class_body" {
                                break;
                            }
                        }
                        if !children(body).iter().any(|v| {
                            v.kind() == "method_declaration"
                                && field(*v, "name").map(text) == Some(text(id))
                        }) {
                            target = import.first().unwrap().to_string();
                            if import.len() > 1 {
                                unit.competing_imports.insert(
                                    unit.sites.len(),
                                    import.iter().map(|s| s.to_string()).collect(),
                                );
                            }
                        }
                    }
                    let col = s[..id.start_byte()]
                        .rsplit('\n')
                        .next()
                        .unwrap()
                        .encode_utf16()
                        .count();
                    let args: Box<[String]> =
                        field(n, if call { "arguments" } else { "parameters" })
                            .map(|a| {
                                if call && !ctor {
                                    let mut start = a.start_byte() + 1;
                                    let mut ordinal = 0;
                                    for token in a.children(&mut a.walk()) {
                                        if token.kind() == "," {
                                            unit.arguments.push((
                                                unit.sites.len(),
                                                start,
                                                token.end_byte(),
                                                ordinal,
                                            ));
                                            ordinal += 1;
                                            start = token.end_byte();
                                        }
                                    }
                                    let end = a.end_byte()
                                        + usize::from(a.has_error() && !text(a).ends_with(')'));
                                    unit.arguments.push((unit.sites.len(), start, end, ordinal));
                                }
                                children(a)
                                    .into_iter()
                                    .filter(|v| !v.kind().ends_with("comment"))
                                    .enumerate()
                                    .map(|(position, v)| {
                                        if v.kind() == "method_invocation"
                                            && let Some(receiver) =
                                                field(v, "object").and_then(lookup)
                                            && let Some(method) = field(v, "name")
                                            && field(v, "arguments")
                                                .is_some_and(|a| a.named_child_count() == 0)
                                        {
                                            unit.nested.push((
                                                unit.sites.len(),
                                                position,
                                                qualify(receiver),
                                                text(method).to_string(),
                                            ));
                                        }
                                        if !call {
                                            return qualify(
                                                field(v, "type").map(text).unwrap_or("?"),
                                            );
                                        }
                                        if v.kind() == "object_creation_expression"
                                            && !unit.syntax_gap
                                            && !ctor
                                            && target == owner
                                            && field(n, "object").is_none()
                                            && v.child(0).is_some_and(|first| first.kind() == "new")
                                            && !text(v).contains('{')
                                            && let Some(ty) = field(v, "type")
                                                .filter(|t| t.kind() == "type_identifier")
                                            && let Some(imported) = imports.get(text(ty))
                                        {
                                            constructors.push((
                                                unit.sites.len(),
                                                position,
                                                text(ty),
                                            ));
                                            return (*imported).to_owned();
                                        }
                                        match v.kind() {
                                            "decimal_integer_literal"
                                                if text(v).ends_with(['L', 'l']) =>
                                            {
                                                "long"
                                            }
                                            "decimal_integer_literal" => "int",
                                            "string_literal" if explicit => "java.lang.String",
                                            "string_literal" => "String",
                                            _ => return qualify(lookup(v).unwrap_or("?")),
                                        }
                                        .to_owned()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                    if !anonymous
                        && !ctor
                        && call
                        && target == owner
                        && field(n, "object").is_none_or(|o| o.kind() == "this")
                        && !static_imports.contains_key(text(id))
                        && !static_imports.contains_key("*")
                    {
                        unit.self_calls.push(unit.sites.len());
                    }
                    if !anonymous
                        && !ctor
                        && !call
                        && n.named_child(0)
                            .filter(|m| m.kind() == "modifiers")
                            .is_some_and(|m| {
                                (0..m.child_count()).any(|i| {
                                    m.child(i)
                                        .is_some_and(|t| matches!(t.kind(), "public" | "protected"))
                                })
                            })
                    {
                        unit.inheritable.push(unit.sites.len());
                    }
                    // A type parameter on an unrelated declaration is not in
                    // scope here. Keep source coordinates across site projection.
                    let masked_arg = |short: &str| {
                        args.iter()
                            .any(|a: &String| a.rsplit('.').next() == Some(short))
                    };
                    if !args.is_empty()
                        && (conflicts.iter().any(|t| masked_arg(t))
                            || std::iter::successors(Some(n), |node| node.parent()).any(|node| {
                                field(node, "type_parameters").is_some_and(|params| {
                                    children(params).into_iter().any(|v| {
                                        v.named_child(0).is_some_and(|t| masked_arg(text(t)))
                                    })
                                })
                            }))
                    {
                        unit.masked_args
                            .push((id.start_position().row as u32, col as u32));
                    }
                    unit.sites.push(Site {
                        kind: if ctor { "constructor" } else { "method" },
                        name: text(id).into(),
                        owner: target.into(),
                        line: id.start_position().row as u32,
                        col: col as u32,
                        end: (col + text(id).encode_utf16().count()) as u32,
                        call,
                        args,
                    });
                }
            }
            _ => {}
        }
        for c in children(n).into_iter().rev() {
            // Declarations, parameters and calls read names and literals from
            // their parents. Bare type identifiers also emit their own usage
            // spans. Keep them even though they have no children.
            if c.named_child_count() != 0 || c.kind() == "type_identifier" {
                stack.push((c, owner.clone(), anonymous))
            }
        }
    }
    // Only strengthen an implicit receiver when its complete signature is declared
    // locally. Retain the old unknown argument for widening and external calls.
    if !constructors.is_empty() {
        let signatures: std::collections::HashSet<_> = unit
            .sites
            .iter()
            .filter(|m| !m.call && m.kind == "method")
            .map(|m| (&m.owner, &m.name, &m.args))
            .collect();
        constructors.retain(|(idx, _, short)| {
            let call = &unit.sites[*idx];
            shadowed.contains(short)
                || call.args.iter().any(|a| a == "?")
                || !signatures.contains(&(&call.owner, &call.name, &call.args))
        });
        for (idx, pos, _) in constructors {
            unit.sites[idx].args[pos] = "?".into();
        }
    }
    unit.masked_types = shadowed.into_iter().map(str::to_owned).collect();
    unit.masked_types.sort_unstable();
    if !unit.qualified_generic_sites.is_empty() {
        unit.wildcard_scopes = wildcard_scopes.into_iter().map(str::to_owned).collect();
    }
    for spans in unit.uses.values_mut() {
        spans.shrink_to_fit()
    }
    unit.compact();
    unit
}
fn logger(s: &str, n: Node, owner: &str, call: bool) -> Site {
    let col = s[..n.start_byte()]
        .rsplit('\n')
        .next()
        .unwrap()
        .encode_utf16()
        .count();
    Site {
        kind: "field",
        name: "log".into(),
        owner: owner.into(),
        line: n.start_position().row as u32,
        col: col as u32,
        end: (col + s[n.byte_range()].encode_utf16().count()) as u32,
        call,
        args: Box::default(),
    }
}

// Split only outer arguments, preserving nested invariant type arguments.
pub(crate) fn applied(name: &str) -> Option<(&str, Vec<&str>)> {
    let Some((base, args)) = name.split_once('<') else {
        return Some((name, Vec::new()));
    };
    let mut depth = 0i32;
    let mut parts = Vec::new();
    let mut start = 0;
    let args = args.strip_suffix('>')?;
    for (i, ch) in args.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' if depth == 0 => return None,
            '>' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&args[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&args[start..]);
    (depth == 0 && parts.iter().all(|a| !a.is_empty())).then_some((base, parts))
}
