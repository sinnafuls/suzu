// Used by the build scripts. Writes a compiled resource file, which the linker
// takes as it is, so no resource compiler or extra crate is needed.

use std::io;
use std::path::Path;

const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;
const VERSION: u16 = 16;

/// Gives the program Suzu's icon, and the details Windows shows for it, such as
/// in its question about administrator rights.
pub fn add(program: &str, description: &str) -> io::Result<()> {
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/suzu.ico");
    println!("cargo::rerun-if-changed={}", icon.display());
    println!("cargo::rerun-if-changed=../../assets/resources.rs");
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return Ok(());
    }
    let icon = std::fs::read(icon)?;
    // Every such file starts with an empty entry.
    let mut out = entry(0, 0, &[]);
    let count = usize::from(u16::from_le_bytes([icon[4], icon[5]]));
    let mut group = icon[..6].to_vec();
    for (index, item) in icon[6..6 + 16 * count]
        .as_chunks::<16>()
        .0
        .iter()
        .enumerate()
    {
        let number = |at: usize| u32::from_le_bytes(item[at..at + 4].try_into().unwrap()) as usize;
        let (length, offset) = (number(8), number(12));
        let id = index as u16 + 1;
        out.extend(entry(ICON, id, &icon[offset..offset + length]));
        // The same as in the file, but with the ID in place of the offset.
        group.extend(&item[..12]);
        group.extend(id.to_le_bytes());
    }
    out.extend(entry(ICON_GROUP, 1, &group));
    out.extend(entry(VERSION, 1, &version(program, description)));

    let path = Path::new(&std::env::var("OUT_DIR").unwrap()).join("suzu.res");
    std::fs::write(&path, out)?;
    println!("cargo::rustc-link-arg-bins={}", path.display());
    Ok(())
}

fn entry(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32_u32.to_le_bytes());
    for number in [kind, id] {
        out.extend([0xff, 0xff]);
        out.extend(number.to_le_bytes());
    }
    // Then flags, the language (US English) and versions nobody reads.
    out.extend([0; 6]);
    out.extend((if kind == 0 { 0 } else { 0x409_u16 }).to_le_bytes());
    out.extend([0; 8]);
    out.extend(data);
    align(&mut out);
    out
}

fn align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

fn version(program: &str, description: &str) -> Vec<u8> {
    let version = env!("CARGO_PKG_VERSION");
    let mut parts = version
        .split(['.', '-'])
        .map(|p| p.parse::<u16>().unwrap_or(0));
    let mut part = || u32::from(parts.next().unwrap_or(0));
    let numbers = [part() << 16 | part(), part() << 16];
    let fixed = [
        0xfeef_04bd,
        0x1_0000,
        numbers[0],
        numbers[1],
        numbers[0],
        numbers[1],
        0x3f,
        0,
        0x4_0004,
        1,
        0,
        0,
        0,
    ];
    let fixed: Vec<u8> = fixed.into_iter().flat_map(u32::to_le_bytes).collect();
    let texts = [
        ("CompanyName", "Suzu contributors"),
        ("FileDescription", description),
        ("FileVersion", version),
        ("LegalCopyright", "MIT OR Apache-2.0"),
        ("OriginalFilename", program),
        ("ProductName", "Suzu"),
        ("ProductVersion", version),
    ];
    let texts: Vec<_> = texts
        .iter()
        .map(|(name, text)| block(name, Some(text), &wide(text), &[]))
        .collect();
    let table = block("040904b0", Some(""), &[], &texts);
    let strings = block("StringFileInfo", Some(""), &[], &[table]);
    let language = block("Translation", None, &[0x09, 0x04, 0xb0, 0x04], &[]);
    let languages = block("VarFileInfo", Some(""), &[], &[language]);
    block("VS_VERSION_INFO", None, &fixed, &[strings, languages])
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// `text` is there when the value is text, whose length counts characters.
fn block(key: &str, text: Option<&str>, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let length = if text.is_some() {
        value.len() / 2
    } else {
        value.len()
    };
    let mut out = vec![0, 0];
    out.extend((length as u16).to_le_bytes());
    out.extend(u16::from(text.is_some()).to_le_bytes());
    out.extend(wide(key));
    align(&mut out);
    out.extend(value);
    for child in children {
        align(&mut out);
        out.extend(child);
    }
    let size = (out.len() as u16).to_le_bytes();
    out[..2].copy_from_slice(&size);
    out
}
