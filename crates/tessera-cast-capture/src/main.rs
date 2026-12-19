//! Thin Rust entry point for the C11 zero-copy PipeWire DMA-BUF -> VA-API
//! H.264 capture helper (`src/capture.c`).

use std::ffi::{CString, c_char, c_int};
use std::process::ExitCode;

unsafe extern "C" {
    fn tessera_cast_capture_main(argc: c_int, argv: *const *const c_char) -> c_int;
}

fn main() -> ExitCode {
    let args: Vec<CString> = std::env::args_os()
        .map(|arg| CString::new(arg.as_encoded_bytes()).unwrap_or_else(|_| CString::default()))
        .collect();
    let ptrs: Vec<*const c_char> = args.iter().map(|s| s.as_ptr()).collect();
    let argc = c_int::try_from(ptrs.len()).unwrap_or(c_int::MAX);
    // SAFETY: `ptrs` borrows live, NUL-terminated CStrings for the duration of the call.
    let code = unsafe { tessera_cast_capture_main(argc, ptrs.as_ptr()) };
    let byte = u8::try_from(code).unwrap_or(1);
    ExitCode::from(byte)
}
