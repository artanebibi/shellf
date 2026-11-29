//! Reading PuTTY's saved sessions from `HKCU\Software\SimonTatham\PuTTY\Sessions` for import
//! (spec F10). Read-only; only string and number values are returned. The values are machine
//! data (PuTTY even keeps proxy passwords there in plain text), so they are wiped on drop and
//! hidden from `Debug`.

use std::fmt;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
};
use windows::core::{HSTRING, PWSTR};
use zeroize::{Zeroize, Zeroizing};

use crate::WinError;

const PUTTY_SESSIONS: &str = r"Software\SimonTatham\PuTTY\Sessions";

/// A registry value shellf can use.
#[derive(Clone, PartialEq, Eq)]
pub enum RegValue {
    /// `REG_SZ` or `REG_EXPAND_SZ` (not expanded).
    Text(String),
    /// `REG_DWORD`.
    Number(u32),
}

/// One registry key below the PuTTY sessions key: its name as stored (PuTTY URL-encodes it,
/// for example `My%20Server`) and its values.
#[derive(Clone, PartialEq, Eq)]
pub struct RegKey {
    pub name: String,
    pub values: Vec<(String, RegValue)>,
}

impl Drop for RegKey {
    fn drop(&mut self) {
        self.name.zeroize();
        for (name, value) in &mut self.values {
            name.zeroize();
            if let RegValue::Text(text) = value {
                text.zeroize();
            }
        }
    }
}

impl fmt::Debug for RegValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RegValue([masked])")
    }
}

impl fmt::Debug for RegKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegKey([{} values masked])", self.values.len())
    }
}

/// Every saved PuTTY session. No PuTTY key (PuTTY never used) gives an empty list.
pub fn putty_sessions() -> Result<Vec<RegKey>, WinError> {
    let Some(sessions) = Key::open(HKEY_CURRENT_USER, PUTTY_SESSIONS)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for name in sessions.subkeys()? {
        // A session deleted while we read is simply left out.
        if let Some(key) = Key::open(sessions.0, &name)? {
            let values = key.values()?;
            out.push(RegKey { name, values });
        }
    }
    Ok(out)
}

/// An open registry key, closed on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from RegOpenKeyExW and is closed exactly once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn reg_err(context: &'static str, code: windows::Win32::Foundation::WIN32_ERROR) -> WinError {
    WinError {
        context,
        source: code.into(),
    }
}

impl Key {
    /// Opens `path` below `parent` for reading; `None` when it does not exist.
    fn open(parent: HKEY, path: &str) -> Result<Option<Self>, WinError> {
        let mut key = HKEY::default();
        let path = HSTRING::from(path);
        // SAFETY: `parent` is a predefined or open key, `path` is a NUL-terminated wide
        // string that outlives the call, and `key` is a valid out-parameter.
        let code = unsafe { RegOpenKeyExW(parent, &path, Some(0), KEY_READ, &mut key) };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if code.is_err() {
            return Err(reg_err("open a registry key", code));
        }
        Ok(Some(Self(key)))
    }

    /// The names of the subkeys.
    fn subkeys(&self) -> Result<Vec<String>, WinError> {
        let mut names = Vec::new();
        // Registry key names are at most 255 characters.
        let mut buf = [0u16; 256];
        for index in 0.. {
            let mut len = buf.len() as u32;
            // SAFETY: `buf` holds `len` UTF-16 units and outlives the call; the optional
            // class and time out-parameters are not requested.
            let code = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if code == ERROR_NO_MORE_ITEMS {
                break;
            }
            if code.is_err() {
                return Err(reg_err("list registry keys", code));
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        Ok(names)
    }

    /// The string and number values of this key.
    fn values(&self) -> Result<Vec<(String, RegValue)>, WinError> {
        let mut values = Vec::new();
        // Value names are at most 16,383 characters.
        let mut name = vec![0u16; 16_384];
        let mut data = Zeroizing::new(vec![0u8; 1024]);
        let mut index = 0;
        loop {
            let mut name_len = name.len() as u32;
            let mut data_len = data.len() as u32;
            let mut kind = 0u32;
            // SAFETY: `name` holds `name_len` UTF-16 units and `data` holds `data_len`
            // bytes; both outlive the call, which writes at most those lengths.
            let code = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr()),
                    Some(&mut data_len),
                )
            };
            if code == ERROR_MORE_DATA {
                // Same index again with a buffer of the size Windows reported.
                data.resize(data_len as usize + 2, 0);
                continue;
            }
            if code == ERROR_NO_MORE_ITEMS {
                break;
            }
            if code.is_err() {
                return Err(reg_err("read registry values", code));
            }
            index += 1;
            let bytes = &data[..(data_len as usize).min(data.len())];
            let value = match REG_VALUE_TYPE(kind) {
                REG_SZ | REG_EXPAND_SZ => Some(RegValue::Text(utf16_text(bytes))),
                REG_DWORD if bytes.len() >= 4 => Some(RegValue::Number(u32::from_le_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3],
                ]))),
                _ => None,
            };
            if let Some(value) = value {
                values.push((String::from_utf16_lossy(&name[..name_len as usize]), value));
            }
        }
        Ok(values)
    }
}

/// Registry string bytes (UTF-16 LE, maybe NUL-terminated) as text.
fn utf16_text(bytes: &[u8]) -> String {
    let mut units: Zeroizing<Vec<u16>> = Zeroizing::new(
        bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect(),
    );
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_text_strips_nul() {
        let bytes: Vec<u8> = "héllo\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(utf16_text(&bytes), "héllo");
        assert_eq!(utf16_text(&[]), "");
    }

    #[test]
    fn reading_putty_sessions_does_not_fail() {
        // Works whether or not PuTTY was ever used on this PC.
        let sessions = putty_sessions().unwrap();
        assert!(!format!("{sessions:?}").contains('%'));
    }
}
