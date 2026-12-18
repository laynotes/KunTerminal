//! Exercise the same parser, pinned key and signature checks as the app.
//! Does not install anything, start a terminal or read user configuration.
use kun_core::update::{check, verify_manifest, verify_package};
use std::{env, fs, path::Path};

const KEY: &str = include_str!("../../../packaging/update-public-key.txt");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [flag] if flag == "--github" => {
            let version = env!("CARGO_PKG_VERSION");
            if let Some(update) = check(version, KEY.trim())? {
                println!("Verified newer release v{}", update.version);
            } else {
                println!("No newer stable release for v{version}.");
            }
        }
        [dir, filename] => {
            let dir = Path::new(dir);
            let manifest = fs::read(dir.join("latest.json"))?;
            let signature = fs::read_to_string(dir.join("latest.json.sig"))?;
            let release = verify_manifest(&manifest, signature.trim(), "0.0.0", KEY.trim())?
                .ok_or("Expected a release newer than 0.0.0")?;
            if release.version != env!("CARGO_PKG_VERSION") {
                return Err("Release and workspace versions differ".into());
            }
            let path = dir.join(filename);
            if fs::metadata(&path)?.len() != release.size {
                return Err("Unexpected package length".into());
            }
            verify_package(&release, KEY.trim(), &fs::read(path)?)?;
            println!(
                "Verified v{} manifest and package ({}, {} bytes)",
                release.version, filename, release.size
            );
        }
        _ => return Err("Use --github or <release directory> <update archive filename>".into()),
    }
    Ok(())
}
