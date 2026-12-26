use super::{Cancellation, Handle, Outcome, Query, Status, status};

// Resolve only static indentation rules from the host's current authorized
// inputs. No filesystem discovery or formatter execution.
pub(super) fn indentation(h: &Handle, q: &Query, uri: &str, c: &Cancellation) -> Outcome<String> {
    let mut paths = Vec::new();
    let mut collect = |path: &str| {
        if path
            .strip_suffix(".editorconfig")
            .is_some_and(|dir| dir.ends_with('/') && uri.starts_with(dir))
        {
            paths.push(path.to_owned());
        }
        Ok(())
    };
    if h.has_manifest() {
        h.visit_files(&q.session_id, q.revision, c, &mut collect)
            .map_err(status)?;
    } else {
        for path in h.list() {
            collect(&path).map_err(status)?;
        }
    }
    paths.sort_by_key(String::len);
    let mut config = Rules::default();
    for path in paths.into_iter().rev() {
        if c.cancelled() {
            return Err(Status::Cancelled);
        }
        let snap = h.read(&q.session_id, &path).map_err(status)?;
        let local = Rules::parse(&snap.text, uri.rsplit('/').next().unwrap_or_default())?;
        config.style = config.style.or(local.style);
        config.size = config.size.or(local.size);
        config.tab = config.tab.or(local.tab);
        if local.root {
            break;
        }
    }
    match config.style.as_deref() {
        Some("tab") => {
            if config.size.as_deref().is_some_and(|n| {
                n != "unset" && n != "tab" && n.parse::<usize>().ok().is_none_or(|s| s == 0)
            }) {
                return Err(Status::Unsupported);
            }
            if let Some(width) = config.tab.as_deref().filter(|w| *w != "unset")
                && (width.parse::<usize>().ok().is_none_or(|n| n == 0)
                    || config
                        .size
                        .as_deref()
                        .is_some_and(|n| n != "unset" && n != "tab" && n != width))
            {
                return Err(Status::Unsupported);
            }
            Ok("\t".into())
        }
        None | Some("space" | "unset") => {
            let size = match config.size.as_deref() {
                Some("tab") => config.tab.as_deref().ok_or(Status::Unsupported)?,
                None | Some("unset") => "4",
                Some(n) => n,
            };
            let n = size
                .parse::<usize>()
                .ok()
                .filter(|v| (1..=256).contains(v))
                .ok_or(Status::Unsupported)?;
            Ok(" ".repeat(n))
        }
        _ => Err(Status::Unsupported),
    }
}

#[derive(Default)]
struct Rules {
    root: bool,
    style: Option<String>,
    size: Option<String>,
    tab: Option<String>,
}
impl Rules {
    fn parse(text: &str, name: &str) -> Outcome<Self> {
        let mut rules = Self::default();
        let mut section = None;
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            if let Some(pattern) = line.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                section = Some(pattern);
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().to_ascii_lowercase();
            let Some(pattern) = section else {
                if key == "root" {
                    rules.root = value == "true"
                }
                continue;
            };
            let slot = match key.as_str() {
                "indent_style" => &mut rules.style,
                "indent_size" => &mut rules.size,
                "tab_width" => &mut rules.tab,
                _ => continue,
            };
            let applies = match pattern {
                "*" | "**" | "**/*" | "*.java" | "**/*.java" => true,
                literal if literal == name => true,
                other
                    if !other
                        .strip_prefix("*.")
                        .unwrap_or(other)
                        .contains(['*', '?', '[', ']', '{', '}', '/', '\\']) =>
                {
                    other
                        .strip_prefix('*')
                        .is_some_and(|suffix| name.ends_with(suffix))
                }
                _ => return Err(Status::Unsupported),
            };
            if applies {
                *slot = Some(value);
            }
        }
        Ok(rules)
    }
}
