use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

const MAX_INSTALLER_BYTES: u64 = 64 * 1024 * 1024;
#[cfg(windows)]
pub(super) const RELEASES_URL: &str = "https://github.com/Jordessey/iRacing-Shot-Planner/releases";

#[derive(Deserialize)]
struct ReleaseMetadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Debug)]
enum Check {
    NoStableRelease,
    Current,
    Available(Version, Option<Installer>),
}

#[derive(Debug)]
struct Installer {
    size: u64,
    sha256: [u8; 32],
}

fn installer_name(version: &Version) -> String {
    format!("iracing-shot-planner-{version}-windows-x64-setup.exe")
}

fn compare_release(release: ReleaseMetadata, current: &Version) -> Result<Check, &'static str> {
    if release.draft || release.prerelease {
        return Ok(Check::NoStableRelease);
    }
    let version = release
        .tag_name
        .strip_prefix('v')
        .and_then(|tag| Version::parse(tag).ok())
        .ok_or("The latest GitHub release has an invalid version tag.")?;
    if !version.pre.is_empty() {
        return Ok(Check::NoStableRelease);
    }
    if !version.build.is_empty() {
        return Err("The latest GitHub release has an invalid version tag.");
    }
    if version.cmp_precedence(current).is_le() {
        return Ok(Check::Current);
    }

    let filename = installer_name(&version);
    let installer = release
        .assets
        .into_iter()
        .find(|asset| {
            asset.name == filename
                && asset.state == "uploaded"
                && (1..=MAX_INSTALLER_BYTES).contains(&asset.size)
        })
        .and_then(|asset| {
            let mut sha256 = [0; 32];
            hex::decode_to_slice(asset.digest?.strip_prefix("sha256:")?, &mut sha256).ok()?;
            Some(Installer {
                size: asset.size,
                sha256,
            })
        });
    Ok(Check::Available(version, installer))
}

impl Installer {
    fn write_verified(&self, input: impl Read, mut output: impl Write) -> io::Result<()> {
        let mut input = input.take(self.size + 1);
        let mut hash = Sha256::new();
        let mut remaining = self.size;
        let mut buffer = [0; 32 * 1024];
        loop {
            let bytes = input.read(&mut buffer)?;
            if bytes == 0 {
                break;
            }
            remaining = remaining.checked_sub(bytes as u64).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Installer exceeds its published size",
                )
            })?;
            output.write_all(&buffer[..bytes])?;
            hash.update(&buffer[..bytes]);
        }
        if remaining != 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Installer download is incomplete",
            ));
        }
        if <[u8; 32]>::from(hash.finalize()) != self.sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Installer SHA-256 differs from GitHub Releases",
            ));
        }
        Ok(())
    }

    #[cfg(windows)]
    fn stage(
        &self,
        input: impl Read,
        downloads: &std::path::Path,
        filename: &str,
        source: &str,
    ) -> io::Result<std::path::PathBuf> {
        let folder = tempfile::Builder::new()
            .prefix("iRacing Shot Planner Update - ")
            .tempdir_in(downloads)?;
        let mut temporary = tempfile::NamedTempFile::new_in(folder.path())?;
        self.write_verified(input, &mut temporary)?;
        temporary.as_file().sync_all()?;

        // Preserve Windows' Internet download warning when the user runs Setup.
        let mut zone = temporary.path().as_os_str().to_os_string();
        zone.push(":Zone.Identifier");
        let mut marker = std::fs::File::create(zone)?;
        write!(marker, "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={source}\r\n")?;
        marker.sync_all()?;
        drop(marker);

        let path = folder.path().join(filename);
        temporary.persist_noclobber(&path)?;
        folder.keep();
        Ok(path)
    }
}

#[cfg(windows)]
pub(super) enum Update {
    NoStableRelease,
    Current,
    Available {
        version: Version,
        download: Result<std::path::PathBuf, String>,
    },
}

#[cfg(windows)]
pub(super) fn check_and_download() -> Result<Update, String> {
    use std::time::Duration;

    const LATEST: &str =
        "https://api.github.com/repos/Jordessey/iRacing-Shot-Planner/releases/latest";
    let response = match agent(Duration::from_secs(12), 0)
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
    {
        Ok(response) if response.status().is_success() => response,
        Err(ureq::Error::StatusCode(404)) => return Ok(Update::NoStableRelease),
        Ok(response) => {
            return Err(format!(
                "Unexpected GitHub response ({})",
                response.status()
            ));
        }
        Err(error) => return Err(format!("Could not check GitHub Releases. {error}")),
    };
    let release = serde_json::from_reader(
        response
            .into_body()
            .into_with_config()
            .limit(1024 * 1024)
            .reader(),
    )
    .map_err(|error| format!("Could not read the GitHub release. {error}"))?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version");
    match compare_release(release, &current)? {
        Check::NoStableRelease => Ok(Update::NoStableRelease),
        Check::Current => Ok(Update::Current),
        Check::Available(version, installer) => {
            let download = match installer {
                Some(installer) => download_installer(&version, installer),
                None => Err(
                    "GitHub does not list an x64 installer with a valid SHA-256 for this release."
                        .into(),
                ),
            };
            Ok(Update::Available { version, download })
        }
    }
}

#[cfg(windows)]
fn download_installer(
    version: &Version,
    installer: Installer,
) -> Result<std::path::PathBuf, String> {
    use std::time::Duration;

    let filename = installer_name(version);
    let source = format!("{RELEASES_URL}/download/v{version}/{filename}");
    let user_dirs = directories::UserDirs::new().ok_or("Could not locate Downloads.")?;
    let downloads = user_dirs
        .download_dir()
        .ok_or("Could not locate Downloads.")?;
    let response = agent(Duration::from_secs(120), 5)
        .get(&source)
        .call()
        .map_err(|error| format!("Could not download the installer. {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Unexpected download response ({})",
            response.status()
        ));
    }
    installer
        .stage(
            response.into_body().into_reader(),
            downloads,
            &filename,
            &source,
        )
        .map_err(|error| format!("Could not save the verified installer in Downloads. {error}"))
}

#[cfg(windows)]
fn agent(timeout: std::time::Duration, redirects: u32) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(redirects)
        .timeout_global(Some(timeout))
        .user_agent(concat!("iRacing-Shot-Planner/", env!("CARGO_PKG_VERSION")))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENTS: &[u8] = b"test installer";

    fn release() -> ReleaseMetadata {
        ReleaseMetadata {
            tag_name: "v0.1.12".into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: "iracing-shot-planner-0.1.12-windows-x64-setup.exe".into(),
                state: "uploaded".into(),
                size: CONTENTS.len() as u64,
                digest: Some(format!("sha256:{}", hex::encode(Sha256::digest(CONTENTS)))),
            }],
        }
    }

    #[test]
    fn detects_newer_stable_release_with_matching_installer() {
        let current = Version::new(0, 1, 11);
        let Check::Available(version, Some(installer)) =
            compare_release(release(), &current).unwrap()
        else {
            panic!("expected newer installer");
        };
        assert_eq!(version, Version::new(0, 1, 12));
        let mut saved = Vec::new();
        installer.write_verified(CONTENTS, &mut saved).unwrap();
        assert_eq!(saved, CONTENTS);

        for running in [Version::new(0, 1, 12), Version::new(0, 1, 13)] {
            assert!(matches!(
                compare_release(release(), &running),
                Ok(Check::Current)
            ));
        }
    }

    #[test]
    fn considers_only_stable_tags_and_verifiable_assets() {
        let current = Version::new(0, 1, 11);
        let mut metadata = release();
        metadata.draft = true;
        assert!(matches!(
            compare_release(metadata, &current),
            Ok(Check::NoStableRelease)
        ));
        let mut metadata = release();
        metadata.prerelease = true;
        assert!(matches!(
            compare_release(metadata, &current),
            Ok(Check::NoStableRelease)
        ));
        let mut metadata = release();
        metadata.tag_name = "v0.1.12+custom".into();
        assert!(compare_release(metadata, &current).is_err());

        for asset in [
            Asset {
                digest: None,
                ..release().assets.remove(0)
            },
            Asset {
                digest: Some("sha256:abcd".into()),
                ..release().assets.remove(0)
            },
            Asset {
                size: MAX_INSTALLER_BYTES + 1,
                ..release().assets.remove(0)
            },
            Asset {
                name: "other-setup.exe".into(),
                ..release().assets.remove(0)
            },
        ] {
            let metadata = ReleaseMetadata {
                assets: vec![asset],
                ..release()
            };
            assert!(matches!(
                compare_release(metadata, &current),
                Ok(Check::Available(_, None))
            ));
        }
    }

    #[test]
    fn rejects_partial_oversized_and_modified_downloads() {
        let installer = Installer {
            size: CONTENTS.len() as u64,
            sha256: Sha256::digest(CONTENTS).into(),
        };
        for input in [
            b"test".as_slice(),
            b"test installer and extra",
            b"TEST INSTALLER",
        ] {
            assert!(installer.write_verified(input, io::sink()).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_exposes_verified_installer_and_preserves_internet_zone() {
        let downloads = tempfile::tempdir().unwrap();
        let filename = installer_name(&Version::new(0, 1, 12));
        let source = format!("{RELEASES_URL}/download/v0.1.12/{filename}");
        let installer = Installer {
            size: CONTENTS.len() as u64,
            sha256: Sha256::digest(CONTENTS).into(),
        };

        assert!(
            installer
                .stage(b"partial".as_slice(), downloads.path(), &filename, &source)
                .is_err()
        );
        assert_eq!(downloads.path().read_dir().unwrap().count(), 0);

        let path = installer
            .stage(CONTENTS, downloads.path(), &filename, &source)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), CONTENTS);
        let mut zone = path.into_os_string();
        zone.push(":Zone.Identifier");
        assert_eq!(
            std::fs::read_to_string(zone).unwrap(),
            format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={source}\r\n")
        );
    }
}
