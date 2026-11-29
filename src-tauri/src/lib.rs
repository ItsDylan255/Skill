use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

fn attachments_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("attachments");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Copies a file the user picked into the app's attachment folder and returns the stored path.
#[tauri::command]
fn import_attachment(app: AppHandle, source: String) -> Result<String, String> {
    let source = PathBuf::from(source);
    let name = source
        .file_name()
        .ok_or("Ungültiger Dateiname")?
        .to_string_lossy()
        .to_string();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let target = attachments_dir(&app)?.join(format!("{stamp}_{name}"));
    fs::copy(&source, &target).map_err(|e| e.to_string())?;
    Ok(target.to_string_lossy().to_string())
}

/// Deletes a stored attachment. Only files inside the attachment folder may be removed.
#[tauri::command]
fn delete_attachment(app: AppHandle, path: String) -> Result<(), String> {
    let dir = attachments_dir(&app)?.canonicalize().map_err(|e| e.to_string())?;
    let target = match PathBuf::from(&path).canonicalize() {
        Ok(p) => p,
        Err(_) => return Ok(()), // already gone
    };
    if !target.starts_with(&dir) {
        return Err("Datei liegt außerhalb des Anhang-Ordners".into());
    }
    fs::remove_file(target).map_err(|e| e.to_string())
}

/// Opens a stored attachment with the system's default program.
#[tauri::command]
fn open_attachment(app: AppHandle, path: String) -> Result<(), String> {
    let dir = attachments_dir(&app)?.canonicalize().map_err(|e| e.to_string())?;
    let target = PathBuf::from(&path).canonicalize().map_err(|e| e.to_string())?;
    if !target.starts_with(&dir) {
        return Err("Datei liegt außerhalb des Anhang-Ordners".into());
    }
    tauri_plugin_opener::open_path(target, None::<&str>).map_err(|e| e.to_string())
}

/// Opens a folder the user linked as attachment in the file explorer.
#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    let target = PathBuf::from(&path);
    if !target.is_dir() {
        return Err("Ordner wurde nicht gefunden".into());
    }
    tauri_plugin_opener::open_path(target, None::<&str>).map_err(|e| e.to_string())
}

// ---------- Backups ----------
//
// Four fixed slots, each overwritten once it is older than its interval (like Slate):
// backups/backup-<slot>.db, written by `VACUUM INTO` from the app, so each file is a
// complete, consistent copy of the database.

const SLOTS: [&str; 4] = ["daily", "3days", "weekly", "monthly"];
const DB_FILE: &str = "hobby-manager.db";

fn backups_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("backups");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// The database file tauri-plugin-sql opens (it resolves paths against the config dir).
fn db_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join(DB_FILE))
}

fn slot_path(app: &AppHandle, slot: &str) -> Result<PathBuf, String> {
    if !SLOTS.contains(&slot) {
        return Err("Unbekanntes Backup".into());
    }
    Ok(backups_dir(app)?.join(format!("backup-{slot}.db")))
}

#[derive(serde::Serialize)]
struct BackupInfo {
    slot: String,
    /// last change in ms since 1970
    modified: u64,
    size: u64,
}

/// The slots that exist, with their age.
#[tauri::command]
fn backup_list(app: AppHandle) -> Result<Vec<BackupInfo>, String> {
    let mut out = Vec::new();
    for slot in SLOTS {
        let path = slot_path(&app, slot)?;
        if let Ok(meta) = fs::metadata(&path) {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            out.push(BackupInfo { slot: slot.to_string(), modified, size: meta.len() });
        }
    }
    Ok(out)
}

/// A fresh temporary path for `VACUUM INTO` (it refuses to overwrite a file).
#[tauri::command]
fn backup_prepare(app: AppHandle) -> Result<String, String> {
    let tmp = backups_dir(&app)?.join("backup-tmp.db");
    if tmp.exists() {
        fs::remove_file(&tmp).map_err(|e| e.to_string())?;
    }
    Ok(tmp.to_string_lossy().to_string())
}

/// Moves the temporary copy into a slot, replacing the old one.
#[tauri::command]
fn backup_commit(app: AppHandle, slot: String) -> Result<(), String> {
    let tmp = backups_dir(&app)?.join("backup-tmp.db");
    let target = slot_path(&app, &slot)?;
    if target.exists() {
        fs::remove_file(&target).map_err(|e| e.to_string())?;
    }
    fs::rename(&tmp, &target).map_err(|e| e.to_string())
}

/// Replaces the database with a slot. The app closes its connection first and reloads afterwards.
/// The current database is kept as backups/before-restore.db, so a restore can be undone by hand.
#[tauri::command]
fn backup_restore(app: AppHandle, slot: String) -> Result<(), String> {
    let source = slot_path(&app, &slot)?;
    if !source.exists() {
        return Err("Backup nicht gefunden".into());
    }
    let db = db_path(&app)?;
    if db.exists() {
        fs::copy(&db, backups_dir(&app)?.join("before-restore.db")).map_err(|e| e.to_string())?;
    }
    for ext in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{ext}", db.to_string_lossy()));
        if side.exists() {
            fs::remove_file(&side).map_err(|e| e.to_string())?;
        }
    }
    fs::copy(&source, &db).map_err(|e| e.to_string())?;
    Ok(())
}

/// Opens the backup folder in the file explorer.
#[tauri::command]
fn backup_open_folder(app: AppHandle) -> Result<(), String> {
    tauri_plugin_opener::open_path(backups_dir(&app)?, None::<&str>).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_sql::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            import_attachment,
            delete_attachment,
            open_attachment,
            open_folder,
            backup_list,
            backup_prepare,
            backup_commit,
            backup_restore,
            backup_open_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
