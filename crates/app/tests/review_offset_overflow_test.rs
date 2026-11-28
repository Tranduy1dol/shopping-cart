use std::sync::Arc;

use infra::{
    cache::RedisCartRepository,
    database::{
        checkout_repo::SeaOrmCheckoutRepo, product_repo::SeaOrmProductRepo,
        review_repo::SeaOrmReviewRepo, user_repo::SeaOrmUserRepo,
    },
};
use migration::{Migrator, MigratorTrait};
use reqwest::Client;
use sea_orm::{Database, DatabaseConnection};
use testcontainers::{ContainerAsync, runners::AsyncRunner};
use testcontainers_modules::{postgres::Postgres, redis::Redis};
use tokio::{net::TcpListener, sync::mpsc};

use app_core::service::{
    auth_service::AuthService, cart_service::CartService, checkout_service::CheckoutService,
    product_service::ProductService, review_service::ReviewService, user_service::UserService,
};
use app_lib::state::AppState;

struct TestApp {
    pub address: String,
    pub db_pool: DatabaseConnection,
    // Keep containers alive
    pub _postgres: ContainerAsync<Postgres>,
    pub _redis: ContainerAsync<Redis>,
    pub jwt_secret: String,
}

async fn spawn_app() -> TestApp {
    // 1. Start Postgres
    let postgres_node = Postgres::default()
        .start()
        .await
        .expect("Failed to start Postgres");
    let connection_string = format!(
        "postgres://postgres:postgres@127.0.0.1:{}/postgres",
        postgres_node
            .get_host_port_ipv4(5432)
            .await
            .expect("Failed to get port")
    );

    // 2. Start Redis
    let redis_node = Redis::default()
        .start()
        .await
        .expect("Failed to start Redis");
    let redis_url = format!(
        "redis://127.0.0.1:{}",
        redis_node
            .get_host_port_ipv4(6379)
            .await
            .expect("Failed to get port")
    );

    // 3. Run Migrations
    let db_pool = Database::connect(&connection_string)
        .await
        .expect("Failed to connect to DB");
    Migrator::up(&db_pool, None)
        .await
        .expect("Failed to run migrations");

    // 4. Setup App State
    let redis_pool = infra::cache::create_connection_pool(&redis_url)
        .await
        .expect("Failed to connect to Redis");

    let (event_sender, _) = mpsc::channel(100);
    let jwt_secret = "test_secret".to_string();

    let user_repo = Arc::new(SeaOrmUserRepo::new(db_pool.clone()));
    let user_service = Arc::new(UserService::new(
        user_repo,
        jwt_secret.clone(),
        event_sender,
    ));

    let auth_service = Arc::new(AuthService::new(jwt_secret.clone()));

    let product_repo = Arc::new(SeaOrmProductRepo::new(db_pool.clone()));
    let review_service = Arc::new(ReviewService::new(
        Arc::new(SeaOrmReviewRepo::new(db_pool.clone())),
        product_repo.clone(),
    ));
    let product_service = Arc::new(ProductService::new(product_repo));

    let cart_repo = Arc::new(RedisCartRepository::new(redis_pool));
    let cart_service = Arc::new(CartService::new(cart_repo));

    let checkout_repo = Arc::new(SeaOrmCheckoutRepo::new(db_pool.clone()));
    let checkout_service = Arc::new(CheckoutService::new(cart_service.clone(), checkout_repo));

    let state = AppState {
        auth_service,
        user_service,
        product_service,
        review_service,
        cart_service,
        checkout_service,
    };

    let app = app_lib::router::create_router(state);

    // 5. Bind to random port
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind random port");
    let port = listener.local_addr().unwrap().port();
    let address = format!("http://127.0.0.1:{}", port);

    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    TestApp {
        address,
        db_pool,
        _postgres: postgres_node,
        _redis: redis_node,
        jwt_secret,
    }
}

fn generate_test_token(user_id: i64, secret: &str) -> String {
    use app_core::dto::auth::TokenClaims;
    use chrono::{Duration, Utc};
    use jsonwebtoken::{EncodingKey, Header, encode};

    let now = Utc::now();
    let iat = now.timestamp() as usize;
    let exp = (now + Duration::hours(1)).timestamp() as usize;

    let claims = TokenClaims {
        sub: user_id,
        iat,
        exp,
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_ref()),
    )
    .unwrap()
}

use entities::{product, review, user};
use reqwest::StatusCode;
use sea_orm::{ActiveModelTrait, EntityTrait, PaginatorTrait, Set};
use serde_json::{Value, json};

impl TestApp {
    fn url(&self, product_id: i64) -> String {
        format!("{}/api/v1/products/{}/reviews", self.address, product_id)
    }

    async fn seed(&self) -> (i64, i64) {
        let user = user::ActiveModel {
            username: Set("reviewer".into()),
            email: Set("reviewer@example.com".into()),
            password_hash: Set("hash".into()),
            first_name: Set("Review".into()),
            last_name: Set("User".into()),
            address: Set("Test".into()),
            created_at: Set(0),
            updated_at: Set(0),
            ..Default::default()
        }
        .insert(&self.db_pool)
        .await
        .unwrap();
        (self.product().await, user.id)
    }

    async fn product(&self) -> i64 {
        product::ActiveModel {
            name: Set("Reviewed product".into()),
            description: Set(None),
            price: Set(rust_decimal_macros::dec!(10)),
            stock_quantity: Set(10),
            category_id: Set(None),
            created_at: Set(0),
            updated_at: Set(0),
            ..Default::default()
        }
        .insert(&self.db_pool)
        .await
        .unwrap()
        .id
    }

    async fn post(&self, product: i64, user: i64, payload: Value) -> reqwest::Response {
        Client::new()
            .post(self.url(product))
            .bearer_auth(generate_test_token(user, &self.jwt_secret))
            .json(&payload)
            .send()
            .await
            .unwrap()
    }

    async fn get(&self, product: i64, query: &str) -> Value {
        let response = Client::new()
            .get(format!("{}{}", self.url(product), query))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    async fn rows(&self) -> Vec<review::Model> {
        review::Entity::find().all(&self.db_pool).await.unwrap()
    }
}

// Offsets in (i64::MAX, u64::MAX] pass checked_mul but do not fit Postgres BIGINT.
#[tokio::test]
async fn test_review_offset_above_i64_is_client_error() {
    let app = spawn_app().await;
    let product = app.product().await;
    // offset = 2^63
    let response = Client::new()
        .get(format!(
            "{}?page=9223372036854775809&pageSize=1",
            app.url(product)
        ))
        .send()
        .await
        .expect("server must answer, not drop the connection");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}
