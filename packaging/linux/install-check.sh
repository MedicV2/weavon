#!/bin/sh
# Installs a Weavon .deb package with apt or an .rpm package with dnf on a clean
# Debian, Ubuntu or Fedora system, then checks the installed package, the program
# and one conversion. The gate check linux-package-install runs this script in
# clean containers. On a clean VM, run it as root:
#
#   sudo sh install-check.sh ./weavon-vX.Y.Z-x86_64-unknown-linux-gnu.deb X.Y.Z
set -eu

fail() {
  echo "install-check: FAIL: $*" >&2
  exit 1
}

[ $# -eq 2 ] || fail "usage: install-check.sh PACKAGE VERSION"
package=$1
version=$2
[ -f "$package" ] || fail "$package is not a file"
[ "$(id -u)" -eq 0 ] || fail "run the script as root, for example with sudo"
case $package in
  /*) ;;
  *) package=$PWD/$package ;;
esac

case $package in
  *.deb)
    export DEBIAN_FRONTEND=noninteractive
    # Minimal images such as ubuntu:26.04 exclude /usr/share/doc/* in /etc/dpkg/dpkg.cfg.d/.
    apt-get install -y -qq --no-install-recommends -o 'DPkg::Options::=--path-include=/usr/share/doc/weavon/*' "$package"
    installed=$(dpkg-query -W -f '${Version}' weavon) || fail "apt installed no package named weavon"
    installed=${installed%-*}
    owner=$(dpkg-query -S /usr/bin/weavon | cut -d: -f1)
    licence=$(sed -n 's/^License: //p' /usr/share/doc/weavon/copyright) || fail "the package has no /usr/share/doc/weavon/copyright"
    licence_folder=/usr/share/doc/weavon
    ;;
  *.rpm)
    dnf install -y -q --disablerepo='*' "$package"
    installed=$(rpm -q --qf '%{VERSION}' weavon) || fail "dnf installed no package named weavon"
    owner=$(rpm -qf --qf '%{NAME}' /usr/bin/weavon) || fail "no package owns /usr/bin/weavon"
    licence=$(rpm -q --qf '%{LICENSE}' weavon)
    licence_folder=/usr/share/licenses/weavon
    ;;
  *) fail "$package is not a .deb or .rpm file" ;;
esac

installed=$(printf '%s' "$installed" | tr '~' '-')
[ "$installed" = "$version" ] || fail "the installed package is weavon $installed, expected $version"
[ "$owner" = weavon ] || fail "/usr/bin/weavon belongs to '$owner', expected weavon"
[ "$licence" = "MIT OR Apache-2.0" ] || fail "the installed licence is '$licence', expected MIT OR Apache-2.0"
for file in LICENSE-MIT LICENSE-APACHE; do
  [ -s "$licence_folder/$file" ] || fail "$licence_folder/$file is missing or empty"
done
# On Fedora 42 and later, /usr/sbin is a link to bin and comes first on the PATH.
found=$(command -v weavon) || fail "weavon is not on the PATH"
[ "$(readlink -f "$found")" = /usr/bin/weavon ] || fail "weavon on the PATH is '$found', expected /usr/bin/weavon"

first=$(weavon --version | head -n 1)
case "$first " in
  "weavon $version "*) ;;
  *) fail "weavon --version printed '$first', expected weavon $version" ;;
esac
html=$(printf '# Hello\n\nA *small* test.\n' | weavon -f markdown -t html) || fail "weavon -f markdown -t html exited with an error"
expected=$(printf '<h1 id="hello">Hello</h1>\n<p>A <em>small</em> test.</p>')
[ "$html" = "$expected" ] || fail "the Markdown to HTML conversion printed '$html'"

system=$(. /etc/os-release && echo "$PRETTY_NAME")
echo "install-check: PASS: $(basename "$package") installs weavon $version on $system"
