#![no_main]

use libfuzzer_sys::fuzz_target;
use weavon_core::{Context, ConversionLimits, Limits, Password, ReaderOptions};

const MAX_INPUT: usize = 256 << 10;

const KNOWN_PASSWORDS: [&str; 9] = [
    "",
    "user40",
    "user128",
    "aes128",
    "r5-user",
    "r6-user",
    "€uro-pässwort",
    "owner-aes128",
    "r6-owner",
];

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    let (password, pdf) = if let Some(&known) = KNOWN_PASSWORDS.get(usize::from(selector)) {
        (Password::new(known), rest)
    } else {
        let pw_len = usize::from(selector - KNOWN_PASSWORDS.len() as u8).min(rest.len());
        let (pw_bytes, pdf_bytes) = rest.split_at(pw_len);
        (Password::new(pw_bytes), pdf_bytes)
    };

    let mut context = Context::pure();
    context.set_conversion_limits(ConversionLimits::new(Limits {
        max_input_size: MAX_INPUT as u64,
        max_archive_size: 4 << 20,
        ..Limits::restricted()
    }));
    let mut options = ReaderOptions::default();
    options.password = password;
    let _ = weavon_pdf::read_pdf(pdf, &options, &mut context);
});
