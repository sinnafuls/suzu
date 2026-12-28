//! Exports of registry keys as `.reg` text, and comparing two of them.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::io;

use crate::registry::{Key, Value};

const HEADER: &str = "Windows Registry Editor Version 5.00";
const ROOT: &str = "HKEY_LOCAL_MACHINE";

/// Key and value name to what is there. Permissions are under `PERMISSIONS`.
type Entries = BTreeMap<(String, String), String>;
const PERMISSIONS: &str = "permissions of this key";

/// Everything in a key and below it.
pub fn export(hive: &Key, path: &str) -> io::Result<String> {
    let mut text = format!("{HEADER}\r\n");
    add(hive, path, &mut text)?;
    Ok(text)
}

fn add(hive: &Key, path: &str, text: &mut String) -> io::Result<()> {
    let Some(key) = hive.open(path)? else {
        return Ok(());
    };
    // Writing to a string cannot fail.
    let _ = write!(text, "\r\n[{ROOT}\\{path}]\r\n; {}\r\n", key.permissions()?);
    for (name, value) in key.values()? {
        let name = if name.is_empty() {
            "@".to_owned()
        } else {
            quote(&name)
        };
        let _ = write!(text, "{name}={}\r\n", describe(&value));
    }
    for child in key.keys()? {
        add(hive, &format!("{path}\\{child}"), text)?;
    }
    Ok(())
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// As `regedit` writes it, except that long lines are not split.
fn describe(value: &Value) -> String {
    if let Some(number) = value.as_dword() {
        return format!("dword:{number:08x}");
    }
    // Only strings that come out the same when they are read back.
    if let Some(text) = value.strings().map(|parts| parts.concat())
        && *value == Value::string(&text)
        && !text.chars().any(char::is_control)
    {
        return quote(&text);
    }
    let bytes: Vec<String> = value.data.iter().map(|b| format!("{b:02x}")).collect();
    let kind = match value.kind {
        3 => "hex".to_owned(),
        kind => format!("hex({kind:x})"),
    };
    format!("{kind}:{}", bytes.join(","))
}

/// Reads text that [`export`] wrote. `None` if it is something else.
fn parse(text: &str) -> Option<Entries> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut entries = Entries::new();
    let mut key = String::new();
    for line in lines.filter(|line| !line.is_empty()) {
        if let Some(name) = line.strip_prefix('[') {
            let path = name.strip_suffix(']')?.strip_prefix(ROOT)?;
            key = path.strip_prefix('\\')?.to_owned();
        } else if let Some(permissions) = line.strip_prefix("; ") {
            entries.insert((key.clone(), PERMISSIONS.into()), permissions.into());
        } else {
            let (name, value) = line.split_at(name_length(line)?);
            entries.insert((key.clone(), name.into()), value.strip_prefix('=')?.into());
        }
    }
    Some(entries)
}

/// How long the name at the start of a line is: `@`, or up to the quote that
/// is not escaped.
fn name_length(line: &str) -> Option<usize> {
    if line.starts_with('@') {
        return Some(1);
    }
    let mut escaped = false;
    let inside = line.strip_prefix('"')?;
    let end = inside.find(|c| {
        let ends = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        ends
    })?;
    Some(end + 2)
}

/// What a value was when the backup was made.
#[derive(Debug, PartialEq)]
pub enum Before {
    Missing,
    Number(u32),
    Other,
}

pub fn lookup(backup: &str, path: &str, name: &str) -> io::Result<Before> {
    let entries = parse(backup).ok_or_else(damaged)?;
    let found = entries.iter().find(|((key, value), _)| {
        key.eq_ignore_ascii_case(path) && value.eq_ignore_ascii_case(&quote(name))
    });
    Ok(match found {
        None => Before::Missing,
        Some((_, text)) => text
            .strip_prefix("dword:")
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map_or(Before::Other, Before::Number),
    })
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a backup file is damaged")
}

/// Every difference between two exports, in words. Empty when there is none.
pub fn compare(before: &str, after: &str) -> io::Result<Vec<String>> {
    let before = parse(before).ok_or_else(damaged)?;
    let after = parse(after).ok_or_else(damaged)?;
    let mut differences = Vec::new();
    for ((key, name), old) in &before {
        match after.get(&(key.clone(), name.clone())) {
            Some(new) if new == old => {}
            Some(new) => differences.push(format!(
                "changed: {key} {name}\n    was {old}\n    now {new}"
            )),
            None => differences.push(format!("missing: {key} {name}\n    was {old}")),
        }
    }
    for ((key, name), new) in &after {
        if !before.contains_key(&(key.clone(), name.clone())) {
            differences.push(format!("new: {key} {name}\n    now {new}"));
        }
    }
    Ok(differences)
}

/// `.reg` files are UTF-16 with a byte order mark.
pub fn encode(text: &str) -> Vec<u8> {
    let units = [0xfeff].into_iter().chain(text.encode_utf16());
    units.flat_map(u16::to_le_bytes).collect()
}

pub fn decode(bytes: &[u8]) -> io::Result<String> {
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|pair| pair.try_into().map(u16::from_le_bytes))
        .collect::<Result<_, _>>()
        .map_err(|_| damaged())?;
    let text = units.strip_prefix(&[0xfeff]).ok_or_else(damaged)?;
    String::from_utf16(text).map_err(|_| damaged())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_names_and_values_survive() {
        let names = ["a\"=b", "back\\", "{x},6", "ünï 水", "="];
        let mut text = format!("{HEADER}\r\n\r\n[{ROOT}\\A]\r\n; O:SY\r\n@=\"x\"\r\n");
        for (i, name) in names.iter().enumerate() {
            text += &format!("{}={}\r\n", quote(name), describe(&Value::dword(i as u32)));
        }
        let text = decode(&encode(&text)).unwrap();
        for (i, name) in names.iter().enumerate() {
            assert_eq!(lookup(&text, "a", name).unwrap(), Before::Number(i as u32));
        }
        assert_eq!(lookup(&text, "a", "none").unwrap(), Before::Missing);
        assert!(lookup("junk", "a", "b").is_err() && decode(b"abc").is_err());
        assert_eq!(compare(&text, &text).unwrap(), Vec::<String>::new());
        let other = text
            .replace("dword:00000002", "dword:00000009")
            .replace("; O:SY", "; O:BA");
        assert_eq!(compare(&text, &other).unwrap().len(), 2);
    }

    #[test]
    fn values_are_written_like_regedit_does() {
        assert_eq!(describe(&Value::string("a\\b")), "\"a\\\\b\"");
        let list = Value {
            kind: 7,
            data: vec![0x61, 0, 0, 0, 0, 0],
        };
        assert_eq!(describe(&list), "hex(7):61,00,00,00,00,00");
        let binary = Value {
            kind: 3,
            data: vec![1, 0xab],
        };
        assert_eq!(describe(&binary), "hex:01,ab");
        let cut_off = Value {
            kind: 1,
            data: vec![0x61],
        };
        assert_eq!(describe(&cut_off), "hex(1):61");
    }
}
