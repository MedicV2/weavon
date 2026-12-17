### Added

- Read encrypted PDF files that use the AES-256 encryption of revisions 5 and 6 of the standard security handler. The options `--password` and `--password-env` give a user password or an owner password, as for the earlier revisions. When the password does not open the file, the reader tries it again after SASLprep, which applies the Unicode normalization NFKC. So a password in another Unicode form opens the file. A file whose `/Perms` value does not agree with its encryption dictionary stops the conversion with exit code 64.
