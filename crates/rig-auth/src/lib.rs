//! Checks an account's password with macOS, through PAM's `checkpw` service: the one Apple keeps for exactly this.
//! The password stays in this process; it is never an argument of another one.

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::null_mut;

const PAM_SUCCESS: c_int = 0;
const PAM_CONV_ERR: c_int = 6;
const PAM_AUTH_ERR: c_int = 9;
const PAM_USER_UNKNOWN: c_int = 13;
const PAM_AUTHTOK: c_int = 6;
const PAM_SILENT: c_int = c_int::MIN;

#[repr(C)]
struct Conversation {
    ask: extern "C" fn(c_int, *const c_void, *mut c_void, *mut c_void) -> c_int,
    data: *mut c_void,
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conversation: *const Conversation, handle: *mut *mut c_void) -> c_int;
    fn pam_set_item(handle: *mut c_void, item: c_int, value: *const c_void) -> c_int;
    fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
}

/// `checkpw` uses the password it was given and has nothing to ask.
extern "C" fn no_questions(_: c_int, _: *const c_void, _: *mut c_void, _: *mut c_void) -> c_int {
    PAM_CONV_ERR
}

/// Whether this is the account's password. An error means macOS couldn't say, not that it is wrong.
pub fn password_is_correct(user: &str, password: &str) -> Result<bool, String> {
    let user = CString::new(user).map_err(|_| "the account name has a zero byte")?;
    let Ok(password) = CString::new(password) else { return Ok(false) };
    let conversation = Conversation { ask: no_questions, data: null_mut() };
    let mut handle = null_mut();
    // SAFETY: every pointer outlives the calls, the handle is only used after pam_start gave one, and it is ended once.
    let status = unsafe {
        let started = pam_start(c"checkpw".as_ptr(), user.as_ptr(), &conversation, &mut handle);
        if started != PAM_SUCCESS || handle.is_null() {
            return Err(format!("macOS could not check the password (PAM error {started})"));
        }
        let mut status = pam_set_item(handle, PAM_AUTHTOK, password.as_ptr().cast());
        if status == PAM_SUCCESS {
            status = pam_authenticate(handle, PAM_SILENT);
        }
        pam_end(handle, status);
        status
    };
    match status {
        PAM_SUCCESS => Ok(true),
        PAM_AUTH_ERR | PAM_USER_UNKNOWN => Ok(false),
        other => Err(format!("macOS could not check the password (PAM error {other})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Accounts that don't exist, so no real one collects failed attempts.
    #[test]
    fn an_unknown_account_has_no_correct_password() {
        assert_eq!(password_is_correct("rig-test-no-such-user", "anything"), Ok(false));
        assert_eq!(password_is_correct("rig-test-no-such-user", ""), Ok(false));
    }

    #[test]
    fn a_password_with_a_zero_byte_is_wrong() {
        assert_eq!(password_is_correct("rig-test-no-such-user", "a\0b"), Ok(false));
    }
}
