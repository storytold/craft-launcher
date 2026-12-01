//! The Craft App Suite: bundled data with a signed hosted startup snapshot.
//!
//! The list is data so a later version can fetch it from an API; [`SUITE`] is the built-in copy.
//!
//! Text here is English, the source the UI translates from: each `tagline` has a catalog row
//! keyed by the app id (`tr_ctx(app.id, app.tagline)` in `ui-egui`).

/// Who makes an app. Official apps live under [`GITHUB_OWNER`]; a community app is maintained
/// outside ArtCraft and is labelled as such wherever it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    Official,
    Community,
}

/// One app in the suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CraftApp {
    /// Machine name: repo, binary, package and asset stem (`photocraft`).
    pub id: &'static str,
    /// Display name (`PhotoCraft`).
    pub name: &'static str,
    /// What it's for, in a few words (English; the UI translates it by app id).
    pub tagline: &'static str,
    /// Brand colour (sRGB), for surfaces: getartcraft.com's `--app`.
    pub color: [u8; 3],
    /// The brand colour for text on a light background (the site's light `--app-ink`).
    pub ink_light: [u8; 3],
    /// The brand colour for text on a dark background (the site's dark `--app-ink`).
    pub ink_dark: [u8; 3],
    /// GitHub `owner/repo`.
    pub repo: &'static str,
    /// The repo's `owner/repo` before its owner was renamed, asked whenever `repo` has no release, so
    /// the launcher works on either side of the rename (MailCraft: `UCS-Care-Group` became `UCSLabs`).
    // lean: one former name; drop it once the old name stops redirecting (storytold/craft-launcher#1593).
    pub former_repo: Option<&'static str>,
    /// Older names its release assets may carry (`PdfCraft` shipped as `PrintCraft` until 0.2.1).
    pub former_ids: &'static [&'static str],
    /// Older display names its installers registered (`PdfCraft`'s MSI said `PrintCraft` until 0.2.1).
    pub former_names: &'static [&'static str],
    /// The `.app` bundle stem on macOS when it differs from `name` (`ArtCraft` for `ArtCraft Studio`).
    pub mac_bundle_name: Option<&'static str>,
    pub kind: AppKind,
    /// Who publishes it, as the card's byline shows it (`ArtCraft`, `Tangency Labs`).
    pub publisher: &'static str,
    /// The publisher its Windows installer names, when it isn't ArtCraft's (`Learning Machines LLC`).
    pub msi_publisher: Option<&'static str>,
    /// The bundle id when it isn't `ai.storyteller.<id>` (a community app brings its own).
    pub bundle: Option<&'static str>,
    /// Older bundle ids its Flatpak shipped under (`SolidCraft` was `ai.storyteller.solidcraft`).
    pub former_bundles: &'static [&'static str],
    /// Its website, when it isn't a page on getartcraft.com (a community app has its own).
    pub site: Option<&'static str>,
    /// The Apple Developer team whose Developer ID signature its macOS build must carry. `None`
    /// while those builds carry no signature the launcher can check: it then opens a copy that's
    /// there and links to the releases, but installs nothing.
    pub mac_team: Option<&'static str>,
    /// Pre-release label that stable versions of a fork carry (e.g. `mirai` for `0.18.2-mirai.1`).
    /// `None` for official apps.
    pub channel: Option<&'static str>,
}

impl CraftApp {
    /// This app has a separate Nightly destination on every host, even where installation refuses.
    /// Official upstream apps use the separate Nightly channel. Forks, community apps and the
    /// launcher itself use the ordinary version picker.
    pub fn has_separate_nightly_channel(&self) -> bool {
        self.kind == AppKind::Official && self.channel.is_none() && self.id != LAUNCHER_ID
    }

    /// `ai.storyteller.<id>`: macOS bundle id, Flatpak id and Linux desktop-file id.
    pub fn bundle_id(&self) -> String {
        self.bundle.map_or_else(|| format!("ai.storyteller.{}", self.id), str::to_string)
    }

    pub fn releases_url(&self) -> String {
        format!("https://github.com/{}/releases", self.repo)
    }

    pub fn repo_url(&self) -> String {
        format!("https://github.com/{}", self.repo)
    }

    /// The app's website: its page on getartcraft.com, or a community app's own site.
    pub fn website(&self) -> String {
        self.site.map_or_else(|| format!("https://getartcraft.com/apps/{}", self.id), str::to_string)
    }

    /// Whether the launcher installs this app from a `kind` package.
    pub fn installs(&self, kind: crate::PackageKind) -> bool {
        kind != crate::PackageKind::Dmg || self.mac_team.is_some()
    }

    /// Whether this app runs on the given operating system.
    pub fn runs_on(&self, os: crate::Os) -> bool {
        match os {
            crate::Os::FreeBsd => self.id != "artcraft",
            _ => true,
        }
    }

    /// Bundle ids this app may be installed under, current first.
    pub fn bundle_ids(&self) -> impl Iterator<Item = String> + '_ {
        std::iter::once(self.bundle_id()).chain(self.former_bundles.iter().map(ToString::to_string))
    }

    /// Asset stems this app's releases may use, current first.
    pub fn stems(&self) -> impl Iterator<Item = &'static str> + '_ {
        std::iter::once(self.id).chain(self.former_ids.iter().copied())
    }

    /// Display names this app's installers may have registered, current first.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        std::iter::once(self.name).chain(self.former_names.iter().copied())
    }

    /// The primary `.app` bundle stem on macOS (`ArtCraft` or `PhotoCraft`).
    pub fn mac_bundle_name(&self) -> &'static str {
        self.mac_bundle_name.unwrap_or(self.name)
    }

    /// Bundle stems a macOS `.app` may carry (`ArtCraft` and `ArtCraft Studio`), release name first.
    pub fn mac_bundle_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        let primary = self.mac_bundle_name();
        std::iter::once(primary)
            .chain(std::iter::once(self.name).filter(move |&n| n != primary))
            .chain(self.former_names.iter().copied().filter(move |&n| n != primary && n != self.name))
    }

    pub fn by_id(id: &str) -> Option<&'static CraftApp> {
        crate::hosted_catalog::apps().iter().find(|a| a.id == id)
    }
}

const fn app(
    id: &'static str,
    name: &'static str,
    tagline: &'static str,
    [color, ink_light, ink_dark]: [[u8; 3]; 3],
    repo: &'static str,
) -> CraftApp {
    CraftApp {
        id,
        name,
        tagline,
        color,
        ink_light,
        ink_dark,
        repo,
        former_repo: None,
        former_ids: &[],
        former_names: &[],
        mac_bundle_name: None,
        kind: AppKind::Official,
        publisher: "ArtCraft",
        msi_publisher: None,
        bundle: None,
        former_bundles: &[],
        site: None,
        mac_team: Some(ARTCRAFT_TEAM_ID),
        channel: None,
    }
}

// The bundled suite, in website display order, then the approved community apps.
// Mirai Reader/Words/Presentations/Calc are pinned in `catalog.toml` (channel `mirai`).
include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// The Apple Developer team that signs every official Craft App and ArtCraft Launcher (Learning
/// Machines LLC): the macOS side of the Windows publisher check.
pub const ARTCRAFT_TEAM_ID: &str = "DJ6XS33FX8";

/// ArtCraft's website: the upstream team's own page, linked from the fork's credit line.
pub const WEBSITE_URL: &str = "https://getartcraft.com";
/// The GitHub account every official Craft App's repository lives under. The release feed can
/// only move an app within it; a community app installs from its own repo, pinned in [`SUITE`].
pub const GITHUB_OWNER: &str = "storytold";
/// The GitHub account the Mirai forks (apps with `channel = Some("mirai")`) are published under.
pub const MIRAI_OWNER: &str = "mirasins";
/// The fork's community: its owner's GitHub account. Every link that invites the user to join,
/// ask or offer feedback opens this, not one of ArtCraft's spaces.
pub const COMMUNITY_URL: &str = "https://github.com/mirasins";
/// Where a problem with this fork is reported.
pub const ISSUES_URL: &str = "https://github.com/mirasins/mirai-launcher/issues";
/// The upstream project this fork is based on; the credit links here.
pub const UPSTREAM_URL: &str = "https://github.com/storytold/craft-launcher";

/// ArtCraft Launcher itself, described like a Craft App so it can update itself with the same
/// machinery (asset names `artcraft-launcher-<ver>-…`, bundle id `ai.storyteller.artcraft-launcher`,
/// `ArtCraft Launcher.app`). Not part of [`SUITE`].
pub const LAUNCHER: CraftApp = app(
    "artcraft-launcher",
    // An identifier here: the registry key and the macOS bundle it installs under. The fork's
    // name is shown through `crate::brand`.
    "ArtCraft Launcher",
    "Installs and updates the Craft App Suite",
    [[0x0b, 0x0b, 0x0c], [0x0b, 0x0b, 0x0c], [0xf2, 0xf1, 0xee]],
    "mirasins/mirai-launcher",
);

/// The launcher's own repo, checked so it can say when a newer launcher is out.
pub const LAUNCHER_REPO: &str = "mirasins/mirai-launcher";
/// The launcher's own asset stem.
pub const LAUNCHER_ID: &str = "artcraft-launcher";

include!(concat!(env!("OUT_DIR"), "/app_icons.rs"));

/// A Craft App's 128 px icon (PNG), fetched from the signed hosted catalog (or build-time cache):
/// the UI draws it, and the Linux install puts it in the desktop menu.
pub fn app_icon_png(id: &str) -> Option<&'static [u8]> {
    if let Some(icon) = crate::hosted_catalog::icon(id) {
        return Some(icon);
    }
    bundled_app_icon_png(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_app_has_its_icon() {
        for app in &SUITE {
            let png = app_icon_png(app.id).unwrap_or_else(|| panic!("no icon for {}", app.id));
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "{} icon isn't a PNG", app.id);
        }
        assert!(app_icon_png("notacraft").is_none());
    }

    /// Every catalog entry must have a distinct lookup key.
    #[test]
    fn suite_has_unique_ids() {
        assert!(SUITE.len() >= 20, "expected at least 20 apps in SUITE, got {}", SUITE.len());
        let mut ids: Vec<_> = SUITE.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SUITE.len());
        for a in &SUITE {
            // `Craft Anything` is `craft-anything`; Mirai apps keep their original ids.
            if a.id != "craft-anything" && a.channel.is_none() {
                assert_eq!(a.name.to_lowercase().replace(' ', "-"), a.id);
            }
            match a.kind {
                AppKind::Official if a.channel.is_some() => assert_eq!(a.repo.split('/').next(), Some(MIRAI_OWNER), "{}", a.id),
                AppKind::Official => assert_eq!(a.repo, format!("storytold/{}", a.id)),
                AppKind::Community => assert!(!a.repo.starts_with("storytold/"), "{} is community", a.id),
            }
        }
    }

    /// Every official app in the signed catalog uses the separate Nightly channel, while
    /// community apps keep the ordinary version picker. Also cross-check against the checked-in
    /// `craft-nightly-registry/v1` fixture copied from `storytold/craft-common-actions`.
    #[test]
    fn separate_nightly_channel_follows_official_apps_in_the_signed_catalog() {
        for app in &SUITE {
            assert_eq!(app.has_separate_nightly_channel(), app.kind == AppKind::Official && app.channel.is_none(), "{}", app.id);
        }
        assert!(CraftApp::by_id("craft-anything").unwrap().has_separate_nightly_channel());
        assert!(!CraftApp::by_id("pdfcraft").unwrap().has_separate_nightly_channel());
        assert!(!CraftApp::by_id("solidcraft").unwrap().has_separate_nightly_channel());
        assert!(!CraftApp::by_id("mailcraft").unwrap().has_separate_nightly_channel());
        assert!(!LAUNCHER.has_separate_nightly_channel());

        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../native/tests/fixtures/nightly-apps.json");
        let registry: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"))).unwrap();
        let apps = registry["apps"].as_object().unwrap_or_else(|| panic!("{path} has no apps table"));
        for (id, entry) in apps {
            if !entry["targets"].as_array().is_some_and(|targets| !targets.is_empty()) {
                continue;
            }
            let repository = entry["repository"].as_str().unwrap_or_else(|| panic!("{id} has no repository"));
            let app = CraftApp::by_id(id).unwrap_or_else(|| panic!("{id} is not in the catalog"));
            assert_eq!(app.kind, AppKind::Official, "{id}");
            if app.channel == Some("mirai") {
                assert_eq!(repository, format!("storytold/{id}"), "{id}");
                assert_ne!(app.repo, repository, "{id} must retain its fork");
                assert!(!app.has_separate_nightly_channel(), "{id} must not use the upstream Nightly channel");
            } else {
                assert_eq!(app.repo, repository, "{id}");
                assert!(app.has_separate_nightly_channel(), "{id} is in the registry but not the separate Nightly channel");
            }
        }
    }

    #[test]
    fn community_support_and_upstream_links_point_where_the_fork_says() {
        // Community and support lead to the fork owner's GitHub; issues to the fork's tracker.
        assert_eq!(COMMUNITY_URL, format!("https://github.com/{MIRAI_OWNER}"));
        assert!(ISSUES_URL.starts_with(&format!("https://github.com/{MIRAI_OWNER}/mirai-launcher")), "{ISSUES_URL}");
        // The credit keeps pointing at the original project and its own site.
        assert!(UPSTREAM_URL.starts_with("https://github.com/storytold/"), "{UPSTREAM_URL}");
        assert_eq!(UPSTREAM_URL, "https://github.com/storytold/craft-launcher");
        assert_eq!(WEBSITE_URL, "https://getartcraft.com");
    }

    #[test]
    fn solidcraft_is_a_community_app_with_its_own_bundle_id() {
        let sc = CraftApp::by_id("solidcraft").unwrap();
        assert_eq!(sc.kind, AppKind::Community);
        assert_eq!(sc.repo, "tangency-labs/solidcraft");
        assert_eq!(sc.bundle_id(), "io.tangencylabs.solidcraft");
        assert_eq!(sc.bundle_ids().collect::<Vec<_>>(), ["io.tangencylabs.solidcraft", "ai.storyteller.solidcraft", "ai.storyteller.solvecraft"]);
        let gc = CraftApp::by_id("gridcraft").unwrap();
        assert_eq!(gc.bundle_id(), "ai.storyteller.gridcraft");
        assert_eq!(gc.kind, AppKind::Official);
        assert_eq!(sc.website(), "https://solidcraft.io");
        assert!(sc.installs(crate::PackageKind::Dmg) && sc.installs(crate::PackageKind::Msi) && sc.installs(crate::PackageKind::Flatpak));
        assert_eq!(sc.mac_team, Some("G5QA5U5X2S"));
        assert_eq!(CraftApp::by_id("gridcraft").unwrap().mac_team, None);
    }

    #[test]
    fn mailcraft_is_a_community_app_not_installed_on_mac() {
        let mc = CraftApp::by_id("mailcraft").unwrap();
        assert_eq!(mc.kind, AppKind::Community);
        assert!(
            matches!((mc.repo, mc.former_repo), ("UCSLabs/mailcraft", Some("UCS-Care-Group/mailcraft")) | ("UCS-Care-Group/mailcraft", None)),
            "unexpected mailcraft repo: ({:?}, {:?})",
            mc.repo,
            mc.former_repo
        );
        assert_eq!(mc.bundle_id(), "io.github.billsecond.mailcraft");
        assert_eq!(mc.website(), "https://mailcraft.work");
        assert!(!mc.installs(crate::PackageKind::Dmg));
        assert!(mc.installs(crate::PackageKind::Msi) && mc.installs(crate::PackageKind::Flatpak));
    }

    #[test]
    fn texturecraft_is_an_official_app() {
        let app = CraftApp::by_id("texturecraft").unwrap();
        assert_eq!(app.kind, AppKind::Official);
        assert_eq!(app.repo, "storytold/texturecraft");
        assert_eq!(app.bundle_id(), "ai.storyteller.texturecraft");
        assert_eq!(app.website(), "https://getartcraft.com/apps/texturecraft");
        assert_eq!(app.mac_team, Some(ARTCRAFT_TEAM_ID));
    }

    #[test]
    fn materialcraft_is_an_official_app() {
        let app = CraftApp::by_id("materialcraft").unwrap();
        assert_eq!(app.kind, AppKind::Official);
        assert_eq!(app.repo, "storytold/materialcraft");
        assert_eq!(app.bundle_id(), "ai.storyteller.materialcraft");
        assert!(
            matches!(app.website().as_str(), "https://getartcraft.com/apps/materialcraft" | "https://github.com/storytold/materialcraft"),
            "unexpected materialcraft website: {}",
            app.website()
        );
        assert_eq!(app.mac_team, Some(ARTCRAFT_TEAM_ID));
    }

    #[test]
    fn anicraft_is_an_official_app() {
        let app = CraftApp::by_id("anicraft").expect("anicraft");
        assert_eq!(
            (app.kind, app.repo, app.bundle_id(), app.mac_team),
            (AppKind::Official, "storytold/anicraft", "ai.storyteller.anicraft".into(), Some(ARTCRAFT_TEAM_ID))
        );
        assert_eq!(app.website(), "https://github.com/storytold/anicraft");
    }

    #[test]
    fn craft_anything_is_an_official_app() {
        let ca = CraftApp::by_id("craft-anything").unwrap();
        assert_eq!(ca.kind, AppKind::Official);
        assert_eq!(ca.repo, "storytold/craft-anything");
        assert_eq!(ca.bundle_id(), "ai.storyteller.craft-anything");
        assert_eq!(ca.website(), "https://getartcraft.com/apps/craft-anything");
        assert_eq!(ca.mac_team, Some(ARTCRAFT_TEAM_ID));
    }

    #[test]
    fn pdfcraft_also_answers_to_printcraft() {
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        assert_eq!(pdf.stems().collect::<Vec<_>>(), ["pdfcraft", "printcraft"]);
        assert_eq!(pdf.names().collect::<Vec<_>>(), ["Mirai Reader", "PdfCraft", "PrintCraft"]);
        assert_eq!(pdf.website(), "https://github.com/mirasins/mirai-reader-pdfcraft-fork");
        let wc = CraftApp::by_id("wordcraft").unwrap();
        assert_eq!(wc.website(), "https://github.com/mirasins/mirai-words-wordcraft-fork");
        assert_eq!(wc.names().collect::<Vec<_>>(), ["Mirai Words", "WordCraft"]);
    }

    /// Apps can specify custom macOS bundle names and platform support.
    #[test]
    fn mac_bundle_names_and_platform_support() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        assert_eq!(photo.mac_bundle_name(), "PhotoCraft");
        assert_eq!(photo.mac_bundle_names().collect::<Vec<_>>(), ["PhotoCraft"]);
        assert!(photo.runs_on(crate::Os::FreeBsd));
        assert!(photo.runs_on(crate::Os::Linux));
        assert!(photo.runs_on(crate::Os::MacOs));
        assert!(photo.runs_on(crate::Os::Windows));

        let custom = CraftApp {
            former_names: &["ArtCraft"],
            mac_bundle_name: Some("ArtCraft"),
            ..app(
                "artcraft",
                "ArtCraft Studio",
                "AI image and video creation",
                [[47, 123, 245], [26, 91, 196], [127, 176, 255]],
                "storytold/artcraft",
            )
        };
        assert_eq!(custom.mac_bundle_name(), "ArtCraft");
        assert_eq!(custom.mac_bundle_names().collect::<Vec<_>>(), ["ArtCraft", "ArtCraft Studio"]);
        assert!(!custom.runs_on(crate::Os::FreeBsd));
        assert!(custom.runs_on(crate::Os::Linux));
        assert!(custom.runs_on(crate::Os::MacOs));
        assert!(custom.runs_on(crate::Os::Windows));
    }

    #[test]
    fn mirai_apps_install_from_their_forks() {
        for (id, upstream_name) in [("pdfcraft", "PdfCraft"), ("wordcraft", "WordCraft"), ("deckcraft", "DeckCraft"), ("gridcraft", "GridCraft")] {
            let app = CraftApp::by_id(id).unwrap();
            assert!(app.repo.starts_with(&format!("{MIRAI_OWNER}/mirai-")), "{id}: {}", app.repo);
            assert_eq!(app.kind, AppKind::Official);
            assert_eq!(app.channel, Some("mirai"));
            assert_eq!(app.mac_team, None);
            assert_eq!(app.publisher, "Mirai");
            assert_eq!(app.msi_publisher, None);
            // An installed upstream copy is still recognised, and updated in place.
            assert!(app.former_names.contains(&upstream_name), "{id} should list {upstream_name}");
        }
    }
}
