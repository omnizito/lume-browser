//! Saved sign-ins. `passwords.json` lists each site and username; the passwords themselves are
//! protected by Windows DPAPI or the Linux desktop Secret Service.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::search::save_preference;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Login {
    pub origin: String,
    pub username: String,
    /// DPAPI ciphertext on Windows, an opaque keyring reference on Linux.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    secret: String,
    /// The user chose "Never" for this site: Lume stops offering to save.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    never: bool,
}

static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Turns the password manager on for this profile. Private windows never call this.
pub fn configure(directory: &Path) {
    if let Ok(mut file) = FILE.lock() {
        *file = Some(directory.join("passwords.json"));
    }
}

fn file() -> Option<PathBuf> {
    FILE.lock().ok()?.clone()
}

fn load() -> Vec<Login> {
    file()
        .and_then(|file| fs::read(file).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn store(logins: &[Login]) -> Result<()> {
    let file = file().context("Passwords are not saved in private windows")?;
    save_preference(&file, &serde_json::to_vec_pretty(logins)?)?;
    Ok(())
}

/// Whether passwords can be saved here: a regular profile with a supported secure store.
pub fn available() -> bool {
    file().is_some() && keyring::available()
}

/// Saved sign-ins, sorted by site.
pub fn logins() -> Vec<Login> {
    let mut logins: Vec<_> = load().into_iter().filter(|login| !login.never).collect();
    logins.sort_by(|a, b| (&a.origin, &a.username).cmp(&(&b.origin, &b.username)));
    logins
}

/// The first saved sign-in for `origin`, decrypted.
pub fn login_for(origin: &str) -> Option<(String, String)> {
    let login = load()
        .into_iter()
        .find(|login| login.origin == origin && !login.never)?;
    let password = keyring::read(&login).ok()?;
    Some((login.username, password))
}

/// Whether Lume should offer to save this sign-in.
pub fn should_offer(origin: &str, username: &str, password: &str) -> bool {
    if !available() {
        return false;
    }
    let logins = load();
    if logins
        .iter()
        .any(|login| login.origin == origin && login.never)
    {
        return false;
    }
    !logins.iter().any(|login| {
        login.origin == origin
            && login.username == username
            && keyring::read(login).is_ok_and(|saved| saved == password)
    })
}

pub fn save(origin: &str, username: &str, password: &str) -> Result<()> {
    let mut logins = load();
    #[cfg(target_os = "linux")]
    let previous = logins
        .iter()
        .find(|l| l.origin == origin && l.username == username && !l.never)
        .cloned();
    logins.retain(|login| !(login.origin == origin && (login.username == username || login.never)));
    let mut login = Login {
        origin: origin.to_owned(),
        username: username.to_owned(),
        secret: String::new(),
        never: false,
    };
    keyring::write(&mut login, password)?;
    logins.push(login);
    let result = store(&logins);
    #[cfg(target_os = "linux")]
    if result.is_err() {
        let _ = keyring::delete(logins.last().unwrap());
    } else if let Some(old) = previous {
        keyring::delete(&old)?;
    }
    result
}

pub fn never_save(origin: &str) -> Result<()> {
    let mut logins = load();
    logins.push(Login {
        origin: origin.to_owned(),
        username: String::new(),
        secret: String::new(),
        never: true,
    });
    store(&logins)
}

pub fn password(origin: &str, username: &str) -> Result<String> {
    let login = load()
        .into_iter()
        .find(|login| login.origin == origin && login.username == username && !login.never)
        .context("This password is no longer saved")?;
    keyring::read(&login)
}

pub fn remove(origin: &str, username: &str) -> Result<()> {
    let mut logins = load();
    if let Some(login) = logins
        .iter()
        .find(|login| login.origin == origin && login.username == username)
    {
        #[cfg(target_os = "linux")]
        keyring::delete(login)?;
        #[cfg(not(target_os = "linux"))]
        keyring::delete(login);
    }
    logins.retain(|login| !(login.origin == origin && login.username == username));
    store(&logins)
}

/// Sites the user asked never to save passwords for.
pub fn never_sites() -> Vec<String> {
    load()
        .into_iter()
        .filter(|login| login.never)
        .map(|login| login.origin)
        .collect()
}

pub fn allow_offers(origin: &str) -> Result<()> {
    let mut logins = load();
    logins.retain(|login| !(login.origin == origin && login.never));
    store(&logins)
}

#[cfg(windows)]
mod keyring {
    use super::*;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    pub fn available() -> bool {
        true
    }

    fn transform(input: &[u8], protect: bool) -> Result<Vec<u8>> {
        let data = CRYPT_INTEGER_BLOB {
            cbData: input.len() as u32,
            pbData: input.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &data,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &data,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error())
                .context("Windows could not protect the password");
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        unsafe { LocalFree(output.pbData.cast()) };
        Ok(bytes)
    }

    pub fn write(login: &mut Login, password: &str) -> Result<()> {
        login.secret = transform(password.as_bytes(), true)?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(())
    }

    pub fn read(login: &Login) -> Result<String> {
        let bytes = (0..login.secret.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(login.secret.get(index..index + 2).unwrap_or("zz"), 16))
            .collect::<Result<Vec<_>, _>>()
            .context("The saved password is damaged")?;
        Ok(String::from_utf8(transform(&bytes, false)?)?)
    }

    pub fn delete(_login: &Login) {}
}

/// Saving passwords is a Windows feature; the Linux build never offers it.
#[cfg(target_os = "linux")]
#[path = "linux_keyring.rs"]
mod keyring;

#[cfg(not(any(windows, target_os = "linux")))]
mod keyring {
    use super::*;

    pub fn available() -> bool {
        false
    }
    pub fn write(_login: &mut Login, _password: &str) -> Result<()> {
        anyhow::bail!("Saving passwords is not available on this system")
    }
    pub fn read(_login: &Login) -> Result<String> {
        anyhow::bail!("Saving passwords is not available on this system")
    }
    pub fn delete(_login: &Login) {}
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn saves_encrypted_passwords_and_never_choices() {
        let directory = tempfile::tempdir().unwrap();
        configure(directory.path());
        save("https://example.org", "ana", "s3cret").unwrap();
        let stored = fs::read_to_string(directory.path().join("passwords.json")).unwrap();
        assert!(!stored.contains("s3cret"));
        assert_eq!(
            login_for("https://example.org"),
            Some(("ana".into(), "s3cret".into()))
        );
        assert!(!should_offer("https://example.org", "ana", "s3cret"));
        assert!(should_offer("https://example.org", "ana", "changed"));
        never_save("https://lume.test").unwrap();
        assert!(!should_offer("https://lume.test", "", "x"));
        assert_eq!(logins().len(), 1);
        remove("https://example.org", "ana").unwrap();
        assert!(login_for("https://example.org").is_none());
    }
}
