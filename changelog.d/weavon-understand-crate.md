### Added

- New crate `weavon-understand`. It turns the positioned pages of `weavon-pages` into a document tree. `understand_page` reads one page. `understand_pages` reads a stream of pages one at a time and gives each block its page, its box and its kind.
- `weavon-understand` finds the reading order of pages with one, two or three columns, and keeps a title, an abstract or a figure that spans the columns above them. It removes running headers, running footers and page numbers. `UnderstandOptions::keep_headers_footers` keeps them as `Div` blocks.
- `weavon-understand` finds headings of levels 1 to 4 from the font size relative to the body text of a `DocumentSummary`, bullet and ordered lists with nesting, ruled and borderless tables with a header row and column alignments, monospace code blocks, and figures and tables with their captions. It removes the hyphen of a word that a line end splits, and keeps the hyphen of a compound word.
- A cancel token or a deadline of the `Context` stops `weavon-understand` at each page and in each long loop. `AnalysisMode` tells whether a result used a summary of all the pages, a summary of the earlier pages, or the page alone.
