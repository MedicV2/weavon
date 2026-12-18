#![no_main]

use libfuzzer_sys::fuzz_target;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosLimits, Indirect, ObjRef, OptimizeOptions, list_form_fields, optimize_pdf,
    parse_object, repair_document, write_object,
};

const MAX_INPUT: usize = 256 << 10;

fn fuzz_limits() -> CosLimits {
    CosLimits {
        max_depth: 32,
        max_entries: 4_096,
        max_string_len: 64 << 10,
        max_name_len: 1_024,
        max_objects: 2_048,
        max_revisions: 32,
        max_ref_depth: 16,
        max_decoded_len: 1 << 20,
        max_repair_len: MAX_INPUT as u64,
        max_output_len: 2 << 20,
        cancel: None,
        deadline: None,
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let limits = fuzz_limits();
    if mode & 0x03 == 0 {
        if let Ok(object) = parse_object(rest, &limits) {
            let mut buf = Vec::new();
            let _ = write_object(&object, &mut buf);
        }
        return;
    }

    let source = SliceSource(rest);
    let Ok(doc) = CosDoc::open(&source, limits) else {
        return;
    };
    let _ = doc.version();
    let _ = doc.revisions();
    let _ = doc.trailer();
    let _ = doc.info();
    let _ = doc.id();

    let upper = doc.size().min(32);
    for num in 1..upper {
        if let Ok(Indirect::Stream(stream)) = doc.get_object(ObjRef::new(num, 0)) {
            let _ = doc.decode_stream(&stream);
        }
    }
    let _ = doc.pages();
    let _ = list_form_fields(&doc);

    match mode & 0x03 {
        2 => {
            let mut out = Vec::new();
            let _ = repair_document(&doc, &mut out);
        }
        3 => {
            let mut out = Vec::new();
            let mut opts = OptimizeOptions::default();
            opts.strip_metadata = mode & 0x04 != 0;
            opts.remove_unused_resources = mode & 0x08 != 0;
            opts.strip_signatures = mode & 0x10 != 0;
            let _ = optimize_pdf(&doc, &opts, &mut out);
        }
        _ => {}
    }
});
