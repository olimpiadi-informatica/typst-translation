use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use common::error::Error;
use common::gemini::{GeminiModel, GeminiRequest};
use dashmap::DashSet;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::AppState;
use crate::auth::AuthUser;
use crate::db_ops::task_db::get_task_by_id;
use crate::db_ops::user_db::get_by_id;
use crate::db_ops::{statement_version_db, translation_db};
use crate::file_storage::path_of_file;

#[derive(Debug, Serialize, Deserialize)]
struct IOTextPart {
    text: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct IOParts {
    #[serde(default)]
    parts: Vec<IOTextPart>,
    role: Option<String>,
}

#[derive(Debug, Serialize)]
struct ThinkingConfig {
    #[serde(rename = "thinkingLevel")]
    thinking_level: &'static str,
}

#[derive(Debug, Serialize)]
struct GenerationConfig {
    #[serde(rename = "maxOutputTokens")]
    max_output_tokens: i64,
    #[serde(rename = "thinkingConfig")]
    thinking_config: ThinkingConfig,
}

#[derive(Debug, Serialize)]
struct Query {
    system_instruction: IOParts,
    contents: IOParts,
    generation_config: GenerationConfig,
}

#[derive(Debug, Deserialize)]
struct ResponsePart {
    text: Option<String>,
    #[serde(default)]
    thought: bool,
}

#[derive(Debug, Deserialize)]
struct ResponseContent {
    #[serde(default)]
    parts: Vec<ResponsePart>,
}

#[derive(Deserialize, Debug)]
struct UsageMetadata {
    #[serde(rename = "promptTokenCount")]
    prompt_token_count: i64,
    #[serde(rename = "totalTokenCount")]
    total_token_count: i64,
    #[allow(unused)]
    #[serde(flatten)]
    other_fields: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct Candidate {
    content: Option<ResponseContent>,
    #[serde(flatten)]
    other_fields: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default)]
    candidates: Vec<Candidate>,
    #[serde(rename = "usageMetadata")]
    usage_metadata: UsageMetadata,
    #[serde(flatten)]
    other_fields: HashMap<String, serde_json::Value>,
}

struct InFlightGuard {
    set: Arc<DashSet<i64>>,
    user_id: i64,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.set.remove(&self.user_id);
    }
}

const MAX_PROMPT_BYTES: usize = 32 * 1024;

fn extract_response_text(response: &Response) -> String {
    let raw: String = response
        .candidates
        .first()
        .and_then(|c| c.content.as_ref())
        .map(|c| {
            c.parts
                .iter()
                .filter(|p| !p.thought)
                .filter_map(|p| p.text.as_deref())
                .collect()
        })
        .unwrap_or_default();
    common::normalize_newlines(&raw)
}

fn compute_budget_cost(usage: &UsageMetadata, model: &GeminiModel) -> i64 {
    let prompt_tokens = usage.prompt_token_count.max(0);
    let output_tokens = usage.total_token_count.saturating_sub(prompt_tokens).max(0);
    prompt_tokens
        .saturating_mul(model.token_input_cost())
        .saturating_add(output_tokens.saturating_mul(model.token_output_cost()))
}

pub async fn get_ai_translation(
    State(app_state): State<AppState>,
    user: AuthUser,
    Json(params): Json<GeminiRequest>,
) -> Result<Json<String>, Error> {
    if params.prompt.len() > MAX_PROMPT_BYTES {
        return Err(Error::InvalidInput(
            "Prompt exceeds maximum length (32 KiB).".to_string(),
        ));
    }
    if !app_state.gemini_in_flight.insert(user.id) {
        return Err(Error::InvalidInput(
            "A translation request is already in progress.".to_string(),
        ));
    }
    let in_flight = InFlightGuard {
        set: app_state.gemini_in_flight.clone(),
        user_id: user.id,
    };

    let task = get_task_by_id(app_state.db(), params.task_id).await?;

    if translation_db::is_contest_finalized(app_state.db(), user.id, task.contest_id).await? {
        return Err(Error::InvalidInput(
            "Cannot use AI translation for a finalized contest.".to_string(),
        ));
    }

    let current_user = get_by_id(app_state.db(), user.id)
        .await?
        .ok_or(Error::NotFound)?;
    if current_user.automatic_translation_budget <= 0 {
        return Err(Error::TranslationBudgetExhausted);
    }

    let statement = statement_version_db::get_latest_statement_version_by_task_id(
        app_state.db(),
        params.task_id,
    )
    .await?;

    let statement_path = format!("{}/statement/statement.typ", task.name);
    let statement_hash = statement
        .content_manifest
        .0
        .get(&statement_path)
        .ok_or_else(|| Error::InternalServerError("statement file not found".to_string()))?;

    let statement = tokio::fs::read_to_string(path_of_file(statement_hash)?).await?;

    let user_id = user.id;
    let handle = tokio::spawn(async move {
        let _in_flight = in_flight;
        let result: Result<String, Error> = async {
            let req = Query {
                system_instruction: IOParts {
                    parts: vec![IOTextPart {
                        text: params.prompt,
                    }],
                    role: None,
                },
                generation_config: GenerationConfig {
                    max_output_tokens: 65_536,
                    thinking_config: ThinkingConfig {
                        thinking_level: params.model.thinking_level(),
                    },
                },
                contents: IOParts {
                    parts: vec![IOTextPart { text: statement }],
                    role: None,
                },
            };

            let request = app_state
                .reqwest
                .post(format!(
                    "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
                    params.model.api_name()
                ))
                .header("x-goog-api-key", &app_state.config.gemini_api_key)
                .json(&req);

            info!(user_id, "sending translation request");

            let response = request.send().await?;
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                let snippet: String = body.chars().take(1024).collect();
                warn!(user_id, %status, body = %snippet, "Gemini API returned error status");
                return Err(Error::InternalServerError(format!(
                    "Gemini API returned HTTP {status}"
                )));
            }
            let response: Response = response.json().await?;

            let text = extract_response_text(&response);

            info!(
                user_id,
                response_other_fields = ?response.other_fields,
                candidate_other_fields = ?response.candidates.first().map(|c| &c.other_fields),
                usage = ?response.usage_metadata,
                response_len = text.len()
            );

            let budget_cost = compute_budget_cost(&response.usage_metadata, &params.model);
            let dollar_cost = budget_cost as f64 / 1e9;

            info!(user_id, budget_cost, dollar_cost);

            let mut tx = app_state.begin_immediate().await?;

            let user = get_by_id(&mut *tx, user_id).await?.ok_or(Error::NotFound)?;

            let new_budget = user
                .automatic_translation_budget
                .saturating_sub(budget_cost)
                .max(0);
            let new_usage = user.tokens_used.saturating_add(budget_cost);

            sqlx::query!(
                "UPDATE users SET automatic_translation_budget = ?, tokens_used = ? WHERE id = ?",
                new_budget,
                new_usage,
                user.id
            )
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;

            if text.is_empty() {
                return Err(Error::InternalServerError(
                    "Gemini returned an empty response".to_string(),
                ));
            }

            Ok(text)
        }
        .await;

        if let Err(ref err) = result {
            warn!(user_id, error = ?err, "Gemini translation task failed");
        }

        result
    });

    let text = handle
        .await
        .map_err(|e| Error::InternalServerError(format!("Translation task failed: {e}")))??;

    Ok(Json(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_response(parts: Vec<ResponsePart>) -> Response {
        Response {
            candidates: vec![Candidate {
                content: Some(ResponseContent { parts }),
                other_fields: HashMap::new(),
            }],
            usage_metadata: UsageMetadata {
                prompt_token_count: 0,
                total_token_count: 0,
                other_fields: HashMap::new(),
            },
            other_fields: HashMap::new(),
        }
    }

    #[test]
    fn extract_response_text_filters_thoughts_and_joins_parts() {
        let resp = make_response(vec![
            ResponsePart {
                text: Some("internal reasoning".to_string()),
                thought: true,
            },
            ResponsePart {
                text: None,
                thought: false,
            },
            ResponsePart {
                text: Some("Hello\r\n".to_string()),
                thought: false,
            },
            ResponsePart {
                text: Some("world\r!".to_string()),
                thought: false,
            },
        ]);
        assert_eq!(extract_response_text(&resp), "Hello\nworld\n!");
    }

    #[test]
    fn extract_response_text_empty_when_only_thoughts_or_no_candidates() {
        let only_thoughts = make_response(vec![ResponsePart {
            text: Some("thinking...".to_string()),
            thought: true,
        }]);
        assert_eq!(extract_response_text(&only_thoughts), "");

        let empty = Response {
            candidates: vec![],
            usage_metadata: UsageMetadata {
                prompt_token_count: 10,
                total_token_count: 20,
                other_fields: HashMap::new(),
            },
            other_fields: HashMap::new(),
        };
        assert_eq!(extract_response_text(&empty), "");
    }

    #[test]
    fn response_deserializes_thought_and_text_parts() {
        let parsed: Response = serde_json::from_str(
            r#"{
                "candidates": [{
                    "finishReason": "STOP",
                    "content": {
                        "parts": [
                            {"text": "hidden", "thought": true},
                            {"text": "visible"}
                        ]
                    }
                }],
                "usageMetadata": {"promptTokenCount": 400, "totalTokenCount": 500}
            }"#,
        )
        .unwrap();
        assert_eq!(extract_response_text(&parsed), "visible");
        assert_eq!(
            compute_budget_cost(&parsed.usage_metadata, &GeminiModel::Gemini35FlashLite),
            400 * 300 + 100 * 2500
        );
    }

    #[test]
    fn compute_budget_cost_handles_normal_and_edge_cases() {
        let usage = UsageMetadata {
            prompt_token_count: 1000,
            total_token_count: 1500,
            other_fields: HashMap::new(),
        };
        assert_eq!(
            compute_budget_cost(&usage, &GeminiModel::Gemini35FlashLite),
            1000 * 300 + 500 * 2500
        );

        let inverted = UsageMetadata {
            prompt_token_count: 1000,
            total_token_count: 500,
            other_fields: HashMap::new(),
        };
        assert_eq!(
            compute_budget_cost(&inverted, &GeminiModel::Gemini35FlashLite),
            1000 * 300
        );

        let negative = UsageMetadata {
            prompt_token_count: -10,
            total_token_count: 20,
            other_fields: HashMap::new(),
        };
        assert_eq!(
            compute_budget_cost(&negative, &GeminiModel::Gemini35FlashLite),
            20 * 2500
        );
    }

    #[test]
    fn in_flight_guard_releases_on_drop() {
        let set = Arc::new(DashSet::new());
        assert!(set.insert(42));
        {
            let _guard = InFlightGuard {
                set: set.clone(),
                user_id: 42,
            };
            assert!(set.contains(&42));
        }
        assert!(!set.contains(&42));
    }
}
