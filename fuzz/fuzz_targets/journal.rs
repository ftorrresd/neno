#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| neno_fuzz::fuzz("journal", data));
