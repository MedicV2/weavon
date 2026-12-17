### Fixed

- The HTML reader starts a tag name with a letter of GHC `isAlpha`, and it uses the letters of GHC in TeX command names and before quotation marks (I-HTMLR-03).
- A `\ref`, `\eqref` or `\refname` command in the HTML reader takes a star after spaces (I-HTMLR-28).
- The HTML reader opens a quotation after a dollar sign and after a backslash (I-HTMLR-04, I-HTMLR-29).
- The HTML reader reads a carriage return as a space in a text that the math, TeX, smart or C1 rules read. In TeX math, a backslash escapes a carriage return (I-HTMLR-14).
- A code element, a link or math that is open at the end of the input fails at the end, so a failed `q` reports the end of the input (I-HTMLR-17, I-HTMLR-18).
- After a failed `q` or `kbd`, the HTML reader reads the paragraph, the heading or the term again as plain inlines (I-HTMLR-06, I-HTMLR-18).
- A table cell without its close tag ends only at the close tag of the table, so a stray close tag in the cell is skipped (I-HTMLR-20, I-HTMLR-26).
- The HTML reader drops the HTML fallback of KaTeX and the helper elements of MathJax, and it gives an inline `svg` icon of Font Awesome its width (I-HTMLR-07).
- A stray close tag of `style` or `script` in a heading is raw HTML (I-HTMLR-18).
- A `body` or `html` element inside another element runs to its close tag (I-HTMLR-18).
- TeX math reads a brace group as one unit, so `<p>${a$}$</p>` gives one formula (I-HTMLR-18).
- A note list of a `doc-endnotes` section drops the content between its items with the rules of Pandoc, and the headings of the dropped blocks take identifiers (I-HTMLR-19).
