//! Whether the OS asks for fewer animations: Windows' "Animation effects" switched off, macOS'
//! "Reduce motion", a Linux or BSD desktop's animations setting. The UI asks about once a second
//! while it draws (`Host::reduce_motion`), so a change shows without a restart.

/// Does the OS ask for fewer animations? Animations stay on where it can't be told.
#[cfg(windows)]
pub fn reduced() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Control Panel\Desktop")
        .and_then(|desktop| desktop.get_raw_value("UserPreferencesMask"))
        .is_ok_and(|mask| animations_off(&mask.bytes))
}

/// Windows keeps `SPI_GETCLIENTAREAANIMATION` (the switch in Settings, and what browsers follow
/// for `prefers-reduced-motion`) as bit 33 of `UserPreferencesMask`. Reading the registry stands
/// in for `SystemParametersInfoW`, which needs `unsafe`. A mask too short for the bit says nothing.
#[cfg(any(windows, test))]
fn animations_off(mask: &[u8]) -> bool {
    mask.get(4).is_some_and(|byte| byte & 0b10 == 0)
}

/// Does the OS ask for fewer animations?
#[cfg(target_os = "macos")]
pub fn reduced() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Does the desktop ask for fewer animations? What its settings portal last said: the first call
/// starts a thread that asks it and then follows its changes, as an answer over D-Bus can take a
/// while and the UI must not wait for one. The thread tries again when the portal isn't up yet
/// or goes away. Animations stay on until it has answered, and while there is no portal.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn reduced() -> bool {
    use std::sync::Once;
    use std::sync::atomic::Ordering;
    static WATCH: Once = Once::new();
    WATCH.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("reduced-motion".into()).spawn(|| {
            crate::settings_portal::keep_watching(
                "desktop animation setting",
                || true,
                portal::watch,
                || portal::REDUCED.store(false, Ordering::Relaxed),
                std::thread::sleep,
            );
        }) {
            log::warn!("couldn't follow the desktop's animation setting: {e}");
        }
    });
    portal::REDUCED.load(Ordering::Relaxed)
}

/// The desktop's animation settings, from the XDG desktop portal.
#[cfg(all(unix, not(target_os = "macos")))]
mod portal {
    use std::sync::atomic::{AtomicBool, Ordering};

    use zbus::blocking::Proxy;
    use zbus::zvariant::Value;

    use crate::settings_portal::PortalEvent;

    pub static REDUCED: AtomicBool = AtomicBool::new(false);

    const REDUCED_MOTION: (&str, &str) = ("org.freedesktop.appearance", "reduced-motion");
    const GNOME_ANIMATIONS: (&str, &str) = ("org.gnome.desktop.interface", "enable-animations");
    const KDE_ANIMATION_SPEED: (&str, &str) = ("org.kde.kdeglobals.KDE", "AnimationDurationFactor");

    /// Keeps [`REDUCED`] to what the portal says, resetting it when the portal leaves and
    /// re-reading when a portal owner returns.
    pub fn watch(ready: &mut dyn FnMut()) -> zbus::Result<()> {
        let settings = crate::settings_portal::settings()?;
        // Subscribe before reading so a change or portal exit during startup is not missed.
        let events = crate::settings_portal::events(None)?;
        REDUCED.store(reduced(&settings)?, Ordering::Relaxed);
        ready();
        for event in events {
            match event? {
                PortalEvent::SettingChanged(namespace, key, _) if is_animation_setting(&namespace, &key) => {
                    REDUCED.store(reduced(&settings)?, Ordering::Relaxed);
                }
                PortalEvent::OwnerLost => {
                    REDUCED.store(false, Ordering::Relaxed);
                }
                PortalEvent::OwnerAcquired => {
                    REDUCED.store(reduced(&settings)?, Ordering::Relaxed);
                }
                PortalEvent::SettingChanged(..) => {}
            }
        }
        Ok(())
    }

    /// Whether a changed setting is one [`reduced`] reads: the portal signals every setting a
    /// desktop changes, and each other one would cost three calls for nothing.
    fn is_animation_setting(namespace: &str, key: &str) -> bool {
        [REDUCED_MOTION, GNOME_ANIMATIONS, KDE_ANIMATION_SPEED].contains(&(namespace, key))
    }

    /// Any one of the settings desktops keep this in asking for fewer animations is enough: the
    /// portal's own `reduced-motion`, GNOME's `enable-animations` (which desktops built on GTK
    /// share), and KDE's animation speed, where 0 is "instant".
    fn reduced(settings: &Proxy<'_>) -> zbus::Result<bool> {
        if crate::settings_portal::read_setting(settings, REDUCED_MOTION.0, REDUCED_MOTION.1)?.is_some_and(|v| matches!(plain(&v), Value::U32(1))) {
            return Ok(true);
        }
        if crate::settings_portal::read_setting(settings, GNOME_ANIMATIONS.0, GNOME_ANIMATIONS.1)?
            .is_some_and(|v| matches!(plain(&v), Value::Bool(false)))
        {
            return Ok(true);
        }
        Ok(crate::settings_portal::read_setting(settings, KDE_ANIMATION_SPEED.0, KDE_ANIMATION_SPEED.1)?.is_some_and(|v| match plain(&v) {
            Value::Str(factor) => factor.trim().parse::<f64>().is_ok_and(|f| f == 0.0),
            Value::F64(factor) => *factor == 0.0,
            _ => false,
        }))
    }

    /// The value inside the variants the portal wraps it in (`Read` wraps it twice).
    fn plain<'v>(value: &'v Value<'v>) -> &'v Value<'v> {
        match value {
            Value::Value(inner) => plain(inner),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_animation_setting_is_bit_33_of_the_mask() {
        // Windows' default mask, then one from a machine with "Animation effects" switched off.
        assert!(!animations_off(&[0x9E, 0x1E, 0x07, 0x80, 0x12, 0x00, 0x00, 0x00]));
        assert!(animations_off(&[0x90, 0x12, 0x03, 0x80, 0x10, 0x00, 0x00, 0x00]));
    }

    #[test]
    fn a_short_mask_leaves_animations_on() {
        assert!(!animations_off(&[]));
        assert!(!animations_off(&[0x90, 0x12, 0x03, 0x80]));
    }
}
