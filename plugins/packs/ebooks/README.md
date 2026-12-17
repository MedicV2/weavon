# The ebooks plugin

The `ebooks` plugin reads Kindle books, comic book archives, XPS documents, and Final Draft screenplays. It writes Pandoc JSON through the plugin interface `weavon-plugin-1`. The module is `ebooks.wasm`, and a signed pack (ADR 0013) holds it with `plugin.json`. The `weavon` program does not contain the plugin.

## Build and test

Run these commands from the repository root.

```sh
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-ebooks
cargo test --manifest-path plugins/packs/Cargo.toml -p weavon-plugin-ebooks
```

The module is `plugins/packs/target/wasm32-unknown-unknown/release/ebooks.wasm`. The tests in `tests/wasm.rs` build the release module and run it in `weavon_wasm_filter` with `PluginLimits::restricted()`. The other tests run the plugin on the host through `weavon_plugin_sdk::run_on_bytes`. The builders in `tests/fixtures/` write each test input from the public specification of its format.

## Formats

The interface gives no format name to the module, so the module finds the format from the first bytes of the input. The Rust function `ebooks::convert` also takes a format name of `plugin.json`, and then reads the input only as that format.

| Format | Extensions | Recognised by |
| --- | --- | --- |
| `mobi` | `mobi`, `prc`, `azw` | `BOOKMOBI` or `TEXtREAd` at offset 60 |
| `azw3`, `kf8` | `azw3`, `kf8` | `BOOKMOBI` at offset 60 |
| `cbz` | `cbz` | a ZIP archive that is not an XPS package |
| `xps`, `oxps` | `xps`, `oxps` | a ZIP archive with a `fixedrepresentation` relationship in `_rels/.rels`, whatever the names of its parts |
| `fdx` | `fdx` | the start tag `<FinalDraft` in the first `SNIFF_BYTES` of the input (`src/xml.rs`) |

With the format name `fdx`, the start tag can come after the first `SNIFF_BYTES`.

## Kindle books

A Kindle book is a PalmDB file. Record 0 has the PalmDOC header, the MOBI header, and the EXTH header. The text records follow record 0. The plugin reads the records at their offsets, and decompresses text with no compression, PalmDOC compression, or HUFF/CDIC compression. It removes the trailing entries of each text record.

| EXTH record | Metadata |
| --- | --- |
| 100 | `author`, once for each record |
| 101 | `publisher` |
| 103 | `description`, as blocks of its HTML |
| 104 | `identifier` |
| 105 | `subject`, once for each record |
| 106 | `date` |
| 503, or else the full name of the MOBI header | `title` |
| 524 | `lang` |

- A MOBI book gives the blocks of its HTML. A `filepos` link goes to `#fileposN`, and an empty span with the identifier `fileposN` marks its target. An image with `recindex` has the URL `recindex:N`.
- A KF8 book gives the XHTML files of its first flow. The plugin rebuilds each file from the skeleton index and the fragment index. It does not read the CSS and the other flows. A `kindle:` URL stays as it is.
- A MOBI book with a KF8 part (EXTH record 121) gives its KF8 part.
- A PalmDOC text (`TEXtREAd`) gives one paragraph for each block of lines. A blank line ends a paragraph.
- A book with DRM, which has an encryption type that is not 0, ends with the failure `Encrypted`.

| HTML | Output |
| --- | --- |
| `h1` to `h6` | a heading, with the `id` of the element |
| `p`, `div`, and the other block elements | a paragraph |
| `blockquote`, `ul`, `ol`, `li`, `pre`, `hr` | a block quote, a list, a list item, a code block, a horizontal rule |
| `b`, `strong`, `i`, `em`, `u`, `s`, `sup`, `sub`, `code`, and the elements like them | strong, emphasized, underlined, struck-out, superscript, subscript, or code text |
| `a href`, `a filepos`, `a id`, `img`, `br` | a link, a link to `#fileposN`, an empty span with the identifier, an image, a line break |

The text of `head`, `script`, and `style` is not read. The plugin decodes the named and numeric character references of HTML.

## Comic book archives

A comic book archive is a ZIP archive of page images: `jpg`, `jpeg`, `png`, `webp`, `gif`, and `avif`. The pages are the images in the natural order of their paths, so `page2.jpg` comes before `page10.jpg`. The plugin ignores the files and folders whose names start with a dot, such as the `._` files in the `__MACOSX/` folder. Each page is a figure with the identifier `page-N`, the caption `Page N`, and the image. The plugin reads only the names of the images.

The name of an archive entry is UTF-8 when bit 11 of its flags is set, and code page 437 when it is not. An Info-ZIP Unicode Path field (`0x7075`) replaces the name when its CRC-32 is that of the name and its text is UTF-8.

`ComicInfo.xml` gives the metadata. The plugin finds it, in any case, at the top of the archive or in the one folder that holds it. The file can be UTF-8 or UTF-16 with a byte order mark.

| `ComicInfo.xml` | Metadata |
| --- | --- |
| `Title`, `Series`, `Number`, `Volume`, `Summary`, `Publisher` | `title`, `series`, `number`, `volume`, `summary`, `publisher` |
| `Writer`, split at each comma | `author` |
| `Genre`, split at each comma | `genre` |
| `Year`, `Month`, `Day` | `date` |
| `LanguageISO` | `lang` |
| `PageCount`, or else the number of images | `page-count` |
| `Page` with a `Bookmark` | a level 2 heading before the page of its `Image` |

## XPS and OpenXPS

An XPS document (XPS 1.0) or an OpenXPS document (ECMA-388) is an OPC package. The plugin follows the relationship `fixedrepresentation` from `_rels/.rels` to the fixed document sequence, then to each fixed document and to each fixed page. It reads interleaved parts (`[N].piece`) and parts in UTF-8 or UTF-16.

The text of a page is the `UnicodeString` of each `Glyphs` element, at its origin after each `RenderTransform`. A string that starts with `{}` loses the `{}`. When a fixed document has a `DocumentStructure` relationship, the `StoryFragments` part of each page gives the reading order (ECMA-388 9.1.11 and 9.1.12). Each `Paragraph` of the story gives a paragraph with the glyph runs that its `NamedElement` references name. A reference to a named `Canvas` gives each glyph run in that `Canvas`, in markup order. The plugin sorts the other glyph runs by baseline, and then from left to right. One line holds the runs within half an em of its baseline. A gap of more than one and a half lines, or a change of the font size, starts a new paragraph. Each page is a division with the class `page` and the identifier `page-N`. The attribute `FixedPage.NavigateUri` of a `Glyphs` element gives a link.

The core properties (`docProps/core.xml`) give `title`, `subject`, `description`, `lang`, `date`, and `author` (the `creator`, split at each semicolon).

## Final Draft screenplays

| Paragraph type | Output |
| --- | --- |
| `Scene Heading` | a level 2 heading, with the attribute `number` for a numbered scene |
| `Action`, `General` | a paragraph |
| `Character` with its `Parenthetical`, `Dialogue`, and `Lyrics` | a `dialogue` division with a `character` division, `parenthetical` divisions, dialogue paragraphs, and `lyrics` divisions |
| each other type, such as `Transition` or `Shot` | a division with the type as its class, such as `transition` |

A `DualDialogue` element gives a `dual-dialogue` division. The `Style` of a text run gives strong, emphasized, underlined, struck-out, superscript, or subscript text, and `AllCaps` gives capital letters. A style that a `Style` value names more than one time applies one time. A line feed (`&#10;`) in the text of a `Text` element gives a line break. The title page gives a `title-page` division. Its first line is the metadata `title`, and the line after a line that ends with `by` is the metadata `author`.

## Statuses

The status of `weavon_plugin_run` is 0 for success, or the status of the `Failure`.

| `Failure` | Status | Meaning |
| --- | --- | --- |
| `UnknownFormat` | 1 | The input is in no format of the plugin, or not in the format that the caller gave. |
| `Malformed` | 2 | The input breaks a rule of its format. |
| `Limit` | 3 | The input passes a cap of the plugin. |
| `Input` | 4 | The host refused a read. |
| `Output` | 5 | The host refused a write. |
| `Encrypted` | 6 | The book has DRM, or an archive entry is encrypted. |

## Caps

An input that passes a cap ends with the failure `Limit`. The constants are in `src/lib.rs`. The plugin reads each PalmDB record and each ZIP entry at its offset, so its memory does not depend on the size of the input.

| Cap | Constant |
| --- | --- |
| Size of the input | `MAX_INPUT_BYTES` |
| One PalmDB record | `MAX_RECORD_BYTES` |
| The text of a book after decompression | `MAX_TEXT_BYTES` |
| HUFF and CDIC records, and INDX records of one index | `MAX_TABLE_RECORDS` |
| The phrases of a HUFF/CDIC dictionary, and the phrases that the plugin unpacks | `MAX_DICTIONARY_BYTES` |
| Entries of the KF8 skeleton index and of the fragment index | `MAX_INDEX_ENTRIES` |
| Nesting of HTML containers and inline elements, of XML elements, and of HUFF phrases | `MAX_DEPTH` |
| Inlines of one block | `MAX_INLINES` |
| Entries of a ZIP archive | `MAX_ENTRIES` |
| Central directory of a ZIP archive | `MAX_DIRECTORY_BYTES` |
| One ZIP entry, before and after decompression | `MAX_ENTRY_BYTES` |
| All ZIP entries after decompression | `MAX_INFLATED_BYTES` |
| Compression ratio of one ZIP entry | `MAX_RATIO` |
| One XML part or one screenplay | `MAX_XML_BYTES` |
| Pages of an XPS document | `MAX_PAGES` |
| Glyph runs of one XPS page | `MAX_GLYPH_RUNS` |

## Fuel

The fuel of a Kindle book grows in proportion to its word count. For a MOBI book with PalmDOC compression and simple paragraphs, such as `novel` in `tests/fixtures/kindle.rs`, the fuel of each word is approximately 1,400. The fuel limit of `PluginLimits::restricted()` is 25 million, and approximately 18,000 words use all of it. The default fuel limit of 50 million permits approximately 36,000 words. A longer book ends with `PluginError::OutOfFuel` from the host. The JSON encoder of `weavon_ast` uses approximately one quarter of the fuel.

The plugin decodes the HTML 4 character references from its own table. The first other named reference, such as `&NewLine;`, loads the full table of `weavon_core`. The fuel of that load is approximately 16 million.

The fuel of a comic book archive grows with its entry count and the size of `ComicInfo.xml`, because the plugin does not read the images. The fuel of an XPS document grows with its glyph runs, and the fuel of a screenplay grows with its size.

The release profile builds this module for speed (`opt-level = 3`), and the other modules for size. At `opt-level = "z"`, the code of the module is smaller, but a book uses approximately 1.4 times the fuel.

## Not read

- The plugin does not extract images. An image URL names a record (`recindex:N`, `kindle:embed:...`) or the path of an archive entry.
- CSS is not read, so formatting from a class is lost.
- An HTML table gives one paragraph for each cell.
- A `kindle:pos` link of a KF8 book stays as it is, and does not go to an anchor.
- The NCX index of a Kindle book is not read. The headings of the text give the structure.
- A `Glyphs` element with only `Indices` and no `UnicodeString` gives no text, because that text needs the character map of the font.
- Comic book archives in RAR (`cbr`) or 7z (`cb7`) format are not read.
- Script notes, revisions, headers, and footers of a screenplay are not read.
