# The xml plugin

The `xml` plugin reads documents in five specialist XML vocabularies. These are DITA, S1000D, Akoma Ntoso, XBRL, and Inline XBRL. The plugin writes Pandoc JSON through the plugin interface `weavon-plugin-1`. The module is `xml.wasm`, and a signed pack (ADR 0013) holds it with `plugin.json`. The `weavon` program does not contain the plugin.

## Build and test

Run these commands from the repository root.

```sh
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-xml
cargo test --manifest-path plugins/packs/Cargo.toml -p weavon-plugin-xml
```

The module is `plugins/packs/target/wasm32-unknown-unknown/release/xml.wasm`. The tests in `tests/wasm.rs` build the release module and run it in `weavon_wasm_filter` with `PluginLimits::restricted()`. The other tests run the plugin on the host through `weavon_plugin_sdk::run_on_bytes`. Each input in `tests/fixtures/mod.rs` follows the public specification of its format.

## Formats

The interface gives no format name to the module. So the module finds the format from the root element in the first `SNIFF_BYTES` of the input. The Rust function `xml::convert` also takes a format name of `plugin.json`, and then reads the input only as that format.

| Format | Extensions | Recognised by |
| --- | --- | --- |
| `dita` | `dita`, `ditamap` | the root `topic`, `concept`, `task`, `reference`, `glossentry`, `glossgroup`, or `troubleshooting`, or the root `map` or `bookmap` with the text `DITA` or `ditaarch` in the first `SNIFF_BYTES` |
| `s1000d` | none | the root `dmodule` |
| `akoma-ntoso` | `akn` | the root `akomaNtoso` |
| `xbrl` | `xbrl` | the root `xbrl` with the XBRL 2.1 instance namespace in the first `SNIFF_BYTES` |
| `ixbrl` | none | the root `html` with an Inline XBRL 1.0 or 1.1 namespace in the first `SNIFF_BYTES` |

The plugin reads UTF-8 and UTF-16 with a byte order mark. It knows the named character references of HTML, such as `&nbsp;`.

## DITA

A topic gives its title, its authors, and its creation date as metadata. The body of the topic follows. Each nested topic and each section is a header. The header is level 1 in the root topic, and one level deeper for each nesting. Each `step` is an item of a numbered list. A `dl` or `parml` element is a definition list, a `properties` or `simpletable` element is a table, and a `note` is a block quotation.

A map gives a bullet list of its topic references, nested as in the map. Each item links to the `href` of its reference, with the `navtitle` as the link text. A `topicgroup` adds its references to the list of its parent, and the plugin does not read a `reltable`. The plugin reads one file, so it does not read the topics of a map.

## S1000D

A data module gives its technical name as the title and its information name as the subtitle. Its data module code is the identifier, and its issue date and language are the date and the language of the document. Each `proceduralStep` is an item of a numbered list. A `warning`, `caution`, or `note` is a block quotation. A `dmRef` is the data module code that it refers to, for example `DMC-BIKE-A-DA1-00-00-00A-520A-A`.

## Akoma Ntoso

A document gives its `docTitle` or `shortTitle` as the title and the `FRBRdate` of its work as the date. Each hierarchy element, such as `chapter`, `section`, or `article`, is a header from its `num`, `heading`, and `subheading`. The `eId` of the element is the identifier of the header.

## XBRL

An instance gives three parts. Each part starts with a level 1 header.

1. `Contexts` is a table with the identifier, the entity, the period, and the dimensions of each context.
2. `Units` is a table with the identifier and the measures of each unit. A `divide` unit shows its numerator and its denominator with a slash between them.
3. `Facts` gives a level 2 header for each context. Under the header, a table gives the concept, the value, the unit, and the decimals of each fact of that context. The facts of a tuple are rows of the same table. A fact with `xsi:nil="true"` shows `nil`.

The metadata title is the value of an `EntityRegistrantName` fact, and the date is the value of a `DocumentPeriodEndDate` fact.

## Inline XBRL

An Inline XBRL document gives its HTML body, then the three parts of an XBRL instance from its facts, contexts, and units. The body does not show the content of `ix:header`, but the facts table includes its hidden facts. A `nonFraction` or `fraction` fact in the body is a span with the class `fact` and the attributes of the fact. A `nonNumeric` fact shows its content, which can hold paragraphs and tables.

The facts table shows the value of each `nonFraction` fact after its transformation, its scale, and its sign. For example, the text `1,250` with the format `ixt:num-dot-decimal` and the scale `3` gives `1250000`. The plugin knows these formats of the Inline XBRL transformation registry:

| Formats | Result |
| --- | --- |
| `num-dot-decimal`, `numdotdecimal`, `numcommadot`, `numspacedot` | the digits, and the dot as the decimal point |
| `num-comma-decimal`, `numcommadecimal`, `numdotcomma`, `numspacecomma`, `numcomma` | the digits, and the comma as the decimal point |
| `fixed-zero`, `zerodash` | `0` |

For each other format, and for a scale larger than `MAX_SCALE` in `src/xbrl.rs`, the facts table shows the text of the fact. The value of a `nonNumeric` fact does not include the text of its `ix:exclude` elements.

## Statuses

| Status | Cause |
| --- | --- |
| `UnknownFormat` | The root element is in no row of the format table, or not in the format that the caller names. |
| `Malformed` | The input is not well-formed XML, or not UTF-8 or UTF-16 text. |
| `Limit` | The input passes a cap of the next section. |

## Caps

| Cap | Constant | Result |
| --- | --- | --- |
| Size of the input | `MAX_XML_BYTES` in `weavon-plugin-kit/src/xml.rs` | `Limit` |
| Element nesting | `MAX_DEPTH` in `weavon-plugin-kit/src/xml.rs` | `Limit` |
| Inlines and blocks of one top-level block | `MAX_NODES` in `weavon-plugin-kit/src/markup.rs` | `Limit` |
| Entries of a DITA map | `MAX_MAP_ENTRIES` in `src/dita.rs` | `Limit` |
| Text of one cell of an XBRL table | `MAX_CELL_BYTES` in `src/xbrl.rs` | The text stops with an ellipsis (`…`). |
| Rows and words of one XBRL table | `MAX_TABLE_ROWS` and `MAX_TABLE_WORDS` in `src/xbrl.rs` | The rows continue in a new table with the same header row. |

The host runs a module with a stack of 256 calls. `MAX_DEPTH` keeps the deepest document that the plugin accepts below that stack. The tests in `tests/wasm.rs` convert a document at that depth.

## Fuel

The fuel of a run grows in proportion to the input. This table gives the fuel of the release module for the inputs of `tests/fixtures/mod.rs`. The last two columns give the approximate number of units that uses all of the fuel. Each number is the same in each run.

| Input | Unit | Fuel for each unit | Units with `PluginLimits::restricted()` | Units with the default limits |
| --- | --- | --- | --- | --- |
| DITA paragraph text (`wide_topic`) | word | approximately 1,200 | approximately 20,000 | approximately 41,000 |
| XBRL facts (`xbrl_facts`) | fact | approximately 33,000 | approximately 750 | approximately 1,500 |
| Text of one XBRL fact (`xbrl_long_fact`) | byte | approximately 34 | approximately 660,000 | approximately 1,400,000 |

The XML parse of `weavon_archive` uses approximately half of the fuel of a fact. A run that uses all of its fuel ends with `PluginError::OutOfFuel` from the host. So with the restricted or the default limits, the fuel ends before a paragraph reaches `MAX_NODES` and before a table reaches `MAX_TABLE_ROWS`. The host tests check those caps.

## Not read

- FictionBook (FB2) and OPML documents. The `weavon` program reads both formats (`-f fb2` and `-f opml`).
- DITA content references (`conref`, `conkeyref`) and keys. The plugin shows the element as it is.
- The topics of a DITA map, the applicability of S1000D, and the references of Akoma Ntoso to other documents. Each is in another file.
- The `continuedAt` chains of Inline XBRL. The value of a `nonNumeric` fact is its first part.
- The labels of an XBRL taxonomy. The facts table shows the concept name.
- XBRL footnotes and the relationships of Inline XBRL.
