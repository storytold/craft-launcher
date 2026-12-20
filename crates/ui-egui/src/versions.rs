//! Published-release selector. A choice changes the release used by future checks, not a running install.
use artcraft_launcher_core::catalog::{CraftApp, LAUNCHER, LAUNCHER_ID};
use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::VersionTrack;
use artcraft_launcher_core::release::{Asset, Release, choose_version, is_nightly};
use artcraft_launcher_core::{Os, version};
use egui::{RichText, Ui};

use crate::app::LauncherUi;
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

impl LauncherUi {
    /// The exact selected version, as distinct from following stable or nightly releases.
    pub(crate) fn pinned_version(&self, id: &str) -> Option<&str> {
        let track = if id == LAUNCHER_ID { Some(&self.settings.launcher_version) } else { self.settings.versions.get(id) };
        match track {
            Some(VersionTrack::Pinned(tag)) => Some(tag),
            _ => None,
        }
    }

    /// A lock beside a version opens a confirmation; clicking it never changes the saved choice.
    pub(crate) fn version_lock(&mut self, ui: &mut Ui, id: &str) {
        let Some(tag) = self.pinned_version(id).map(str::to_string) else {
            return;
        };
        let tip = crate::fmt(tl!("Version pinned to {version}. Click to unlock."), &[("version", &tag)]);
        if widgets::inline_glyph_button(ui, widgets::Glyph::Lock, &tip).clicked() {
            self.dialog = Some(crate::app::Dialog::UnlockVersion { app: id.to_string(), tag });
        }
    }

    /// Unlock only the choice the prompt showed: a newer choice made while it was open survives.
    fn unlock_version(&mut self, id: &str, tag: &str) {
        if self.pinned_version(id) != Some(tag) {
            return;
        }
        if id == LAUNCHER_ID {
            self.settings.launcher_version = VersionTrack::Stable;
        } else {
            self.settings.versions.remove(id);
            self.forget_checked_release(id);
        }
        self.configure();
        self.check_now_from_ui();
    }

    /// The checked release belongs to the selection that asked for it: when the selection
    /// changes, drop it until the new check answers, so a retained older release is never
    /// named as the latest (or compared against) under the new track. An ordinary refresh
    /// keeps it, including after a failed check.
    fn forget_checked_release(&mut self, id: &str) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.app.id == id) {
            entry.latest = None;
        }
    }

    /// Confirms returning to the latest stable release without directly installing anything.
    pub(crate) fn unlock_version_dialog(&mut self, ui: &mut Ui, id: &str, tag: &str) -> bool {
        let app = if id == LAUNCHER_ID {
            &LAUNCHER
        } else if let Some(app) = CraftApp::by_id(id) {
            app
        } else {
            return true;
        };
        ui.set_width(440.0f32.min((ui.ctx().content_rect().width() - 80.0).max(240.0)));
        ui.heading(tl!("Unlock version?"));
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(crate::fmt(
                tl!("{app} is pinned to {version}. Follow the latest release instead?"),
                &[("app", app.name), ("version", tag)],
            ))
            .wrap(),
        );
        ui.add_space(16.0);
        let (mut cancel, mut unlock) = (false, false);
        ui.horizontal(|ui| {
            cancel = widgets::button(ui, tl!("Cancel"), Kind::Secondary, 100.0).clicked();
            unlock = widgets::button(ui, tl!("Unlock"), Kind::Primary, 100.0).clicked();
        });
        if unlock {
            self.unlock_version(id, tag);
        }
        cancel || unlock
    }

    /// The per-app selector stays in its dialog. The launcher's selector is drawn in Settings.
    pub(crate) fn version_dialog(&mut self, ui: &mut Ui, id: &str) -> bool {
        let Some(app) = CraftApp::by_id(id) else {
            return true;
        };
        let t = Tokens::get(ui.ctx());
        ui.set_width(480.0f32.min((ui.ctx().content_rect().width() - 80.0).max(240.0)));
        ui.heading(format!("{} · {}", app.name, tl!("Choose version")));
        ui.add_space(8.0);
        let label = ui.label(tl!("Version"));
        // A choice keeps the dialog open: the Install button below follows it.
        self.version_combo(ui, id, app, 440.0, label.id);
        ui.add_space(10.0);
        ui.label(RichText::new(tl!("Your files may not open in older versions.")).color(t.muted));
        let nightly_note = if app.has_separate_nightly_channel() {
            // Its nightlies are not in this picker: they install separately on the Pre-Release page.
            tl!("Nightly builds use a separate install and settings. Stable updates stay unchanged.")
        } else {
            tl!("Enable automatic installs in Settings to follow new nightly builds.")
        };
        ui.label(RichText::new(nightly_note).color(t.muted));
        ui.add_space(12.0);
        let (mut close, mut install) = (false, false);
        ui.horizontal(|ui| {
            close = widgets::button(ui, tl!("Close"), Kind::Secondary, 100.0).clicked();
            if let Some((label, ready, why)) = self.chosen_install(id) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let resp = ui.add_enabled_ui(ready, |ui| widgets::button(ui, &label, Kind::Primary, 220.0)).inner;
                    let resp = match why {
                        Some(why) => resp.on_disabled_hover_text(why),
                        None => resp,
                    };
                    install = resp.clicked();
                });
            }
        });
        if install {
            // Installing keeps the new choice. May open the folder dialog in this one's place;
            // `dialogs` keeps it.
            self.version_before = None;
            match self.going_back_to(id) {
                // Picked by name, so the backend goes back to it, also to the latest release.
                Some(tag) => self.install_chosen(id, tag, None),
                None => self.install_app(id),
            }
            return true;
        }
        close
    }

    /// An install of `id` was asked for: the version chosen for it is no longer a draft, so
    /// [`Self::revert_version_choice`] leaves it alone.
    pub(crate) fn keep_version_choice(&mut self, id: &str) {
        if self.version_before.as_ref().is_some_and(|(app, _)| app == id) {
            self.version_before = None;
        }
    }

    /// The dialog closed without installing: the choice made in it was only a draft, so put the
    /// one it had before back, and check again so the card shows that release (Open, not Install).
    pub(crate) fn revert_version_choice(&mut self) {
        let Some((id, before)) = self.version_before.take() else {
            return;
        };
        if self.settings.versions.get(&id).cloned().unwrap_or_default() == before {
            return;
        }
        if before == VersionTrack::Stable {
            self.settings.versions.remove(&id);
        } else {
            self.settings.versions.insert(id.clone(), before);
        }
        self.forget_checked_release(&id);
        self.configure();
        self.check_now_from_ui();
    }

    /// The dialog's Install button for the chosen version: its label, whether that exact release has
    /// been checked, would install here ([`Self::version_installs`]) and isn't the installed copy,
    /// and why not when the install would be refused ([`Self::version_refusal`]). `None` when there
    /// is nothing to install (no choice the backend can answer, or a job already running).
    fn chosen_install(&self, id: &str) -> Option<(String, bool, Option<String>)> {
        let entry = self.entry(id)?;
        if !self.caps.manage_apps || entry.job.is_some() {
            return None;
        }
        let tag = match self.chosen_tag(entry) {
            Some(tag) => tag,
            None if self.version_track(id) == VersionTrack::Nightly && self.checking => {
                return Some((tl!("Checking…").to_string(), false, None));
            }
            None => return None,
        };
        let installed = entry.installed.as_ref().and_then(|i| i.version.as_ref());
        if installed.is_some() && installed == version::parse(&tag).as_ref() {
            return Some((tl!("Installed").to_string(), false, None));
        }
        let why = self.version_refusal(entry, &tag);
        let ready = self.version_installs(entry, &tag) == Some(true) && why.is_none();
        Some((crate::fmt(tl!("Install version {version}"), &[("version", &tag)]), ready, why))
    }

    /// The tag of the release the version dialog's Install installs: the pinned one, the nightly
    /// on screen, or the latest release. That is the one the version list names as the latest
    /// release, the row the person picked, while the list is in: until the checked release on
    /// screen is that one too, Install waits ([`Self::version_installs`]). `None` while there is
    /// none.
    fn chosen_tag(&self, entry: &crate::model::AppEntry) -> Option<String> {
        let release = entry.release();
        match self.version_track(entry.app.id) {
            VersionTrack::Pinned(tag) => Some(tag),
            VersionTrack::Nightly => release.filter(|r| is_nightly(r)).map(|r| r.tag.clone()),
            VersionTrack::Stable => {
                let checked = release.filter(|r| !r.prerelease)?;
                Some(self.listed_latest(entry.app).unwrap_or_else(|| checked.tag.clone()))
            }
        }
    }

    /// The newest stable release in `app`'s version list that installs here: the row labelled as
    /// the latest release. `None` until the list is in.
    fn listed_latest(&self, app: &CraftApp) -> Option<String> {
        let releases = self.version_lists.get(app.id)?.as_ref().ok()?;
        choose_version(releases, &VersionTrack::Stable).filter(|r| self.has_version_download(app, r)).map(|r| r.tag)
    }

    /// The tag the version dialog's Install goes back to by name: the latest release (or nightly)
    /// it shows, when that is older than the installed copy. `None` for an install, an update, or a
    /// pinned version, which the backend already treats as chosen by name.
    pub(crate) fn going_back_to(&self, id: &str) -> Option<String> {
        if matches!(self.version_track(id), VersionTrack::Pinned(_)) {
            return None;
        }
        let entry = self.entry(id)?;
        let installed = entry.installed.as_ref()?.version.as_ref()?;
        let tag = self.chosen_tag(entry)?;
        // Deliberately `is_newer`, not `is_ahead`: install routing must keep matching the
        // backend's downgrade guard, which treats a numeric-only copy as newer than the
        // pre-release its platform dropped the suffix from. `is_ahead` is for labels only.
        version::parse(&tag).is_some_and(|chosen| version::is_newer(installed, &chosen)).then_some(tag)
    }

    /// Whether version `tag` of `entry` can be installed now: `None` until the release on screen
    /// is that version (it is still being checked); else whether an install of it would go ahead
    /// here ([`AppEntry::installs_here`](crate::model::AppEntry::installs_here)). The card's
    /// "Install version X" and the version dialog's Install button both ask this.
    pub(crate) fn version_installs(&self, entry: &crate::model::AppEntry, tag: &str) -> Option<bool> {
        entry.release().filter(|r| r.tag == tag).map(|_| entry.installs_here(self.platform))
    }

    /// Why "Install version X" is disabled, for an installed copy the install would refuse to
    /// replace with it (a system binary, a repository package, a format the release doesn't
    /// have). The button can't explain on click, so its hover does.
    pub(crate) fn version_refusal(&self, entry: &crate::model::AppEntry, tag: &str) -> Option<String> {
        (entry.installed.is_some() && self.version_installs(entry, tag) == Some(false))
            .then(|| crate::fmt(tl!("ArtCraft Launcher can't install version {version} over this copy."), &[("version", tag)]))
            .or_else(|| self.no_way_back(entry, tag))
    }

    /// Why going back to `tag` won't start. A system package (Debian, RPM, pacman) never goes
    /// back: the backend has no way to put the installed version back if it fails. A Windows
    /// Installer copy whose release isn't published any more asks first instead
    /// ([`Event::GoBackFallback`](artcraft_launcher_core::protocol::Event::GoBackFallback)).
    /// `None` when going back would start or ask first.
    pub(crate) fn no_way_back(&self, entry: &crate::model::AppEntry, tag: &str) -> Option<String> {
        use artcraft_launcher_core::InstallSource::{Deb, Pacman, Rpm};
        let installed = entry.installed.as_ref()?;
        let have = installed.version.as_ref()?;
        (matches!(installed.source, Deb | Rpm | Pacman) && version::parse(tag).is_some_and(|chosen| version::is_newer(have, &chosen))).then(|| {
            crate::fmt(tl!("Going back to an older version of {app} isn't available for this kind of install yet."), &[("app", entry.app.name)])
        })
    }

    pub(crate) fn version_combo(&mut self, ui: &mut Ui, id: &str, app: &CraftApp, width: f32, label: egui::Id) -> bool {
        self.version_combo_in(ui, id, app, Some(width), label)
    }

    /// The details page's version dropdown (Jeremy's mockup, 03/12): as wide as its version, about
    /// 84 px, square, outlined like the buttons above it, with an outline chevron. It shows only the
    /// version; the list beside it still names the latest release.
    pub(crate) fn version_combo_compact(&mut self, ui: &mut Ui, id: &str, app: &CraftApp, label: egui::Id) -> bool {
        let t = Tokens::get(ui.ctx());
        ui.scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for (state, fill) in
                [(&mut widgets.inactive, egui::Color32::TRANSPARENT), (&mut widgets.hovered, t.hover), (&mut widgets.active, t.pressed)]
            {
                state.weak_bg_fill = fill;
                state.bg_fill = fill;
                state.bg_stroke = t.hairline();
                state.corner_radius = egui::CornerRadius::ZERO;
                state.expansion = 0.0;
            }
            widgets.open = widgets.hovered;
            ui.spacing_mut().interact_size.y = crate::density::table_control_h(ui);
            self.version_combo_in(ui, id, app, None, label)
        })
        .inner
    }

    /// [`Self::version_combo`] at `width`, or the compact details style when `width` is `None`.
    fn version_combo_in(&mut self, ui: &mut Ui, id: &str, app: &CraftApp, width: Option<f32>, label: egui::Id) -> bool {
        let t = Tokens::get(ui.ctx());
        let choice = if id == LAUNCHER_ID { self.settings.launcher_version.clone() } else { self.version_track(id) };
        let list = self.version_lists.get(id).cloned();
        let mut picked = None;
        // The newest stable release that installs here is labelled as the latest, and choosing it
        // follows new releases. Until the list is in, a plain "Latest release" row keeps that choice.
        let latest = self.listed_latest(app);
        let latest_label = |tag: &str| crate::fmt(tl!("{version} (latest release)"), &[("version", tag)]);
        let compact = width.is_none();
        let summary = match &choice {
            VersionTrack::Stable if compact => latest.as_deref().map_or_else(|| tl!("Latest release").to_string(), bare_version),
            VersionTrack::Stable => latest.as_deref().map_or_else(|| tl!("Latest release").to_string(), latest_label),
            VersionTrack::Nightly => tl!("Nightly").to_string(),
            VersionTrack::Pinned(tag) if compact => bare_version(tag),
            VersionTrack::Pinned(tag) => tag.clone(),
        };
        // The combo already scrolls its entire menu. Keep every ordinary choice
        // in that one scroll region. Rows touch: with a gap, the selected row's
        // highlight covers only part of its slot and the spacing looks uneven around it.
        let mut list = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let option_size = egui::vec2(ui.available_width(), 42.0);
            if latest.is_none()
                && ui.add(egui::Button::selectable(choice == VersionTrack::Stable, tl!("Latest release")).min_size(option_size)).clicked()
            {
                picked = Some(VersionTrack::Stable);
            }
            if !app.has_separate_nightly_channel() {
                let nightly = list
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .is_some_and(|releases| releases.iter().any(|release| is_nightly(release) && self.has_version_download(app, release)));
                let label = if nightly { tl!("Nightly") } else { tl!("Nightly (none published yet)") };
                if ui.add_enabled(nightly, egui::Button::selectable(choice == VersionTrack::Nightly, label).min_size(option_size)).clicked() {
                    picked = Some(VersionTrack::Nightly);
                }
            }
            match &list {
                None => {
                    ui.spinner();
                    ui.label(tl!("Checking…"));
                }
                Some(Err(why)) => {
                    ui.label(RichText::new(why).color(t.bad));
                }
                Some(Ok(releases)) => {
                    if releases.is_empty() {
                        ui.label(tl!("No release published yet"));
                    }
                    for r in releases {
                        if (app.has_separate_nightly_channel() && artcraft_launcher_core::release::separate_channel_nightly(r))
                            || !self.has_version_download(app, r)
                        {
                            continue;
                        }
                        let pin = VersionTrack::Pinned(r.tag.clone());
                        let (selected, text, track) = if latest.as_ref() == Some(&r.tag) {
                            (choice == VersionTrack::Stable || choice == pin, latest_label(&r.tag), VersionTrack::Stable)
                        } else {
                            (choice == pin, r.tag.clone(), pin)
                        };
                        if self.version_row(ui, selected, text, app, r, option_size).clicked() {
                            picked = Some(track);
                        }
                    }
                }
            }
        };
        if let Some(width) = width {
            egui::ComboBox::from_id_salt(("version", id))
                .selected_text(summary)
                .width(width)
                .height(390.0)
                .show_ui(ui, &mut list)
                .response
                .labelled_by(label);
        } else {
            // The details card's own list, which opens inside the card (version_menu.rs).
            if let Some(pick) = self.version_menu(ui, app, &summary, &choice, latest.as_deref(), label) {
                // Only a look at that version (version_preview.rs). The row's Install asks for it
                // by name, so the backend installs that release, newer or older, and sending
                // that install is what keeps the choice.
                self.preview_version(id, pick.track);
                if let Some(tag) = pick.install {
                    self.install_chosen(id, tag, None);
                }
                return true;
            }
        }
        if let Some(track) = picked {
            if id == LAUNCHER_ID {
                self.settings.launcher_version = track;
            } else {
                // Keep the checked release here: the dialog's Install acts on it. It is
                // dropped when the choice is reverted or unlocked instead.
                if track == VersionTrack::Stable {
                    self.settings.versions.remove(id);
                } else {
                    self.settings.versions.insert(id.to_string(), track);
                }
            }
            // Refresh the checked release before the new main action can install it.
            self.configure();
            self.check_now_from_ui();
            return true;
        }
        false
    }

    /// Launcher downgrades are manual. Only offer the published release selected above.
    pub(crate) fn launcher_version_notes(&self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        if !matches!(self.settings.launcher_version, VersionTrack::Pinned(_) | VersionTrack::Nightly) {
            return;
        }
        // The gap under the card above only comes with a note, so a page without one ends at the card.
        ui.add_space(crate::density::block_gap(ui));
        if let VersionTrack::Pinned(tag) = &self.settings.launcher_version {
            if let Some(release) =
                self.version_lists.get(LAUNCHER_ID).and_then(|r| r.as_ref().ok()).and_then(|releases| releases.iter().find(|r| &r.tag == tag))
                && self.has_version_download(&LAUNCHER, release)
                && ui.link(tl!("Download selected version")).clicked()
            {
                let url = self
                    .platform
                    .and_then(|p| crate::views::launcher_download(release, p, crate::settings::is_flatpak_sandbox()))
                    .unwrap_or_else(|| release.html_url.clone());
                widgets::open_external_link(ui.ctx(), &url);
            }
            ui.label(RichText::new(tl!("Older launcher versions require a manual reinstall.")).color(t.muted));
        }
        if self.settings.launcher_version == VersionTrack::Nightly {
            ui.label(RichText::new(tl!("Enable automatic installs in Settings to follow new nightly builds.")).color(t.muted));
        }
    }

    /// One release in the version list: its tag, and at the right, muted, the day it came out and
    /// the size of the package this machine would download, each left out when unknown. On the
    /// selected row they take the row's own text colour, as muted grey is unreadable on the
    /// accent. The row stays named by its tag; the date and size are its description.
    fn version_row(&self, ui: &mut Ui, selected: bool, text: String, app: &CraftApp, r: &Release, size: egui::Vec2) -> egui::Response {
        let facts = version_facts(r.published_at.map(crate::views::date_text), self.version_asset(app, r).map(|a| a.size));
        let mut button = egui::Button::selectable(selected, text).min_size(size);
        if !facts.is_empty() {
            let galley = egui::WidgetText::from(RichText::new(&facts).size(12.5).color(egui::Color32::PLACEHOLDER)).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            let muted = Tokens::get(ui.ctx()).muted;
            // Painted, not a text atom: a text atom would join the row's name.
            button = button.right_text(egui::Atom::paint(galley.size(), move |ui, args| {
                let at = egui::Align2::LEFT_CENTER.align_size_within_rect(galley.size(), args.rect).min;
                ui.painter().galley(at, galley.clone(), if selected { args.fallback_text_color } else { muted });
            }));
        }
        let response = ui.add(button);
        if !facts.is_empty() {
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(facts));
        }
        response
    }

    /// The package this machine would download for `r`: the one the launcher updates itself from
    /// or the app installs or updates from. `None` where the UI can't tell which.
    fn version_asset<'r>(&self, app: &CraftApp, r: &'r Release) -> Option<&'r Asset> {
        if app.id == LAUNCHER_ID {
            return self.launcher_version_asset(r);
        }
        self.install_asset(self.entry(app.id)?, r)
    }

    /// The launcher's own package of `r`: the format the running copy was installed as, which its
    /// self-update downloads. Until the backend knows that, the manual download (on the web, the
    /// only one), except on Linux, where the running copy's format is anyone's guess.
    fn launcher_version_asset<'r>(&self, r: &'r Release) -> Option<&'r Asset> {
        let platform = self.platform?;
        match self.backend.launcher_kind() {
            Some(kind) => pick_asset(r, &[LAUNCHER_ID], platform, &[kind]).map(|(asset, _)| asset),
            None if self.caps.manage_apps && platform.os == Os::Linux => None,
            None => crate::views::launcher_asset(r, platform, crate::settings::is_flatpak_sandbox()),
        }
    }

    pub(crate) fn has_version_download(&self, app: &CraftApp, r: &Release) -> bool {
        let Some(platform) = self.platform else {
            return false;
        };
        let stems: Vec<&str> = app.stems().collect();
        pick_asset(r, &stems, platform, platform.download_kinds()).is_some_and(|(asset, _)| asset.sha256.is_some() || r.sums_asset().is_some())
    }

    /// The latest release to name beside an installed copy's version, for a quiet note: a version
    /// kept on purpose behind a newer stable release (its published list is fetched in the
    /// background by [`request_pinned_lists`](Self::request_pinned_lists)), a copy ahead of the
    /// latest release ([`Self::ahead_of_latest`]), or a newer release the launcher can't install
    /// over this copy ([`AppEntry::newer_out_of_reach`](crate::model::AppEntry::newer_out_of_reach)).
    /// It is never an update: no badge, Update all or notification counts it.
    pub(crate) fn behind_latest(&self, entry: &crate::model::AppEntry) -> Option<String> {
        self.kept_behind(entry).or_else(|| self.ahead_of_latest(entry)).or_else(|| self.out_of_reach(entry))
    }

    /// The latest release an installed copy is ahead of, following the latest release: a local
    /// build, or a withdrawn pre-release renumbered above the official release (an installed
    /// 0.27.1 RC once 0.27.0 shipped). Naming it beside the installed version is what tells the
    /// person the official build differs; going back to it stays a by-name choice
    /// ([`Self::going_back_to`]), never an automatic downgrade. A version kept on purpose, a
    /// nightly, and a copy its repository updates are ahead on purpose, so none is noted.
    pub(crate) fn ahead_of_latest(&self, entry: &crate::model::AppEntry) -> Option<String> {
        let installed = entry.installed.as_ref().filter(|i| !i.externally_managed)?;
        ahead(&self.version_track(entry.app.id), installed.version.as_ref()?, entry.release())
    }

    /// [`AppEntry::newer_out_of_reach`](crate::model::AppEntry::newer_out_of_reach), for an app
    /// following the latest release. Right after another version is chosen, the release on screen
    /// is the old track's until the check finishes, and an install of it is refused for that
    /// reason alone, so the note would wrongly say it can't install.
    pub(crate) fn out_of_reach(&self, entry: &crate::model::AppEntry) -> Option<String> {
        (self.version_track(entry.app.id) == VersionTrack::Stable).then(|| entry.newer_out_of_reach(self.platform)).flatten()
    }

    /// The newer stable release a version kept on purpose is behind.
    fn kept_behind(&self, entry: &crate::model::AppEntry) -> Option<String> {
        let track = self.version_track(entry.app.id);
        let releases = self.version_lists.get(entry.app.id)?.as_ref().ok()?;
        behind(&track, entry.installed.as_ref()?.version.as_ref()?, releases)
    }

    /// Asks once for the published versions of each app kept on an exact version, so its card can
    /// say when a newer release is out.
    pub(crate) fn request_pinned_lists(&mut self) {
        let pinned: Vec<String> =
            self.settings.versions.iter().filter(|(_, track)| matches!(track, VersionTrack::Pinned(_))).map(|(id, _)| id.clone()).collect();
        for id in pinned {
            self.request_versions(&id);
        }
    }
}

/// "Oct 8, 2026 · 150 MB": what a version row says beside its tag, from the release's date and its
/// download's published size. A size of zero means none was published, not an empty file.
fn version_facts(date: Option<String>, size: Option<u64>) -> String {
    let size = size.and_then(widgets::known_bytes);
    [date, size].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// "0.5.0" for the tag "v0.5.0": what the compact dropdown shows, like its rows. A tag that is
/// not a version stays as it is.
fn bare_version(tag: &str) -> String {
    version::parse(tag).map_or_else(|| tag.to_owned(), |v| v.to_string())
}

/// The newest stable release in `releases`, when `track` keeps an exact version and that release is
/// newer than `installed`.
fn behind(track: &VersionTrack, installed: &version::Version, releases: &[Release]) -> Option<String> {
    if !matches!(track, VersionTrack::Pinned(_)) {
        return None;
    }
    let newest = choose_version(releases, &VersionTrack::Stable)?;
    newest.version.as_ref().is_some_and(|v| version::is_newer(v, installed)).then(|| newest.version_label())
}

/// The latest release's label when `installed`, following the latest release, is ahead of it.
fn ahead(track: &VersionTrack, installed: &version::Version, latest: Option<&Release>) -> Option<String> {
    if *track != VersionTrack::Stable {
        return None;
    }
    let latest = latest?;
    latest.version.as_ref().is_some_and(|v| version::is_ahead(installed, v)).then(|| latest.version_label())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged(v: &str, prerelease: bool) -> Release {
        Release { tag: format!("v{v}"), version: version::parse(v), prerelease, ..Default::default() }
    }

    #[test]
    fn a_version_row_names_only_what_the_release_publishes() {
        let date = || Some("Oct 8, 2026".to_string());
        assert_eq!(version_facts(date(), Some(150 << 20)), "Oct 8, 2026 · 150 MB");
        assert_eq!(version_facts(date(), None), "Oct 8, 2026");
        assert_eq!(version_facts(date(), Some(0)), "Oct 8, 2026", "an unpublished size is not 1 KB");
        assert_eq!(version_facts(None, Some(3 << 30)), "3.0 GB");
        assert_eq!(version_facts(None, None), "");
    }

    #[test]
    fn only_a_kept_version_behind_the_newest_stable_release_is_noted() {
        let releases = [tagged("0.18.0-nightly.20261029", true), tagged("0.17.0", false), tagged("0.16.0", false)];
        let pinned = VersionTrack::Pinned("v0.16.0".into());
        let installed = |v: &str| version::parse(v).unwrap();
        // Kept on 0.16.0 with 0.17.0 out: noted, and a nightly is never "the latest".
        assert_eq!(behind(&pinned, &installed("0.16.0"), &releases), Some("0.17.0".to_string()));
        // Up to date, or ahead: nothing to say.
        assert_eq!(behind(&pinned, &installed("0.17.0"), &releases), None);
        assert_eq!(behind(&pinned, &installed("0.18.0"), &releases), None);
        // Following the latest release or nightly is not keeping a version.
        assert_eq!(behind(&VersionTrack::Stable, &installed("0.16.0"), &releases), None);
        assert_eq!(behind(&VersionTrack::Nightly, &installed("0.16.0"), &releases), None);
    }

    #[test]
    fn only_a_copy_ahead_of_the_latest_release_is_noted() {
        let installed = |v: &str| version::parse(v).unwrap();
        let latest = tagged("0.27.0", false);
        // A withdrawn 0.27.1 RC following the latest release: the official build is named.
        assert_eq!(ahead(&VersionTrack::Stable, &installed("0.27.1"), Some(&latest)), Some("0.27.0".to_string()));
        // Current, behind, or no release known: nothing to say.
        assert_eq!(ahead(&VersionTrack::Stable, &installed("0.27.0"), Some(&latest)), None);
        assert_eq!(ahead(&VersionTrack::Stable, &installed("0.26.0"), Some(&latest)), None);
        assert_eq!(ahead(&VersionTrack::Stable, &installed("0.27.1"), None), None);
        // Kept on purpose or following nightly: ahead is the choice, not a note.
        assert_eq!(ahead(&VersionTrack::Pinned("v0.27.1".into()), &installed("0.27.1"), Some(&latest)), None);
        assert_eq!(ahead(&VersionTrack::Nightly, &installed("0.27.1"), Some(&latest)), None);
    }
    #[derive(Clone)]
    struct PickerRecorder(std::rc::Rc<std::cell::RefCell<Vec<artcraft_launcher_core::protocol::Command>>>);
    impl artcraft_launcher_core::protocol::Backend for PickerRecorder {
        fn send(&mut self, command: artcraft_launcher_core::protocol::Command) {
            self.0.borrow_mut().push(command);
        }
        fn poll(&mut self) -> Vec<artcraft_launcher_core::protocol::Event> {
            Vec::new()
        }
        fn capabilities(&self) -> artcraft_launcher_core::protocol::Capabilities {
            artcraft_launcher_core::protocol::Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            Some(artcraft_launcher_core::Platform { os: artcraft_launcher_core::Os::Windows, arch: artcraft_launcher_core::Arch::X64 })
        }
        fn now(&self) -> i64 {
            1000
        }
    }
    fn picker_release(app: &CraftApp, tag: &str, nightly: bool) -> Release {
        let parsed = version::parse(tag).unwrap();
        let name = format!("{}-{parsed}-windows-x64-portable.zip", app.id);
        let prefix = format!("https://github.com/{}/releases/download/{tag}/", app.repo);
        artcraft_launcher_core::release::parse_github_release(
            &serde_json::json!({"tag_name":tag,"prerelease":nightly,"assets":[
                {"name":name,"size":123,"browser_download_url":format!("{prefix}{name}")},
                {"name":"SHA256SUMS.txt","size":100,"browser_download_url":format!("{prefix}SHA256SUMS.txt")}
            ]})
            .to_string(),
            app.repo,
        )
        .unwrap()
    }
    fn picker(id: &'static str, saved: VersionTrack) -> (egui_kittest::Harness<'static, Option<LauncherUi>>, PickerRecorder) {
        let sent = PickerRecorder(Default::default());
        let recorder = sent.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(700.0, 700.0))
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    let launcher = state.get_or_insert_with(|| {
                        let mut settings = crate::settings::Settings { language: "en".into(), notify: false, ..Default::default() };
                        settings.versions.insert(id.into(), saved.clone());
                        let mut launcher = LauncherUi::new(ui.ctx(), Box::new(recorder.clone()), settings);
                        let app = CraftApp::by_id(id).unwrap();
                        launcher
                            .version_lists
                            .insert(id.into(), Ok(vec![picker_release(app, "v1.0.0-dev.nightly.1", true), picker_release(app, "v0.9.0", false)]));
                        launcher
                    });
                    let label = ui.label("Version").id;
                    launcher.version_combo(ui, id, CraftApp::by_id(id).unwrap(), 500.0, label);
                },
                None,
            );
        harness.run_steps(3);
        (harness, sent)
    }
    #[test]
    fn shared_selection_legacy_picker_really_follows_and_pins_main_supported_nightlies() {
        use egui_kittest::kittest::Queryable;
        // Apps without their own Nightly channel keep main's ordinary picker behaviour.
        for id in ["solidcraft", "mailcraft"] {
            assert!(!CraftApp::by_id(id).unwrap().has_separate_nightly_channel(), "{id} must stay an app without its own Nightly channel");
            let (mut harness, sent) = picker(id, VersionTrack::Stable);
            harness.get_by_value("v0.9.0 (latest release)").click();
            harness.run_steps(3);
            harness.get_by_label("Nightly").click();
            harness.run_steps(3);
            assert_eq!(harness.state().as_ref().unwrap().settings.versions.get(id), Some(&VersionTrack::Nightly));
            assert!(sent.0.borrow().iter().any(|c|matches!(c,artcraft_launcher_core::protocol::Command::Configure(options) if options.versions.get(id)==Some(&VersionTrack::Nightly))));
            harness.get_by_value("Nightly").click();
            harness.run_steps(3);
            harness.get_by_label("v1.0.0-dev.nightly.1").click();
            harness.run_steps(3);
            let pin = VersionTrack::Pinned("v1.0.0-dev.nightly.1".into());
            assert_eq!(harness.state().as_ref().unwrap().settings.versions.get(id), Some(&pin));
            assert!(
                sent.0
                    .borrow()
                    .iter()
                    .any(|c| matches!(c,artcraft_launcher_core::protocol::Command::Configure(options) if options.versions.get(id)==Some(&pin)))
            );
        }
    }
    #[test]
    fn shared_selection_saved_photo_nightly_is_reconciled_before_the_ordinary_picker_draws() {
        use egui_kittest::kittest::Queryable;
        for saved in [VersionTrack::Nightly, VersionTrack::Pinned("v1.0.0-dev.nightly.1".into())] {
            let (mut harness, _) = picker("photocraft", saved);
            assert!(!harness.state().as_ref().unwrap().settings.versions.contains_key("photocraft"));
            harness.get_by_value("v0.9.0 (latest release)").click();
            harness.run_steps(3);
            assert!(harness.query_by_label("Nightly").is_none());
            assert!(harness.query_by_label("v1.0.0-dev.nightly.1").is_none());
            assert!(harness.query_by_label("v0.9.0 (latest release)").is_some());
        }
    }
}
