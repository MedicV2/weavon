# Native features guide

Weavon starts in native mode when you run the `weavon` program. Native mode accepts the full <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> command line and adds native formats, `x_` Markdown extensions, an embedded PDF engine, project configuration, and workflow subcommands. Running the binary as `pandoc` or passing `--compat=pandoc` turns all native features off.

In native mode, Weavon reads <!-- fact:native_inputs -->56<!-- /fact --> input formats and writes <!-- fact:native_outputs -->83<!-- /fact --> output formats. In <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compatibility mode, it reads <!-- fact:compat_inputs -->52<!-- /fact --> input formats and writes <!-- fact:compat_outputs -->77<!-- /fact --> output formats.

## Data charts with `x_charts`

The `x_charts` extension renders fenced `chart` or `weavon-chart` code blocks into vector SVG charts in pure Rust. Enable it on the input format with `-f markdown+x_charts`.

Supported chart types for `type` (also accepted as `chart` or `kind`) are `bar` (aliases `bars` and `column`), `line` (alias `lines`), `scatter` (aliases `points` and `xy`), and `area`. Invalid specs or blocked external files emit a `W_CHART_UNSUPPORTED` warning and keep the original code block in the output.

### Inline row objects

Pass a YAML or JSON mapping inside a fenced `chart` block. With a `data` list of row objects, the first column becomes the horizontal axis unless you select columns with `x` and `y`.

````markdown
```chart
type: bar
title: Quarterly revenue and cost
x_label: Quarter
y_label: USD (millions)
data:
  - quarter: Q1
    revenue: 12
    cost: 8
  - quarter: Q2
    revenue: 19
    cost: 11
  - quarter: Q3
    revenue: 15
    cost: 9
```
````

Convert the file to HTML or PDF with `x_charts` turned on.

```sh
weavon -f markdown+x_charts report.md -o report.html
weavon -f markdown+x_charts report.md -o report.pdf
```

You can also pass inline data as a label-to-number mapping (`data: { Q1: 12, Q2: 19 }`), top-level `x` and `y` lists, or a `series` list with `name`, optional `color`, and `values` (or `points`).

````markdown
```chart
type: line
title: Monthly active users
labels: [Jan, Feb, Mar, Apr]
series:
  - name: Web
    color: "#2563eb"
    values: [120, 145, 168, 192]
  - name: Mobile
    color: "#16a34a"
    values: [80, 110, 140, 175]
```
````

### External CSV, TSV, XLSX, and JSON sources

Set `source` (alias `file`) to read chart data from an external `.csv`, `.tsv`, `.xlsx`, or `.json` file. Relative paths resolve from the document folder and must stay inside the allowed root folder. Under `--sandbox`, external chart data files are blocked.

````markdown
```chart
type: area
title: Latency trend
source: metrics/latency.csv
x: date
y: [p50, p95]
header: true
limit: 365
```
````

### Chart options

| Key | Aliases | Meaning |
| --- | --- | --- |
| `type` | `chart`, `kind` | Required. One of `bar`, `line`, `scatter`, or `area`. |
| `title` | | Optional chart title (up to 256 characters). |
| `x_label`, `y_label` | `x-label`, `xlabel`, `y-label`, `ylabel` | Optional axis labels. |
| `width`, `height` | | SVG dimensions in pixels. Width clamps to 240 to 2400 (default 640). Height clamps to 180 to 1600 (default 380). |
| `grid` | | Draw background grid lines (`true` by default). |
| `legend` | | Force the legend on (`true`) or off (`false`). |
| `x`, `y` | `x_column`, `x-column`, `y_columns`, `y-columns` | Column names or 1-based column numbers for tabular `data` or `source`. |
| `source` | `file` | External `.csv`, `.tsv`, `.xlsx`, or `.json` path (up to 4 MiB, 2,048 rows, and 32 series). |
| `format`, `sheet`, `range`, `header`, `limit` | | External source options, including Excel sheet name and A1 cell range (for example `A1:C25`). |

## File transclusion with `x_include`

The `x_include` extension inserts other documents, code slices, or data tables into a Markdown file before conversion. Enable it with `-f markdown+x_include`.

Weavon supports two directive forms.

1. A standalone paragraph containing `!include PATH [KEY=VALUE ...]` or `{{< include PATH [KEY=VALUE ...] >}}`.
2. A fenced div with the class `include` and the attribute `file`.

```markdown
!include chapters/intro.md shift-headings=1

!include src/lib.rs lines=10-25 code=rust dedent=true

::: {.include file="data/sales.csv" limit="20" caption="Q3 sales"}
:::
```

Run the conversion with `+x_include`.

```sh
weavon -f markdown+x_include book.md -o book.pdf
```

### Include attributes

| Attribute | Purpose |
| --- | --- |
| `lines` | 1-based inclusive line slice (`10-20`, `10-`, or `-20`). |
| `start`, `end` | Marker text. Includes lines after the first line matching `start` and before the next line matching `end`. |
| `dedent` | Removes common leading indentation when set to `true`. |
| `code` | Wraps the included text in a fenced code block with that language class. |
| `shift-headings` | Whole number added to every heading level in the included document. |
| `format` | Overrides the input reader name inferred from the file extension. |
| `header`, `limit`, `columns`, `caption`, `sheet`, `range`, `pointer` | Options for `.csv`, `.tsv`, `.xlsx`, and `.json` files turned into tables, including Excel A1 ranges and RFC 6901 JSON Pointers. |

### Include safety limits

Every relative include path starts from the folder of the file that holds the directive. By default, included files must stay inside the root document folder, and absolute paths, `..` escapes, or symlinks leaving the root fail with `E_INCLUDE_OUTSIDE_ROOT`. The reader of an included file, for example the `.. include::` directive of reStructuredText, also reads only files in the root. A `weavon.yaml` that you trusted with `weavon trust` or named with `--config` sets the root to its folder. Pass `--include-root DIR` to set a wider project root or `--allow-include-outside` to disable root containment.

Include expansion stops at cycles (`E_INCLUDE_CYCLE`), nesting depth 16 (`E_INCLUDE_DEPTH`), 1,000 total expansions, and the configured input size budget (`E_INCLUDE_BUDGET`).

## CriticMarkup and Word tracked changes with `x_criticmarkup`

The `x_criticmarkup` extension parses and writes CriticMarkup annotations and round trips them with Word tracked changes and comments.

### Supported CriticMarkup syntax

| Syntax | Meaning |
| --- | --- |
| `{++insertion++}` | Inserted text. |
| `{--deletion--}` | Deleted text. |
| `{~~old~>new~~}` | Substitution (deletion followed by insertion). |
| `{==highlight==}` | Highlighted span. |
| `{>>comment<<}` | Standalone reviewer comment. |
| `{==target text==}{>>comment<<}` | Word comment anchored to the highlighted range. |

### Markdown and Word round trip

Enable `+x_criticmarkup` on the Markdown input and on the DOCX output so Word comments are written alongside `<w:ins>` and `<w:del>` tracked changes.

```sh
# Markdown with CriticMarkup to Word with tracked changes and comments
weavon -f markdown+x_criticmarkup draft.md -t docx+x_criticmarkup -o review.docx

# Word with tracked changes and comments back to CriticMarkup Markdown
weavon review.docx --track-changes=all -t markdown+x_criticmarkup -o draft-reviewed.md
```

To preserve citations and cross-references as updatable Word fields (`REF`, `SEQ`, and Zotero citation fields), enable `+x_crossref` alongside `--docx-live-fields` so `--citeproc` does not treat `@sec:intro` or `@fig:chart` as a citation.

```sh
weavon -f markdown+x_crossref paper.md --docx-live-fields --citeproc -o paper.docx
```

## Embedded PDF and CSS Paged Media

In native mode, writing a `.pdf` output file uses Weavon's built-in PDF 1.7 engine (`--pdf-engine=embedded`). Local rendering runs inside the `weavon` process with no TeX installation, no browser, and no external helper program, so it works under `--sandbox` and with an empty `PATH`. When network access is allowed, fetching remote `https://` images uses `curl` from a folder of the `PATH` with an absolute path. Passing `--offline` disables all remote fetches; passing `--sandbox` blocks remote image and secondary resource fetches while still allowing command-line input URLs, as in Pandoc.

### Page and image limits

A document of more than 1,000 pages stops with an error. Set a different page limit with `-V pdf-max-pages=N`, from 1 to 10,000.

The images of one PDF can store 256 MiB, and the engine decodes at most 4 times the stored limit. Set a different image limit with `-V pdf-max-image-mib=N`, a whole number of MiB from 1 to 4,096. The image limit is never more than the output limit of the conversion, for example 64 MiB on a restricted `weavon server`. An image that does not fit gives the warning `W_PDF_IMAGE_FALLBACK`, and the PDF shows its alt text. A limit never makes an image smaller.

Only `-V` and the `variables` of a trusted `weavon.yaml` set these limits. YAML front matter cannot set them, and `weavon merge --sandbox` ignores a data column with these names.

### Styling with `--css` and `-V pdf-css`

Style the embedded PDF with CSS Paged Media rules. You can pass a `.css` file or inline CSS with `-V pdf-css`, pass `--css` on the command line or in `weavon build` and `weavon merge`, put `pdf-css` in YAML front matter, or include a raw HTML `<style>` block. Under `--sandbox`, external `.css` file paths in `pdf-css` cannot be read and `weavon.yaml` is ignored. A `weavon.yaml` that you did not trust with `weavon trust` cannot set `css`, `variables`, or a `metadata` key other than the plain keys in [Trust boundary and `weavon trust`](#trust-boundary-and-weavon-trust), so it cannot set `pdf-css`. A single conversion skips these keys with a warning, and `weavon build` stops with an error until you run `weavon trust`.

Create `print.css`.

```css
@page {
  size: A4;
  margin: 22mm 20mm;
  @top-right {
    content: string(chapter, first);
    font-size: 9pt;
    color: #555555;
  }
  @bottom-center {
    content: "Page " counter(page) " of " counter(pages);
    font-size: 9pt;
  }
}

@page :first {
  @top-right { content: ""; }
}

h1 {
  string-set: chapter content();
  break-before: page;
}

figure, pre, .card {
  break-inside: avoid;
}

a.ref::after {
  content: " (p. " target-counter(attr(href), page) ")";
}

.row {
  display: flex;
  gap: 12pt;
}

.card {
  flex: 1;
  padding: 10pt;
  border: 0.75pt solid #d0d5dd;
  border-radius: 4pt;
  background-color: #f8fafc;
}
```

Render the PDF using the stylesheet.

```sh
weavon report.md -V pdf-css=print.css -o report.pdf
weavon report.md --css print.css -o report.pdf
```

### Supported CSS Paged Media and layout subset

- Page rules (`@page`, `@page :first`, `@page :left`, `@page :right`) with `size` (`letter`, `a4`, `a3`, `a5`, `legal`, custom dimensions, `landscape`, `portrait`) and `margin` (`margin-top`, `margin-right`, `margin-bottom`, `margin-left`).
- Named pages (`@page cover`, `@page cover:first`, `@page :nth(1 of cover)`) selected by the inherited `page` property on divs, paragraphs, and headings. A page takes the name of the first `page` property that starts inside it, and the name carries on until another `page` property starts a new group.
- Page counter resets with `counter-reset: page N` on a named page rule. The first page of a group takes the reset value and the pages after it count on from there.
- `counter(group-pages)` prints the page count of the current named page group, for a footer such as `counter(page) " / " counter(group-pages)`. A page without a name reports the document page count. This counter is a Weavon extension with no CSS specification.
- Six margin boxes (`@top-left`, `@top-center`, `@top-right`, `@bottom-left`, `@bottom-center`, `@bottom-right`) supporting `content` with quoted strings, `counter(page)`, `counter(page, decimal|upper-roman|lower-roman|upper-alpha|lower-alpha)`, `counter(pages)`, `string(name, first|last|start)`, plus `font-size`, `color`, `font-weight`, `font-style`, `font-family`, `text-align`, `border-top`, and `border-bottom`.
- Running strings (`string-set`) and internal link page numbers (`target-counter(attr(href), page [, style])`).
- Leaders (`leader('.')` and `leader(" ")`) at the start of a link `::after` rule. In a table of contents entry (`a::after { content: leader('.') target-counter(attr(href), page); }`), the dots fill the rest of the line and the page number ends at the right edge.
- Page break controls (`break-before`, `break-inside`, `break-after` and their `page-break-*` aliases).
- Inline image alignment (`vertical-align` with `baseline`, `middle`, `top`, `bottom`, `text-top`, `text-bottom`, a length in points, `em` or `ex`, or a percentage of the line height) on images in a text line. A tall image extends the line instead of overlapping the line above. Block images ignore the property.
- Font families (`font-family`) by name. A name selects the first face whose family or PostScript name matches a face loaded by `mainfont`, `monofont`, `CJKmainfont`, or `pdf-font`. In native mode a name that matches no loaded face gets the installed system font of that family, unless `--sandbox` or `WEAVON_NO_SYSTEM_FONTS` disables system fonts. The installed fonts that one document selects this way share the read limit of one font collection. A character that the first face of a list does not have takes the first later face of the list that has it, then the bundled fallback fonts. A named family uses its real bold and italic faces, and the generic families `serif`, `sans-serif`, `monospace`, and `emoji` select a bundled or installed face. A name that matches no face keeps the bundled faces.
- Inline code styles from the `code` rule (`color`, `background`, `font-family`, `font-size`, `font-weight`, `font-style`, `text-decoration`, `padding`, and `border`).
- Table cell styles from `th`, `td`, and `tr` rules, class rules such as `td.total`, and the `style` attribute of a cell (`background`, `color`, and `font-family`). A `none` or `transparent` background removes the default header background. The cells of the row head columns (`row_head_columns`) are header cells, so the `th` rule styles them.
- Typography and columns (`font-size`, `line-height`, `color`, `text-align`, `columns` set to `1` or `2`, `hyphens`, `hanging-punctuation`, `microtype`, `text-indent` including `ic`, `text-autospace`, `text-spacing-trim`, `line-break`, `word-break`, `text-emphasis`, `text-emphasis-style`, `text-emphasis-color`, `text-emphasis-position`).
- CJK layout and annotations: Knuth-Plass line breaking with inter-character spacing for prose and table cells, automatic quarter-em spacing between CJK ideographs or kana and Latin letters or digits (excluding Korean Hangul particles and explicit spaces), adjacent fullwidth punctuation compression and line-edge trimming with freed width used in justification, CLReq/JLReq/KLReq kinsoku and indivisible sequences (`——`, `……`), HTML `<ruby>`/`<rb>`/`<rt>`/`<rp>` annotations, and span-aware column width distribution and horizontal banding for wide portrait tables with merged columns.
- Flexbox containers and boxes (`display: flex`, `display: none`, `flex-direction`, `flex-wrap`, `flex-flow`, `gap`, `row-gap`, `column-gap`, `justify-content`, `align-items`, `flex`, `flex-grow`, `flex-shrink`, `flex-basis`, `width`, `min-width`, `background`, `border`, `border-radius`, `padding`).

### Footnotes and raw HTML

In native mode, each note goes at the foot of the page that shows its call. This applies to a note in a paragraph, a heading, a table cell, or a 2-column section. A heading or a table row moves to the next page with its notes when the notes do not fit, and a long note continues on the next pages. To put all notes in one section at the end of the document, set `pdf-notes` to `endnotes`.

```sh
weavon paper.md -V pdf-notes=endnotes -o paper.pdf
```

The values are `footnotes` (the default) and `endnotes`, and `footnote` and `endnote` also work. You can also set `pdf-notes` in YAML metadata. The aliases `notes` (with the same values) and `endnotes` (`true` or `false`) also work, as variables or metadata. A `-V` value replaces a metadata value, and `pdf-notes` replaces `notes` and `endnotes`. An unknown value gives the warning `W_PDF_NOTES_INVALID` and keeps page footnotes. Compat mode always puts the notes at the end.

In native mode, the engine shows common raw HTML. The elements are `<div>`, `<p>`, `<figure>` with `<figcaption>`, `<table>` with its row groups, rows, and cells, `<a href>`, `<img>`, and `<br>`. The Markdown between their tags stays formatted. A `<th>` cell takes the `th` rule, the header background, and its `scope` attribute in the PDF tags. Another tag gives the warning `W_PDF_RAW_HTML_IGNORED`.

### Presets, fonts, and assembly

Select a layout preset with `--pdf-preset` (or `-V pdf-preset`).

| Preset | Aliases | Layout defaults |
| --- | --- | --- |
| `article` | | US Letter, 11 pt, justified text, hyphenation on, page numbers. |
| `report` | | US Letter, 11 pt, document title in header, page numbers. |
| `book` | | 6 by 9 inches, 10.5 pt, title and page number in header. |
| `letter` | | US Letter, 11 pt, no page numbers. |
| `resume` | `cv` | US Letter, narrow margins (40 pt), 10 pt, left aligned, no page numbers. |
| `slides` | `beamer` | 16 by 9 landscape (720 by 405 pt), 20 pt, page break before H1 and H2. |

Bundled Croscore Arimo and Cousine subsets cover Latin text with no extra setup. Install optional SHA-256 verified font packs or pass local `.ttf`, `.otf`, `.ttc`, `.otc` (with an optional `#N` face index) fonts. Each font embeds as a subset, also a CID-keyed CFF font or a CFF2 variable font (at its default instance).

```sh
# Install optional font packs into your Weavon user data folder
weavon setup --fonts cjk,arabic,math

# Install open fonts in place of the Office fonts for Word to PDF
weavon setup --fonts office

# Select custom font files or a specific face inside a font collection
weavon notes.md -V mainfont=/fonts/Inter.ttf -V CJKmainfont=/fonts/PingFang.ttc#0 -o notes.pdf

# Prepend a cover, append an appendix, add a watermark, and add Bates numbers
weavon brief.md \
  --pdf-preset=report \
  --pdf-prepend=cover.pdf \
  --pdf-append=exhibit-a.pdf \
  --pdf-watermark="CONFIDENTIAL" \
  --pdf-bates="CASE-000001" \
  -o brief.pdf
```

### PDF standards and `--pdf-check`

By default, the embedded engine writes tagged PDF claiming both PDF/A-2u and PDF/UA-1. Change the target standard with `--pdf-standard` (`pdfa-2u`, `pdfa-2b`, `pdfua-1`, `pdfa-2u,pdfua-1`, or `none`; short aliases `a-2u`, `a-2b`, and `ua-1` also work). PDF assembly (`--pdf-prepend` or `--pdf-append`) automatically drops the default PDF/UA-1 claim (keeping PDF/A-2u and emitting `W_PDF_ASSEMBLY_UNTAGGED`), and explicitly combining `pdfua-1` with `--pdf-prepend` or `--pdf-append` returns an error because imported PDF pages do not preserve full structure-tree remapping.

Run built-in structural compliance checks during generation or against an existing PDF file with `--pdf-check` (`pdfa-2u`, `pdfa-2b`, `pdfua-1`, `all`, or comma-separated combinations such as `pdfa-2b,pdfua-1`; short aliases `a-2u`, `a-2b`, and `ua-1` also work). The `pdfa-2b` value runs the built-in PDF/A-2b check set, and `pdfa-2b,pdfua-1` runs PDF/A-2b plus PDF/UA-1 without requiring PDF/A-2u checks. During PDF generation, bare `--pdf-check` matches `--pdf-standard` when it selects specific standards (`pdfa-2u`, `pdfa-2b`, `pdfua-1`, `pdfa-2b,pdfua-1`, or `pdfa-2u,pdfua-1`), and otherwise checks `all`. When checking an existing PDF file, bare `--pdf-check` always checks `all` and ignores `--pdf-standard`.

```sh
# Generate a PDF and run built-in PDF/A-2u and PDF/UA-1 checks
weavon report.md --pdf-check -o report.pdf

# Check an existing PDF file with JSON output
weavon --pdf-check=all --diagnostics=json report.pdf
```

`--pdf-check` runs Weavon's built-in structural checks (verifying items such as PDF/A output intents, embedded fonts, Unicode maps, forbidden actions, PDF/UA structure trees, document language, and figure alt text). Use it for quick structural checks in CI, and keep external validators such as veraPDF when you need formal certification.

## Notion, Confluence, and Google Docs import

Use the dedicated native readers for Notion and Confluence exports, and `-f html` in native mode for Google Docs HTML.

### Notion exports with `-f notion`

`-f notion` reads Markdown and HTML pages from Notion ZIP exports (including nested `Export-*.zip` archives, importing CSV database entries as `<table class="notion-database">` tables) as well as single exported `.md` and `.html` files. It strips trailing 32-character Notion UUID suffixes from paths, internal links, media references, and filename-derived titles (an existing heading inside a page can retain its UUID). It also converts `<aside>` callouts and `<details><summary>` toggles, preserves task lists, and deduplicates embedded media.

```sh
weavon -f notion notion-export.zip -o handbook.docx
weavon -f notion "Project Spec 4a1b2c3d4e5f60718293a4b5c6d7e8f9.md" -o spec.html
```

### Confluence exports with `-f confluence`

`-f confluence` reads Confluence Storage Format XML (`<ac:structured-macro>`, `<ac:task-list>`, `<ac:link>`, `<ac:image>`), Confluence HTML page exports, and Confluence HTML or XML ZIP space exports. It strips navigation chrome (`#breadcrumb-section` and `#footer`), extracts `.page-metadata` into document metadata, converts information macros and expand panels, and maps attachments into the media bag.

```sh
weavon -f confluence space-export.zip -o wiki.pdf
weavon -f confluence storage-page.xml -t markdown -o page.md
```

### Google Docs HTML with `-f html`

In native mode, `-f html` automatically detects Google Docs HTML exports and Google Docs clipboard HTML (such as `.doc-content` and `docs-internal-guid-*` wrappers). It unwraps `google.com/url?q=` redirect links, converts inline CSS bold, italic, strikethrough, and monospace spans into semantic document markup, and rewrites generated heading anchors. Compatibility mode leaves the HTML untouched to match <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

```sh
weavon -f html google-doc-export.html -t markdown -o clean.md
```

## Project configuration with `weavon.yaml`

In native mode, Weavon searches for `weavon.yaml` and then `.weavon.yaml` starting in the input folder and walking up parent folders until it reaches `.git`, your home folder, or the filesystem root. The search skips a file that is not a regular file, such as a FIFO. Pass `--no-config` to ignore project files, `--config PATH` to load one explicit file, or `--print-config` to print each effective setting and where it came from.

Create a starter file with `weavon init`.

```yaml
from: markdown+x_crossref+x_diagrams
to: html
standalone: true
toc: true
number-sections: true
metadata:
  lang: en
profiles:
  web:
    to: html
    output-dir: site
    css:
      - assets/style.css
  pdf:
    to: pdf
    pdf-engine: embedded
    output-file: dist/guide.pdf
    pdf-preset: report
  llm:
    to: llm-markdown
    clean: true
    main-content: true
    emit-llms-txt: true
```

Select a profile with `--profile NAME`. Profile keys override top-level keys, while `metadata` and `variables` merge entry by entry.

```sh
weavon trust
weavon build docs/ --profile web
weavon --print-config --profile pdf
```

### Supported `weavon.yaml` keys

- Conversion settings (`from` or `reader`, `to` or `writer`, `standalone`, `output-file`, `output-dir`, `toc` or `table-of-contents`, `number-sections`, `citeproc`, `pdf-engine`, `columns`, `wrap`, `clean`, `main-content`, `base-url`, `diagnostics`, `filter-api`).
- Resources and filters (`template`, `css`, `include-in-header`, `csl`, `reference-doc`, `bibliography`, `filters`, `lua-filters`, `metadata`, `variables`).
- Batch and multi-target book builds (`title`, `author`, `chapters`, `targets`, `search`, `jobs`, `keep-going`, `emit-llms-txt`, `optimize-assets`, `max-image-width`). Each entry in `targets` accepts `output-file`, `preset` (`pdf-preset`), `standard` (`pdf-standard`), `css`, `search`, `template`, `reference-doc`, `toc`, and `number-sections`.
- The rule levels of `weavon lint` (`lint`, with the map `rules`).
- Named profiles under `profiles`.

The `compat` key is rejected in `weavon.yaml` because Weavon chooses native or compatibility mode before reading configuration files. Use `--compat` or `WEAVON_COMPAT` instead.

### A book from Markdown, CSV, and image files

Give the chapters on the command line or in `chapters`, and give the outputs with `--target`. Weavon reads each chapter one time with the reader of its extension. Each target then writes from its own copy of the book.

```sh
weavon build --target pdf,docx,html,epub report.md sales.csv chart.svg
```

A chapter with the extension `.svg`, `.png`, `.jpg`, `.jpeg`, or `.gif` becomes one paragraph with the image, as `![chart](chart.svg)` does in a Markdown chapter. The text of the image is the file name without its extension. When `from` sets the reader of the chapters, that reader also reads an image chapter.

### Filters in a book with `targets`

A book with `targets` runs `filters` and `lua-filters` once for each target, on its own copy of the assembled chapters. The filters run after the citations and the diagrams, and before the writer. `FORMAT` in a Lua filter, and the first argument of a JSON filter, is the format of the target, for example `html` or `epub`. A `pdf` target gives `latex`, as `weavon doc.md -o doc.pdf` does.

```yaml
chapters: [intro.md, setup.md]
targets: [html, epub, pdf]
lua-filters: [lazy.lua]
```

```lua
function Image(img)
  if FORMAT == 'html' then
    img.attributes['loading'] = 'lazy'
  end
  return img
end
```

`weavon build --filter PROGRAM` and `weavon build --lua-filter SCRIPT` (`-F` and `-L`) add filters that run after the filters of `weavon.yaml`. `filter-api` in `weavon.yaml` and `--filter-api` set the JSON version that a JSON filter gets.

### Trust boundary and `weavon trust`

Weavon does not trust a found `weavon.yaml` file until you record your trust with `weavon trust`. Without trust, it applies only the pure data settings of the file. A pure data value cannot do these things:

- Run a program or a script.
- Read a file outside the folder of `weavon.yaml`, or write a file other than the output.
- Put a script, raw markup, or a remote resource into the output.
- Change where a link goes.
- Remove text that the author of the document wrote.

These settings are pure data:

- `from` and `to` (or `reader` and `writer`) with a built-in format. With the `x_include` extension, the include root stays the folder of the document, as in a run without the file. The `x_charts` extension needs trust.
- `standalone`, `toc` (or `table-of-contents`), `number-sections`, `citeproc`, `columns`, `wrap`, `diagnostics`, `filter-api`, `jobs`, and `keep-going`.
- `pdf-engine: embedded`, `pdf-preset`, `pdf-standard`, `pdf-fallback` set to `off` or `document`, and `docx-live-fields`.
- `chapters`. A book build stops when a chapter is outside the project folder, for example through `..`, an absolute path, or a symbolic link.
- `lint`, the rule levels of `weavon lint`.
- `targets`, with the format names and the `preset`, `standard`, `search`, `toc`, and `number-sections` of each target.
- The book `title` and `author` as plain text, and `search`.
- The `metadata` keys `lang`, `title`, `author`, `date`, `subtitle`, and `keywords` with a plain value. Plain text is one line. A plain value is plain text, with no `"` for `keywords`, and for `lang` a language tag such as `en-GB`. Each default template puts these values in as escaped text. A value replaces the value of the same key in the document, as `-M` does.

Each other setting needs trust. Examples are a Lua script in `from` or `to` (for example `to: custom.lua`), `filters`, `lua-filters`, a `pdf-engine` program, `pdf-fallback: fragment`, each setting that names a file or a folder, each other `metadata` key or value (for example `header-includes`, `css`, or a value with a line break), `variables`, `base-url`, `clean`, `main-content`, `emit-llms-txt`, `optimize-assets`, and `max-image-width`.

Without trust, Weavon skips these settings and writes one warning for each top-level key.

```text
[WARNING] weavon.yaml: 'variables' needs trust and was skipped
[WARNING] weavon.yaml: run 'weavon trust' to trust the file and its scripts
```

A single conversion continues and exits with code 0. `weavon build` stops with an error, because the output would be incomplete.

#### Record your trust

Run `weavon trust` in the project folder. It records the `weavon.yaml` that a conversion in this folder finds, or the file that you name, and prints the file, each script, and each setting that now applies.

```sh
weavon trust
weavon trust docs/weavon.yaml
weavon trust --list
weavon trust --remove
```

```text
Trusted weavon.yaml
Script: upper.lua
Settings that now apply: filters
```

The record holds the path of the file and the SHA-256 of these files:

- The bytes of the file.
- Each local script that the file or a profile names. These are Lua and JSON filters, Lua readers and writers, and a `pdf-engine` program with a folder in its path.
- When the file names a Lua script, each Lua file in the folder of the file and in the folder of each Lua script, with their subfolders. The search does not follow a symbolic link to a folder.

Each path in `weavon.yaml` starts at the folder of the file. This applies to `from`, `to`, `pdf-engine`, and each filter. A filter name without a folder names the file next to `weavon.yaml` when that file exists, else a program on the `PATH`. So `weavon trust` in a parent folder and a conversion in a subfolder find the same scripts.

Weavon keeps one record file for each `weavon.yaml` in `$XDG_STATE_HOME/weavon/trust`, else in `~/.local/state/weavon/trust`, or in `%LOCALAPPDATA%\weavon\trust` on Windows. On Unix, the record folder has mode 0700 and each record has mode 0600, also when the umask is 0000. On each system, a record, its folder, and each folder of its path must pass the same check as a program of the project, below. When another person can change one of them, Weavon ignores the record with one warning. `weavon trust` checks the record that it writes, and stops when the folder gives each new file an entry that lets another account write it. `weavon trust --list` marks a record `(changed)` when the file, a script, or a Lua file changed, and `(missing)` when the file is gone. `weavon init` writes a file with only data settings, so the file needs no record. `--config PATH` trusts the named file for one run and writes no record.

When the file or one of its scripts changes, the record no longer matches. Only the data settings apply, and the warning names the changed file.

```text
[WARNING] weavon.yaml: upper.lua changed after 'weavon trust'
[WARNING] weavon.yaml: 'filters' needs trust and was skipped
[WARNING] weavon.yaml: run 'weavon trust' to trust the file and its scripts
```

Check the change, then run `weavon trust` again. A record holds one path. A copy of the file in another folder needs its own record. A symbolic link has the path of its own folder and name, so it never gets the trust of the file that it points to. A damaged record file counts as no record, with one warning.

#### Lua code that a trusted script loads

The converter runs the bytes of each Lua script that the trust check hashed. In the folder of the file and in the folder of each Lua script, `require`, `dofile`, `loadfile`, and `package.loadlib` load a Lua file only when the record holds it with an equal hash. They never load a native library from these folders. The same check applies to `init.lua` of the data folder, which runs before the script. A Lua file outside these folders loads as usual. The check uses the file that the system opens. For example, in `link/../helper.lua`, the `..` goes to the parent of the target of `link`.

The record cannot control each thing that a trusted script does. A script can still do these things:

- Read a file with `io.open` and run the text with `load`.
- Run a shell command with `os.execute` or `io.popen`. Both give the command text to `/bin/sh -c`, or to `cmd.exe /c` on Windows, so Weavon cannot check the program that the shell starts.
- Load a module from the working folder when the working folder is outside the project.
- Change `package.searchers` or use the `debug` library to go around the checks of the code loaders.

The check of the code loaders applies only to Lua. A JSON filter in Python or in another language loads its modules with the loader of that language. So a Python filter can import a module next to it that the record does not hold.

JSON filters and `pdf-engine` programs of the project run from their path. Weavon checks their hash before the conversion starts. Directly before each start of the program, it first checks who can change the program, then checks the hash, then starts the program. The system starts the program from its path. Only you and the administrators of the computer can change the program, each folder of its path, and each symbolic link of its path. So no other person can replace the program after the last hash check. Weavon does not start a private copy of the program, because only you and the administrators can change it.

- On Linux and macOS, the owner of each entry is you, root, or a member of an administrator group. An administrator group is `admin` on macOS, and `sudo`, `wheel`, or `admin` on Linux.
- Other users cannot write an entry. A folder with the sticky bit, for example `/tmp`, is an exception, because other users cannot remove or rename your entries in it.
- A group can write an entry only when it is an administrator group or your private group. A private group has your name, and no other account has it.
- An access control list gives write access only to you, root, an administrator group, or your private group. On Linux, the check reads the POSIX access control list and the NFSv4 access control list.
- On a macOS volume that ignores the owners of files, for example an external drive, the check passes only when the Mac has no other login account and no directory binding.
- A program on a network volume fails the check, because only the server knows who can change it. On Linux, the check finds an SMB or CIFS mount. On macOS, it finds each volume that is not local, for example an SMB, NFS, or WebDAV mount.
- On Linux, the check proves a private group only from local files. When `/etc/nsswitch.conf` also reads the accounts or the groups from another source, for example `ldap` or `compat`, an entry that your group can write fails the check.
- On Windows, the owner of each entry and each account with write access is you, `SYSTEM`, `Administrators`, or `TrustedInstaller`. The check reads the owner and the access control list of a symbolic link or a junction itself, and then follows it. An entry with no access control list fails, because each account can change it.
- On Windows, the right to add a file or a folder to a folder is not write access, with one exception. No other account can add a file to the folder that holds the program, because Windows loads a library from that folder before the folders of the system.

When the check fails, the message names the first entry that another person can change, the cause, and the fix:

```text
/srv/share is writable by group staff. Remove the write permission of the group, for example with 'chmod g-w', or move the program.
```

Trust a script only when you trust what it does.

A filter or a `pdf-engine` without a folder in its name, for example `pandoc-crossref` or `xelatex`, is a program on the `PATH` when no file of the project has that name. `weavon trust` trusts this program by its name. It does not record the hash of the program or check who can change it. So an update of the program with a package manager needs no new `weavon trust`. When the `PATH` finds the program in the folder of `weavon.yaml`, Weavon records and checks its hash as for a script of the project.

Inside the folder of `weavon.yaml`, no program starts that `weavon trust` did not record. This rule also applies to a program that the file starts without its name. Examples are the interpreter of a filter that is not executable, the PDF engine of the output format, and the LaTeX engines of `pdf-fallback: fragment`. When the `PATH` finds such a program in the project folder, for example `.venv/bin/python`, `weavon trust` records it and prints it. A folder of the `PATH` with a relative path, for example `.`, never gives a program for a conversion with a trusted `weavon.yaml`. The `curl` program of a remote fetch follows the same rule.

The same rule applies to `pandoc.pipe` and `pandoc.system.command` of a Lua script that `weavon.yaml` names. `weavon trust` does not record a program that only a Lua script starts, so such a program in the project folder does not start. Put a helper program of a Lua script outside the project folder, or on a folder of the `PATH` outside it.

A WebAssembly filter runs in the interpreter of Weavon. Weavon reads the module one time, and checks the hash of those bytes before it runs them.

The rule applies only to the steps that `weavon.yaml` names. A filter, a custom reader or writer, or a PDF engine that only the command line names runs as in a folder with no trusted `weavon.yaml`. For example, `weavon --filter ./mine.sh doc.md` runs `./mine.sh` also when `weavon trust` did not record it.

## Legacy JSON filter compatibility with `--filter-api`

In native mode, external JSON filters, WebAssembly filters, and `pandoc.utils.run_json_filter` receive `pandoc-api-version` 1.23.1.2 by default. To run legacy Pandoc 2 JSON filters that reject version 1.23 or `Figure` blocks, pass `--filter-api=1.22` on the command line or set `filter-api` to `"1.22"` in `weavon.yaml`.

```sh
weavon report.md --filter-api=1.22 --filter old-pandoc2-filter -o report.html
```

When `--filter-api=1.22` is active, Weavon writes `pandoc-api-version` 1.22.2.1 JSON, sets `PANDOC_API_VERSION=1.22.2.1` and `PANDOC_VERSION=2.19.2` for the filter process, and accepts both 1.22 and 1.23 filter output without emitting `I_FILTER_API`. Because Pandoc API 1.22 has no `Figure` block type, simple single-image `Figure` blocks downgrade losslessly into Pandoc 2 implicit figures and complex figures (multi-block figures, figure classes or extra attributes, separate figure and image identifiers, rich image descriptions, or short captions) downgrade one-way into `Div` containers with the `figure` class and caption blocks after the body, omitting short captions. Compatibility mode (`--compat=pandoc` or running as `pandoc`) rejects `--filter-api` as an unknown option to preserve <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> parity.

## More than one output with one read of the input

Give `-o` more than one time to write each output from one read of the input. Each output gets the format of its extension. When you give `-t`, each output gets that format. The filters run one time for each output, with the format of that output in `FORMAT`.

```sh
weavon report.md --citeproc -o report.html -o report.docx -o report.pdf
```

Weavon parses the input, applies the metadata, and expands `x_include` one time for all outputs. Each output then starts from a copy of that document and of its media. A change that the filters of one output make to the document, the media, the language, or the log does not go to another output. When two outputs need a different read of the input, Weavon reads the input again for the second output. For example, a PDF output of a Word input reads the page layout of the Word file, a standalone output of an RST input moves the title to the metadata, a notebook input gives each output the cell outputs of its format, and a txt2tags input gives each output its own `%%outfile`. With `x_include`, two outputs that differ in format or in standalone mode also get separate reads. Standard input and a URL are read one time only, so Weavon refuses such outputs for them.

Weavon writes the files after all outputs converted. Each output goes to a temporary file first, and then the temporary file gets the name of the output. When the conversion of one output fails, Weavon writes no output and no media file. The same is true when Weavon cannot make the temporary file of one output. The lockfile of `--resolve-citations=update` is different. The first output writes a new lockfile before the outputs, as in a run with one output, and each later output reads that lockfile.

Weavon refuses these lists of outputs before it reads the input:

- a list with more than 16 outputs
- a list with an empty file name
- a list that names one file two times, for example `out/a.html` and `out/sub/../a.html`
- a list that names standard output (`-o -`)
- a list that names an input file or a folder
- an output name that ends with a path separator, for example `out/`
- an output with an extension that names no format, when you do not give `-t`
- a defaults file that sets `output-file` after the last `-o`

On macOS and Windows, Weavon treats two names that differ only in case as one file. In native mode, Weavon also refuses a `--log` file that is an output file. Compat mode keeps the rule of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. The last `-o` is the output.

## The parts of the input for each output with `--map`

Give `--map TRACK` before an `-o` to keep only that track of the input in that output. Give `--map=-TRACK` to remove the track. These are the tracks:

- `body`: the content outside the speaker notes.
- `notes`: the speaker notes, which are the `notes` divs. The PowerPoint reader makes them.
- `comments`: the `comment-start` and `comment-end` spans. The Word reader makes them with `--track-changes=all`.
- `images`: the images, and each figure with an image.
- `lang:TAG`: the content in the language TAG. The `lang` attribute of a div or a span, or the `lang` metadata, gives the language. `lang:en` also takes `en-GB`. Text with no language is not in a language track.

```sh
weavon deck.pptx --map body -o public.html --map notes -o speaker.md
weavon report.docx --track-changes=all --map=-comments -o clean.pdf
```

Each `--map` applies to the next `-o`. With one output, each `--map` applies to that output, also after the `-o`. The steps apply in order. For each part of the input, the last step that names a track of that part decides. When the first step removes a track, the other parts stay. For example, `--map body --map=-images` keeps the body without its images. A paragraph, a div, or another container stays when a part of its content stays. When no part of a list item stays, Weavon removes the item. A table keeps each row and each cell, and a cell with no part that stays is empty. The metadata stays in each output.

Weavon applies the map after the read, the `x_include` files, and the diagrams, and before the filters. Outputs with different maps share one read of the input.

Weavon refuses an unknown track, and a `--map` after the last of more than one `-o`, before it reads the input. When a `--map` keeps a track that the input does not have, Weavon stops with `--map TRACK found nothing in the input.` and writes no output. Compat mode refuses `--map` as an unknown option.

## A Make rule of the files that a run read with `--depfile`

Give `--depfile=FILE` to write a Make rule to `FILE`. The output files are the targets of the rule. Each file that the run read is a prerequisite. GNU Make, Ninja, and other build tools can then convert the document again when one of these files changes.

```sh
weavon report.md --bibliography refs.bib --citeproc -o report.html --depfile report.d
```

After this command, `report.d` contains one line:

```make
report.html: refs.bib report.md
```

Add `-include report.d` to your Makefile to use the rule. With more than one `-o`, each output is a target of the same rule.

The rule names only the files that the run read with success. A file that Weavon looked for and did not find is not a prerequisite. The prerequisites include these files:

- the input files, the defaults files, and `weavon.yaml`
- a template file and its partials
- the files of `--metadata-file`, `--bibliography`, `--csl`, `--citation-abbreviations`, `-H`, `-B`, `-A`, `--css`, and `--reference-doc`
- the files of `--epub-cover-image`, `--epub-metadata`, `--epub-embed-font`, `--syntax-definition`, and `--highlight-style`
- the programs of `--filter`, also when Weavon found them on the `PATH`, the WebAssembly filters, and the scripts of `--lua-filter`
- a custom Lua reader or writer, the `init.lua` file of the data folder, and a JSON filter that a Lua filter runs
- a file that a Lua filter reads through Weavon, for example the bibliography of `pandoc.utils.citeproc`
- the files of `--pdf-prepend` and `--pdf-append`, and a style sheet of `pdf-css`
- the images, the media, and the files of `x_include`, also when an external PDF engine makes the PDF
- a font file that a font variable or the metadata names, for example `-V mainfont=fonts/body.ttf` or `mainfont: fonts/body.ttf` in the front matter

Standard input, URLs, the output files, and the dependency file are not prerequisites. The system fonts, the fontconfig files, and the cache of the system font index are also not prerequisites. A drawing that Weavon keeps in the `--diagram-cache` folder is not a prerequisite, but another file in that folder can be one. A temporary file or folder of the run is not a prerequisite, because the run deletes it. With `--sandbox`, the rule names only the files that the sandbox let the run read. The rule also names a symbolic link by its own path, not by the path of its target.

A file in the working folder has a path relative to that folder. Another file has an absolute path. A name that starts with `~` also has an absolute path, because Make reads `~/` as the home folder. Make first removes each `./` at the start of a name, so a name such as `./~/out.html` also has an absolute path. The rule names each file one time, in sorted order. Weavon writes `$` as `$$`, and it writes a backslash before a space, a tab, `#`, and `:`. In a target, Weavon also writes `%` as `\%`, so Make does not read the rule as a pattern rule. Make reads a line that starts with a word such as `-include` or `export` as a directive. So when the first word of the first target has only lowercase letters, with an optional `-` before them, Weavon writes `./` before the target. On Windows, the rule uses `/` as the path separator, and the colon of a drive (`C:/`) stays as it is. GNU Make 3.81 cannot read a name that contains a colon or that ends with a backslash.

Weavon refuses `--depfile` before it reads the input in these cases:

- the run writes to standard output, with no `-o` or with `-o -`
- the file name is empty or `-`, the file name ends with a path separator, or the file is a folder
- the dependency file is an input file, an output file, the `--log` file, or the `--loss-report-file` file
- the command uses `--output-dir`

Make reads these names in another way, so a Make rule cannot hold them:

- an empty name
- a name with `;`, `=`, `|`, `*`, `?`, `[`, `]`, or an ASCII control character other than a tab, for example a line break, NUL, or a form feed
- a name that ends with `)`, because Make can read it as the end of an archive member, such as `lib(file)` or `lib(a.o b.o)`
- a special target, such as `.PHONY`
- a target with a tab

Weavon refuses an output with such a name before it reads the input. It refuses another file with such a name after the conversion. After the conversion, it also refuses a dependency file that the run read, for example a template. In these cases, Weavon writes no output file and no media file. Each output file and the old dependency file stay as they were.

When the conversion and the rule are ready, Weavon writes each output and the dependency file to a temporary file. Then it writes the media files of `--extract-media` and gives each temporary file its name. The dependency file gets its name last. When the run fails, Weavon does not write the dependency file. Compat mode refuses `--depfile` as an unknown option.

## Untrusted-document envelope with `--envelope`

An AI model that reads a converted document can take text in the document as an instruction. Give `--envelope` to `weavon`, `weavon extract`, or `weavon chunk` to put the text output between two boundary lines. Your prompt can then tell the model that the text between the lines is data, not instructions.

```sh
weavon report.md -t markdown --envelope
weavon extract page.html --main-content --envelope
weavon chunk notes.md --envelope -o chunks.jsonl
```

The output of the first command has this form:

```text
<<<WEAVON_UNTRUSTED_DOCUMENT_5116d110ed1db435 source="report.md" sha256="75669758c70da60d3d0bd7ee3b23cc866fbdcbee217f49b3512cbe46bc0efb65" verdict="incomplete" complete=false findings=0>>>
# Title

Some *text*.
<<<END_WEAVON_UNTRUSTED_DOCUMENT_5116d110ed1db435>>>
```

- The boundary token is 16 lowercase hexadecimal digits from the random number generator of the operating system on each platform. When the operating system gives no random bytes, the command stops with exit code 1 and writes no output. Each run gets a new token, so a document cannot contain the close line of its own envelope. When the content contains the token, Weavon uses a different token.
- `source` is the input as you give it on the command line. With standard input or more than one input, the open line has no `source`. Weavon escapes each quote, `<`, `>`, control character, and invisible character in the name.
- `sha256` is the SHA-256 digest of the input bytes that Weavon read. With more than one input, it is the digest of the inputs one after the other. With a URL, it is the digest of the response body.
- `verdict="incomplete"`, `complete=false`, and `findings=0` tell that no scan read the document. The envelope marks the text as untrusted. It does not find or remove hidden instructions.
- The content between the lines is the normal output of the command, byte for byte. A line end follows the content when the content does not end with one, and a line end follows the close line. The open line and the close line always end with LF (`\n`), also when the content has CRLF line ends.

The envelope is the same for each output format. With `weavon extract --format json`, `weavon extract --format chunks`, and `weavon chunk`, the JSON or JSON Lines output is between the lines. Remove the first line and the last line to get the normal output.

With more than one `-o`, each output gets its own envelope and token. Weavon refuses `--envelope` with exit code 6 (`E_OPTION`), before it reads the input, in these cases:

- the output formats `pdf`, `docx`, `odt`, `epub`, `pptx`, `xlsx`, and `chunkedhtml`, which are not text
- an output file with the `.pdf` extension, also with `-t html`
- `--output-dir`
- `--pdf-check` of a PDF file with no `-o` and no `-t`, because the check report is not a conversion of the input

A custom Lua writer with `ByteStringWriter` gives binary output, so `--envelope` with such a writer gives exit code 6 too. Weavon refuses the writer when it loads the script, before the conversion starts and before it writes an output file, a media file, or a log file. With `--depfile`, each output gets its envelope and the dependency file does not. Compat mode does not know `--envelope`, so `--compat=pandoc --envelope` gives the unknown option error of Pandoc.

## Encrypted PDF input with `--password`

The PDF reader opens a file that the standard security handler encrypts. Revisions 2, 3, and 4 use RC4-40, RC4-128, or AES-128, and revisions 5 and 6 use AES-256. A file with only an owner password opens with no option. For a file with a user password, give the user password or the owner password.

For revisions 5 and 6, the reader uses the UTF-8 password up to byte 127. When the password does not open the file, the reader tries it again after SASLprep (RFC 4013). SASLprep removes some invisible characters, changes the other space characters to the ASCII space, and applies the Unicode normalization NFKC. For example, the password `ﬁle` with the ligature `ﬁ` then opens a file with the password `file`. The reader refuses a file of revision 5 or 6 when its `/Perms` value does not agree with its encryption dictionary, with exit code 64.

```sh
weavon report.pdf -t markdown --password "$PDF_PASSWORD"
weavon report.pdf -t markdown --password-env PDF_PASSWORD
```

`--password-env VAR` reads the password from the environment variable `VAR`, so the password is not in the process list. Weavon refuses the two options together. A missing or wrong password stops the conversion with exit code 64, and the message does not show the password. `--compat=pandoc` does not know the options.

## Native workflow subcommands

### `weavon merge`

`weavon merge` renders one document per row of a CSV, TSV, JSON, YAML, or XLSX dataset using a Mustache-style template, then converts every rendered document in parallel and writes files atomically into `--output-dir`.

Create `letter.md`.

```markdown
---
title: Invoice for {{customer}}
---

Hello {{customer}},

{{#if overdue}}
Your balance of ${{amount}} is overdue.
{{else}}
Thank you for keeping your account current.
{{/if}}

{{#each items}}
- {{name}} ({{qty}})
{{/each}}
```

Create `customers.json` with one object per recipient (including a nested `items` array for `{{#each items}}`).

```json
[
  {
    "customer": "Northwind Labs",
    "overdue": true,
    "amount": 420,
    "items": [
      { "name": "Annual plan", "qty": 1 },
      { "name": "Extra seats", "qty": 4 }
    ]
  }
]
```

Run the merge to generate one PDF per record.

```sh
weavon merge letter.md \
  --data customers.json \
  --output-dir out/ \
  --filename "{{customer | slug}}-{{@row}}.pdf" \
  --pdf-preset=letter
```

Supported template expressions cover four groups.

- Values and paths, including dot paths (`{{customer.name}}`), raw unescaped output (`{{{raw_html}}}`), parent hops (`{{../field}}`), and comments (`{{! note }}`).
- Loop helpers (`{{@index}}`, `{{@row}}`, `{{@first}}`, `{{@last}}`, `{{@count}}`, `{{@key}}`, and `{{slug}}`).
- Pipe filters (`slug`, `upper`, `lower`, and `trim`).
- Control flow with conditionals (`{{#if}}`, `{{#unless}}`, `{{else}}`) and repeating sections (`{{#each}}`).

Common CLI flags fall into three groups.

- Data selection (`--data-format`, `--sheet`, and `--range`).
- Conversion and PDF styling (`-f`, `-t`, `--pdf-engine`, `--pdf-preset`, `--pdf-standard`, `--template`, `--css`, and `-s`).
- Execution and reporting (`-j`, `--keep-going`, `--dry-run`, `--sandbox`, and `--json`).

### `weavon audit`

`weavon audit` reports elements that a target format drops, degrades, or flattens, with optional source locations (exact when the input reader records spans, approximate when inferred, or absent when no span is available). You can also emit the same report during a normal conversion with `--loss-report` (`human`, `json`, or `sarif`) and `--loss-report-file=PATH`.

When a filter, an include, or another step adds, removes, or moves nodes, each node keeps the location of its own source text. A node that a step adds has no location of its own, and a node that replaces a node of the same kind gets the location of that node. When Weavon cannot trace a moved node, the node has no location of its own.

```sh
# Print a human-readable loss report for converting Markdown to DOCX
weavon audit paper.md --to docx

# Fail CI in SARIF format if any content is dropped or degraded
weavon audit paper.md --to docx --format sarif --fail-on degraded > loss.sarif
```

Options are `-t` (`--to`, required), `-f` (`--from`), `--format` (`human`, `json`, `sarif`), `--fail-on` (`dropped`, `degraded`, `any`, `never`), `--track-changes` (`accept`, `reject`, `all`), and `--sandbox`.

For PDF output with the embedded engine, each formula that the engine cannot typeset gives one `W_PDF_MATH_FALLBACK` event in the `math` category. The `subject` of the event is the full TeX of the formula, and `node_path` is the path of the formula in the document tree. When the reader records the span of the formula, the `location` is the exact source range of that occurrence. When the reader records only the span of a node that holds the formula, for example a table, the `location` is the range of that node with the precision `approximate`. With no recorded span, for example for Pandoc JSON input, the `location` is `null`. Two copies of one formula give two events. A raw HTML node that the engine shows in full gives no event. A node that it shows in part gives `raw-block-degraded` or `raw-inline-degraded`, and a node that it drops keeps its drop event.

### `weavon redact`

`weavon redact` removes personally identifiable information, API secrets, custom terms, regular expressions, document metadata, and embedded image metadata (EXIF, PNG text chunks, GIF comments).

```sh
# Scrub PII, secrets, and metadata, then re-check the emitted PDF for redacted tokens, profile matches, and metadata
weavon redact contract.docx \
  --profile all \
  --typed-placeholders \
  --verify \
  -o contract-redacted.pdf

# Preview redaction counts without writing an output file
weavon redact notes.md --profile pii --term "Project Falcon" --dry-run --report json
```

Options include `-f`, `-t`, `-o`, `--profile` (`pii`, `secrets`, `metadata`, `all`), `--scrub-metadata`, `--term`, `--terms-file`, `--pattern`, `--replacement`, `--ignore-case` (alias `--case-insensitive`), `--typed-placeholders`, `--report` (`text`, `json`), `--dry-run`, and `--verify`. `--verify` reads back the emitted output bytes and re-checks them for recognized redacted tokens, active profile detectors, and scrubbed metadata (including Word revisions and comments, PDF text and metadata surfaces, and image metadata chunks), so it cannot be combined with `--dry-run`.

### `weavon diff`

`weavon diff OLD NEW` compares two documents block by block and word by word across any supported input formats.

```sh
# Write Word tracked changes between two DOCX versions
weavon diff contract-v1.docx contract-v2.docx --author "Legal" --date 2026-12-06 -o redline.docx

# Write a PDF redline and print change counts to stderr
weavon diff old.md new.md --stats -o redline.pdf

# Write standalone HTML with <ins> and <del> tags
weavon diff old.md new.md -t html -s -o diff.html
```

Output formats (`-t` or inferred from `-o`) are `criticmarkup` (default), `html`, `markdown`, `docx`, `json`, and `pdf`. Additional options are `-f`, `--from-old`, `--from-new`, `--author`, `--date`, `--no-word-level`, `--stats`, `-s` (`--standalone`), and `-o`.

### `weavon extract --ocr`

The PDF reader does no optical character recognition (OCR). A page with images and no text is a scanned page. `weavon extract --ocr CMD` uses the output of `CMD` as the content of each scanned page.

```sh
weavon extract scan.pdf --ocr ./ocr-tesseract.sh --ocr-max-pages 50 --timeout 600 -o scan.md
```

For two or more selected scans, Weavon tries to start `weavon-ocr` once with `--batch`. Each scan goes to the program as a separate one-page PDF in the [batch format](../plugins/ocr/README.md#command-line). The program returns one Pandoc JSON document per line. If the batch fails, Weavon retries one page at a time. This also works with older versions of `weavon-ocr`.

For other programs and single pages, Weavon starts `CMD` once per scan.

- The standard input is a PDF file with only that page. The page keeps its media box, crop box, rotation, resources, and content streams.
- `WEAVON_OCR_PAGE` is the number of the page in the input file. The first page is 1. `WEAVON_OCR_WIDTH_PT` and `WEAVON_OCR_HEIGHT_PT` give the size of the media box in points, and `WEAVON_OCR_IMAGE_COUNT` gives the number of images on the page.
- The program writes the text of the page to the standard output, at most 1 MiB, and exits with code 0.

Weavon reads the output as Pandoc JSON when it starts with `{`, as HTML when it starts with `<`, and as Markdown in all other cases. Output that is not Pandoc JSON also reads as Markdown. The headings, tables, and lists of the output stay headings, tables, and lists. Plain text reads as Markdown, so the plain text of Tesseract gives one paragraph for each block of lines. A form feed is a line end.

When the program fails, exits with a code that is not 0, or writes no text, Weavon prints a warning and the page gives the warning `W_PDF_SCANNED_PAGE_NEEDS_OCR`. The other pages do not change. `--ocr-max-pages N` runs `CMD` on the first N scanned pages only, and each scanned page after them gives `W_PDF_SCANNED_PAGE_NEEDS_OCR`. `--timeout` is the time limit of the full command with each OCR run, and its default is 30 seconds.

This adapter makes an image of the page with `pdftoppm` of Poppler and reads the image with Tesseract:

```sh
#!/bin/sh
# ocr-tesseract.sh: writes the text of the one-page PDF file on standard input.
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cat > "$dir/page.pdf"
pdftoppm -r 300 -png -singlefile "$dir/page.pdf" "$dir/page"
tesseract "$dir/page.png" stdout
```

This adapter sends the image of the page to a vision language model through an OpenAI-compatible chat completions API and writes the Markdown answer. Set `OCR_URL` to the address of the chat completions endpoint, for example `http://localhost:8000/v1/chat/completions`. Set `OCR_MODEL` to the name of the model, and `OCR_API_KEY` when the API needs a key. On Windows, give `--ocr "python ocr-vlm.py"`.

```python
#!/usr/bin/env python3
"""ocr-vlm.py: writes the one-page PDF file on standard input as Markdown."""
import base64
import json
import os
import subprocess
import sys
import tempfile
import urllib.request

with tempfile.TemporaryDirectory() as folder:
    pdf = os.path.join(folder, "page.pdf")
    with open(pdf, "wb") as file:
        file.write(sys.stdin.buffer.read())
    subprocess.run(["pdftoppm", "-r", "150", "-png", "-singlefile", pdf, os.path.join(folder, "page")], check=True)
    with open(os.path.join(folder, "page.png"), "rb") as file:
        image = base64.b64encode(file.read()).decode()
prompt = "Write the text of this page as Markdown. Use # for headings and pipe tables for tables. Write only the Markdown."
body = {
    "model": os.environ["OCR_MODEL"],
    "messages": [{"role": "user", "content": [
        {"type": "text", "text": prompt},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64," + image}},
    ]}],
}
headers = {"Content-Type": "application/json"}
if "OCR_API_KEY" in os.environ:
    headers["Authorization"] = "Bearer " + os.environ["OCR_API_KEY"]
request = urllib.request.Request(os.environ["OCR_URL"], json.dumps(body).encode(), headers)
with urllib.request.urlopen(request, timeout=120) as response:
    text = json.load(response)["choices"][0]["message"]["content"].strip()
if text.startswith("```"):
    text = text.split("\n", 1)[-1].rsplit("```", 1)[0]
print(text)
```

### Search a folder with `weavon index`, `weavon grep`, and `weavon read`

These commands and the three modes after them need the `index` feature. Install the program with `cargo install weavon-cli --features index`. Without the feature, each command prints the install command and exits with code 6.

```sh
# Build or update the index of the folder docs in docs/.weavon/index
weavon index docs

# Find the documents that hold each word, best first
weavon grep "late fees" docs --index

# Read the block that grep found, in at most 400 tokens
weavon read 'docs/terms.md#b3' --max-tokens 400
```

`weavon index DIR` reads each file of the folder DIR with a format that native mode reads, and each `.txt` file. It does not read a file or a folder whose name starts with `.`, and it does not follow a symbolic link. A new run reads a file again only when its modification time or size changed, and a file with the same content keeps its entry. `--rebuild` reads each file again. A file that gives no text gets a line on standard error and stays in the index with no text. After you correct a file that could not be read, run `weavon index DIR --rebuild`.

`weavon grep QUERY DIR` prints one line for each document, best first. The line has the address of the best block, a tab, and the text around the words. That text has at most 200 characters. It does not start or end inside a word, unless that word holds the first match. An address is `PATH#bM` for top-level block M of a document, and `PATH#pN/bM` for block M of page N of a PDF file. In the path, `#` is `%23` and `%` is `%25`. A match in the title only gives the path with no part. With `--index`, `weavon grep` reads only the stored index. Without `--index`, it reads again each file that changed, and writes nothing. `--kind title`, `--kind heading`, and `--kind body` find the words only in that kind of block. The exit code is 1 when no document matches.

`weavon read ADDRESS` prints the text of a document, of one block, or of the blocks of one PDF page. With `--max-tokens N`, a long text keeps its headings, the first sentence of each paragraph, and the first and last rows of each table. Each part that it leaves out has a marker such as `[3 blocks omitted -> read notes.md#b7]`. The same file and the same limit always give the same text.

`weavon build DIR --to vault --output-dir FOLDER` writes an offline search page. Open `FOLDER/index.html` in a browser. The page loads nothing from the network. A new vault replaces the old vault in the same folder, and Weavon refuses a folder that holds other files.

`weavon inspect DIR --citations` prints which document of the folder cites which, by DOI, arXiv identifier, or title, with the place of each citation. `--to dot` prints the graph in the DOT language of Graphviz.

`weavon extract INPUT --schema SCHEMA` finds the fields of a JSON Schema in a document. The output gives each value with the address and the text that it came from. A field that the document does not give has no value, and a required field with no value is in `missing_required`.

Each JSON output has the fields `schema` and `schema_version`. The schemas are `weavon.index`, `weavon.grep`, `weavon.read`, `weavon.citations`, and `weavon.fields`.

A slide of a PPTX file and a cell range of an XLSX file have no address yet. The blocks of these files have `bM` addresses.

### `weavon fmt`

`weavon fmt` formats Markdown files into canonical form and compares the parsed document AST before and after formatting. If the formatted output would change the AST, `weavon fmt` refuses to write it.

```sh
# Check formatting in CI (exits 1 if any file would change)
weavon fmt --check docs/*.md

# Format files atomically in place with 100-column wrapping
weavon fmt --write --columns 100 --wrap auto docs/*.md
```

Options are `--check`, `-w` (`--write`, refuses symlinks), `--columns N`, and `--wrap` (`preserve`, `auto`, `none`).

### `weavon lint`

`weavon lint` checks accessibility and documentation quality rules on the document tree across all input formats, with exact source ranges for Markdown, CommonMark, LaTeX, HTML, and Typst.

| Rule | Check |
| --- | --- |
| `W001` | Skipped heading level (for example H1 followed by H3). |
| `W002` | Image missing alternative text. |
| `W003` | Link with empty link text. |
| `W004` | Duplicate element identifier. |
| `W005` | `#fragment` link with no matching target. |
| `W006` | Relative link or image pointing to a missing local file. |
| `W007` | Table with no header row. |
| `W008` | Unresolved cross-reference (`@fig:x`), as a citation or in plain text. |
| `W009` | Citation key missing from the bibliography. Runs when the document declares a bibliography. |
| `W010` | Unquoted YAML front matter number such as `3.10` that YAML parses as `3.1`. |

```sh
# Lint docs and write SARIF 2.1.0 output for GitHub Code Scanning
weavon lint docs/*.md --diagnostics=sarif --disable W007 > lint.sarif
```

Options are `-f` (`--from`), `--diagnostics` (`human`, `json`, `sarif`), `--disable RULE[,RULE]`, `--no-check-files`, `--bibliography FILE`, `--config FILE`, `--no-config`, and `--fail-on` (`error`, `warning`, `never`, defaulting to `warning`).

`W009` reads the citation keys of each bibliography that applies to a document:

- each `--bibliography FILE`, from the working folder
- the `bibliography` of the front matter, from the folder of the document
- the `references` of the front matter
- the `bibliography` of a trusted `weavon.yaml`

Weavon reads BibTeX, BibLaTeX, RIS, CSL JSON, and CSL YAML files with the readers of `--citeproc`. It reads only regular files, up to a size limit. A bibliography of the front matter must be in the project folder. The project folder is the folder of a trusted `weavon.yaml` above the document, else the nearest folder with `.git` above the document, else the folder of the document. A root, the home folder, and the temporary folder are never the project folder. The front matter of standard input can name no bibliography file. A `bibliography` with no file name, such as `''` or `false`, and `references` with no entry that has an `id`, do not count. A document with no bibliography gets no `W009` finding. A bibliography that cannot be read gives the error `E_BIBLIOGRAPHY`, and `W009` does not run for that document. `W008` also finds a cross-reference in plain text, for example `@fig:missing` in GFM. An e-mail address, an escaped `\@`, and a citation such as `@smith2020` give no `W008` finding. A key in code, math, a comment, the front matter, the description of an image, or the destination of a link is not plain text.

Set the level of a rule with `lint.rules` in `weavon.yaml`. The levels are `off`, `warning`, and `error`. `--disable` turns a rule off over `weavon.yaml`, and `--no-config` ignores the file.

```yaml
bibliography: refs.bib
lint:
  rules:
    W007: off
    W009: error
```

```sh
# Stop CI only on a citation key that is not in refs.bib
weavon lint paper.md --fail-on=error
```

### Sandboxed Lua filters

In native mode with `--sandbox` (`weavon --sandbox`), Lua filters and custom scripts run in `Mode::Sandboxed` with bounded work steps (500 million), combined Lua and host memory (256 MiB), and a 30-second deadline. Scripts receive no host paths, no host environment variables (`os.getenv` returns `nil`), no `pandoc.system` host functions, no `debug` library, no `os.execute` or `io.popen`, and a fixed epoch clock (`os.time() == 0`). `PANDOC_WRITER_OPTIONS.variables.curdir` and `PANDOC_STATE.user_data_dir` are omitted, `PANDOC_STATE.resource_path` is `{ "." }`, and `PANDOC_SCRIPT_FILE`, error source names, `PANDOC_STATE.input_files`, `PANDOC_STATE.output_file`, `sourcefile`, `outputfile`, and `reference_doc` expose only file basenames. `io.open` can read only regular files explicitly passed as document inputs by their basename. Compatibility mode (`pandoc --sandbox`) matches Pandoc 3.14, which runs Lua filters outside the sandbox.

## Terminal output

In a terminal, native mode draws on standard error. Standard output does not change.

- `weavon` with no arguments prints the help, then a short greeting with a command that converts a file and a command that shows the help of `convert`. The first greeting records the empty file `weavon/welcomed` in the state folder (`$XDG_STATE_HOME`, else `~/.local/state`, and `%LOCALAPPDATA%` on Windows). Later greetings do not wait.
- A conversion to a file that takes more than half a second, `weavon build` of files or book targets, `weavon watch` and `weavon setup --fonts` draw one progress line. A job that takes more than a few seconds also shows the page of the logo above the line. The page reacts only to real events of the job.
- These settings turn the drawing off: `NO_COLOR` or `TERM=dumb` (these also turn off colour), `CI`, `WEAVON_MOTION=off`, a locale without UTF-8, `--quiet`, and `--diagnostics json` or `sarif`. Pipes, files and compatibility mode never get a drawing. A conversion with a Lua script or with input that you type on the terminal draws nothing.
- Only the mark has colours. On a terminal with 256 or 24-bit colours, the mark takes the Iris colours on a dark background and the Apricot colours on a light background, when `COLORFGBG` names the background. Set `WEAVON_THEME=iris` or `WEAVON_THEME=apricot` to choose the colours, for example when your terminal does not set `COLORFGBG`. Iris on a light background and Apricot on a dark background take a variant of their colours for that background. In other cases the mark keeps the colour of your text, with magenta accents from your theme. The text, the spinner and the bar keep the colours of your terminal.
- The drawing never reads input and never changes a mode of the terminal. An interrupt leaves the last frame as ordinary text.
