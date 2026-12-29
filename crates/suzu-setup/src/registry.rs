//! The few registry calls that setup needs.

use std::fmt;
use std::io;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PWSTR};

const MAX_NAME: usize = 16_384;

/// A value as the registry keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    pub fn string(text: &str) -> Self {
        let data = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes);
        Self {
            kind: REG_SZ.0,
            data: data.collect(),
        }
    }

    pub fn dword(number: u32) -> Self {
        Self {
            kind: REG_DWORD.0,
            data: number.to_le_bytes().to_vec(),
        }
    }

    /// The text of a string, or each of a list of strings.
    pub fn strings(&self) -> Option<Vec<String>> {
        if ![REG_SZ.0, REG_EXPAND_SZ.0, REG_MULTI_SZ.0].contains(&self.kind) {
            return None;
        }
        let units: Vec<u16> = self
            .data
            .as_chunks()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let parts = units
            .split(|&unit| unit == 0)
            .filter(|part| !part.is_empty());
        Some(parts.map(String::from_utf16_lossy).collect())
    }

    pub fn as_dword(&self) -> Option<u32> {
        let bytes = self.data.as_slice().try_into().ok()?;
        (self.kind == REG_DWORD.0).then_some(u32::from_le_bytes(bytes))
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(number) = self.as_dword() {
            return write!(f, "DWORD {number} (0x{number:X})");
        }
        match (REG_VALUE_TYPE(self.kind), self.strings()) {
            (REG_SZ, Some(text)) => write!(f, "String \"{}\"", text.concat()),
            (_, Some(list)) => write!(f, "Strings {list:?}"),
            _ => write!(f, "type {} with {} bytes", self.kind, self.data.len()),
        }
    }
}

pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed only here. For a predefined key this
        // does nothing.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    pub fn local_machine() -> Self {
        Self(HKEY_LOCAL_MACHINE)
    }

    pub fn current_user() -> Self {
        Self(HKEY_CURRENT_USER)
    }

    /// A registry of its own in one file. No other program sees it, and the
    /// real registry is not involved. For tests.
    pub fn private(file: &std::path::Path) -> io::Result<Self> {
        let mut key = HKEY::default();
        let file = HSTRING::from(file.as_os_str());
        // SAFETY: `file` is NUL-terminated and `key` is valid for writes.
        unsafe { RegLoadAppKeyW(&file, &mut key, KEY_ALL_ACCESS.0, 0, None).ok()? };
        Ok(Self(key))
    }

    /// `None` when there is no such key.
    pub fn open(&self, path: &str) -> io::Result<Option<Self>> {
        self.open_for(path, KEY_READ)
    }

    fn open_for(&self, path: &str, rights: REG_SAM_FLAGS) -> io::Result<Option<Self>> {
        let mut key = HKEY::default();
        // SAFETY: the path is NUL-terminated and `key` is valid for writes.
        let result = unsafe { RegOpenKeyExW(self.0, &HSTRING::from(path), None, rights, &mut key) };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        result.ok()?;
        Ok(Some(Self(key)))
    }

    /// Makes the key and any above it that are missing.
    pub fn create(&self, path: &str) -> io::Result<()> {
        let mut key = HKEY::default();
        // SAFETY: as in `open_for`.
        unsafe { RegCreateKeyW(self.0, &HSTRING::from(path), &mut key).ok()? };
        drop(Self(key));
        Ok(())
    }

    /// Sets a value in a key that exists. Administrators may not do more than
    /// this to the keys of an output, so it asks for no more.
    pub fn set(&self, path: &str, name: &str, value: &Value) -> io::Result<()> {
        let key = self
            .open_for(path, KEY_SET_VALUE)?
            .ok_or_else(|| missing(path))?;
        let kind = REG_VALUE_TYPE(value.kind);
        // SAFETY: the name is NUL-terminated, and the data is a live slice.
        unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, kind, Some(&value.data)).ok()? };
        Ok(())
    }

    /// Fine if the value is gone already.
    pub fn delete_value(&self, path: &str, name: &str) -> io::Result<()> {
        let Some(key) = self.open_for(path, KEY_SET_VALUE)? else {
            return Ok(());
        };
        // SAFETY: the name is NUL-terminated.
        let result = unsafe { RegDeleteValueW(key.0, &HSTRING::from(name)) };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        Ok(result.ok()?)
    }

    /// Deletes a key and everything in it. Fine if it is gone already.
    pub fn delete_key(&self, path: &str) -> io::Result<()> {
        // An empty path would mean all of this key.
        if path.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: the path is NUL-terminated.
        let result = unsafe { RegDeleteTreeW(self.0, &HSTRING::from(path)) };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        Ok(result.ok()?)
    }

    pub fn get(&self, path: &str, name: &str) -> io::Result<Option<Value>> {
        let Some(key) = self.open(path)? else {
            return Ok(None);
        };
        Ok(key
            .values()?
            .into_iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v))
    }

    pub fn exists(&self, path: &str) -> io::Result<bool> {
        Ok(self.open(path)?.is_some())
    }

    /// Names of the keys below this one, sorted.
    pub fn keys(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut buffer = vec![0_u16; 256];
        for index in 0.. {
            let mut length = buffer.len() as u32;
            let name = Some(PWSTR(buffer.as_mut_ptr()));
            // SAFETY: `length` is the size of `buffer`, which key names fit in.
            let result =
                unsafe { RegEnumKeyExW(self.0, index, name, &mut length, None, None, None, None) };
            if result == ERROR_NO_MORE_ITEMS {
                break;
            }
            result.ok()?;
            names.push(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        names.sort_by_key(|name| name.to_lowercase());
        Ok(names)
    }

    /// Every value, sorted by name.
    pub fn values(&self) -> io::Result<Vec<(String, Value)>> {
        let mut largest = 0;
        // SAFETY: `largest` is valid for writes.
        unsafe {
            RegQueryInfoKeyW(
                self.0,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(&mut largest),
                None,
                None,
            )
            .ok()?;
        }
        let mut values = Vec::new();
        let mut name = vec![0_u16; MAX_NAME];
        // Some room, in case one grows meanwhile. If that is not enough, it
        // is an error, never a cut-off value.
        let mut data = vec![0_u8; largest as usize + 1_024];
        for index in 0.. {
            let (mut name_length, mut length, mut kind) = (name.len() as u32, data.len() as u32, 0);
            // SAFETY: both lengths are the sizes of their buffers.
            let result = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_length,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr()),
                    Some(&mut length),
                )
            };
            if result == ERROR_NO_MORE_ITEMS {
                break;
            }
            result.ok()?;
            values.push((
                String::from_utf16_lossy(&name[..name_length as usize]),
                Value {
                    kind,
                    data: data[..length as usize].to_vec(),
                },
            ));
        }
        values.sort_by_key(|(name, _)| name.to_lowercase());
        Ok(values)
    }

    /// Owner and permissions, in Windows' own notation.
    pub fn permissions(&self) -> io::Result<String> {
        let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut size = 0;
        // SAFETY: the first call only asks for the size. The buffer of the
        // second is that large and aligned. The text is copied before it is
        // freed with the function that its documentation names.
        unsafe {
            let _ = RegGetKeySecurity(self.0, what, None, &mut size);
            let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
            let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
            RegGetKeySecurity(self.0, what, Some(descriptor), &mut size).ok()?;
            let mut text = PWSTR::null();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                what,
                &mut text,
                None,
            )?;
            let copy = text.to_string();
            let _ = LocalFree(Some(HLOCAL(text.as_ptr().cast())));
            copy.map_err(io::Error::other)
        }
    }
}

fn missing(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("there is no key {path}"))
}
