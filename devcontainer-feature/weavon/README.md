# Install Weavon in a development container

Copy this folder to `.devcontainer/weavon` beside `devcontainer.json`.
Add the local Feature to the configuration and rebuild the container.

```json
{
  "features": {
    "./weavon": {}
  }
}
```

To select a release, set the string option `version` to its number with or without the leading `v`.
The default matches the repository version. Run `weavon --version` in the container to check it.

The installer runs as root. It selects the Linux archive for x86-64 or Arm64.
It uses the GNU build for glibc 2.35 or later. Otherwise it uses the static musl build.
On Debian and Alpine images, the installer can install missing download and archive tools.
Other images need a POSIX shell, curl, CA certificates, tar, gzip, awk, grep, and sha256sum.

The installer compares the archive with the release SHA-256 file before extraction.
To use an independent checksum, set `WEAVON_SHA256` to the lowercase digest of the target archive before the install.
The installer checks the binary version before it replaces `/usr/local/bin/weavon`.

For an offline install, set `WEAVON_RELEASE_DIR` to a local mirror.
Put the archive and its `.sha256` file in a subfolder named after the release tag.
Set `WEAVON_INSTALL_DIR` to select a different destination.
Run `python3 -B -m unittest discover -s devcontainer-feature -v` from the repository root to test the installer.
