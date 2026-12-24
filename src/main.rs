mod lsp;
use hyper_java_lsp::{Provider, from_sources};
use serde_json::{Value, json};
use std::path::Path;
use url::Url;
fn load(path: &Path, ws: &str, rev: u64) -> Result<(Provider, usize), String> {
    load_cli(path, ws, rev, None)
}
fn load_cli(
    path: &Path,
    ws: &str,
    rev: u64,
    cache: Option<(&Path, &str)>,
) -> Result<(Provider, usize), String> {
    let root = path.canonicalize().map_err(|_| "invalid root")?;
    let base = Url::from_directory_path(&root).map_err(|_| "root URI")?;
    let mut dirs = vec![root.clone()];
    let mut paths = Vec::new();
    let mut remaining = 16 * 1024 * 1024;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).map_err(|_| "read directory")? {
            let e = entry.map_err(|_| "entry")?;
            let p = e.path();
            let ty = e.file_type().map_err(|_| "metadata")?;
            if ty.is_symlink() || !p.canonicalize().is_ok_and(|real| real.starts_with(&root)) {
                continue;
            }
            if ty.is_dir() {
                if !matches!(
                    e.file_name().to_str(),
                    Some("target" | "node_modules" | ".git" | "build")
                ) {
                    dirs.push(p)
                }
                continue;
            }
            if !ty.is_file()
                || !hyper_java_lsp::is_application_config(
                    e.file_name().to_str().unwrap_or_default(),
                ) && p
                    .extension()
                    .is_none_or(|ext| ext != "java" && ext != "xml")
            {
                continue;
            }
            let len = e.metadata().map_err(|_| "size")?.len();
            if len > remaining || len > 2 * 1024 * 1024 {
                return Err("budgetExceeded".into());
            }
            remaining -= len;
            let key = p
                .strip_prefix(&root)
                .unwrap()
                .to_str()
                .ok_or("invalid path")?
                .replace('\\', "/");
            paths.push((key, p));
        }
    }
    let count = paths
        .iter()
        .filter(|(name, _)| name.ends_with(".java"))
        .count();
    let sources = paths.into_iter().map(|(key, p)| {
        use std::io::Read;
        let mut text = String::new();
        if !p.canonicalize().is_ok_and(|real| real.starts_with(&root)) {
            return Err("outside root".into());
        }
        std::fs::File::open(p)
            .map_err(|_| "open")?
            .take(2 * 1024 * 1024 + 1)
            .read_to_string(&mut text)
            .map_err(|_| "source")?;
        if text.len() > 2 * 1024 * 1024 {
            return Err("budgetExceeded".into());
        }
        Ok((key, text))
    });
    if let Some((_dir, _scope)) = cache {
        #[cfg(not(all(windows, feature = "persistent")))]
        return Err("cache requires Windows and the persistent feature".into());
        #[cfg(all(windows, feature = "persistent"))]
        {
            use hyper_lsp_core::{Budget, shared::Runtime};
            use std::sync::Arc;
            if !_dir.is_absolute()
                || _dir.is_symlink()
                || !_dir.is_dir()
                || _scope.trim().is_empty()
            {
                return Err("private absolute cache directory and scope required".into());
            }
            let dir = _dir.canonicalize().map_err(|_| "invalid cache")?;
            if dir.starts_with(&root) || root.starts_with(&dir) {
                return Err("cache must be separate from project".into());
            }
            let budget = Arc::new(Budget::new(64_000_000));
            let rt = Runtime::open_cached(_scope, base.as_str(), budget.clone(), &dir, 100_000_000)
                .map_err(|e| format!("cache {e:?}"))?;
            let java = hyper_java_lsp::JavaFacts::install(&rt, 20_000_000)
                .map_err(|e| format!("{e:?}"))?;
            let provider = java.load_saved(&rt, base.as_str(), ws, rev, sources)?;
            let stats = rt.cache_stats().map_err(|e| format!("{e:?}"))?;
            eprintln!(
                "{}",
                json!({"parses":java.parses(),"hits":stats.hits,"writes":stats.writes,"databaseBytes":stats.database_bytes,"reservedPeak":budget.peak(),"disk":stats.reserved_bytes>0,"lastError":stats.last_error.map(|e|format!("{e:?}"))})
            );
            return Ok((provider, count));
        }
    }
    Ok((from_sources(ws, rev, base.as_str(), sources)?, count))
}
fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let arg = |key: &str| {
        args.windows(2)
            .find(|a| a[0] == key)
            .map(|a| Path::new(&a[1]))
            .ok_or("missing argument")
    };
    let cmd = args.first().and_then(|a| a.to_str()).ok_or("command")?;
    let cache = if args.iter().any(|a| a == "--cache-dir" || a == "--scope") {
        if !matches!(cmd, "query" | "index") {
            return Err("cache only supports index and query".into());
        }
        Some((
            arg("--cache-dir")?,
            arg("--scope")?.to_str().ok_or("invalid scope")?,
        ))
    } else {
        None
    };
    let result = match cmd {
        "--stdio" => return lsp::serve(),
        "--version" => {
            println!("hyper-java-lsp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "index" => json!({"status":"ok","files":load_cli(arg("--root")?,"cli",1,cache)?.1}),
        "query" => {
            let r: Value =
                serde_json::from_slice(&std::fs::read(arg("--request")?).map_err(|_| "request")?)
                    .map_err(|_| "invalid JSON")?;
            load_cli(
                arg("--root")?,
                r["workspaceId"].as_str().ok_or("workspace")?,
                r["revision"].as_u64().ok_or("revision")?,
                cache,
            )?
            .0
            .query(&r)
        }
        _ => return Err("command".into()),
    };
    println!("{result}");
    if matches!(result["status"].as_str(), Some("error" | "budgetExceeded")) {
        std::process::exit(1)
    }
    Ok(())
}
fn main() {
    if let Err(reason) = run() {
        eprintln!(
            "{}",
            json!({"status":if reason=="budgetExceeded"{"budgetExceeded"}else{"error"},"reason":reason})
        );
        std::process::exit(1)
    }
}
