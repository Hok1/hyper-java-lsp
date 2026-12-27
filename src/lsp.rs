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
// Content-Length must precede the body. The synchronous server cannot
// receive edits during this immutable query, so a second walk can stream
// multi-page results without keeping the full set of locations in memory.
fn write_locations(
    p: &Provider,
    request: &Value,
    id: &Value,
    out: &mut impl Write,
) -> io::Result<()> {
    let prefix = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":["#);
    let mut chunk = Vec::new();
    let mut walk = |mut send: Option<&mut dyn Write>| -> io::Result<(usize, bool)> {
        let mut req = request.clone();
        let mut first = true;
        let mut length = 0usize;
        let mut paged = false;
        loop {
            let page = p.query(&req);
            chunk.clear();
            for item in page["items"].as_array().ok_or(io::ErrorKind::InvalidData)? {
                if item["confidence"] != "exact" {
                    continue;
                }
                if !first {
                    chunk.push(b',');
                }
                first = false;
                chunk.extend_from_slice(br#"{"uri":"#);
                serde_json::to_writer(&mut chunk, &item["uri"])?;
                chunk.extend_from_slice(br#","range":"#);
                serde_json::to_writer(&mut chunk, &item["range"])?;
                chunk.push(b'}');
            }
            length = length
                .checked_add(chunk.len())
                .ok_or(io::ErrorKind::InvalidData)?;
            if let Some(sink) = send.as_mut() {
                sink.write_all(&chunk)?;
            }
            if page["nextCursor"].is_null() {
                break;
            }
            paged = true;
            req["cursor"] = page["nextCursor"].clone();
        }
        Ok((length, paged))
    };
    let (bytes, paged) = walk(None)?;
    let length = bytes + prefix.len() + 2;
    write!(out, "Content-Length: {length}\r\n\r\n{prefix}")?;
    if paged {
        walk(Some(out))?;
    } else {
        out.write_all(&chunk)?;
    }
    out.write_all(b"]}")?;
    out.flush()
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
                let request = json!({
                "contract":"H1","requestId":id,"workspaceId":"stdio","sessionId":"stdio",
                "revision":revision,"limit":200,"operation":method.trim_start_matches("textDocument/"),
                "document":{"uri":uri,"version":versions.get(uri.as_str().unwrap_or_default()).copied().unwrap_or(1)},
                "position":params["position"],"includeDeclaration":params["context"]["includeDeclaration"]==true
                });
                if !id.is_null() {
                    write_locations(p, &request, id, &mut out).map_err(|_| "stdout")?;
                }
                continue;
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
