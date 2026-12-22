#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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
command!(verify_apps(d,ids:Vec<String>)->(){d.store.verify(&ids)});
command!(detect_installation(_d,path:PathBuf)->(PathBuf,InstallMode){Ok(scanner::selected(&path,None)?)});
command!(add_manual_app(d,binding:Binding)->String{d.save(None,binding).await});
command!(update_app_config(d,id:String,binding:Binding)->String{d.save(Some(id),binding).await});
command!(remove_managed_app(d,id:String)->bool{d.store.remove(&id)});
command!(ignore_app(d,path:String)->(){d.ignore(path)});
command!(unignore_app(d,path:String)->(){d.store.set_ignored(&path,false)});
command!(check_updates(d,id:Option<String>)->Response<Row>{d.check(id).await});
command!(start_update(d,app:AppHandle,target:Target)->Vec<Progress>{execute(d,app,vec![target]).await});
command!(start_batch_update(d,app:AppHandle,targets:Vec<Target>)->Vec<Progress>{execute(d,app,targets).await});
command!(get_settings(d)->Settings{d.store.settings()});
command!(save_settings(d,settings:Settings)->(){d.store.set_settings(&settings)});
command!(save_github_token(d,token:String)->(){
    let token=token.trim();
    ensure!(!token.is_empty() && token.bytes().all(|b|b.is_ascii_graphic()),"令牌格式无效");
    d.secrets.set_github_token(token)
});
command!(clear_github_token(d)->(){d.secrets.delete_github_token()});
command!(test_github_connection(d)->Quota{d.github()?.test_connection().await.map_err(anyhow::Error::msg)});
command!(get_download_cache_status(d)->CacheStatus{cache::status(&d.paths,&d.store)});
command!(save_download_cache_settings(d,dir:Option<String>,auto_clean:bool)->CacheStatus{cache::save(&d.paths,&d.store,dir,auto_clean)});
command!(clean_download_cache_now(d)->CleanResult{cache::clean(&d.paths,&d.store)});
command!(open_download_cache_dir(d,app:AppHandle)->(){
    let path=cache::open_dir(&d.paths,&d.store)?;
    app.opener().open_path(path.to_string_lossy().into_owned(),None::<&str>)?;
    Ok(())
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
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .data_directory(webview)
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_state,
            list_managed_apps,
            get_app_detail,
            scan_local_apps,
            verify_apps,
            detect_installation,
            add_manual_app,
            update_app_config,
            remove_managed_app,
            ignore_app,
            unignore_app,
            check_updates,
            start_update,
            start_batch_update,
            get_settings,
            save_settings,
            save_github_token,
            clear_github_token,
            test_github_connection,
            export_config_file,
            import_config_file,
            open_path_in_explorer,
            get_download_cache_status,
            save_download_cache_settings,
            clean_download_cache_now,
            open_download_cache_dir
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
}
