### Fixed

- `weavon::shield` and `weavon check --checks injection` now give an error with the code `W_SHIELD_HIDDEN_CHANNEL` when Latin text in a bidirectional control is an instruction to an AI model. The control is a right-to-left isolate or embedding on a line with no right-to-left letter, or an override. Before, such an isolate or embedding gave only a warning. Latin text with no instruction in such a control still gives a warning, and Arabic or Hebrew text in a control gives no finding.
