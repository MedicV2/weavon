### Changed

- The container image `ghcr.io/weavon/weavon` now starts `FROM scratch` and holds the static musl program of the release. It holds no C library, no shell and no CA certificates. `/tmp` is writable for each user, so the temporary folders of Lua filters work with `docker run --user`.

### Added

- `packaging/aur/PKGBUILD` packages `weavon-bin` for the AUR from the static musl archives of `x86_64` and `aarch64`. `packaging/update_manifests.py` now also writes a release into the AUR package, the three winget manifests and, with `--source-sha256`, the homebrew-core formula.
