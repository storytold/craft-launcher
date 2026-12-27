//! Which GPUs drive a display, so the launcher draws its window on a GPU that shows it.
//!
//! A desktop can have a GPU with no monitor attached: a Ryzen processor's integrated graphics
//! beside a graphics card that every monitor is plugged into. Drawing on it means each frame is
//! handed to the other GPU, and on Windows that path can take the integrated GPU's display driver
//! down, blacking out every monitor for minutes.

/// A GPU with a display attached to the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayGpu {
    /// PCI `(vendor, device)` ids, as wgpu's `AdapterInfo` reports them.
    pub pci: (u32, u32),
    /// Whether it drives the primary display.
    pub primary: bool,
}

/// The GPUs driving a display attached to the desktop, as far as the system says. Empty where it
/// doesn't say (other platforms, remote sessions, a failed enumeration): the caller then chooses
/// without this.
pub fn display_gpus() -> Vec<DisplayGpu> {
    #[cfg(windows)]
    {
        windows_display_gpus()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Records one display of GPU `pci`; a GPU driving several displays is one entry.
#[cfg(any(windows, test))]
fn add_display(gpus: &mut Vec<DisplayGpu>, pci: (u32, u32), primary: bool) {
    match gpus.iter_mut().find(|gpu| gpu.pci == pci) {
        Some(gpu) => gpu.primary |= primary,
        None => gpus.push(DisplayGpu { pci, primary }),
    }
}

/// From `EnumDisplayDevices`: each entry is one display device of an adapter (`\\.\DISPLAY1`),
/// with the adapter's PCI ids in its device id; a GPU with no monitor lists its devices as not
/// attached to the desktop.
#[cfg(windows)]
fn windows_display_gpus() -> Vec<DisplayGpu> {
    use winsafe::co::DISPLAY_DEVICE as Flags;
    let mut gpus = Vec::new();
    // A machine has a handful of display devices; the cap only bounds a runaway enumeration.
    for device in winsafe::EnumDisplayDevices(None, None).take(256) {
        let device = match device {
            Ok(device) => device,
            Err(e) => {
                log::debug!("display devices: {e}");
                break;
            }
        };
        if !device.StateFlags.has(Flags::ATTACHED_TO_DESKTOP) {
            continue;
        }
        let Some(pci) = pci_ids(&device.DeviceID()) else { continue };
        add_display(&mut gpus, pci, device.StateFlags.has(Flags::PRIMARY_DEVICE));
    }
    gpus
}

/// The PCI `(vendor, device)` ids in a Windows device id such as
/// `PCI\VEN_10DE&DEV_2204&SUBSYS_40421458&REV_A1`; `None` for any other kind of device.
#[cfg(any(windows, test))]
fn pci_ids(device_id: &str) -> Option<(u32, u32)> {
    let field = |key: &str| {
        device_id.split(['\\', '&']).find_map(|part| {
            let (name, hex) = part.split_at_checked(key.len())?;
            if name.eq_ignore_ascii_case(key) { u32::from_str_radix(hex, 16).ok() } else { None }
        })
    };
    Some((field("VEN_")?, field("DEV_")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_ids_come_from_windows_device_ids() {
        assert_eq!(pci_ids("PCI\\VEN_10DE&DEV_2204&SUBSYS_40421458&REV_A1"), Some((0x10de, 0x2204)));
        assert_eq!(pci_ids("pci\\ven_1002&dev_164e"), Some((0x1002, 0x164e)));
        // Remote Desktop and other non-PCI display devices, and malformed ids.
        for id in ["ROOT\\BasicDisplay\\0000", "PCI\\VEN_10DE&SUBSYS_40421458", "PCI\\VEN_10DE&DEV_ZZZZ", "VEN_&DEV_", "PCI\\VEN_é&DEV_1", ""] {
            assert_eq!(pci_ids(id), None, "{id}");
        }
    }

    #[test]
    fn a_gpu_with_several_displays_is_listed_once_and_keeps_the_primary_one() {
        let mut gpus = Vec::new();
        add_display(&mut gpus, (0x10de, 0x2204), false);
        add_display(&mut gpus, (0x10de, 0x2204), true);
        add_display(&mut gpus, (0x10de, 0x2204), false);
        assert_eq!(gpus, vec![DisplayGpu { pci: (0x10de, 0x2204), primary: true }]);
    }
}
