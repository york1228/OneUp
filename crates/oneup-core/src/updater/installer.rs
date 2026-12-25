use super::*;
use crate::storage::InstallerExecutionMode;
use std::io::Read;

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub enum InstallerFlavor {
    Inno,
    Nsis,
    Msi,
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
    pub fn fresh(
        path: &Path,
        name: &str,
        mode: InstallMode,
        execution: InstallerExecutionMode,
        dir: Option<&Path>,
    ) -> Result<Self> {
        // For a requested destination, never infer support from a filename.
        let custom = dir.is_some() && execution == InstallerExecutionMode::Silent;
        let lower = name.to_ascii_lowercase();
        let msi = lower.ends_with(".msi");
        if custom && !msi && (lower.contains("squirrel") || lower.contains("velopack")) {
            bail!("该安装包不支持静默指定目录，建议切换为「弹出向导」自选安装位置");
        }
        let mut plan = Self::classify(path, name, mode, execution, custom)?;
        if let Some(dir) = dir.filter(|_| custom) {
            cache::validate_path(dir)?;
            let value = dir.to_str().context("安装位置无效")?;
            ensure!(
                !value.contains(['"', '\r', '\n', '\0']) && !value.ends_with(' '),
                "安装位置无效"
            );
            let value = value.trim_end_matches(['\\', '/']);
            ensure!(dir.parent().is_some(), "请选择磁盘下的子目录");
            plan.args.push(match plan.flavor {
                InstallerFlavor::Nsis => format!("/D={value}"),
                InstallerFlavor::Inno => format!("/DIR=\"{value}\""),
                InstallerFlavor::Msi => format!("INSTALLDIR=\"{value}\""),
                InstallerFlavor::Standard => {
                    bail!("该安装包不支持静默指定目录，建议切换为「弹出向导」自选安装位置")
                }
            });
        }
        Ok(plan)
    }
    #[cfg(windows)]
    pub(super) fn raw_directory(&self, arg: &str) -> bool {
        match self.flavor {
            InstallerFlavor::Nsis => arg.starts_with("/D="),
            InstallerFlavor::Inno => arg.starts_with("/DIR=\""),
            InstallerFlavor::Msi => arg.starts_with("INSTALLDIR=\""),
            _ => false,
        }
    }

    pub fn detect(
        path: &Path,
        name: &str,
        mode: InstallMode,
        execution: InstallerExecutionMode,
    ) -> Result<Self> {
        Self::classify(path, name, mode, execution, false)
    }
    fn classify(
        path: &Path,
        name: &str,
        mode: InstallMode,
        execution: InstallerExecutionMode,
        custom: bool,
    ) -> Result<Self> {
        let mut head = vec![];
        File::open(path)?
            .take(4 * 1024 * 1024)
            .read_to_end(&mut head)?;
        let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
        let name = name.to_lowercase();
        let elevated = mode == InstallMode::SystemInstaller;
        let flavor = if name.ends_with(".msi") {
            InstallerFlavor::Msi
        } else if custom && (text.contains("squirrel") || text.contains("velopack")) {
            InstallerFlavor::Standard
        } else if text.contains("inno setup") || (!custom && name.contains("inno")) {
            InstallerFlavor::Inno
        } else if text.contains("nullsoft")
            || text.contains("nsis error")
            || (!custom && name.contains("nsis"))
        {
            InstallerFlavor::Nsis
        } else {
            InstallerFlavor::Standard
        };
        let mut args: Vec<String> = match flavor {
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
            InstallerFlavor::Msi => vec!["/qn", "/norestart"],
            InstallerFlavor::Standard => vec![],
        }
        .into_iter()
        .map(String::from)
        .collect();
        if flavor == InstallerFlavor::Msi {
            args.splice(..0, ["/i".to_string(), path.to_string_lossy().into_owned()]);
            if elevated {
                args.push("ALLUSERS=1".into());
            } else {
                args.extend(["ALLUSERS=2".into(), "MSIINSTALLPERUSER=1".into()]);
            }
        }
        Ok(Self {
            path: if flavor == InstallerFlavor::Msi {
                msiexec()?
            } else {
                path.into()
            },
            flavor,
            args,
            elevated,
        })
    }
}

pub(super) fn msiexec() -> Result<PathBuf> {
    #[cfg(windows)]
    return Ok(
        PathBuf::from(std::env::var_os("SystemRoot").context("未找到 Windows 目录")?)
            .join("System32/msiexec.exe"),
    );
    #[cfg(not(windows))]
    Ok("msiexec.exe".into())
}
pub trait InstallerLauncher: Send + Sync {
    fn uninstall_command(&self, app: &ManagedApp) -> Option<String> {
        crate::scanner::uninstall_command(app)
    }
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
        let mut command = std::process::Command::new(&plan.path);
        for arg in &plan.args {
            #[cfg(windows)]
            if plan.raw_directory(arg) {
                use std::os::windows::process::CommandExt;
                command.raw_arg(arg);
                continue;
            }
            command.arg(arg);
        }
        Ok(command.status()?.code().context("Installer terminated")? as u32)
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
        let mut record = crate::storage::RollbackRecord::pending(a, p, package)?;
        let plan = InstallerPlan::detect(
            package,
            &p.asset,
            a.mode,
            engine.store.settings()?.installer_mode,
        )?;
        emit(Event::Installing);
        let code = engine.launcher.launch(&plan)?;
        ensure!(
            code == 0 || (plan.flavor == InstallerFlavor::Msi && code == 3010),
            "Installer exited with code {code}"
        );
        emit(Event::VerifyingInstall);
        verify(a, p).await?;
        record.uninstall = engine.launcher.uninstall_command(a);
        record.publish(engine.store, package)?;
        Ok(format!("{:?} exited {code}, verified", plan.flavor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msi_execution_uses_system_installer_and_preserves_scope() -> Result<()> {
        use InstallerExecutionMode::{Interactive, Silent};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("example with spaces.msi");
        std::fs::write(&path, b"test")?;
        for mode in [InstallMode::UserInstaller, InstallMode::SystemInstaller] {
            let system = mode == InstallMode::SystemInstaller;
            for execution in [Interactive, Silent] {
                let plan = InstallerPlan::detect(&path, "example.msi", mode, execution)?;
                assert_eq!(plan.flavor, InstallerFlavor::Msi);
                assert_eq!(plan.path, msiexec()?);
                assert_eq!(plan.elevated, system);
                assert_eq!(plan.args[0], "/i");
                assert_eq!(plan.args[1], path.to_string_lossy());
                assert_eq!(plan.args.iter().any(|s| s == "/qn"), execution == Silent);
                assert_eq!(plan.args.iter().any(|s| s == "ALLUSERS=1"), system);
                assert_eq!(
                    plan.args.iter().any(|s| s == "MSIINSTALLPERUSER=1"),
                    !system
                );
            }
        }
        Ok(())
    }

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

#[cfg(test)]
#[test]
fn fresh_install_directory_arguments() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("installer.exe");
    let dir = tmp.path().join("My Apps");
    let build = |name, execution| {
        InstallerPlan::fresh(
            &path,
            name,
            InstallMode::UserInstaller,
            execution,
            Some(&dir),
        )
    };
    use InstallerExecutionMode::{Interactive, Silent};
    fs::write(&path, b"Nullsoft")?;
    assert_eq!(
        build("setup.exe", Silent)?.args,
        ["/S".to_owned(), format!("/D={}", dir.display())]
    );
    assert!(build("setup.exe", Interactive)?.args.is_empty());
    assert!(build("VelopackSetup.exe", Silent).is_err());
    #[cfg(windows)]
    {
        let plan = build("setup.exe", Silent)?;
        assert!(plan.raw_directory(plan.args.last().unwrap()));
        assert!(!plan.raw_directory("/S"));
    }
    fs::write(&path, b"Inno Setup")?;
    let args = build("setup.exe", Silent)?.args;
    assert_eq!(args.last(), Some(&format!("/DIR=\"{}\"", dir.display())));
    assert!(args.contains(&"/VERYSILENT".into()));
    let args = build("setup.msi", Silent)?.args;
    assert_eq!(
        args.last(),
        Some(&format!("INSTALLDIR=\"{}\"", dir.display()))
    );
    assert!(args.contains(&"/qn".into()));
    for marker in ["unknown", "Squirrel", "Velopack Nullsoft"] {
        fs::write(&path, marker)?;
        assert!(
            build("nsis-setup.exe", Silent)
                .unwrap_err()
                .to_string()
                .contains("不支持静默指定目录")
        );
    }
    Ok(())
}
