use super::{Site, Unit};

pub(super) fn mapper(s: &str) -> Unit {
    let mut unit = Unit::default();
    // Skip only the conventional external mapper declaration. Never enable DTD parsing.
    let mut offset = 0;
    if let Some(start) = s.find("<!DOCTYPE mapper")
        && let Some((decl, rest)) = s[start..].split_once('>')
        && !decl.contains('[')
        && !s[..start].contains("<mapper")
        && decl.contains("mybatis-3-mapper.dtd")
    {
        offset = s.len() - rest.len();
    }
    let Ok(xml) = roxmltree::Document::parse(&s[offset..]) else {
        return unit;
    };
    let root = xml.root_element();
    if !root.has_tag_name("mapper") {
        return unit;
    }
    let Some(ns) = root.attribute("namespace") else {
        return unit;
    };
    let mut lines = vec![0];
    lines.extend(s.match_indices('\n').map(|(i, _)| i + 1));
    let mut link = |kind, owner: &str, name: &str, byte: usize, call: bool| {
        if !s.is_char_boundary(byte) || !s[byte..].starts_with(name) {
            return;
        }
        let line = lines.partition_point(|&i| i <= byte) - 1;
        let col = s[lines[line]..byte].encode_utf16().count();
        let kind = if matches!(kind, "select" | "vendor_select") {
            unit.xml_selects
                .push((unit.sites.len(), kind == "vendor_select"));
            "statement"
        } else {
            kind
        };
        unit.sites.push(Site {
            kind,
            name: name.into(),
            owner: owner.into(),
            line: line as u32,
            col: col as u32,
            end: (col + name.encode_utf16().count()) as u32,
            call,
            args: Box::default(),
        });
    };
    for n in root.descendants() {
        if n.is_text()
            && let Some(ty) = n.ancestors().find_map(|p| p.attribute("parameterType"))
        {
            let raw = &s[offset + n.range().start..offset + n.range().end];
            for (i, _) in raw.match_indices("#{") {
                if let Some((expr, _)) = raw[i + 2..].split_once('}') {
                    let name = expr.split([',', '.']).next().unwrap().trim();
                    if !name.is_empty() {
                        link("field", ty, name, offset + n.range().start + i + 2, true)
                    }
                }
            }
        }
        if !n.is_element() {
            continue;
        }
        for attr in n.attributes() {
            let value = attr.value();
            let start = offset + attr.range_value().start;
            match (n.tag_name().name(), attr.name()) {
                ("resultMap", "type") | (_, "resultType" | "parameterType") => {
                    let short = value.rsplit('.').next().unwrap();
                    link(
                        "class",
                        value,
                        short,
                        start + value.len() - short.len(),
                        true,
                    );
                    continue;
                }
                (_, "property") => {
                    if let Some(ty) = n.ancestors().find_map(|p| p.attribute("type")) {
                        link("field", ty, value, start, true)
                    }
                    continue;
                }
                _ => {}
            }
            let (kind, call) = match (n.tag_name().name(), attr.name()) {
                ("collection" | "association", "select")
                    if !value.is_empty() && !value.contains("${") =>
                {
                    ("statement", true)
                }
                ("select", "id") if n.parent() == Some(root) => (
                    if n.has_attribute("databaseId") {
                        "vendor_select"
                    } else {
                        "select"
                    },
                    false,
                ),
                ("update" | "delete" | "insert", "id") if n.parent() == Some(root) => {
                    ("statement", false)
                }
                ("sql", "id") => ("sql", false),
                ("resultMap", "id") => ("resultMap", false),
                ("include", "refid") => ("sql", true),
                (_, "resultMap") | ("resultMap", "extends") => ("resultMap", true),
                _ => continue,
            };

            let (owner, name) = if call {
                value.rsplit_once('.').unwrap_or((ns, value))
            } else {
                (ns, value)
            };
            let byte = offset + attr.range_value().start + value.len() - name.len();
            if !s.is_char_boundary(byte) {
                continue;
            }
            link(kind, owner, name, byte, call);
        }
    }
    unit.compact();
    unit
}
