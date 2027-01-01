//! Reads a Windows shell link (`.lnk`, MS-SHLINK) and changes its icon, as bytes.
//!
//! Why it is done on the bytes (do not swap this for a writer that builds a new link):
//! - A link holds more than its target: a working folder, arguments, a hotkey, how the window
//!   opens, a comment. Building a new link drops what the person set. [`with_icon`] changes the
//!   icon fields only and copies every other byte.
//! - The target is read from the link's own target fields ([`target`]), never by looking for
//!   the path as text anywhere in the file: another program's link can name our folder as its
//!   working folder.
//! - No shell COM call and no script interpreter (antivirus incident, craft-launcher#974).
//!
//! Invariant: a link this module cannot read in full is reported as `None` or `false`, and the
//! caller leaves that shortcut alone. Everything here is pure and runs on every platform.

use std::ops::Range;
use std::path::Path;

const HEADER: usize = 0x4C;
/// The class id every shell link starts with, after its size field.
const LINK_CLSID: [u8; 16] = [0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];
const FLAGS_AT: usize = 0x14;
const ICON_INDEX_AT: usize = 0x38;

/// How the window opens (1 is a normal window), and the hotkey after it.
const SHOW_AT: usize = 0x3C;
const HOTKEY_AT: usize = 0x40;
const SHOW_NORMAL: u32 = 1;
const HAS_ID_LIST: u32 = 0x1;
const HAS_LINK_INFO: u32 = 0x2;
/// The five strings after the target, in file order: name, relative path, working folder,
/// arguments, icon location.
const STRING_FLAGS: [u32; 5] = [0x4, 0x8, 0x10, 0x20, 0x40];
const NAME: usize = 0;
const RELATIVE_PATH: usize = 1;
const WORKING_DIR: usize = 2;
const ARGUMENTS: usize = 3;
const ICON: usize = 4;
const IS_UNICODE: u32 = 0x80;
/// Advertised by the Windows Installer: the target is a product code, not a file.
const HAS_DARWIN_ID: u32 = 0x1000;
/// The icon is given again in an extra block, which wins over the icon string.
const HAS_EXP_ICON: u32 = 0x4000;
const ICON_ENVIRONMENT_BLOCK: u32 = 0xA000_0007;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes.get(at..at.checked_add(2)?).and_then(|b| b.try_into().ok()).map(u16::from_le_bytes)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at.checked_add(4)?).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
}

/// Where the parts of a link are.
struct Layout {
    flags: u32,
    link_info: Option<Range<usize>>,
    /// Each present string, with its length field.
    strings: [Option<Range<usize>>; 5],
    /// Where the icon string is, or would go.
    icon_at: usize,
    /// Where the extra blocks start.
    extra_at: usize,
}

fn layout(bytes: &[u8]) -> Option<Layout> {
    if u32_at(bytes, 0)? as usize != HEADER || bytes.get(4..20)? != LINK_CLSID {
        return None;
    }
    let flags = u32_at(bytes, FLAGS_AT)?;
    let mut at = HEADER;
    if flags & HAS_ID_LIST != 0 {
        at = at.checked_add(2 + usize::from(u16_at(bytes, at)?))?;
    }
    let mut link_info = None;
    if flags & HAS_LINK_INFO != 0 {
        let size = u32_at(bytes, at)? as usize;
        let end = at.checked_add(size.max(4))?;
        link_info = Some(at..end);
        at = end;
    }
    let unit = if flags & IS_UNICODE != 0 { 2 } else { 1 };
    let mut strings: [Option<Range<usize>>; 5] = Default::default();
    let mut icon_at = at;
    for (index, flag) in STRING_FLAGS.into_iter().enumerate() {
        if index == ICON {
            icon_at = at;
        }
        if flags & flag != 0 {
            let end = at.checked_add(2 + usize::from(u16_at(bytes, at)?) * unit)?;
            strings[index] = Some(at..end);
            at = end;
        }
    }
    (at <= bytes.len()).then_some(Layout { flags, link_info, strings, icon_at, extra_at: at })
}

/// Text stored as UTF-16LE. Unpaired surrogates are refused.
fn utf16(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    String::from_utf16(&units).ok()
}

/// Text stored in the system code page. Only ASCII reads the same in every code page, so
/// anything else is refused.
fn ansi(bytes: &[u8]) -> Option<String> {
    bytes.is_ascii().then(|| String::from_utf8_lossy(bytes).into_owned())
}

fn string(bytes: &[u8], layout: &Layout, index: usize) -> Option<String> {
    let body = bytes.get(layout.strings[index].clone()?)?.get(2..)?;
    if layout.flags & IS_UNICODE != 0 { utf16(body) } else { ansi(body) }
}

/// The NUL-ended text at `offset` in a LinkInfo block; `wide` for UTF-16.
fn info_text(info: &[u8], offset: u32, wide: bool) -> Option<String> {
    let rest = info.get(offset as usize..)?;
    if wide {
        let end = rest.as_chunks::<2>().0.iter().position(|pair| *pair == [0, 0])?;
        utf16(&rest[..end * 2])
    } else {
        ansi(&rest[..rest.iter().position(|byte| *byte == 0)?])
    }
}

/// The local path a LinkInfo block gives, or `None` for a network target.
fn info_target(info: &[u8]) -> Option<String> {
    let (header, flags) = (u32_at(info, 4)?, u32_at(info, 8)?);
    if flags & 1 == 0 {
        return None;
    }
    let wide_base = if header >= 0x24 { u32_at(info, 0x1C).filter(|offset| *offset != 0) } else { None };
    let (base, suffix) = match wide_base {
        Some(base) => {
            let suffix = u32_at(info, 0x20)?;
            (info_text(info, base, true)?, if suffix == 0 { String::new() } else { info_text(info, suffix, true)? })
        }
        None => (info_text(info, u32_at(info, 0x10)?, false)?, info_text(info, u32_at(info, 0x18)?, false)?),
    };
    Some(base + &suffix)
}

/// The path a target id list spells, when the list is in the plain form the launcher's writer
/// makes: This PC, a drive, then one item for each folder and the file. A name is ASCII, or
/// UTF-16 in the item type the writer uses for a name it cannot put in ASCII. `None` for a list
/// in any other form: its target cannot be told from here.
fn id_list_target(bytes: &[u8], layout: &Layout) -> Option<String> {
    if layout.flags & HAS_ID_LIST == 0 {
        return None;
    }
    let list = bytes.get(HEADER + 2..HEADER + 2 + usize::from(u16_at(bytes, HEADER)?))?;
    let text = |item: &[u8], from: usize| {
        let rest = item.get(from..)?;
        ansi(&rest[..rest.iter().position(|byte| *byte == 0)?]).filter(|name| !name.is_empty())
    };
    let wide = |item: &[u8], from: usize| {
        let rest = item.get(from..)?;
        let units = rest.as_chunks::<2>().0;
        utf16(&rest[..units.iter().position(|unit| *unit == [0, 0])? * 2]).filter(|name| !name.is_empty())
    };
    let (mut at, mut parts) = (0, Vec::new());
    for index in 0.. {
        let size = usize::from(u16_at(list, at)?);
        if size == 0 {
            break;
        }
        let item = list.get(at..at.checked_add(size)?)?;
        match (index, *item.get(2)?) {
            (0, 0x1F) => {}
            (1, 0x2F) => parts.push(text(item, 3)?.trim_end_matches('\\').to_string()),
            // A folder or a file: the name follows the size, date and attributes.
            (2.., 0x31 | 0x32) => parts.push(text(item, 14)?),
            // The same two, with the name in UTF-16.
            (2.., 0x35 | 0x36) => parts.push(wide(item, 14)?),
            _ => return None,
        }
        at += size;
    }
    (parts.len() >= 2).then(|| parts.join("\\"))
}

/// The file the link in `bytes` opens, when the link says so itself: its LinkInfo path, or, for
/// a link in the shape the launcher writes (no LinkInfo, the program as `./name` beside its
/// working folder), that folder and name. Windows opens such a link through its target id list,
/// not its working folder, so the list must spell the same file. Any other link is `None`.
pub fn target(bytes: &[u8]) -> Option<String> {
    let layout = layout(bytes)?;
    if let Some(info) = &layout.link_info {
        return info_target(bytes.get(info.clone())?);
    }
    let folder = string(bytes, &layout, WORKING_DIR)?;
    let relative = string(bytes, &layout, RELATIVE_PATH)?;
    let name = relative.strip_prefix("./").or_else(|| relative.strip_prefix(".\\"))?;
    if name.is_empty() || name.contains(['\\', '/']) || folder.is_empty() {
        return None;
    }
    let beside = format!("{}\\{name}", folder.trim_end_matches(['\\', '/']));
    id_list_target(bytes, &layout).is_some_and(|listed| same_path(&listed, &beside)).then_some(beside)
}

/// Whether two Windows paths are the same text, apart from ASCII case, the separator used and a
/// closing separator. Two spellings of one file that differ in another way (a short 8.3 name)
/// are not matched, which leaves that shortcut alone.
fn same_path(a: &str, b: &str) -> bool {
    let plain = |path: &str| path.replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    plain(a) == plain(b)
}

/// Whether the link in `bytes` may have its icon changed for the app at `exe`: it opens exactly
/// that file and is not advertised by the Windows Installer.
pub fn rewritable(bytes: &[u8], exe: &Path) -> bool {
    let plain = layout(bytes).is_some_and(|layout| layout.flags & HAS_DARWIN_ID == 0);
    plain && matches!((target(bytes), exe.to_str()), (Some(target), Some(exe)) if same_path(&target, exe))
}

/// Whether the link in `bytes` is one the launcher made for the app at `exe` and nobody has set
/// up since: it has no LinkInfo (Windows adds one when a person saves the link's properties),
/// no comment, no arguments, no hotkey and a normal window, and opens `exe` from its own folder.
/// A link that is made again loses all of those, so one that has any is not made again.
pub fn launcher_made(bytes: &[u8], exe: &Path) -> bool {
    let bare =
        layout(bytes).is_some_and(|layout| layout.link_info.is_none() && layout.strings[NAME].is_none() && layout.strings[ARGUMENTS].is_none());
    let plain_launch = u32_at(bytes, SHOW_AT) == Some(SHOW_NORMAL) && u16_at(bytes, HOTKEY_AT) == Some(0);
    bare && plain_launch && rewritable(bytes, exe)
}

/// The icon file the link in `bytes` names, if it names one.
pub fn icon(bytes: &[u8]) -> Option<String> {
    string(bytes, &layout(bytes)?, ICON)
}

/// The link in `bytes` showing the first picture in the file `icon`. Every other property is
/// kept byte for byte. `None` when the link cannot be read or cannot hold that path.
pub fn with_icon(bytes: &[u8], icon: &str) -> Option<Vec<u8>> {
    let layout = layout(bytes)?;
    let text: Vec<u8> = if layout.flags & IS_UNICODE != 0 {
        icon.encode_utf16().flat_map(u16::to_le_bytes).collect()
    } else {
        icon.is_ascii().then(|| icon.as_bytes().to_vec())?
    };
    let unit = if layout.flags & IS_UNICODE != 0 { 2 } else { 1 };
    let count = u16::try_from(text.len() / unit).ok()?;

    let mut out = bytes.get(..layout.icon_at)?.to_vec();
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&text);
    // The extra blocks, without the one that would give the old icon again. The closing block
    // (a size under 4) and anything this cannot read are copied as they are.
    let mut at = layout.extra_at;
    while let (Some(size), Some(kind)) = (u32_at(bytes, at), u32_at(bytes, at + 4)) {
        let Some(end) = at.checked_add(size as usize).filter(|end| size >= 8 && *end <= bytes.len()) else { break };
        if kind != ICON_ENVIRONMENT_BLOCK {
            out.extend_from_slice(&bytes[at..end]);
        }
        at = end;
    }
    out.extend_from_slice(&bytes[at..]);

    let flags = (layout.flags | STRING_FLAGS[ICON]) & !HAS_EXP_ICON;
    out[FLAGS_AT..FLAGS_AT + 4].copy_from_slice(&flags.to_le_bytes());
    out[ICON_INDEX_AT..ICON_INDEX_AT + 4].copy_from_slice(&0_i32.to_le_bytes());
    Some(out)
}

/// Builds links for tests, with the properties a person or an installer can set.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A link to build. The strings are name, relative path, working folder, arguments and icon.
    #[derive(Clone, Default)]
    pub(crate) struct Parts<'a> {
        /// The LinkInfo path, or `None` for a link with no LinkInfo.
        pub target: Option<&'a str>,
        /// The path the target id list spells, or `None` for a list with no items.
        pub listed: Option<&'a str>,
        /// Also store the LinkInfo path as UTF-16, as Windows does for a path that needs it.
        pub wide_target: bool,
        pub strings: [Option<&'a str>; 5],
        pub ansi: bool,
        pub more_flags: u32,
        pub show: u32,
        pub hotkey: u16,
        pub icon_index: i32,
        /// Extra blocks, each a kind and its payload. The closing block is added.
        pub extra: Vec<(u32, Vec<u8>)>,
    }

    fn link_info(target: &str, wide: bool) -> Vec<u8> {
        let header: u32 = if wide { 0x24 } else { 0x1C };
        // A volume block with an empty label.
        let mut volume = [0x11_u32, 3, 0x1234_5678, 0x10].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>();
        volume.push(0);
        // The code-page copy of a path that needs UTF-16 is not readable text.
        let narrow: Vec<u8> = target.chars().map(|c| if c.is_ascii() { c as u8 } else { 0xE9 }).chain([0]).collect();
        let base = header + volume.len() as u32;
        let suffix = base + narrow.len() as u32;
        let wide_base = suffix + 1;
        let wide_text: Vec<u8> = target.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let mut fields = vec![0, header, 1, header, base, 0, suffix];
        if wide {
            fields.extend([wide_base, wide_base + wide_text.len() as u32 - 2]);
        }
        let mut info: Vec<u8> = fields.into_iter().flat_map(u32::to_le_bytes).collect();
        info.extend(volume);
        info.extend(narrow);
        info.push(0);
        if wide {
            info.extend(wide_text);
        }
        let size = info.len() as u32;
        info[..4].copy_from_slice(&size.to_le_bytes());
        info
    }

    /// The id list for `path` in the form the launcher's writer makes, or one with no items.
    fn id_list(path: Option<&str>) -> Vec<u8> {
        let mut items: Vec<Vec<u8>> = Vec::new();
        if let Some(path) = path {
            let mut names = path.split('\\');
            items.push([&[0x1F, 0x50][..], &[0; 16]].concat());
            let drive = format!("{}\\", names.next().unwrap_or_default());
            let mut item = vec![0x2F];
            item.extend(drive.bytes().chain(std::iter::repeat(0)).take(22));
            items.push(item);
            let names: Vec<&str> = names.collect();
            for (index, name) in names.iter().enumerate() {
                let mut item = vec![if index + 1 == names.len() { 0x32 } else { 0x31 }];
                item.extend([0; 11]);
                item.extend(name.bytes().chain([0]));
                items.push(item);
            }
        }
        let mut list: Vec<u8> = items.iter().flat_map(|item| (item.len() as u16 + 2).to_le_bytes().into_iter().chain(item.iter().copied())).collect();
        list.extend([0, 0]);
        [&(list.len() as u16).to_le_bytes()[..], &list].concat()
    }

    pub(crate) fn build(parts: &Parts) -> Vec<u8> {
        let mut flags = HAS_ID_LIST | parts.more_flags | if parts.ansi { 0 } else { IS_UNICODE };
        let mut body = id_list(parts.listed);
        if let Some(target) = parts.target {
            flags |= HAS_LINK_INFO;
            body.extend(link_info(target, parts.wide_target));
        }
        for (text, flag) in parts.strings.iter().zip(STRING_FLAGS) {
            let Some(text) = text else { continue };
            flags |= flag;
            let units: Vec<u16> = text.encode_utf16().collect();
            body.extend((units.len() as u16).to_le_bytes());
            if parts.ansi {
                body.extend(text.as_bytes());
            } else {
                body.extend(units.into_iter().flat_map(u16::to_le_bytes));
            }
        }
        for (kind, payload) in &parts.extra {
            body.extend((payload.len() as u32 + 8).to_le_bytes());
            body.extend(kind.to_le_bytes());
            body.extend(payload);
        }
        body.extend(0_u32.to_le_bytes());

        let mut link = vec![0_u8; HEADER];
        link[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
        link[4..20].copy_from_slice(&LINK_CLSID);
        link[FLAGS_AT..FLAGS_AT + 4].copy_from_slice(&flags.to_le_bytes());
        link[ICON_INDEX_AT..ICON_INDEX_AT + 4].copy_from_slice(&parts.icon_index.to_le_bytes());
        link[0x3C..0x40].copy_from_slice(&parts.show.to_le_bytes());
        link[0x40..0x42].copy_from_slice(&parts.hotkey.to_le_bytes());
        link.extend(body);
        link
    }

    /// The link's name, relative path, working folder and arguments, then how its window opens
    /// and its hotkey: what a change of icon must leave as it was.
    pub(crate) fn kept(bytes: &[u8]) -> (Vec<Option<String>>, Vec<u8>) {
        let layout = layout(bytes).expect("a shell link");
        ((0..ICON).map(|index| string(bytes, &layout, index)).collect(), bytes[0x3C..0x44].to_vec())
    }

    /// The kinds of the link's extra blocks, in order.
    pub(crate) fn extra_kinds(bytes: &[u8]) -> Vec<u32> {
        let mut at = layout(bytes).expect("a shell link").extra_at;
        let mut kinds = Vec::new();
        while let Some(size) = u32_at(bytes, at).filter(|size| *size >= 8) {
            kinds.extend(u32_at(bytes, at + 4));
            at += size as usize;
        }
        kinds
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Parts, build, extra_kinds, kept};
    use super::*;

    const EXE: &str = r"C:\Program Files\ArtCraft\PhotoCraft\photocraft.exe";

    #[test]
    fn the_target_is_what_the_link_opens_not_text_found_in_it() {
        let exe = Path::new(EXE);
        let ours = Parts { target: Some(r"C:\PROGRAM FILES\ArtCraft\PhotoCraft\PhotoCraft.exe"), ..Parts::default() };
        assert!(rewritable(&build(&ours), exe), "the same file in another case");
        assert!(rewritable(&build(&Parts { ansi: true, ..ours.clone() }), exe), "strings in the code page");

        // Another copy of the program, started in our folder: the folder and the name are both
        // in the link, and it still opens something else.
        let folder = Some(r"C:\Program Files\ArtCraft\PhotoCraft");
        let other = Parts { target: Some(r"D:\Portable\photocraft.exe"), strings: [None, None, folder, None, None], ..Parts::default() };
        assert!(!rewritable(&build(&other), exe));
        // A folder whose name starts with ours.
        let old = Parts { target: Some(r"C:\Program Files\ArtCraft\PhotoCraft-old\photocraft.exe"), ..Parts::default() };
        assert!(!rewritable(&build(&old), exe));

        // The shape the launcher writes: no LinkInfo, the program beside its working folder.
        let made = Parts { listed: Some(EXE), show: 1, strings: [None, Some("./photocraft.exe"), folder, None, None], ..Parts::default() };
        assert!(rewritable(&build(&made), exe) && launcher_made(&build(&made), exe));
        // The same working folder and name, and a list that opens another copy or says nothing.
        let another = Parts { listed: Some(r"D:\Portable\photocraft.exe"), ..made.clone() };
        assert!(!rewritable(&build(&another), exe), "Windows opens what the id list names");
        assert!(!rewritable(&build(&Parts { listed: None, ..made.clone() }), exe), "a target that cannot be confirmed");
        // Made again, it would lose its hotkey or its window mode.
        assert!(!launcher_made(&build(&Parts { hotkey: 0x0641, ..made.clone() }), exe));
        assert!(!launcher_made(&build(&Parts { show: 7, ..made.clone() }), exe));
        let elsewhere = Parts { listed: Some(EXE), strings: [None, Some("./photocraft.exe"), Some(r"D:\Work"), None, None], ..Parts::default() };
        assert!(!rewritable(&build(&elsewhere), exe), "with no LinkInfo, a changed working folder leaves the target unknown");

        assert!(!rewritable(&build(&Parts { more_flags: HAS_DARWIN_ID, ..ours }), exe), "advertised by the installer");
        let link = build(&made);
        assert!(!rewritable(&link[..link.len() - 30], exe), "cut short");
        assert!(!rewritable(&link[4..], exe), "not a shell link");
        assert!(!rewritable(&[], exe));
    }

    #[test]
    fn a_target_outside_ascii_is_read_from_its_utf16_copy_only() {
        let path = r"C:\Users\Zoë\Apps\photocraft.exe";
        let wide = build(&Parts { target: Some(path), wide_target: true, ..Parts::default() });
        assert_eq!(target(&wide).as_deref(), Some(path));
        let narrow = build(&Parts { target: Some(path), ..Parts::default() });
        assert_eq!(target(&narrow), None, "a code-page path cannot be compared safely");
    }

    #[test]
    fn a_new_icon_changes_the_icon_and_keeps_every_other_property() {
        let strings = [Some("My editor"), Some(r"..\photocraft.exe"), Some(r"D:\Work"), Some("--safe-mode \"a b\""), Some(r"C:\old.ico")];
        let tracker = (0xA000_0003, vec![7_u8; 20]);
        for ansi in [false, true] {
            let parts = Parts {
                target: Some(EXE),
                strings,
                ansi,
                more_flags: HAS_EXP_ICON,
                show: 7,
                hotkey: 0x0641,
                icon_index: 3,
                extra: vec![(ICON_ENVIRONMENT_BLOCK, vec![1_u8; 12]), tracker.clone()],
                ..Parts::default()
            };
            let before = build(&parts);
            let after = with_icon(&before, r"C:\Profile\photocraft-1.ico").unwrap();

            assert_eq!(icon(&after).as_deref(), Some(r"C:\Profile\photocraft-1.ico"));
            assert_eq!(kept(&after), kept(&before), "name, paths, arguments, window and hotkey");
            assert_eq!(target(&after).as_deref(), Some(EXE));
            assert_eq!(extra_kinds(&after), vec![tracker.0], "the block that repeats the old icon is gone, the rest stay");
            assert_eq!(u32_at(&after, ICON_INDEX_AT), Some(0), "the first picture in the new file");
            assert_eq!(with_icon(&after, r"C:\Profile\photocraft-1.ico").as_ref(), Some(&after), "setting it again changes nothing");

            // A link that had no icon gets one, and nothing else moves.
            let bare = build(&Parts { strings: [strings[0], strings[1], strings[2], strings[3], None], more_flags: 0, ..parts });
            let set = with_icon(&bare, r"C:\i.ico").unwrap();
            assert_eq!((icon(&set).as_deref(), kept(&set)), (Some(r"C:\i.ico"), kept(&bare)));
        }
        let ansi = build(&Parts { target: Some(EXE), ansi: true, ..Parts::default() });
        assert_eq!(with_icon(&ansi, r"C:\Users\Zoë\i.ico"), None, "a code-page link cannot hold that path");
    }
}
