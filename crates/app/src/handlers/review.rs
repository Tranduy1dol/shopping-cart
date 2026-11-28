use crate::{extractors::auth::JwtAuth, state::AppState};
use app_core::{
    dto::review_dto::{CreateReviewDto, ReviewListResponseDto, ReviewResponseDto},
    error::Error,
    pagination::Pagination,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};

pub async fn create_review(
    State(state): State<AppState>,
    Path(product_id): Path<i64>,
    JwtAuth(claims): JwtAuth,
    Json(payload): Json<CreateReviewDto>,
) -> Result<Json<ReviewResponseDto>, Error> {
    Ok(Json(
        state
            .review_service
            .create(product_id, claims.sub, payload)
            .await?
            .into(),
    ))
}

pub async fn list_reviews(
    State(state): State<AppState>,
    Path(product_id): Path<i64>,
    Query(pagination): Query<Pagination>,
) -> Result<Json<ReviewListResponseDto>, Error> {
    Ok(Json(
        state.review_service.list(product_id, pagination).await?,
    ))
}
