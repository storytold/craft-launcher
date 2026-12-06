//! OCR packs: engine model sets and language packs that the OCR page installs into the suite's
//! shared OCR folder, where every Craft app that reads text from images finds them
//! (craft-launcher#1821, storytold/pdfcraft#9300).
//!
//! Each pack is one folder, named after the pack, that holds its files and a small text manifest,
//! [`MANIFEST_FILE`], in the format PdfCraft reads (storytold/pdfcraft#9309): one `key = value` per
//! line, with a `sha256 = <file> <hex>` line for every file. An install writes the manifest last,
//! so a folder without one is unfinished and no app offers it.
//!
//! This module is pure: the pinned list, writing and reading manifests, and comparing what is
//! installed with the list. The native backend downloads, writes and removes.

/// The manifest's file name inside a pack folder (PdfCraft's `addon_manifest::MANIFEST_FILE`).
pub const MANIFEST_FILE: &str = "pdfcraft-ocr-model.txt";

/// Largest manifest read, in bytes (PdfCraft's limit).
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;

/// The shared OCR folder, under the per-user data folder: `%LOCALAPPDATA%\artcraft\ocr-models`,
/// `~/Library/Application Support/artcraft/ocr-models`, `$XDG_DATA_HOME/artcraft/ocr-models`.
/// It sits beside the suite's local AI model cache (`artcraft/models`).
pub const SHARED_FOLDER: [&str; 2] = ["artcraft", "ocr-models"];

/// Names another folder as the shared OCR folder (tests, portable setups). Every app reads it.
pub const FOLDER_ENV: &str = "CRAFT_OCR_MODELS";

/// The AI capability an online OCR service offers, for the "Recognize text" role in AI connections
/// (`craft-ai-core`'s well-known `document.ocr`).
pub const ONLINE_CAPABILITY: &str = "document.ocr";

const MAX_NAME: usize = 64;
const MAX_ENGINE: usize = 32;
const MAX_LABEL: usize = 200;
const MAX_SHORT: usize = 64;
const MAX_FILE_PATH: usize = 260;
const MAX_FILES: usize = 256;

/// One file of a pack, pinned to its address, size and SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackFile {
    /// Where it goes, relative to the pack folder.
    pub path: &'static str,
    pub url: &'static str,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: &'static str,
}

/// An engine's model set or a language pack that the OCR page offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pack {
    /// The folder name and the manifest's `name`, unique across the suite.
    pub name: &'static str,
    /// The engine that reads it (`ocrs`, `tesseract`).
    pub engine: &'static str,
    pub label: &'static str,
    /// The languages it reads, as tags.
    pub languages: &'static [&'static str],
    pub version: &'static str,
    /// SPDX id.
    pub licence: &'static str,
    /// Who made it, shown beside the licence.
    pub creator: &'static str,
    pub files: &'static [PackFile],
}

impl Pack {
    /// The download size in bytes.
    pub fn size(&self) -> u64 {
        self.files.iter().fold(0u64, |sum, f| sum.saturating_add(f.size))
    }

    /// The manifest an install writes last.
    pub fn manifest(&self) -> String {
        let mut text = String::from("# Written by ArtCraft Launcher. Craft apps that read text from images find this pack here.\n");
        text.push_str(&format!("name = {}\nengine = {}\nlabel = \"{}\"\n", self.name, self.engine, self.label));
        text.push_str(&format!("languages = {}\nversion = {}\nlicence = {}\n", self.languages.join(", "), self.version, self.licence));
        for file in self.files {
            text.push_str(&format!("sha256 = {} {}\n", file.path, file.sha256));
        }
        text
    }

    /// A pack in the pinned list, by name.
    pub fn by_name(name: &str) -> Option<&'static Pack> {
        PINNED.iter().find(|p| p.name == name)
    }

    /// How `installed` (the pack folder of the same name, if any) compares with this pack.
    pub fn state(&self, installed: Option<&Installed>) -> PackState {
        let Some(installed) = installed else { return PackState::Available };
        let same_files = installed.files.len() == self.files.len()
            && self.files.iter().all(|f| installed.files.iter().any(|(path, hex)| path == f.path && hex.eq_ignore_ascii_case(f.sha256)));
        if same_files { PackState::Installed } else { PackState::Different }
    }
}

/// How a pinned pack stands in the shared folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackState {
    /// No folder of that name.
    Available,
    /// Installed, with the files this list pins.
    Installed,
    /// A folder of that name lists other files: an older or newer release, or one the user made.
    /// Installing replaces it.
    Different,
    /// A folder of that name that apps skip although its manifest reads: a file it lists is
    /// missing. Installing replaces it; removing deletes it.
    Damaged,
    /// A folder of that name whose manifest can't be read or names another folder, so apps skip
    /// it. Installing replaces it; it can't be removed from the page, since nothing says it's a pack.
    Unreadable,
}

const TESSDATA_LICENCE: &str = "Apache-2.0";
const TESSDATA_VERSION: &str = "tessdata_fast-4.1.0";
const TESSDATA_CREATOR: &str = "Tesseract OCR (tessdata_fast)";

/// The packs the OCR page offers. The ocrs pair is the one PdfCraft's `cargo xtask models` fetches
/// (PdfCraft's ATTRIBUTION.toml). The Tesseract packs are `tessdata_fast` 4.1.0, for a Tesseract
/// that is already installed.
pub const PINNED: &[Pack] = &[
    Pack {
        name: "ocrs-latin",
        engine: "ocrs",
        label: "Built-in engine models (Latin alphabet)",
        languages: &["en"],
        version: "ocrs-onnx-2024",
        licence: "CC-BY-SA-4.0",
        creator: "Robert Knight (ocrs-models)",
        files: &[
            PackFile {
                path: "text-detection.onnx",
                url: "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx",
                size: 2_499_479,
                sha256: "a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe",
            },
            PackFile {
                path: "text-recognition.onnx",
                url: "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.onnx",
                size: 9_713_177,
                sha256: "86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5",
            },
        ],
    },
    Pack {
        name: "tesseract-eng",
        engine: "tesseract",
        label: "Tesseract language pack: English",
        languages: &["en"],
        version: TESSDATA_VERSION,
        licence: TESSDATA_LICENCE,
        creator: TESSDATA_CREATOR,
        files: &[PackFile {
            path: "eng.traineddata",
            url: "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/eng.traineddata",
            size: 4_113_088,
            sha256: "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
        }],
    },
    Pack {
        name: "tesseract-fra",
        engine: "tesseract",
        label: "Tesseract language pack: French",
        languages: &["fr"],
        version: TESSDATA_VERSION,
        licence: TESSDATA_LICENCE,
        creator: TESSDATA_CREATOR,
        files: &[PackFile {
            path: "fra.traineddata",
            url: "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/fra.traineddata",
            size: 1_130_365,
            sha256: "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca",
        }],
    },
    Pack {
        name: "tesseract-deu",
        engine: "tesseract",
        label: "Tesseract language pack: German",
        languages: &["de"],
        version: TESSDATA_VERSION,
        licence: TESSDATA_LICENCE,
        creator: TESSDATA_CREATOR,
        files: &[PackFile {
            path: "deu.traineddata",
            url: "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/deu.traineddata",
            size: 1_525_436,
            sha256: "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d",
        }],
    },
    Pack {
        name: "tesseract-spa",
        engine: "tesseract",
        label: "Tesseract language pack: Spanish",
        languages: &["es"],
        version: TESSDATA_VERSION,
        licence: TESSDATA_LICENCE,
        creator: TESSDATA_CREATOR,
        files: &[PackFile {
            path: "spa.traineddata",
            url: "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/spa.traineddata",
            size: 2_294_433,
            sha256: "6f2e04d02774a18f01bed44b1111f2cd7f3ba7ac9dc4373cd3f898a40ea6b464",
        }],
    },
];

/// A pack folder found in the shared folder, from its manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub engine: String,
    pub label: Option<String>,
    pub languages: Vec<String>,
    pub version: Option<String>,
    pub licence: Option<String>,
    /// `(path, hex)` for every `sha256` line, in order.
    pub files: Vec<(String, String)>,
}

/// What the OCR page shows: the shared folder and the pack folders in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    /// The shared folder, as shown to the user.
    pub dir: String,
    pub packs: Vec<FolderPack>,
}

/// One pack folder in the shared folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderPack {
    /// The folder's name.
    pub folder: String,
    /// Its manifest, or why it couldn't be read.
    pub manifest: Result<Installed, String>,
    /// Why apps skip it although its manifest reads: a file the manifest lists is missing.
    pub problem: Option<String>,
    /// Bytes on disk.
    pub size: u64,
}

impl Folder {
    /// How `pack` stands here, and why apps skip its folder when they do.
    pub fn state(&self, pack: &Pack) -> (PackState, Option<&str>) {
        let Some(found) = self.packs.iter().find(|p| p.folder == pack.name) else { return (PackState::Available, None) };
        match (&found.manifest, &found.problem) {
            (Err(why), _) => (PackState::Unreadable, Some(why)),
            (Ok(_), Some(why)) => (PackState::Damaged, Some(why)),
            (Ok(installed), None) => (pack.state(Some(installed)), None),
        }
    }
}

/// The answer to an install: done, or why not.
pub type InstallReply = std::sync::mpsc::Receiver<Result<(), String>>;

/// A pack folder name (and manifest `name`): `[A-Za-z0-9._-]`, 1 to 64 characters, starting with a
/// letter or digit, as PdfCraft requires.
pub fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn valid_engine(engine: &str) -> bool {
    (1..=MAX_ENGINE).contains(&engine.len()) && engine.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// A file path inside a pack: relative, `/`-separated, no empty, `.` or `..` component, no
/// backslash or drive, no component ending in `.` or a space, and no Windows device name, so it
/// means the same folder on every system (PdfCraft's rule).
pub fn valid_file_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_FILE_PATH || path.starts_with('/') || path.contains(['\\', ':']) {
        return false;
    }
    path.split('/').all(|part| !part.is_empty() && part != "." && part != ".." && !part.ends_with(['.', ' ']) && !is_device_name(part))
}

fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_lowercase();
    if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$") {
        return true;
    }
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|rest| {
            let mut chars = rest.chars();
            matches!((chars.next(), chars.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
        })
    };
    numbered("com") || numbered("lpt")
}

fn valid_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads a pack manifest. It follows PdfCraft's format and refuses what PdfCraft refuses (a
/// missing `name` or `engine`, a key set twice, a bad name, path or digest), each error naming its
/// line, so the page never lists a folder PdfCraft would skip. Unknown keys are ignored.
pub fn parse_manifest(text: &str) -> Result<Installed, String> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err(format!("the manifest is over {MAX_MANIFEST_BYTES} bytes"));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Installed::default();
    let (mut name, mut engine) = (None, None);
    let mut seen: Vec<&str> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line_no = index.saturating_add(1);
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected key = value"));
        };
        let key = key.trim();
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
        let key = if key.eq_ignore_ascii_case("license") { "licence" } else { key };
        if key != "sha256" {
            if seen.contains(&key) {
                return Err(format!("line {line_no}: {key} is set twice"));
            }
            seen.push(key);
        }
        let short = |max: usize| -> Result<String, String> {
            if value.chars().count() > max { Err(format!("line {line_no}: {key} is too long")) } else { Ok(value.to_string()) }
        };
        match key {
            "name" if valid_name(value) => name = Some(value.to_string()),
            "name" => return Err(format!("line {line_no}: {value:?} is not a valid name")),
            "engine" if valid_engine(value) => engine = Some(value.to_string()),
            "engine" => return Err(format!("line {line_no}: {value:?} is not a valid engine")),
            "label" => out.label = Some(short(MAX_LABEL)?),
            "version" => out.version = Some(short(MAX_SHORT)?),
            "licence" => out.licence = Some(short(MAX_SHORT)?),
            "languages" => out.languages = value.split([',', ' ', '\t']).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            "sha256" => {
                let (path, hex) = value.rsplit_once(char::is_whitespace).map(|(p, h)| (p.trim(), h.trim())).unwrap_or(("", value));
                if !valid_file_path(path) {
                    return Err(format!("line {line_no}: {path:?} is not a safe path inside the pack"));
                }
                if !valid_hex(hex) {
                    return Err(format!("line {line_no}: the SHA-256 is not 64 hex digits"));
                }
                if out.files.len() >= MAX_FILES {
                    return Err(format!("line {line_no}: more than {MAX_FILES} files"));
                }
                out.files.push((path.to_string(), hex.to_ascii_lowercase()));
            }
            _ => {}
        }
    }
    out.name = name.ok_or("the manifest has no name")?;
    out.engine = engine.ok_or("the manifest has no engine")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pinned_manifest_reads_back_as_the_pack_it_was_written_from() {
        for pack in PINNED {
            let installed = parse_manifest(&pack.manifest()).unwrap_or_else(|e| panic!("{}: {e}", pack.name));
            assert_eq!(installed.name, pack.name);
            assert_eq!(installed.engine, pack.engine);
            assert_eq!(installed.label.as_deref(), Some(pack.label));
            assert_eq!(installed.languages, pack.languages);
            assert_eq!(pack.state(Some(&installed)), PackState::Installed, "{}", pack.name);
            assert!(pack.files.iter().all(|f| valid_file_path(f.path) && valid_hex(f.sha256) && f.url.starts_with("https://")));
        }
        let mut names: Vec<_> = PINNED.iter().map(|p| p.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PINNED.len(), "pack names are folder names, so they must be unique");
    }

    #[test]
    fn a_folder_with_other_files_is_different_not_installed() {
        let pack = &PINNED[0];
        let mut installed = parse_manifest(&pack.manifest()).unwrap_or_default();
        installed.files[0].1 = "0".repeat(64);
        assert_eq!(pack.state(Some(&installed)), PackState::Different);
        installed.files.pop();
        assert_eq!(pack.state(Some(&installed)), PackState::Different);
        assert_eq!(pack.state(None), PackState::Available);
    }

    #[test]
    fn manifests_pdfcraft_would_skip_are_refused() {
        let good = "name = mine\nengine = ocrs\n";
        assert!(parse_manifest(good).is_ok());
        for bad in [
            "engine = ocrs\n",
            "name = mine\n",
            "name = mine\nname = again\nengine = ocrs\n",
            "name = ../up\nengine = ocrs\n",
            "name = mine\nengine = ocrs\nsha256 = ../x.onnx 00\n",
            &format!("name = mine\nengine = ocrs\nsha256 = ../x.onnx {}\n", "a".repeat(64)),
            &format!("name = mine\nengine = ocrs\nsha256 = nul.onnx {}\n", "a".repeat(64)),
            &format!("name = mine\nengine = ocrs\nsha256 = dir\\x.onnx {}\n", "a".repeat(64)),
            &format!("name = mine\nengine = ocrs\nsha256 = x.onnx. {}\n", "a".repeat(64)),
            "name = mine\nengine = ocrs\nno equals sign\n",
        ] {
            assert!(parse_manifest(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(parse_manifest(&format!("{good}# {}\n", "x".repeat(MAX_MANIFEST_BYTES))).is_err(), "an oversize manifest was accepted");
        assert!(
            parse_manifest(&format!("{good}sha256 = console.onnx {}\n", "a".repeat(64))).is_ok(),
            "a name that only starts like a device is fine"
        );
    }
}
