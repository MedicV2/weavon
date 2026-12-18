#![no_main]

use libfuzzer_sys::fuzz_target;

const MAX_INPUT: usize = 256 << 10;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let _ = weavon_plugin_sdk::run_on_bytes(iwork::run, data);
});
