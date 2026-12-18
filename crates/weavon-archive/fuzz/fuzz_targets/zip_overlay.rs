#![no_main]

use libfuzzer_sys::fuzz_target;
use weavon_archive::zip::{Archive, ArchiveLimits, ArchiveOverlay};
use weavon_core::Limits;

const MAX_INPUT: usize = 256 << 10;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let limits = ArchiveLimits::from_limits(&Limits {
        max_archive_entries: 256,
        max_archive_size: 2 << 20,
        max_resource_size: 512 << 10,
        ..Limits::restricted()
    });
    let Ok(mut overlay) = ArchiveOverlay::open(rest, limits) else {
        return;
    };

    let _ = overlay.part("word/document.xml");
    let _ = overlay.part("_rels/.rels");
    match mode % 4 {
        0 => {
            let _ = overlay.replace(
                "word/document.xml",
                b"<document><body>Spliced</body></document>".to_vec(),
            );
        }
        1 => {
            let _ = overlay.add("custom/part.xml", b"<custom/>".to_vec());
        }
        2 => {
            let _ = overlay.remove("word/document.xml");
            let _ = overlay.add("word/document.xml", b"<document/>".to_vec());
        }
        _ => {
            let _ = overlay.remove("mimetype");
            let _ = overlay.add("mimetype", b"application/epub+zip".to_vec());
        }
    }

    if let Ok(output) = overlay.write() {
        let mut reopened = Archive::open(&output.bytes, limits)
            .expect("ArchiveOverlay::write produced an unreadable ZIP archive");
        for idx in 0..reopened.len().min(32) {
            let _ = reopened.read_index(idx);
        }
    }
});
