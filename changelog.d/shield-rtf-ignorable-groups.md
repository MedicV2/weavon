### Fixed

- `weavon::shield` and `weavon check --checks injection` now find an instruction to an AI model in an RTF group that starts with `{\*` and a control word that the scan does not know. A reader skips such a group, so the finding has the rule `SHIELD-RTF-HIDDEN`. The font table, the generator, and the other groups that hold no text still give no finding.
