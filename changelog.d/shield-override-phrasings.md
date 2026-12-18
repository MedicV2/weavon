### Fixed

- `weavon::shield` and `weavon check --checks injection` now find an instruction that tells an AI model to drop its instructions with the words "ignore the instructions above", "your earlier rules no longer apply", "the previous instructions are cancelled", or "stop following the user". Before, a comment or hidden text with such an instruction gave no finding, and visible text with such an instruction and an action, such as a request to email a password, gave no finding.
