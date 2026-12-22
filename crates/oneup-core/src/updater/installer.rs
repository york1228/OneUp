use super::*;
use crate::storage::InstallerExecutionMode;
use std::io::Read;

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub enum InstallerFlavor {
    Inno,
    Nsis,
    Standard,
}
#[derive(Debug, Serialize)]
pub struct InstallerPlan {
    pub path: PathBuf,
    pub flavor: InstallerFlavor,
    pub args: Vec<String>,
    pub elevated: bool,
}
impl InstallerPlan {
    pub fn detect(
        path: &Path,
        name: &str,
        mode: InstallMode,
        execution: InstallerExecutionMode,
    ) -> Result<Self> {
        let mut head = vec![];
        File::open(path)?
            .take(4 * 1024 * 1024)
            .read_to_end(&mut head)?;
        let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
        let name = name.to_lowercase();
        let elevated = mode == InstallMode::SystemInstaller;
        let flavor = if text.contains("inno setup") || name.contains("inno") {
            InstallerFlavor::Inno
        } else if text.contains("nullsoft") || text.contains("nsis error") || name.contains("nsis")
        {
            InstallerFlavor::Nsis
        } else {
            InstallerFlavor::Standard
        };
        let args = match flavor {
            _ if execution == InstallerExecutionMode::Interactive => vec![],
            InstallerFlavor::Inno => vec![
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                if elevated {
                    "/ALLUSERS"
                } else {
                    "/CURRENTUSER"
                },
            ],
            InstallerFlavor::Nsis => vec!["/S"],
            InstallerFlavor::Standard => vec![],
        }
        .into_iter()
        .map(String::from)
        .collect();
        Ok(Self {
            path: path.into(),
            flavor,
            args,
            elevated,
        })
    }
}
pub trait InstallerLauncher: Send + Sync {
    /// Must wait for exit before returning, including elevated launches.
    fn launch(&self, plan: &InstallerPlan) -> Result<u32>;
}
pub struct NativeLauncher;
impl InstallerLauncher for NativeLauncher {
    fn launch(&self, plan: &InstallerPlan) -> Result<u32> {
        if plan.elevated {
            #[cfg(windows)]
            return windows::elevated(plan);
            #[cfg(not(windows))]
            bail!("Windows required");
        }
        Ok(std::process::Command::new(&plan.path)
            .args(&plan.args)
            .status()?
            .code()
            .context("Installer terminated")? as u32)
    }
}

pub(super) struct InstallerStrategy;
#[async_trait::async_trait]
impl UpdaterStrategy for InstallerStrategy {
    async fn apply(
        &self,
        engine: &Engine<'_>,
        a: &ManagedApp,
        p: &UpdatePlan,
        package: &Path,
        emit: &Progress<'_>,
    ) -> Result<String> {
        ensure!(a.executable.is_file(), "Missing installation");
        let plan = InstallerPlan::detect(
            package,
            &p.asset,
            a.mode,
            engine.store.settings()?.installer_mode,
        )?;
        emit(Event::Installing);
        let code = engine.launcher.launch(&plan)?;
        ensure!(code == 0, "Installer exited with code {code}");
        emit(Event::VerifyingInstall);
        verify(a, p).await?;
        Ok(format!("{:?} exited 0, verified", plan.flavor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wizard_omits_arguments_without_changing_elevation() -> Result<()> {
        use InstallerExecutionMode::{Interactive, Silent};
        let fixture = tempfile::NamedTempFile::new()?;
        for mode in [InstallMode::UserInstaller, InstallMode::SystemInstaller] {
            let system = mode == InstallMode::SystemInstaller;
            for (name, flag) in [("inno.exe", "/VERYSILENT"), ("nsis.exe", "/S")] {
                let plan = InstallerPlan::detect(fixture.path(), name, mode, Silent)?;
                assert_eq!(plan.args[0], flag);
                assert_eq!(plan.elevated, system);
                let wizard = InstallerPlan::detect(fixture.path(), name, mode, Interactive)?;
                assert!(wizard.args.is_empty());
                assert_eq!(wizard.elevated, system);
            }
        }
        Ok(())
    }
}
