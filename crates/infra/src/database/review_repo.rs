use app_core::{error::Error, ports::review_repo::ReviewRepository};
use async_trait::async_trait;
use entities::review;
use sea_orm::{DbBackend, QueryOrder, QuerySelect, Set, Statement, prelude::*};

#[derive(Clone)]
pub struct SeaOrmReviewRepo {
    db: DatabaseConnection,
}

impl SeaOrmReviewRepo {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl ReviewRepository for SeaOrmReviewRepo {
    async fn create(
        &self,
        product_id: i64,
        user_id: i64,
        rating: i32,
        comment: Option<String>,
    ) -> Result<review::Model, Error> {
        review::ActiveModel {
            product_id: Set(product_id),
            user_id: Set(user_id),
            rating: Set(rating),
            comment: Set(comment),
            created_at: Set(chrono::Utc::now().timestamp_millis()),
            ..Default::default()
        }
        .insert(&self.db)
        .await
        .map_err(Error::from)
    }

    async fn list(
        &self,
        product_id: i64,
        page: u64,
        page_size: u64,
    ) -> Result<(Vec<review::Model>, u64, Option<f64>), Error> {
        // Aggregate all reviews for this product, independently of the requested page.
        let stats = self.db.query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*) AS total, AVG(rating)::double precision AS average FROM review WHERE product_id = $1",
            [product_id.into()],
        )).await?.ok_or_else(|| Error::internal("Missing review statistics".into()))?;
        let total: i64 = stats.try_get("", "total")?;
        let average: Option<f64> = stats.try_get("", "average")?;
        let offset = (page - 1)
            .checked_mul(page_size)
            .filter(|offset| *offset <= i64::MAX as u64)
            .ok_or_else(|| Error::bad_request("Pagination offset is too large".into()))?;
        let reviews = review::Entity::find()
            .filter(review::Column::ProductId.eq(product_id))
            .order_by_asc(review::Column::Id)
            .offset(offset)
            .limit(page_size)
            .all(&self.db)
            .await?;
        Ok((reviews, total as u64, average))
    }
}
