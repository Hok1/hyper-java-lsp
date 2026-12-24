use super::*;
use std::io::{self, BufRead, Read, Write};
fn read(input: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if input
            .by_ref()
            .take(8192)
            .read_line(&mut line)
            .map_err(|_| "header")?
            == 0
        {
            return Ok(None);
        }
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').ok_or("header")?;
        if key.eq_ignore_ascii_case("content-length") {
            len = value.trim().parse::<usize>().ok()
        }
    }
    let mut buf = vec![0; len.filter(|n| *n <= 4 * 1024 * 1024).ok_or("length")?];
    input.read_exact(&mut buf).map_err(|_| "body")?;
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|_| "json".into())
}
pub fn serve() -> Result<(), String> {
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut provider = None;
    let mut root = None;
    let mut revision = 1;
    let mut versions = std::collections::HashMap::<String, u64>::new();
    let mut shutdown = false;
    while let Some(m) = read(&mut input)? {
        let id = &m["id"];
        let params = &m["params"];
        let mut reply = json!({"jsonrpc":"2.0","id":id});
        let result = match m["method"].as_str() {
            Some("exit") => {
                return if shutdown {
                    Ok(())
                } else {
                    Err("exit before shutdown".into())
                };
            }
            Some("shutdown") => {
                shutdown = true;
                Value::Null
            }
            Some("initialize") if provider.is_none() => {
                let path = Url::parse(params["rootUri"].as_str().ok_or("rootUri")?)
                    .map_err(|_| "uri")?
                    .to_file_path()
                    .map_err(|_| "file")?;
                root = Some(path.canonicalize().map_err(|_| "root")?);
                provider = Some(load(&path, "stdio", 1)?.0);
                json!({"capabilities":{"textDocumentSync":{"openClose":true,"change":1,"save":true},"definitionProvider":true,"implementationProvider":true,"referencesProvider":true}})
            }
            Some("textDocument/didSave") if !shutdown => {
                let (Some(p), Some(root), Some(uri)) = (
                    provider.as_mut(),
                    root.as_ref(),
                    params["textDocument"]["uri"].as_str(),
                ) else {
                    continue;
                };
                if !p.contains(uri) {
                    continue;
                }
                let Ok(path) = Url::parse(uri)
                    .map_err(|_| ())
                    .and_then(|v| v.to_file_path())
                else {
                    continue;
                };
                if path.is_symlink() || !path.canonicalize().is_ok_and(|v| v.starts_with(root)) {
                    continue;
                }
                let mut text = String::new();
                if let Ok(file) = std::fs::File::open(path)
                    && file.take(2097153).read_to_string(&mut text).is_ok()
                    && text.len() <= 2097152
                {
                    revision = p.confirm_saved(uri, &text)?;
                }
                continue;
            }
            Some("textDocument/didOpen" | "textDocument/didChange" | "textDocument/didClose")
                if !shutdown =>
            {
                let doc = &params["textDocument"];
                let Some(uri) = doc["uri"].as_str() else {
                    continue;
                };
                let Some(p) = provider.as_mut() else { continue };
                if m["method"] == "textDocument/didClose" {
                    p.close("stdio", uri);
                    versions.remove(uri);
                } else if let (Some(version), Some(text)) = (
                    doc["version"].as_u64(),
                    doc["text"]
                        .as_str()
                        .or_else(|| params["contentChanges"][0]["text"].as_str()),
                ) && p.change("stdio", uri, version, text).is_ok()
                {
                    versions.insert(uri.to_owned(), version);
                }
                continue;
            }
            Some(
                method @ ("textDocument/definition"
                | "textDocument/implementation"
                | "textDocument/references"),
            ) if !shutdown => {
                let p = provider.as_ref().ok_or("not initialized")?;
                let uri = &params["textDocument"]["uri"];
                let mut request = json!({
                "contract":"H1","requestId":id,"workspaceId":"stdio","sessionId":"stdio",
                "revision":revision,"operation":method.trim_start_matches("textDocument/"),
                "document":{"uri":uri,"version":versions.get(uri.as_str().unwrap_or_default()).copied().unwrap_or(1)},
                "position":params["position"],"includeDeclaration":params["context"]["includeDeclaration"]==true
                });
                let mut locations = Vec::new();
                loop {
                    let a = p.query(&request);
                    locations.extend(
                        a["items"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|v| v["confidence"] == "exact")
                            .map(|v| json!({"uri":v["uri"],"range":v["range"]})),
                    );
                    if a["nextCursor"].is_null() {
                        break;
                    }
                    if locations.len() >= 10000 {
                        reply["error"] = json!({"code":-32000,"message":"budgetExceeded"});
                        break;
                    }
                    request["cursor"] = a["nextCursor"].clone();
                }
                Value::Array(locations)
            }
            _ => {
                reply["error"] = json!({"code":-32601,"message":"Method not found"});
                Value::Null
            }
        };
        if id.is_null() {
            continue;
        }
        if reply.get("error").is_none() {
            reply["result"] = result
        }
        let body = reply.to_string();
        write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body)
            .and_then(|_| out.flush())
            .map_err(|_| "stdout")?;
    }
    Ok(())
}
