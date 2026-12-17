### Added

- Read encrypted PDF files that use revisions 2, 3, and 4 of the standard security handler, with RC4-40, RC4-128, or AES-128 encryption. A file with only an owner password opens with no password. The native options `--password` and `--password-env` give a user password or an owner password. A missing or wrong password stops the conversion with exit code 64, and the message does not show the password. `--compat=pandoc` refuses both options, as Pandoc does.
