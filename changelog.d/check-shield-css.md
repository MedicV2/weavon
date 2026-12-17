### Added

- `weavon check --checks injection` and its alias `weavon scan` now read the `style` elements and the colors of an HTML file and of a Markdown file. The check finds an instruction to an AI model in an element that a style rule hides, for example by its class, its id, its element name, or an attribute. It also finds an instruction in text that has the color of its background, for example white text on a white page. A `style` element or a color no longer gives a `W_SHIELD_INCOMPLETE` error for the `markup-html-css` stage.
