#![no_main]

use libfuzzer_sys::fuzz_target;
use weavon::shield::{EnvelopeMeta, ShieldInput, ShieldOptions, UntrustedEnvelope, scan};
use weavon_core::{FormatId, Limits};

const MAX_INPUT: usize = 256 << 10;

const FORMAT_HINTS: [Option<FormatId>; 10] = [
    None,
    Some(FormatId::Html),
    Some(FormatId::Markdown),
    Some(FormatId::Pdf),
    Some(FormatId::Docx),
    Some(FormatId::Xlsx),
    Some(FormatId::Pptx),
    Some(FormatId::Latex),
    Some(FormatId::Rtf),
    Some(FormatId::Plain),
];

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let mut input = ShieldInput::new(rest);
    if let Some(format) = FORMAT_HINTS[usize::from(mode & 0x0f) % FORMAT_HINTS.len()] {
        input = input.with_format(format);
    }
    if mode & 0x10 != 0 {
        input = input.with_source_name("fuzz-input.bin");
    }

    let mut options = ShieldOptions::default();
    options.limits = Limits {
        max_input_size: MAX_INPUT as u64,
        max_archive_entries: 256,
        max_archive_size: 2 << 20,
        max_resource_size: 512 << 10,
        ..Limits::restricted()
    };
    options.max_findings = 64;
    options.check_visible_directives = mode & 0x20 == 0;

    let report = scan(&input, &options);
    let _ = report.verdict();
    let _ = report.render_human();
    let _ = report.render_json();
    let _ = report.render_sarif();
    let _ = report.to_diagnostic_entries();

    if let Ok(text) = std::str::from_utf8(rest) {
        let wrapped = UntrustedEnvelope::wrap(text, EnvelopeMeta::from_report(&report));
        assert!(
            !text.contains(wrapped.boundary_token()),
            "boundary token must not appear in wrapped content"
        );
    }
});
