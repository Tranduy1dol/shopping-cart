use std::sync::Arc;

use app_core::service::{
    auth_service::AuthService, cart_service::CartService, checkout_service::CheckoutService,
    product_service::ProductService, user_service::UserService,
};

#[derive(Clone)]
pub struct AppState {
    pub auth_service: Arc<AuthService>,
    pub user_service: Arc<UserService>,
    pub review_service: Arc<app_core::service::review_service::ReviewService>,
    pub product_service: Arc<ProductService>,
    pub cart_service: Arc<CartService>,
    pub checkout_service: Arc<CheckoutService>,
}
