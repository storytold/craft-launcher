//! Installer-driven detection, using installed registrations as the format authority.
use std::{io, path::PathBuf};
use winreg::{RegKey, enums::*};
pub fn install() -> io::Result<()> {
    let root = PathBuf::from(
        std::env::var_os("ProgramW6432")
            .or_else(|| std::env::var_os("ProgramFiles"))
            .ok_or_else(|| io::Error::other("Program Files unavailable"))?,
    );
    let classes = RegKey::predef(HKEY_CLASSES_ROOT);
    let mut found = Vec::new();
    for base in [root.clone(), root.join("ArtCraft")] {
        if !base.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(base)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_ascii_lowercase().ends_with("craft") || !entry.file_type()?.is_dir() {
                continue;
            }
            let exe = entry
                .path()
                .join(format!("{}.exe", name.to_ascii_lowercase()));
            if exe.is_file() {
                found.push((name, exe));
            }
        }
    }
    for (name, exe) in &found {
        println!("Detected {name}: {}", exe.display());
        // Existing vendor ProgIDs provide verified format/launch contracts. Do not invent them.
        let mut count = 0;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let cap_path = format!(r"Software\ArtCraftIntegrator\Capabilities\{name}");
        let (caps, _) = hkcu.create_subkey(&cap_path)?;
        caps.set_value("ApplicationName", name)?;
        caps.set_value("ApplicationDescription", &format!("{name} file editor"))?;
        let (associations, _) = caps.create_subkey("FileAssociations")?;
        for item in classes.enum_keys() {
            let ext = item?;
            if !ext.starts_with('.') {
                continue;
            }
            let key = classes.open_subkey(&ext)?;
            let progid = match key.get_value::<String, _>("") {
                Ok(v) => v,
                Err(_) => continue,
            };
            if !progid
                .to_ascii_lowercase()
                .starts_with(&format!("{}.", name.to_ascii_lowercase()))
            {
                continue;
            }
            let command = classes
                .open_subkey(format!(r"{progid}\shell\open\command"))?
                .get_value::<String, _>("")?;
            if !command
                .to_ascii_lowercase()
                .contains(&exe.to_string_lossy().to_ascii_lowercase())
            {
                continue;
            }
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let (open, _) =
                hkcu.create_subkey(format!(r"Software\Classes\{ext}\OpenWithProgids"))?;
            // Reusing vendor ProgIDs requires no duplicate command registration.
            if open.get_raw_value(&progid).is_err() {
                open.set_value(&progid, &"")?;
            }
            associations.set_value(&ext, &progid)?;
            count += 1;
        }
        if count > 0 {
            let (registered, _) = hkcu.create_subkey(r"Software\RegisteredApplications")?;
            registered.set_value(format!("ArtCraftIntegrator.{name}"), &cap_path)?;
        }
        println!("{name}: {count} registered formats available");
        let template = match name.to_ascii_lowercase().as_str() {
            "wordcraft" => Some("docx"),
            "gridcraft" => Some("xlsx"),
            "deckcraft" => Some("pptx"),
            _ => None,
        };
        if let Some(ext) = template {
            match super::shellnew::install_builtin(ext) {
                Ok(()) => println!("ShellNew: {ext} installed"),
                Err(e) if e.to_string().contains("already exists") => {
                    println!("ShellNew: {ext}: existing handler preserved")
                }
                Err(e) => return Err(e),
            }
        }
    }
    println!("Detected {} editors", found.len());
    Ok(())
}

pub fn uninstall() -> io::Result<()> {
    super::shellnew::remove()?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey(r"Software\ArtCraftIntegrator\Capabilities") {
        Ok(caps) => {
            let registered = hkcu.open_subkey_with_flags(
                r"Software\RegisteredApplications",
                KEY_READ | KEY_SET_VALUE,
            )?;
            for name in caps.enum_keys() {
                let name = name?;
                let value = format!("ArtCraftIntegrator.{name}");
                let expected = format!(r"Software\ArtCraftIntegrator\Capabilities\{name}");
                if registered.get_value::<String, _>(&value).ok().as_deref() == Some(&expected) {
                    registered.delete_value(value)?;
                }
            }
            hkcu.delete_subkey_all(r"Software\ArtCraftIntegrator\Capabilities")?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    Ok(())
}
