use common::error::Error;
use common::language::Language;
use sqlx::{Executor, Pool, Sqlite};

pub async fn insert<'e, E>(language: &mut Language, executor: E) -> Result<(), Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    let row = sqlx::query!(
        r###"
        INSERT INTO languages (
            code,
            user_id,
            public
        )
        VALUES (?, ?, ?)
        RETURNING id as "id!"
        "###,
        language.code,
        language.user_id,
        language.public,
    )
    .fetch_one(executor)
    .await?;
    language.id = row.id;
    Ok(())
}

pub async fn get_by_id<'e, E>(executor: E, id: i64) -> Result<Language, Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    let language = sqlx::query_as!(Language, "SELECT * FROM languages WHERE id = ?", id)
        .fetch_optional(executor)
        .await?
        .ok_or(Error::NotFound)?;
    Ok(language)
}

pub async fn get_all<'e, E>(executor: E) -> Result<Vec<Language>, Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    let languages = sqlx::query_as!(
        Language,
        r###"
        SELECT
            id,
            code,
            user_id,
            public
        FROM
            languages
        ORDER BY
            id DESC
        "###
    )
    .fetch_all(executor)
    .await?;
    Ok(languages)
}

pub async fn toggle_language_public_status(
    pool: &Pool<Sqlite>,
    language_id: i64,
    user_id: i64,
    new_status: bool,
) -> Result<(), Error> {
    use crate::db_ops::contestant_db;

    let mut tx = crate::begin_immediate(pool).await?;

    let language = get_by_id(&mut *tx, language_id).await?;
    if language.user_id != user_id {
        return Err(Error::Forbidden);
    }

    if new_status {
        let missing = sqlx::query!(
            r###"
            SELECT tk.name AS "task_name!"
            FROM user_contest_status ucs
            JOIN tasks tk ON tk.contest_id = ucs.contest_id
            LEFT JOIN translations t ON t.task_id = tk.id AND t.language_id = ?
            WHERE ucs.user_id = ?
              AND ucs.finalized_translations = TRUE
              AND t.content_hash IS NULL
            LIMIT 1
            "###,
            language_id,
            user_id
        )
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(row) = missing {
            return Err(Error::InvalidInput(format!(
                "Cannot make language public: missing translation for task {} in a finalized contest.",
                row.task_name
            )));
        }
    } else {
        let assigned_contestants =
            contestant_db::get_contestants_by_language_id(&mut *tx, language_id).await?;
        if assigned_contestants
            .into_iter()
            .any(|c| c.user_id != language.user_id)
        {
            return Err(Error::InvalidInput(
                "Cannot make language private while contestants are assigned to it.".to_string(),
            ));
        }
    }

    sqlx::query!(
        r###"
        UPDATE languages
        SET
            public = ?
        WHERE
            id = ?
        "###,
        new_status,
        language_id
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(())
}
