//! Launcher feature flags backed by `craft-flags` (`ArtCraft/flags.toml` or `CRAFT_FLAGS`).
//!
//! Optional surfaces that are not ready for Stable stay off by default until explicitly enabled
//! through `ArtCraft/flags.toml` or `CRAFT_FLAGS`.

use artcraft_launcher_core::protocol::FeatureFlags;
use craft_flags::Flag;

/// Extensions (`craft.ing`) marketplace discovery, Settings category, Search group, and community CTA.
pub const EXTENSIONS: Flag = Flag {
    id: "EXTENSIONS",
    title: "Extensions (craft.ing)",
    description: "Show the Extensions page, Settings category, and search results for craft.ing.",
    default: false,
};

/// Settings -> AI connections category for configuring external AI providers and models.
pub const AI_CONNECTIONS: Flag =
    Flag { id: "AI-CONNECTIONS", title: "AI connections", description: "Show the AI connections category in launcher Settings.", default: false };

/// ThemeCraft live sync and the Theme selector in Settings -> Appearance.
pub const THEMECRAFT_SYNC: Flag = Flag {
    id: "THEMECRAFT-SYNC",
    title: "ThemeCraft sync",
    description: "Enable ThemeCraft live theme sync and the Theme selector in Appearance settings.",
    default: false,
};

/// Evaluate the launcher's feature flags from an already-loaded [`craft_flags::Flags`].
pub fn from_flags(flags: &craft_flags::Flags) -> FeatureFlags {
    FeatureFlags {
        extensions: flags.enabled(&EXTENSIONS),
        ai_connections: flags.enabled(&AI_CONNECTIONS),
        themecraft_sync: flags.enabled(&THEMECRAFT_SYNC),
    }
}

/// Load the launcher's feature flags from `ArtCraft/flags.toml` and `CRAFT_FLAGS`.
pub fn load() -> FeatureFlags {
    from_flags(&craft_flags::load())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_flag_ids_are_valid() {
        for flag in [EXTENSIONS, AI_CONNECTIONS, THEMECRAFT_SYNC] {
            assert!(craft_flags::valid_id(flag.id), "invalid flag id {}", flag.id);
            assert!(!flag.default, "launcher flag {} must default off on Stable", flag.id);
        }
    }

    #[test]
    fn launcher_flags_default_off_and_respond_to_file_and_env() {
        let empty = craft_flags::Flags::from_parts(None, None);
        assert_eq!(from_flags(&empty), FeatureFlags::default());

        let from_file = craft_flags::Flags::from_parts(Some("[flags]\nEXTENSIONS = true\nTHEMECRAFT-SYNC = true\n"), None);
        assert_eq!(from_flags(&from_file), FeatureFlags { extensions: true, ai_connections: false, themecraft_sync: true });

        let env_override = craft_flags::Flags::from_parts(Some("[flags]\nEXTENSIONS = true\n"), Some("-EXTENSIONS,AI-CONNECTIONS,THEMECRAFT-SYNC=1"));
        assert_eq!(from_flags(&env_override), FeatureFlags { extensions: false, ai_connections: true, themecraft_sync: true });
    }
}
