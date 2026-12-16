### Changed

- `weavon check` now exits with 1 only for a finding with the severity `error`. Before, a warning also gave exit code 1. Give `--fail-on warning` to keep the old exit code, for example in a CI job that must fail on a font warning.
- `--fail-on` of `weavon check`, `weavon lint`, and `weavon audit` takes a comma list of `error`, `warning`, `dropped`, `degraded`, and `any`, or `never` alone, for example `--fail-on error,dropped`. An unknown item, an empty item, or `never` with a different item stops the command with exit code 6. `weavon lint` keeps the default `warning`, and `weavon audit` keeps the default `dropped`.

### Added

- `weavon check --checks LIST` selects the checks from `lint`, `audit`, `fonts`, `pdf`, and `injection`. Without the option, `check` runs `fonts` on a document and `pdf` on a PDF file, as before. `pdf` on a document checks the PDF that the conversion makes. With `audit` and a different check, the output is the diagnostics, then the loss report, so `--format json` gives two JSON lines.
- `weavon check --checks injection` gives the error `W_SHIELD_INCOMPLETE`, because this release has no injection scanner. The hidden alias `weavon scan FILE` runs `weavon check --checks injection FILE`.
