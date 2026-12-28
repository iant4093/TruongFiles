//! Small durable user choices shared by all windows. Each edit is one SQLite
//! transaction, so a stale tab cannot replace another window's whole list.
use crate::{
    commands::AppState,
    db::Database,
    error::{blocking, AppError, ResultOf},
    vfs::{local, VfsUri},
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

#[derive(Serialize, Deserialize)]
pub struct Favorite {
    id: i64,
    label: String,
    uri: VfsUri,
}
#[derive(Serialize)]
pub struct Saved {
    id: i64,
    name: String,
    layout: String,
}
#[derive(Serialize)]
pub struct Library {
    favorites: Vec<Favorite>,
    workspaces: Vec<Saved>,
}

fn load(db: &Database) -> ResultOf<Library> {
    let mut query =
        db.0.prepare("SELECT id,label,uri_json FROM favorites ORDER BY sort_order,id")?;
    let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?;
    let mut favorites = vec![];
    for result in rows {
        let (id, label, json) = result?;
        if let Ok(uri) = serde_json::from_str::<VfsUri>(&json) {
            if uri.validate().is_ok() {
                favorites.push(Favorite { id, label, uri });
            }
        }
    }
    let mut query =
        db.0.prepare("SELECT id,name,layout FROM workspaces ORDER BY name COLLATE NOCASE")?;
    let workspaces = query
        .query_map([], |r| {
            Ok(Saved {
                id: r.get(0)?,
                name: r.get(1)?,
                layout: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Library {
        favorites,
        workspaces,
    })
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    Pin { uri: VfsUri, label: String },
    Unpin { id: i64 },
    Label { id: i64, label: String },
    Reorder { id: i64, before: Option<i64> },
    Save { name: String, layout: String },
    Forget { id: i64 },
}
fn validate(label: &str) -> ResultOf<&str> {
    let label = label.trim();
    if label.is_empty() || label.len() > 1024 || label.chars().any(char::is_control) {
        return Err(AppError::InvalidLocation(
            "Choose a short, non-empty name.".into(),
        ));
    }
    Ok(label)
}
fn edit(db: &mut Database, change: Change) -> ResultOf<()> {
    let tx = db.0.transaction()?;
    match change {
        Change::Pin { uri, label } => {
            uri.validate()?;
            let json = serde_json::to_string(&uri).map_err(|e| AppError::Io(e.to_string()))?;
            tx.execute("INSERT INTO favorites(label,uri_json,sort_order) VALUES(?1,?2,(SELECT coalesce(max(sort_order),0)+1 FROM favorites)) ON CONFLICT(uri_json) DO NOTHING",params![validate(&label)?,json])?;
        }
        Change::Unpin { id } => {
            tx.execute("DELETE FROM favorites WHERE id=?1", [id])?;
        }
        Change::Label { id, label } => {
            tx.execute(
                "UPDATE favorites SET label=?1 WHERE id=?2",
                params![validate(&label)?, id],
            )?;
        }
        Change::Reorder { id, before } => {
            let mut ids = tx
                .prepare("SELECT id FROM favorites WHERE id<>?1 ORDER BY sort_order,id")?
                .query_map([id], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let index = ids
                .iter()
                .position(|key| Some(*key) == before)
                .unwrap_or(ids.len());
            ids.insert(index, id);
            for (number, key) in ids.iter().enumerate() {
                tx.execute(
                    "UPDATE favorites SET sort_order=?1 WHERE id=?2",
                    params![number as i64, key],
                )?;
            }
        }
        Change::Save { name, layout } => {
            if layout.len() > 256 * 1024
                || !serde_json::from_str::<serde_json::Value>(&layout)
                    .is_ok_and(|v| v["version"] == 1)
            {
                return Err(AppError::InvalidSession("Invalid workspace.".into()));
            }
            let n = tx.execute(
                "INSERT OR IGNORE INTO workspaces(name,layout) VALUES(?1,?2)",
                params![validate(&name)?, layout],
            )?;
            if n == 0 {
                return Err(AppError::Conflict("That workspace name is taken.".into()));
            }
        }
        Change::Forget { id } => {
            tx.execute("DELETE FROM workspaces WHERE id=?1", [id])?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[tauri::command]
pub async fn library_load(state: State<'_, AppState>) -> ResultOf<Library> {
    let data = state.data_dir.join("data");
    blocking(move || load(&Database::open(&data)?)).await
}
#[tauri::command]
pub async fn library_edit(
    state: State<'_, AppState>,
    app: AppHandle,
    change: Change,
) -> ResultOf<()> {
    let data = state.data_dir.join("data");
    blocking(move || edit(&mut Database::open(&data)?, change)).await?;
    let _ = app.emit("library:changed", ());
    Ok(())
}

#[tauri::command]
pub async fn folder_children(
    uri: VfsUri,
    cloud: tauri::State<'_, crate::cloud::Cloud>,
) -> ResultOf<Vec<VfsUri>> {
    let provider = crate::vfs::rclone::RcloneProvider(cloud.inner().clone());
    blocking(move || {
        let mut children = Vec::new();
        if matches!(uri, VfsUri::Cloud { .. }) {
            provider.list(
                &uri,
                false,
                &tokio_util::sync::CancellationToken::new(),
                |page| {
                    children.extend(
                        page.into_iter()
                            .filter(|i| i.is_dir && !i.hidden)
                            .take(513 - children.len())
                            .map(|i| i.uri),
                    );
                    Ok(())
                },
            )?;
            return Ok(children);
        }
        for item in std::fs::read_dir(local::native(&uri)?)?.flatten() {
            if item.file_type().is_ok_and(|ft| ft.is_dir())
                && !item.file_name().to_string_lossy().starts_with('.')
            {
                if let Ok(child) = local::uri(&item.path()) {
                    children.push(child);
                }
            }
            if children.len() >= 513 {
                break;
            }
        }
        Ok(children)
    })
    .await
}
#[tauri::command]
pub async fn system_drag(window: WebviewWindow, sources: Vec<VfsUri>) -> ResultOf<()> {
    let paths = blocking(move || {
        if sources.is_empty() || sources.len() > 10000 {
            return Err(AppError::Unsupported(
                "Select up to 10,000 files per drag.".into(),
            ));
        }
        sources
            .iter()
            .map(local::native)
            .collect::<ResultOf<Vec<_>>>()
    })
    .await?;
    let ui = window.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    // The native drag loop, unlike path validation, must run on the main UI thread.
    window.run_on_main_thread(move || {
        let icon = drag::Image::Raw(include_bytes!("../icons/32x32.png").to_vec());
        let result = drag::start_drag(
            &ui,
            drag::DragItem::Files(paths),
            icon,
            |_, _| {},
            drag::Options::default(),
        );
        let _ = tx.send(result.map_err(|e| AppError::Io(e.to_string())));
    })?;
    rx.await
        .map_err(|_| AppError::Cancelled("Drag ended.".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_pin_order_and_unique_layouts() {
        let temp = tempfile::tempdir().unwrap();
        let mut db = Database::open(temp.path()).unwrap();
        for name in ["A", "B", "B"] {
            edit(
                &mut db,
                Change::Pin {
                    label: name.into(),
                    uri: VfsUri::Local {
                        path: format!("/{name}"),
                    },
                },
            )
            .unwrap();
        }
        let old = load(&db).unwrap();
        assert_eq!(old.favorites.len(), 2);
        edit(
            &mut db,
            Change::Reorder {
                id: old.favorites[1].id,
                before: Some(old.favorites[0].id),
            },
        )
        .unwrap();
        let save = || Change::Save {
            name: "Work".into(),
            layout: r#"{"version":1}"#.into(),
        };
        edit(&mut db, save()).unwrap();
        assert!(edit(&mut db, save()).is_err());
        let second = load(&Database::open(temp.path()).unwrap()).unwrap();
        assert_eq!(second.favorites[0].label, "B");
        assert_eq!(second.workspaces.len(), 1);
    }
}
