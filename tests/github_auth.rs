mod common;

use std::collections::HashMap;

use axum::http::{Response, StatusCode};
use common::{TestApp, assert_redirect, body_string, capture_error_logs};
use interne::config::SignupMode;
use interne::github::{GitHubError, GitHubProfile};

fn query_parameters(url: &url::Url) -> HashMap<String, String> {
    url.query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

fn callback_uri(code: &str, state: &str) -> String {
    let mut url = url::Url::parse("https://interne.test/auth/github/callback").unwrap();
    url.query_pairs_mut()
        .append_pair("code", code)
        .append_pair("state", state);
    format!("{}?{}", url.path(), url.query().unwrap())
}

fn register_profile(app: &TestApp, code: &str, user_id: &str, login: &str, name: Option<&str>) {
    app.github.profile_for_code(
        code,
        GitHubProfile {
            user_id: user_id.into(),
            login: login.into(),
            name: name.map(str::to_owned),
        },
    );
}

async fn callback_body(response: Response<axum::body::Body>) -> String {
    assert_eq!(response.status(), StatusCode::OK);
    body_string(response).await
}

#[tokio::test]
async fn linked_github_identity_logs_into_existing_user() {
    let app = TestApp::new().await;
    let user_id = app.create_github_user("Axel", "100", "axelav").await;
    let cookie = app.github_login("100", "axelav", Some("Axel")).await;

    let response = app.get("/", Some(&cookie)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let authenticated_id: String =
        sqlx::query_scalar("SELECT id FROM users WHERE github_user_id = '100'")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(authenticated_id, user_id);
}

#[tokio::test]
async fn unknown_identity_is_rejected_in_closed_mode() {
    let app = TestApp::new().await;
    let response = app.github_callback_response("200", "visitor", None).await;
    let body = callback_body(response).await;
    assert!(body.contains("Access isn’t open yet"));
    assert!(body.contains("webmaster@honkytonk.in"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn unknown_identity_creates_account_in_public_mode() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let response = app.github_callback_response("200", "visitor", None).await;
    assert_redirect(&response, "/");
    let (name, email): (String, Option<String>) =
        sqlx::query_as("SELECT name, email FROM users WHERE github_user_id = '200'")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(name, "visitor");
    assert_eq!(email, None);
}

#[tokio::test]
async fn oauth_callback_rejects_mismatched_state() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let (cookie, _) = app.begin_github_login().await;
    register_profile(&app, "valid-code", "300", "attacker", None);

    let response = app
        .get(
            &callback_uri("valid-code", "mismatched-state"),
            Some(&cookie),
        )
        .await;
    let body = callback_body(response).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn oauth_callback_rejects_replayed_state() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let (cookie, authorization_url) = app.begin_github_login().await;
    let state = query_parameters(&authorization_url)["state"].clone();
    register_profile(&app, "valid-code", "400", "replay", None);
    let uri = callback_uri("valid-code", &state);

    let first = app.get(&uri, Some(&cookie)).await;
    assert_redirect(&first, "/");
    let replay = app.get(&uri, Some(&cookie)).await;
    let body = callback_body(replay).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE github_user_id = '400'")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn oauth_callback_rejects_expired_attempt() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let (cookie, authorization_url) = app.begin_github_login().await;
    let state = query_parameters(&authorization_url)["state"].clone();
    app.expire_oauth_attempt(&cookie).await;
    register_profile(&app, "valid-code", "500", "late", None);

    let response = app
        .get(&callback_uri("valid-code", &state), Some(&cookie))
        .await;
    let body = callback_body(response).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn denied_oauth_callback_consumes_attempt() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let (cookie, authorization_url) = app.begin_github_login().await;
    let state = query_parameters(&authorization_url)["state"].clone();

    let denied = app
        .get(
            &format!(
                "/auth/github/callback?error=access_denied&error_description=private-details&state={state}"
            ),
            Some(&cookie),
        )
        .await;
    let body = callback_body(denied).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
    assert!(!body.contains("access_denied"));
    assert!(!body.contains("private-details"));

    register_profile(&app, "valid-code", "510", "denied-replay", None);
    let replay = app
        .get(&callback_uri("valid-code", &state), Some(&cookie))
        .await;
    let body = callback_body(replay).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn denied_callback_validates_state_and_expiry_then_consumes_the_attempt() {
    for case in ["missing", "mismatched", "expired"] {
        let app = TestApp::with_signup_mode(SignupMode::Public).await;
        let (cookie, authorization_url) = app.begin_github_login().await;
        let state = query_parameters(&authorization_url)["state"].clone();
        if case == "expired" {
            app.expire_oauth_attempt(&cookie).await;
        }
        let denied_uri = match case {
            "missing" => "/auth/github/callback?error=access_denied".to_string(),
            "mismatched" => {
                "/auth/github/callback?error=access_denied&state=attacker-state".to_string()
            }
            "expired" => format!(
                "/auth/github/callback?error=access_denied&error_description=private&state={state}"
            ),
            _ => unreachable!(),
        };

        let denied = app.get(&denied_uri, Some(&cookie)).await;
        let body = callback_body(denied).await;
        assert!(body.contains("couldn’t complete GitHub sign-in"));
        assert!(!body.contains("access_denied"));
        assert!(!body.contains("private"));

        register_profile(&app, "denial-replay-code", "511", "replay", None);
        let replay = app
            .get(&callback_uri("denial-replay-code", &state), Some(&cookie))
            .await;
        let body = callback_body(replay).await;
        assert!(body.contains("couldn’t complete GitHub sign-in"));
    }
}

#[tokio::test]
async fn oauth_callback_with_missing_fields_consumes_attempt() {
    for missing_state in [true, false] {
        let app = TestApp::with_signup_mode(SignupMode::Public).await;
        let (cookie, authorization_url) = app.begin_github_login().await;
        let state = query_parameters(&authorization_url)["state"].clone();
        let invalid_uri = if missing_state {
            "/auth/github/callback?code=valid-code".to_string()
        } else {
            format!("/auth/github/callback?state={state}")
        };

        let response = app.get(&invalid_uri, Some(&cookie)).await;
        let body = callback_body(response).await;
        assert!(body.contains("couldn’t complete GitHub sign-in"));

        register_profile(&app, "valid-code", "520", "missing-replay", None);
        let replay = app
            .get(&callback_uri("valid-code", &state), Some(&cookie))
            .await;
        let body = callback_body(replay).await;
        assert!(body.contains("couldn’t complete GitHub sign-in"));
    }
}

#[tokio::test]
async fn oauth_callback_with_malformed_encoding_consumes_attempt() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let (cookie, authorization_url) = app.begin_github_login().await;
    let state = query_parameters(&authorization_url)["state"].clone();

    let response = app
        .get(
            &format!("/auth/github/callback?code=%FF&state={state}"),
            Some(&cookie),
        )
        .await;
    let body = callback_body(response).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));

    register_profile(&app, "valid-code", "530", "malformed-replay", None);
    let replay = app
        .get(&callback_uri("valid-code", &state), Some(&cookie))
        .await;
    let body = callback_body(replay).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
}

#[tokio::test]
async fn oauth_callback_rejects_duplicate_state_or_code() {
    for duplicate_state in [true, false] {
        let app = TestApp::with_signup_mode(SignupMode::Public).await;
        let (cookie, authorization_url) = app.begin_github_login().await;
        let state = query_parameters(&authorization_url)["state"].clone();
        register_profile(&app, "valid-code", "540", "duplicate", None);
        let invalid_uri = if duplicate_state {
            format!("/auth/github/callback?code=valid-code&state={state}&state={state}")
        } else {
            format!("/auth/github/callback?code=valid-code&code=valid-code&state={state}")
        };

        let response = app.get(&invalid_uri, Some(&cookie)).await;
        let body = callback_body(response).await;
        assert!(body.contains("couldn’t complete GitHub sign-in"));

        let replay = app
            .get(&callback_uri("valid-code", &state), Some(&cookie))
            .await;
        let body = callback_body(replay).await;
        assert!(body.contains("couldn’t complete GitHub sign-in"));
    }
}

#[tokio::test]
async fn github_login_refreshes_display_username() {
    let app = TestApp::new().await;
    app.create_github_user("Axel", "600", "old-login").await;

    app.github_login("600", "new-login", Some("Axel")).await;

    let github_login: String =
        sqlx::query_scalar("SELECT github_login FROM users WHERE github_user_id = '600'")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(github_login, "new-login");
}

#[tokio::test]
async fn provider_failure_shows_safe_error() {
    let app = TestApp::new().await;
    let (cookie, authorization_url) = app.begin_github_login().await;
    let state = query_parameters(&authorization_url)["state"].clone();
    app.github
        .error_for_code("sensitive-code", GitHubError::ProfileFetch);

    let response = app
        .get(&callback_uri("sensitive-code", &state), Some(&cookie))
        .await;
    let body = callback_body(response).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
    assert!(!body.contains("sensitive-code"));
    assert!(!body.contains("GitHub profile fetch failed"));
    assert!(!body.contains("ProfileFetch"));
}

#[tokio::test]
async fn provider_failure_logs_safe_stage_without_oauth_code() {
    let app = TestApp::new().await;
    let (cookie, authorization_url) = app.begin_github_login().await;
    let state = query_parameters(&authorization_url)["state"].clone();
    let hostile_code = "hostile-secret-oauth-code";
    app.github
        .error_for_code(hostile_code, GitHubError::ProfileFetch);

    let (response, logs) =
        capture_error_logs(app.get(&callback_uri(hostile_code, &state), Some(&cookie))).await;
    let body = callback_body(response).await;

    assert!(body.contains("couldn’t complete GitHub sign-in"));
    assert!(logs.contains("GitHub profile fetch failed"));
    assert!(logs.contains("OAuth callback exchange failed"));
    assert!(!logs.contains(hostile_code));
}

#[tokio::test]
async fn authorization_redirect_has_pkce_and_no_scope() {
    let app = TestApp::new().await;

    let (_cookie, authorization_url) = app.begin_github_login().await;

    let query = query_parameters(&authorization_url);
    assert_eq!(
        authorization_url.as_str().split('?').next().unwrap(),
        "https://github.test/authorize"
    );
    assert_eq!(
        query["redirect_uri"],
        "https://interne.test/auth/github/callback"
    );
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["state"].len(), 43);
    assert_eq!(query["code_challenge"].len(), 43);
    assert!(!query.contains_key("scope"));
}

#[tokio::test]
async fn starting_new_oauth_attempt_replaces_previous_attempt() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;
    let (cookie, first_url) = app.begin_github_login().await;
    let (cookie, second_url) = app.begin_github_login_with_cookie(Some(&cookie)).await;
    let first_state = query_parameters(&first_url)["state"].clone();
    let second_state = query_parameters(&second_url)["state"].clone();
    assert_ne!(first_state, second_state);
    register_profile(&app, "valid-code", "700", "latest", None);

    let response = app
        .get(&callback_uri("valid-code", &first_state), Some(&cookie))
        .await;
    let body = callback_body(response).await;
    assert!(body.contains("couldn’t complete GitHub sign-in"));
}

#[tokio::test]
async fn public_signup_ignores_blank_display_name() {
    let app = TestApp::with_signup_mode(SignupMode::Public).await;

    let response = app
        .github_callback_response("800", "fallback-login", Some("  \t "))
        .await;

    assert_redirect(&response, "/");
    let name: String = sqlx::query_scalar("SELECT name FROM users WHERE github_user_id = '800'")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(name, "fallback-login");
}

#[tokio::test]
async fn login_page_only_offers_github_even_with_an_unlinked_user() {
    let app = TestApp::new().await;
    interne::connection_tokens::issue_invitation(&app.db, "Invited", chrono::Utc::now())
        .await
        .unwrap();

    let response = app.get("/login", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_string(response).await;
    assert!(body.contains("href=\"/auth/github\">Continue with GitHub"));
    assert!(!body.contains("<form"));
}
