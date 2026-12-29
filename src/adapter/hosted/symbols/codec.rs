//! Versioned workspace declarations, in original H1 site order.
use super::*;
use crate::SITE_KINDS as KINDS;
// URI, saved digest and transaction identity belong to Core. Records in
// this block follow Unit order. Lengths and coordinates are independent:
// e.g. normalized configuration keys are shorter than their source spans.
fn role(uri: &str) -> Result<u8> {
    if uri.ends_with(".java") {
        Ok(b'J')
    } else if uri.ends_with("/pom.xml") {
        Ok(b'P')
    } else if uri.ends_with(".xml") {
        Ok(b'M')
    } else if config::supported(uri) {
        Ok(b'C')
    } else {
        Err(Error::Invalid)
    }
}
fn number(buf: &mut Vec<u8>, value: usize) -> Result<()> {
    buf.extend(
        u32::try_from(value)
            .map_err(|_| Error::Invalid)?
            .to_le_bytes(),
    );
    Ok(())
}
fn string(buf: &mut Vec<u8>, value: &str) -> Result<()> {
    number(buf, value.len())?;
    buf.extend(value.as_bytes());
    Ok(())
}
pub(super) fn pack(
    uri: &str,
    sites: &[crate::Site],
    gap: bool,
    c: &Cancellation,
) -> Result<Vec<u8>> {
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    let tag = role(uri)?;
    if tag == b'P' && (!sites.is_empty() || gap) {
        return Err(Error::Invalid);
    }
    let mut buf = vec![b'S', 1, tag, u8::from(gap)];
    number(&mut buf, sites.iter().filter(|s| !s.call).count())?;
    let mut owner = "";
    for s in sites {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if s.call {
            continue;
        }
        let kind = KINDS
            .iter()
            .position(|&k| k == s.kind)
            .ok_or(Error::Invalid)?;
        let changed = s.owner.as_ref() != owner;
        buf.push(u8::try_from(kind).map_err(|_| Error::Invalid)? | if changed { 128 } else { 0 });
        if changed {
            owner = &s.owner;
            string(&mut buf, owner)?;
        }
        string(&mut buf, &s.name)?;
        for n in [s.line, s.col, s.end] {
            buf.extend(n.to_le_bytes());
        }
    }
    Ok(buf)
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn read_exact(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len).ok_or(Error::Invalid)?;
        self.0 = rest;
        Ok(head)
    }
    fn num(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.read_exact(4)?.try_into().map_err(|_| Error::Invalid)?,
        ))
    }
    fn string(&mut self) -> Result<&'a str> {
        let len = self.num()? as usize;
        std::str::from_utf8(self.read_exact(len)?).map_err(|_| Error::Invalid)
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Row<'a> {
    kind: &'static str,
    pub(super) name: &'a str,
    owner: &'a str,
    line: u32,
    col: u32,
    end: u32,
}
impl Row<'_> {
    pub(super) fn site(&self) -> crate::Site {
        crate::Site {
            kind: self.kind,
            name: self.name.into(),
            owner: self.owner.into(),
            line: self.line,
            col: self.col,
            end: self.end,
            call: false,
            args: Box::default(),
        }
    }
}
// Only staged output is valid, and only after both this scan and the host
// visit succeed. No allocation proportional to a count in the payload.
#[cfg(test)]
pub(super) fn scan(
    uri: &str,
    bytes: &[u8],
    c: &Cancellation,
    mut visit: impl FnMut(Row<'_>) -> Result<()>,
) -> Result<bool> {
    advance(uri, bytes, c, &mut None, |row| {
        visit(row)?;
        Ok(true)
    })
}

// Only byte ranges refer to the pending block. Do not allocate owners or
// rescan declarations on earlier pages of a dense file.
pub(super) struct Position {
    at: usize,
    left: u32,
    owner: std::ops::Range<usize>,
}
pub(super) fn advance(
    uri: &str,
    bytes: &[u8],
    c: &Cancellation,
    position: &mut Option<Position>,
    mut visit: impl FnMut(Row<'_>) -> Result<bool>,
) -> Result<bool> {
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    let mut input = Input(bytes);
    let tag = role(uri)?;
    if input.read_exact(3)? != [b'S', 1, tag] {
        return Err(Error::Invalid);
    }
    let gap = match input.read_exact(1)?[0] {
        0 => false,
        1 => true,
        _ => return Err(Error::Invalid),
    };
    let count = input.num()?;
    if tag == b'P' && (count != 0 || gap) {
        return Err(Error::Invalid);
    }
    let mut pos = position.take().unwrap_or(Position {
        at: bytes.len() - input.0.len(),
        left: count,
        owner: 0..0,
    });
    input.0 = bytes.get(pos.at..).ok_or(Error::Invalid)?;
    let mut owner = std::str::from_utf8(bytes.get(pos.owner.clone()).ok_or(Error::Invalid)?)
        .map_err(|_| Error::Invalid)?;
    while pos.left > 0 {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        let code = input.read_exact(1)?[0];
        let kind = *KINDS.get((code & 127) as usize).ok_or(Error::Invalid)?;
        if code & 128 != 0 {
            owner = input.string()?;
            let end = bytes.len() - input.0.len();
            pos.owner = end - owner.len()..end;
        }
        let name = input.string()?;
        let (line, col, end) = (input.num()?, input.num()?, input.num()?);
        if col > end {
            return Err(Error::Invalid);
        }
        if !visit(Row {
            kind,
            name,
            owner,
            line,
            col,
            end,
        })? {
            *position = Some(pos);
            return Ok(gap);
        }
        pos.left -= 1;
        pos.at = bytes.len() - input.0.len();
    }
    if !input.0.is_empty() {
        return Err(Error::Invalid);
    }
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(gap)
}
