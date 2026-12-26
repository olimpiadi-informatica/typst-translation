use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Component;

use chrono::Utc;
use common::error::Error;
use common::task::TaskDb;
use sqlx::types::Json;
use sqlx::{Executor, Sqlite, query};
use zip::ZipArchive;

use crate::db_ops::language_db;
use crate::file_storage::save_file;

pub async fn get_task_by_id<'e, E>(executor: E, id: i64) -> Result<TaskDb, Error>
where
    E: Executor<'e, Database = Sqlite> + Clone,
{
    sqlx::query_as!(TaskDb, "SELECT * FROM tasks WHERE id = ?", id)
        .fetch_optional(executor.clone())
        .await?
        .ok_or(Error::NotFound)
}

struct ExtractedTask {
    name: String,
    files: Vec<(String, Vec<u8>)>,
}

fn extract_task_zip(zip_file: Vec<u8>) -> Result<ExtractedTask, Error> {
    let mut zip = ZipArchive::new(Cursor::new(zip_file))?;
    let mut task_name = None;
    let mut extracted_files = Vec::new();

    for f in 0..zip.len() {
        let mut entry = zip.by_index(f)?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        if name.as_os_str().is_empty() {
            continue;
        }

        if name.components().count() > 1 {
            let Some(Component::Normal(dir)) = name.components().next() else {
                return Err(Error::InvalidInput(format!(
                    "non-relative path in zipfile: {name:?}"
                )));
            };
            let dir = dir.to_string_lossy();
            if task_name.as_ref().is_some_and(|x: &String| x != &dir) {
                return Err(Error::InvalidInput(format!(
                    "multiple directories in zipfile: {task_name:?} and {name:?}"
                )));
            }
            task_name = Some(dir.to_string());
        }

        let mut data = vec![];
        entry.read_to_end(&mut data)?;
        let file_name = name.to_string_lossy().to_string();
        if file_name.to_ascii_lowercase().ends_with(".typ") {
            data = common::normalize_utf8_newlines(data);
        }
        extracted_files.push((file_name, data));
    }

    let Some(name) = task_name else {
        return Err(Error::InvalidInput("No task folder found".to_string()));
    };

    Ok(ExtractedTask {
        name,
        files: extracted_files,
    })
}

pub async fn import_task(
    db: &sqlx::Pool<Sqlite>,
    contest_id: i64,
    update: bool,
    zip_file: Vec<u8>,
) -> Result<(), Error> {
    let ExtractedTask {
        name: task_name,
        files: extracted_files,
    } = tokio::task::spawn_blocking(move || extract_task_zip(zip_file))
        .await
        .map_err(|e| Error::InternalServerError(e.to_string()))??;

    let mut files = HashMap::new();

    for (name, data) in extracted_files {
        let hash = save_file(&data).await?;
        files.insert(name, hash);
    }

    let mut tx = crate::begin_immediate(db).await?;

    let task = query!(
        "SELECT * FROM tasks WHERE name = ? AND contest_id = ?",
        task_name,
        contest_id
    )
    .fetch_optional(&mut *tx)
    .await?;

    let task_id = if let Some(task) = task {
        if !update {
            return Err(Error::InvalidInput(format!(
                "task {task_name} already present and update not given"
            )));
        } else {
            task.id
        }
    } else {
        let id = query!(
            r#"INSERT INTO tasks(contest_id, name) VALUES (?, ?) RETURNING id as "id!";"#,
            contest_id,
            task_name
        )
        .fetch_one(&mut *tx)
        .await?
        .id;

        for language in language_db::get_all(&mut *tx).await? {
            query!(
                "INSERT INTO translations(task_id, language_id) VALUES (?, ?)",
                id,
                language.id
            )
            .execute(&mut *tx)
            .await?;
        }

        id
    };

    let content_manifest = Json(files);

    let date = Utc::now().naive_utc();

    query!(
        r#"
        INSERT INTO statement_versions(task_id, content_manifest, created_at)
        VALUES (?, ?, ?)
        "#,
        task_id,
        content_manifest,
        date
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn make_zip(entries: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                if let Some(bytes) = data {
                    zip.start_file(*name, opts).unwrap();
                    zip.write_all(bytes).unwrap();
                } else {
                    zip.add_directory(*name, opts).unwrap();
                }
            }
            zip.finish().unwrap();
        }
        buf
    }

    #[test]
    fn extract_task_zip_skips_dirs_and_normalizes_typ() {
        let zip_bytes = make_zip(&[
            ("alpha/", None),
            ("alpha/statement/", None),
            ("alpha/statement/statement.typ", Some(b"line1\r\nline2\r")),
            ("alpha/fig.bin", Some(b"\x89PNG\r\n")),
        ]);
        let extracted = extract_task_zip(zip_bytes).unwrap();
        assert_eq!(extracted.name, "alpha");
        assert_eq!(extracted.files.len(), 2);
        assert_eq!(
            extracted.files[0],
            (
                "alpha/statement/statement.typ".to_string(),
                b"line1\nline2\n".to_vec()
            )
        );
        assert_eq!(
            extracted.files[1],
            ("alpha/fig.bin".to_string(), b"\x89PNG\r\n".to_vec())
        );
    }

    #[test]
    fn extract_task_zip_rejects_multiple_top_level_dirs() {
        let zip_bytes = make_zip(&[("alpha/a.typ", Some(b"a")), ("beta/b.typ", Some(b"b"))]);
        let err = extract_task_zip(zip_bytes).err().unwrap();
        assert!(matches!(err, Error::InvalidInput(_)));
    }
}
