//! Windows' Developer Mode, which the game needs on NVIDIA's cards to keep the driver from compiling shaders during play.

use anyhow::Context as _;

use crate::{Reply, pcinfo, pcsetup, process, reply};

pub(crate) const KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock";
pub(crate) const VALUE: &str = "AllowDevelopmentWithoutDevLicense";
/// The one Settings page the launcher opens. The page never names an address of its own.
const SETTINGS: &str = "ms-settings:developers";
const NVIDIA: u32 = 0x10de;

/// Whether `reg query`'s answer says the mode is on. Windows has no such value until it was first switched on.
fn is_on(answer: &str) -> bool {
    pcsetup::parse_reg_value(answer, VALUE).and_then(|data| pcsetup::dword(&data)) == Some(1)
}

/// `None` where there is nothing to say: not Windows, under Wine or Proton, or Windows could not be asked.
#[tauri::command(async)]
pub fn developer_mode() -> Option<bool> {
    if !cfg!(windows) || pcinfo::wine().is_some() {
        return None;
    }
    pcsetup::run("reg.exe", &["query", KEY, "/v", VALUE]).map(|answer| is_on(&answer))
}

fn suggest(vendor_id: Option<u32>, developer_mode: Option<bool>) -> bool {
    vendor_id == Some(NVIDIA) && developer_mode == Some(false)
}

/// Whether to tell the player of it. Windows is asked only where the card is NVIDIA's.
pub(crate) fn tip(vendor_id: Option<u32>) -> bool {
    vendor_id == Some(NVIDIA) && suggest(vendor_id, developer_mode())
}

#[tauri::command]
pub fn open_developer_settings() -> Reply<()> {
    reply((|| {
        if !cfg!(windows) {
            anyhow::bail!("Developer Settings are a part of Windows.");
        }
        let explorer = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .context("The Windows folder could not be located")?
            .join("explorer.exe");
        process::command(explorer).arg(SETTINGS).spawn().context("Opening Developer Settings")?;
        Ok(())
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_value_of_one_is_developer_mode() {
        let answer = |data| format!("\r\n{KEY}\r\n    {VALUE}    REG_DWORD    {data}\r\n\r\n");
        assert!(is_on(&answer("0x1")));
        assert!(!is_on(&answer("0x0")));
        // A missing value: reg.exe writes only to its error output.
        assert!(!is_on(""));
    }

    #[test]
    fn only_an_nvidia_card_without_developer_mode_is_told() {
        assert!(suggest(Some(NVIDIA), Some(false)));
        assert!(!suggest(Some(NVIDIA), Some(true)));
        assert!(!suggest(Some(NVIDIA), None));
        for other in [Some(0x1002), Some(0x8086), None] {
            assert!(!suggest(other, Some(false)));
            assert!(!tip(other));
        }
    }
}
