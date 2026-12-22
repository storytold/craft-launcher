#!/bin/sh
# deb/rpm post-install and post-remove of every Craft app: refresh the desktop, MIME and icon
# caches, and add the ArtCraft package repository, so a package installed from a release file
# then gets its updates from apt, dnf or zypper.
#
# Source: storytold/craft-common-actions scripts/linux-postinst.sh. Apps copy it unchanged to
# packaging/linux/postinst.sh; the packaging-lint action fails when a copy differs.
#
# The files are byte for byte those at https://getartcraft.com/apt/artcraft.sources,
# /rpm/artcraft.repo, /keys/artcraft.gpg and /keys/artcraft.asc, the same files ArtCraft Launcher
# writes. A source or .repo that names the URL under any name, enabled or not, means it is
# already set up, and nothing changes. The key is embedded, and nothing is fetched while
# installing; on dnf, the job's one refresh fetches the repository's metadata afterwards. To opt out, disable
# the source (Enabled: no, enabled=0) rather than delete it: a deleted one comes back with the
# next Craft package install or upgrade.
#
# rpm: rpm holds its lock until the transaction that runs this script ends, so the key can't be
# imported from here, and zypper refuses to refresh a repository whose key rpm doesn't know. The
# rpm side therefore, when a stable package signed by the ArtCraft key is installed, leaves a job
# behind that imports the key once rpm's lock is free, and only then writes the .repo and lets
# dnf trust the key for metadata. Should the job never get there (an image build that ends, a
# reboot), it writes no .repo, and ArtCraft Launcher still sets the repository up.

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
# same directory, so FILE is either absent or complete. Never replaces an existing FILE, nor a
# link of that name, even one created while this runs.
artcraft_put() {
  [ -e "$1" ] || [ -L "$1" ] && return 0
  tmp=$(mktemp "${1%/*}/.artcraft.XXXXXX") || return 1
  # ln, not mv: it refuses a FILE that appeared meanwhile, a dangling link included.
  if cat >"$tmp" && [ -s "$tmp" ] && chmod 0644 "$tmp" && ln -T "$tmp" "$1" 2>/dev/null; then
    rm -f "$tmp"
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
  key=$(mktemp) || return 1
  artcraft_apt_key "$key"
  rc=$?
  rm -f "$key"
  return "$rc"
}

# artcraft_apt_key STAGE: the key decoded once into STAGE, and nothing written unless that
# worked; then the keyring, so the source never names a keyring that is missing, and the source
# only when the keyring holds exactly this key.
artcraft_apt_key() {
  artcraft_key_gpg >"$1" && [ -s "$1" ] || return 1
  [ -d "$R/etc/apt/keyrings" ] || install -d -m 0755 "$R/etc/apt/keyrings" || return 1
  artcraft_put "$R/etc/apt/keyrings/artcraft.gpg" <"$1" || return 1
  cmp -s "$1" "$R/etc/apt/keyrings/artcraft.gpg" || return 0
  artcraft_apt_sources | artcraft_put "$R/etc/apt/sources.list.d/artcraft.sources"
}

# The .repo directory of zypper or dnf, whichever this system uses.
artcraft_rpm_dir() {
  if [ -d "$R/etc/zypp/repos.d" ] && command -v zypper >/dev/null 2>&1; then
    echo "$R/etc/zypp/repos.d"
  elif [ -d "$R/etc/yum.repos.d" ]; then
    echo "$R/etc/yum.repos.d"
  else
    return 1
  fi
}

artcraft_rpm_repo() {
  cat <<'EOF'
[artcraft]
# Signed metadata and signed packages: dnf verifies repomd.xml against its signature, imports the
# key below, and verifies the OpenPGP header signature inside every package it downloads.
name=ArtCraft Linux Packages
baseurl=https://getartcraft.com/rpm
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=https://getartcraft.com/keys/artcraft.asc
EOF
}

# Whether a stable (not -nightly) package signed by the ArtCraft signing subkey is installed.
# rpm adds a package to its database before it runs the package's %post, so this sees its own.
artcraft_rpm_stable() {
  rpm -qa --qf '%{NAME} %{DSAHEADER:pgpsig} %{RSAHEADER:pgpsig}\n' 2>/dev/null \
    | grep -v -- '-nightly ' | grep -qi 'key id 006daf6bb0ef334e'
}

# The job: the key, imported as soon as rpm's lock is free (within ten minutes), and only then the
# .repo, so the .repo never names a key rpm doesn't know. One job at a time: an upgrade runs this
# script as %post and as %postun.
artcraft_rpm_later() {
  lock="$R/run/artcraft-rpm-setup"
  mkdir "$lock" 2>/dev/null || return 0
  # The lock goes however the job ends, or every later install would skip setup until a reboot.
  trap 'rmdir "$lock" 2>/dev/null' EXIT
  trap 'exit 1' INT TERM
  artcraft_rpm_setup
}

artcraft_rpm_setup() {
  deadline=$(($(date +%s) + 600))
  [ -n "$R" ] && deadline=0
  [ -d "$R/etc/pki/rpm-gpg" ] || install -d -m 0755 "$R/etc/pki/rpm-gpg" || return 1
  key=$(mktemp) || return 1
  artcraft_key_asc >"$key" && [ -s "$key" ] && artcraft_put "$R/etc/pki/rpm-gpg/RPM-GPG-KEY-artcraft" <"$key"
  rc=$?
  # Not cmp: diffutils is not on every rpm system. The armour is text.
  [ "$(cat "$key")" = "$(cat "$R/etc/pki/rpm-gpg/RPM-GPG-KEY-artcraft")" ] || rc=1
  rm -f "$key"
  [ "$rc" -eq 0 ] || return 0
  # rpm refuses the import while a transaction holds its lock: again until it is free.
  until timeout 60 rpm --import "$R/etc/pki/rpm-gpg/RPM-GPG-KEY-artcraft" 2>/dev/null; do
    [ "$(date +%s)" -lt "$deadline" ] || return 1
    sleep 2
  done
  # Checked again: the package may have been erased, or a .repo added, during the wait.
  artcraft_rpm_stable || return 0
  dir=$(artcraft_rpm_dir) || return 0
  artcraft_mentioned getartcraft.com/rpm "$dir"/*.repo && return 0
  [ -e "$dir/artcraft.repo" ] || [ -L "$dir/artcraft.repo" ] && return 0
  artcraft_rpm_repo | artcraft_put "$dir/artcraft.repo" || return 1
  # dnf trusts metadata keys from a keyring of its own: one refresh with -y puts the key there.
  # Should it fail, dnf asks about the key on its next interactive run, and ArtCraft Launcher
  # retries it on each update.
  if [ "$dir" = "$R/etc/yum.repos.d" ] && command -v dnf >/dev/null 2>&1; then
    timeout 120 dnf -y -q makecache --repo artcraft || true
  fi
}

artcraft_rpm() {
  dir=$(artcraft_rpm_dir) || return 0
  artcraft_mentioned getartcraft.com/rpm "$dir"/*.repo && return 0
  # Some other file by that name: leave it, and dnf, alone.
  [ -e "$dir/artcraft.repo" ] || [ -L "$dir/artcraft.repo" ] && return 0
  command -v rpm >/dev/null 2>&1 || return 0
  # A Nightly alone, or an unsigned local build: nothing to set up, and no job.
  artcraft_rpm_stable || return 0
  if [ -n "$R" ]; then
    artcraft_rpm_later
  else
    # In the background, so the transaction this waits for can end.
    (trap '' HUP && artcraft_rpm_later) </dev/null >/dev/null 2>&1 &
  fi
}

# deb runs this as postinst ("configure") and postrm ("remove", "purge", ...); rpm as %post with
# a count of 1 or more, and %postun with 0 (erase) or 1 (upgrade). Remove, purge and erase leave
# the repository alone: other Craft apps and the launcher share it, and the package manager may
# be using it in the same transaction. A Nightly package (texturecraft-nightly, ...) adds no
# source: nightly installs keep to the Nightly channel.
case "${1:-}:${DPKG_MAINTSCRIPT_PACKAGE:-}" in
  *-nightly) ;;
  configure:*)
    (umask 022 && artcraft_apt) >/dev/null || true
    ;;
  [1-9]*:)
    (umask 022 && artcraft_rpm) >/dev/null 2>&1 || true
    ;;
esac
exit 0
