use crate::{Error, Result};
use std::io::Write;
use tempfile::NamedTempFile;

pub const SERVICE: &str = "app.speeto.localizer";
pub const HF_TOKEN_KEY: &str = "hf_token";
pub const RCLONE_CONF_KEY: &str = "rclone_conf";

pub fn os_store_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS Keychain"
    } else if cfg!(target_os = "windows") {
        "Windows Credential Manager"
    } else {
        "OS Keyring (Secret Service)"
    }
}

pub fn get_secret(key: &str) -> Option<String> {
    let entry = keyring::Entry::new(SERVICE, key).ok()?;
    match entry.get_password() {
        Ok(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(value)
            }
        }
        Err(_) => None,
    }
}

pub fn set_secret(key: &str, value: &str) -> Result<()> {
    let entry = keyring::Entry::new(SERVICE, key).map_err(|err| {
        Error::Invalid(format!(
            "Không thể mở {} để lưu secret an toàn: {err}",
            os_store_label()
        ))
    })?;
    entry.set_password(value).map_err(|err| {
        Error::Invalid(format!(
            "Không thể lưu thông tin vào {}: {err}",
            os_store_label()
        ))
    })
}

pub fn delete_secret(key: &str) -> Result<()> {
    let entry = match keyring::Entry::new(SERVICE, key) {
        Ok(entry) => entry,
        Err(_) => return Ok(()),
    };
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(Error::Invalid(format!(
            "Không thể xóa thông tin khỏi {}: {err}",
            os_store_label()
        ))),
    }
}

pub fn temp_secret_file(contents: &str) -> Result<NamedTempFile> {
    let mut temp = NamedTempFile::new()?;
    temp.write_all(contents.as_bytes())?;
    temp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(temp)
}
