//! The account password, for Command actions that need it (`password = true`).
//!
//! Asked at most once per run, at a hidden prompt on the controlling terminal (/dev/tty), and only
//! when such a step actually runs. It is passed to the step on stdin, never in argv or the
//! environment, and is never written to disk, the ledger or any output. Without a terminal the
//! step fails with a message instead of hanging.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// Shared across clones of an [crate::Env]; Debug never shows the value.
#[derive(Clone, Default)]
pub struct Password(Arc<Mutex<Option<String>>>);

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<hidden>)")
    }
}

impl Password {
    /// A preset value, for tests.
    #[doc(hidden)]
    pub fn preset(value: &str) -> Password {
        Password(Arc::new(Mutex::new(Some(value.to_string()))))
    }

    /// The password, asking for it the first time.
    pub fn get(&self) -> Result<String, String> {
        let mut slot = self.0.lock().map_err(|_| "password lock poisoned")?;
        if let Some(p) = slot.as_ref() {
            return Ok(p.clone());
        }
        let p = ask()?;
        *slot = Some(p.clone());
        Ok(p)
    }
}

/// Turns terminal echo back on when dropped, even if reading fails.
struct EchoOff(File);

impl EchoOff {
    fn new(tty: &File) -> Result<EchoOff, String> {
        stty(tty, "-echo")?;
        Ok(EchoOff(tty.try_clone().map_err(|e| format!("/dev/tty: {e}"))?))
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        let _ = stty(&self.0, "echo");
    }
}

fn stty(tty: &File, arg: &str) -> Result<(), String> {
    let input = tty.try_clone().map_err(|e| format!("/dev/tty: {e}"))?;
    let ok = Command::new("/bin/stty").arg(arg).stdin(Stdio::from(input)).status().map(|s| s.success()).unwrap_or(false);
    if ok { Ok(()) } else { Err(format!("could not set the terminal to {arg}")) }
}

fn ask() -> Result<String, String> {
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| "this step needs your account password and there is no terminal to ask on: run `rig apply` in a terminal".to_string())?;
    let user = std::env::var("USER").unwrap_or_else(|_| "this account".into());
    let mut out = tty.try_clone().map_err(|e| format!("/dev/tty: {e}"))?;
    write!(out, "rig: password for {user} (hidden, used for this run only): ").map_err(|e| format!("/dev/tty: {e}"))?;
    out.flush().ok();
    let line = {
        let _echo = EchoOff::new(&tty)?;
        let mut line = String::new();
        BufReader::new(&tty).read_line(&mut line).map_err(|e| format!("reading the password: {e}"))?;
        line
    };
    writeln!(out).ok();
    let p = line.trim_end_matches(['\r', '\n']).to_string();
    if p.is_empty() {
        return Err("no password entered".into());
    }
    Ok(p)
}
