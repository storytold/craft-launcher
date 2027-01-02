//! ArtCraft Launcher's interface: the Craft App Suite as a grid of cards or a table, with
//! install, update, open and remove, shared by the desktop and web builds.
//!
//! The UI is thin: it draws [`model::AppEntry`]s and sends
//! [`Command`](artcraft_launcher_core::protocol::Command)s to a
//! [`Backend`](artcraft_launcher_core::protocol::Backend). The shell supplies a [`Host`] for the
//! things only it can do (notifications, the tray, quitting).

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// Translate an English UI string into the current language (see [`i18n`]).
#[macro_export]
macro_rules! tl {
    ($s:literal) => {
        $crate::i18n::t($s)
    };
}

mod app;
mod back_to_top;
mod bar;
mod bell;
mod boxes;
pub mod brand;
mod buttons;
mod card_order;
mod card_parts;
pub mod card_style;
mod card_type;
mod catalog_layout;
mod catalog_sort;
#[cfg(not(target_arch = "wasm32"))]
mod cjk_font;
mod color_columns;
mod color_dropper;
mod color_picker;
mod controls;
pub mod density;
mod details;
mod details_collapse;
mod details_gallery;
mod details_hero;
mod details_manage;
mod details_wide;
mod dialogs;
mod extensions;
mod filter_panel;
#[cfg(not(target_arch = "wasm32"))]
pub mod font_grid;
#[cfg(not(target_arch = "wasm32"))]
mod fonts;
#[cfg(not(target_arch = "wasm32"))]
pub use fonts::{Adopted, adopt_families, font_store_folder};
#[cfg(not(target_arch = "wasm32"))]
pub mod framework;
pub mod i18n;
pub mod icons;
mod install_target;
mod local_time;
pub mod model;
mod motion;
mod nightly;
mod nightly_sort;
mod notes;
mod notes_inline;
mod page_parts;
pub mod perf;
mod search_scope;
pub mod settings;
mod settings_advanced;
mod settings_agents;
mod settings_agents_access;
mod settings_ai_connections;
mod settings_appearance;
mod settings_dialog;
mod settings_extensions;
#[cfg(not(target_arch = "wasm32"))]
mod settings_fonts;
mod settings_general;
mod settings_nav;
mod settings_shell;
mod settings_storage;
mod settings_theme_builder;
mod settings_theme_colors;
mod settings_theme_editor;
mod settings_theme_library;
mod settings_theme_name;
mod settings_theme_preview;
mod settings_theme_save;
mod settings_theme_tiles;
mod settings_theme_update;
mod settings_updates;
mod sheet;
pub mod skin;
mod slider;
mod table;
mod text_surface;
pub mod theme;
pub mod theme_builder;
mod theme_draft;
mod theme_faces;
mod theme_fonts;
pub mod theme_layout;
mod theme_legacy;
mod theme_map;
mod theme_shape;
pub mod theme_suite;
mod toggle;
#[cfg(not(target_arch = "wasm32"))]
mod ui_fonts;
pub mod update_look;
mod version_menu;
mod version_preview;
mod versions;
mod views;
mod widgets;

pub use app::{Drawn, Host, LauncherUi, Page, TitleBar};
pub use i18n::{
    Lang, LangInfo, current, detect_system_lang_in_background, fmt, has, lang_from_tag, message, msg, set_current, set_system_locales, system_lang,
    t, t_id, tn, tr, tr_ctx, tr_id, trn,
};
pub use notes::show_scaled;
pub use settings::{FontSettings, Settings};
pub use settings_appearance::ShortcutIcon;
pub use settings_general::{Runtime, RuntimeFolder};
pub use settings_storage::{Disk, MoveSupport, Storage, StorageApp, StorageFolder};
