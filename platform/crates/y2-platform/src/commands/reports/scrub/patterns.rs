//! Where the scrubber finds music paths, URLs, e-mail addresses, serial numbers, MAC and IP
//! addresses: Python's patterns (report.py), lookbehinds checked by hand.
// SPDX-License-Identifier: GPL-2.0-only
use super::{lazy, parse_ipv6, pyre, OnceLock, Regex, S};

const MEDIA_EXTENSIONS: &str = "flac|mp3|m4a|mp4|aac|ogg|oga|opus|wav|aiff?|ape|wv|dsf|dff|alac|\
                                jpe?g|png|webp|bmp|gif|txt|cue|m3u8?|pls|lrc";

fn media_start() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    lazy(&CELL, r"(?i)(?:/run)?/media/")
}

fn media_extension() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        pyre::constant(&format!(
            r#"(?i)\.({MEDIA_EXTENSIONS})(?:[{S}"',:;)\]\\]|\z)"#
        ))
    })
}

/// Where a path from `from` surely ends: the line, a tab, or (`json`: raw JSON) the closing quote.
fn media_limit(text: &str, from: usize, json: bool) -> usize {
    let mut chars = text[from..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\n' | '\t' => return from + i,
            '"' if json => return from + i,
            '\\' if json => {
                if matches!(chars.next(), None | Some((_, 'n' | 't' | 'r'))) {
                    return from + i;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// Whether the text after a name still is the path (`My.mp3 collection/Secret`): a slash inside a
/// word, unless the name was closed (`x.mp3: Input/output error`).
fn media_continues(rest: &str) -> bool {
    !rest.starts_with([':', '"', '\\'])
        && rest.find('/').is_some_and(|at| {
            pyre::before(rest, at).is_some_and(|c| !pyre::isspace(c) && !"\"'([=,:;".contains(c))
        })
}

/// The path from `from` within `limit`: its end and extension. A name may hold quotes and spaces, so
/// the last extension counts; without one the rest goes too: privacy before context.
fn media_end(text: &str, from: usize, limit: usize, json: bool) -> (usize, Option<&str>) {
    let mut limit = limit;
    // A path in quotes ends at the last such quote.
    if let Some(quote) = pyre::before(text, from).filter(|c| matches!(c, '"' | '\'')) {
        if quote == '\'' || !json || text[..from - 1].ends_with('\\') {
            if let Some(at) = text[from..limit].rfind(quote) {
                let end = from + at;
                if !media_continues(&text[end + 1..limit]) {
                    limit = from + text[from..end].trim_end_matches('\\').len();
                }
            }
        }
    }
    let path = &text[from..limit];
    let last = media_extension().captures_iter(path).last();
    if let Some(m) = last.and_then(|c| c.get(1)) {
        if !media_continues(&path[m.end()..]) {
            return (from + m.end(), Some(&path[m.start()..m.end()]));
        }
    }
    (from + pyre::rstrip(path).len(), None)
}

/// Every music path replaced: `replace(path, extension)`.
pub(super) fn media_sub(
    text: &str,
    json: bool,
    mut replace: impl FnMut(&str, Option<&str>) -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    while let Some(start) = media_start().find_at(text, copied) {
        // Up to the next path of the text: each piece is looked at once.
        let (mut next, mut at) = (text.len(), start.end());
        while let Some(found) = media_start().find_at(text, at) {
            if pyre::before(text, found.start())
                .is_some_and(|c| pyre::isspace(c) || "\"'([{=,:;<>|".contains(c))
            {
                next = found.start();
                break;
            }
            at = found.end();
        }
        let limit = media_limit(&text[..next], start.end(), json);
        let (end, extension) = media_end(text, start.start(), limit, json);
        let end = end.max(start.end());
        out.push_str(&text[copied..start.start()]);
        out.push_str(&replace(&text[start.start()..end], extension));
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

pub(super) fn url() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    lazy(
        &CELL,
        &format!(r#"(?i)(https?|wss?|ftp|mms|rtsp|icy)://([^/{S}"'<>?#]+)([^{S}"'<>]*)"#),
    )
}

/// The account before a host, whatever the scheme.
pub(super) fn userinfo() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    lazy(&CELL, &format!(r#"://[^/{S}"<>]*@"#))
}

/// A network's name or key as a radio log writes it (`SSID='x'`, `ssid="x"`, `psk=x`).
pub(super) fn network_field() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    lazy(
        &CELL,
        &format!(
            r#"(?i)(ssid|psk|passphrase|password)([{S}]*[=:][{S}]*|[{S}]+)(?:(\\?")((?:[^"\\\n]|\\[^"\n])+)\\?"|(')([^\n]+?)'(?:[{S}"\\,;)\]]|\z)|([^{S}"'<>\\\[{{,;)]+))"#
        ),
    )
}

// Every pattern starts only at a boundary and is bounded: a long run of hex or letters (a hash, a key,
// a corrupt log) must not make a scan quadratic.
pub(super) fn email() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    lazy(
        &CELL,
        r"([A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]{1,63}(?:\.[A-Za-z0-9-]{1,63}){0,8}\.[A-Za-z]{2,24})(?:[^A-Za-z0-9-]|\z)",
    )
}

pub(super) fn serial_field() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    lazy(
        &CELL,
        &format!(
            r#"(?i)(serial(?:_?(?:number|no))?|cid|machine[-_]id|(?:part)?uuid)([{S}]*[:=][{S}]*"?)([0-9A-Za-z-]{{8,}})"#
        ),
    )
}

pub(super) fn hex(b: u8) -> bool {
    b.is_ascii_hexdigit()
}

/// The IPv6 address in the run of hex digits and colons at `from..end`, freed of the word or message
/// a colon joins to it (`server:ADDRESS: unreachable`), with an IPv4 tail. No value where the address
/// cannot be told from its neighbours.
fn ipv6_in(text: &str, mut from: usize, end: usize) -> Option<(usize, usize, Option<u128>)> {
    let mut to = end;
    let first = text[from..to].find(':')?;
    if first > 4 || pyre::before(text, from).is_some_and(|c| c.is_ascii_alphanumeric()) {
        from += first + 1;
    }
    let next = pyre::after(text, end);
    if next == Some('.') {
        let tail = from + text[from..to].rfind(':')? + 1;
        if let Some(stop) = ipv4_at(text, tail) {
            let low = u32::from(text[tail..stop].parse::<std::net::Ipv4Addr>().ok()?);
            let whole = format!("{}{:x}:{:x}", &text[from..tail], low >> 16, low & 0xffff);
            return parse_ipv6(&whole).map(|address| (from, stop, Some(address)));
        }
    }
    if next.is_some_and(|c| c.is_ascii_alphanumeric()) {
        to = from + text[from..to].rfind(':')? + 1;
        let cut = &text[from..to];
        if cut.ends_with("::") && cut.matches(':').count() < 3 {
            return None; // "e2::name"
        }
    }
    let joined = |colons: usize| colons == 1 || colons == 3;
    let run = &text[from..to];
    if joined(run.len() - run.trim_start_matches(':').len()) {
        from += 1;
    }
    let run = &text[from..to];
    if joined(run.len() - run.trim_end_matches(':').len()) {
        to -= 1;
    }
    let found = &text[from..to];
    if found.split(':').count() > 8
        && !found.contains("::")
        && found.split(':').any(|group| group.len() > 2)
    {
        return Some((from, to, None)); // a port or a word beside a whole address
    }
    parse_ipv6(found).map(|address| (from, to, Some(address)))
}

/// Every IPv6 address: `replace(text, address)`.
pub(super) fn ipv6_sub(
    text: &str,
    mut replace: impl FnMut(&str, Option<u128>) -> String,
) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        let run = bytes[at..]
            .iter()
            .take_while(|&&b| hex(b) || b == b':')
            .count();
        let end = at + run.max(1);
        let found = bytes[at..end].iter().filter(|&&b| b == b':').count() >= 2;
        at = end;
        if let Some((from, to, address)) = found.then(|| ipv6_in(text, end - run, end)).flatten() {
            out.push_str(&text[copied..from]);
            out.push_str(&replace(&text[from..to], address));
            copied = to;
            at = to.max(end);
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// MAC's `(?<![0-9A-Fa-f])hh(sep)hh\2hh\2hh\2hh\2hh(?![0-9A-Fa-f])` at byte `at`.
fn mac_at(text: &str, at: usize) -> bool {
    let b = text.as_bytes();
    if at + 17 > b.len() || (at > 0 && hex(b[at - 1])) {
        return false;
    }
    let sep = b[at + 2];
    if !matches!(sep, b':' | b'_' | b'-') {
        return false;
    }
    (0..6).all(|i| hex(b[at + i * 3]) && hex(b[at + i * 3 + 1]))
        && (1..6).all(|i| b[at + i * 3 - 1] == sep)
        && !b.get(at + 17).copied().is_some_and(hex)
}

pub fn mac_search(text: &str) -> bool {
    (0..text.len()).any(|at| mac_at(text, at))
}

pub(super) fn mac_sub(text: &str, mut replace: impl FnMut(&str, usize) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while at + 17 <= text.len() {
        if mac_at(text, at) {
            out.push_str(&text[copied..at]);
            out.push_str(&replace(text, at));
            at += 17;
            copied = at;
        } else {
            at += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// IPV4: `(?<![\d.])(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?![\d.]|\.\d)` (Unicode digits).
fn ipv4_at(text: &str, at: usize) -> Option<usize> {
    if pyre::before(text, at).is_some_and(|c| c == '.' || pyre::isdecimal(c)) {
        return None;
    }
    let mut i = at;
    for part in 0..4 {
        let start = i;
        let mut count = 0;
        while let Some(c) = pyre::after(text, i) {
            if !pyre::isdecimal(c) {
                break;
            }
            count += 1;
            i += c.len_utf8();
        }
        if count == 0 || count > 3 || i == start {
            return None;
        }
        let next = pyre::after(text, i);
        if part < 3 {
            if next != Some('.') {
                return None;
            }
            i += 1;
        } else if next.is_some_and(|c| c == '.' || pyre::isdecimal(c)) {
            return None;
        }
    }
    Some(i)
}

pub(super) fn ipv4_sub(text: &str, mut replace: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while at < text.len() {
        let c = pyre::after(text, at).expect("in text");
        if pyre::isdecimal(c) {
            if let Some(end) = ipv4_at(text, at) {
                out.push_str(&text[copied..at]);
                out.push_str(&replace(&text[at..end]));
                copied = end;
                at = end;
                continue;
            }
        }
        at += c.len_utf8();
    }
    out.push_str(&text[copied..]);
    out
}
