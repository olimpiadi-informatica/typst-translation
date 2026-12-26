use axum::Json;
use axum::extract::State;
use common::contest::All;
use common::error::Error;

use crate::AppState;
use crate::auth::AuthStaff;
use crate::db_ops::contest_db;

pub async fn all(State(app_state): State<AppState>, _: AuthStaff) -> Result<Json<All>, Error> {
    let pool = app_state.db();
    let contests = contest_db::get_all_contests_with_all(pool).await?;
    Ok(Json(contests))
}
