//! `results/INDEX.md`: one line per measurement.

use std::collections::HashMap;

use crate::search::squash;

/// How the headphone is worn. In the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Form {
    InEar,
    Earbud,
    OverEar,
    Unknown,
}

impl Form {
    pub fn name(self) -> &'static str {
        match self {
            Self::InEar => "In-ear",
            Self::Earbud => "Earbud",
            Self::OverEar => "Over-ear",
            Self::Unknown => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measurement {
    pub measurer: String,
    pub rig: Option<String>,
    pub form: Form,
    /// Its folder below `results`, decoded.
    pub path: Vec<String>,
}

/// A headphone and everyone's measurements of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub measurements: Vec<Measurement>,
    /// The name as the search compares it.
    pub(crate) key: String,
    /// Where words start in `key`.
    pub(crate) starts: Vec<usize>,
    /// Who measured it, for the search.
    pub(crate) measurers: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    /// Sorted by name.
    pub models: Vec<Model>,
    /// List entries that could not be read.
    pub skipped: Vec<String>,
}

impl Index {
    pub fn measurements(&self) -> usize {
        self.models.iter().map(|m| m.measurements.len()).sum()
    }
}

/// Reads the whole index. Text that is not a list entry is ignored.
pub fn parse(text: &str) -> Index {
    let mut index = Index::default();
    let mut places: HashMap<String, usize> = HashMap::new();
    for line in text.lines().map(str::trim) {
        if !line.starts_with("- ") {
            continue;
        }
        let Some((name, measurement)) = parse_line(line) else {
            index.skipped.push(line.to_owned());
            continue;
        };
        let place = *places.entry(name.clone()).or_insert_with(|| {
            let (key, starts) = squash(&name);
            index.models.push(Model {
                name,
                measurements: Vec::new(),
                key,
                starts,
                measurers: Vec::new(),
            });
            index.models.len() - 1
        });
        index.models[place].measurements.push(measurement);
    }
    for model in &mut index.models {
        model
            .measurements
            .sort_by_cached_key(|m| (m.form, m.measurer.to_lowercase(), m.rig.clone()));
        let mut measurers: Vec<String> = model
            .measurements
            .iter()
            .map(|m| squash(&m.measurer).0)
            .collect();
        measurers.sort_unstable();
        measurers.dedup();
        model.measurers = measurers;
    }
    index.models.sort_by_cached_key(|m| m.name.to_lowercase());
    index
}

/// `- [Name](./measurer/rig in-ear/Name) by measurer on rig`
fn parse_line(line: &str) -> Option<(String, Measurement)> {
    // Names and paths hold brackets of their own, so look for the pairs.
    let (name, rest) = line.strip_prefix("- [")?.split_once("](./")?;
    let (link, by) = rest.rsplit_once(") by ")?;
    let (measurer, rig) = match by.split_once(" on ") {
        Some((measurer, rig)) => (measurer, Some(rig.to_owned())),
        None => (by, None),
    };
    let path: Vec<String> = link.split('/').map(decode).collect::<Option<_>>()?;
    let safe = |part: &String| !matches!(part.as_str(), "" | "." | "..");
    if name.is_empty() || measurer.is_empty() || path.len() < 2 || !path.iter().all(safe) {
        return None;
    }
    let form = match path[path.len() - 2].rsplit(' ').next()? {
        "in-ear" => Form::InEar,
        "earbud" => Form::Earbud,
        "over-ear" => Form::OverEar,
        _ => Form::Unknown,
    };
    Some((
        name.to_owned(),
        Measurement {
            measurer: measurer.to_owned(),
            rig,
            form,
            path,
        },
    ))
}

/// Undoes percent encoding. `None` when that does not leave usable text.
fn decode(part: &str) -> Option<String> {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = part
            .get(i + 1..i + 3)
            .filter(|_| bytes[i] == b'%')
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        // A lone `%` stands for itself.
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    let text = String::from_utf8(out).ok()?;
    // Neither can be part of one folder's name.
    (!text.contains(['/', '\\']) && !text.chars().any(char::is_control)).then_some(text)
}

/// Encodes everything but letters, digits and `-._~`.
pub(crate) fn encode(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for byte in part.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awkward_lines() {
        let line = "- [1MORE Aero (ANC Off)](./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)) by HypetheSonics on GRAS RA0045";
        let (name, m) = parse_line(line).unwrap();
        assert_eq!(name, "1MORE Aero (ANC Off)");
        assert_eq!(m.path[2], "1MORE Aero (ANC Off)");
        assert_eq!(
            (m.form, m.rig.as_deref()),
            (Form::InEar, Some("GRAS RA0045"))
        );

        let line = "- [A & B, [x]](./M/Bruel%20&%20Kjaer%204620%20in-ear/A%20%26%20B,%20[x]) by M";
        let (name, m) = parse_line(line).unwrap();
        assert_eq!(
            (name.as_str(), m.path[2].as_str()),
            ("A & B, [x]", "A & B, [x]")
        );
        assert_eq!(m.rig, None);
    }

    #[test]
    fn paths_cannot_leave_the_results_folder() {
        for path in [
            "../x/y",
            "a/../y",
            "a/%2e%2e/y",
            "a/b%2F..%2Fc/y",
            "a//y",
            "a/b%5Cc/y",
            "a/%00/y",
        ] {
            assert_eq!(parse_line(&format!("- [y](./{path}) by m")), None, "{path}");
        }
        let index = parse("# Index\ntext\n- [y](./a/../y) by m\n- [y](./a/b/y) by m\n");
        assert_eq!((index.models.len(), index.skipped.len()), (1, 1));
    }

    #[test]
    fn encoding_round_trips() {
        for text in [
            "TANGZU Wan'er S.G",
            "a & b, (c) [d] 100% #1?",
            "水月雨",
            "%41",
        ] {
            assert_eq!(decode(&encode(text)).as_deref(), Some(text));
        }
        assert_eq!(decode("100% x%zz%4"), Some("100% x%zz%4".into()));
        assert_eq!(decode("%ff"), None);
    }
}
