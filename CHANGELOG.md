# Changelog

This file records each notable change to Weavon. The version numbers follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.1] - 2026-12-12

### CLI and packaging

- Print the current Pandoc compatibility version (`3.14`) in
  `weavon setup --as-pandoc`.
- Package self-contained third-party `NOTICE.md` files in all split and ported
  crates.
- Keep the Lua heap and the host memory of a Lua script together inside one
  memory limit (256 MiB in native `--sandbox` mode). Before, a script that
  filled host memory first could then fill the Lua heap to the full limit
  again.
- Replace a symbolic link at the output marker `.weavon-output` of
  `weavon build`. Before, the build wrote the marker through the link into
  the file that the link points to.
- Write each output of a `weavon build` folder build as a new file. Before,
  `--force` wrote into a hard-linked output, so the other name of that file
  changed too.
- Match file names that differ only in Unicode normal form in `weavon build`.
  Before, on an exFAT drive, the glob `src/café*.md` found no file, and a book
  link to `café.md` did not go to its chapter.
- Each release has a `.deb` package and an `.rpm` package for `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`. A package installs `/usr/bin/weavon`, the bash, zsh and fish completions, and the licence files. `SHA256SUMS.txt` of the release lists the checksum of each package.
- On Windows, give a plain `C:\...` path, without the `\\?\` prefix, from
  `pandoc.system.with_temporary_directory`. Before, a Lua filter that joined
  that folder with `/a.txt` got "Invalid argument".
- On Windows, report a file name that Windows refuses, such as a URL with a
  space, as `invalid argument (Invalid argument)`, as Pandoc 3.14 on Windows
  does.
- In a debug build, the LaTeX reader uses less stack for each level of a
  declaration such as `\scshape` or `\bf`. Before, nested `\scshape` inside
  the default nesting limit overflowed, in a Windows debug build, the thread
  size that the documentation of `Limits` names as safe.
- On Windows, `--sandbox` refuses a write to a new file with a device name,
  such as `out\NUL` or `out\CON.txt`, inside a permitted folder.
- With `number-sections: true`, the sidebar table of contents of a
  `weavon build` HTML book shows the number of each numbered section, as the
  headings of the book show it. An `unnumbered` section stays without a
  number (`#187`).

### AsciiDoc

- In native mode, the AsciiDoc writer selects the constrained mark (`_a_`)
  only where Asciidoctor reads it, and the unconstrained mark (`__a__`) in
  other places. Formats next to a combining mark, `{plus}`, `;`, `:`, a macro
  such as `image:` or a format of another kind now show as formats in
  Asciidoctor. `tools/asciidoc-grid/grid.py` checks this in CI.
- The AsciiDoc writers drop an empty paragraph before the text of a list
  item, as Pandoc 3.14 does. They
  wrote `* ` and then a `+` continuation, which Asciidoctor printed as text.
- In compat mode, nothing follows the `+` of a list item block that renders
  empty, such as an empty `div`, as in Pandoc. Native mode keeps a blank line
  there, because Asciidoctor prints a second `+` before a paragraph as text.
- In native mode, the AsciiDoc writer writes a trailing hard break after the
  closing mark of a quote, a superscript and a subscript, as in `^a^ +`. A
  quote has no unconstrained mark and a superscript or subscript cannot hold a
  line break, so Asciidoctor printed the marks as text when the closing mark
  started a line. A paragraph that starts with a hard break starts with
  `{empty} +`, because Asciidoctor read ` +` at the start of a paragraph as a
  literal block. Compat mode is unchanged.
- In native mode, the AsciiDoc writer nests a highlight, span, strikeout,
  underline or small caps inside another of these formats so that
  Asciidoctor renders both. They all use `#`, and the marks ran together, as
  in `x[line-through]###a###y`, so Asciidoctor printed a `#`. The inner
  format now takes the other form of the mark, with an empty passthrough
  `pass:[]` where a neighbour would stop it. Compat mode is unchanged.
- In native mode the AsciiDoc writers put `{empty}` before a paragraph that
  starts with `-` or `•` and a blank, such as `- x`, with a roman numeral
  and `)` in any case and length, such as `Iv) x`, or with six or more
  dots. They also put `{empty}` after a description list delimiter, as in
  `term::{empty} def`. So Asciidoctor no longer reads such a paragraph as a
  list. Compat mode writes these as
  Pandoc 3.14 does.
- In native mode, the AsciiDoc writer drops strong inside strong and emphasis
  inside emphasis, so `x***y***z` becomes `x**y**z`. AsciiDoc shows two levels
  the same as one, and Asciidoctor printed a stray `*` or `_` for the repeated
  marks. Compat mode is unchanged.
- The AsciiDoc writers put `{empty}` before a paragraph that starts like an
  ordered list item, as Pandoc 3.14
  does. This now covers letters, roman numerals, the delimiters `)` and
  `(…)`, and the first paragraph of a list item, so Asciidoctor no longer
  reads a paragraph such as `a. x` or `iv) x` as a list. A simple table cell
  or a tight list item keeps text such as `1. Sing.` without `{empty}`.
- In native mode the AsciiDoc writers also put `{empty}` before a `Plain`
  block on its own lines and before text that Asciidoctor reads as an
  ordered list but Pandoc leaves alone, such as `A. Smith` or `. x`.

### Pandoc 3.14 compatibility

- Match Pandoc 3.14 in the Org reader for two blank lines in a list item. They end
  the item only when it holds only its marker line. An item with more content
  stays open (#91).
- Match Pandoc 3.14 in the Org reader for definition text before a block, a comment
  or a silent block in a definition list item. The text stays a paragraph
  (#92).
- Match Pandoc 3.14 in the AsciiDoc writer for short table rows, omitting
  trailing empty `|` cells instead of padding them to the column count.
- Match Pandoc 3.14 in the AsciiDoc writer for table cell wrapping under
  `--wrap=auto` and `--columns`, separating body rows with a blank line when
  any row exceeds the column width.
- Match Pandoc 3.14 in the AsciiDoc writer for list items starting with a
  table or other non-paragraph block, emitting `{blank}` and `+` list
  continuations.
- Match Pandoc 3.14 in the AsciiDoc writer for non-image `Figure` blocks,
  rendering their inner blocks without adding the figure caption or anchor.
- Match Pandoc 3.14 in the AsciiDoc writer for table cell `RowSpan` values,
  preserving spans exceeding the row count and emitting split continuation
  cells across multi-row headers and footers.
- Match Pandoc 3.14 in TeX math scripts and symbols. Unbraced superscripts
  and subscripts now consume one token (`x^23` sets `2` as the exponent), and
  `upgreek` letters, `\fint`, and amsmath spacing aliases such as `\thinspace`,
  `\medspace`, `\thickspace`, `\negthinspace`, `\negmedspace`, and
  `\negthickspace` now convert in MathML, OMML, and HTML (`#29`, `#36`).
- Match Pandoc 3.14 in the HTML and LaTeX writers. The HTML writer now adds the
  `U+FE0E` text presentation selector after `↔` (`#35`), and the LaTeX writer
  separates a literal hyphen from a following dash so `\---` writes `-\/--`
  (`#31`).
- Match Pandoc 3.14 in the Markdown reader. Raw TeX commands validate Beamer
  overlay syntax before consuming `<...>` (`#30`), unindented code fences after
  a nested list item stay in the outer item when not preceded by a blank line
  (`#32`), smart quotes track the innermost open quote type and accept quotes
  after `|| ` (`#33`, `#34`), and a lone trailing backslash line after a list
  item emits `LineBreak` without an extra `SoftBreak` (`#41`).
- Match Pandoc 3.14 syntax highlighting in `bash`, `sh`, `haskell`, and `lua`.
  Shell bracket expressions handle hyphens and option names keep punctuation
  such as colons (`#37`, `#38`), Haskell matches known function names ahead of
  type signatures (`#39`), and Lua highlights bare library methods after `:`
  (`#40`).
- Match Pandoc 3.14 for all 351 ranked commands and environments of the
  LaTeX reader in 15 fixed probe contexts, each with one fixed argument list
  (usually `{word}`). Argument validation, `\cites` key parsing, metadata commands,
  float and subfloat captions and labels, `booktabs` and `longtable` rules,
  `siunitx` v3 units and uncertainties, `listings` and `minted` attributes,
  macro expansion depth and error locations, `\def` parameter delimiters,
  verbatim conditionals, iterative smart quotes, `\input` and `\include`
  boundaries, local `.sty` loading, and `--verbose` diagnostics align with
  Pandoc 3.14.
- Match Pandoc 3.14 in Lua filter error handling, tracebacks, metadata cycles,
  and system calls (`#60`). `pandoc` module errors raise `PandocError` userdata,
  C closures preserve caller frames across tail calls and nested `walk` calls,
  `pandoc.system.command` and `with_temporary_directory` OS failures exit with
  code 1 outside `pcall`, POSIX symlink and NUL-byte errors match Pandoc 3.14,
  environment-less `xdg` and temporary directory helpers resolve user defaults,
  pre-1970 file timestamps preserve negative Unix seconds, cyclic metadata
  tables report stack overflow errors, and deep changed-object chains surface
  inner errors.
- Share copy-on-write AST subtrees across Lua filter walks, account shared Rust
  AST memory against `RuntimeLimits::max_memory`, and interrupt long Lua and
  LPeg C loops (`string.*`, `table.*`, `lpeg`, and `re`) on deadlines,
  cancellation tokens, and instruction limits (`#60`).
- Keep AsciiDoc table cells that end in a hard break on their row (`#42`).
- Write CRLF line endings for `--eol=native` on Windows (`#43`).
- Keep `U+2018` and `U+201D` curly quotes in Djot writer text (`#44`).
- Complete Pandoc 3.14 Lua scripting parity (`#66`). This covers classic custom writers
  (`-t script.lua` and `pandoc.write_classic` including `CaptionedImage`),
  `pandoc lua` CLI options (`-e`, `-i`, `-l`, `-v`, `-W`, `-E`, stdin, and
  interactive terminal REPL), `pandoc.read` with non-empty `read_env`, source
  list joining, format-table extension validation, and `Sources` userdata in
  custom readers, legacy text encodings (`CP1250` to `CP1258`, `ISO-8859-2`..`16`,
  `KOI8-R`/`U`, `MacRoman`, `Shift_JIS`, `EUC-JP`, `GBK`, `Big5`, `EUC-KR` with
  `//IGNORE` and `//TRANSLIT`), `ReaderOptions`/`WriterOptions` abbreviations,
  skylighting style tables, and `tostring`, trailing newlines in fragment
  writers (`asciidoc`, `asciidoctor`, `asciidoc_legacy`, `context`, `haddock`,
  `muse`, `t2t`, `textile`, `vimdoc`, and `org`), and `pandoc.utils.make_sections`
  without a fixed 1,000-level distance cap.
- Reuse per-worker-thread Lua states across documents in parallel `weavon build`
  and `weavon watch` runs, with compiled filter chunks and full reset of
  globals, metatables, `package.loaded`, registry entries, open files,
  `PANDOC_STATE`, option tables, and resource counters between documents (`#66`).
- Match Pandoc 3.14 in the Org reader for lists in footnotes,
  definition items, blocks in list items, indented LaTeX environments, captioned
  images, blocks on a footnote label line, and included files without a final
  newline.
- Compat mode accepts the run time system options of Pandoc, so Quarto and R Markdown can start Weavon with them. It removes each `+RTS ... -RTS` block, a final `+RTS` block with no `-RTS`, and `--RTS` from the command line, and it reads `GHCRTS`.
- The heap limit `-M<size>` stops the conversion with the heap message of Pandoc and exit code 251.
- An unknown option, a profiling option, a stray word and a value out of range give the error of Pandoc with exit code 1. The other options have no effect.
- Compat mode prints the `pandoc: ` prefix and the GHC call stack of Pandoc for the file errors that Pandoc does not catch. Examples are `-o` to a directory, a `--log` file that cannot be written and a missing `--syntax-definition` file. Native mode prints only the error line.
- Compat mode stops with `magnitude: with negative argument` and exit code 1 when the exponent of a JSON integer field wraps to the minimum value, as Pandoc does. Native mode keeps the error with exit code 64.
- Compat mode stops with the parser error of Pandoc when an `mdoc` `SYNOPSIS` section runs to the end of the input. Native mode returns the document.
- The Djot writer puts empty braces `{}` before a space that starts a line,
  so the line keeps its space (#124).
- The Djot writer drops a lone space at the end of a line, and the spaces
  and tabs before a hard break (#129).
- The Djot writer drops a soft break at the start of a heading and a space before a soft break in a heading. It drops the spaces at the end of each line of a line block but the last, and it escapes a `$` before a soft break or a hard break.
- The Org writer keeps a space or a soft break at the start of a heading and a soft break at its end. It keeps the spaces at both ends of a verse line and indents the text after a hard break in a verse line.
- The width of an Org table column counts a space at the start or at the end of a cell, as Pandoc does.
- The Djot writer puts empty braces `{}` before a space that starts a
  paragraph or follows a preserved soft break (#131).
- The Djot writer keeps the extra blank lines at the end of a raw Djot block
  (#118).
- The Djot writer writes `{_` and `_}` and the braced forms of `*`, `^`, `~`
  and quotes when the content is empty, starts or ends with a space, or sits
  inside the same delimiter. Before, Djot read the bare delimiters back as
  text (#107).
- The Djot writer keeps a span without attributes as `[x]{}`. Before, it
  wrote only the span content, so a round trip lost the span (#108).
- Match Pandoc 3.14 in the DOCX writer for an image size with spaces between
  the number and the unit, such as `width="2 in"`. The image gets that size, not
  its natural size.
- The HTML reader keeps the default column widths of a table that has `col`
  elements whose widths it cannot read, such as `<col width="30">`. It used to
  give each column an equal fixed share of the width when a cell held a line
  break or more than one block, as it does for a table with no `col` element.
  Pandoc does that only for a table with no `col`.
- Match Pandoc 3.14 in the LaTeX reader for `\subtitle`, `\address` and the
  KOMA-Script title-page commands (`\dedication`, `\publishers`, `\subject`,
  `\titlehead`, `\extratitle`, `\uppertitleback`, `\lowertitleback`). Each
  argument goes to the metadata field of the same name (#98, #100).
- Match Pandoc 3.14 in the LaTeX reader for `\sep`. It gives the text `,`
  in the same way as `\slash` gives `/` (#100).
- Match Pandoc 3.14 in the LaTeX reader for a `\label` directly after
  `\caption` outside a float, for example in `wrapfigure`. The reader drops the
  label and adds no empty label paragraph (#101).
- Match Pandoc 3.14 in the LaTeX reader for `\centerline{...}`. The
  argument becomes a paragraph. Before, the reader dropped the text or the image
  with no warning (#95).
- Match Pandoc 3.14 in the LaTeX reader for natbib `\citetext{...}`. It
  becomes one citation that holds the citations of each citation command in the
  group, so `--citeproc` renders them. Before, the reader dropped the command and
  its citations (#99).
- Match Pandoc 3.14 in the LaTeX reader for a table float or a longtable that
  takes its id from a label. The empty span of that label and the space after it
  leave the table (#111).
- Match Pandoc 3.14 in the LaTeX reader for the label of a theorem. The theorem
  takes its id from the first label in the paragraphs of its body, also when
  text comes before the label, and drops each empty span of that label (#112).
- Match Pandoc 3.14 in the LaTeX reader for an environment from
  `\newenvironment` at the start of a block whose body starts on a new line. The
  body is plain text with no span, and the line ends at its edges go. A body
  with a declaration such as `\em` also gives no span (#113).
- Match Pandoc 3.14 in the LaTeX reader for Beamer overlay specifications such
  as `<2>` or `<+->` after a command name. The reader skips them, so
  `\uncover<2>{u}`, `\only<1>{o}` and `\visible<2->{v}` leave no text, and
  `\textbf<2>{u}` is bold text.
- Match Pandoc 3.14 in the LaTeX reader for `\begin{otherlanguage}` without an
  option or a group directly after it. It is an unknown environment. Before, the
  reader took the first letter of the body as the language and lost it.
- Match Pandoc 3.14 in the LaTeX reader for metadata arguments. `\title`,
  `\date`, `\subtitle`, `\address` and the KOMA-Script title-page commands keep
  the spaces and line ends at the ends of the argument. The commands other than
  `\title` and `\author` stop with the Pandoc error for a missing argument and
  for a blank line in the argument.
- Match Pandoc 3.14 in the LaTeX reader for `\label*{x}` and `\label *{x}`. In a
  float, the label stays as an empty span and also names the float, and with
  raw_tex it stays as `\label{x}`. Before, the reader dropped the label or
  stopped with an error.
- Each Lua filter, custom reader and custom writer runs `init.lua` of the
  data folder first, as Pandoc does. Weavon takes the file from the first
  folder that has it. The order is `--data-dir` or the user data folder,
  then each folder of `PANDOC_DATA_DIRS`. Quarto uses the file to set
  `package.path` and global functions for its Lua reader. `pandoc lua` and
  native `--sandbox` do not run the file.
- Match Pandoc 3.14 on Windows in each function of the Lua module
  `pandoc.path`. The module now uses the Windows rules for drive letters,
  `UNC` and `\\?\` paths, both separators and case in `make_relative`, and
  `pandoc.path.separator` is `\` and `pandoc.path.search_path_separator` is `;`.
  Before, the module used the POSIX rules on each platform.
- Give the same warning as Pandoc 3.14 for TeX math with a stray character in braces or in `\substack`, a `\right` without a delimiter, a `&` in an `equation` environment, or a style command such as `\displaystyle` at the end of a group.
- Convert the TeX math commands `\hspace`, `\hyperref`, `\iddots`, `\underbar` and `\num`, `\surd` with an index, one character after `\text`, and `$$` in text, as Pandoc 3.14 does.
- Convert a `\left` without `\right`, more `\genfrac` forms, an `array` column description with `*{n}{...}`, and more Unicode characters in TeX math.
- Count the em quads of a very wide `\hspace` in a 64-bit integer that wraps, as Pandoc 3.14 does.
- Give the same warning as Pandoc 3.14 for more errors in TeX math. Examples are an error in a later matrix cell, at the start of a row, in a macro use, after `\tag` or `\label`, in a script, after `\not`, in a class command, in text, in an environment name, after a row end of `equation`, or in an `array` column description. Other examples are a stray `\end`, a missing brace after `\color`, `\substack` or `\text`, and white space after a `\genfrac` delimiter without braces.
- Match Pandoc 3.14 for text in TeX math, such as `$\text{caf\'e}$`, in each writer that shows math.
  Text accents, text symbols (`\ss`, `\ae`, `\euro`, `\textbackslash`,
  `\quad`), `---`, `%` and `\char` now convert inside `\text{}` and in math.
  A formula that Pandoc refuses gives the same warning and the same TeX in
  DocBook, JATS, ms, man, RTF and PPTX. TEI writes the TeX with no escapes, as
  Pandoc does (#97).
- The MediaWiki writer writes no empty line inside a `<div>` with no blocks (#155).
- The MediaWiki writer writes one space between the marks of an empty heading, for example `= =` (#148).
- The Muse writer chooses between `*`, `**` and the `<em>` and `<strong>`
  tags as Pandoc does, and joins a run of strong emphasis into one (#132).
- The Muse writer writes empty inline code as `<code></code>`, as Pandoc does (#150).
- The Muse and Haddock writers repeat the heading marker once for each
  heading level, also above level 6 (#133).
- The Muse writer writes underlined text as `_text_` instead of `<u>text</u>`, as Pandoc does (#152).
- The Muse writer joins code spans that follow each other into one span, as
  Pandoc does. The two spans `a` and `b` now give `=ab=`. Before, they gave
  `=a==b=` (#204).
- Match Pandoc 3.14 in the Org reader for drawers. A line `:END:` opens a drawer
  when a later `:END:` line closes it. A drawer name is any text without a
  space or a colon. A drawer runs past a headline. The reader hides a
  `LOGBOOK` drawer unless the `d` option names it.
- Match Pandoc 3.14 in the Org reader for counter cookies. A cookie such as `[@x]`
  with one letter sets the number of an ordered list, and a bullet item drops
  its cookie.
- Match Pandoc 3.14 in the Org reader for `#+options`. A word without a colon now
  gives the warning `Ignoring unknown Org export option`.
- Match Pandoc 3.14 in the Org reader for the last line of an included file
  without a final newline. A comment line or a fixed-width line there is a
  plain block of text. A file of only comment lines is not included.
- With `--wrap=preserve`, the Org writer keeps a soft break at the start of a heading as a line break after the stars.
- The Org writer aligns the tags of a heading that has more than one line to the widest line of the heading.
- Match Pandoc 3.14 in the PPTX reader for spaces. A line break in a slide
  title reads as a space, and a body paragraph keeps one space at its end.
- Match Pandoc 3.14 in citations for a period or a comma after an italic,
  bold or span part that ends with a quote. With `punctuation-in-quote`, the
  character moves into that quote, for example `*Notes on "the Sea."*`.
- Match Pandoc 3.14 in the RST reader for the `math` directive. Each block
  of the directive loses the leading spaces of its first line and keeps the
  relative indent of its other lines.
- In the man and ms writers, a leading `.` of a metadata value gets `\&`
  only where the value starts an output line. This also applies to a value
  from `-M`. The man title keeps its `\&` in the `.TH` line.
- In the man and ms writers, a line break, a tab, or a run of spaces in a
  metadata string gives one space. This applies to each metadata string
  other than the title, for example a value from `-M`. Each line of the
  title that starts with `.` gets `\&`.
- Match Pandoc 3.14 on Windows when Weavon splits `--resource-path`,
  `PANDOC_DATA_DIRS` and `pandoc.path.split_search_path`. A semicolon
  separates the entries, a colon belongs to an entry, an empty entry is
  dropped, and quotes around a whole entry are removed. Before, a colon cut
  `C:\work\proj` in two and a list that used `;` was not searched (`#94`). The
  `PATH` of a filter search now splits on semicolons only, so a `PATH` with
  one drive entry works.
- The Texinfo writer writes no empty line before `@end verbatim` when a code block is empty or ends with a blank line, as Pandoc does (#162).
- The Texinfo writer writes a line block whose lines hold only code, or nothing, as an `@example` block, as Pandoc does (#153).
- The Texinfo writer writes a paragraph of only code and line breaks as an `@example` block, as Pandoc does (#147).
- The Texinfo writer starts a header below level 4 on the line after a paragraph, with no empty line between them, as Pandoc does (#205).
- The Muse writer writes code next to a word as a `<code>` tag, as Pandoc does. The code `x` after the word `a` now gives `a<code>x</code>`. Before, it gave `a=x=` (#206).
- The MediaWiki writer leaves an empty line after a nested list, a table or a rule in an HTML list item or definition, and before a rule, as Pandoc does (#207).
- The Muse writer writes a header inside a list item or a definition as plain text, as Pandoc does, because Muse reads a header mark only at the start of a line (#208).
- The Muse writer writes math next to a word as an `<em>` tag when the math is one emphasis, as Pandoc does. The math `x` after the word `a` now gives `a<em>x</em>`. Before, it gave `a*x*` (#209).
- The MediaWiki writer writes a line block in an HTML list item or definition as a paragraph with `<br />` between the lines, as Pandoc does (#210).
- The Muse, Texinfo and MediaWiki writers match Pandoc 3.14 in more cases (#176 to #185, #188, #189). The Muse writer writes small caps as emphasis, emphasis tags after underlined text, a raw Muse block in a `<literal>` tag, and a class tag for a span without attributes. It also puts an empty line before a quote, a rule, a raw block or a header. The Texinfo writer keeps the empty lines around a code block as Pandoc does and writes an empty deep header as an example. The MediaWiki writer writes an HTML list or definition list when wiki markup cannot hold an item, and no style for an ordered list with the default style.
- The Typst writer writes the closing fence of an empty code block on the line after the opening fence (#149).
- The Typst writer writes no empty line inside the `#block[` of a definition with no body (#154).
- The Typst writer keeps the blank line of an empty paragraph before the
  next block, so figure, cell, div and list bodies keep that line (#126).
- The Typst writer closes an empty block quote on the next line, with no
  blank line before the closing bracket (#117).
- The Typst writer writes a div that starts with a heading with no
  identifier as a section. It drops the `#block[...]`, and the heading takes
  the label of the div (#125).
- The Typst writer writes a blank line before the closing bracket of a div
  that ends with a horizontal rule, a block quote, a line block or a figure
  (#109).
- The Typst writer indents the body and the closing bracket of a figure by two
  spaces and keeps the break after the last block (#110).
- The MediaWiki and DokuWiki writers write the heading marks for each
  heading level as Pandoc does, also below level 1 and above level 6 (#134).

### Embedded PDF

- Support CSS Paged Media named pages and page groups. `@page <name>`,
  `@page <name>:first`, and `@page :nth(An+B of <name>)` select page rules
  through the inherited `page` property, and `counter-reset: page N` restarts
  the page counter at the first page of a group. The `page` property applies
  to divs, paragraphs, and headings. `counter(page, style)` and
  `target-counter(attr(href), page, style)` format counters as `decimal`,
  `upper-roman`, `lower-roman`, `upper-alpha`, or `lower-alpha`, and
  `counter(pages)` still counts the whole document. A document without named
  pages prints the same page numbers and footers as before.
- Find installed system CJK fonts in native mode when the font pack for the
  document's language is absent. The search covers the standard font folders
  of Windows, macOS and Linux, chooses the face of the document's language
  from a CJK collection such as Noto Sans CJK, and keeps an installed font
  pack first. `--sandbox` and `WEAVON_NO_SYSTEM_FONTS=1` disable the search.
- Match Simplified and Traditional Chinese separately, and choose the Regular
  weight in a collection that also holds lighter or heavier faces. Font names
  are normalized to NFC, so decomposed macOS names match.
- Embed fonts with CFF outlines as subsets. This covers OpenType CFF, CID-keyed CFF (such
  as Noto Sans CJK and Hiragino), CFF2 variable fonts at their default
  instance, and faces of `.otc` collections. A short Chinese, Japanese or
  Korean document with Noto Sans CJK or Hiragino gives a PDF of 16 to 22 KB
  instead of 5 to 18 MB. A CID-keyed font with a charset that gives two
  glyphs one CID now also loads.
- A CFF font that the subsetter refuses no longer goes into the PDF. The
  warning `W_PDF_FONT_DAMAGED` names the font and the cause, and the text
  uses the next font. Only a valid font that is too large for the CFF format
  embeds whole, with `W_PDF_FONT_NOT_SUBSET`.
- Typeset Chinese, Japanese, and Korean paragraphs and table cells with
  Knuth-Plass line breaking using stretchable and shrinkable inter-character
  spacing (`kanjiskip`) without horizontal glyph distortion.
- Add automatic quarter-em spacing between CJK ideographs or kana and Latin
  letters or digits (`text-autospace`, enabled by default and skipping Korean
  Hangul particles, superscript footnote markers, punctuation, explicit source
  spaces, and line edges).
- Compress adjacent fullwidth punctuation pairs and trim opening and closing
  punctuation at line starts and line ends (`text-spacing-trim`), using the
  freed width as first-priority justification space, and preserve balanced
  centering for Traditional Chinese punctuation glyphs.
- Enforce CLReq, JLReq, and KLReq kinsoku line-start, line-end, and
  indivisible-sequence rules (`——`, `……`, `！？`), with CSS and `-V` controls
  for `text-autospace`, `text-spacing-trim`, `line-break` (`loose`, `normal`,
  `strict`), `word-break` (`normal`, `keep-all`), `text-indent` (including
  `ic`), `text-emphasis` (`dot`, `circle`, `double-circle`, `triangle`,
  `sesame`, `filled`/`open`, `over`/`under`), and HTML `<ruby>`/`<rb>`/`<rt>`/`<rp>`
  annotations.
- Distribute `col_span` widths across spanned columns in tables, adapt cell
  padding and readable table font size for wide portrait tables, and split
  wider merged-column tables across span-safe horizontal bands without
  overflow or dropped cells.
- Resolve a CSS `font-family` name to an installed system font in native mode.
  A name that no `mainfont`, `monofont`, `CJKmainfont`, or `pdf-font` face
  covers loads the regular face of that installed family, so a style sheet can
  name more families than the four metadata slots hold. `--sandbox` and
  `WEAVON_NO_SYSTEM_FONTS` keep the bundled faces. The `body` and `p` rules now
  apply their `font-family` list to the text, as headings and divs already did.
- Select a face by CSS `font-family` name. A `font-family` list on the body,
  a heading, a div, a span, or a margin box picks the first face whose family
  name matches, from the `mainfont`, `monofont`, `CJKmainfont`, and `pdf-font`
  faces. A run in that face shapes and measures with that face alone, and a
  name that matches no face keeps the bundled faces.
- Add the native `counter(group-pages)` content counter. It prints the page
  count of the current named page group, so a body footer can read
  `counter(page) " / " counter(group-pages)`. A page without a name reports
  the document page count. No CSS specification defines this counter, so it
  is a Weavon extension.
- Show up to 4096 images in one document, so a document with one MathJax SVG
  image for each formula keeps each formula (#157). The limit was 256. The
  limit of 1024 image sources now counts only the sources that fail. An SVG
  image keeps only its file bytes in memory until the PDF is written, so the
  image data limit of a document also limits the memory of SVG images.
- Apply CSS `vertical-align` to inline images. `baseline`, `middle`, `top`,
  `bottom`, `text-top`, `text-bottom`, a length such as `2pt`, `-0.2em` or
  `2ex`, and a percentage of the line height move the image relative to the
  text baseline. The line grows to hold a tall image instead of clipping it, so
  a MathJax SVG formula inserted as a Markdown image sits on the text baseline.
  Block images ignore the property, and existing image and formula fixtures
  keep the same page count.
- Start the text of a named page at the top margin of the `@page` rule of
  its own name. Before, the page used the top margin and the height of the
  name of the page before it, or of `@page` on the first page. With
  `@page cover { size: A5 }`, the cover text sat above the A5 page, and the
  page after the cover took the top margin of the cover.
- Print the page of the heading itself in a table of contents entry. A
  heading inside a list, a figure, or the abstract used to shift the anchor
  of a later heading without an id, so the entry printed the page of a
  different heading.
- Fill the gap before a table of contents page number with CSS `leader('.')`
  or `leader(" ")` in a link `::after` rule, for example
  `a::after { content: leader('.') target-counter(attr(href), page); }`. The
  page number then ends at the right edge of the entry line, and the PDF text
  keeps the label, the dots and the page number in reading order.
- Count the stored bytes of the images of a PDF against a limit of 256 MiB,
  and set a different limit with `-V pdf-max-image-mib=N` (1 to 4096). The
  decoded bytes have a separate limit of 4 times that size. Before, the
  decoded bytes had a fixed limit of 64 MiB, so a document with many large
  images lost images, and an image near the limit became smaller without a
  warning. A limit never makes an image smaller now, and each image that does
  not fit gives one `W_PDF_IMAGE_FALLBACK` warning (#190, #191).
- Inline code takes its `color`, `background`, `font-family`, `font-size`,
  `font-weight`, `font-style`, `text-decoration`, `padding` and `border` from
  the `code` rule of the author style sheet. Before, inline code always used
  the engine style (#194, #199).
- Paint the CSS `background` of a table cell and apply its `color`. A `td`
  or `th` rule, a class rule such as `td.total` and the `style` attribute of
  a cell fill the cell, and a `tr` rule styles the cells of its row (#195).
  Before, a `td` or `th` rule did nothing, and the `background` of the
  `style` attribute colored only the text of the cell. The fill is artifact
  content, and a table without cell CSS keeps its default header background.
  A `none` or `transparent` cell background removes the default header
  background and shows the background of the row.
- Make each cell in the row head columns of a table body a header cell, as
  the HTML writer does. A `th` rule styles the cell, its text is bold on the
  header background, and its tag is `/TH` with the row scope. Before, these
  cells were data cells.
- Fall back through each font of a CSS `font-family` list. A character
  that the first face of the list does not have now takes the first later
  face of the list that has it, then the bundled fallback fonts. Before, the
  list selected only its first face, so a Han character in a
  `"Inter", "Noto Sans SC"` list showed as a missing glyph. A named family
  uses its real bold and italic faces. The generic families `serif`,
  `sans-serif`, `monospace` and `emoji` select a bundled or installed face.
  The `code`, `th`, `td` and `tr` rules use the full list, as the other
  rules do (#192).
- Show common raw HTML in native mode. A `<div>`, `<p>`, `<figure>` with
  `<figcaption>`, `<table>` with its row groups, rows and cells, `<a href>`,
  `<img>` and `<br>` become document blocks and inlines, and the Markdown
  between their tags stays formatted. Before, the engine dropped these tags
  with `W_PDF_RAW_HTML_IGNORED`. Another tag still gives that warning. A
  `<th>` cell takes the `th` rule, the header background and its `scope` in
  the `/TH` tag. `weavon audit` reports a raw HTML node only when the PDF
  drops it or shows it in part (#198).
- Put each note at the foot of the page that shows its call in native mode.
  Before, all notes went into one section at the end of the document. A
  heading or a table row moves to the next page with its notes when the
  notes do not fit, a note in a 2-column section goes under both columns,
  and a long note continues on the next pages. Set `pdf-notes` to
  `endnotes` in the metadata or with `-V` to keep one end section. The
  aliases `notes: endnotes` and `endnotes: true` also work, and a `-V` value
  replaces a metadata value. An unknown value gives `W_PDF_NOTES_INVALID`.
  Compat mode keeps the end section (#197).

### Deprecated

- `weavon build --clean` is deprecated because it deletes planned outputs in
  book mode and cleans markup in batch mode. It keeps its v0.3.0 behaviour and
  prints a deprecation warning naming `--clean-output` and `--clean-markup`.

### CLI and onboarding

- Add a tested C99 quick start in `crates/weavon-c/README.md` and bundle it in
  `weavon-c` release archives.
- Add top-level `weavon::convert` and `weavon::convert_bytes` convenience
  functions and a tested quick start in `crates/weavon/README.md`.
- Standardize documentation, `weavon doctor`, and CLI help on `--compat=pandoc`
  and use one consistent Docker command (`notes.md -o notes.pdf` without the
  redundant `--pdf-engine=embedded`) across `README.md`, `docs/INTEGRATIONS.md`,
  and `site/install.html`.
- Use `-s` in the README and `weavon --help` HTML quick-start examples so they
  write a complete HTML page with `<meta charset="utf-8">`, and document in
  `weavon setup --as-pandoc`, `README.md`, and the install page that `pandoc`
  keeps Pandoc's `pdflatex` default while `weavon` uses the built-in PDF engine.
- Add automatic shell `PATH` registration to `install.sh` (with
  `--no-modify-path` and `WEAVON_NO_MODIFY_PATH=1` opt-outs) and shorten the
  Windows PowerShell drop-in command to
  `irm https://weavon.org/install.ps1 | iex; weavon setup --as-pandoc`.
- Standardize `--pdf-standard` and `--pdf-check` help text, diagnostics, and
  documentation on `pdfa-2u`, `pdfa-2b`, and `pdfua-1` while continuing to
  accept the short `a-2u`, `a-2b`, and `ua-1` spellings.
- Print concrete next commands in `weavon setup` and `weavon setup --as-pandoc`
  when a Homebrew `pandoc` or an earlier writable `PATH` directory is detected
  (including `brew unlink pandoc && weavon setup --as-pandoc`).
- Report `filters` (the key written in `weavon.yaml`) instead of `lua-filters`
  when an untrusted project file lists `.lua` entries under `filters:`.
- Point unknown option errors in native mode to `weavon --help-all` and
  `weavon help convert` instead of `weavon --help`, and note in `weavon --help`
  that `--compat=pandoc` disables native options and subcommands.
- Point unknown input and output format errors in native mode to
  `weavon --list-input-formats` and `weavon --list-output-formats` alongside
  any near-match suggestion.
- Print the Weavon version for `weavon version` in native mode when no file
  named `version` exists in the working directory.
- Skip rendered sibling outputs (such as `.html` and `.docx` next to `.md`)
  when `weavon build .` walks a folder into a separate output directory, print
  a stderr notice naming each skipped file, and report real CLI options instead
  of `output-file` on batch output collisions.
- Protect existing untracked files from being overwritten or deleted by
  `weavon build` (and `--clean-output`) unless `--force` is passed. Generated
  outputs are recorded by SHA-256 in `.weavon-generated`; output folders made
  by v0.3.0 (marked with `.weavon-output` and holding no source files) are
  adopted once with a notice and recorded in `.weavon-generated` on the first
  build.
- `weavon build` removes the output of a source file that you deleted, and
  `--clean-output` also removes each recorded output that the build does not
  make. A file that changed after Weavon wrote it stays, and each refusal says
  whether Weavon did not write the file or the file changed. The next build
  records the outputs of an interrupted build, and no build writes through a
  symbolic link. `weavon build -o FILE` now stops with a hint to use
  `--output-dir`.

### Fixed

- Native `--sandbox` mode no longer gives a Lua filter the host working
  directory in `PANDOC_WRITER_OPTIONS.variables.curdir`. Compatibility mode
  still gives the working directory, as Pandoc 3.14 does.
- The ANSI writer writes deeply nested quotes in time linear in the depth,
  also when a div stands between two levels.
- The ANSI writer writes an empty line of a line block as a blank line, like Pandoc.
- The XenForo BBCode writer keeps the width of an image when the width is a whole percent.
- `--embed-resources` gives a file whose name starts with a dot, such as `.png`, the type of the text after the dot, as Pandoc does.
- A trusted book build now uses `SOURCE_DATE_EPOCH` for the document dates. Repeated PDF builds with the same input and date give the same bytes.
- `--resolve-citations` keeps every author of a work. An Open Library book with more than 100 authors gives an error, and Weavon does not write a lockfile that is too large to read again.
- Add `.csl` to a `--csl` value only when the whole value has no dot, as Pandoc does. Weavon then looks for that one name. For example, `dir` gives `dir.csl`, and `x.y/t` and `~/.config/dir` keep their names.
- Native diagnostics have no colour when `NO_COLOR` is set or `TERM` is `dumb`.
- The summary of `weavon build` counts the files or the book targets that did not start after a failure, and tells you to add `--keep-going`.
- `weavon watch` says `1 tracked file`, not `1 tracked files`.
- In compat mode, the DOCX, ODT, EPUB, PPTX and XLSX readers accept and refuse a damaged ZIP archive as Pandoc 3.14 does, with the same message and exit code. Examples are an archive with a wrong CRC, a wrong data descriptor or an unknown compression method. The size, entry and ratio limits apply in each mode.
- `weavon trust --list` marks a record `(changed)` when the file, a script,
  or a Lua file changed.
- Each path in `weavon.yaml` starts at the folder of the file, so
  `weavon trust` in a parent folder and a run in a subfolder find the same
  scripts.
- A filter with `type: json` in `weavon.yaml` runs as a JSON filter.
- The top-level `template` of a trusted `weavon.yaml` applies to a
  conversion.
- The top-level `css` of a trusted `weavon.yaml` applies to a conversion,
  as a path from the working folder and before each `--css` value. Inline
  CSS in `css` applies only to `weavon build`.
- `weavon trust FILE` and `--config FILE` stop with exit code 6 when the file
  is not a regular file. The search for a project file skips such a file
  with one warning, also when a symbolic link named `weavon.yaml` points to
  it.
- On Unix, a backslash in a folder name is a part of the name for the search
  for `weavon.yaml`, for its trust record, and for each path in the file.
- `weavon build` names `weavon trust` once when it stops after a change.
- A trusted `weavon.yaml` runs a filter or a `pdf-engine` that it names
  without a folder, such as `pandoc-crossref`, from the `PATH`. An update of
  the program needs no new `weavon trust`. A program that the `PATH` finds in
  the project folder needs its recorded hash, and the message for a changed
  program says to run `weavon trust`.
- A YAML error in `weavon.yaml` names the file at each position, for
  example `weavon.yaml:1:5: unterminated flow sequence`.
- `weavon diff` compares a deep chain of quotes, lists, or divs that each hold one block in time linear in the depth (#170).
- `weavon diff` keeps the images of both inputs in a DOCX or PDF redline. Before, it replaced each image with its description and warned "Could not fetch resource". An image that is only in the old document stays in the deleted text, and two images with the same name but different contents stay two images (#22).
- A text diff (`criticmarkup`, `html`, `markdown`, `json`) keeps the image paths of the inputs. Only an image whose path the old document uses for other bytes gets a name from its content hash. The same image bytes under two names are one image, not a change.
- `weavon diff` compares a deep tree that has other blocks beside the nested block at each level in time linear in the depth.
- The DOCX writer puts an empty paragraph between two tables that follow each other, as Pandoc does, so that Word does not join them into one table.
- The DOCX reader gives a horizontal rule only for a paragraph whose direct border is a bottom border and no other side, as Pandoc 3.14 does. A box border no longer adds a rule. At the start of the body, an empty paragraph with a run drops its rule.
- The DOCX reader keeps a `Definition Term` or `Definition` paragraph with no partner as a Div with the class `Definition-Term` or `Definition`, as Pandoc 3.14 does. Before, it wrote a plain paragraph or a definition list entry with no definition.
- With `+empty_paragraphs`, the DOCX reader drops the empty paragraphs at the start of the body, as Pandoc 3.14 does.
- The DOCX reader drops an empty paragraph while it reads, when the paragraph changes no output. A document with many empty paragraphs now uses much less memory.
- In native mode, the DOCX writer finds the type of an image from its bytes. A PNG, JPEG, WMF or EMF image named `image1.bin` or with a wrong extension stays in the document, and a WMF or EMF image gets the size of its header.
- In compat mode, the DOCX reader and writer give an image the type of its file extension, as Pandoc 3.14 does. An image named `image1.bin` or with no extension becomes an `application/octet-stream` part with the extension `.so`, and a file such as `.pdf` or `.txt` keeps its own type.
- The DOCX writer writes the media parts and their content types in the order of their source paths, as Pandoc 3.14 does.
- The DOCX reader escapes `%`, `#`, `&`, `$` and `_` in the text of a Word equation. A `%` no longer turns the rest of the equation into a TeX comment.
- The DOCX reader writes the TeX of a Word equation as Pandoc 3.14 writes it. This covers the spaces around signs, function names, styled runs, plain text runs, accents, delimiters, fractions, scripts, limits, matrices, equation arrays and the TeX name of each character. `tools/math-parity/omml_diff.py` compares 1,871 equations with Pandoc.
- In compat mode, the DOCX reader reads `word/styles.xml`, `word/numbering.xml`, `word/footnotes.xml`, `word/endnotes.xml` and `word/comments.xml` at these paths, as Pandoc 3.14 does. Notes keep their text when `word/_rels/document.xml.rels` is missing or broken.
- In compat mode, the DOCX reader takes the relationships of the main part from `word/_rels/` and resolves their targets against `word/`, as Pandoc 3.14 does.
- In compat mode, a `w:hyperlink` whose relationship is missing stays a link with an empty target, `w:anchor=""` gives the target `#`, and a `w:hyperlink` with neither attribute is dropped, as in Pandoc 3.14.
- In compat mode with `--track-changes=all`, the DOCX reader keeps the `comment-end` span of a comment that has no definition, as Pandoc 3.14 does.
- In compat mode, the DOCX reader moves the text of a paragraph whose mark `--track-changes` removes to the next paragraph that is not a heading, as Pandoc does. A heading keeps its own text, and text with no next paragraph is dropped.
- The DOCX reader gives an empty list item for an empty list paragraph, as Pandoc does. Before, it gave an item with an empty paragraph, or dropped the item when it was the first one.
- In compat mode with `--track-changes=all`, a heading gets no `paragraph-insertion` or `paragraph-deletion` span, as Pandoc does.
- The DOCX writer keeps each SVG image as SVG and adds a PNG copy for readers that cannot show SVG. In compat mode, `rsvg-convert` makes the copy with the `--dpi` value, as Pandoc 3.14 does. Native mode makes the copy with the built-in renderer.
- In compat mode, the DOCX writer reports each image that it cannot fetch and each SVG that `rsvg-convert` cannot convert in the order of Pandoc 3.14, and shows the error output of `rsvg-convert`.
- In native mode, the DOCX writer warns when it cannot convert an SVG image to PNG.
- The DOCX reader counts the first row as a header row when `w:tblLook` turns on `firstRow`, also when other rows have `w:tblHeader`. In compat mode only the value `1` turns it on, as in Pandoc 3.14.
- The DOCX reader takes the alignment of a table cell from the first paragraph of the cell, and the column alignment from the first row when the table has no body row, as Pandoc 3.14 does.
- Native DOCX output and `weavon diff` redlines with no reference document ask Word for its current layout rules (`compatibilityMode` 15). Word no longer opens them in compatibility mode. Compat mode output does not change.
- The DokuWiki reader reads deeply nested quotes in time that grows with the
  text, also when the lines of a quote have different depths. Before, the time
  grew with the square of the depth, so a deep quote could hang.
- The EPUB writer puts an image of the title into the package.
- The EPUB writer moves each image, each webtex formula and each raw HTML `img`, `video`, `audio` and `source` file into the package before it writes the chapters. The media files take numbers in the order that Pandoc 3.14 uses. An image in a note takes its number at the note reference.
- In EPUB, a webtex formula becomes an image in a `math` span, as in Pandoc 3.14.
- In compat mode, a local file with no known type keeps the extension of its source, for example `file6.yaml`, or gets no extension.
- In compat mode, an EPUB chapter with a script has no `scripted` property, as in Pandoc 3.14. A native EPUB keeps the property, because EPUB 3 requires it.
- In native mode, an EPUB made under the `C` or `POSIX` locale, for example on a GitHub runner with `LANG=C.UTF-8`, gets the language `en-US`, not `C`. The `lang` metadata still comes first.
- In native mode, an EPUB of a document with no title gets a `dc:title` and navigation text. The name is the source file name without its extension, or `UNTITLED` for standard input.
- In native mode, the EPUB writer adds no empty or title heading before content that has no heading of its own. An EPUB to Markdown to EPUB round trip no longer adds a heading.
- In native mode, a notes section of an HTML page or an EPUB chapter gets the first free identifier `footnotes-N` when a heading or a different element already has its identifier. This applies to `footnotes` and to the numbered identifiers such as `footnotes-2`. A link to `#footnotes` still goes to the heading.
- The Haddock writer keeps the `>` lines of the empty lines at the end of a
  code block, as Pandoc does.
- The Haddock writer puts blank lines in lists as Pandoc does. A list is tight
  only when each item is empty or starts with plain text, and a blank line
  follows an item that does not end with plain text. A raw `haddock` block
  joins the next block as plain text does.
- The Haddock writer writes the label of a link as plain text, without its
  formatting, as Pandoc does. For example, an emphasized label `a` is `a`, not
  `/a/`.
- The Haddock writer drops the label of a link only when the label is the
  URL as one word and the URL is a valid URI, as Pandoc does. It keeps the
  label of a link to a relative path, to an unknown scheme, or to a URL with
  a space (#164).
- The notices name musl, the C library of the static Linux programs, and its
  licence text is now in each release archive from the repository. The
  `julia.xml` syntax definition now names its author, Timothy E. Holy.
- Say why a DOCX, PPTX, XLSX, ODT or EPUB file is refused when it is cut off, protected by a password, or uses an external XML entity, and say what to do (#22). Compat mode keeps the Pandoc 3.14 messages, and a cut-off file now gets the same message as in Pandoc 3.14.
- Refuse an FB2, JATS, DocBook, OPML, EndNote XML or Pandoc XML file that uses an external XML entity, and say why. A `--reference-doc` file gets the same named refusals as an input file.
- A Word, Excel or PowerPoint 97-2003 file with an encrypted object inside it gets the refusal for a legacy binary Office file. Only the two encryption streams of the root storage make a file password-protected.
- Refuse an EPUB chapter that uses an external XML entity, as for each other XML part of the file.
- Skip the internal DTD subset of an HTML DOCTYPE in native mode, so that its end no longer shows as text. Compat mode keeps the Pandoc 3.14 output.
- The HTML and EPUB writers pick `img`, `video`, `audio` or `embed` for an image from the type of its file extension, as Pandoc 3.14 does. For example, `a.pdf` and `a.so` give `embed`, and `a.yaml` and `a.heic` give `img`.
- The EPUB writer gives an image with no description an empty `alt` attribute.
- In compat mode, the EPUB and ODT writers name each media file from the type of its source extension, for example `file0.so` for an image named `image.bin`.
- `weavon mcp` picks the input format as the command line does. It uses the `from` argument first, then the file extension, then the content. A text file named `.docx` no longer converts as Markdown.
- The library functions `convert_bytes` and `read_bytes` use the same rule in native mode, so the file extension of `source_name` counts.
- A legacy binary Office file (`.doc`, `.xls`, `.ppt`) gets a refusal that names the file type and the program that saves it in a format that Weavon reads. In native mode, a `.doc` file that holds HTML or RTF converts.
- Compat mode maps the extensions `.doc`, `.xls`, `.odp`, `.ods`, `.odf`, `.djvu`, `.zip` and `.lhs` as Pandoc 3.14 does, and treats `.0` as an unknown extension. The input and output errors for the format `doc` match.
- Write a Jira link that has no text as its bare target, as Pandoc does (#145).
- The LaTeX reader numbers a `\ref` to a `table` float as Pandoc does. The float adds one to the table count for each table in it, and its label gets the last number. A `table` float with no table gives its label no number.
- The LaTeX reader numbers a theorem with a shared counter as Pandoc does. The count goes up only when the shared name is a theorem at the time of use. Otherwise each number is 1, for example with `\newtheorem{thm}[table]{Theorem}`.
- The LaTeX reader reads text inside many open citations in time linear in the length of the text (#173).
- The LaTeX reader reads more arXiv papers as Pandoc does. Delimited `\def` parameters, group words in definitions, `\hskip` and `\vskip` glue, and `\includegraphics` options follow the Pandoc rules. A definition that a line end, a comment or the end of the input cuts gives the same result as in Pandoc. Package files are read in their own pass. A failed item of the preamble is skipped.
- The LaTeX reader reads an unknown command as Pandoc does. Overlays such as `<1>` and options in brackets can come in any order, and an option takes the spaces, the line end and the comments after it, so `\foo[x] {o}` gives no text. A `\bgroup` that closes in its paragraph gives a span, also when a macro gives the `\egroup` that closes it. A flag command such as `\footrue` after an unknown command at the start of a block is raw text, so it does not set the flag. In the arguments and the options of a command, only `{` and `}` are braces, so `\foo{a\endgroup b}` and `\section[{\endgroup]}]{a}` read as in Pandoc.
- The LaTeX reader reads URLs, text arguments and options as Pandoc does. `\url`, `\href` and `\nolinkurl` keep control words such as `\relax` and drop the `\` only before `#$%&\^_~{}`. A group word such as `\begingroup` in place of the `{` of `\url`, `\label` or `\SI` stops the document. The option text of `\cite`, `\item`, a theorem and a proof ends at a stray `}` or a blank line. In an option, a `{` that no `}` closes is plain text, and an unknown command has no option when no `]` ends it. A `\caption` with no caption gives the error of Pandoc. In raw TeX, a space comes between a control word from a macro and a letter after it.
- The LaTeX reader finds the close of a group word such as `\begingroup` from a macro with one lookup. Before, it scanned the rest of the input for each group word, so the time for a paragraph of `\href` links whose macro opens a group grew with the square of the number of links.
- With `--verbose`, the LaTeX reader reports each command that it skips with the text, the position and the count of Pandoc. This includes the group words such as `\bgroup`, and the `\bgroup ` and `\egroup ` that Pandoc puts around a user environment. With `+raw_tex`, these commands give the same raw TeX as in Pandoc.
- The warning for a package file that does not parse is `Parsing include file NAME failed at POSITION`, as in Pandoc.
- The man reader reports an include file that is not UTF-8 with `Could not load include file`, as Pandoc does.
- The LaTeX reader numbers a `\ref` to a section, a figure, or a theorem as Pandoc does. A `\section` has one more level after the first `\chapter` or `\chapter*`, a `\part` sets each counter to 0 and gives an empty number, and the figure count belongs to the chapter number.
- The built-in LaTeX template in native mode now includes the abstract when the document has no title.
- `weavon lint` finds cross-reference targets in up to 4,096 book chapters. When it cannot read a chapter, it reports `I_BOOK_SCAN` with the number of such chapters and the name of the first one.
- `weavon lint` takes the link targets of the other chapters of a book only for an input that `weavon.yaml` lists as a chapter. Before, a file outside the chapter list could link to a target in a chapter without a `W005` finding. `weavon lint --help` now lists `--config` and `--no-config`.
- `weavon setup --help` names the `office` font pack. `weavon audit --help` says that the report gives a line and column only when the reader records the source location, and that some readers, for example JSON, record none.
- On weavon.org, each size and speed figure names the release that it measures, and the feed and `llms.txt` no longer give the features of v0.3.0 to a later release. On a narrow screen, the navigation bar shows the link of the current page.
- The `weavon` program compiles each LPeg pattern of nested captures that
  Pandoc 3.14 compiles.
- A Lua filter can assign any value to a field of `pandoc.WriterOptions` or `pandoc.ReaderOptions`. Weavon parses the value when a function uses the options, as Pandoc does.
- A wrong value that the filter corrects before `pandoc.write` gives no error.
- A wrong value that stays gives the error text of Pandoc at `pandoc.write`, `pandoc.read`, `tostring`, or a copy of the options.
- An assignment of `nil` gives the field its earlier value again.
- A `template` value that is not a template gives no template, as in Pandoc.
- A Lua filter can read a table field of the options and change it, for example `options.variables.title = 'T'`. The next `pandoc.write`, `pandoc.read`, `tostring`, or copy of the options uses the changed table, as in Pandoc.
- Lua filters accept the short option names that Pandoc accepts, for example `pandoc.write(doc, 'markdown', {wrap_text = 'none'})`. These are the short names:
  - `auto`, `none`, and `preserve` for `wrap_text`
  - `part`, `chapter`, `section`, and `default` for `top_level_division`
  - `block`, `section`, and `document` for `reference_location`
  - `accept`, `reject`, and `all` for `track_changes`
- A wrong `html_math_method` in a Lua filter gives the error text of Pandoc, which shows the value as JSON.
- A Lua state that `weavon build` uses again for the next document now
  starts with a new random seed, the default settings of the garbage
  collector and no file of the earlier document. A filter that uses the
  `debug` library, changes the hook or changes the locale gets a new state
  for the next document.
- A Lua filter that changes the locale no longer changes the locale of the
  next document. This includes each category of the locale, a filter that
  fails, and a change in a finalizer.
- A Lua filter that `weavon build` runs on more than one document now has
  `warn`, `pandoc.read`, `pandoc.write`, `pandoc.utils.citeproc`,
  `pandoc.template.compile`, the system functions, `pandoc.pipe` and
  `pandoc.path.exists` for each document. Each document starts with the
  `Lua warning` text off.
- With `--sandbox`, `os.clock` gives 0.0 when the host has no processor
  clock, and `os.tmpname` takes its folder only from the host.
- With `--sandbox`, `os.date` keeps each byte of the format, gives a table
  only for the format `*t`, and raises the error of the C library as a
  string, as in Pandoc 3.14.
- A finalizer that runs at the end of a Lua filter, reader or writer can
  call the functions of `pandoc`, as in Pandoc 3.14.
- An `init.lua` file in the data folder that holds a NUL byte, for example
  a compiled Lua chunk, now runs, as in Pandoc 3.14.
- `pandoc.json.encode` and `pandoc.json.decode` now work for each element
  within the nesting limit, also for nested tables and definition lists,
  as in Pandoc 3.14.
- `pandoc.cli.repl` returns one `nil` when it runs no line, as Pandoc does.
- In native mode with `--sandbox`, a Lua script has `pandoc.system.cputime`.
  It reads the same processor clock as `os.clock`.
- The Markdown reader reads a line of links or images whose `<` destination
  has no `>` in time that grows with the line. Before, each link scanned the
  rest of the line again, so a long line of `![a](<` could hang.
- Native Markdown output keeps identifiers that contain spaces or punctuation such as `|`. It writes these identifiers in quotes.
- Write a Markua span in backticks also when it has no identifier, class, or attribute, as Pandoc 3.14 does. Before, Weavon wrote only the content of such a span.
- `\mathop` accepts a base with a box, a fraction, a root or a `\left` and
  `\right` pair, as in `$\mathop{\boxed{x}}\limits_n$`. The embedded PDF
  engine and the SVG math renderer show the base with its limits, and no
  longer show the TeX text. The MathML, OMML, Typst, eqn and StarMath
  writers give the output of Pandoc 3.14 (#159).
- The OMML, Typst, eqn and StarMath writers write an empty function name
  with scripts, as in `$\mathop{}_n$`, as Pandoc 3.14 does.
- `weavon mcp` refuses a tool call that is larger than the memory limit of a child before the parent copies the call for the child, so the parent needs less memory for that call.
- `weavon mcp` converts a long DOCX file that it refused before with "DOCX XML DOM allocation exceeded limit". The XML limit is now a memory budget for each document, `ConversionLimits::max_xml_memory`, and not a node count for each part. A reader charges each XML element, attribute and text node at its size in memory, and all parts of one document share the budget. The budget is 1 GiB on the command line, 16 MiB in `weavon server` and 4 times `--max-input` in `weavon mcp`.
- `weavon mcp` sends a response that is larger than 16 MiB. The response limit is now 12 times `--max-input` and 1 MiB, so a response holds an output of the largest size.
- The `resolve_citations` tool of `weavon mcp` refuses an inline `bibliography` that is larger than the input limit, as the other tools refuse a larger document.
- A DOCX file whose styles, numbering, notes, comments or relationships go past the XML budget gets the budget refusal. Before, Weavon left out that part without a message.
- `weavon mcp` reads a password-protected DOCX, PPTX, XLSX, ODT or EPUB file with the reader of its extension when the call has no `from`. Before, it read the file as Markdown and refused it as binary data, and now it says that the file is encrypted.
- The MediaWiki writer writes no blank line inside a div whose blocks write
  no text, and an empty raw `mediawiki` or `html` block adds no line, as
  Pandoc does (#165).
- The MediaWiki writer puts blank lines as Pandoc does after a line break at
  the end of a paragraph, around an empty paragraph in a quote or a div, and
  around a raw block that holds only newlines.
- The MediaWiki writer writes a list as HTML when an item is not empty, one
  paragraph, one list, or one paragraph and one list, as Pandoc does. The
  same rule applies to each definition of a definition list.
- In a MediaWiki list item, a nested list or definition list starts on the
  line of the item marker. In an HTML list item, a line block is a paragraph,
  a rule has blank lines around it, and a list has a blank line after it.
- The MediaWiki reader reads deeply nested tables in time that grows with the
  text, also when a cell holds many links. Before, the time grew with the
  nesting depth times the text of a cell, so a deep table around a long text
  could hang.
- The CGI program runs the conversion in a child process with a memory limit. A conversion above the limit gets HTTP 413 with a named error. When the child process fails, the CGI program writes the cause to the log of the web server.
- `weavon mcp` runs each call of a document tool in a child process with a memory limit. A call above the limit gets a named tool error, and the session continues. `--max-memory MIB` sets the limit.
- `weavon server` runs each conversion in a child process with a memory limit. A conversion above the limit gets HTTP 413 with a named error, and the server continues with the next request. `--max-memory MIB` sets the limit.
- `/healthz` of `weavon server` gives HTTP 503 when no conversion process can start, for example after an upgrade moved the program. The server log names each process that did not start.
- The file type of each extension is the type that Pandoc 3.14 gives, for 1,151 extensions. For example, `a.diff` is `text/x-diff`, and `a.yaml` and `a.heic` have no known type, as in Pandoc. The type sets the HTML element of an image, the data URI of `--embed-resources`, and the media names of EPUB, ODT and DOCX.
- The Muse reader reads directives as Pandoc 3.14 does. A value continues on the next lines up to a blank line or the next `#` line, a name can be empty or hold `-`, and directives must start on the first line.
- A bad Muse directive, such as `#` alone or `#title` with no value, stops with the parse error of Pandoc 3.14, with the file name and the line in that file.
- A Muse table cell ends at one to three bars with white space before them and white space or the line end after them, as in Pandoc 3.14. A row with leading spaces now starts with an empty cell, and each header row goes to the table head.
- A Muse anchor such as `#top` starts only in the first column of a source line. Anchors now work in `<quote>`, `<verse>` and `<right>` blocks and on the later lines of a footnote or a heading, and an indented `#name` stays text.
- Muse white space is a space or a tab, as in Pandoc 3.14. A wide space such as U+3000 stays in the text, and a note definition needs a space or a tab after its number.
- The Muse reader reads `<div>` regions as divs, with their `id`, `class` and other attributes, as in Pandoc 3.14.
- A Muse region needs a close tag with the same indent. A region without one is text. Inside a region or a list, `* text` is not a heading, and indented text is not a quote.
- A note line inside a Muse region is text.
- The Muse writer writes no blank line inside an empty code block, as Pandoc
  does (#163).
- The Muse reader reads `<class>` tags as spans with classes and `<math>` tags as inline math.
- The Muse reader splits `<verbatim>` text into words, and the text of a bare link such as `[[a b]]` is one word, as in Pandoc.
- A Muse table cell keeps a `|` that is inside closed markup, such as `<verbatim>a | b</verbatim>` or `[[a | b]]`.
- In the Muse reader, `<verbatim>`, `<code>` and `<math>` run to their close tag across blank lines and blocks, and `<class>` runs to its close tag across lines, as in Pandoc 3.14.
- In compat mode, a Muse `<verbatim>`, `<code>`, `<math>` or `<class>` tag without a close tag gives the parse error of Pandoc. Native mode keeps the tag as text.
- A Muse comment line or `<comment>` tag ends a paragraph.
- The Org reader reads a deep list as fast as before #91 again. Since #91 it
  checked each line of a list item for a keyword block at each list level.
- The PDF reader reads a `/Differences` glyph name that joins `uni` names with underscores, such as `uni0066_uni0069`, as the text of each part (`fi`), as the Adobe Glyph List specification describes (#116).
- Copy each list marker and footnote number of a PDF before its text, so a copied list reads `• item` and not `item •`.
- Give each footnote of a tagged PDF a unique ID in the structure ID tree, as PDF/UA-1 requires for each `Note` element.
- A PPTX `--reference-doc` with no presentation part is joined with the default deck, as in Pandoc 3.14. Each part of the reference replaces the default part with the same path, and each layout gets the warning that Pandoc gives.
- The warnings for the layouts that a PPTX reference lacks come in the order of Pandoc 3.14.
- A PPTX reference whose relationships name a missing part, such as `docProps/custom.xml`, converts. Before, the conversion stopped with an error.
- A PPTX reference keeps only the extra entries that Pandoc keeps. These are themes, layouts, `ppt/media/image*` files and fonts. Each kept entry gets the content type that Pandoc gives it, and images get one type for each extension.
- `weavon.compat.convert_file` with no `format` picks the reader from the file extension with the table of the `weavon` command. For example, `page.1` is read as man, `a.lhs` as literate Haskell Markdown, and `a.ctx` as ConTeXt.
- `weavon.compat.convert_file` refuses a format with no reader, such as `pdf` or `doc`, with the message of Pandoc 3.14, and does not try to decode the file first.
- The reStructuredText writer writes the fields of an image in the same order as Pandoc. `:class:` or `:align:` comes before `:name:`.
- In a figure, the classes of the image go to `:figclass:`, as in Pandoc. The classes `align-left`, `align-center`, and `align-right` give `:align:`.
- `pandoc.write` gives reStructuredText with no final newline after a link target, an image size, `:name:`, or `:target:`, as Pandoc does. The program output still ends with a newline.
- The reStructuredText writer puts the blank lines of Pandoc around the body in a template and between blocks after a plain block or a raw reStructuredText block.
- The reStructuredText writer drops the title div of a generic admonition, as Pandoc does.
- The reStructuredText writer puts a blank line after the marker of a list item or a note when its first block starts with one, as Pandoc does.
- The reStructuredText writer puts an empty comment before a block quote that follows a table, a raw block or a figure.
- The reStructuredText writer starts a figure without an image with a blank line, as it does for a div.
- The reStructuredText writer gives a container header the width of Pandoc in a table cell, and breaks a long class list to the next line as Pandoc does.
- In compatibility mode, `weavon server` answers a request that runs past its time limit with `503`, as Pandoc 3.14 does. It answered `504` before. The native interface still answers `504`.
- `weavon setup pandoc` and `weavon doctor` no longer use a relative `PATH` entry, such as `.`, so a file in the working folder cannot become the target of the `pandoc` link. The link also never points to a copy of `weavon` with the same bytes in another folder.
- `weavon setup pandoc` refuses a folder at the `pandoc` name and changes nothing.
- `weavon setup --unlink` no longer makes the folder `~/.local/bin` when it has no link to remove.
- `install.sh --uninstall` also restores a saved `pandoc` link whose target is gone.
- A Lua filter, a JSON filter, an include, a cross-reference or `--clean` that adds, removes or moves blocks no longer gives a node the source range of another node. Before, `weavon audit`, `--loss-report`, the PDF math warnings, `weavon lint` and `weavon lsp` could give the exact range of a different node of the same kind. Now each node keeps the range of its own source text, and a node that a step adds has no range of its own. `weavon lint` also keeps the exact ranges of the main file after an include.
- Place an inline SVG image on the text baseline that its root element states
  with `vertical-align`, as MathJax does for a formula, instead of applying
  the default drop of an image.
- Draw a `<symbol>` that an SVG `<use>` element references, in embedded PDF
  output and in SVG images that Weavon rasterizes to PNG. The `width` and
  `height` of the `<use>` element set the size of the symbol, or the symbol
  fills the current viewport when they are missing, and the `viewBox` of the
  symbol maps into that size. Before, the symbol was left out, so the icons
  of an SVG sprite did not appear.
- The Texinfo writer puts a blank line between `@item` or `@quotation` and a
  `@verbatim` code block, and keeps the blank line after a code block, a rule,
  a list or a table at the end of a quotation, a div or a note, as Pandoc
  does.
- A filter, a custom reader or writer, or a PDF engine that only the command
  line names runs after `weavon trust` as in a folder with no trusted
  `weavon.yaml`. For example, `weavon --filter ./mine.sh doc.md` runs
  `./mine.sh`.
- On macOS, an access control list entry that only the children of a folder
  inherit no longer makes `weavon trust` refuse the folder.
- On Linux, an action in brackets in `/etc/nsswitch.conf`, such as
  `[NOTFOUND=return]`, and the source `usrfiles` no longer hide your private
  group from the check of a trusted program.
- Write a Typst link whose text is its own target with no body, as Pandoc does. Native mode keeps the body of a link to a label, because Typst needs it (#144).
- The DokuWiki reader reads quotes as Pandoc does. Quote text is inline text,
  so a heading, a list, or a table rule in a quote stays text. Bold, italic, a
  link, or a footnote that a line leaves open continues on the next lines, and
  a `<code>` or `<file>` tag at the start of a quote line gives a code block.
- The DokuWiki reader pairs `**`, `//`, and `__` as Pandoc does. A mark after
  a space or a tab does not close the open mark of its kind.
- The DokuWiki reader ends a paragraph at a closed `<code>` or `<file>` tag
  inside a line, and reads footnote text as one paragraph, as Pandoc does.
- The MediaWiki reader reads a closed `<pre>`, `<source>`, `<syntaxhighlight>`,
  or `<blockquote>` tag inside a one-line table cell or a link label as a
  block, as Pandoc does.
- The DokuWiki, ZimWiki, XWiki and Jira writers keep the text of a raw block
  as Pandoc does, also when the block is empty or ends with newlines, in a
  list item, and in a quote.
- Store and reuse the parsed document of `weavon build` on Windows when the document includes a file with `x_include`. Before, the build parsed the document again on each run.
- On Windows, `os.clock` and `pandoc.system.cputime` in a Lua script give
  the processor time of the process. Before, they gave the time since the
  start of the process.
- With `--sandbox`, `os.clock` reads the same processor clock as without
  `--sandbox`.
- The plain, Markdown, reStructuredText, Org, AsciiDoc, Djot, Typst, Textile, txt2tags, Haddock, Vimdoc, Muse, ConTeXt and BBCode writers lay out the body in parts while they write it, so a long document needs much less memory.
- The native writer prints the document one top-level block at a time. It needs much less memory and is faster.
- A standalone document with a long body needs much less memory. The template lays out the body in parts, and the Markdown, plain and reStructuredText writers add each top-level block when it is ready.
- Standalone HTML and LaTeX output is faster and needs much less memory. The template and the body are laid out in one pass.
- The program frees the layout memory of a long document while it writes, so man and ms output also needs less memory.
- The man, ms, reStructuredText, Org, Djot, Typst, Textile, Muse, Haddock and Vimdoc writers are faster. They copy a word only when its text changes.

### Removed

- Remove `weavon_docx::omml_xml_to_tex`. Use `weavon_archive::omml::omml_element_to_tex` to convert a parsed `m:oMath` element to TeX.
- `--trust-config` is removed. Run `weavon trust` in the project, or pass
  `--config PATH` to trust one file for one run. A run with `--trust-config`
  stops with a message that names both.
- The library function `weavon_html::shared::is_html5_attribute_name` is
  removed. Use `weavon_html::shared::is_html5_attribute`. It also accepts a
  name that starts with `data-` or `aria-` and a name with a `:`.
- The library function `weavon_html::shared::show_double` is removed. It had
  no caller. Use `weavon_ast::json::show_double` to write a number as
  Pandoc does.

### Added

- Compare conversion time and memory use for each workload on the Overview page.
- Select a format with the paper deck or the ruler. Scroll through the document models or use the keyboard to explore each feature.
- `weavon audit` and `--loss-report` give one `W_PDF_MATH_FALLBACK` event for each formula that the embedded PDF engine cannot typeset. The event has the category `math`, the full TeX of the formula as its subject, and the node path of the formula. When the reader records the span of the formula, the event also has the exact source range of that occurrence. Otherwise the event has the approximate range of the nearest enclosing node with a recorded span, or no location (#166).
- Add `weavon_core::Context::emit_node_diagnostic` and `Context::diagnostic_node`, so that a writer warning can name the node that it is about. `Context::truncate_diagnostics` keeps the first diagnostics with their nodes and removes the others. `weavon::audit::fold_context_messages` gives the event of such a warning the node path, the node kind and, for math, the TeX. `weavon_core::SourceMap::map_reader_span` maps a recorded node span to a file span.
- `weavon` with no arguments in a terminal shows a greeting under the help, with a command that converts a file and a command that shows the help of `convert`. Later runs show a short greeting at once.
- A long native conversion, `weavon build` of files or book targets, `weavon watch` and `weavon setup --fonts` draw their progress on standard error in a terminal. Pipes, files, `--quiet`, JSON diagnostics, compat mode, `NO_COLOR`, `TERM=dumb`, `CI` and `WEAVON_MOTION=off` get no drawing, and neither does a conversion with a Lua script or with input typed on the terminal.
- The greeting and the progress display show a folded page. In `weavon watch`, the page can nod, blush briefly or fall asleep while it waits for a change. The page uses the Iris colours on a dark terminal and the Apricot colours on a light one, when `COLORFGBG` names the background. `WEAVON_THEME=iris` or `WEAVON_THEME=apricot` chooses the colours, with a variant of each for the other kind of background. The text keeps the colours of the terminal.
- The Rust type `weavon::config::ExtendedConfig` holds the settings of a
  project file. Its `base` field is the `ResolvedConfig` of 0.3.0, and its
  other fields hold `pdf-preset`, `pdf-standard`, `pdf-fallback`, and
  `docx-live-fields`. `ProjectFile::parse` and `DataConfig::into_config`
  return it, and `ExtendedConfig::split` divides it into data and the
  settings that need trust.
- A program that uses `weavon::config` of 0.3.0 builds without a change.
  `ResolvedConfig` has the fields and types of 0.3.0, and
  `unsafe_keys_present`, `restrict_book_targets`, `discover_config_path`,
  `UNSAFE_KEYS`, `RAW_TEMPLATE_KEYS`, and `EMBEDDED_PDF_ENGINE` work as in
  0.3.0. `unsafe_keys_present` also names each key that needs trust in this
  release, and `discover_config` gives the skipped file names of the search.
- `weavon-archive` adds `XmlBudget`, `XmlParseError` and `ArchiveOpenError`. `XmlBudget` holds the XML limits, the shared XML memory count and the external entity policy of one document. `Archive::open_in_mode` returns `ArchiveOpenError`. `XmlLimits`, `XmlError`, `ArchiveError`, `DEFAULT_MAX_DOM_NODES` and `DEFAULT_MAX_DOM_BYTES` keep their 0.3.0 form, so a program that uses them builds without a change. The XML and archive limits do not change.
- Add `GOVERNANCE.md` with the roles, the decision rules, and the maintainer rules of the project.
- Add the response times for a private vulnerability report to `SECURITY.md`.
- Add `tools/roundtrip/run.py`, which scores the round trip of DOCX, ODT, EPUB, HTML, LaTeX, and Markdown files through Markdown. A nightly workflow fails when a score is lower or a conversion fails more often than in the stored baseline.
- Each format has 100 inputs. HTML, LaTeX, and Markdown use only repository files. DOCX uses 13 repository files, ODT 10, and EPUB 9, and synthetic documents fill the rest. The baseline gives the scores of the two kinds of input apart.
- `weavon help licenses` (also `weavon licenses`) prints the licence of
  Weavon and the SPDX licence of each third-party crate, work and font pack.
  The program holds the list, so the command works offline. `--json` prints
  the same list as JSON. The last line names the folder of the full licence
  texts when a package installed them next to the program, and else their
  page for this version.
- `weavon mcp --max-input MIB` sets the largest input document in mebibytes, for a file path and for inline input. The default value is 64. The output limit is 2 times this value, and a package can unpack to 4 times this value. A message can be 6 times this value and 1 MiB, and a larger message gets an error reply. The library gives this profile as `ConversionLimits::local_server`.
- `--max-memory MIB` sets a memory limit for one conversion in native mode. Above the limit, Weavon writes a named error, exits with code 251 and writes no output file.
- `weavon setup --fonts office` installs open fonts in place of Calibri, Cambria, Arial, Times New Roman, Courier New, Georgia, and Segoe UI. The open fonts are Carlito, Caladea, Liberation Sans, Liberation Serif, Liberation Mono, Gelasio, and Selawik.
- The widths of some pairs differ. In the Regular face, Carlito has the widths of Calibri in 961 of 1,000 test strings, Caladea has the widths of Cambria in 411, and Gelasio has the widths of Georgia in 783. The three Liberation fonts are equal in all 1,000 strings. Selawik has no measurement, because no Segoe UI file was available. `tools/fonts/README.md` gives the measurements.
- A Word to PDF conversion uses the installed open font of the Word body font, with its bold face. Install these fonts with `weavon setup --fonts office`.
- A Word to PDF conversion gives `W_FONT_SUBSTITUTED` for each font of the Word file that the PDF does not use. A font whose open font the PDF uses gives no warning. The check compares font names, not character widths.
- `W_PAGE_COUNT_DRIFT` is an `info` diagnostic. It shows when the PDF page count differs from the count in the Word file.
- A second `mainfont` file with a bold face gives the bold text of the embedded PDF engine.
- Python `compat.convert_text` and `compat.convert_file` accept `--reference-doc=FILE` for DOCX, ODT, and PPTX.
- C callers can pass reference document bytes to `weavon_convert_with_reference_doc`.
- Add seven tested recipes in `docs/recipes/` with their scripts, Lua filters, and defaults files in `tools/recipes/`. The recipes are a hot folder that converts each new file once also after a restart, device profiles, code tangle with a drift check, an RSS digest, an XLSX account workbook and a reconciliation report, writing tools, and clipboard and calendar tools. The workflow `recipes.yml` runs the test of each recipe on each release tag.
- New crate `weavon-scene`. It holds the layout model of a Word source document (stories, sections, styles, runs and drawings) and joins it to the document tree.
- New crate `weavon-align`. It links each block of a document that a filter changed to the source block that it comes from, with the source format and place of the block.
- Add `weavon setup pandoc`, which makes a `pandoc` link to Weavon, and `weavon setup pandoc --undo`, which removes the link. Without `--dir`, the link goes next to `weavon`, or next to the `pandoc` that comes first on the `PATH` when that folder is writable. The old options `--as-pandoc` and `--unlink` keep their old folder, and they still refuse another program at the `pandoc` name. `--as-pandoc --force` renames that program to `pandoc.weavon-saved`.
- Add the weavon.org proof page. It links each conformance, speed, and memory number to its result file and to the command that writes it, shows the Word, W3C internationalization, veraPDF, and visual checks as pending until their receipt files exist, and lists the rules of the four code homes. The site build stops when a number on the page has no receipt.
- Add `weavon_ast::source::SourceMap::follow`, which moves the entries of a source map from a tree to a changed copy of that tree. `NodeRef` now implements `PartialEq`.
- `weavon::render_terminal` and `LossReport::render_terminal` give the text
  form as a `TerminalText`, which holds no control character other than its
  color codes.
- Add the `Validate` workflow. It converts each input of `tools/validate/inputs.txt` to PDF or EPUB. veraPDF checks each PDF against PDF/A-2u and PDF/UA-1, and EPUBCheck checks each EPUB.
- The job fails when a conversion fails, when a checker gives no result, when an output has no record for one of its profiles, or when an output breaks a standard that it claims. Each EPUB claims EPUB. A PDF claims each standard of its `--pdf-standard` option and each standard that its XMP metadata declares, so a PDF with no `--pdf-standard` option claims PDF/A-2u and PDF/UA-1 by default. A violation of a standard that the output does not claim does not fail the job. The receipt `bench/verapdf/result.json` records each violation.
- The visual gate fails on a missing glyph, and on a page that changes when a `--pdf-standard` option is added. A change of one 8x8 pixel tile, for example one deleted word, is enough to fail. The receipts are a workflow artifact.
- Add `plugins/vim-weavon`, a Vim plugin in traditional Vimscript that mirrors
  `plugins/weavon.nvim` with buffer conversion, PDF export, lint findings as
  signs and quickfix entries, Markdown formatting, and redlines.
- Let `g:weavon_pdf_args` pass PDF styling options such as
  `-V pdf-css=print.css` and `--pdf-preset` to every PDF conversion. The
  plugin keeps the embedded engine and ignores `--pdf-engine` in that list.

### Changed

- `weavon_citeproc::output::stringify` is now a re-export of `weavon_core::shared::stringify` and returns `Text` in place of `String`. Call `into_string()` where a `String` is necessary.
- `weavon_convert_ex` checks cancellation and time limits during CSV and TSV reading, HTML output, and PDF paragraph layout.
- A Word document converted to PDF in native mode keeps the page size, the margins and the columns of its first section. Each paragraph and heading keeps its space before and after, its alignment, its line spacing, its font size, its colour and its bold and italic, also after a Lua filter edits its text. Each paragraph also keeps its indents. A page break before or after the text of a paragraph, and a section that starts a new page, start a new PDF page. The PDF has page numbers only when a header or a footer of the Word file has a `PAGE` field. A variable or a style sheet that sets the page still wins.
- A stored conformance result of a unit with `oracle_data` keeps only a digest of its output. The digest is the SHA-256 and the length, and for a ZIP archive also the SHA-256 of each entry. So the repository holds no part of the GPL data files of Pandoc. `weavon-harness record` writes this form, and the record check of the harness fails on a stored result in the other form. `weavon-harness show` runs Pandoc again to print the expected output.
- The cases `fodt-empty`, `fodt-title` and `fodt-many` of `templates/defaults` are in the conformance suite again (`I-TPL-05`).
- Without Pandoc, `cargo test` checks that the skipped units are exactly the units whose cases name `oracle_data`. With Pandoc, a unit that passes without its data files fails. The read unit of such a case gets no data file, so it runs without Pandoc.
- The conformance harness compares the DOCX, ODT, FODT, PPTX and EPUB units that need a data file of Pandoc. A case names the files in `oracle_data`, and `weavon-harness run` gets them from Pandoc at run time. Each unit sees only the files that it names. `spec/inventory/oracle.json` declares the SHA-256 of each data file, so any build of the declared Pandoc version can give them, for example the Linux build in CI. Without Pandoc, `weavon-harness run` fails on these units, and `cargo test` names them and passes.
- `cargo test` and `weavon-harness run --baseline` use one rule. Each unit of the baseline passes, and each unit of the suite runs and gives a result against a current oracle record. `--matrix` needs `--baseline`, and the matrix records the regression count.
- The record check of the harness compares the stored fingerprint of each conformance unit with the fingerprint of its case. It also fails on an unlisted JSON file in `spec/`, on a nested `oracle` label and on a hidden label line.
- In native mode, the LaTeX reader reads on where Pandoc stops with a parse error, as LaTeX does. An open group ends at the end of its environment, a stray closer is skipped, `\global` and `\long` prefixes apply, `\input` takes a name without braces, glue can be a register such as `\baselineskip`, and a `\def` reads on past a comment or a line end. A package that loops is dropped, and a call of a package macro that calls itself gives no text.
- The Linux x86_64 program is smaller. Its release build now turns on the LLVM machine outliner, which moves repeated machine code into shared functions.
- The release job checks each archive and package against its `.sha256` file and `SHA256SUMS.txt` before it uploads them. A missing, extra, or changed file stops the release.
- `weavon server` in native mode omits `Access-Control-Allow-Origin` by default and refuses cross-origin `OPTIONS` preflight requests with HTTP 403. Pass `--cors-allow-origin=ORIGIN` (repeatable, comma-separated, or `*`) to allow browser origins. Compat mode (`--compat=pandoc`, `pandoc-server`, and CGI) keeps the Pandoc wildcard CORS behaviour.
- Record the server matrix again against the current Pandoc oracle. The site counts the parity groups and contract cases that pass apart from those with deliberate differences, and states the time limit of the run and the units that the oracle could not answer (#151).
- `weavon setup pandoc` renames another program at the `pandoc` name to `pandoc.weavon-saved` before it makes the link, and `--undo` renames it back with the same bytes. When `pandoc.weavon-saved` already exists, the command changes nothing and exits with code 4.
- `weavon doctor` tells you to run `weavon setup pandoc` or `weavon setup pandoc --undo`.
- On Windows, `weavon setup pandoc --undo` also removes a `pandoc.exe` link that a running Weavon program uses.
- `install.sh --as-pandoc --force` renames another `pandoc` to `pandoc.weavon-saved` and no longer deletes it. `install.sh --uninstall` renames it back.
- `install.ps1 -AsPandoc -Force` renames another `pandoc.exe` to `pandoc.exe.weavon-saved` and no longer deletes it. `install.ps1 -Uninstall` renames it back. When `pandoc.exe.weavon-saved` already exists, or `pandoc.exe` is a folder, `install.ps1` changes nothing.
- When `install.sh` or `install.ps1` cannot make the link, it puts the saved program back.
- The log of `convertWithLog` and `convertBytesWithLog` in the WebAssembly package gives the node of an `InlineNotRendered` or `BlockNotRendered` entry as Pandoc JSON, as `weavon --log` and Pandoc do. It gave the text of the node before.
- `weavon_layout::set_skip_drop_on_exit` is deprecated. Use `weavon_layout::keep_dropped_documents`, which frees the layout memory of a long output.
- `Context::render_template_owned` renders a template with a large body in parts. `Context::render_template` keeps its signature.

### Security

- A `weavon.yaml` that you did not trust never selects an external PDF
  engine. Its `to` value does not apply to a PDF output, also with
  `--profile`, and the warning says that `to` needs trust.
- A symbolic link named `weavon.yaml` has its own trust record, and never
  gets the trust of the file that it points to.
- Weavon checks the hash of a trusted JSON filter and `pdf-engine` program
  again directly before each start of the program.
- On Unix, the trust record folder has mode 0700 and each record has mode
  0600, also with umask 0000. On each system, Weavon ignores a record when
  another person can change the record, its folder, or a folder of its path,
  and warns one time. The check is the same as for a trusted program.
- `weavon trust` checks the record that it writes. When the trust folder
  gives each new file an access control list entry that lets another account
  write it, `weavon trust` stops with a message that names the account and
  the correction.
- `weavon trust` records Lua files only when the file names a Lua script, and
  does not follow a symbolic link to a folder.
- In a trusted project, the check of `require`, `dofile`, `loadfile`, and
  `package.loadlib` also applies to a file name that is a number and to a
  symbolic link.
- In a trusted project, `init.lua` of the data folder gets the same check as
  a file of `require`. When the data folder is the project folder or the
  folder of a script, a changed or new `init.lua` stops the script with a
  message that says to run `weavon trust`.
- With `x_include`, the reader of an included document, such as a
  reStructuredText file, reads only files in the include root. This applies
  to each command that expands includes, for example `weavon build`.
- A `weavon.yaml` that you did not trust keeps the include root of
  `x_include` at the folder of the document, as in a run without the file. A
  trusted file, or a file that `--config` names, sets the root to its folder.
- Weavon stops with exit code 6 when a key, a value, or a tag in
  `weavon.yaml` has a control character, other than a tab or a line feed in
  a value. The message gives the line and the code point.
- A found `weavon.yaml` applies its settings that need trust only after you
  trust it with `weavon trust`. The record holds the path and the SHA-256 of
  the file, of each local script that it names, and of each Lua file in the
  folder of the file and of each Lua script. When one of these files changes,
  only the data settings apply, and the warning names the changed file and
  `weavon trust`. `weavon trust --list` shows each record, and
  `weavon trust --remove` removes one.
- `--config PATH` trusts the named file for one run.
- A `weavon.yaml` file that you did not trust applies only pure data settings.
  Each other setting is skipped with one warning, and `weavon build` stops.
- `from` and `to` with a Lua reader or writer script, for example
  `to: custom.lua`, need trust.
- `variables` and most `metadata` keys need trust, because their values can
  add raw markup or name files outside the project. The `metadata` keys
  `lang`, `title`, `author`, `date`, `subtitle`, and `keywords` with a plain
  value are data, because each default template escapes them.
- `base-url`, `clean`, and `main-content` need trust, because they change
  links or remove text.
- `emit-llms-txt`, `optimize-assets`, and `max-image-width` need trust. The
  book `title` and `author` as plain text, `search`, and the `x_include`
  extension of `from` are data.
- The trust warning names the top-level key, for example
  `'variables' needs trust and was skipped`, and not each entry.
- A trusted Lua script runs from the bytes that the trust check hashed. In a
  trusted project, `require`, `dofile`, `loadfile`, and `package.loadlib`
  load a Lua file of the project only when the record holds it, and load no
  native library from the project. A script that reads a file with `io.open`
  and runs it with `load` is not checked.
- Weavon reads `weavon.yaml` one time for each load, and `weavon build` reads
  it one time for the full build. It no longer reads the file a second time
  for `pdf-preset`, `pdf-standard`, `pdf-fallback`, and `docx-live-fields`.
- A book with `targets` stops when its `weavon.yaml` names `filters` or
  `lua-filters`, because a book does not run them. A warning names each other
  setting that a book does not use.
- Each file that `weavon init` writes has only data settings, so it needs no
  record, and each template builds with `weavon build`. The starter file sets
  `metadata: lang: en`.
- A found `weavon.yaml` of another user, or in a folder that each user can
  write, is no longer skipped. Its data settings apply, and its other
  settings need a trust record.
- `weavon lint` reads no file and no network resource for an include, an
  input, or an image of a sibling book chapter. A `weavon.yaml` from another
  person can no longer make the scan read a file outside the project folder.
- When the scan reaches its limit of chapters or of bytes, `weavon lint`
  stops the scan of the chapter list of `weavon.yaml`. It resolves no other
  path, and counts each other chapter in `I_BOOK_SCAN`. A chapter outside
  the project folder also takes one of the 4,096 places.
- The Lua garbage collector owns the compiled code of an LPeg pattern. A
  script that keeps, brings back or changes a pattern gets the match result
  or a Lua error, also with `--sandbox`.
- An LPeg pattern that is too deep for the C stack or too large for LPeg
  gives a Lua error, also with `--sandbox`. The work of LPeg on a pattern
  counts against the limits of the script.
- LPeg checks the Lua stack before it gives each value of a match.
- Each C call of Lua checks the C stack that is left on its thread. A
  chain of C calls stops with the Lua error "C stack overflow", also on a
  thread with a small stack.
- `pandoc.read`, `pandoc.write`, `tostring` and `pandoc.json` give their
  result for each document within the nesting limit, also when a Lua script
  calls them near the end of the stack of its thread. Each other function
  of `pandoc` gives its result or the Lua error "C stack overflow".
- In a Lua filter outside `--sandbox`, a hook of `debug.sethook` runs after
  the instruction limit, the deadline and the cancel check of the filter,
  and does not replace them.
- In a Lua filter outside `--sandbox`, `debug.setupvalue` on a C function
  gives a Lua error for an upvalue that exists. Each other function of the
  `debug` library gives the result of Pandoc 3.14.
- An internal value of Weavon that a Lua script reaches has no metatable
  that the script can read or change, and its finalizer works only when the
  garbage collector calls it.
- A match with an `lpeg.utfR` pattern of a negative code point no longer
  crashes.
- A Lua filter that does a long string operation in each step of a loop no
  longer stops with `error in error handling`.
- LPeg captures, substitutions and the build of a large pattern count against
  the instruction limit. A string or substitution capture nested deeper than
  the C stack allows gives a Lua error.
- Each `warn`, `pandoc.log.info` and `pandoc.log.warn` message counts against
  the instruction limit and the memory limit of a Lua filter.
- A Lua function that a program keeps after its Lua runtime ends stays safe
  to call.
- In `--sandbox`, `io.open`, `file:read`, `os.date`, `require`, `loadfile`
  and `package.searchpath` accept text longer than the pattern limit.
- `tonumber`, a plain `string.find` and `pandoc.zip` count their work against
  the instruction limit. `pandoc.zip` counts its buffers against the memory
  limit.
- In `--sandbox`, a field that a script sets on a file does not change the
  file.
- The work of a Lua filter counts against its instruction limit also after a
  different Lua runtime on the same thread ends.
- With `--sandbox`, and in `weavon server`, a Lua filter, reader or writer
  cannot leave the sandbox. It has no `debug` library, and it cannot load C
  code, load a binary Lua chunk or start a program.
- With `--sandbox`, and in `weavon server`, each document gets a new Lua
  state. The output of `print`, `io.write` and `warn` goes through the host
  of the conversion, and `pandoc.cli.repl` gives a Lua error. `weavon server`
  drops the output and keeps each warning in the messages of the reply.
- Without `--sandbox`, and with `--compat=pandoc`, a Lua script has the same
  access as Weavon itself, as in Pandoc 3.14.
- Each long loop in a function of the Lua string, table, utf8, os and base
  libraries counts against the instruction limit of the script and stops
  at its deadline. Examples are `string.pack`, `table.unpack`,
  `utf8.codes` and `os.date`.
- The work inside one Lua instruction counts against the instruction limit
  of the script and stops at its deadline. Examples are a compare, a hash
  or a copy of a long string, the conversion of a string to a number, a
  call with many values and the parse of a chunk.
- With `--sandbox`, and in `weavon server`, the text that a Lua script
  reads or writes through the host counts against the instruction limit
  of the script. This includes `print`, `warn` and the finalizer of a file.
- With `--sandbox`, and in `weavon server`, the work of `os.date` counts
  against the instruction limit, and its text counts against the memory
  limit before the host makes it.
- With `--sandbox`, and in `weavon server`, each warning of a Lua script
  counts against the memory limit of the script, because the log of the
  conversion keeps the warning until the conversion ends.
- `weavon server` in native mode on a loopback address refuses a request
  whose `Host` header is not `localhost` or a loopback IP address with
  HTTP 403. A DNS rebinding page can no longer use the local server. The
  `--cors-allow-origin=*` option turns the check off.
- `weavon server` in native mode refuses a request from a browser origin
  that `--cors-allow-origin` does not allow with HTTP 403, before it reads
  the request body. Before, the server did the conversion and only omitted
  `Access-Control-Allow-Origin`.
- With an exact origin in `--cors-allow-origin`, each native response has
  `Vary: Origin`, also when the request origin is not allowed. A cache then
  keeps one response for each origin.
- A warning or an error on standard error shows each control character as
  one visible character, so that a file name or a text from a document or a
  `weavon.yaml` cannot control the terminal. A line break and a tab stay.
- In native mode with `--sandbox`, `io.stderr:write` of a Lua script also
  shows each control character as one visible character.
- The JSON and SARIF loss reports, the JSON output of `weavon lint`, the
  JSON Lines chunks and the citation lock file write DEL and each C1 control
  character as a `\u` escape, as they did for the other control characters.
- The text loss report and the text output of `weavon inspect`,
  `weavon doctor`, and `weavon trust` show each control character of a file
  name as one visible character.
- The progress line shows a line break and a tab in a file name as one
  visible character, so that the name stays on its line. A bidi embedding,
  override or isolate character in a file name shows as U+FFFD, so that the
  name keeps its order.
- `weavon trust` and each start of a trusted JSON filter or `pdf-engine`
  program check that only you and the administrators can change the program
  and each folder and link of its path. The message names the first entry
  that fails, the cause, and the fix.
- In a project with a trusted `weavon.yaml`, a program in the project folder
  starts only when `weavon trust` recorded it. This includes the interpreter
  of a filter, the PDF engine of the output format, and the LaTeX engines of
  `pdf-fallback: fragment`. `weavon trust` prints each such program.
- In a project with a trusted `weavon.yaml`, a folder of the `PATH` with a
  relative path never gives a program.
- A remote fetch starts `curl` only from a folder of the `PATH` with an
  absolute path.
- Before each start of a trusted program, Weavon checks who can change the
  program first, and then its hash.
- On Windows, the check of a trusted program reads the owner and the access
  control list of a symbolic link or a junction itself, follows each link of
  a chain, and fails for an entry with no access control list. No other
  account can add a file to the folder that holds the program.
- On Linux, the check of a trusted program reads the NFSv4 access control
  list, and fails for a program on an SMB or CIFS network share.
- On Linux, a line of `/etc/nsswitch.conf` that ends with a backslash makes
  the check of a trusted program treat the accounts as remote. The source
  `compat` and a source other than local files for `initgroups`,
  `passwd_compat`, or `group_compat` also count as remote.
- On macOS, the check of a trusted program fails for a program on a volume
  that is not local, for example an SMB, NFS, or WebDAV mount.
- In a project with a trusted `weavon.yaml`, `pandoc.pipe` and
  `pandoc.system.command` of a trusted Lua script follow the same rule for
  the programs that they start. `os.execute` and `io.popen` give a shell
  command to `/bin/sh -c`, or to `cmd.exe /c` on Windows, so Weavon cannot
  check the program that the shell starts.
- Weavon reads a WebAssembly filter one time, and checks the hash of those
  bytes before the interpreter runs them.

### DOCX writer

- In native mode, write no `w:tbl` element for a figure with no content or a
  table with no row or no column (issue 95). The caption stays. Compat mode
  writes the table with no row, as Pandoc does.
- Add an empty paragraph after a nested table at the end of a table cell, as
  Pandoc does. MS-OI29500 section 17.4.65 says that Word cannot open a file
  whose cell does not end with a paragraph.
- Write a table with no column, with its caption and its bookmark, as Pandoc
  does. Before, the writer dropped the full table.
- In compat mode, number a list item as Pandoc does. An item that starts with
  a table or a figure has no number and no empty numbered paragraph. A table
  in a list item is indented to the level of the item. A plain block at any
  depth of a list item takes the `Compact` style.
- In compat mode, give the paragraphs of a nested table cell the alignment of
  each outer cell and of a figure, as Pandoc does. Pandoc writes one `w:jc`
  element for each distinct alignment.
- Define the `Bibliography` style in the default `styles.xml` (issue 102).
  Before, `--citeproc` output used the style but did not define it.
- In compat mode without `--reference-doc`, give each style ID of the Pandoc
  default the values that the style hierarchy of Pandoc output defines (issue
  102). Body text is 12 point Aptos, with 10 points of space after each
  paragraph. The title
  is 28 point Aptos Display and centred. Headings have the colours, sizes and
  spacing of Pandoc output. The styles are hand-written.
- Apply the `lang` field to the default language of `styles.xml` as Pandoc
  does, also with `--reference-doc`. The tag keeps its subtags up to the first
  one that does not parse, so `en-x-a"b` gives `en-x`.
- In native mode without `--reference-doc`, write `w:docDefaults` with the
  native body text, 11 point Calibri, and base each paragraph style on
  `Normal`. Before, the file gave list items, table cells and the bibliography
  no font and no size, and it gave the headings no font. A reader then used
  its own defaults.
- In compat mode, give a block quote in a footnote the `FootnoteBlockText`
  style, as Pandoc does.

## [0.3.0] - 2026-12-07

This release moves compatibility mode to Pandoc 3.14, adds major embedded PDF,
PDF reading, document workflow, and legacy filter features, hardens
multilingual, CLI, and security behavior, lowers the minimum Rust version to
1.88, and finishes with faster conversions and a smaller single binary.
Measured results are in [the benchmark tables](https://github.com/weavon/weavon/blob/v0.3.0/docs/BENCHMARKS.md#weavon-v030).

### Pandoc 3.14 compatibility

- Target Pandoc 3.14 in compatibility mode. `pandoc --version` prints
  `pandoc 3.14`, and `PANDOC_VERSION` is 3.14. `--compat=pandoc-3.13` stays
  as an alias of `--compat=pandoc-3.14`, so v0.2.0 scripts keep working.
- Match 66,073 of 66,119 non-skipped baseline units of Pandoc 3.14
  (99.93%). Of these, 65,958 units are byte-identical. The other 46 units
  differ on purpose, and the conformance harness shows 0 regressions.
- Support the `PANDOC_DATA_DIRS` lookup order for templates, filters,
  defaults, metadata, reference documents, and CSL styles.
- Follow the Pandoc 3.14 changes in readers, writers, and highlighting. Some
  examples are deferred LaTeX footnotes in tables and captions, CommonMark
  math comments, XLSX number formats and rich text, PPTX groups and SmartArt,
  and CSV syntax highlighting.
- Support the TeX math commands `\less`, `\greater`, and `\tag*{...}` (matching
  Pandoc 3.14 in MathML, OMML, and HTML, and rendering unparenthesized equation
  numbers in `--docx-live-fields` labeled `#eq:` blocks). The embedded PDF engine
  draws `\cdot` with a fallback glyph when the font has none.
- Match Pandoc 3.14 across chained Markdown abbreviations (`vs. Mr. Jones`),
  smart quotes after abbreviations (`C.E.O.'s`), trailing two-space hard line
  breaks in tight list items, all 39 DocBook raw HTML block tags, pipe table
  math/HTML preservation, and nested strikeout/subscript runs.
- Match Pandoc 3.14 in RST nested emphasis (`*a **b** c*`), standalone LaTeX
  `babel` `provide=*` across all 41 Babel-provided languages (including `ja`,
  `zh`, `ko`, `ar`, `he`, `ru`, and `uk`), Haskell and JavaScript/TypeScript
  syntax highlighting classes, Japanese DOCX `<w:t>` run splitting, AsciiDoc
  table width rounding and example lists, Org headerless tables, and `man` /
  MediaWiki raw-inline spacing.
- Match Pandoc in the DOCX reader so that a heading and a leading metadata
  paragraph keep their edge spaces and line breaks, and an empty heading
  stays. An empty heading takes an identifier, so the identifiers of later
  headings and the links to them now match. Native mode still trims them.
- Keep DOCX code blocks and block quotes inside list items, and continue a
  list correctly after them.

### Embedded PDF

- Support CSS Paged Media with `@page`, `break-inside`, `target-counter`,
  and flexbox.
- Break lines with the Knuth-Plass algorithm, hyphenate words, and apply
  microtypography.
- Read TrueType and OpenType font collections (`.ttc`, `.otc`, `ttcf`
  versions 1.0 and 2.0) in `weavon-font`. `Collection` lists the faces and
  selects a face by weight, slope and width. `Face::parse_index` and
  `FaceData::new_index` read one face. `Face::standalone_sfnt` extracts one
  face as a standalone font, with valid table checksums and
  `head.checkSumAdjustment`. `Face::cid_system_info` reads the `ROS`
  (Registry, Ordering and Supplement) of a CID-keyed CFF font. A damaged
  `ttcf` 2.0 header or CFF charset range gives an error.
- Accept font collections for `mainfont`, `monofont`, `CJKmainfont` and
  `pdf-font`. Add `#N` to a path to select face N, for example
  `-V mainfont=/fonts/msyh.ttc#1`. Without an index, `mainfont` uses the
  regular face and the real bold face of the collection.
- Embed CID-keyed CFF fonts (for example Hiragino and Noto Sans CJK). The
  glyphs go into the PDF by CID, from the charset of the font. The
  `/CIDSystemInfo` of the PDF gives the `ROS` of the font. A bold face comes
  only from the file of the selected `mainfont`.
- Permit the font files that the command line names under `--sandbox`. This
  includes a `-V` or `-M` value (also from a defaults file) of `mainfont`,
  `monofont`, `CJKmainfont`, or `pdf-font`, and the font packs of the user
  data folder. A font path in the metadata of the document stays blocked.
  Only the font loader reads these files through `Host::read_font`, so an
  image or an include that names one stays blocked. A font pack reads only
  when it stays in the font pack folder after resolving links.
- Add PDF assembly with `--pdf-prepend` and `--pdf-append`, watermarks with
  `--pdf-watermark`, and Bates numbers with `--pdf-bates`.
- Add `weavon redact --verify`, which checks that the redacted text is gone.
- Run built-in structural compliance checks for PDF/A-2u and PDF/UA-1 with
  `--pdf-check` (does not replace external validators such as veraPDF).
- Accept `-V pdf-max-pages=N`, with a cap of 10,000 pages.
- Fix tables with code, lists, and row spans, the table of contents,
  numbering, abstracts, captions, landscape pages, paper sizes, SVG
  clipping, and Typst table cell placement.
- Render colored syntax highlighting inside embedded PDF code blocks using the
  active highlight style and custom `--syntax-definition` files (while
  respecting `--no-highlight` and `monochrome` styles, PDF/A-2u color spaces,
  and PDF/UA-1 tagging).
- Harden SVG `<text>` and `<tspan>` rendering in embedded PDF with multi-span
  horizontal positioning, `text-anchor` alignment, whitespace preservation, and
  selectable Unicode text extraction.
- Propagate PDF/UA `/O /Layout /WritingMode` (`/RlTb` and `/LrTb`) between the
  embedded PDF writer and PDF reader so mixed RTL and LTR paragraphs keep exact
  logical reading order regardless of CSS text alignment.
- Read untagged and academic PDF files by their layout, with headings,
  columns, lists, tables, and footnotes.

### Document workflows

- Write live Word citation and cross-reference fields with
  `--docx-live-fields`. Round trip CriticMarkup between Markdown and Word
  tracked changes and comments.
- Import pages exported from Notion and Confluence, and normalize Google Docs
  HTML. Optimize build assets with `--optimize-assets`.
- Draw native data charts with `x_charts`. Add Mermaid ER, class, state, and
  Gantt diagrams to `x_diagrams`.
- Add `weavon merge` for mail merge from a template and rows of data.
- Add structured loss reports with `--loss-report` and `weavon audit`.
- Keep a persistent `.weavon-cache` for incremental builds, and scroll the
  editor and `weavon preview` together in both directions.
- Record the source span of each block and of key inlines (links, images,
  code, math, emphasis) in the Markdown, CommonMark, LaTeX, HTML and Typst
  readers. The spans are in a side table, so the AST, its JSON form and
  conversions without spans do not change. `weavon lint` and `weavon lsp`
  use the spans for exact ranges of findings, the outline, definitions and
  hover, in each of these formats.
- A `W005` or `W009` finding has the range of the link destination or the
  citation key, so the LSP quick fix replaces only that text.
- Support `syntax-definitions` in `weavon.yaml` book configs, include syntax
  highlighting CSS and responsive `.columns` / `.column` flexbox CSS in HTML
  books, resolve cross-chapter `@sec:` and `#id` targets in multi-file and
  book-project `weavon lint` runs, and format Markdown grid tables containing
  code blocks cleanly in `weavon fmt` and `weavon fmt --check`.
- In native mode, read the output of a JSON filter that uses
  `pandoc-api-version` 1.22 by removing `Null` blocks and converting
  implicit figures into `Figure` blocks. Pass `--filter-api=1.22` (or set
  `filter-api` in `weavon.yaml`) to also write `pandoc-api-version` 1.22.2.1
  JSON to external, WebAssembly, and Lua `run_json_filter` filters,
  downgrading every `Figure` block across the document and exposing
  `PANDOC_API_VERSION=1.22.2.1` and `PANDOC_VERSION=2.19.2`. Give a clear
  error for another unsupported version, hint `--filter-api=1.22` when a
  filter fails with a version mismatch, and give a filter the
  `PANDOC_API_VERSION` variable. Explain a failed `must_be_at_least` check
  of a Lua filter. Compatibility mode keeps the messages and options of
  Pandoc.

### C ABI, bindings, and distribution

- Add `weavon_convert_ex` with the `WeavonConvertOptions` struct. Initialize
  the struct with `weavon_convert_options_default`.
- Add cancel tokens (`weavon_cancel_token_new`, `weavon_cancel_token_cancel`,
  `weavon_cancel_token_is_cancelled`, `weavon_cancel_token_free`), timeouts
  with `timeout_ms`, and the status codes 5 (`WEAVON_ERR_CANCELLED`) and 6
  (`WEAVON_ERR_TIMEOUT`). Add `weavon_list_input_formats` and
  `weavon_list_output_formats`.
- End a text fragment with one trailing newline in each interface, as the
  command line does.
- Add `timeout_ms` to the Python package, with `WeavonCancelledError` and
  `WeavonTimeoutError` in both the `ctypes` and the PyO3 backends.
- Add `ResultCode.CANCELLED` (5) and `ResultCode.TIMEOUT` (6) to the Node.js
  package, and export the AST types and builders as `weavon/ast`.
- Expose the structured Pandoc warning log in WebAssembly and Node.js through
  the additive `weavon_wasm_convert_with_log` / `convertWithLog` API (leaving
  existing `convert()` output unchanged), and wire common Pandoc options
  (`html_math_method`, `toc`, `number_sections`, `shift_heading_level_by`,
  `wrap`, `metadata`, `variables`, `highlight_style`, and related writer flags)
  into `weavon-wasm` and `bindings/node`.
- Build Linux PyPI wheels against `manylinux_2_28` (for RHEL/Rocky/Alma 9 and
  Amazon Linux 2023 compatibility) alongside a source distribution (`sdist`).
- Publish prebuilt static Linux musl binaries (`x86_64-unknown-linux-musl`
  and `aarch64-unknown-linux-musl`) and prebuilt C ABI library archives.
- Publish the workspace crates on crates.io, so `cargo install weavon-cli`
  works. Source installs skip Zopfli compression unless `WEAVON_ZOPFLI=1` is
  set, so they build fast.
- Lower the minimum supported Rust version (MSRV) from 1.99 to 1.88 across
  all 61 workspace crates, WebAssembly, and Python and Node.js native
  bindings.

### Command line

- Group the commands in `weavon --help`. `weavon help convert` and
  `weavon convert --help` explain the conversion options, and
  `weavon --help-all` prints every native and Pandoc option.
- Suggest the nearest command, option, format, or extension after a typing
  error.
- Write `weavon build` output into `dist/` when no `--output-dir` is given.
  The input walk skips the output folder, earlier Weavon output folders, and
  the `dist`, `target`, and `node_modules` folders, so `weavon build .` never
  reads its own output.
- Read `pdf-css` from the book subfolder and accept `--toc=false` in book
  builds.
- Add proxy support and `--from DIR` offline installation for
  `weavon setup --fonts`.
- Pandoc compatibility mode stays unchanged by these changes.

### Security, multilingual support, and bug fixes

- Harden multilingual and complex-script handling across CJK, Korean NFC and
  NFD, Arabic, Persian, Urdu, and Hebrew RTL, Thai, Devanagari, Vietnamese,
  Romanian, Cyrillic, Greek, and emoji ZWJ sequences across readers, writers,
  font shaping, and embedded PDF layout.
- Enforce `--sandbox` for Typst `#include`, `#import`, and `#read`, and for
  Org `#+INCLUDE:`.
- Fix a crash in `weavon lsp` and `weavon mcp` on an unfinished `.bib`
  entry.
- Fix a panic in the RST reader on a trailing backslash.
- Reject deeply nested Org and RST lists quickly, instead of a scan that
  takes quadratic time.
- Handle macOS APFS `ENOATTR` errors cleanly when reading compressed system
  files.
- Validate the arguments of `weavon mcp` tools strictly, and log the root
  folder and the authentication state of `weavon mcp --http`.
- Detect short lossless `VP8L` WebP images under 30 bytes in `weavon-archive`
  (#23), update cached PPTX media entries when native mode rasterizes reused
  SVG slides to PNG (#24), and project PDF linear gradient bands in gradient
  space under non-conformal transforms (#25).
- Close gaps in `weavon redact`, configuration trust, server binding,
  diagnostics, and `weavon merge` that a security review found.

### Speed and binary size

- Make the hot paths faster in the Markdown, CommonMark, HTML, and LaTeX
  readers and writers, the Pandoc JSON codec, the syntax highlighter, and
  the DOCX reader. JSON input that is already canonical passes through with
  one validation pass.
- Reduce the stripped macOS ARM64 `dist` binary from 9,256,784 bytes
  (9.26 MB) in v0.2.0 to 8,995,752 bytes (9.00 MB), a 2.8% drop even after
  adding embedded PDF syntax highlighting, SVG text hardening, and WebAssembly
  log support.
- Split hot code and cold code into 10 internal crates, so that the hot code
  compiles for speed and the cold code compiles for size. The
  [architecture decision record](docs/ARCHITECTURE.md#adr-hot-and-cold-split-crates)
  explains the split and the plan to remove it.
- Compact cold tables, share one sort routine for cold call sites, discard
  unused unwind data on Linux, and use smaller linker settings on Windows.

### Contributors

Thanks to @MedicV2 (PRs #9 to #19), @Felix2180 (PR #20), @OnurrUgur
(PRs #23 to #25), and @tomscytale (PR #1) for their pull requests in this
release, and thanks to everyone who reported issues.

## [0.2.0] - 2026-12-04

### Wave 2. Compatibility and shared code

- Reuse Unicode general category tables across the workspace. Use Weavon's
  own XML and ZIP parsers in document conversion and its JSON codec in the
  CLI paths that used `serde_json`.
- Match more Pandoc 3.13 cases for defaults files, structured logs, metadata,
  Markdown tables, and EPUB chapter templates. See the
  [closed cases](docs/ISSUES.md).
- Route sandboxed Lua file access through the host and bound Lua
  execution. Add `Host::fetch` for bounded HTTP requests and support
  extraction of the main article from a web page.

### Wave 3. Embedded PDF and Office files

- Extend `--pdf-engine=embedded` with subset Unicode fonts, line breaking,
  bidirectional text, math, and vector images. The engine writes tagged PDF
  and can declare PDF/A-2u and PDF/UA-1 in its metadata.
- Add the `weavon-font` and `weavon-vector` crates. Render supported SVG
  artwork in PDF and rasterize SVG where the output format requires pixels.
- Warn when the embedded engine cannot render a raw LaTeX construct. Use
  `--pdf-fallback=document` to report that the document needs an external
  engine. Convert with an external engine for content such as TikZ.
- Preserve source package parts during native DOCX-to-DOCX and
  PPTX-to-PPTX conversions. Unchanged packages can make a lossless round
  trip. Edited parts can require regeneration.
- Improve reading order and table recovery in born-digital PDFs.

### Wave 4. Filters and native bindings

- Accept `--filter FILE.wasm` in native mode. `weavon-wasm-filter` runs
  reactor modules and WASI Preview 1 command modules with limits on memory,
  instructions, and output. The interpreter blocks access to host files
  and sockets.
- Add PyO3 and Node-API modules for in-process conversion and document tree
  filters. The native modules have their own Cargo manifests. The registry
  workflows build Python wheels with the C library and bundle WebAssembly
  for npm.
- Allow explicitly configured native HTTP services to run sandboxed Lua
  filters. Keep filter limits in the conversion context.

### Wave 5. Editor and publishing tools

- Add `weavon mcp` for the Model Context Protocol, `weavon lsp` for the
  Language Server Protocol, and `weavon preview` for a local server that
  reloads the document when it changes.
- Add `weavon extract` for Markdown, JSON, or chunks. Connect an external
  optical character recognition tool to extract text from scanned PDF pages.
- Add `weavon redact` for selected sensitive data and metadata.
  Add `weavon git-setup` to configure text diffs for Office and PDF files.
- Include tables from CSV, TSV, XLSX, and JSON through `x_include`.
  Select columns, ranges, or JSON values at build time.
- Build PDF, EPUB, DOCX, and HTML books from one project file. Optionally
  write an HTML search index. Reuse compiled templates across book builds.
- Add starter templates for papers, résumés, books, slides, invoices,
  and reports.

### Wave 6. Conversion performance and release

- Load abbreviations and translations only when the conversion needs them.
  Reduce work in the DOCX reader and the syntax highlighter.
- On Apple Silicon ARM64 with macOS, the stripped `dist` binary is
  9,256,784 bytes (9.26 MB, 8.83 MiB). It is 120,736 bytes smaller than
  the v0.1.0 binary in this comparison. It links only to
  `/usr/lib/libSystem.B.dylib` on macOS.
- On the quiet 1 MB workloads, median conversion times are 15.3x to 49.7x
  as fast as Pandoc 3.13. See [the benchmark tables](https://github.com/weavon/weavon/blob/v0.2.0/docs/BENCHMARKS.md#weavon-v020)
  for times, memory use, and the v0.1.0 comparison.
- Match 65,891 of 65,937 Pandoc 3.13 baseline units (99.93%). The other
  46 units differ on purpose.
- Set the project site to [weavon.org](https://weavon.org/). Install with
  `curl -fsSL https://weavon.org/install.sh | sh`. The workspace, bindings,
  package manifests, and VS Code extension use version `0.2.0`.

## [0.1.0] - 2026-12-02

This is the first release of Weavon, a Rust document converter that is
compatible with Pandoc 3.13. Every result in this section is a measured
result of `v0.1.0`.

### Project name

The project changed its name from Randoc to Weavon before the first release.
The crates, the program, the C, WebAssembly, Python, and Node interfaces, the
configuration files, and the environment variables now use the names
`weavon`, `Weavon`, and `WEAVON_*`. The repository is
<https://github.com/weavon/weavon>.

### Installation and distribution

- On macOS and Linux, one command installs Weavon.
  `curl -fsSL https://weavon.org/install.sh | sh` detects the
  operating system and the processor, downloads the matching archive from
  the GitHub Release, checks its SHA-256 checksum, and installs `weavon`
  into `~/.local/bin`. With `--as-pandoc` the script also makes a `pandoc`
  link to `weavon`, and `--uninstall` removes both.
- On Windows, `irm https://weavon.org/install.ps1 | iex` does
  the same job. The script works in Windows PowerShell 5.1 and in
  PowerShell 7, checks the SHA-256 checksum, installs `weavon.exe`, and
  adds its folder to the user `PATH` one time.
- Rust users can install with
  `cargo binstall --git https://github.com/weavon/weavon weavon-cli`,
  because the crate metadata points to the release archives.
- GitHub Actions users can install Weavon on Linux, macOS, and Windows
  runners with `weavon/weavon@v0.1.0` and optional `as-pandoc: true`.
- Each GitHub Release has archives for 5 targets, a `.sha256` file for each
  archive, and a `SHA256SUMS.txt` file that holds all the checksums. The
  `publish.yml` workflow publishes the Python package, the npm package, the
  crates, and the VS Code extension as separate opt-in jobs using Trusted
  Publishing where supported.
- The published container image (`ghcr.io/weavon/weavon`) copies the `dist`
  release binary (`panic = "abort"`, exit code 62 on an internal error, so
  run long-lived servers with `--restart` or behind a supervisor). Building
  from source with `docker build --build-arg WEAVON_SOURCE=source .` uses
  `--profile dist-lib` (`panic = "unwind"`) so `weavon server` catches
  unexpected panics in process and returns HTTP 500 without restarting.

### Command-line tools

- `weavon init` writes a starter `weavon.yaml` with three profiles named
  `web`, `pdf`, and `llm`. If a `weavon.yaml` is already present, the
  command leaves it alone unless you add `--force`.
- `weavon setup` turns on drop-in mode. With `--as-pandoc` it makes a
  `pandoc` link to `weavon`, and on Windows that link is a hard link or a
  copy. With `--unlink` it removes the `pandoc` link, but only when the
  link points to `weavon`. With no flag it prints the drop-in status and
  the commands for drop-in mode and shell completions.
- Compat mode reads `init` and `setup` as input file names, as Pandoc does,
  so `pandoc init` still converts a file called `init`.
- `weavon completions bash|zsh|fish|powershell` prints a completion script
  for the subcommands, the options, the input and output formats, and the
  PDF engines. Weavon builds these scripts from its own option tables, and
  `weavon completions --help` shows the install command for each shell.
- `weavon doctor` reports on the `pandoc` program on the `PATH`. It tells
  you whether `pandoc` is Weavon in drop-in mode, another program, or
  missing, and it gives a hint for each case. `weavon doctor --json` adds
  the fields `pandoc_on_path` and `pandoc_is_weavon`.
- `weavon --help` starts with quick start examples and a list of the
  commands. `weavon --compat=pandoc-3.13 --help` and `pandoc --help` keep
  the help text of Pandoc 3.13.

### Formats and features

- Weavon reads all 52 input formats and writes all 77 output formats of
  Pandoc 3.13, with all 90 extensions.
- Lua 5.4.8 filters, custom readers, and custom writers run with LPeg 1.1.0,
  and all 468 names of the Pandoc 3.13 Lua interface are available.
- JSON filters work.
- Citations follow CSL 1.0.2. Weavon includes its own default style and
  locales, so `--citeproc` works without `--csl`.
- PDF output goes through the 15 external engines of `--pdf-engine`.
- `--embed-resources` and `--self-contained` embed resources in HTML output.
- Code highlighting covers all 194 of 194 Pandoc 3.13 built-in languages,
  combining 62 KDE language definitions (plus the shared Alerts helper) and
  132 original Rust definitions embedded in `clean-syntaxes.zlib`, with 0
  differences across 13,986 replay cases.
- The conversion server runs as `weavon server`, `weavon-server`, or
  `pandoc-server`, over HTTP or as a CGI program (`pandoc-server.cgi`).
- Weavon runs as `pandoc` through a link, and the first line of `--version`
  is then `pandoc 3.13`.

### Native mode and developer workflows

These features follow [ADR 34](docs/ADR.md#adr-34-developer-wishlist-native-extensions-spanned-diagnostics-llmrag-ingestion-and-semantic-diff).
Each feature that a user can see is active only in native mode. Compat mode,
which `--compat=pandoc-3.13` or the program name `pandoc` selects, keeps the
behavior of Pandoc 3.13.

- Weavon has two modes. `CompatMode` selects compat mode or native mode
  before Weavon reads a defaults file, and each extension that exists only
  in native mode has the prefix `x_`.
- The AST and core crates hold the foundations, which are the Myers
  semantic diff, `SourceMap` and `SpanTable` source spans, SARIF 2.1.0
  diagnostics, `CancelToken`, the input format sniffer, and
  `weavon::Pipeline`.
- Native subcommands cover `weavon init`, `weavon setup`, `weavon build`,
  `weavon watch`, `weavon chunk`, `weavon diff`, `weavon lint`,
  `weavon fmt`, `weavon inspect`, `weavon doctor`, `weavon completions`,
  and `weavon server`.
- Weavon finds the project configuration in `weavon.yaml` and applies named
  profiles with `--profile`. `--print-config` prints each value and where it
  came from. Keys that run programs or write files need `--trust-config`.
- Batch conversion runs in parallel (`weavon build`, `--output-dir`, `-j`).
  Weavon also sniffs the format of standard input, gives "did you mean?"
  hints, and supports `--diagnostics=human|json|sarif`.
- LLM and RAG ingestion uses `--main-content`, `--clean`, `--base-url`,
  `-t llm-markdown`, `weavon chunk`, and `--emit-llms-txt`.
- `weavon diff` writes DOCX redlines as native `<w:ins>` and `<w:del>`
  tracked changes, and it also writes CriticMarkup, HTML, Markdown, JSON, or
  PDF redlines.
- The `-f obsidian` preset turns on `x_callouts`, `x_alerts`, `x_embeds`,
  `x_block_refs`, and `x_tags`. Callouts become canonical HTML5 and DOCX
  callouts, and 5 static site writers are new (`docusaurus-mdx` with
  `x_mdx_safe`, `mkdocs-md`, `hugo-md`, `starlight-md`, and `myst-md`).
- `x_include` transcludes files. It stays inside the project root and stops
  at cycles and at a size budget.
- `x_crossref` numbers figures, tables, equations, listings, and sections
  before `--citeproc` runs.
- `x_diagrams` draws Mermaid flowcharts and sequence diagrams, Graphviz DOT,
  and D2 as SVG with pure-Rust renderers and a content-hash cache.
- Citation lockfiles are new.
  `--resolve-citations=off|lockfile|update` resolves `doi:`, `arxiv:`,
  `pmid:`, and `isbn:` keys through `weavon-citations.lock.json`, and the
  `lockfile` mode makes no network request.
- DOCX, EPUB, ODT, and PPTX output is byte-identical on each run when
  `SOURCE_DATE_EPOCH` is set.
- `--preserve-yaml-types` keeps the source text of a YAML scalar, so `3.10`
  stays `3.10`.
- Native mode handles more XLSX and PPTX input. The XLSX reader
  resolves absolute part paths (from `openpyxl` and `pandas`) and joins
  rich-text runs, and the PPTX reader reads the shapes inside group shapes.
- `weavon watch` converts again when a file that the conversion reads
  changes. With `--sandbox` it watches only the input files and
  `weavon.yaml`. It writes the output to a new temporary file and then
  renames that file.

### Embedding, sandbox, and limits

These features start Phase 3 of docs/VISION.md.

- The `weavon-c` crate provides a C ABI (`cdylib` and `staticlib`) with the
  header `include/weavon.h`. Its functions are `weavon_convert`,
  `weavon_diff`, `weavon_chunk`, `weavon_lint`, `weavon_result_free`, and a
  version function. Each call runs with `PureHost::sandboxed()` (no files, no
  network, and no processes), with 64 MiB input and output limits, on its own
  thread with an 8 MiB stack. A panic gives `WEAVON_ERR_PANIC`.
  `weavon_result_free` takes a pointer to the result and clears it, so a
  second call does nothing.
- The `weavon` crate has Cargo features. The default feature `all-formats`
  turns on `format-markdown`, `format-html`, `format-latex`,
  `format-office`, `format-epub`, `format-xml`, `format-academic`,
  `format-wiki`, `format-markup`, and `citeproc`.
- The workers of `weavon build` share file bytes and parsed bibliographies
  through `weavon::cache::BatchCache`. The cache keeps only regular files, at
  most 16 MiB for each file and 512 MiB in total. Each worker has its own
  working directory and environment (`ScopedNativeHost`).
- `PolicyHost` in `weavon-core` lets an embedder limit a host to read roots,
  write roots, a URL host allow list, and a process allow list.
- Lua filters have a deadline and a cancel hook.
- `Limits::max_macro_expansions` limits LaTeX macro expansion. The default
  stays 1,000,000, and the error code is `E_LATEX_MACRO_LIMIT`.
- `x_diagrams` SVGs go into the media bag for DOCX, ODT, PPTX, and EPUB
  output, and text writers keep `data:` URI images.

### Embedded PDF engine and native server

These features start Phase 4 of docs/VISION.md.

- An embedded PDF 1.7 engine in pure Rust is available as
  `--pdf-engine=embedded` in native mode. It writes the PDF directly from
  the document tree. Because it needs no TeX Live and runs no external
  program, it works with `--sandbox` and with an empty `PATH`. The crate has
  `#![forbid(unsafe_code)]`. The engine writes `/Outlines` bookmarks,
  internal and external links, tables with repeated header rows, code
  blocks, callouts, footnotes, and page numbers. It uses the standard PDF
  fonts Helvetica and Courier with the WinAnsi encoding, so it embeds no
  font data. With `SOURCE_DATE_EPOCH` set, the PDF bytes are the same on
  each run. Raw LaTeX gives the warning `W_PDF_UNSUPPORTED_RAW_LATEX`.
- `weavon diff old.md new.md -o redline.pdf` writes a PDF redline that draws
  insertions and deletions as colored, underlined, and struck-through text.
- `weavon-server` and `weavon-c` write PDF inside the process. In native
  mode, `weavon_convert` with the output format `pdf` uses the embedded
  engine.
- `weavon server` and `weavon-server` have native routes. `GET /healthz`
  gives the health state, and `GET /metrics` gives Prometheus counters
  (`weavon_requests_total`, `weavon_conversions_total`,
  `weavon_errors_total`, `weavon_timeouts_total`, and `weavon_in_flight`).
  `POST /v1/convert`, `/v1/diff`, `/v1/chunk`, and `/v1/lint` take the raw
  request body, with no JSON wrapper and no Base64, and give the raw output
  bytes. `/v1/convert?to=pdf` and `/v1/diff` with `"to": "pdf"` write PDF.
  Each error has a JSON body, and `weavon server --help` lists these routes.
  `--compat=pandoc-3.13` turns them off.
- Server conversions stop cooperatively. Each conversion job has a
  `CancelToken`, which the server cancels when the request deadline passes
  or when the server stops. The long loops in the PDF layout, the semantic
  diff, and the chunker check the token.
- `pandoc-server`, `pandoc-server.cgi`, and `--compat=pandoc-3.13` keep the
  routes, the bytes, and the help text of Pandoc 3.13.

### Images, accessible PDF, SVG math, and WebAssembly

These features continue Phase 4 of docs/VISION.md.

- The embedded PDF engine compresses its content streams with Flate. The
  compressed bytes depend only on the input, so `SOURCE_DATE_EPOCH` output
  stays the same on each run.
- The embedded PDF engine embeds images. A JPEG file goes into the PDF
  without change. A PNG file is decoded, and its transparent pixels go into
  a `/SMask` soft mask. The `width` and `height` attributes set the size. An
  image that the engine cannot read gives the warning
  `W_PDF_IMAGE_FALLBACK`, and the PDF shows the alt text instead. Limits on
  pixels, decoded bytes, image count, and decode attempts keep broken or
  very large images from using too much memory.
- Each embedded PDF carries `PDF/UA` tags for accessibility. The file has a
  structure tree with headings, paragraphs, lists, tables, links, notes, and
  figures with alt text, an XMP metadata stream, and the document language.
  Page numbers, rules, and repeated table headers are artifacts.
- In native mode, HTML conversion can turn TeX math into SVG, so the HTML
  needs no MathJax. You can ask for it with `--math-svg`,
  `--math-method=svg` (with `mathsvg` as an alias), `html-math-method: svg`
  (or `mathsvg`) in a defaults file, `math=svg` on the server, or
  `"math": "svg"` in WASM. `--compat=pandoc-3.13` refuses these options.
- The WebAssembly crate `weavon-wasm` comes with an ESM wrapper
  (`crates/weavon-wasm/js/weavon.mjs`, with TypeScript types) that gives
  `convert`, `convertBytes`, `diff`, `chunk`, `lint`, and `sniffFormat`.
  Each call runs in a sandbox with no files, no network, and no processes.
  With the tuned `dist` profile, the core bundle for Markdown and HTML is
  4,415,781 bytes raw (4.21 MiB) and 1,952,445 bytes (1.86 MiB) gzipped,
  converting 100 KB Markdown to HTML in 9.62 ms and 100 KB CommonMark to
  HTML in 6.48 ms in Node.js v22.23.2. Adding `--features pdf` (PDF writer
  and PDF reader) gives 4,899,614 bytes raw (4.67 MiB) and 2,133,909 bytes
  (2.04 MiB) gzipped. The `dist-wasm` profile shrinks the core bundle to
  1,798,658 bytes (1.72 MiB) gzipped at 1.42x slower speed, so the website
  playground and Node bindings keep `dist`.

### PDF input, bindings, and editor plugins

- The opt-in Cargo feature `reader-pdf` reads born-digital PDF files
  (`weavon_pdf::read_pdf`). The reader parses PDF 1.0 to 1.7, with classic
  cross-reference tables, cross-reference streams, and object streams. A
  tagged PDF gives its blocks from the structure tree, and an untagged page
  gives headings, paragraphs, lists, tables, and code blocks from the
  layout.
- A page with images and no text can go to an OCR engine through the
  `PdfPageFallback` hook (`read_pdf_with_fallback`). With no hook, the page
  gives the warning `W_PDF_SCANNED_PAGE_NEEDS_OCR`.
- The PDF reader limits its work on hostile input on each surface, even when
  the caller sets no deadline. Budgets for each document limit the content
  tokens, the lexed content bytes, the form XObject runs, the kept text, the
  text runs, the decoded stream bytes, the parse work, the font work, and
  the text of the `/ToUnicode` CMaps. A page or a document above a budget
  gives the warning `W_PDF_PAGE_TRUNCATED`, and the reader keeps the text
  before the limit.
- PDF input is a native feature. `--compat=pandoc-3.13` gives the error of
  Pandoc 3.13 for `-f pdf`, `-f PDF`, and `-f pdf+smart` on the command
  line, the server, the C ABI, WASM, Python, and Node.
- The Python package in `bindings/python` calls the C ABI through `ctypes`,
  with no subprocess and no dependency. It gives `convert`, `diff`, `chunk`,
  `lint`, a typed Pandoc AST, `walk` for filters written in Python, and a
  drop-in `pypandoc` module, and each error that it raises is a
  `WeavonError`.
- The Node package in `bindings/node` runs the `dist` WebAssembly module
  inside the process, with no subprocess and no npm dependency. It gives the
  same operations, a typed AST with builders, `walk`, `transform`,
  TypeScript types, and the `weavon/vite` plugin for Vite and Rollup. A
  panic traps inside the WebAssembly instance while the Node process
  continues, and the Vite plugin resets automatically.
- Editor and repository integrations ship in `plugins/vscode` (VS Code
  extension), `plugins/weavon.nvim` (Neovim plugin), and `.pre-commit-hooks.yaml`
  (`weavon-lint`, `weavon-fmt`, and `weavon-fmt-write`).
- CI tests the installers, the ecosystem suites, the Python package with
  `weavon-c`, both WASM bundles, the Node package and Vite plugin, and the
  VS Code extension.

### Panics, binary size, and performance

All size and speed optimizations keep `--compat=pandoc-3.13` output
byte-equal to Pandoc 3.13.

- The `dist` CLI profile sets `panic = "abort"`, removes unwind tables and
  landing pads (saving about 2.2 MB), tunes `opt-level = "s"` on the 11 hot
  crates with `opt-level = 3` on `zlib-rs`, and targets
  `MACOSX_DEPLOYMENT_TARGET=12.0` on macOS. The panic hook prints a
  diagnostic and exits with code 62 on an internal error, while Lua errors
  never unwind Rust frames.
- The `dist-lib` profile inherits `dist` and keeps `panic = "unwind"` for
  the C ABI (`weavon-c`), Python bindings (`bindings/python`), and
  source-built Docker images (`docker build --build-arg WEAVON_SOURCE=source .`),
  and can also be used for `weavon server` builds that prefer in-process
  `catch_unwind` HTTP 500 recovery over supervisor restarts (see
  [`docs/SERVER.md`](docs/SERVER.md)).
- The stripped ARM64 `dist` binary is 9,377,504 bytes (8.94 MiB, 9.38 MB),
  and the shipped ARM64 binary before `strip` is 9,432,128 bytes (9.43 MB).
  The stripped binary is 20.8 times smaller than Pandoc 3.13 (195.35 MB),
  18.6% smaller than Carta 0.0.16 binary alone (11.52 MB), and 42.7% smaller
  than Carta plus its required `syntax/` directory (16.37 MB).
- Compact 32-byte AST nodes using `CompactString` cut allocation overhead
  and peak memory across readers and writers. Embedded syntax definitions,
  CSL styles, CSL locales, and templates stay compressed in the binary and
  decompress on first use.
- On a quiet Apple M1 (21 interleaved `posix_spawn` runs, all 11 outputs
  byte-equal to Pandoc 3.13), Weavon beats Pandoc 3.13 by 16.8x to 46.1x in
  wall time and 4.2x to 17.5x in peak RSS, beats Carta 0.0.16 on all 11
  cases in speed (1.13x to 1.77x faster default, 1.22x to 1.67x with
  `--mathml`) and peak RSS (1.04x to 3.66x lower), and beats ferrodoc 1.0.1
  on all 10 supported cases in speed (1.20x to 3.82x faster) and peak RSS
  (1.04x to 3.00x lower). Cold start (`--version`) takes 2.65 ms and
  2.5 MiB RSS. Five-run interleaved peak RSS medians confirm Weavon uses the
  least memory on the three tightest cases as well.
- [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md) gives the method, medians,
  instruction counts, commands, and raw data.

### Compatibility results

- In the conformance harness, 65,891 of 65,937 units are equal (99.93%), with
  0 regressions.
- In the Pandoc 3.13 test suite, 2,228 of 2,231 tests pass. The 3 failures are
  the GPL shell completion scripts.
- In the real-document corpus, 690 of 690 units are equal.
- In the server parity suite, 25 of 25 groups are equal over HTTP and CGI
  (50 of 50 checks).
- In the full server matrix, 67,813 of 67,828 units are equal over HTTP and
  CGI (99.98%). The 15 other units differ on purpose, as rows I-JSON-01,
  I-SERVER-04, and I-CLI-09 of `docs/ISSUES.md` explain.

### Known differences

Some formats, options, and default data give different results from Pandoc
3.13. The [README](README.md) lists the differences that users can see, and
[`docs/ISSUES.md`](docs/ISSUES.md) lists all known differences.

[Unreleased]: https://github.com/weavon/weavon/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/weavon/weavon/releases/tag/v0.3.1
[0.3.0]: https://github.com/weavon/weavon/releases/tag/v0.3.0
[0.2.0]: https://github.com/weavon/weavon/releases/tag/v0.2.0
[0.1.0]: https://github.com/weavon/weavon/releases/tag/v0.1.0
