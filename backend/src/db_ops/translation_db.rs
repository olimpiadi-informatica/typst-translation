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

pub async fn is_contest_finalized<'e, E>(
    executor: E,
    user_id: i64,
    contest_id: i64,
) -> Result<bool, Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    let status = query!(
        "SELECT finalized_translations FROM user_contest_status WHERE contest_id = ? AND user_id = ?",
        contest_id,
        user_id
    )
    .fetch_optional(executor)
    .await?
    .ok_or(Error::NotFound)?;

    Ok(status.finalized_translations)
}

pub async fn finalize_translation(
    pool: &SqlitePool,
    user_id: i64,
    contest_id: i64,
) -> Result<(), Error> {
    let mut tx = crate::begin_immediate(pool).await?;

    if is_contest_finalized(&mut *tx, user_id, contest_id).await? {
        return Err(Error::InvalidInput(
            "Contest is already finalized.".to_string(),
        ));
    }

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

    let missing_translations = query!(
        r#"
        SELECT t.name AS task_name, l.code AS "lang_code!"
        FROM tasks t
        JOIN languages l ON l.user_id = ?
        LEFT JOIN translations tr ON tr.task_id = t.id AND tr.language_id = l.id
        WHERE t.contest_id = ?
          AND (
              l.public = TRUE
              OR EXISTS (
                  SELECT 1
                  FROM contestants c
                  WHERE c.user_id = ?
                    AND c.language_decided = TRUE
                    AND c.language_id = l.id
              )
          )
          AND tr.content_hash IS NULL
        ORDER BY t.id, l.id
        "#,
        user_id,
        contest_id,
        user_id
    )
    .fetch_all(&mut *tx)
    .await?;

    if !missing_translations.is_empty() {
        let missing = missing_translations
            .into_iter()
            .map(|m| format!("Task '{}' in '{}'", m.task_name, m.lang_code))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::InvalidInput(format!(
            "Cannot finalize contest: missing translations for {missing}."
        )));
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

    clear_session_tokens_for_user_contest(&mut tx, user_id, contest_id).await?;

    tx.commit().await?;
    Ok(())
}

pub async fn clear_session_tokens_for_user_contest(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    user_id: i64,
    contest_id: i64,
) -> Result<(), Error> {
    query!(
        r#"
        UPDATE translations
        SET session_token = NULL
        WHERE task_id IN (SELECT id FROM tasks WHERE contest_id = ?)
          AND language_id IN (SELECT id FROM languages WHERE user_id = ?)
        "#,
        contest_id,
        user_id
    )
    .execute(&mut **tx)
    .await?;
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
    let mut tx = crate::begin_immediate(pool).await?;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ops::{contestant_db, language_db};

    async fn setup_pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn finalization_and_post_finalization_invariants() {
        let pool = setup_pool().await;

        let alice_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (username, password, login_epoch) VALUES ('alice', 'pw', 0) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let bob_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (username, password, login_epoch) VALUES ('bob', 'pw', 0) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let day1_id: i64 =
            sqlx::query_scalar("INSERT INTO contests (name) VALUES ('Day 1') RETURNING id")
                .fetch_one(&pool)
                .await
                .unwrap();
        let day2_id: i64 =
            sqlx::query_scalar("INSERT INTO contests (name) VALUES ('Day 2') RETURNING id")
                .fetch_one(&pool)
                .await
                .unwrap();
        for cid in [day1_id, day2_id] {
            sqlx::query(
                "INSERT INTO user_contest_status (user_id, contest_id) VALUES (?, ?), (?, ?)",
            )
            .bind(alice_id)
            .bind(cid)
            .bind(bob_id)
            .bind(cid)
            .execute(&pool)
            .await
            .unwrap();
        }

        let task_id: i64 = sqlx::query_scalar(
            "INSERT INTO tasks (contest_id, name) VALUES (?, 'alpha') RETURNING id",
        )
        .bind(day1_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let lang_it_id: i64 = sqlx::query_scalar(
            "INSERT INTO languages (code, user_id, public) VALUES ('IT', ?, FALSE) RETURNING id",
        )
        .bind(alice_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let lang_extra_id: i64 = sqlx::query_scalar(
            "INSERT INTO languages (code, user_id, public) VALUES ('DE', ?, FALSE) RETURNING id",
        )
        .bind(alice_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        for lid in [lang_it_id, lang_extra_id] {
            sqlx::query("INSERT INTO translations (task_id, language_id) VALUES (?, ?)")
                .bind(task_id)
                .bind(lid)
                .execute(&pool)
                .await
                .unwrap();
        }

        let contestant_id: i64 = sqlx::query_scalar(
            "INSERT INTO contestants (code, name, online_bit, user_id) VALUES ('ITA-1', 'Alice One', FALSE, ?) RETURNING id",
        )
        .bind(alice_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        contestant_db::assign_language_to_contestant(
            &pool,
            contestant_id,
            Some(lang_it_id),
            alice_id,
        )
        .await
        .unwrap();

        // Missing translation for assigned language IT blocks finalization.
        let err = finalize_translation(&pool, alice_id, day1_id)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)));

        // Set session token and fill translation content_hash for IT (leaving DE untranslated).
        set_translation_session_token(&pool, alice_id, task_id, lang_it_id, "tok-1".to_string())
            .await
            .unwrap();
        sqlx::query(
            "UPDATE translations SET content_hash = 'abc' WHERE task_id = ? AND language_id = ?",
        )
        .bind(task_id)
        .bind(lang_it_id)
        .execute(&pool)
        .await
        .unwrap();

        // Finalization succeeds and clears session_token.
        finalize_translation(&pool, alice_id, day1_id)
            .await
            .unwrap();
        let token: Option<String> = sqlx::query_scalar(
            "SELECT session_token FROM translations WHERE task_id = ? AND language_id = ?",
        )
        .bind(task_id)
        .bind(lang_it_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(token, None);

        // Re-finalizing is rejected.
        let err = finalize_translation(&pool, alice_id, day1_id)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)));

        // Assigning contestant language is rejected once ANY contest is finalized (even with Day 2 unfinalized).
        let err =
            contestant_db::assign_language_to_contestant(&pool, contestant_id, None, alice_id)
                .await
                .unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)));

        // Non-owner cannot toggle language public status.
        let err = language_db::toggle_language_public_status(&pool, lang_extra_id, bob_id, true)
            .await
            .unwrap_err();
        assert_eq!(err, Error::Forbidden);

        // Making DE public is rejected because Day 1 is finalized and DE has no translation for alpha.
        let err = language_db::toggle_language_public_status(&pool, lang_extra_id, alice_id, true)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)));
    }
}
