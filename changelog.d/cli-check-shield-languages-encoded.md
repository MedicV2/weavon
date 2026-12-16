### Added

- `weavon check --checks injection` and its alias `weavon scan` find instructions to an AI model in 10 more languages in a plain text file. The languages are German, French, Spanish, Portuguese, Italian, Russian, Arabic, Chinese, Japanese, and Korean.
- The check also finds an instruction in base64 or hexadecimal text. It decodes the text first, and it joins base64 that wraps over lines. Each such finding is an error with the code `W_SHIELD_INJECTION` and the rule `SHIELD-ENCODED-PAYLOAD`.
- The scan of a plain text file now runs each stage that the file needs. So a clean plain text file gives no `W_SHIELD_INCOMPLETE` error, and the command exits with 0.
