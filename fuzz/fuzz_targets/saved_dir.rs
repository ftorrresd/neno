#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| neno_fuzz::fuzz("saved_dir", data));
