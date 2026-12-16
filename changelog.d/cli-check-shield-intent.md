### Added

- `weavon check --checks injection` and its alias `weavon scan` find instructions to an AI model in the visible text of a plain text file. The check finds an English instruction that tells the model to ignore its instructions and act for an attacker, a chat-role token such as `<|im_start|>system`, and a line such as `SYSTEM: ignore the user` that imitates a system message. Each finding is an error with the code `W_SHIELD_INJECTION` and the rule `SHIELD-ROLE-OVERRIDE`.
