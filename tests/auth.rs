mod common;

use axum::http::StatusCode;
use common::{TestApp, assert_redirect};

#[tokio::test]
async fn legacy_login_and_link_routes_are_gone() {
    let app = TestApp::new().await;

    let login = app.post_form("/login", "invite_code=retired", None).await;
    assert_eq!(login.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        app.get("/auth/connect", None).await.status(),
        StatusCode::NOT_FOUND
    );
    let connect = app.post_form("/auth/github/connect", "", None).await;
    assert_eq!(connect.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn logout_clears_session() {
    let app = TestApp::new().await;
    let (_user_id, github_user_id) = app.create_user("Test User").await;
    let cookie = app.login(&github_user_id).await;

    let resp = app.post_form("/logout", "", Some(&cookie)).await;
    assert_redirect(&resp, "/login");

    // After logout, accessing / should redirect to login
    let resp = app.get("/", Some(&cookie)).await;
    assert_redirect(&resp, "/login");
}

#[tokio::test]
async fn changing_auth_version_revokes_an_existing_session() {
    let app = TestApp::new().await;
    let (user_id, github_user_id) = app.create_user("Test User").await;
    let cookie = app.login(&github_user_id).await;

    sqlx::query("UPDATE users SET auth_version = auth_version + 1 WHERE id = ?")
        .bind(&user_id)
        .execute(&app.db)
        .await
        .unwrap();

    let response = app.get("/", Some(&cookie)).await;
    assert_redirect(&response, "/login");
}

#[tokio::test]
async fn unauthenticated_index_redirects_to_login() {
    let app = TestApp::new().await;
    let resp = app.get("/", None).await;
    assert_redirect(&resp, "/login");
}

#[tokio::test]
async fn unauthenticated_new_entry_redirects_to_login() {
    let app = TestApp::new().await;
    let resp = app.get("/entries/new", None).await;
    assert_redirect(&resp, "/login");
}
