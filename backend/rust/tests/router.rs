use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use rust_backend::auth::jwt;
use rust_backend::build_router;
use rust_backend::config::{Config, SmtpConfig};
use rust_backend::state::AppState;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const JWT_SECRET: &str = "test-secret";

/// A lazy pool pointed at a closed port: routes that need the DB fail fast with 500,
/// while middleware-only behaviour (auth, CORS, rate limits, 404) is fully testable.
fn test_state() -> AppState {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(50))
        .connect_lazy("postgres://invalid:invalid@127.0.0.1:1/nope")
        .expect("lazy pool URL should parse");

    let config = Config {
        port: 3636,
        database_url: "postgres://invalid:invalid@127.0.0.1:1/nope".to_string(),
        jwt_secret: JWT_SECRET.to_string(),
        base_website_url: "http://localhost:5173".to_string(),
        cors_origin: "http://localhost:5173".to_string(),
        upload_dir: std::env::temp_dir().join("rust-backend-router-tests"),
        smtp: SmtpConfig {
            host: None,
            port: 587,
            user: None,
            password: None,
            from: "no-reply@localhost".to_string(),
        },
    };

    AppState::new(pool, config)
}

fn request(method: Method, uri: &str) -> axum::http::request::Builder {
    Request::builder().method(method).uri(uri)
}

fn with_connect_info(mut req: Request<Body>) -> Request<Body> {
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40_000))));
    req
}

async fn json_body(response: axum::response::Response) -> serde_json::Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body should collect")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("body should be valid JSON")
}

#[tokio::test]
async fn unknown_route_returns_json_404() {
    let app = build_router(test_state());
    let response = app
        .oneshot(with_connect_info(
            request(Method::GET, "/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/json"
    );
    let body = json_body(response).await;
    assert_eq!(body["message"], "Route not found");
}

#[tokio::test]
async fn missing_token_returns_401() {
    let app = build_router(test_state());
    let response = app
        .oneshot(with_connect_info(
            request(Method::GET, "/users").body(Body::empty()).unwrap(),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(response).await["message"], "No Token Provided");
}

#[tokio::test]
async fn invalid_token_returns_403() {
    let app = build_router(test_state());
    let response = app
        .oneshot(with_connect_info(
            request(Method::GET, "/users")
                .header(header::AUTHORIZATION, "Bearer not-a-real-token")
                .body(Body::empty())
                .unwrap(),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(response).await["message"], "Invalid Token");
}

#[tokio::test]
async fn admin_routes_reject_non_admin_tokens() {
    let token = jwt::generate_token("dev1@example.com", "user", JWT_SECRET).unwrap();
    let app = build_router(test_state());
    let response = app
        .oneshot(with_connect_info(
            request(Method::GET, "/teams")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(response).await["message"],
        "Admin access required"
    );
}

#[tokio::test]
async fn cors_preflight_allows_frontend_origin() {
    let app = build_router(test_state());
    let response = app
        .oneshot(with_connect_info(
            request(Method::OPTIONS, "/users")
                .header(header::ORIGIN, "http://localhost:5173")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "authorization")
                .body(Body::empty())
                .unwrap(),
        ))
        .await
        .unwrap();

    assert!(response.status().is_success());
    assert_eq!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        "http://localhost:5173"
    );
    assert_eq!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .unwrap(),
        "true"
    );
}

#[tokio::test]
async fn auth_limiter_returns_json_429_after_twenty_requests() {
    let app = build_router(test_state());

    for attempt in 0..20 {
        let response = app
            .clone()
            .oneshot(with_connect_info(
                request(Method::POST, "/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"email":"nobody@example.com","password":"x"}"#,
                    ))
                    .unwrap(),
            ))
            .await
            .unwrap();
        assert_ne!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "request {attempt} should not be rate limited yet"
        );
    }

    let response = app
        .oneshot(with_connect_info(
            request(Method::POST, "/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"email":"nobody@example.com","password":"x"}"#,
                ))
                .unwrap(),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        json_body(response).await["message"],
        "Too many login attempts, please try again later"
    );
}
