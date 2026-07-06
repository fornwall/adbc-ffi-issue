# adbc-ffi-issue

Minimal, standalone reproduction of a **memory-safety bug in [`adbc_ffi`]**: the
`release` callback it installs on every `AdbcError` is not idempotent, so
releasing an error twice — which consumers do via the standard ADBC / Arrow C
Data Interface idiom — double-frees and aborts the process.

Depends only on crates.io (`adbc_core` + `adbc_ffi` `0.23`); no external services.

[`adbc_ffi`]: https://crates.io/crates/adbc_ffi

## Run it

```sh
cargo run
```

Output with `adbc_ffi` 0.23.0 (current release):

```text
-> first release (frees `message`)
-> second release (double-free on buggy adbc_ffi)
free(): double free detected in tcache 2
```

…followed by `SIGABRT`. With a fixed `adbc_ffi` the program instead prints:

```text
-> first release (frees `message`)
-> second release (double-free on buggy adbc_ffi)
   (release already NULL — nothing to do)
No crash: adbc_ffi's AdbcError release is idempotent (release was nulled). ...
```

and exits `0`.

## The bug

`adbc_ffi` installs `release_ffi_error` as the `release` callback on every
`AdbcError` it produces. It frees the error's `message` (and `private_data`) but
does **not** null those pointers, nor the `release` pointer itself
(`adbc_ffi-0.23.0/src/types.rs`, `release_ffi_error`, ~line 559):

```rust
unsafe extern "C" fn release_ffi_error(error: *mut FFI_AdbcError) {
    match error.as_mut() {
        None => (),
        Some(error) => {
            drop(CString::from_raw(error.message));              // frees message
            if !error.private_data.is_null() {
                drop(Box::from_raw(error.private_data as *mut ErrorPrivateData));
            }
            // error.message / error.private_data / error.release are all left intact
        }
    }
}
```

The ADBC and Arrow C Data Interface convention is that a `release` callback marks
the structure released by **setting `release` to NULL**, so the standard consumer
guard makes a second release a safe no-op:

```c
if (error.release) error.release(&error);   // idiomatic; expected to be repeatable
```

Because `release_ffi_error` leaves `release` set (and `message` dangling), the
second guarded call re-enters and double-frees. The C/C++ ADBC drivers null the
pointer and so are unaffected; `adbc_ffi` is the outlier.

`src/main.rs` performs exactly this guarded double-release — mirroring what a
consumer does when an error is released along two paths.

## Background: why this matters

- **It affects every Rust ADBC driver**, since they all export their C ABI
  through `adbc_ffi`.
- It surfaces most visibly under the official **`adbc_validation`** C++
  conformance suite. Its assertion matcher `IsAdbcStatusCode::MatchAndExplain`
  releases the error on a *failed* status assertion (without nulling
  `error->release`), and the test fixture teardown then releases it again. With a
  self-nulling release this is harmless; with `adbc_ffi` it double-frees. The net
  effect: **a single failed error-path assertion aborts the whole test process**,
  hiding the real (clean) failure and taking down every later test in the run.
  Driver authors are forced to isolate each test in its own process, and
  error-path tests can never be made green even when the driver behaves
  correctly.
- Discovered while running `adbc_validation` against a Rust Cloud Spanner ADBC
  driver.

## Suggested fix

Make `release_ffi_error` idempotent by nulling what it consumed, matching the
Arrow/ADBC "release nulls itself" convention:

```rust
unsafe extern "C" fn release_ffi_error(error: *mut FFI_AdbcError) {
    if let Some(error) = error.as_mut() {
        if !error.message.is_null() {
            drop(CString::from_raw(error.message));
            error.message = std::ptr::null_mut();
        }
        if !error.private_data.is_null() {
            drop(Box::from_raw(error.private_data as *mut ErrorPrivateData));
            error.private_data = std::ptr::null_mut();
        }
        error.release = None; // a second release is now a safe no-op
    }
}
```

## Version

- `adbc_ffi` 0.23.0 (behaviour also present on `apache/arrow-adbc` `main` at the
  time of writing)

## License

Apache-2.0.
