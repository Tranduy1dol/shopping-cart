use crate::{
    dto::review_dto::{CreateReviewDto, ReviewListResponseDto},
    error::Error,
    pagination::Pagination,
    ports::{product_repo::ProductRepository, review_repo::ReviewRepository},
};
use std::sync::Arc;
use validator::Validate;

pub struct ReviewService {
    review_repo: Arc<dyn ReviewRepository>,
    product_repo: Arc<dyn ProductRepository>,
}

impl ReviewService {
    pub fn new(
        review_repo: Arc<dyn ReviewRepository>,
        product_repo: Arc<dyn ProductRepository>,
    ) -> Self {
        Self {
            review_repo,
            product_repo,
        }
    }

    pub async fn create(
        &self,
        product_id: i64,
        user_id: i64,
        dto: CreateReviewDto,
    ) -> Result<entities::review::Model, Error> {
        dto.validate()?;
        if dto
            .comment
            .as_ref()
            .is_some_and(|comment| comment.chars().count() > 255 || comment.contains('\0'))
        {
            return Err(Error::bad_request(
                "Comment must contain at most 255 characters and no NUL characters".into(),
            ));
        }
        self.product_repo.get_by_id(product_id).await?;
        self.review_repo
            .create(product_id, user_id, dto.rating, dto.comment)
            .await
    }

    pub async fn list(
        &self,
        product_id: i64,
        pagination: Pagination,
    ) -> Result<ReviewListResponseDto, Error> {
        pagination.validate()?;
        self.product_repo.get_by_id(product_id).await?;
        let (reviews, total_reviews, average_rating) = self
            .review_repo
            .list(product_id, pagination.page, pagination.page_size)
            .await?;
        Ok(ReviewListResponseDto {
            data: reviews.into_iter().map(Into::into).collect(),
            page: pagination.page,
            page_size: pagination.page_size,
            total_reviews,
            average_rating,
        })
    }
}
