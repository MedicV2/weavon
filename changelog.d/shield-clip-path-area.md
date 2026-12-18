### Fixed

- `weavon::shield` and `weavon check --checks injection` now find an instruction to an AI model in an HTML element whose `clip-path` shape has no area, for example `ellipse(0 0)`, `circle(0)`, a `polygon()` with points on one line, or an `inset()` whose opposite sides meet or overlap. A shape that shows a part of the element, such as `circle(0.5em)`, no longer hides the element.
