#!/bin/sh
# deb/rpm post-install and post-remove of every Craft app: refresh the desktop, MIME and icon
# caches, and on a .deb install or upgrade add the ArtCraft apt repository, so a package
# installed from a release file then gets its updates from apt.
#
# Source: storytold/craft-common-actions scripts/linux-postinst.sh. Apps copy it unchanged to
# packaging/linux/postinst.sh; the packaging-lint action fails when a copy differs.
#
# The files are byte for byte those at https://getartcraft.com/apt/artcraft.sources and
# /keys/artcraft.gpg, the same files ArtCraft Launcher writes. A source that names the URL under
# any name, enabled or not, means it is already set up, and nothing changes. Nothing is fetched
# while installing. To opt out, disable the source (Enabled: no) rather than delete it: a deleted
# source comes back with the next Craft .deb install or upgrade.
#
# rpm gets no repository from here: rpm refuses a key import while it runs the transaction that
# runs this script, dnf5 checks repository metadata against a keyring of its own, and zypper
# fails to refresh a repository whose key it doesn't trust. ArtCraft Launcher sets up dnf and
# zypper outside any transaction.

# Every cache tool is optional; missing ones are skipped.
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database /usr/share/mime || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
elif command -v gtk4-update-icon-cache >/dev/null 2>&1; then
  gtk4-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi

# Only for tests: a directory standing in for /.
R="${ARTCRAFT_POSTINST_TEST_ROOT:-}"

# The ArtCraft Linux Release Signing Key, 2B76741B414AAD6CD33E631213A005C0B9D7C3ED.
artcraft_key_asc() {
  cat <<'EOF'
-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEaulK1xYJKwYBBAHaRw8BAQdAqHJeDCjY6Hx5FTn/hW+aqu6V394ubLk0
Zj3CbftDwFnNIkFydENyYWZ0IExpbnV4IFJlbGVhc2UgU2lnbmluZyBLZXnC
kwQTFgoAOxYhBCt2dBtBSq1s0z5jEhOgBcC518PtBQJq6UrXAhsBBQsJCAcC
AiICBhUKCQgLAgQWAgMBAh4HAheAAAoJEBOgBcC518PtGeUA/RjvULBTLlcc
c+2wtJkfjSnCV+cfPUMEGmW7XkZWkk51AP9w2A/WLv+79nREWEpZzI8LGK5E
jrNazP+sY0l7j5rFCM4zBGrpStcWCSsGAQQB2kcPAQEHQPl7XkQ1gWsvSPf/
T9b4m/UHcjJjBpSOtpYlWR56er5RwsAvBBgWCgAgFiEEK3Z0G0FKrWzTPmMS
E6AFwLnXw+0FAmrpStcCGwIAgQkQE6AFwLnXw+12IAQZFgoAHRYhBFaNwfaP
j67MeX88ewBtr2uw7zNOBQJq6UrXAAoJEABtr2uw7zNO7WkBAOHdlRZCkSD9
IPU6xPOiqZ7lz2qfiyqntLXyMaXX/WMSAP9FqPR/4hvJx/vp8QtPO6dxxNEv
tFKL8apIVyS0q/AeCQzqAP4i0aak3WJpOn1VzMjyaEpDlbsGSBkulYAXUkD9
Htj9mAD+NS+TqEr8HUCBt/7jazPonqqWHjOfe/4QixbOQIGv6gg=
=77LD
-----END PGP PUBLIC KEY BLOCK-----
EOF
}

# The binary keyring apt's Signed-By names: the armour's body, decoded.
artcraft_key_gpg() {
  artcraft_key_asc | sed -e '1,/^$/d' -e '/^=/d' -e '/^-----/d' | base64 -d
}

artcraft_apt_sources() {
  cat <<'EOF'
Types: deb
URIs: https://getartcraft.com/apt
Suites: stable
Components: main
Architectures: amd64 arm64 riscv64
Signed-By: /etc/apt/keyrings/artcraft.gpg
EOF
}

# artcraft_put FILE: write standard input to FILE, mode 0644, through a temporary file in the
# same directory, so FILE is either absent or complete. Never replaces an existing FILE.
artcraft_put() {
  [ -e "$1" ] && return 0
  tmp=$(mktemp "${1%/*}/.artcraft.XXXXXX") || return 1
  if cat >"$tmp" && [ -s "$tmp" ] && chmod 0644 "$tmp" && mv -f "$tmp" "$1"; then
    return 0
  fi
  rm -f "$tmp"
  return 1
}

# artcraft_mentioned URL FILE...: whether any FILE names URL, enabled or not.
artcraft_mentioned() {
  url=$1
  shift
  grep -qsF "$url" "$@"
}

artcraft_apt() {
  [ -d "$R/etc/apt/sources.list.d" ] || return 0
  artcraft_mentioned getartcraft.com/apt "$R/etc/apt/sources.list" \
    "$R"/etc/apt/sources.list.d/*.list "$R"/etc/apt/sources.list.d/*.sources && return 0
  [ -d "$R/etc/apt/keyrings" ] || install -d -m 0755 "$R/etc/apt/keyrings" || return 1
  # The keyring first, so the source never names a keyring that is missing.
  artcraft_key_gpg | artcraft_put "$R/etc/apt/keyrings/artcraft.gpg" || return 1
  # A keyring already there under that name that is not this key: no source that names it.
  artcraft_key_gpg | cmp -s - "$R/etc/apt/keyrings/artcraft.gpg" || return 0
  artcraft_apt_sources | artcraft_put "$R/etc/apt/sources.list.d/artcraft.sources"
}

# deb runs this as postinst ("configure") and postrm ("remove", "purge", ...); rpm as %post and
# %postun with a count, which does nothing here. Remove and purge leave the repository alone:
# other Craft apps and the launcher share it, and apt may be using it in the same transaction.
# A Nightly package (texturecraft-nightly, ...) adds no source: nightly installs keep to the
# Nightly channel.
case "${1:-}:${DPKG_MAINTSCRIPT_PACKAGE:-}" in
  *-nightly) ;;
  configure:*)
    (umask 022 && artcraft_apt) >/dev/null || true
    ;;
esac
exit 0
