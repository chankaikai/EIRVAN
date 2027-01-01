//! Usage: eirvan-pack <version> <built-dir> <previous-dir> <output-dir> [installer-exe]
//!
//! The optional installer is the Inno Setup output
//! (`EIRVAN-Setup-<version>.exe`); the release workflow always
//! passes it, so a public release always carries the installer
//! alongside the in-app update payload and its delta patches.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (version, built, previous, output, installer) = match args.as_slice() {
        [version, built, previous, output] => (version, built, previous, output, None),
        [version, built, previous, output, installer] => {
            (version, built, previous, output, Some(installer.as_str()))
        }
        _ => {
            eprintln!("用法：eirvan-pack <版本> <构建目录> <旧版本目录> <输出目录> [安装包exe]");
            return ExitCode::FAILURE;
        }
    };
    // The release workflow runs this from the repository root; refuse
    // to pack a release whose embedded main or recovery public key is
    // missing, so a keyless build can never be published by accident.
    for key_file in ["release/public_key.txt", "release/recovery_public_key.txt"] {
        let configured =
            std::fs::read_to_string(key_file).is_ok_and(|contents| !contents.trim().is_empty());
        if !configured {
            eprintln!("{key_file} 为空：先在私有仓后台生成主+备用密钥并把公钥提交到本仓");
            return ExitCode::FAILURE;
        }
    }
    let result = semver::Version::parse(version)
        .map_err(|e| e.to_string())
        .and_then(|version| {
            eirvan_pack::pack(
                version,
                Path::new(built),
                Path::new(previous),
                Path::new(output),
                installer.map(Path::new),
            )
            .map_err(|e| e.to_string())
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
