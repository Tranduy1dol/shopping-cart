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

#[tokio::test]
async fn test_review_create_and_list() {
    let app = spawn_app().await;
    let (product, user) = app.seed().await;
    let other_product = app.product().await;
    let comment = "ế".repeat(255);
    let response = app
        .post(
            product,
            user,
            json!({
                "rating": 5, "comment": comment, "productId": other_product, "userId": user + 100
            }),
        )
        .await;
    assert!(response.status().is_success());
    let created: Value = response.json().await.unwrap();
    let rows = app.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].product_id, product);
    assert_eq!(rows[0].user_id, user);
    assert_eq!(rows[0].rating, 5);
    assert_eq!(rows[0].comment.as_deref(), Some(comment.as_str()));
    assert_eq!(created["id"], rows[0].id);
    for payload in [
        json!({"rating": 1}),
        json!({"rating": 3, "comment": null}),
        json!({"rating": 4, "comment": ""}),
    ] {
        assert!(app.post(product, user, payload).await.status().is_success());
    }
    let list = app.get(product, "").await;
    assert_eq!(list["data"].as_array().unwrap().len(), 4);
    assert_eq!(list["data"][0], created);
    assert_eq!(list["data"][1]["comment"], Value::Null);
    assert_eq!(list["data"][2]["comment"], Value::Null);
    assert_eq!(list["data"][3]["comment"], "");
    assert_eq!(list["page"], 1);
    assert_eq!(list["pageSize"], 10);
    let rows = app.rows().await;
    assert_eq!(rows.len(), 4);
    assert_eq!(rows.iter().filter(|r| r.comment.is_none()).count(), 2);
}

#[tokio::test]
async fn test_review_average_and_product_isolation() {
    let app = spawn_app().await;
    let (product, user) = app.seed().await;
    let other = app.product().await;
    for rating in [1, 2, 2, 4] {
        assert!(
            app.post(product, user, json!({"rating": rating}))
                .await
                .status()
                .is_success()
        );
    }
    assert!(
        app.post(other, user, json!({"rating": 5}))
            .await
            .status()
            .is_success()
    );
    for query in [
        "",
        "?page=1&pageSize=2",
        "?page=2&pageSize=2",
        "?page=3&pageSize=2",
    ] {
        let list = app.get(product, query).await;
        assert_eq!(list["totalReviews"], 4);
        assert_eq!(list["averageRating"], 2.25);
        for row in list["data"].as_array().unwrap() {
            assert_eq!(row["productId"], product);
        }
    }
    let list = app.get(other, "").await;
    assert_eq!(list["totalReviews"], 1);
    assert_eq!(list["averageRating"], 5.0);
    assert_eq!(list["data"][0]["productId"], other);
    assert_eq!(app.rows().await.len(), 5);
}

#[tokio::test]
async fn test_review_empty_product() {
    let app = spawn_app().await;
    let product = app.product().await;
    let list = app.get(product, "").await;
    assert_eq!(
        list,
        json!({"data": [], "page": 1, "pageSize": 10,
        "totalReviews": 0, "averageRating": null})
    );
}

#[tokio::test]
async fn test_review_invalid_rating() {
    let app = spawn_app().await;
    let (product, user) = app.seed().await;
    for rating in [
        json!(0),
        json!(6),
        json!(-1),
        json!(1.5),
        json!(3.0),
        json!("5"),
        json!(null),
        json!(true),
        json!(2147483648_i64),
    ] {
        let status = app
            .post(product, user, json!({"rating": rating}))
            .await
            .status();
        assert!([StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY].contains(&status));
    }
    for payload in [
        json!({}),
        json!({"rating": 3, "comment": "界".repeat(256)}),
        json!({"rating": 3, "comment": 12}),
    ] {
        let status = app.post(product, user, payload).await.status();
        assert!([StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY].contains(&status));
    }
    assert_eq!(review::Entity::find().count(&app.db_pool).await.unwrap(), 0);
}

#[tokio::test]
async fn test_review_unauthorized() {
    let app = spawn_app().await;
    let (product, user) = app.seed().await;
    let expired = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &app_core::dto::auth::TokenClaims {
            sub: user,
            iat: 1,
            exp: 2,
        },
        &jsonwebtoken::EncodingKey::from_secret(app.jwt_secret.as_bytes()),
    )
    .unwrap();
    for token in [
        None,
        Some("invalid".to_string()),
        Some(generate_test_token(user, "wrong-secret")),
        Some(expired),
    ] {
        let mut request = Client::new()
            .post(app.url(product))
            .json(&json!({"rating": 5}));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert!(app.rows().await.is_empty());
    }
}

#[tokio::test]
async fn test_review_missing_product() {
    let app = spawn_app().await;
    let (_, user) = app.seed().await;
    let missing = i64::MAX;
    assert_eq!(
        Client::new()
            .get(app.url(missing))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post(missing, user, json!({"rating": 5})).await.status(),
        StatusCode::NOT_FOUND
    );
    assert!(app.rows().await.is_empty());
}

#[tokio::test]
async fn test_review_pagination() {
    let app = spawn_app().await;
    let (product, user) = app.seed().await;
    let mut ids = Vec::new();
    for index in 0..13 {
        let response = app
            .post(product, user, json!({"rating": index % 5 + 1}))
            .await;
        assert!(response.status().is_success());
        let row: Value = response.json().await.unwrap();
        ids.push(row["id"].as_i64().unwrap());
    }
    // Equal timestamps force ordering to rely on a unique key.
    review::Entity::update_many()
        .col_expr(
            review::Column::CreatedAt,
            sea_orm::sea_query::Expr::value(0),
        )
        .exec(&app.db_pool)
        .await
        .unwrap();
    for (query, expected, page, size) in [
        ("", &ids[..10], 1, 10),
        ("?page=1&pageSize=5", &ids[..5], 1, 5),
        ("?page=2&pageSize=5", &ids[5..10], 2, 5),
        ("?page=3&pageSize=5", &ids[10..], 3, 5),
        ("?page=4&pageSize=5", &ids[13..], 4, 5),
        ("?page=1&pageSize=1", &ids[..1], 1, 1),
        ("?page=1&pageSize=100", &ids[..], 1, 100),
    ] {
        let first = app.get(product, query).await;
        assert_eq!(first, app.get(product, query).await);
        let actual: Vec<i64> = first["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(first["page"], page);
        assert_eq!(first["pageSize"], size);
        assert_eq!(first["totalReviews"], 13);
        assert!((first["averageRating"].as_f64().unwrap() - 36.0 / 13.0).abs() < 1e-10);
    }
    for query in [
        "?page=0",
        "?pageSize=0",
        "?pageSize=101",
        "?page=-1",
        "?page=18446744073709551615&pageSize=100",
    ] {
        assert_eq!(
            Client::new()
                .get(format!("{}{}", app.url(product), query))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
}
