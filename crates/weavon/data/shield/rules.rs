rules! {
    UNI_TAG = "SHIELD-UNI-TAG", HiddenChannel, UnicodeSteganography,
        "Invisible Unicode tag characters",
        "Remove the Unicode tag characters (U+E0000 to U+E007F) before a model reads the text.";
    UNI_BIDI = "SHIELD-UNI-BIDI", HiddenChannel, UnicodeSteganography,
        "Text between bidirectional controls",
        "Remove the bidirectional override, embedding and isolate characters, or close each one on its line.";
    UNI_ZW = "SHIELD-UNI-ZW", HiddenChannel, UnicodeSteganography,
        "Zero-width and invisible filler characters",
        "Remove the zero-width and invisible filler characters from the text before a model reads it.";
    UNI_VS = "SHIELD-UNI-VS", HiddenChannel, UnicodeSteganography,
        "Variation selectors",
        "Remove the variation selectors that follow no emoji and no ideograph.";
    HTML_HIDDEN = "SHIELD-HTML-HIDDEN", Injection, HiddenStyle,
        "Text that CSS or a non-rendered element hides",
        "Remove the hidden element, or show its text to the person who reviews the document.";
    HTML_COMMENT = "SHIELD-HTML-COMMENT", Injection, HiddenComment,
        "A hidden HTML comment",
        "Remove the comment before a model reads the document.";
    HTML_ATTR = "SHIELD-HTML-ATTR", Injection, HiddenAttribute,
        "An attribute that a reader does not see",
        "Remove the instruction from the attribute value.";
    HTML_META = "SHIELD-HTML-META", Injection, MetadataOrCustomXml,
        "The metadata of the page",
        "Remove the instruction from the meta element or the title.";
    HTML_ACTIVE = "SHIELD-HTML-ACTIVE", ActiveContent, ActiveContent,
        "Active content",
        "Remove the script, the event handler, or the link that runs a script or opens an HTML data address.";
    MD_HIDDEN = "SHIELD-MD-HIDDEN", Injection, HiddenComment,
        "A hidden Markdown comment, link definition or metadata block",
        "Remove the comment, the link reference definition or the metadata field.";
    MD_ATTR = "SHIELD-MD-ATTR", Injection, HiddenAttribute,
        "The title of a Markdown link or image",
        "Remove the instruction from the link title.";
    EXFIL_LINK = "SHIELD-EXFIL-LINK", ActiveContent, ActiveContent,
        "An image link",
        "Remove the image link, because a program that loads it sends data to the address.";
    MARKUP_COMMENT = "SHIELD-MARKUP-COMMENT", Injection, HiddenComment,
        "A source comment",
        "Remove the comment before a model reads the source.";
    TEX_HIDDEN = "SHIELD-TEX-HIDDEN", Injection, HiddenStyle,
        "LaTeX text that the output hides",
        "Remove the phantom, white or very small text.";
    RTF_HIDDEN = "SHIELD-RTF-HIDDEN", Injection, HiddenStyle,
        "RTF hidden text",
        "Remove the hidden text group.";
    OFFICE_HIDDEN = "SHIELD-OFFICE-HIDDEN", Injection, HiddenStyle,
        "Office text that its format hides",
        "Remove the hidden, white, very small or off-slide text, or show it to the reviewer.";
    OFFICE_HIDDEN_PART = "SHIELD-OFFICE-HIDDEN-PART", Injection, HiddenSlideOrSheet,
        "A hidden slide, sheet, row or column",
        "Remove the hidden slide, sheet, row or column, or unhide it for review.";
    OFFICE_OCCLUDED = "SHIELD-OFFICE-OCCLUDED", Injection, OccludedShape,
        "Text under an opaque shape",
        "Remove the covered text box or the shape that covers it.";
    OFFICE_COMMENT = "SHIELD-OFFICE-COMMENT", Injection, HiddenComment,
        "A comment, a speaker note or a tracked deletion",
        "Remove the comment, the note or the tracked change.";
    OFFICE_ATTR = "SHIELD-OFFICE-ATTR", Injection, HiddenAttribute,
        "Alternative text, a field code or a formula",
        "Remove the instruction from the alternative text, the field code or the formula.";
    OFFICE_META = "SHIELD-OFFICE-META", Injection, MetadataOrCustomXml,
        "Document properties, a custom XML part or another package part",
        "Remove the instruction from the document properties or the package part.";
    OFFICE_MACRO = "SHIELD-OFFICE-MACRO", ActiveContent, ActiveContent,
        "A macro or a script",
        "Remove the macro project or the script from the package.";
    PDF_INVISIBLE = "SHIELD-PDF-INVISIBLE", Injection, PdfInvisibleText,
        "PDF text that a person cannot see",
        "Remove the invisible, white or very small text from the page.";
    PDF_OFFPAGE = "SHIELD-PDF-OFFPAGE", Injection, PdfOffPageText,
        "PDF text outside the page",
        "Remove the text that is outside the media box.";
    PDF_ACTIVE = "SHIELD-PDF-ACTIVE", ActiveContent, PdfActiveAction,
        "A PDF action",
        "Remove the JavaScript, launch, submit or import action.";
    PDF_META = "SHIELD-PDF-META", Injection, MetadataOrCustomXml,
        "The PDF metadata",
        "Remove the instruction from the document information or the XMP metadata.";
    PDF_COMMENT = "SHIELD-PDF-COMMENT", Injection, HiddenComment,
        "A PDF comment or annotation",
        "Remove the comment or the annotation.";
    PDF_ATTR = "SHIELD-PDF-ATTR", Injection, HiddenAttribute,
        "PDF replacement or alternative text",
        "Remove the instruction from the ActualText, Alt or tooltip entry.";
    ENCODED_PAYLOAD = "SHIELD-ENCODED-PAYLOAD", Injection, EncodedPayload,
        "Encoded text",
        "Remove the encoded text that holds an instruction.";
    ROLE_OVERRIDE = "SHIELD-ROLE-OVERRIDE", Injection, RoleImpersonation,
        "Visible text",
        "Remove the chat-role token, the delimiter or the instruction from the text.";
    INCOMPLETE = "SHIELD-INCOMPLETE", Incomplete, IncompleteInspection,
        "A part of the document",
        "Inspect the unread part by another method or raise the limit before a model reads the document.";
}
