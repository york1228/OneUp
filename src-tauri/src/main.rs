#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
mod window_theme;

use anyhow::{Result, ensure};
use oneup_core::{
    InstallMode,
    desktop::{Binding, Bootstrap, Candidate, Desktop, Details, Progress, Response, Row, Target},
    scanner,
    source::Quota,
    storage::{AppPaths, Settings},
    updater::{
        self,
        cache::{self, CacheStatus, CleanResult},
        rollback::{self, RollbackResult},
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

type Ipc<T> = std::result::Result<T, String>;
type UpdateLock = tokio::sync::Mutex<()>;

#[tauri::command]
fn set_window_theme(
    window: tauri::WebviewWindow,
    theme: tauri::Theme,
    system: bool,
) -> tauri::Theme {
    #[cfg(target_os = "windows")]
    {
        window_theme::apply(&window, (!system).then_some(theme), theme)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, system);
        theme
    }
}

async fn execute(d: Desktop, app: AppHandle, targets: Vec<Target>) -> Result<Vec<Progress>> {
    let lock = app.state::<UpdateLock>();
    let _guard = lock
        .try_lock()
        .map_err(|_| anyhow::anyhow!("更新任务正在运行"))?;
    d.update(targets, |event| {
        let _ = app.emit("oneup://update-progress", event);
    })
    .await
}

// The core combines network futures with synchronous Windows, archive and SQLite
// operations. Keep both off the WebView thread and the async runtime workers.
async fn background<T: Send + 'static>(
    job: impl Future<Output = Result<T>> + Send + 'static,
) -> Ipc<T> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || handle.block_on(job))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

macro_rules! command {
    ($name:ident($state:ident $(,$arg:ident:$ty:ty)*) -> $out:ty $body:block) => {
        #[tauri::command]
        async fn $name(state:State<'_,Desktop>,$($arg:$ty),*)->Ipc<$out>{
            let $state=state.inner().clone();
            background(async move $body).await
        }
    };
}

command!(get_bootstrap_state(d)->Bootstrap{d.bootstrap().await});
command!(list_managed_apps(d)->Vec<Row>{d.list().await});
command!(get_app_detail(d,id:String)->Details{d.detail(&id).await});
command!(scan_local_apps(d)->Response<Candidate>{d.scan().await});
command!(set_public_web(d,repositories:Vec<String>,enabled:bool)->(){d.set_public_web(repositories,enabled)});
command!(verify_apps(d,ids:Vec<String>)->(){d.store.verify(&ids)});
command!(detect_installation(_d,path:PathBuf)->(PathBuf,InstallMode){Ok(scanner::selected(&path,None)?)});
command!(add_manual_app(d,binding:Binding)->String{d.save(None,binding).await});
command!(subscribe_release(d,url:String,notes:String)->String{d.subscribe(&url,notes)});
command!(mark_watch_seen(d,id:String)->(){d.store.mark_watch_seen(&id)});
command!(inspect_github_install(d,url:String)->oneup_core::github_install::GitHubInstallPreview{d.inspect_github_install(&url).await});
command!(install_from_github_release(d,app:AppHandle,request:oneup_core::github_install::InstallRequest)->oneup_core::github_install::InstallResult{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    d.install_from_github_release(request,&|event|{
        let _=app.emit("oneup://install-progress",event);
    }).await
});
command!(update_app_config(d,id:String,binding:Binding)->String{d.save(Some(id),binding).await});
command!(remove_managed_app(d,id:String)->bool{d.store.remove(&id)});
command!(ignore_app(d,path:String)->(){d.ignore(path)});
command!(unignore_app(d,path:String)->(){d.store.set_ignored(&path,false)});
command!(review_packages(d,ids:Vec<String>)->Response<Row>{d.review_packages(ids).await});
command!(check_updates(d,force:Option<bool>)->Response<Row>{d.check(None,force.unwrap_or_default()).await});
command!(check_app_update(d,id:String,force:Option<bool>)->Response<Row>{d.check(Some(id),force.unwrap_or_default()).await});
command!(get_app_icon(d,id:String)->Option<String>{Ok(oneup_core::icons::get(&d,&d.get(&id)?).await)});
command!(check_self_update(d)->updater::self_update::SelfUpdate{d.check_self_update().await});
command!(install_self_update(d,app:AppHandle,version:String)->(){
 let lock=app.state::<UpdateLock>();
 let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
 let installer=d.self_installer(&version).await?;
 let mut command=std::process::Command::new(installer);
 #[cfg(windows)] {
 use std::os::windows::process::CommandExt;
 command.creation_flags(0x00000008 | 0x00000200);
 }
 use std::process::Stdio;
 command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
 app.exit(0);
 Ok(())
});
command!(start_update(d,app:AppHandle,target:Target)->Vec<Progress>{execute(d,app,vec![target]).await});
command!(start_batch_update(d,app:AppHandle,targets:Vec<Target>)->Vec<Progress>{execute(d,app,targets).await});
command!(start_rollback(d,app:AppHandle,id:String,generation:String,confirmation:Option<String>)->RollbackResult{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    let target = d.get(&id)?;
    let client = if matches!(target.mode, InstallMode::SystemInstaller | InstallMode::UserInstaller)
        && confirmation.is_none() { Some(d.github()?) } else { None };
    updater::Engine::new(&d.paths,&d.store,&updater::NativeLauncher)?
        .rollback(&target,&generation,confirmation.as_deref(),client.as_ref(),&|event| {
            let _=app.emit("oneup://rollback-progress",Progress{id:id.clone(),event});
        }).await
});
command!(rollback_usage(d)->rollback::Usage{rollback::usage(&d.store)});
command!(clear_rollback_backups(d)->(){
    rollback::cleanup(&d.paths,&d.store,true)
});
command!(get_settings(d)->Settings{d.store.settings()});
command!(save_settings(d,settings:Settings)->(){d.store.set_settings(&settings)});
command!(save_github_token(d,token:String)->(){d.save_pat_token(&token)});
command!(clear_github_token(d)->(){d.clear_github_auth()});
command!(github_oauth_available(_d)->bool{Ok(oneup_core::oauth::client_id().is_some())});
command!(start_github_device_flow(d)->oneup_core::oauth::DeviceCode{d.start_github_device_flow().await});
command!(poll_github_device_flow(d,device_code:String,interval:u64)->oneup_core::oauth::PollResult{d.poll_github_device_flow(&device_code,interval).await});
command!(test_github_connection(d)->Quota{d.github()?.test_connection().await.map_err(anyhow::Error::msg)});
command!(github_quota(d)->Quota{Ok(d.github()?.quota())});
command!(get_download_cache_status(d)->CacheStatus{cache::status(&d.paths,&d.store)});
command!(save_download_cache_settings(d,dir:Option<String>,auto_clean:bool)->CacheStatus{cache::save(&d.paths,&d.store,dir,auto_clean)});
command!(clean_download_cache_now(d)->CleanResult{cache::clean(&d.paths,&d.store)});
command!(open_download_cache_dir(d,app:AppHandle)->(){
    let path=cache::open_dir(&d.paths,&d.store)?;
    app.opener().open_path(path.to_string_lossy().into_owned(),None::<&str>)?;
    Ok(())
});
command!(inspect_npm_package(d,input:String)->oneup_core::npm::NpmInspectPreview{d.inspect_npm(&input).await});
command!(add_npm_package(d,app:AppHandle,input:String,manager:Option<String>,watch_only:bool)->String{
    d.add_npm_package(&input,manager,watch_only,&|line|{
        let _=app.emit("oneup://npm-log",oneup_core::npm::NpmLogEvent{id:"__add__".into(),line});
    }).await
});
command!(upgrade_npm_cli(d,app:AppHandle,id:String,target_version:String)->oneup_core::npm::NpmUpgradeResult{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    let log_id=id.clone();
    d.upgrade_npm(&id,&target_version,&|line|{
        let _=app.emit("oneup://npm-log",oneup_core::npm::NpmLogEvent{id:log_id.clone(),line});
    }).await
});
command!(rollback_npm_cli(d,app:AppHandle,id:String,generation:String)->String{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    let log_id=id.clone();
    d.rollback_npm(&id,&generation,&|line|{
        let _=app.emit("oneup://npm-log",oneup_core::npm::NpmLogEvent{id:log_id.clone(),line});
    }).await
});
command!(cli_env_status(_d)->Vec<oneup_core::npm::CliEnvItem>{Ok(oneup_core::npm::env_status().await)});
command!(list_skill_presets(d)->Vec<oneup_core::skills::SkillPresetDir>{Ok(oneup_core::skills::preset_dirs(&d.store.settings()?))});
command!(scan_skills(d)->oneup_core::skills::SkillScanResult{oneup_core::skills::scan_and_persist(&d.store)});
command!(list_skills(d)->Vec<oneup_core::skills::SkillView>{oneup_core::skills::list_views(&d.store)});
command!(check_skills(d)->Vec<oneup_core::skills::SkillView>{
    let client=d.github()?;
    oneup_core::skills::check_all(&d.store,&client).await
});
command!(check_skill(d,id:String)->oneup_core::skills::SkillCheckRecord{
    let client=d.github()?;
    oneup_core::skills::check_skill(&d.store,&client,&id).await
});
command!(update_skill(d,app:AppHandle,id:String,force_with_backup:bool)->oneup_core::skills::SkillUpdateResult{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    oneup_core::skills::update_skill(&d.paths,&d.store,&id,force_with_backup).await
});
command!(update_all_safe_skills(d,app:AppHandle)->Vec<oneup_core::skills::SkillUpdateResult>{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    oneup_core::skills::update_all_safe(&d.paths,&d.store).await
});
command!(skip_skill_update(d,id:String,remote_ref:String)->oneup_core::skills::SkillView{
    oneup_core::skills::skip_update(&d.store,&id,&remote_ref)
});
command!(bind_skill_github(d,id:String,url:String)->oneup_core::skills::SkillView{
    oneup_core::skills::bind_github_source(&d.store,&id,&url)
});
command!(rollback_skill(d,app:AppHandle,id:String,generation:String)->oneup_core::skills::SkillView{
    let lock=app.state::<UpdateLock>();
    let _guard=lock.try_lock().map_err(|_|anyhow::anyhow!("更新任务正在运行"))?;
    oneup_core::skills::rollback_skill(&d.store,&id,&generation)
});
command!(export_config_file(d,path:PathBuf)->(){
    json_file(&path)?;
    fs::write(path,d.store.export()?)?;
    Ok(())
});
command!(import_config_file(d,path:PathBuf)->(){
    json_file(&path)?;
    ensure!(fs::metadata(&path)?.len()<16*1024*1024,"配置文件过大");
    d.store.import(&fs::read_to_string(path)?)
});
command!(open_path_in_explorer(d,app:AppHandle,location:String,id:Option<String>)->(){
    let dir=match location.as_str(){
        "logs"=>d.paths.logs,
        "data"=>d.paths.database.parent().unwrap().to_path_buf(),
        "install"=>d.get(&id.unwrap_or_default())?.install_path,
        "skill"=>oneup_core::skills::strip_verbatim_prefix(
            &d.store
                .skill(&id.unwrap_or_default())?
                .ok_or_else(|| anyhow::anyhow!("找不到该技能，请重新扫描"))?
                .canonical_path,
        ),
        "rollback"=>rollback::installer_dir(&d.store,&id.unwrap_or_default())?,
        _=>anyhow::bail!("目录无效"),
    };
    ensure!(dir.is_absolute() && dir.is_dir(),"目录不存在");
    app.opener().open_path(dir.to_string_lossy().into_owned(),None::<&str>)?;
    Ok(())
});
fn json_file(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            && !path.is_symlink(),
        "请选择本地 JSON 文件"
    );
    Ok(())
}

// Tao's set_window_icon sends ICON_SMALL only. Windows uses ICON_BIG for
// the taskbar and Alt+Tab. Tauri's winres embeds the ICO as group 32512.
#[cfg(windows)]
fn set_taskbar_icon(window: &tauri::WebviewWindow) -> Result<()> {
    use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};
    let hwnd = window.hwnd()?.0;
    // LR_SHARED keeps this resource alive for the window's entire lifetime.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        ensure!(!module.is_null(), "Missing executable module");
        let icon = LoadImageW(
            module,
            IDI_APPLICATION,
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        );
        ensure!(!icon.is_null(), "Missing taskbar icon resource");
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .manage(UpdateLock::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.state::<UpdateLock>().try_lock().is_err()
            {
                // Do not exit midway through a backup, install or rollback.
                api.prevent_close();
                let _ = window.emit("oneup://busy", ());
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            #[cfg(windows)]
            let secrets = Arc::new(oneup_core::storage::WindowsSecrets);
            #[cfg(not(windows))]
            let secrets = Arc::new(oneup_core::storage::MemorySecrets::default());
            let paths = AppPaths::standard()?;
            let d = Desktop::new(paths, secrets)?;
            let paths = d.paths.clone();
            let webview = paths.webview.clone();
            let store = d.store.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(e) = updater::sweep(&paths, &store) {
                    eprintln!("Startup cleanup deferred: {e}");
                }
            });
            app.manage(d);
            let builder =
                tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                    .data_directory(webview);
            #[cfg(target_os = "windows")]
            let builder = builder.visible(false).on_page_load(|window, payload| {
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                    window_theme::show_on_startup(window);
                }
            });
            let window = builder.build()?;
            if let Some(icon) = app.default_window_icon() {
                window.set_icon(icon.clone())?;
            }
            #[cfg(windows)]
            if let Err(error) = set_taskbar_icon(&window) {
                eprintln!("Taskbar icon unavailable: {error}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_window_theme,
            get_bootstrap_state,
            list_managed_apps,
            get_app_detail,
            scan_local_apps,
            set_public_web,
            verify_apps,
            detect_installation,
            add_manual_app,
            subscribe_release,
            mark_watch_seen,
            inspect_github_install,
            install_from_github_release,
            update_app_config,
            remove_managed_app,
            ignore_app,
            unignore_app,
            review_packages,
            check_updates,
            check_app_update,
            get_app_icon,
            check_self_update,
            install_self_update,
            start_update,
            start_batch_update,
            start_rollback,
            rollback_usage,
            clear_rollback_backups,
            get_settings,
            save_settings,
            save_github_token,
            clear_github_token,
            github_oauth_available,
            start_github_device_flow,
            poll_github_device_flow,
            test_github_connection,
            github_quota,
            export_config_file,
            import_config_file,
            open_path_in_explorer,
            get_download_cache_status,
            save_download_cache_settings,
            clean_download_cache_now,
            open_download_cache_dir,
            inspect_npm_package,
            add_npm_package,
            upgrade_npm_cli,
            rollback_npm_cli,
            cli_env_status,
            list_skill_presets,
            scan_skills,
            list_skills,
            check_skills,
            check_skill,
            update_skill,
            update_all_safe_skills,
            skip_skill_update,
            bind_skill_github,
            rollback_skill
        ])
        .run(tauri::generate_context!())
        .expect("OneUp startup failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfer_only_json() {
        let path = std::env::temp_dir();
        assert!(json_file(&path.join("oneup.JSON")).is_ok());
        assert!(json_file(&path.join("oneup.exe")).is_err());
        assert!(json_file(Path::new("relative.json")).is_err());
    }

    #[tokio::test]
    async fn background_executes_off_calling_thread_and_formats_errors() {
        let ok = background(async { Ok::<_, anyhow::Error>(42usize) }).await;
        assert_eq!(ok.unwrap(), 42);
        let err = background(async { anyhow::bail!("boom") as Result<()> }).await;
        assert_eq!(err.unwrap_err(), "boom");
    }
}
