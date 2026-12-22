use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub enum GeminiModel {
    GeminiHelium,
    Gemini35FlashLite,
}

impl GeminiModel {
    pub fn api_name(&self) -> &'static str {
        match self {
            GeminiModel::GeminiHelium => "gemini-helium",
            GeminiModel::Gemini35FlashLite => "gemini-3.5-flash-lite",
        }
    }

    pub fn thinking_level(&self) -> &'static str {
        match self {
            GeminiModel::GeminiHelium => "medium",
            GeminiModel::Gemini35FlashLite => "minimal",
        }
    }

    // cost in 1/10^9 dollars per token.
    pub fn token_input_cost(&self) -> i64 {
        match self {
            GeminiModel::GeminiHelium => 1500,
            GeminiModel::Gemini35FlashLite => 300,
        }
    }

    // cost in 1/10^9 dollars per token.
    pub fn token_output_cost(&self) -> i64 {
        match self {
            GeminiModel::GeminiHelium => 7500,
            GeminiModel::Gemini35FlashLite => 2500,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct GeminiRequest {
    pub task_id: i64,
    pub prompt: String,
    pub model: GeminiModel,
}
