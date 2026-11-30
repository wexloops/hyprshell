//! Windows Subsystem for Linux, if present: the default distro and its home folder.
//! Found once in the background; everything that uses it copes with "not (yet) known".

use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct Wsl {
    pub distro: String,
    /// Linux home, e.g. /home/alex.
    pub home: String,
}

static WSL: OnceLock<Option<Wsl>> = OnceLock::new();

#[cfg(windows)]
fn reg_str(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let k: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let v: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut len)
    };
    if r != 0 {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
}

#[cfg(not(windows))]
fn reg_str(_: &str, _: &str) -> Option<String> {
    None
}

const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

/// The default distro's name, from the registry (cheap, no WSL boot).
pub fn default_distro() -> Option<String> {
    let guid = reg_str(LXSS, "DefaultDistribution")?;
    reg_str(&format!(r"{LXSS}\{guid}"), "DistributionName").filter(|s| !s.is_empty())
}

/// True when a Linux distro is installed for this user.
pub fn installed() -> bool {
    default_distro().is_some()
}

/// Look up the home folder in the background (this starts the distro if it's asleep).
pub fn detect_async() {
    std::thread::Builder::new()
        .name("hg-wsl".into())
        .spawn(|| {
            let found = default_distro().and_then(|distro| {
                let mut cmd = std::process::Command::new("wsl.exe");
                cmd.args(["-d", &distro, "-e", "sh", "-c", "printf %s \"$HOME\""]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                let out = cmd.output().ok()?;
                let home = String::from_utf8_lossy(&out.stdout).trim().to_string();
                home.starts_with('/').then_some(Wsl { distro, home })
            });
            let _ = WSL.set(found);
        })
        .ok();
}

pub fn get() -> Option<&'static Wsl> {
    WSL.get().and_then(|o| o.as_ref())
}

/// A Linux path as Windows sees it: \\wsl.localhost\<distro>\...
pub fn unc(linux: &str) -> Option<PathBuf> {
    let w = get()?;
    Some(PathBuf::from(format!(r"\\wsl.localhost\{}{}", w.distro, linux.replace('/', "\\"))))
}

pub fn home_unc() -> Option<PathBuf> {
    unc(&get()?.home)
}

pub fn home_linux() -> Option<String> {
    get().map(|w| w.home.clone())
}
