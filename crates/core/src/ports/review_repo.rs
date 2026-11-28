use crate::error::Error;
use async_trait::async_trait;
use entities::review;

#[async_trait]
pub trait ReviewRepository: Send + Sync {
    async fn create(
        &self,
        product_id: i64,
        user_id: i64,
        rating: i32,
        comment: Option<String>,
    ) -> Result<review::Model, Error>;
    /// Returns reviews ordered by ascending ID, total count, and average for this product.
    /// Count and average cover all pages; an empty product has no average.
    async fn list(
        &self,
        product_id: i64,
        page: u64,
        page_size: u64,
    ) -> Result<(Vec<review::Model>, u64, Option<f64>), Error>;
}
