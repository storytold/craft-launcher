//! ShellNew uses an existing valid OOXML document as its template.
use std::io;
use winreg::{RegKey, enums::*};
const OWNER: &str = "ArtCraft Windows Integrator";
pub fn install_builtin(ext: &str) -> io::Result<()> {
    if !["docx", "xlsx", "pptx"].contains(&ext) {
        return Err(io::Error::other("Unsupported template format"));
    }
    let executable = std::env::current_exe()?;
    let folder = executable
        .parent()
        .ok_or_else(|| io::Error::other("Executable directory unavailable"))?;
    let template = folder.join(format!("blank.{ext}"));
    if !template.is_file() {
        return Err(io::Error::other(format!(
            "Template missing: {}",
            template.display()
        )));
    }
    let relative = format!(r"Software\Classes\.{ext}\ShellNew");
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let progid = match ext {
        "docx" => "WordCraft.Document",
        "xlsx" => "GridCraft.Workbook",
        "pptx" => "DeckCraft.Presentation",
        _ => return Err(io::Error::other("Unsupported format")),
    };
    let classes = RegKey::predef(HKEY_CLASSES_ROOT);
    classes.open_subkey(format!(r"{progid}\shell\open\command"))?;
    let (extension, _) = hkcu.create_subkey(format!(r"Software\Classes\.{ext}"))?;
    // ShellNew enumeration requires the extension's legacy class identifier.
    // This does not touch the protected UserChoice default application.
    if classes
        .open_subkey(format!(".{ext}"))?
        .get_value::<String, _>("")
        .unwrap_or_default()
        .is_empty()
    {
        extension.set_value("", &progid)?;
        extension.set_value("ArtCraftIntegratorAddedProgId", &progid)?;
    }
    // Check the merged view as well: never shadow an Office/system ShellNew entry.
    match RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(format!(r".{ext}\ShellNew")) {
        Ok(existing)
            if existing
                .get_value::<String, _>("IntegratorOwner")
                .ok()
                .as_deref()
                == Some(OWNER) =>
        {
            let key = hkcu.open_subkey_with_flags(&relative, KEY_SET_VALUE)?;
            key.set_value("FileName", &template.as_os_str())?;
            match key.delete_value("Data") {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
            return Ok(());
        }
        Ok(_) => {
            return Err(io::Error::other(
                "A ShellNew handler already exists; it has been preserved",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let (key, disposition) = hkcu.create_subkey(&relative)?;
    if disposition != REG_CREATED_NEW_KEY {
        return Err(io::Error::other("ShellNew already exists"));
    }
    let result = (|| {
        key.set_value("IntegratorOwner", &OWNER)?;
        key.set_value("FileName", &template.as_os_str())
    })();
    if result.is_err() {
        hkcu.delete_subkey_all(relative)?;
    }
    result
}
pub fn remove() -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for ext in ["docx", "xlsx", "pptx"] {
        let relative = format!(r"Software\Classes\.{ext}\ShellNew");
        match hkcu.open_subkey(&relative) {
            Ok(key) => {
                if key
                    .get_value::<String, _>("IntegratorOwner")
                    .ok()
                    .as_deref()
                    == Some(OWNER)
                {
                    hkcu.delete_subkey_all(relative)?;
                    let extension = hkcu.open_subkey_with_flags(
                        format!(r"Software\Classes\.{ext}"),
                        KEY_READ | KEY_SET_VALUE,
                    )?;
                    if let Ok(added) =
                        extension.get_value::<String, _>("ArtCraftIntegratorAddedProgId")
                    {
                        if extension.get_value::<String, _>("").ok().as_deref() == Some(&added) {
                            extension.delete_value("")?;
                        }
                        extension.delete_value("ArtCraftIntegratorAddedProgId")?;
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
