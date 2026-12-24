use super::{Site, Unit};
pub fn supported(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or_default();
    file.rsplit_once('.').is_some_and(|(name, ext)| {
        matches!(ext, "properties" | "yaml" | "yml")
            && (name == "application" || name.starts_with("application-"))
    })
}
fn site(key: &str, line: usize, col: usize, width: usize, call: bool) -> Site {
    Site {
        kind: "property",
        name: key
            .chars()
            .filter(|c| !matches!(c, '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect(),
        owner: "".into(),
        line: line as u32,
        col: col as u32,
        end: (col + width) as u32,
        call,
        args: Box::default(),
    }
}
pub fn reference(s: &str, at: usize, key: &str) -> Site {
    let prefix = &s[..at];
    site(
        key,
        prefix.matches('\n').count(),
        prefix.rsplit('\n').next().unwrap().encode_utf16().count(),
        key.encode_utf16().count(),
        true,
    )
}
pub fn parse(path: &str, s: &str) -> Unit {
    let mut unit = Unit::default();
    let yaml = !path.ends_with(".properties");
    let mut parents: Vec<(usize, &str)> = vec![];
    let mut block = None;
    for (line, raw) in s.lines().enumerate() {
        let trimmed = raw.trim_start();
        let indent = raw.len() - trimmed.len();
        if trimmed.is_empty() || trimmed.starts_with(['#', '!']) {
            continue;
        }
        if block.is_some_and(|n| indent > n) {
            continue;
        }
        block = None;
        if trimmed == "---" {
            parents.clear();
            continue;
        }
        let Some((k, v)) = trimmed.split_once(if yaml { &[':'][..] } else { &['=', ':'][..] })
        else {
            continue;
        };
        let key = k.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            continue;
        }
        while parents.last().is_some_and(|(i, _)| *i >= indent) {
            parents.pop();
        }
        if yaml && (v.trim().is_empty() || v.trim_start().starts_with('#')) {
            parents.push((indent, key));
            continue;
        }
        if yaml && v.trim_start().starts_with(['|', '>']) {
            block = Some(indent)
        }
        let path = parents
            .iter()
            .map(|(_, p)| *p)
            .chain([key])
            .collect::<Vec<_>>()
            .join(".");
        unit.sites
            .push(site(&path, line, indent, key.encode_utf16().count(), false));
    }
    unit
}
