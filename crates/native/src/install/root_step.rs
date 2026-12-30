//! The part of a system-wide install that runs as root.
//!
//! A download is checked in the user's own folder, and the password prompt can stay open for a long
//! time after that. So the root step copies each download into a folder only root can write to,
//! compares the copy with the SHA-256 the download was checked against, and installs the copy.

use std::ffi::{OsStr, OsString};

use super::Checked;
#[cfg(any(target_os = "freebsd", test))]
use super::{CraftApp, Path, root_record};

/// Exit code of the root step when its copy isn't the file that was checked.
pub(super) const CHANGED: i32 = 65;
/// Exit code of the root step when it couldn't copy a download.
pub(super) const NOT_COPIED: i32 = 73;

/// Takes the number of downloads, a [`target`] for each, and a command. Runs the command with the
/// checked copies as its last arguments; each copy keeps its file name, which package tools read the
/// format from. Bytes added after the checked size are left out. Copies become readable to apt's
/// own user after verification. Exits with [`CHANGED`] for a different copy and [`NOT_COPIED`] if
/// preparing a copy fails, and otherwise with the command's own code (1 when the command ends with
/// one of those two). `sha256` is FreeBSD's own tool.
///
/// The user can still replace the download between the `-f` test and the copy, and opening a named
/// pipe waits for a writer. So `head` opens the file itself, under a limit of ten minutes; with
/// `< "$file"` the shell would do the waiting, outside the limit. The download's path can be a
/// relative one that starts with `-`, so `--` comes before it. Every other path is absolute.
const COPY_CHECKED: &str = r#"umask 022
dir=$(mktemp -d /var/tmp/artcraft-launcher.XXXXXX) || exit 73
trap 'rm -rf "$dir"' EXIT
trap 'exit 1' HUP INT TERM
count=$1
shift
n=0
while [ "$n" -lt "$count" ]; do
    n=$((n + 1))
    sum=${1%% *}
    file=${1#* }
    size=${file%% *}
    file=${file#* }
    shift
    copy=$dir/$n/${file##*/}
    { mkdir "$dir/$n" && [ -f "$file" ] && timeout 600 head -c "$size" -- "$file" > "$copy"; } || exit 73
    if command -v sha256sum >/dev/null; then
        actual=$(sha256sum < "$copy") || exit 73
    else
        actual=$(sha256 -q "$copy") || exit 73
    fi
    [ "${actual%% *}" = "$sum" ] || exit 65
    set -- "$@" "$copy"
done
chmod -R a+rX "$dir" || exit 73
"$@"
code=$?
case $code in
    65 | 73) exit 1 ;;
    *) exit "$code" ;;
esac
"#;

/// `download` as [`COPY_CHECKED`] reads it: its SHA-256, its size and its path, with a space between.
pub(super) fn target(download: &Checked) -> OsString {
    let mut target = OsString::from(format!("{} {} ", download.sha256.to_ascii_lowercase(), download.size));
    target.push(&download.file);
    target
}

/// The command line that runs `command` with checked copies of `targets` (see [`target`]) after its
/// own arguments. `command` starts with the absolute path of its program.
pub(super) fn with_checked_copies(command: &[impl AsRef<OsStr>], targets: &[OsString]) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["/bin/sh", "-c", COPY_CHECKED, "sh"].map(OsString::from).into();
    args.push(targets.len().to_string().into());
    args.extend(targets.iter().cloned());
    args.extend(command.iter().map(|a| a.as_ref().to_os_string()));
    args
}

/// Takes the app id, the bundle id, the path of the app's file list in the tree (see
/// [`root_record`]), [`root_record::COPY_AND_PROTECT`] with its arguments after the tree, and the
/// checked archive. Lays the archive out like `tree::unpack`, adds the list and runs that step.
/// Root's `tar` restores file flags and set-id bits unless it gets `--no-same-permissions`.
#[cfg(any(target_os = "freebsd", test))]
const UNPACK_AND_COPY: &str = r#"set -eu
app=$1
id=$2
list=$3
copy_step=$4
shift 4
# Bring the archive, the last argument, to the front.
n=$#
while [ "$n" -gt 1 ]; do
    set -- "$@" "$1"
    shift
    n=$((n - 1))
done
archive=$1
shift
work=${archive%/*}
new=$work/new
mkdir "$new"
tar --no-same-permissions -xzof "$archive" -C "$new"
# Only files and folders, as in `tree::unpack`.
other=$(find "$new" ! -type d ! -type f)
[ -z "$other" ] || exit 1
top=$new
# Quote nonprintable characters so each entry occupies one line.
listing=$(ls -Aq "$new")
if [ -n "$listing" ] && [ "$(printf '%s\n' "$listing" | wc -l)" -eq 1 ]; then
    for entry in "$new"/* "$new"/.[!.]* "$new"/..?*; do
        if [ -d "$entry" ] && [ ! -L "$entry" ]; then
            top=$entry
            break
        fi
    done
fi
if [ ! -f "$top/bin/$app" ]; then
    tree=$work/tree
    mkdir "$tree"
    place() {
        if [ -f "$top/$1" ] && [ ! -L "$top/$1" ]; then
            mkdir -p "$tree/$2"
            mv "$top/$1" "$tree/$2/"
        fi
    }
    place "$app" bin
    place "$app-cli" bin
    place "$id.desktop" share/applications
    place "$id.png" share/pixmaps
    top=$tree
fi
[ -f "$top/bin/$app" ] || exit 1
(cd "$top" && find . ! -type d ! -path "./$list") > "$work/files"
mkdir -p "$top/${list%/*}"
sed 's|^\./||' "$work/files" > "$top/$list"
printf '%s\n' "$list" >> "$top/$list"
/bin/sh -c "$copy_step" sh "$top/." "$@"
"#;

/// The command line that unpacks a checked copy of `download` and installs its tree into `prefix`,
/// with the list of its files that an uninstall reads.
#[cfg(any(target_os = "freebsd", test))]
pub(super) fn unpack_into(app: &CraftApp, prefix: &Path, download: &Checked) -> Vec<OsString> {
    let mut command: Vec<OsString> = ["/bin/sh", "-c", UNPACK_AND_COPY, "sh", app.id].map(OsString::from).into();
    command.push(app.bundle_id().into());
    command.push(root_record::relative(app.id).into());
    command.push(root_record::COPY_AND_PROTECT.into());
    command.push(prefix.into());
    command.extend(root_record::protected_paths(prefix, app.id).into_iter().map(OsString::from));
    with_checked_copies(&command, &[target(download)])
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use super::super::{PathBuf, SYSTEM_BIN_DIRS, find_in, root_outcome, tree};
    use super::*;

    /// `text` written to `file`, as a download that passed its checksum.
    fn checked_download(file: PathBuf, text: &str) -> Checked {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        checked(&file)
    }

    fn checked(file: &Path) -> Checked {
        Checked::new(file, &crate::http::sha256_file(file).unwrap()).unwrap()
    }

    /// Runs a root step's command line as this user.
    fn run_step(args: &[OsString]) -> Result<(), String> {
        root_outcome(std::process::Command::new(&args[0]).args(&args[1..]).status().unwrap().code())
    }

    /// A command that lists the paths it is given in `<out>` and their contents in `<out>.text`.
    fn listing(out: &Path) -> [&OsStr; 4] {
        ["/bin/sh".as_ref(), "-c".as_ref(), r#"printf '%s\n' "$@" > "$0"; cat "$@" > "$0.text""#.as_ref(), out.as_os_str()]
    }

    #[test]
    fn the_command_gets_checked_copies_that_are_gone_afterwards() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let one = checked_download(dir.path().join("a b/app.deb"), "one ");
        let mut two = checked_download(dir.path().join("c/app.deb"), "two");
        two.sha256.make_ascii_uppercase();
        let targets = [target(&one), target(&two)];
        assert_eq!(run_step(&with_checked_copies(&listing(&out), &targets)), Ok(()));
        assert_eq!(std::fs::read_to_string(dir.path().join("out.text")).unwrap(), "one two");
        let paths = std::fs::read_to_string(&out).unwrap();
        assert_eq!(paths.lines().count(), 2);
        for path in paths.lines() {
            assert!(path.starts_with("/var/tmp/") && path.ends_with("/app.deb"), "{path}");
            assert!(!Path::new(path).exists(), "{path}");
        }
        // The command's own failure stays readable, and isn't taken for a failed copy.
        for (code, expected) in [(7, 7), (CHANGED, 1), (NOT_COPIED, 1)] {
            let command = ["/bin/sh".to_string(), "-c".into(), format!("exit {code}")];
            assert_eq!(run_step(&with_checked_copies(&command, &targets)), root_outcome(Some(expected)));
        }
    }

    #[test]
    fn a_relative_download_named_like_an_option_is_copied() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let download = Checked { file: "-app.deb".into(), ..checked_download(dir.path().join("-app.deb"), "checked") };
        let args = with_checked_copies(&listing(&out), &[target(&download)]);
        let status = std::process::Command::new(&args[0]).args(&args[1..]).current_dir(dir.path()).status().unwrap();
        assert_eq!(root_outcome(status.code()), Ok(()));
        assert_eq!(std::fs::read_to_string(dir.path().join("out.text")).unwrap(), "checked");
    }

    #[test]
    fn nothing_runs_when_one_download_changed_or_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let same = checked_download(dir.path().join("a.deb"), "a");
        let other = checked_download(dir.path().join("b.deb"), "b");
        let args = with_checked_copies(&listing(&out), &[target(&same), target(&other)]);
        std::fs::write(&other.file, "c").unwrap();
        assert_eq!(run_step(&args), root_outcome(Some(CHANGED)));
        assert!(!out.exists());
        // No more than the download's size is copied, so what was added after it stays out.
        std::fs::write(&other.file, "b and more").unwrap();
        assert_eq!(run_step(&args), Ok(()));
        assert_eq!(std::fs::read_to_string(dir.path().join("out.text")).unwrap(), "ab");
        std::fs::remove_file(&out).unwrap();
        std::fs::remove_file(&other.file).unwrap();
        assert_eq!(run_step(&args), root_outcome(Some(NOT_COPIED)));
        assert!(!out.exists());
    }

    /// A stand-in `timeout` puts a named pipe in the download's place after the root step has tested
    /// the file, then runs the real `timeout` with a shorter limit.
    #[test]
    fn a_download_replaced_by_a_pipe_after_its_test_does_not_hold_up_the_step() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let download = checked_download(dir.path().join("app.deb"), "checked");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let real = find_in(&SYSTEM_BIN_DIRS, "timeout".as_ref()).unwrap();
        let script = format!(
            r#"#!/bin/sh
dir=${{0%/*}}
shift
rm "$dir/../app.deb" && mkfifo "$dir/../app.deb" || exit 1
{} 1 "$@"
code=$?
echo "$code" > "$dir/code"
exit "$code"
"#,
            real.display()
        );
        let stand_in = bin.join("timeout");
        std::fs::write(&stand_in, script).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let args = with_checked_copies(&listing(&out), &[target(&download)]);
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let status = std::process::Command::new(&args[0]).args(&args[1..]).env("PATH", path).status().unwrap();
        // 124: the limit ended the wait for a writer.
        assert_eq!(std::fs::read_to_string(bin.join("code")).unwrap(), "124\n");
        assert_eq!(status.code(), Some(NOT_COPIED));
        assert!(!out.exists());
    }

    #[test]
    fn a_checked_tarball_is_installed_with_a_list_the_uninstall_trusts() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let desktop = format!("share/applications/{}.desktop", app.bundle_id());
        let flat = ["top/wordcraft".to_string(), format!("top/{}.desktop", app.bundle_id()), "top/README".into()];
        let laid_out = ["top/bin/wordcraft".to_string(), format!("top/{desktop}")];
        let at_root = ["bin/wordcraft".to_string(), desktop.clone()];
        for entries in [&flat[..], &laid_out[..], &at_root[..]] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("wordcraft.tar.gz");
            super::super::tests::tarball(&file, &entries.iter().map(String::as_str).collect::<Vec<_>>());
            let download = checked(&file);
            let staging = dir.path().join("staging");
            let mut expected = tree::files(&tree::unpack(app, &file, &staging).unwrap()).unwrap();
            // The root step reads nothing from the staging folder.
            std::fs::remove_dir_all(&staging).unwrap();
            let prefix = dir.path().join("local");
            std::fs::create_dir(&prefix).unwrap();
            std::fs::set_permissions(&prefix, std::fs::Permissions::from_mode(0o755)).unwrap();
            let args = unpack_into(app, &prefix, &download);
            assert_eq!(run_step(&args), Ok(()));
            expected.push(root_record::relative(app.id));
            expected.sort();
            assert_eq!(tree::files(&prefix).unwrap(), expected);
            let mut owned: Vec<PathBuf> =
                root_record::owned(&prefix, app.id, std::fs::metadata(&prefix).unwrap().uid()).unwrap().into_iter().collect();
            owned.sort();
            assert_eq!(owned, expected.iter().map(|f| prefix.join(f)).collect::<Vec<_>>());

            std::fs::remove_dir_all(&prefix).unwrap();
            std::fs::create_dir(&prefix).unwrap();
            std::fs::write(&file, "changed").unwrap();
            assert_eq!(run_step(&args), root_outcome(Some(CHANGED)));
            assert_eq!(tree::files(&prefix).unwrap(), Vec::<PathBuf>::new());
        }

        // An archive without the app's binary installs nothing, and neither does one with a link.
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("local");
        std::fs::create_dir(&prefix).unwrap();
        let without = dir.path().join("without.tar.gz");
        super::super::tests::tarball(&without, &[&desktop]);
        let linked = dir.path().join("linked.tar.gz");
        let gz = flate2::write::GzEncoder::new(std::fs::File::create(&linked).unwrap(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o755);
        archive.append_data(&mut header, "bin/wordcraft", &b"hi"[..]).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        archive.append_link(&mut header, "bin/other", "/etc/passwd").unwrap();
        archive.into_inner().unwrap().finish().unwrap();
        for file in [without, linked] {
            assert!(run_step(&unpack_into(app, &prefix, &checked(&file))).is_err());
            assert_eq!(tree::files(&prefix).unwrap(), Vec::<PathBuf>::new());
        }
    }
}
