use common::error::Error;
use common::language::Language;
use common::translation::Translation;
use common::user_contest_status::UserContestStatus;
use sqlx::{Executor, Sqlite, SqlitePool, query, query_as};

pub async fn get_translations_by_task_id<'e, E>(
    executor: E,
    task_id: i64,
) -> Result<Vec<Translation>, Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    let translations = sqlx::query_as!(
        Translation,
        r#"
        SELECT
            id,
            task_id,
            language_id,
            content_hash,
            last_updated_at,
            session_token
        FROM translations
        WHERE task_id = ?
        "#,
        task_id
    )
    .fetch_all(executor)
    .await?;

    Ok(translations)
}

pub async fn finalize_translation(
    pool: &SqlitePool,
    user_id: i64,
    contest_id: i64,
) -> Result<(), Error> {
    let mut tx = pool.begin().await?;

    let undecided_contestant = query!(
        r#"
        SELECT id
        FROM contestants
        WHERE user_id = ? AND language_decided = FALSE
        LIMIT 1
        "#,
        user_id
    )
    .fetch_optional(&mut *tx)
    .await?;

    if undecided_contestant.is_some() {
        return Err(Error::InvalidInput(
            "Cannot finalize contest while some contestants have not chosen a language."
                .to_string(),
        ));
    }

    let result = query!(
        r#"
        UPDATE user_contest_status
        SET finalized_translations = TRUE, finalized_at = CURRENT_TIMESTAMP
        WHERE contest_id = ? AND user_id = ?
        "#,
        contest_id,
        user_id
    )
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        return Err(Error::NotFound);
    }

    tx.commit().await?;
    Ok(())
}

pub async fn ensure_can_edit_translation(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    user_id: i64,
    task_id: i64,
    language_id: i64,
) -> Result<(), Error> {
    let user_contest_status = query_as!(
        UserContestStatus,
        r#"
            SELECT user_contest_status.id, user_contest_status.user_id, user_contest_status.contest_id, finalized_translations, finalized_at
            FROM user_contest_status
            JOIN tasks ON user_contest_status.contest_id = tasks.contest_id
            WHERE tasks.id = ? AND user_contest_status.user_id = ?
        "#,
        task_id,
        user_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;

    if user_contest_status.finalized_translations {
        return Err(Error::InvalidInput(
            "Cannot modify a finalized translation.".to_string(),
        ));
    }

    let language = query_as!(
        Language,
        "SELECT * FROM languages WHERE languages.id = ?",
        language_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;

    if language.user_id != user_id {
        return Err(Error::Forbidden);
    }

    Ok(())
}

pub async fn set_translation_session_token(
    pool: &SqlitePool,
    user_id: i64,
    task_id: i64,
    language_id: i64,
    session_token: String,
) -> Result<(), Error> {
    let mut tx = pool.begin().await?;

    ensure_can_edit_translation(&mut tx, user_id, task_id, language_id).await?;

    let result = query!(
        "UPDATE translations SET session_token = ? WHERE task_id = ? AND language_id = ?",
        session_token,
        task_id,
        language_id
    )
    .execute(&mut *tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(Error::NotFound);
    }

    tx.commit().await?;
    Ok(())
}
