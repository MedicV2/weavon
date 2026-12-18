#![no_main]

use ebooks::Format;
use libfuzzer_sys::fuzz_target;
use weavon_plugin_sdk::{Failure, Input, Output};

const MAX_INPUT: usize = 256 << 10;

fn run_for_format(format: Format, data: &[u8]) {
    let entry: fn(&Input, &mut Output) -> Result<(), Failure> = match format {
        Format::Mobi => |i, o| ebooks::convert(i, o, Some(Format::Mobi)),
        Format::Azw3 => |i, o| ebooks::convert(i, o, Some(Format::Azw3)),
        Format::Kf8 => |i, o| ebooks::convert(i, o, Some(Format::Kf8)),
        Format::Cbz => |i, o| ebooks::convert(i, o, Some(Format::Cbz)),
        Format::Xps => |i, o| ebooks::convert(i, o, Some(Format::Xps)),
        Format::Oxps => |i, o| ebooks::convert(i, o, Some(Format::Oxps)),
        Format::Fdx => |i, o| ebooks::convert(i, o, Some(Format::Fdx)),
    };
    let _ = weavon_plugin_sdk::run_on_bytes(entry, data);
}

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let result = weavon_plugin_sdk::run_on_bytes(ebooks::run, data);
    if result.status == Failure::UnknownFormat.status() {
        if let Some((&selector, rest)) = data.split_first() {
            let format = Format::ALL[usize::from(selector) % Format::ALL.len()];
            run_for_format(format, rest);
        }
    }
});
