//! Encrypts credentials explicitly entered into Mimicord with Windows DPAPI.

use std::path::PathBuf;

// --- DPAPI (Windows Data Protection API) -----------------------------------

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData};

    const UI_FORBIDDEN: u32 = 1;

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    /// Encrypts `data` so only this Windows user on this machine can read it.
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let mut out = std::mem::zeroed::<CRYPT_INTEGER_BLOB>();
            let input = blob(data);
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 || out.pbData.is_null() {
                return None;
            }
            let slice = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(slice)
        }
    }

    /// Reverses `protect`. Returns None if the blob wasn't made by this user.
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let mut out = std::mem::zeroed::<CRYPT_INTEGER_BLOB>();
            let input = blob(data);
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 || out.pbData.is_null() {
                return None;
            }
            let slice = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(slice)
        }
    }
}

pub fn available() -> bool {
    true
}

pub fn storage_note() -> &'static str {
    "Mimicord encrypts your token for your Windows account."
}

// --- Remembering the token (Mimicord's own encrypted file) -----------------

fn token_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Mimicord").join("token.bin"))
}

pub fn save(token: &str) {
    let Some(path) = token_path() else { return };
    let Some(enc) = dpapi::protect(token.as_bytes()) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, enc);
}

pub fn load() -> Option<String> {
    let enc = std::fs::read(token_path()?).ok()?;
    let bytes = dpapi::unprotect(&enc)?;
    String::from_utf8(bytes).ok().filter(|s| !s.is_empty())
}

pub fn clear() {
    if let Some(path) = token_path() {
        let _ = std::fs::remove_file(path);
    }
}
