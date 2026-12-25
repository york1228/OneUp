use super::*;
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{Diagnostics::ToolHelp::*, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

fn owned(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    // All callers pass newly opened handles, transferred exactly once.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

pub(super) fn elevated(plan: &InstallerPlan) -> Result<u32> {
    let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<_>>();
    let file = wide(plan.path.as_os_str());
    let args = plan
        .args
        .iter()
        .map(|arg| {
            if !plan.raw_directory(arg) && arg.contains(char::is_whitespace) {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let args = wide(OsStr::new(&args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: file.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // Buffers outlive the synchronous call. Keep installer until process exit.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let child = owned(info.hProcess)?;
        let mut code = 0;
        if WaitForSingleObject(child.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(child.as_raw_handle(), &mut code) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(code)
    }
}

fn normalized(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_lowercase()
}

fn running(root: &Path) -> Result<Vec<u32>> {
    let root = normalized(&fs::canonicalize(root)?);
    let mut pids = vec![];
    let mut buf = vec![0u16; 32768];
    // All buffers are owned for the duration of the enumeration. Skip inaccessible
    // protected processes. An exclusive file operation may still fail and roll back.
    unsafe {
        let snapshot = owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while ok != 0 {
            let pid = entry.th32ProcessID;
            if let Ok(handle) = owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)) {
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len)
                    != 0
                {
                    let raw = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
                    let image = fs::canonicalize(&raw).unwrap_or(raw);
                    if Path::new(&normalized(&image)).starts_with(&root) {
                        ensure!(pid != std::process::id(), "Refusing to stop OneUp");
                        pids.push(pid);
                    }
                }
            }
            ok = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
        if GetLastError() != ERROR_NO_MORE_FILES {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(pids)
}
pub(super) fn check_idle(exe: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let hint = "程序正在使用中，请先关闭后重试";
    ensure!(running(exe)?.is_empty(), hint);
    File::options()
        .read(true)
        .share_mode(0)
        .open(exe)
        .context(hint)?;
    Ok(())
}
unsafe extern "system" fn close(hwnd: HWND, param: LPARAM) -> i32 {
    // EnumWindows calls synchronously with the borrowed list below.
    unsafe {
        let pids = &*(param as *const Vec<u32>);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pids.contains(&pid) {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
    1
}
pub(super) async fn stop(app: &ManagedApp, timeout: Duration, emit: &Progress<'_>) -> Result<bool> {
    let pids = running(&app.install_path)?;
    if pids.is_empty() {
        return Ok(false);
    }
    emit(Event::StoppingProcess { pids: pids.clone() });
    if unsafe { EnumWindows(Some(close), &pids as *const _ as isize) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let start = tokio::time::Instant::now();
    loop {
        let pids = running(&app.install_path)?;
        if pids.is_empty() {
            return Ok(true);
        }
        if start.elapsed() >= timeout {
            return Err(UpdateError::ProcessInUse {
                app: app.name.clone(),
                pids,
            }
            .into());
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}
