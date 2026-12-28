//! The account password, for Command actions that need it (`password = true`).
//!
//! Asked at most once per run, at a hidden prompt on the controlling terminal (/dev/tty), and only
//! when such a step actually runs. macOS checks it right away, so a typo is asked for again instead of
//! failing inside the step with that tool's own error. It is passed to the step on stdin, never in argv or the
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

const TRIES: usize = 3;

fn ask() -> Result<String, String> {
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| "this step needs your account password and there is no terminal to ask on: run `rig apply` in a terminal".to_string())?;
    let user = current_user()?;
    let mut out = tty.try_clone().map_err(|e| format!("/dev/tty: {e}"))?;
    first_correct(
        || {
            write!(out, "rig: password for {user} (hidden, used for this run only): ").map_err(|e| format!("/dev/tty: {e}"))?;
            out.flush().ok();
            let line = {
                let _echo = EchoOff::new(&tty)?;
                let mut line = String::new();
                BufReader::new(&tty).read_line(&mut line).map_err(|e| format!("reading the password: {e}"))?;
                line
            };
            writeln!(out).ok();
            Ok(line.trim_end_matches(['\r', '\n']).to_string())
        },
        |p| rig_auth::password_is_correct(&user, p).unwrap_or(true), // macOS can't say: let the step find out
        |left| eprintln!("rig: that password is wrong. {left} more {}.", if left == 1 { "try" } else { "tries" }),
    )
}

/// Reads until a password passes the check, up to [TRIES] times. `wrong` hears how many tries are left.
fn first_correct(
    mut read: impl FnMut() -> Result<String, String>,
    mut check: impl FnMut(&str) -> bool,
    mut wrong: impl FnMut(usize),
) -> Result<String, String> {
    for left in (0..TRIES).rev() {
        let p = read()?;
        if p.is_empty() {
            return Err("no password entered".into());
        }
        if check(&p) {
            return Ok(p);
        }
        if left > 0 {
            wrong(left);
        }
    }
    Err(format!("wrong password {TRIES} times, so this step did not run"))
}

fn current_user() -> Result<String, String> {
    let out = Command::new("/usr/bin/id").arg("-un").output().map_err(|e| format!("id: {e}"))?;
    let user = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if user.is_empty() { Err("could not tell which account this is".into()) } else { Ok(user) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(lines: &[&str]) -> (Result<String, String>, Vec<usize>) {
        let mut lines = lines.iter();
        let mut left = Vec::new();
        let got = first_correct(|| Ok(lines.next().expect("asked too often").to_string()), |p| p == "right", |n| left.push(n));
        (got, left)
    }

    #[test]
    fn a_typo_is_asked_for_again() {
        assert_eq!(typed(&["right"]), (Ok("right".into()), vec![]));
        assert_eq!(typed(&["wrong", "right"]), (Ok("right".into()), vec![2]));
        assert_eq!(typed(&["wrong", "wrong", "right"]), (Ok("right".into()), vec![2, 1]));
    }

    #[test]
    fn gives_up_after_three_or_on_an_empty_line() {
        assert_eq!(typed(&["a", "b", "c"]), (Err("wrong password 3 times, so this step did not run".into()), vec![2, 1]));
        assert_eq!(typed(&["wrong", ""]).0, Err("no password entered".into()));
    }
}
