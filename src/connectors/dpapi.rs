use crate::cli::write_atomic_bytes;
use crate::runtime::resolve_qa_data_subdir;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SECRET_BYTES: usize = 16 * 1024;

pub fn default_secrets_dir() -> Result<PathBuf, String> {
    let dir = resolve_qa_data_subdir("secrets")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/secrets: {e}"))?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("secrets directory is redirected".to_string());
    }
    Ok(dir)
}

pub fn validate_secret_slot(slot: &str) -> Result<String, String> {
    let trimmed = slot.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("secret slot name must be 1..=64 characters".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err("secret slot name must match [a-z0-9_-]{1,64}".to_string());
    }
    Ok(trimmed.to_string())
}

fn slot_file_path(secrets_dir: &Path, slot: &str) -> Result<PathBuf, String> {
    let clean = validate_secret_slot(slot)?;
    Ok(secrets_dir.join(format!("{clean}.dpapi")))
}

/// Encrypts `plaintext` with Windows Data Protection API (`CryptProtectData`, current-user scope,
/// `CRYPTPROTECT_UI_FORBIDDEN`, and `"qa-forge-connector-v1"` application entropy).
pub fn dpapi_encrypt(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    if plaintext.len() > MAX_SECRET_BYTES {
        return Err(format!(
            "secret plaintext exceeds maximum size of {MAX_SECRET_BYTES} bytes"
        ));
    }
    win_dpapi::encrypt(plaintext)
}

/// Decrypts `ciphertext` previously produced by [`dpapi_encrypt`] under the current Windows user context.
pub fn dpapi_decrypt(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if ciphertext.is_empty() {
        return Err("DPAPI ciphertext cannot be empty".to_string());
    }
    if ciphertext.len() > MAX_SECRET_BYTES * 4 {
        return Err("DPAPI ciphertext exceeds maximum allowed length".to_string());
    }
    win_dpapi::decrypt(ciphertext)
}

pub fn save_secret_slot(slot: &str, secret: &str) -> Result<(), String> {
    let dir = default_secrets_dir()?;
    save_secret_slot_at(&dir, slot, secret)
}

pub fn save_secret_slot_at(secrets_dir: &Path, slot: &str, secret: &str) -> Result<(), String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return Err("secret value must not be empty".to_string());
    }
    fs::create_dir_all(secrets_dir)
        .map_err(|e| format!("failed creating secrets directory: {e}"))?;
    let path = slot_file_path(secrets_dir, slot)?;
    if let Ok(meta) = fs::symlink_metadata(&path)
        && meta.file_type().is_symlink()
    {
        return Err("secret slot file cannot be a symbolic link".to_string());
    }
    let encrypted = dpapi_encrypt(trimmed.as_bytes())?;
    write_atomic_bytes(&path, &encrypted)
}

pub fn load_secret_slot(slot: &str) -> Result<Option<String>, String> {
    let dir = default_secrets_dir()?;
    load_secret_slot_at(&dir, slot)
}

pub fn load_secret_slot_at(secrets_dir: &Path, slot: &str) -> Result<Option<String>, String> {
    let path = slot_file_path(secrets_dir, slot)?;
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("stat secret slot '{slot}': {e}")),
    };
    if meta.file_type().is_symlink() {
        return Err("secret slot file cannot be a symbolic link".to_string());
    }
    let bytes =
        fs::read(&path).map_err(|e| format!("reading encrypted secret slot '{slot}': {e}"))?;
    let plain = dpapi_decrypt(&bytes)?;
    let decoded = String::from_utf8(plain)
        .map_err(|_| format!("decrypted secret slot '{slot}' is not valid UTF-8"))?;
    Ok(Some(decoded))
}

pub fn remove_secret_slot(slot: &str) -> Result<bool, String> {
    let dir = default_secrets_dir()?;
    remove_secret_slot_at(&dir, slot)
}

pub fn remove_secret_slot_at(secrets_dir: &Path, slot: &str) -> Result<bool, String> {
    let path = slot_file_path(secrets_dir, slot)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("removing secret slot '{slot}': {e}")),
    }
}

pub fn has_secret_slot(slot: &str) -> Result<bool, String> {
    let dir = default_secrets_dir()?;
    has_secret_slot_at(&dir, slot)
}

pub fn has_secret_slot_at(secrets_dir: &Path, slot: &str) -> Result<bool, String> {
    let path = slot_file_path(secrets_dir, slot)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => Ok(meta.is_file() && !meta.file_type().is_symlink()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("checking secret slot '{slot}': {e}")),
    }
}

#[cfg(windows)]
mod win_dpapi {
    use std::ffi::c_void;
    use std::ptr;
    use std::slice;

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
    const ENTROPY_BYTES: &[u8] = b"qa-forge-connector-v1";

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    struct LocalMemGuard(*mut u8);
    impl Drop for LocalMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0.cast::<c_void>());
                }
            }
        }
    }

    pub fn encrypt(plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let in_blob = DataBlob {
            cb_data: plaintext.len() as u32,
            pb_data: plaintext.as_ptr().cast_mut(),
        };
        let entropy_blob = DataBlob {
            cb_data: ENTROPY_BYTES.len() as u32,
            pb_data: ENTROPY_BYTES.as_ptr().cast_mut(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                ptr::null(),
                &entropy_blob,
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "DPAPI CryptProtectData failed (win32_error={code})"
            ));
        }

        let _guard = LocalMemGuard(out_blob.pb_data);
        if out_blob.cb_data == 0 || out_blob.pb_data.is_null() {
            return Err("DPAPI CryptProtectData returned empty output blob".to_string());
        }
        let bytes =
            unsafe { slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) }.to_vec();
        Ok(bytes)
    }

    pub fn decrypt(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        let in_blob = DataBlob {
            cb_data: ciphertext.len() as u32,
            pb_data: ciphertext.as_ptr().cast_mut(),
        };
        let entropy_blob = DataBlob {
            cb_data: ENTROPY_BYTES.len() as u32,
            pb_data: ENTROPY_BYTES.as_ptr().cast_mut(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                ptr::null_mut(),
                &entropy_blob,
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "DPAPI CryptUnprotectData failed (win32_error={code})"
            ));
        }

        let _guard = LocalMemGuard(out_blob.pb_data);
        let bytes = if out_blob.cb_data == 0 || out_blob.pb_data.is_null() {
            Vec::new()
        } else {
            unsafe { slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) }.to_vec()
        };
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod win_dpapi {
    pub fn encrypt(_plaintext: &[u8]) -> Result<Vec<u8>, String> {
        Err("Windows DPAPI encryption is only supported on Windows hosts".to_string())
    }

    pub fn decrypt(_ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        Err("Windows DPAPI decryption is only supported on Windows hosts".to_string())
    }
}
