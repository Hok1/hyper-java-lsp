// Test-only key family for a direct zero-argument method. Other sources keep
// the full solver. Authoritative text, member overloads and parents are
// resolved by the existing Java Provider from the returned candidates.
pub(super) fn inline_keys(unit: &Unit) -> Result<Vec<String>> {
    if unit.syntax_gap {
        return Ok(vec!["*".into()]);
    }
    let mut keys = std::collections::BTreeSet::new();
    for (i, site) in unit.sites.iter().enumerate() {
        if matches!(site.kind, "class" | "interface" | "record" | "enum") {
            keys.insert(format!("O/{}", site.owner));
        }
        if unit.competing_imports.contains_key(&i) {
            keys.insert(format!("C/{}", site.name));
        }
        if site.kind == "method" {
            if !site.call {
                keys.insert(format!("D/{}", site.name));
            }
            keys.insert(format!("Q/{}/{}", site.name, site.owner));
        }
    }
    for (_, key, _) in unit.accessors.keys() {
        keys.insert(format!("D/{key}"));
    }
    for parent in unit.parents.values().flatten().chain(unit.base.values()) {
        keys.insert(format!("P/{parent}"));
    }
    Ok(keys.into_iter().collect())
}
