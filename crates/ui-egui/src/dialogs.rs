//! Modal dialogs: release notes, uninstall confirmation, settings.

use crate::i18n::fmt;
use artcraft_launcher_core::Os;
use artcraft_launcher_core::protocol::{Command, WayBack};
use egui::{RichText, vec2};

use crate::app::{Dialog, Host, LauncherUi};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Kind};

/// The narrowest the folder field's box may be beside Browse. With less room than this, Browse
/// goes under the field instead of running past the row.
const MIN_FOLDER_WELL: f32 = 80.0;

impl LauncherUi {
    /// Draws the current modal and writes any edits made in it back to `self.dialog`. With no
    /// dialog it shows the next unacknowledged feed alert. Each dialog kind gets its own modal id
    /// so a smaller prompt cannot inherit a taller one's last size, and closing (button, Escape or
    /// a click outside) discards the dialog.
    pub(crate) fn dialogs(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        if self.dialog.is_none() {
            self.dialog = self.update_choices.pop_front();
        }
        // These ask before something is removed, replaced or changed back: what they say has to be read.
        let asks = matches!(
            self.dialog,
            Some(
                Dialog::ConfirmUninstall(_)
                    | Dialog::Replace { .. }
                    | Dialog::GoBackFallback { .. }
                    | Dialog::UnlockVersion { .. }
                    | Dialog::MsiUpdate { .. }
            )
        );
        if asks {
            theme::with_readable_text(ctx, || self.dialog(ctx, host));
        } else {
            self.dialog(ctx, host);
        }
    }

    /// The current modal, as [`Self::dialogs`] says.
    fn dialog(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        let Some(mut dialog) = self.dialog.clone() else {
            // No dialog on screen: next time settings opens we want fresh MCP state.
            self.mcp_requested = false;
            self.alert_popup(ctx);
            return;
        };
        // Opening Settings (fresh): ask for current local-service state.
        // Settings always renders in-page (`settings_categories`), never as a modal dialog.
        if matches!(dialog, Dialog::Settings) {
            if !self.mcp_requested {
                self.act_command(Command::McpState);
                self.mcp_requested = true;
            }
            self.job_message_popup(ctx);
            return;
        }
        let t = Tokens::get(ctx);
        // An area is laid out in the size it had last frame, so dialogs can't share one id: the
        // uninstall prompt would open as tall as Release Notes and never shrink (#88).
        // The large dialogs run their header to the card's edges; the small prompts keep a margin.
        let large = matches!(dialog, Dialog::Notes(_));
        let modal = crate::sheet::modal(egui::Id::unique("dialog").with(dialog.key())).frame(if large {
            crate::sheet::frame(&t)
        } else {
            crate::sheet::frame(&t).inner_margin(theme::PAD as i8)
        });
        let mut close = false;
        let response = match &mut dialog {
            Dialog::Notes(id) => modal.show(ctx, |ui| close = self.notes_dialog(ui, id)),
            Dialog::ConfirmUninstall(id) => modal.show(ctx, |ui| close = self.uninstall_dialog(ui, id)),
            Dialog::UnlockVersion { app, tag } => modal.show(ctx, |ui| close = self.unlock_version_dialog(ui, app, tag)),
            Dialog::Install { app, folder } => modal.show(ctx, |ui| close = self.install_dialog(ui, app, folder, host)),
            Dialog::Replace { app, path } => modal.show(ctx, |ui| close = self.replace_dialog(ui, app, path)),
            Dialog::GoBackFallback { app, installed, chosen, fallback } => {
                modal.show(ctx, |ui| close = self.go_back_fallback_dialog(ui, app, installed, chosen, fallback))
            }
            Dialog::MsiUpdate { app, plan, migrate, accepted, remember } => {
                modal.show(ctx, |ui| close = self.msi_update_dialog(ui, app, plan, migrate, accepted, remember))
            }
            Dialog::Settings => return,
            Dialog::LauncherUpdate(r) => modal.show(ctx, |ui| close = self.launcher_update_dialog(ui, r)),
            Dialog::Versions(id) => modal.show(ctx, |ui| close = self.version_dialog(ui, id)),
            Dialog::LaunchFlags { app, flags } => modal.show(ctx, |ui| close = self.launch_flags_dialog(ui, app, flags)),
            Dialog::SwitchFormat { app, to } => modal.show(ctx, |ui| close = self.switch_format_dialog(ui, app, *to)),
        };
        if self.dialog.as_ref().is_some_and(|active| active.key() != dialog.key()) {
            // A control inside a dialog opened a different one; don't restore the old dialog.
            return;
        }
        if close || response.should_close() || self.nightly.consent_open {
            if matches!(dialog, Dialog::MsiUpdate { .. }) {
                // The last pending choice sends the kept updates, even when it was cancelled.
                self.send_kept_updates();
            }
            self.dialog = if matches!(&dialog, Dialog::UnlockVersion { app, .. } if app == artcraft_launcher_core::catalog::LAUNCHER_ID) {
                Some(Dialog::Settings)
            } else {
                None
            };
            if matches!(dialog, Dialog::Versions(_)) {
                // Close, Escape or a click outside: a version chosen there is dropped.
                self.revert_version_choice();
            }
        } else {
            self.dialog = Some(dialog);
        }
    }

    /// The first message a job left to be acknowledged, as a popup. With none, the first current
    /// feed alert the user hasn't acknowledged.
    fn alert_popup(&mut self, ctx: &egui::Context) {
        if self.job_message_popup(ctx) {
            return;
        }
        let now = self.backend.now();
        let Some(alert) = self.alerts.iter().find(|a| a.current(now) && !self.settings.dismissed_notices.contains(&a.id)).cloned() else { return };
        if Self::acknowledged(ctx, egui::Id::unique("feed_alert").with(&alert.id), &alert.title, &alert.body, alert.link.as_deref()) {
            self.settings.dismissed_notices.insert(alert.id);
        }
    }

    /// The first message a job left to be acknowledged, as a popup, and whether there was one.
    /// It shows over Settings too: a move starts there, and its message must not wait until
    /// Settings closes (Settings leaves Escape alone while one waits).
    fn job_message_popup(&mut self, ctx: &egui::Context) -> bool {
        let Some((app, message)) = self.to_acknowledge.first().cloned() else { return false };
        let title = self.entry(&app).map_or(app.as_str(), |e| e.app.name);
        // The text is part of the id: two messages about one app are two popups.
        if Self::acknowledged(ctx, egui::Id::unique("job_message").with(&message), title, &crate::i18n::msg(&message), None) {
            self.to_acknowledge.remove(0);
        }
        true
    }

    /// A popup with a title, a text and OK, and whether OK was pressed. Only OK acknowledges it:
    /// Escape or a click outside leaves it for later.
    fn acknowledged(ctx: &egui::Context, id: egui::Id, title: &str, body: &str, link: Option<&str>) -> bool {
        theme::with_readable_text(ctx, || Self::acknowledge_popup(ctx, id, title, body, link))
    }

    fn acknowledge_popup(ctx: &egui::Context, id: egui::Id, title: &str, body: &str, link: Option<&str>) -> bool {
        let t = Tokens::get(ctx);
        let modal = crate::sheet::modal(id).frame(crate::sheet::frame(&t).inner_margin(theme::PAD as i8));
        let mut ok = false;
        modal.show(ctx, |ui| {
            ui.set_width(440.0f32.min(ctx.content_rect().width() - 80.0));
            ui.label(RichText::new(title).size(18.0).family(theme::semibold()).color(t.ink_strong));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.5).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(body).color(t.muted)).wrap());
            });
            ui.add_space(14.0);
            // A row: a right-to-left layout straight in the column would fill the height left.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ok = widgets::button(ui, tl!("OK"), Kind::Primary, 90.0).clicked();
                    if let Some(link) = link
                        && widgets::button(ui, tl!("Open link"), Kind::Secondary, 110.0).on_hover_text(link).clicked()
                    {
                        widgets::open_external_link(ui.ctx(), link);
                    }
                });
            });
        });
        ok
    }

    /// Draws the optional icon beside a heading and an optional subtitle. The icon is decorative so
    /// assistive technology hears the title once, and an empty subtitle is omitted.
    fn title(ui: &mut egui::Ui, icon: Option<egui::ImageSource<'static>>, title: &str, subtitle: &str) {
        let t = Tokens::get(ui.ctx());
        ui.horizontal(|ui| {
            if let Some(icon) = icon {
                // The heading beside it carries the title; an icon with the same accessible
                // name would announce the dialog title twice.
                ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(40.0, 40.0)));
            }
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(widgets::heading(title, theme::DIALOG_TITLE, t.ink_strong));
                if !subtitle.is_empty() {
                    widgets::hud(ui, subtitle, t.faint);
                }
            });
        });
        ui.add_space(14.0);
    }

    /// An all-users update is never silently converted to a user install. Only the migration
    /// option needs destructive consent; Cancel or Escape sends no install command.
    fn msi_update_dialog(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        plan: &artcraft_launcher_core::protocol::MsiUpdatePlan,
        migrate: &mut bool,
        accepted: &mut bool,
        remember: &mut bool,
    ) -> bool {
        let Some(app) = self.entry(id).map(|e| e.app) else { return true };
        let t = Tokens::get(ui.ctx());
        ui.set_width(540.0f32.min((ui.ctx().content_rect().width() - 80.0).max(240.0)));
        Self::title(ui, crate::icons::app(id), &fmt(tl!("Choose how to update {name}"), &[("name", app.name)]), "");
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 240.0).max(160.0)).show(ui, |ui| {
            Self::update_option(ui, &t, !*migrate, |ui| {
                ui.radio_value(migrate, false, tl!("Keep the current location"));
                ui.label(RichText::new(&plan.installed.location).small().color(t.faint));
                ui.add_space(6.0);
                ui.label(RichText::new(tl!("Administrator permission is required for each update.")).color(t.ink));
                ui.label(RichText::new(tl!("All Windows users keep access.")).color(t.ink));
                if !*migrate {
                    ui.add_space(8.0);
                    ui.checkbox(remember, tl!("Remember my choice and don't ask on later updates"));
                }
            });
            ui.add_space(10.0);
            Self::update_option(ui, &t, *migrate, |ui| {
                ui.radio_value(migrate, true, tl!("Install only for me"));
                ui.label(RichText::new(&plan.user_folder).small().color(t.faint));
                ui.add_space(6.0);
                ui.label(RichText::new(tl!("Windows asks for administrator permission one last time, to remove the shared copy.")).color(t.ink));
                ui.label(RichText::new(tl!("After that, updates need no administrator permission.")).color(t.ink));
                ui.label(RichText::new(tl!("Other Windows users will lose access to the app.")).color(t.ink));
                if *migrate {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(tl!(
                            "Profile settings and presets stay where they are. Add-ons beside the program may need reinstalling; back them up first."
                        ))
                        .color(t.muted),
                    );
                    ui.add_space(8.0);
                    ui.checkbox(accepted, tl!("I accept removal of the shared copy and the risk to add-ons beside it."));
                } else {
                    *accepted = false;
                }
            });
        });
        ui.add_space(16.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(!*migrate || *accepted, |ui| {
                    if widgets::button(ui, tl!("Update"), Kind::Primary, 110.0).clicked() {
                        if *migrate {
                            self.act_command(Command::ConfirmMsiUpdate { app: id.to_string(), plan: plan.clone(), migrate: true });
                        } else if *remember {
                            // Remembered, and sent with the other kept updates once the choices are made.
                            self.settings.keep_shared_installs.insert(id.to_string());
                            self.kept_updates.push(id.to_string());
                        } else {
                            // This update only: the next one asks again.
                            self.act_command(Command::ConfirmMsiUpdate { app: id.to_string(), plan: plan.clone(), migrate: false });
                        }
                        close = true;
                    }
                });
                if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    /// One choice in the update dialog: a bordered box, outlined in the accent when chosen. The
    /// radio button inside still carries the choice for the keyboard and assistive technology.
    fn update_option(ui: &mut egui::Ui, t: &Tokens, chosen: bool, add: impl FnOnce(&mut egui::Ui)) {
        let stroke = if chosen { egui::Stroke::new(1.5, t.accent) } else { t.hairline() };
        egui::Frame::new().stroke(stroke).inner_margin(crate::density::box_margin(ui)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui);
        });
    }

    /// An app's release notes: a large card like the app page, the notes in a scrolling body.
    fn notes_dialog(&mut self, ui: &mut egui::Ui, id: &str) -> bool {
        let Some(entry) = self.entry_arc(id) else { return true };
        let Some(release) = entry.release() else { return true };
        let t = Tokens::get(ui.ctx());
        let size = crate::sheet::size(ui.ctx(), vec2(880.0, 760.0) * self.notes_zoom.max(1.0));
        ui.set_width(size.x);
        ui.set_max_height(size.y);
        let date = release.published_at.map(|d| fmt(tl!("Released {date}"), &[("date", &crate::views::date_text(d))])).unwrap_or_default();
        let hero_h = crate::sheet::hero(ui, crate::icons::app(id), &format!("{} {}", entry.app.name, release.version_label()), &date, |_| {});
        let footer_h = crate::density::control_h(ui) + 32.0;
        let body_h = (size.y - hero_h - footer_h - 2.0).max(0.0);
        let saved = crate::sheet::accent_scroll(ui, &t, t.accent);
        egui::ScrollArea::vertical().id_salt("notes-body").max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            *ui.visuals_mut() = saved;
            egui::Frame::new().inner_margin(egui::Margin::same(theme::PAD as i8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if release.notes.is_empty() {
                    ui.label(tl!("These notes weren't fetched (GitHub's request limit was reached). They're on the release page."));
                } else {
                    crate::notes::show_scaled(ui, &release.notes, self.notes_zoom);
                }
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), t.hairline());
        let mut close = false;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::hud_link(ui, tl!("Open on GitHub"), &release.html_url);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = widgets::button(ui, tl!("Close"), Kind::Secondary, 90.0).clicked();
                });
            });
        });
        close
    }

    /// Offers a new launcher version and returns whether the dialog should close. With self-update
    /// it queues `UpdateLauncher` and closes; otherwise it opens the platform download (or the
    /// release page) and closes. "Later" closes without doing either.
    fn launcher_update_dialog(&mut self, ui: &mut egui::Ui, r: &artcraft_launcher_core::Release) -> bool {
        let t = Tokens::get(ui.ctx());
        ui.set_width(480.0f32.min(ui.ctx().content_rect().width() - 80.0));
        let title = fmt(tl!("ArtCraft Launcher {version} is available."), &[("version", &r.version_label())]);
        Self::title(ui, Some(crate::icons::artcraft_mark()), &title, "");
        let message = if self.caps.self_update {
            tl!("A new version is available. Would you like to relaunch with the updated version?")
        } else {
            tl!("A new version is available. Download it to replace this version?")
        };
        ui.label(RichText::new(message).color(t.muted));
        ui.add_space(14.0);
        let mut close = false;
        ui.horizontal(|ui| {
            widgets::hud_link(ui, tl!("What's new"), &r.html_url);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.caps.self_update {
                    if widgets::button(ui, tl!("Update and restart"), Kind::Primary, 0.0)
                        .on_hover_text(tl!("Downloads the new version, replaces this one and opens it again"))
                        .clicked()
                    {
                        self.act_command(Command::UpdateLauncher);
                        close = true;
                    }
                } else {
                    let url = self
                        .platform
                        .and_then(|p| crate::views::launcher_download(r, p, crate::settings::is_flatpak_sandbox()))
                        .unwrap_or_else(|| r.html_url.clone());
                    if widgets::button(ui, tl!("Download"), Kind::Primary, 0.0).clicked() {
                        widgets::open_external_link(ui.ctx(), &url);
                        close = true;
                    }
                }
                if widgets::button(ui, tl!("Later"), Kind::Secondary, 80.0).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    /// Confirms removing an installed app and returns `true` when the dialog should close, including
    /// when the app entry has disappeared. It queues `Uninstall` only on confirmation and explains
    /// the removal differently for each install source.
    fn uninstall_dialog(&mut self, ui: &mut egui::Ui, id: &str) -> bool {
        let Some(entry) = self.entry_arc(id) else { return true };
        let t = Tokens::get(ui.ctx());
        ui.set_width(420.0);
        Self::title(ui, crate::icons::app(id), &fmt(tl!("Uninstall {name}?"), &[("name", entry.app.name)]), "");
        let how = match entry.installed.as_ref().map(|i| i.source) {
            Some(artcraft_launcher_core::InstallSource::MacApp) => tl!("The app will be moved to the Trash. Your documents and settings stay."),
            Some(artcraft_launcher_core::InstallSource::Msi) => {
                tl!("Windows will remove it like any installed program. Your documents and settings stay.")
            }
            Some(
                artcraft_launcher_core::InstallSource::Deb
                | artcraft_launcher_core::InstallSource::Rpm
                | artcraft_launcher_core::InstallSource::Pacman,
            ) => tl!("Your system's package manager will remove it, and may ask for your password. Your documents and settings stay."),
            _ => tl!("The app will be removed. Your documents and settings stay."),
        };
        ui.label(RichText::new(how).color(t.muted));
        ui.add_space(20.0);
        let mut close = false;
        // A row: a right-to-left layout straight in the column would fill the height left.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, tl!("Uninstall"), Kind::Danger, 110.0).clicked() {
                    self.act_command(Command::Uninstall { app: id.to_string() });
                    close = true;
                }
                if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    /// Confirms moving an installed app to the format `to`, and returns `true` when the dialog
    /// should close. It says what happens in which order, that a failed install keeps the old
    /// copy, and where the app's settings are afterwards: they are not moved. `SwitchFormat` is
    /// queued only on confirmation, and only while the switch is still on offer.
    fn switch_format_dialog(&mut self, ui: &mut egui::Ui, id: &str, to: artcraft_launcher_core::PackageKind) -> bool {
        use artcraft_launcher_core::PackageKind;
        let Some(entry) = self.entry_arc(id) else { return true };
        // A check or a settings change since the menu was opened can take the offer away.
        let Some(switch) = self.format_switch(&entry).filter(|switch| switch.to == to) else { return true };
        let t = Tokens::get(ui.ctx());
        ui.set_width(440.0f32.min(ui.ctx().content_rect().width() - 80.0));
        let version = entry.release().map(artcraft_launcher_core::Release::version_label).unwrap_or_default();
        let flatpak = match switch.from {
            PackageKind::Flatpak => entry.installed.as_ref().and_then(|installed| installed.package.clone()).unwrap_or_else(|| entry.app.bundle_id()),
            _ => entry.app.bundle_id(),
        };
        let args = [("name", entry.app.name), ("version", version.as_str()), ("id", flatpak.as_str())];
        let (title, how, settings) = match to {
            PackageKind::Flatpak => (
                tl!("Switch {name} to a Flatpak?"),
                tl!(
                    "The launcher installs the Flatpak of {name} {version} and checks that it is there. Only then does it remove the AppImage and its menu entry. If the Flatpak can't be installed, the AppImage stays as it is."
                ),
                tl!(
                    "As a Flatpak, {name} keeps its settings in ~/.var/app/{id}. Settings the AppImage saved are not moved there, so {name} may open with its default settings."
                ),
            ),
            _ => (
                tl!("Switch {name} to an AppImage?"),
                tl!(
                    "The launcher installs the AppImage of {name} {version} and checks that it is there. Only then does it remove the Flatpak. If the AppImage can't be installed, the Flatpak stays as it is."
                ),
                tl!("Settings the Flatpak saved stay in ~/.var/app/{id} and are not moved, so {name} may open with its default settings."),
            ),
        };
        Self::title(ui, crate::icons::app(id), &fmt(title, &args), "");
        ui.label(RichText::new(fmt(how, &args)).color(t.muted));
        ui.add_space(8.0);
        ui.label(RichText::new(fmt(settings, &args)).color(t.muted));
        ui.add_space(20.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let confirm = match to {
                    PackageKind::Flatpak => tl!("Switch to Flatpak"),
                    _ => tl!("Switch to AppImage"),
                };
                if widgets::button(ui, confirm, Kind::Primary, 160.0).clicked() {
                    // Kept like a version picked by name, so Resume after a pause goes on with the
                    // switch rather than updating the old format.
                    let command = Command::SwitchFormat { app: id.to_string(), to };
                    self.chosen_installs.insert(id.to_string(), command.clone());
                    self.act_command(command);
                    close = true;
                }
                if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    /// The extra command-line flags an app is opened with. Saved only when they split cleanly.
    fn launch_flags_dialog(&mut self, ui: &mut egui::Ui, id: &str, flags: &mut String) -> bool {
        let Some(app) = self.entry(id).map(|e| e.app) else { return true };
        let t = Tokens::get(ui.ctx());
        ui.set_width(460.0f32.min(ui.ctx().content_rect().width() - 80.0));
        Self::title(ui, crate::icons::app(id), &fmt(tl!("{name} launch options"), &[("name", app.name)]), "");
        let label = ui.label(tl!("Flags added each time the app is opened"));
        ui.add(egui::TextEdit::singleline(flags).id_salt("launch_flags").hint_text("--flag \"…\"").desired_width(f32::INFINITY))
            .labelled_by(label.id);
        let split = artcraft_launcher_core::args::split(flags);
        let (note, color) = match split {
            Ok(_) => (tl!("Separate flags with spaces. Quote a value that has spaces in it."), t.muted),
            Err(_) => (tl!("A quote isn't closed."), t.bad),
        };
        ui.label(RichText::new(note).color(color));
        ui.add_space(14.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save = ui.add_enabled_ui(split.is_ok(), |ui| widgets::button(ui, tl!("Save"), Kind::Primary, 90.0)).inner;
                if save.clicked() {
                    let trimmed = flags.trim();
                    if trimmed.is_empty() {
                        self.settings.launch_flags.remove(id);
                    } else {
                        self.settings.launch_flags.insert(id.to_string(), trimmed.to_string());
                    }
                    close = true;
                }
                close |= widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked();
            });
        });
        close
    }

    /// Warns that `path` already exists and asks whether to replace it, returning `true` when the
    /// dialog should close, including when the app entry is gone. `Replace` is queued at the action
    /// boundary, not sent inline.
    fn replace_dialog(&mut self, ui: &mut egui::Ui, id: &str, path: &str) -> bool {
        let Some(app) = self.entry(id).map(|e| e.app) else { return true };
        let t = Tokens::get(ui.ctx());
        ui.set_width(440.0f32.min(ui.ctx().content_rect().width() - 80.0));
        Self::title(ui, crate::icons::app(id), tl!("Replace what's there?"), "");
        ui.label(
            RichText::new(fmt(tl!("{path} already exists. Installing {name} will overwrite it."), &[("path", path), ("name", app.name)]))
                .color(t.muted),
        );
        ui.add_space(20.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, tl!("Replace"), Kind::Danger, 110.0).clicked() {
                    self.act_command(Command::Replace { app: id.to_string(), path: path.to_string() });
                    close = true;
                }
                if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    /// Says that going back from `installed` to `chosen` can only put the pre-release `fallback`
    /// back if it fails, or nothing at all, and asks whether to go ahead. Returns `true` when the
    /// dialog should close, including when the app entry is gone. Going ahead is queued at the
    /// action boundary.
    fn go_back_fallback_dialog(&mut self, ui: &mut egui::Ui, id: &str, installed: &str, chosen: &str, fallback: &WayBack) -> bool {
        let Some(app) = self.entry(id).map(|e| e.app) else { return true };
        let t = Tokens::get(ui.ctx());
        let shown = |tag: &str| artcraft_launcher_core::version::parse(tag).map_or_else(|| tag.to_string(), |v| v.to_string());
        ui.set_width(440.0f32.min(ui.ctx().content_rect().width() - 80.0));
        Self::title(ui, crate::icons::app(id), &fmt(tl!("Go back to {version}?"), &[("version", &shown(chosen))]), "");
        let text = match fallback {
            WayBack::Release(fallback) => fmt(
                tl!(
                    "{app} {installed} isn't published, so if going back to {chosen} fails, the launcher reinstalls {fallback} instead. That's most likely the version you have."
                ),
                &[("app", app.name), ("installed", installed), ("chosen", &shown(chosen)), ("fallback", &shown(fallback))],
            ),
            WayBack::Nothing => fmt(
                tl!(
                    "{app} {installed} isn't published any more, so if going back to {chosen} fails, the launcher can't put it back and {app} won't be installed. You can then install it again from the launcher."
                ),
                &[("app", app.name), ("installed", installed), ("chosen", &shown(chosen))],
            ),
        };
        ui.add(egui::Label::new(RichText::new(text).color(t.muted)).wrap());
        ui.add_space(20.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, tl!("Go back"), Kind::Primary, 110.0).clicked() {
                    self.install_chosen(id, chosen.to_string(), Some(fallback.clone()));
                    close = true;
                }
                if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    /// Lets the user choose this app's install folder and returns `true` when the dialog should
    /// close, including when the app entry is gone. An empty field removes the per-app override, a
    /// non-empty one persists it, and any changed configuration is sent before the install is queued. The path
    /// itself is not validated here.
    fn install_dialog(&mut self, ui: &mut egui::Ui, id: &str, folder: &mut String, host: &mut dyn Host) -> bool {
        let Some(app) = self.entry(id).map(|e| e.app) else { return true };
        let t = Tokens::get(ui.ctx());
        ui.set_width(440.0f32.min(ui.ctx().content_rect().width() - 80.0));
        Self::title(ui, crate::icons::app(id), app.name, tl!("Install folder"));
        let default = self.settings.install_locations.root.clone().or_else(|| self.default_folder_for(id, host));
        Self::folder_field(ui, folder, default.as_deref(), host);
        if self.platform.is_some_and(|p| p.os == Os::Linux) {
            ui.label(RichText::new(tl!("Custom folders use AppImage on Linux.")).color(t.muted));
        }
        ui.add_space(20.0);
        let mut close = false;
        // A row: a right-to-left layout straight in the column would fill the height left. The
        // action sits at the right edge with Cancel beside it, as in every other prompt.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, tl!("Install"), Kind::Primary, 100.0).clicked() {
                    if folder.is_empty() {
                        self.settings.install_locations.per_app.remove(id);
                    } else {
                        self.settings.install_locations.per_app.insert(id.to_string(), folder.clone());
                    }
                    self.configure();
                    self.act_command(Command::Install { app: id.to_string() });
                    close = true;
                }
                close |= widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked();
            });
        });
        close
    }

    /// The folder an install goes to (see [`MIN_FOLDER_WELL`] for the narrow case): the path and Browse as one joined control (one shared
    /// divider, like the toolbar's joined controls), then what the folder means and a way back to
    /// the default. The heading above it (the dialog's caption, the Settings panel's title) is the
    /// visible label, so the field carries its name for assistive technology only. An empty field
    /// means the default, which its hint shows.
    pub(crate) fn folder_field(ui: &mut egui::Ui, folder: &mut String, default: Option<&str>, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        let height = crate::density::control_h(ui).max(ui.spacing().interact_size.y);
        let browse = widgets::button_width(ui, tl!("Browse…"), 100.0);
        // Too narrow for both side by side (a small window at a high zoom): Browse goes under the field.
        let joined = ui.available_width() - browse >= MIN_FOLDER_WELL;
        let row = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let width = if joined { ui.available_width() - browse } else { ui.available_width() };
            // The well takes clicks but no focus of its own: a click on its inset goes to the editor.
            let (well, well_click) = ui.allocate_exact_size(vec2(width, height), egui::Sense::CLICK);
            // Joined, the well runs 1 px under Browse, so the two share one border instead of doubling it.
            let frame = egui::Rect::from_min_max(well.min, well.max + vec2(if joined { 1.0 } else { 0.0 }, 0.0));
            ui.painter().rect(frame, egui::CornerRadius::ZERO, t.sunken, egui::Stroke::new(1.0, t.line_strong), egui::StrokeKind::Inside);
            // `place`, not `put`: the well already took the space, and `put` would move the cursor
            // back to the inset editor's edge, so Browse would start inside the well.
            let edit = ui
                .place(
                    well.shrink2(vec2(12.0, 1.0)),
                    egui::TextEdit::singleline(folder)
                        .id_salt("install_folder")
                        .align(egui::Align2::LEFT_CENTER)
                        .frame(egui::Frame::NONE)
                        .hint_text(default.unwrap_or(tl!("System default")))
                        .desired_width(f32::INFINITY),
                )
                .accessible_name(tl!("Install folder"));
            if well_click.on_hover_cursor(egui::CursorIcon::Text).clicked() {
                edit.request_focus();
            }
            if edit.has_focus() {
                widgets::paint_focus_ring(ui, well, &t);
            }
            if widgets::button(ui, tl!("Browse…"), Kind::Secondary, 100.0).clicked()
                && let Some(selected) = host.pick_folder(if folder.is_empty() { default } else { Some(folder.as_str()) })
            {
                *folder = selected;
            }
        };
        if joined {
            ui.horizontal(row);
        } else {
            ui.vertical(row);
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Always there, so the row does not jump; it has nothing to do on the default.
                let reset = ui.add_enabled(
                    !folder.is_empty(),
                    egui::Button::new(RichText::new(tl!("Use default")).color(if folder.is_empty() { t.faint } else { t.accent_ink })).frame(false),
                );
                // A frameless button draws no focus state of its own.
                widgets::paint_focus(ui, &reset, &t);
                if reset.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    folder.clear();
                }
                // The button takes its width first; the explanation has the rest and wraps there, so
                // in a narrow column it does not run under the button.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(tl!("Apps are placed inside this folder.")).color(t.muted)).wrap());
                });
            });
        });
    }
}
