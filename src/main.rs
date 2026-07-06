//! Minimal reproduction of a non-idempotent `AdbcError` release in `adbc_ffi`.
//!
//! `adbc_ffi` installs `release_ffi_error` as the `release` callback on every
//! `AdbcError` it produces. That callback frees the error's `message` (and
//! `private_data`) but does **not** clear those pointers or the `release`
//! pointer. So the standard ADBC / Arrow C Data Interface idiom —
//!
//! ```c
//! if (error.release) error.release(&error);
//! ```
//!
//! — is *not* safe to run twice: the second call re-enters `release_ffi_error`
//! and double-frees `message`, aborting the process.
//!
//! A well-behaved release nulls `release` (and the freed pointers) so the guard
//! makes a second release a no-op. This program calls the release exactly the way
//! a consumer does (guarded), twice, mirroring what the `adbc_validation` suite
//! does when an error-path assertion fails: the assertion matcher releases the
//! error once, then the test fixture teardown releases it again.
//!
//! Run it:
//!
//! ```text
//! cargo run
//! ```
//!
//! - With `adbc_ffi` 0.23.0 (the current release): aborts with
//!   `free(): double free detected in tcache 2` before reaching the final line.
//! - With a fixed `adbc_ffi` (release nulls itself): prints the success line and
//!   exits 0.

use adbc_core::error::{Error, Status};
use adbc_ffi::FFI_AdbcError;

fn main() {
    // Produce an error exactly as a driver would on a failed operation, and turn
    // it into the C-ABI `AdbcError` the driver hands back to its caller.
    let error = Error::with_message_and_status("something went wrong", Status::Internal);
    let mut ffi_error: FFI_AdbcError = error
        .try_into()
        .expect("error message has no interior NUL");

    // A consumer releases the error, following the standard idiom: guard on
    // `release`, call it, and rely on a well-behaved release having nulled
    // `release` so any later release is a safe no-op.
    unsafe {
        release_once(&mut ffi_error, "first release (frees `message`)");

        // With a correct, self-nulling release this second guarded call is a
        // no-op. With adbc_ffi 0.23.0, `release` is still set and `message` still
        // points at the freed allocation, so this double-frees and aborts.
        release_once(&mut ffi_error, "second release (double-free on buggy adbc_ffi)");
    }

    println!(
        "No crash: adbc_ffi's AdbcError release is idempotent (release was nulled). \
         This line only prints against a fixed adbc_ffi."
    );
}

/// Invoke the error's `release` callback the way every ADBC consumer does.
unsafe fn release_once(error: *mut FFI_AdbcError, label: &str) {
    eprintln!("-> {label}");
    if let Some(release) = (*error).release {
        release(error);
    } else {
        eprintln!("   (release already NULL — nothing to do)");
    }
}
