//! Per-user registration. Never writes UserChoice or extension default values.
use std::{io, path::Path};
use winreg::{RegKey, enums::*};

const ROOT: &str = r"Software\Classes\ArtCraftIntegrator.Editor";
const OWNER: &str = "ArtCraft Windows Integrator";

pub fn register(exe: &Path, extensions: &[String]) -> io::Result<()> {
    super::validate(exe).map_err(io::Error::other)?;
    if extensions.is_empty() || extensions.iter().any(|e| !valid_extension(e)) {
        return Err(io::Error::other("Specify extensions such as pdf,png"));
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey(ROOT) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
        Ok(existing) => {
            if existing
                .get_value::<String, _>("IntegratorOwner")
                .ok()
                .as_deref()
                != Some(OWNER)
            {
                return Err(io::Error::other(
                    "Registration belongs to another application",
                ));
            }
            return Err(io::Error::other(
                "Remove the existing registration before changing it",
            ));
        }
    }
    for ext in extensions {
        match hkcu.open_subkey(format!(r"Software\Classes\.{ext}\OpenWithProgids")) {
            Ok(k) => match k.get_raw_value("ArtCraftIntegrator.Editor") {
                Ok(_) => {
                    return Err(io::Error::other(
                        "Existing Open With value: registration refused",
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    let (key, disposition) = hkcu.create_subkey(ROOT)?;
    if disposition != REG_CREATED_NEW_KEY {
        return Err(io::Error::other("Concurrent registration detected"));
    }
    let mut written = Vec::new();
    let command = format!("\"{}\" \"%1\"", exe.display());
    let result = (|| {
        key.set_value("IntegratorOwner", &OWNER)?;
        key.set_value("", &"ArtCraft editor")?;
        key.set_value("Extensions", &extensions.join(","))?;
        let (open, _) = key.create_subkey(r"shell\open\command")?;
        open.set_value("", &command)?;
        for ext in extensions {
            let (open_with, _) =
                hkcu.create_subkey(format!(r"Software\Classes\.{ext}\OpenWithProgids"))?;
            open_with.set_value("ArtCraftIntegrator.Editor", &"")?;
            written.push(ext.clone());
        }
        Ok(())
    })();
    if let Err(error) = result {
        for ext in written {
            let k = hkcu.open_subkey_with_flags(
                format!(r"Software\Classes\.{ext}\OpenWithProgids"),
                KEY_SET_VALUE,
            )?;
            k.delete_value("ArtCraftIntegrator.Editor")?;
        }
        hkcu.delete_subkey_all(ROOT)?;
        return Err(error);
    }
    Ok(())
}
pub fn remove() -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = match hkcu.open_subkey(ROOT) {
        Ok(k) => k,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if key.get_value::<String, _>("IntegratorOwner")? != OWNER {
        return Err(io::Error::other("Foreign registration: removal refused"));
    }
    let extensions: String = key.get_value("Extensions")?;
    for ext in extensions.split(',').filter(|e| valid_extension(e)) {
        match hkcu.open_subkey_with_flags(
            format!(r"Software\Classes\.{ext}\OpenWithProgids"),
            KEY_SET_VALUE,
        ) {
            Ok(k) => match k.delete_value("ArtCraftIntegrator.Editor") {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    hkcu.delete_subkey_all(ROOT)
}
fn valid_extension(ext: &str) -> bool {
    !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|c| c.is_ascii_alphanumeric())
}
#[cfg(test)]
mod tests {
    #[test]
    fn extension_keys_cannot_escape() {
        for bad in ["", "../pdf", "pdf\\shell", ".pdf", "pdf,png"] {
            assert!(!super::valid_extension(bad));
        }
        assert!(super::valid_extension("docx"));
    }
}
