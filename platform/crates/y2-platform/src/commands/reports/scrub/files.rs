//! One file's bytes, scrubbed by its kind: JSON documents value by value, JSON lines as text with
//! their private keys' strings replaced, archives member by member, anything else as text.
// SPDX-License-Identifier: GPL-2.0-only
use super::{pyre, tarball, Captures, OnceLock, Regex, Scrubber, PRIVATE_KEYS, S, SECTION_MAX};
use crate::commands::reports::loads_text;

fn keys() -> String {
    let mut keys = PRIVATE_KEYS.to_vec();
    keys.sort();
    keys.join("|")
}

/// A line with a private key holding a list or object, or a Bluetooth peer's address, goes value by
/// value.
fn structured() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        pyre::constant(&format!(
            r#"(?i)"(?:{})"[{S}]*:[{S}]*[\[{{]|"address"[{S}]*:"#,
            keys()
        ))
    })
}

fn private_string() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        pyre::constant(&format!(
            r#"(?i)"({})"([{S}]*:[{S}]*)"((?:[^"\\\n]|\\[^\n])*)("|\\?(?m:$))"#,
            keys()
        ))
    })
}

fn private_group() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| pyre::constant(&format!(r#"(?i)"({})"[{S}]*:[{S}]*([\[{{])"#, keys())))
}

fn peer() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pyre::lazy(
        &CELL,
        &format!(r#""address"[{S}]*:[{S}]*"[0-9A-Fa-f]{{2}}[:_-][0-9A-Fa-f]{{2}}[:_-]"#),
    )
}

fn peer_name() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pyre::lazy(
        &CELL,
        &format!(r#"("(?:name|alias)"[{S}]*:[{S}]*)"(?:[^"\\\n]|\\[^\n])+("|\\?(?m:$))"#),
    )
}

/// JSON lines are scrubbed as one text (every string in them passes the same patterns and known
/// values): value by value, the logs of one report took ≈45 s on the Y2. A private key's string value
/// is replaced in the text too, also one a power loss cut before its closing quote.
fn private_strings(scrubber: &mut Scrubber, line: &str) -> String {
    private_string()
        .replace_all(line, |caps: &Captures| {
            if caps[3].is_empty() {
                return caps[0].to_owned();
            }
            scrubber.count("private_key");
            format!(
                "\"{}\"{}\"<{}>{}",
                &caps[1],
                &caps[2],
                caps[1].to_lowercase(),
                &caps[4]
            )
        })
        .into_owned()
}

/// The end of the list or object that opens at `from`; the text's end when it was cut.
fn closing(text: &str, from: usize) -> usize {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for (i, c) in text[from..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '[' | '{' if !quoted => depth += 1,
            ']' | '}' if !quoted => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return from + i + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// The private keys of JSON that does not parse (cut by a power loss, or quoted in a log line): their
/// strings, lists and objects and a Bluetooth peer's name go, as in `Scrubber::value`.
fn private_fields(scrubber: &mut Scrubber, text: &str) -> String {
    if !text.contains('"') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    while let Some(caps) = private_group().captures_at(text, copied) {
        let Some(open) = caps.get(2) else {
            break;
        };
        scrubber.count("private_key");
        out.push_str(&text[copied..open.start()]);
        out.push_str(&format!("\"<{}>\"", caps[1].to_lowercase()));
        copied = closing(text, open.start());
    }
    out.push_str(&text[copied..]);
    let out = private_strings(scrubber, &out);
    if !peer().is_match(&out) {
        return out;
    }
    peer_name()
        .replace_all(&out, "${1}\"<bt_name>${2}")
        .into_owned()
}

fn damaged(scrubber: &mut Scrubber, text: &str) -> String {
    let plain = private_fields(scrubber, text);
    scrubber.text_as(&plain, true)
}

/// A log; its lines may quote JSON.
fn plain(scrubber: &mut Scrubber, text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| private_fields(scrubber, line))
        .collect();
    scrubber.text(&lines.join("\n"))
}

/// One JSON line.
fn json_line(scrubber: &mut Scrubber, line: &str) -> String {
    if !structured().is_match(line) {
        let plain = private_strings(scrubber, line);
        return scrubber.text_as(&plain, true);
    }
    match loads_text(line) {
        Some(value) => {
            let clean = scrubber.value(&value, None);
            serde_json::to_string(&clean).unwrap_or_default()
        }
        None => damaged(scrubber, line),
    }
}

fn json_lines(scrubber: &mut Scrubber, text: &str) -> String {
    let lines: Vec<String> = pyre::splitlines(text)
        .iter()
        .map(|line| json_line(scrubber, line))
        .collect();
    lines.join("\n") + "\n"
}

/// A command's output: JSON, JSON lines, damaged JSON or a text.
pub fn output(scrubber: &mut Scrubber, text: &str) -> String {
    if let Some(value) = loads_text(text) {
        let clean = scrubber.value(&value, None);
        return serde_json::to_string_pretty(&clean).unwrap_or_default();
    }
    let mut start = text.chars().filter(|c| !pyre::isspace(*c));
    // Not the kernel log's "[    0.000000]".
    if !matches!(
        (start.next(), start.next()),
        (Some('{'), Some('"')) | (Some('['), Some('{' | '[' | '"'))
    ) {
        return plain(scrubber, text);
    }
    let first = pyre::splitlines(text).first().copied().and_then(loads_text);
    if first.is_some() {
        return json_lines(scrubber, text);
    }
    damaged(scrubber, text)
}

/// One file's bytes, scrubbed by its kind (JSON, JSON lines, tar, text).
pub fn blob(scrubber: &mut Scrubber, path: &str, data: &[u8]) -> Vec<u8> {
    if path.ends_with(".tar") || path.ends_with(".tar.gz") {
        return tar(scrubber, data, path.ends_with(".gz"));
    }
    let text = String::from_utf8_lossy(data);
    let clean = if path.ends_with(".jsonl") {
        json_lines(scrubber, &text)
    } else if !path.ends_with(".json") {
        plain(scrubber, &text)
    } else if let Some(value) = loads_text(&text) {
        let clean = scrubber.value(&value, None);
        serde_json::to_string_pretty(&clean).unwrap_or_default()
    } else {
        damaged(scrubber, &text)
    };
    clean.into_bytes()
}

/// The members of a retained tar (boot archives, Reborn diagnostics), each scrubbed.
pub fn tar(scrubber: &mut Scrubber, data: &[u8], compressed: bool) -> Vec<u8> {
    let Ok(members) = tarball::members(data, compressed, 64, |m| {
        m.regular && m.size <= SECTION_MAX as u64
    }) else {
        return Vec::new();
    };
    let mut writer = tarball::Writer::new();
    for (member, body) in members {
        let Some(body) = body else {
            continue;
        };
        let clean = blob(scrubber, &member.name, &body);
        let name = scrubber.text(&member.name);
        writer.add(
            &tarball::Info::file(&name, clean.len(), member.mtime as i64, 0o600),
            &clean,
        );
    }
    writer.finish()
}
