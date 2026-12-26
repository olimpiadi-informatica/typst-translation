use axum::Json;
use axum::extract::{Path, State};
use common::error::Error;
use common::task::Task;
use common::translation::{ImportTaskPayload, Translation, UpdateTranslationRequest};

use crate::AppState;
use crate::auth::{AuthAdmin, AuthAny, AuthUser};
use crate::db_ops::{task_db, translation_db};
use crate::file_storage::save_file;

pub async fn get_task_by_id(
    Path(task_id): Path<i64>,
    _: AuthAny,
    State(app_state): State<AppState>,
) -> Result<Json<Task>, Error> {
    let task = task_db::get_task_by_id(app_state.db(), task_id).await?;
    Ok(Json(Task {
        id: task.id,
        contest_id: task.contest_id,
        name: task.name,
        translations: translation_db::get_translations_by_task_id(app_state.db(), task_id).await?,
    }))
}

pub async fn update_translation(
    State(app_state): State<AppState>,
    user: AuthUser,
    Json(req): Json<UpdateTranslationRequest>,
) -> Result<Json<()>, Error> {
    let mut tx = app_state.begin_immediate().await?;
    translation_db::ensure_can_edit_translation(&mut tx, user.id, req.task_id, req.language_id)
        .await?;

    let translation = sqlx::query_as!(
        Translation,
        "SELECT * FROM translations WHERE task_id = ? AND language_id = ?",
        req.task_id,
        req.language_id
    )
    .fetch_one(&mut *tx)
    .await?;

    if translation.session_token != Some(req.session_token) {
        return Err(Error::InvalidInput(
            "Tried to update a translation without holding the lock".to_string(),
        ));
    }

    let content = common::normalize_utf8_newlines(req.content);
    let content_hash = save_file(&content).await?;

    sqlx::query!(
        "UPDATE translations SET content_hash = ? WHERE id = ?",
        content_hash,
        translation.id
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(Json(()))
}

pub async fn import_task(
    State(app_state): State<AppState>,
    _admin: AuthAdmin,
    Json(req): Json<ImportTaskPayload>,
) -> Result<Json<()>, Error> {
    let pool = app_state.db();
    task_db::import_task(pool, req.contest_id, req.update, req.zip_file).await?;
    Ok(Json(()))
}
