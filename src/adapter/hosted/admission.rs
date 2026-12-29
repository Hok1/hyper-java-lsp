//! Temporary Java tree and extraction allowance, not a source size limit.
use hyper_lsp_core::{Cancellation, Error, Result};
use tree_sitter::{ParseOptions, Parser, Tree};

// Windows measured 6000 methods: ~300 B/token with both semantic views alive.
// Include headroom for allocation granularity. Output has a separate Core lease.
const TOKEN_BYTES: usize = 384;

pub(super) fn estimate(text: &str, floor: usize, c: &Cancellation) -> Result<usize> {
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    let bytes = text.as_bytes();
    if bytes.len().saturating_mul(TOKEN_BYTES) <= floor {
        return Ok(floor);
    }
    let mut i = 0;
    let mut tokens = 0usize;
    let mut word = false;
    let mut end: &[u8] = b"";
    let mut escaped = false;
    while i < bytes.len() {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        let tail = &bytes[i..];
        let b = tail[0];
        i += 1;
        if !end.is_empty() {
            if escaped {
                escaped = false;
            } else if end == b"\n" && matches!(b, b'\n' | b'\r') {
                end = b"";
            } else if tail.starts_with(end) {
                i += end.len() - 1;
                end = b"";
            } else if end != b"*/" && end != b"\n" {
                if b == b'\\' {
                    escaped = true;
                    tokens += 1;
                } else if end.len() == 1 && matches!(b, b'\n' | b'\r') {
                    end = b"";
                }
            }
            continue;
        }
        let next = b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || !b.is_ascii();
        if !(b.is_ascii_whitespace() || next && word) {
            tokens += 1;
        }
        word = next;
        match tail {
            [b'/', b'/', ..] => {
                end = b"\n";
                i += 1;
            }
            [b'/', b'*', ..] => {
                end = b"*/";
                i += 1;
            }
            [b'"', b'"', b'"', ..] => {
                end = b"\"\"\"";
                i += 2;
            }
            [b'"', ..] => end = b"\"",
            [b'\'', ..] => end = b"'",
            _ => {}
        }
    }
    Ok(floor.max(tokens.saturating_mul(TOKEN_BYTES)))
}

pub(super) fn parse(p: &mut Parser, text: &str, c: &Cancellation) -> Result<Tree> {
    interruptible(p, text, || c.cancelled())
}
fn interruptible(p: &mut Parser, text: &str, mut stop: impl FnMut() -> bool) -> Result<Tree> {
    if stop() {
        return Err(Error::Cancelled);
    }
    let bytes = text.as_bytes();
    let mut interrupted = false;
    let mut check = |_: &tree_sitter::ParseState| {
        interrupted = stop();
        interrupted
    };
    let tree = p.parse_with_options(
        &mut |offset, _| bytes.get(offset..).unwrap_or_default(),
        None,
        Some(ParseOptions::new().progress_callback(&mut check)),
    );
    if interrupted || stop() {
        p.reset();
        return Err(Error::Cancelled);
    }
    tree.ok_or(Error::Unavailable)
}
#[cfg(test)]
#[path = "../../../tests/support/tree_checks.rs"]
mod tests;
