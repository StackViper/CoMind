//! Agent token storage: macOS Keychain by default on macOS, otherwise an
//! owner-only (0600) file. `COMIND_TOKEN` overrides both (CI, containers).

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::config::{home, write_private};

const KEYCHAIN_SERVICE: &str = "comind";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    Keychain,
    File,
}

impl Store {
    pub fn current() -> Store {
        match std::env::var("COMIND_CREDENTIAL_STORE").ok().as_deref() {
            Some("file") => Store::File,
            Some("keychain") => Store::Keychain,
            _ if cfg!(target_os = "macos")
                && std::path::Path::new("/usr/bin/security").exists() =>
            {
                Store::Keychain
            }
            _ => Store::File,
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Store::Keychain => "macOS Keychain",
            Store::File => "owner-only file (0600)",
        }
    }
}

fn file_path() -> std::path::PathBuf {
    home().join("credentials.json")
}

fn read_file() -> BTreeMap<String, String> {
    std::fs::read(file_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_token(server: &str, token: &str) -> Result<()> {
    match Store::current() {
        Store::Keychain => {
            // `security -i` reads the command from stdin so the token never appears in process arguments.
            if !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                || server.contains(['"', '\n'])
            {
                bail!("unexpected characters in token or server URL");
            }
            let mut child = Command::new("/usr/bin/security")
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .context("running /usr/bin/security")?;
            child.stdin.as_mut().context("security stdin")?.write_all(
                format!(
                    "add-generic-password -U -s {KEYCHAIN_SERVICE} -a \"{server}\" -w {token}\n"
                )
                .as_bytes(),
            )?;
            drop(child.stdin.take());
            let out = child.wait_with_output()?;
            if !out.status.success() {
                bail!(
                    "could not store token in Keychain: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Ok(())
        }
        Store::File => {
            let mut map = read_file();
            map.insert(server.to_string(), token.to_string());
            write_private(&file_path(), &serde_json::to_vec_pretty(&map)?)
        }
    }
}

pub fn load_token(server: &str) -> Option<String> {
    if let Ok(t) = std::env::var("COMIND_TOKEN")
        && !t.trim().is_empty()
    {
        return Some(t.trim().to_string());
    }
    match Store::current() {
        Store::Keychain => {
            let out = Command::new("/usr/bin/security")
                .args([
                    "find-generic-password",
                    "-s",
                    KEYCHAIN_SERVICE,
                    "-a",
                    server,
                    "-w",
                ])
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (out.status.success() && !token.is_empty()).then_some(token)
        }
        Store::File => read_file().get(server).cloned(),
    }
}

pub fn delete_token(server: &str) -> Result<()> {
    match Store::current() {
        Store::Keychain => {
            let _ = Command::new("/usr/bin/security")
                .args([
                    "delete-generic-password",
                    "-s",
                    KEYCHAIN_SERVICE,
                    "-a",
                    server,
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            Ok(())
        }
        Store::File => {
            let mut map = read_file();
            map.remove(server);
            write_private(&file_path(), &serde_json::to_vec_pretty(&map)?)
        }
    }
}
