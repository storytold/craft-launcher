#!/bin/sh
# deb/rpm post-install and post-remove of every Craft app: refresh the desktop, MIME and icon
# caches, and add the ArtCraft package repository, so a package installed from a release file
# then gets its updates from apt, dnf or zypper.
#
# Source: storytold/craft-common-actions scripts/linux-postinst.sh. Apps copy it unchanged to
# packaging/linux/postinst.sh; the packaging-lint action fails when a copy differs.
#
# A source or .repo that names the URL under any name, enabled or not, means it is already
# set up. To opt out, disable it (Enabled: no, enabled=0). A deleted one comes back with the
# next stable install. The embedded key lets the install run offline. After the transaction,
# dnf's one refresh fetches the repository metadata.
#
# package.sh stamps only the staged postinstall copy with the exact stable RPM identity.
# rpm supplies a count, so the hook alone cannot distinguish %post from %postun or identify
# the package. Unstamped RPM hooks (including removals) only refresh desktop caches.
artcraft_package='@ARTCRAFT_PACKAGE@'

# A chrootless dpkg transaction must never update caches or repository files on the host.
[ -z "${DPKG_ROOT:-}" ] || [ "$DPKG_ROOT" = / ] || exit 0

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
  if [ -e "$1" ] || [ -L "$1" ]; then return 1; fi
  tmp=$(mktemp "${1%/*}/.artcraft.XXXXXX") || return 1
  # ln, not mv: it refuses a FILE that appeared meanwhile, a dangling link included.
  if cat >"$tmp" && [ -s "$tmp" ] && chmod 0644 "$tmp" && ln -T "$tmp" "$1" 2>/dev/null; then
    rm -f "$tmp"
    return 0
  fi
  rm -f "$tmp"
  return 1
}

# Match whole URI tokens, including in commented or disabled entries. A beta repository
# or a mirror with a similar hostname must not prevent stable updates.
artcraft_mentioned() {
  channel=$1
  shift
  # Schemes and hosts ignore case, paths do not. Accept explicit default ports
  # and quoted URI tokens in commented-out sources and disabled repositories.
  http='[Hh][Tt][Tt][Pp]'
  host='[Gg][Ee][Tt][Aa][Rr][Tt][Cc][Rr][Aa][Ff][Tt][.][Cc][Oo][Mm]'
  origin="($http://$host(:80)?|${http}[Ss]://$host(:443)?)"
  LC_ALL=C grep -qsE "(^|[[:space:]#=:,\"'])$origin/$channel/?([[:space:],#\"']|$)" "$@"
}

artcraft_apt() {
  sources="$R/etc/apt/sources.list.d"
  [ -d "$sources" ] || return 0
  artcraft_mentioned apt "$R/etc/apt/sources.list" "$sources"/*.list "$sources"/*.sources && return 0
  dest="$sources/artcraft.sources"
  if [ -e "$dest" ] || [ -L "$dest" ]; then
    # A link may be an intentional opt-out. Never bypass it.
    [ -f "$dest" ] && [ ! -L "$dest" ] || return 0
    dest="$sources/artcraft-stable.sources"
    if [ -e "$dest" ] || [ -L "$dest" ]; then return 0; fi
  fi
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
  keys="$R/etc/apt/keyrings"
  [ -d "$keys" ] || install -d -m 0755 "$keys" || return 1
  ring="$keys/artcraft.gpg"
  if [ ! -e "$ring" ]; then
    artcraft_put "$ring" <"$1" || return 1
  fi
  [ -f "$ring" ] && [ ! -L "$ring" ] && cmp -s "$1" "$ring" || return 0
  # Check effective access first. ACLs or ownership can grant _apt access even
  # where the other-mode bits alone do not. Never widen existing permissions.
  if [ -z "$R" ] && command -v setpriv >/dev/null 2>&1; then
    setpriv --reuid=_apt --regid=nogroup --clear-groups test -r "$ring" || return 0
  elif [ -z "$R" ] && command -v runuser >/dev/null 2>&1; then
    runuser -u _apt -- test -r "$ring" || return 0
  elif [ -z "$R" ] && command -v su >/dev/null 2>&1; then
    su -s /bin/sh -c 'test -r /etc/apt/keyrings/artcraft.gpg' _apt || return 0
  elif [ -z "$R" ]; then
    # No way to verify effective access. Never infer it from mode bits alone.
    return 0
  else
    # The isolated fixture root is not traversable by system accounts.
    for parent in "$R/etc" "$R/etc/apt" "$keys"; do
      case "$(stat -Lc %a "$parent")" in *[1357]) ;; *) return 0 ;; esac
    done
    case "$(stat -Lc %a "$ring")" in *[4567]) ;; *) return 0 ;; esac
  fi
  artcraft_apt_sources | artcraft_put "$dest"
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
EOF
  if [ "$dir" = "$R/etc/zypp/repos.d" ]; then echo autorefresh=1; fi
  cat <<'EOF'
gpgcheck=1
repo_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-artcraft
EOF
}

# Minimal rpm images do not always include cmp.
artcraft_rpm_key_ok() {
  [ -f "$key" ] && [ ! -L "$key" ] && [ "$(artcraft_key_asc)" = "$(cat "$key")" ]
}

# Every check is about the invoking build, including during an upgrade where an older
# signed version may still be installed. Ambiguous matches are not enough.
artcraft_rpm_needed() {
  [ ! -e "$dir/artcraft.repo" ] && [ ! -L "$dir/artcraft.repo" ] || return 1
  if artcraft_mentioned rpm "$dir"/*.repo ||
     grep -qsE '^[[:space:]]*\[artcraft\]' "$dir"/*.repo; then
    return 1
  fi
  format='%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH} %{DSAHEADER:pgpsig} %{RSAHEADER:pgpsig}\n'
  signature=$(LC_ALL=C rpm -q --qf "$format" "$artcraft_package" 2>/dev/null) || return 1
  case "$signature " in
    *'
'*) return 1 ;;
    "$artcraft_package "*'Key ID 006daf6bb0ef334e '*) return 0 ;;
    *) return 1 ;;
  esac
}

# A persistent inode and a kernel lock. Killing the worker cannot strand a lock directory.
artcraft_rpm_later() {
  # Wait through the previous worker's retry window and metadata refresh.
  # An upgrade can invalidate that worker's identity while the new one waits.
  wait_seconds=900
  [ -n "$R" ] && wait_seconds=5
  flock -w "$wait_seconds" 9 || return 1
  artcraft_rpm_needed || return 0
  deadline=$(($(date +%s) + 600))
  [ -n "$R" ] && deadline=0
  [ -d "$R/etc/pki/rpm-gpg" ] || install -d -m 0755 "$R/etc/pki/rpm-gpg" || return 1
  key="$R/etc/pki/rpm-gpg/RPM-GPG-KEY-artcraft"
  if [ ! -e "$key" ]; then
    artcraft_key_asc | artcraft_put "$key" || return 1
  fi
  artcraft_rpm_key_ok || return 0
  # rpm holds the transaction lock during %post. Stop retrying if the package disappears,
  # the key file changes, or an administrator configures or disables the repository.
  while artcraft_rpm_needed && artcraft_rpm_key_ok; do
    if timeout 60 rpm --import "$key" 2>/dev/null; then
      artcraft_rpm_needed && artcraft_rpm_key_ok || return 0
      artcraft_rpm_repo | artcraft_put "$dir/artcraft.repo" || return 1
      # dnf has a separate metadata keyring. The launcher retries a failed refresh.
      if [ "$dir" = "$R/etc/yum.repos.d" ] && command -v dnf >/dev/null 2>&1 && artcraft_rpm_key_ok; then
        timeout 120 dnf -y -q makecache --repo artcraft || true
      fi
      return 0
    fi
    [ "$(date +%s)" -lt "$deadline" ] || return 1
    sleep 2
  done
}

artcraft_rpm() {
  case "$artcraft_package" in ''|@*|skip|*-nightly-*) return 0 ;; esac
  dir=$(artcraft_rpm_dir) || return 0
  command -v flock >/dev/null 2>&1 || return 0
  artcraft_rpm_needed || return 0
  if [ -n "$R" ]; then
    artcraft_rpm_later 9>>"$R/run/artcraft-rpm-setup.lock"
  else
    # In the background, so the transaction this waits for can end.
    (trap '' HUP && artcraft_rpm_later 9>>/run/artcraft-rpm-setup.lock) </dev/null >/dev/null 2>&1 &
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
    [ "$artcraft_package" != skip ] || exit 0
    (umask 022 && artcraft_apt) >/dev/null || true
    ;;
  [1-9]*:)
    (umask 022 && artcraft_rpm) >/dev/null 2>&1 || true
    ;;
esac
exit 0
