//! The user session owns the keyring. Never pass a password through command arguments.
use super::*;
use anyhow::ensure;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

const TOOL: &str = "/usr/bin/secret-tool";
pub fn available() -> bool {
    Path::new(TOOL).is_file()
        && Path::new("/usr/bin/timeout").is_file()
        && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
}

fn run(login: &Login, action: &str, input: Option<Vec<u8>>) -> Result<Vec<u8>> {
    ensure!(
        available(),
        "Install libsecret-tools and unlock your desktop keyring."
    );
    ensure!(
        login.secret.len() == 32 && login.secret.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid keyring reference"
    );
    let mut command = Command::new("/usr/bin/timeout");
    command.args(["-k", "1", "8", TOOL, action]);
    if input.is_some() {
        command.arg("--label=Lume saved sign-in");
    }
    let mut child = command
        .args(["application", "pt.lume.Browser", "login-id", &login.secret])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().context("Keyring input unavailable")?;
    let written = input.map(|bytes| stdin.write_all(&bytes));
    drop(stdin);
    let output = child.wait_with_output()?;
    written.transpose()?;
    ensure!(
        output.status.success(),
        "Could not access the desktop keyring. Check that Secret Service is running and unlocked."
    );
    Ok(output.stdout)
}
pub fn write(login: &mut Login, password: &str) -> Result<()> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    login.secret = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let data = serde_json::to_vec(&(&login.origin, &login.username, password))?;
    run(login, "store", Some(data))?;
    Ok(())
}
pub fn read(login: &Login) -> Result<String> {
    let data = run(login, "lookup", None)?;
    let (origin, user, password): (String, String, String) = serde_json::from_slice(&data)?;
    ensure!(
        login.origin == origin && login.username == user,
        "Keyring record does not match this site"
    );
    Ok(password)
}
pub fn delete(login: &Login) -> Result<()> {
    run(login, "clear", None)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires an unlocked disposable Secret Service session"]
    fn keyring_roundtrip() -> Result<()> {
        let mut login = Login {
            origin: "https://example.test".into(),
            username: "demo".into(),
            secret: String::new(),
            never: false,
        };
        write(&mut login, "synthetic test")?;
        assert_eq!(read(&login)?, "synthetic test");
        login.origin = "https://other.test".into();
        assert!(read(&login).is_err());
        delete(&login)?;
        assert!(read(&login).is_err());
        Ok(())
    }
}
