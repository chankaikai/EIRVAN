//! Unique device code shown in settings （关于 → 设备码）.
//!
//! The code is derived from stable hardware identifiers (motherboard
//! and whole-system serial numbers from the BIOS), so it survives
//! reinstalling the app and reinstalling Windows on the same
//! machine. Raw serials never leave this module: only a BLAKE3
//! hash of them is formatted into the public code, and the code is
//! only ever displayed locally — nothing is uploaded or reported.

use std::sync::OnceLock;

/// The device code for this machine, e.g. `E-7K2M-9QX4-…`.
/// Computed once per process; the registry lookups behind it are
/// fast, and the PowerShell fallback (placeholder-serial machines
/// only) runs at most once.
pub fn device_code() -> &'static str {
    static CODE: OnceLock<String> = OnceLock::new();
    CODE.get_or_init(|| code_from_parts(&hardware_parts()))
}

/// Format the public code from normalized hardware parts. Pure and
/// deterministic: same parts, same code, on every install.
fn code_from_parts(parts: &[String]) -> String {
    let joined = if parts.is_empty() {
        // No usable hardware identifier at all (exotic VM): fall
        // back to host/user names so the code is at least stable
        // for this Windows account instead of random per launch.
        format!(
            "{}|{}",
            std::env::var("COMPUTERNAME").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        )
    } else {
        parts.join("|")
    };
    let hash = blake3::derive_key("eirvan device code v1", joined.as_bytes());
    // 10 bytes = 80 bits = 16 Crockford base32 characters.
    let chars: Vec<char> = encode_base32(&hash[..10]).chars().collect();
    format!(
        "E-{}-{}-{}-{}",
        chars[0..4].iter().collect::<String>(),
        chars[4..8].iter().collect::<String>(),
        chars[8..12].iter().collect::<String>(),
        chars[12..16].iter().collect::<String>(),
    )
}

const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn encode_base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 8 / 5);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Normalize one hardware identifier: uppercase alphanumerics only,
/// so spacing/case differences between sources cannot change the
/// code. Returns `None` for empty or well-known placeholder values
/// OEMs leave in the BIOS ("To be filled by O.E.M." and friends),
/// which are shared by whole production runs and identify nothing.
fn normalize(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    const PLACEHOLDERS: &[&str] = &[
        "TOBEFILLEDBYOEM",
        "DEFAULTSTRING",
        "NONE",
        "NA",
        "NOTAPPLICABLE",
        "NOTSPECIFIED",
        "SYSTEMSERIALNUMBER",
        "BASEBOARDSERIALNUMBER",
        "OEM",
        "UNKNOWN",
        "00000000",
        "FFFFFFFF",
        "0123456789",
    ];
    if cleaned.len() < 4 || PLACEHOLDERS.contains(&cleaned.as_str()) {
        return None;
    }
    // All-same-character values (0000…, FFFF…) are placeholders too.
    if cleaned
        .chars()
        .all(|c| c == cleaned[..1].chars().next().unwrap())
    {
        return None;
    }
    Some(cleaned)
}

/// Stable hardware parts for this machine, in a fixed order.
fn hardware_parts() -> Vec<String> {
    #[cfg(windows)]
    {
        windows_parts()
    }
    #[cfg(not(windows))]
    {
        // Development machines only; the product is Windows-only.
        std::fs::read_to_string("/etc/machine-id")
            .ok()
            .and_then(|id| normalize(&id))
            .into_iter()
            .collect()
    }
}

#[cfg(windows)]
fn windows_parts() -> Vec<String> {
    // Primary source: BIOS serials mirrored into the registry.
    // Reading them is instant and survives an OS reinstall.
    let mut parts = Vec::new();
    for value in ["BaseBoardSerialNumber", "SystemSerialNumber"] {
        if let Some(serial) = reg_value(r"HKLM\HARDWARE\DESCRIPTION\System\BIOS", value)
            .and_then(|raw| normalize(&raw))
        {
            parts.push(serial);
        }
    }
    if !parts.is_empty() {
        return parts;
    }
    // Placeholder-serial machines (many DIY desktops): fall back to
    // the SMBIOS UUID plus disk serials via CIM. Slower, once.
    cim_parts()
}

/// One `REG_SZ` value from `reg query`, no console window flash.
#[cfg(windows)]
fn reg_value(key: &str, value: &str) -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    let mut command = std::process::Command::new("reg");
    command.args(["query", key, "/v", value]);
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = command.output().ok()?;
    parse_reg_value(&String::from_utf8_lossy(&output.stdout), value)
}

/// Parse `reg query` output: `    Name    REG_SZ    the value`.
#[cfg(any(windows, test))]
fn parse_reg_value(output: &str, value: &str) -> Option<String> {
    let line = output.lines().find(|line| line.contains(value))?;
    let after_type = line.split("REG_SZ").nth(1)?;
    let raw = after_type.trim();
    (!raw.is_empty()).then(|| raw.to_owned())
}

/// SMBIOS UUID + sorted disk serials from CIM (PowerShell). Only
/// used when BIOS serials are placeholders.
#[cfg(windows)]
fn cim_parts() -> Vec<String> {
    use std::os::windows::process::CommandExt as _;
    let script = "\
        (Get-CimInstance Win32_ComputerSystemProduct).UUID; \
        (Get-CimInstance Win32_DiskDrive | Sort-Object SerialNumber).SerialNumber";
    let mut command = std::process::Command::new("powershell");
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        script,
    ]);
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let Ok(output) = command.output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(normalize)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_e_prefixed_and_grouped() {
        let code = code_from_parts(&["ABC1234567".into(), "XYZ9876543".into()]);
        assert!(code.starts_with("E-"), "{code}");
        let groups: Vec<&str> = code.split('-').collect();
        assert_eq!(groups.len(), 5);
        assert!(groups[1..].iter().all(|group| group.len() == 4));
    }

    #[test]
    fn code_is_deterministic_and_machine_specific() {
        let a = code_from_parts(&["ABC1234567".into()]);
        let b = code_from_parts(&["ABC1234567".into()]);
        let c = code_from_parts(&["ABC1234568".into()]);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn placeholders_are_rejected() {
        for raw in [
            "To be filled by O.E.M.",
            "Default string",
            "None",
            "0000000000",
            "FFFFFFFFFFFF",
            "  ",
            "ab",
        ] {
            assert_eq!(normalize(raw), None, "{raw}");
        }
        assert_eq!(normalize(" mb-1234 5678 "), Some("MB12345678".to_owned()));
    }

    #[test]
    fn reg_output_parses() {
        let output = "\r\nHKEY_LOCAL_MACHINE\\HARDWARE\\DESCRIPTION\\System\\BIOS\r\n    BaseBoardSerialNumber    REG_SZ    MB12345678\r\n\r\n";
        assert_eq!(
            parse_reg_value(output, "BaseBoardSerialNumber"),
            Some("MB12345678".to_owned())
        );
        assert_eq!(parse_reg_value(output, "SystemSerialNumber"), None);
    }
}
