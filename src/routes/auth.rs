use std::collections::HashSet;

use askama::Template;
use axum::{
    Router,
    extract::{RawQuery, State},
    response::{Html, IntoResponse, Redirect},
    routing::{get, post},
};
use tower_sessions::Session;

use crate::AppState;
use crate::auth::{
    OAuthAttempt, OAuthPurpose, PendingConnection, get_pending_connection, login_user, logout_user,
    store_connection_claim, store_oauth_attempt, store_pending_connection, take_connection_claim,
    take_oauth_attempt, take_pending_connection,
};
use crate::config::SignupMode;
use crate::connection_tokens::{
    ConnectionPurpose, ConnectionTokenError, consume_and_link, validate_claim, validate_token,
};
use crate::error::AppError;
use crate::models::User;

const GITHUB_SIGN_IN_ERROR: &str =
    "We couldn’t complete GitHub sign-in. Please return to login and try again.";
const GITHUB_RESTART_ERROR: &str = "We couldn’t complete GitHub sign-in. If you started from an invitation or recovery link, reopen the original link to try again. Otherwise, return to login and try again.";
const GITHUB_IDENTITY_IN_USE_ERROR: &str = "That GitHub account is already connected to another Interne account. Please return to login and try another account.";
const CONNECTION_TOKEN_ERROR: &str =
    "This invitation or recovery link is invalid or expired. Please request a new link.";
const CONNECTION_RESTART_ERROR: &str = "We couldn’t complete this connection. To try again, reopen the original invitation or recovery link.";
const CLOSED_SIGNUP_ERROR: &str =
    "Access isn’t open yet. Email webmaster@honkytonk.in for an invite.";

#[derive(Template)]
#[template(path = "login.html")]
struct LoginTemplate {
    static_hash: &'static str,
    user: Option<User>,
}

#[derive(Template)]
#[template(path = "auth_error.html")]
struct AuthErrorTemplate<'a> {
    message: &'a str,
    static_hash: &'static str,
    user: Option<User>,
}

#[derive(Template)]
#[template(path = "github_confirm.html")]
struct GitHubConfirmTemplate<'a> {
    github_login: &'a str,
    action_label: &'a str,
    static_hash: &'static str,
    user: Option<User>,
}

struct GitHubCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    provider_error: bool,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/recover", get(recovery_entry))
        .route("/login", get(login_page))
        .route("/auth/github", get(github_login_start))
        .route("/auth/github/recover", get(github_recovery_start))
        .route("/auth/github/callback", get(github_callback))
        .route(
            "/auth/github/confirm",
            get(github_confirm_page).post(github_confirm_submit),
        )
        .route("/logout", post(logout))
}

async fn recovery_entry(
    State(state): State<AppState>,
    session: Session,
    RawQuery(raw_query): RawQuery,
) -> Result<impl IntoResponse, AppError> {
    let Some(plaintext_token) = parse_recovery_token(raw_query.as_deref()) else {
        return render_auth_error(CONNECTION_TOKEN_ERROR);
    };
    let claim = match validate_token(&state.db, &plaintext_token, chrono::Utc::now()).await {
        Ok(claim) => claim,
        Err(error) => {
            log_connection_token_failure("connection token validation failed", &error);
            return render_auth_error(CONNECTION_TOKEN_ERROR);
        }
    };
    store_connection_claim(&session, &claim).await?;
    Ok(Redirect::to("/auth/github/recover").into_response())
}

async fn github_recovery_start(
    State(state): State<AppState>,
    session: Session,
) -> Result<impl IntoResponse, AppError> {
    let Some(claim) = take_connection_claim(&session).await? else {
        return render_auth_error(CONNECTION_TOKEN_ERROR);
    };
    match validate_claim(&state.db, &claim, chrono::Utc::now()).await {
        Ok(()) => {}
        Err(error) => {
            log_connection_token_failure("connection claim revalidation failed", &error);
            return render_auth_error(CONNECTION_TOKEN_ERROR);
        }
    }

    let attempt = OAuthAttempt::new(OAuthPurpose::ConnectionToken(claim), chrono::Utc::now());
    store_oauth_attempt(&session, &attempt).await?;
    let callback_url = github_callback_url(&state);
    let authorization_url = match state.auth.github.authorization_url(
        &callback_url,
        &attempt.state,
        &attempt.pkce_challenge(),
    ) {
        Ok(url) => url,
        Err(error) => {
            log_github_failure("recovery authorization URL creation failed", error);
            return render_auth_error(CONNECTION_TOKEN_ERROR);
        }
    };

    Ok(Redirect::to(authorization_url.as_str()).into_response())
}

async fn login_page() -> Result<impl IntoResponse, AppError> {
    let template = LoginTemplate {
        static_hash: crate::STATIC_HASH,
        user: None,
    };
    Ok(Html(template.render()?))
}

async fn github_login_start(
    State(state): State<AppState>,
    session: Session,
) -> Result<impl IntoResponse, AppError> {
    let attempt = OAuthAttempt::new(OAuthPurpose::Login, chrono::Utc::now());
    store_oauth_attempt(&session, &attempt).await?;
    let callback_url = github_callback_url(&state);
    let authorization_url = match state.auth.github.authorization_url(
        &callback_url,
        &attempt.state,
        &attempt.pkce_challenge(),
    ) {
        Ok(url) => url,
        Err(error) => {
            log_github_failure("login authorization URL creation failed", error);
            return render_auth_error(GITHUB_SIGN_IN_ERROR);
        }
    };

    Ok(Redirect::to(authorization_url.as_str()).into_response())
}

async fn github_callback(
    State(state): State<AppState>,
    session: Session,
    RawQuery(raw_query): RawQuery,
) -> Result<impl IntoResponse, AppError> {
    let Some(attempt) = take_oauth_attempt(&session).await? else {
        return render_auth_error(GITHUB_RESTART_ERROR);
    };
    let Some(query) = parse_github_callback_query(raw_query.as_deref()) else {
        return render_auth_error(GITHUB_RESTART_ERROR);
    };
    if query.state.as_deref() != Some(attempt.state.as_str())
        || attempt.expires_at <= chrono::Utc::now().timestamp()
    {
        return render_auth_error(GITHUB_RESTART_ERROR);
    }
    let callback_error = match &attempt.purpose {
        OAuthPurpose::Login => GITHUB_SIGN_IN_ERROR,
        OAuthPurpose::ConnectionToken(_) => CONNECTION_TOKEN_ERROR,
    };
    if let OAuthPurpose::ConnectionToken(claim) = &attempt.purpose {
        match validate_claim(&state.db, claim, chrono::Utc::now()).await {
            Ok(()) => {}
            Err(error) => {
                log_connection_token_failure("OAuth connection claim revalidation failed", &error);
                return render_auth_error(callback_error);
            }
        }
    }
    if query.provider_error {
        return render_auth_error(callback_error);
    }
    let Some(code) = query.code.as_deref().filter(|code| !code.is_empty()) else {
        return render_auth_error(callback_error);
    };

    let profile = match state
        .auth
        .github
        .exchange_code(&github_callback_url(&state), code, &attempt.pkce_verifier)
        .await
    {
        Ok(profile) => profile,
        Err(error) => {
            log_github_failure("OAuth callback exchange failed", error);
            return render_auth_error(callback_error);
        }
    };

    match attempt.purpose {
        OAuthPurpose::Login => complete_github_login(&state, &session, profile).await,
        OAuthPurpose::ConnectionToken(claim) => {
            let pending = PendingConnection::new(claim, profile, chrono::Utc::now());
            store_pending_connection(&session, &pending).await?;
            Ok(Redirect::to("/auth/github/confirm").into_response())
        }
    }
}

async fn complete_github_login(
    state: &AppState,
    session: &Session,
    profile: crate::github::GitHubProfile,
) -> Result<axum::response::Response, AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query("UPDATE users SET github_login = ?, updated_at = ? WHERE github_user_id = ?")
        .bind(&profile.login)
        .bind(&now)
        .bind(&profile.user_id)
        .execute(&state.db)
        .await?;

    let mut user: Option<User> = sqlx::query_as("SELECT * FROM users WHERE github_user_id = ?")
        .bind(&profile.user_id)
        .fetch_optional(&state.db)
        .await?;

    if user.is_none() {
        if state.auth.config.signup_mode == SignupMode::Closed {
            return render_auth_error(CLOSED_SIGNUP_ERROR);
        }

        let user_id = uuid::Uuid::new_v4().to_string();
        let display_name = profile
            .name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&profile.login);
        sqlx::query(
            "INSERT INTO users (\
                 id, name, github_user_id, github_login, created_at, updated_at\
             ) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(github_user_id) DO NOTHING",
        )
        .bind(&user_id)
        .bind(display_name)
        .bind(&profile.user_id)
        .bind(&profile.login)
        .bind(&now)
        .bind(&now)
        .execute(&state.db)
        .await?;

        user = sqlx::query_as("SELECT * FROM users WHERE github_user_id = ?")
            .bind(&profile.user_id)
            .fetch_optional(&state.db)
            .await?;
    }

    let Some(user) = user else {
        return render_auth_error(GITHUB_SIGN_IN_ERROR);
    };
    session.flush().await?;
    session.cycle_id().await?;
    login_user(session, &user).await?;
    Ok(Redirect::to("/").into_response())
}

async fn github_confirm_page(
    State(state): State<AppState>,
    session: Session,
) -> Result<impl IntoResponse, AppError> {
    let Some(pending) = get_pending_connection(&session).await? else {
        return render_auth_error(CONNECTION_RESTART_ERROR);
    };
    if let Err(message) = validate_pending_connection(&state, &pending).await {
        take_pending_connection(&session).await?;
        return render_auth_error(message);
    }

    let template = GitHubConfirmTemplate {
        github_login: &pending.github_profile.login,
        action_label: match pending.claim.purpose {
            ConnectionPurpose::Invite => "Accept invitation",
            ConnectionPurpose::Recovery => "Recover account",
        },
        static_hash: crate::STATIC_HASH,
        user: None,
    };
    Ok(Html(template.render()?).into_response())
}

async fn github_confirm_submit(
    State(state): State<AppState>,
    session: Session,
) -> Result<impl IntoResponse, AppError> {
    let Some(pending) = take_pending_connection(&session).await? else {
        return render_auth_error(CONNECTION_RESTART_ERROR);
    };
    if let Err(message) = validate_pending_connection(&state, &pending).await {
        return render_auth_error(message);
    }
    let user = match consume_and_link(
        &state.db,
        &pending.claim,
        &pending.github_profile,
        chrono::Utc::now(),
    )
    .await
    {
        Ok(user) => user,
        Err(ConnectionTokenError::GitHubIdentityInUse) => {
            return render_auth_error(GITHUB_IDENTITY_IN_USE_ERROR);
        }
        Err(error) => {
            log_connection_token_failure("connection token consumption failed", &error);
            return render_auth_error(CONNECTION_TOKEN_ERROR);
        }
    };
    session.flush().await?;
    session.cycle_id().await?;
    login_user(&session, &user).await?;
    Ok(Redirect::to("/").into_response())
}

async fn validate_pending_connection(
    state: &AppState,
    pending: &PendingConnection,
) -> Result<(), &'static str> {
    let now = chrono::Utc::now();
    validate_claim(&state.db, &pending.claim, now)
        .await
        .map_err(|error| {
            log_connection_token_failure("pending connection claim revalidation failed", &error);
            CONNECTION_TOKEN_ERROR
        })?;
    if pending.expires_at <= now.timestamp() {
        return Err(CONNECTION_RESTART_ERROR);
    }
    Ok(())
}

fn log_connection_token_failure(operation: &'static str, error: &ConnectionTokenError) {
    if matches!(error, ConnectionTokenError::Database(_)) {
        tracing::error!(operation, "connection token database operation failed");
    }
}

fn log_github_failure(operation: &'static str, error: crate::github::GitHubError) {
    tracing::error!(operation, stage = %error, "GitHub authentication operation failed");
}

fn parse_github_callback_query(raw_query: Option<&str>) -> Option<GitHubCallbackQuery> {
    let raw_query = raw_query?;
    if !has_valid_percent_encoding(raw_query) {
        return None;
    }

    let mut seen_keys = HashSet::new();
    let mut query = GitHubCallbackQuery {
        code: None,
        state: None,
        provider_error: false,
    };
    for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        if key.contains('\u{fffd}')
            || value.contains('\u{fffd}')
            || !seen_keys.insert(key.to_string())
        {
            return None;
        }
        match key.as_ref() {
            "code" => query.code = Some(value.into_owned()),
            "state" => query.state = Some(value.into_owned()),
            "error" => query.provider_error = true,
            _ => {}
        }
    }

    Some(query)
}

fn has_valid_percent_encoding(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit()
            {
                return false;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    true
}

fn parse_recovery_token(raw_query: Option<&str>) -> Option<String> {
    let raw_query = raw_query?;
    if !has_valid_percent_encoding(raw_query) {
        return None;
    }

    let mut token = None;
    let mut seen_keys = HashSet::new();
    for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        if key.contains('\u{fffd}')
            || value.contains('\u{fffd}')
            || !seen_keys.insert(key.to_string())
        {
            return None;
        }
        if key == "token" {
            token = Some(value.into_owned());
        }
    }
    token
}

fn github_callback_url(state: &AppState) -> url::Url {
    state
        .auth
        .config
        .public_base_url
        .join("auth/github/callback")
        .expect("validated public base URL should accept an OAuth callback path")
}

fn render_auth_error(message: &str) -> Result<axum::response::Response, AppError> {
    let template = AuthErrorTemplate {
        message,
        static_hash: crate::STATIC_HASH,
        user: None,
    };
    Ok(Html(template.render()?).into_response())
}

async fn logout(session: Session) -> Result<impl IntoResponse, AppError> {
    logout_user(&session).await?;
    Ok(Redirect::to("/login"))
}
