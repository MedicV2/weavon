#[cfg(any(feature = "format-html", feature = "format-office"))]
mod docx;
#[cfg(any(feature = "format-html", feature = "format-office"))]
mod epub;
#[cfg(any(feature = "format-html", feature = "format-office"))]
mod odf;
#[cfg(any(feature = "format-html", feature = "format-office"))]
mod package;
#[cfg(any(feature = "format-html", feature = "format-office"))]
mod pptx;
#[cfg(any(feature = "format-html", feature = "format-office"))]
mod style;
#[cfg(any(feature = "format-html", feature = "format-office"))]
mod xlsx;

use super::Sink;
#[cfg(any(feature = "format-html", feature = "format-office"))]
use package::{MainScan, PackageScan};

#[derive(Clone, Copy)]
pub(crate) struct Formats {
    package: fn(&mut Sink<'_>, &[u8], Formats),
    #[cfg(any(feature = "format-html", feature = "format-office"))]
    docx: Option<MainScan>,
    #[cfg(any(feature = "format-html", feature = "format-office"))]
    pptx: Option<MainScan>,
    #[cfg(any(feature = "format-html", feature = "format-office"))]
    xlsx: Option<MainScan>,
    #[cfg(any(feature = "format-html", feature = "format-office"))]
    epub: Option<PackageScan>,
    #[cfg(any(feature = "format-html", feature = "format-office"))]
    odf: Option<PackageScan>,
}

impl Formats {
    pub(crate) const fn or_none(formats: Option<Formats>) -> Formats {
        match formats {
            Some(formats) => formats,
            None => Formats::NONE,
        }
    }

    pub(crate) fn scan(self, sink: &mut Sink<'_>, bytes: &[u8]) {
        (self.package)(sink, bytes, self);
    }
}

#[cfg(any(feature = "format-html", feature = "format-office"))]
impl Formats {
    const NONE: Formats = Formats {
        package: package::scan,
        docx: None,
        pptx: None,
        xlsx: None,
        epub: None,
        odf: None,
    };

    pub(crate) const fn with_docx_epub(self) -> Formats {
        Formats {
            docx: Some(docx::scan),
            epub: Some(epub::scan),
            ..self
        }
    }

    pub(crate) const fn with_pptx_odf(self) -> Formats {
        Formats {
            pptx: Some(pptx::scan),
            odf: Some(odf::scan),
            ..self
        }
    }

    pub(crate) const fn with_xlsx(self) -> Formats {
        Formats {
            xlsx: Some(xlsx::scan),
            ..self
        }
    }
}

#[cfg(not(any(feature = "format-html", feature = "format-office")))]
impl Formats {
    const NONE: Formats = Formats {
        package: |sink, _, _| {
            sink.incomplete(
                &super::Site::default(),
                "This build has no ZIP reader, so the scan did not read the package.".to_owned(),
            );
        },
    };

    pub(crate) const fn with_docx_epub(self) -> Formats {
        self
    }

    pub(crate) const fn with_pptx_odf(self) -> Formats {
        self
    }

    pub(crate) const fn with_xlsx(self) -> Formats {
        self
    }
}
