use askama::Template;
use axum::{
    Form, Router,
    extract::{Path, State},
    http::header,
    response::{Html, IntoResponse},
    routing::{get, post},
};
use chrono::Utc;
use serde::Deserialize;
use sqlx::types::Json;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::AppError;
use crate::models::User;
use crate::routes::entries::{EntryView, EntryWithCount, build_entry_view};

#[derive(Deserialize)]
struct TagSearchParams {
    q: Option<String>,
    exclude: Option<String>,
}

#[derive(Template)]
#[template(path = "tags/suggestions.html")]
struct TagSuggestions {
    names: Vec<String>,
}

struct TagWithCount {
    name: String,
    count: i64,
}

struct TagCloudItem {
    name: String,
    count: i64,
    font_size: String,
    color: String,
}

#[derive(Template)]
#[template(path = "tags/list.html")]
struct TagListTemplate {
    tags: Vec<TagCloudItem>,
    static_hash: &'static str,
    user: Option<User>,
}

#[derive(Template)]
#[template(path = "tags/show.html")]
struct TagShowTemplate {
    tag_name: String,
    entry_count: usize,
    entries: Vec<EntryView>,
    static_hash: &'static str,
    user: Option<User>,
}

fn build_tag_cloud(tags: Vec<TagWithCount>) -> Vec<TagCloudItem> {
    if tags.is_empty() {
        return vec![];
    }

    let max_count = tags.iter().map(|t| t.count).max().unwrap_or(1) as f64;
    let min_count = tags.iter().map(|t| t.count).min().unwrap_or(1) as f64;

    // Size range: 0.75rem to 2.5rem
    let min_size: f64 = 0.75;
    let max_size: f64 = 2.5;

    // Cool color palette: steel blue (low) to deep indigo (high)
    // HSL: hue 210 (blue) -> 260 (indigo), saturation 45-55%, lightness 55% -> 35%
    let min_hue: f64 = 210.0;
    let max_hue: f64 = 260.0;
    let min_sat: f64 = 45.0;
    let max_sat: f64 = 55.0;
    let max_light: f64 = 55.0; // steel blue for low count
    let min_light: f64 = 35.0; // deep indigo for high count

    tags.into_iter()
        .map(|tag| {
            // Logarithmic scaling
            let ratio = if max_count == min_count {
                0.5
            } else {
                let log_count = (tag.count as f64).ln();
                let log_min = min_count.ln();
                let log_max = max_count.ln();
                if log_max == log_min {
                    0.5
                } else {
                    (log_count - log_min) / (log_max - log_min)
                }
            };

            let font_size = min_size + ratio * (max_size - min_size);
            let hue = min_hue + ratio * (max_hue - min_hue);
            let sat = min_sat + ratio * (max_sat - min_sat);
            let light = max_light - ratio * (max_light - min_light); // inverted: high count = low lightness

            TagCloudItem {
                name: tag.name,
                count: tag.count,
                font_size: format!("{:.2}rem", font_size),
                color: format!("hsl({:.0}, {:.0}%, {:.0}%)", hue, sat, light),
            }
        })
        .collect()
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tags", get(list_tags))
        .route("/tags/{name}", get(show_tag))
        .route("/api/tags/search", post(search_tags))
}

async fn list_tags(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> Result<impl IntoResponse, AppError> {
    let tags: Vec<(String, i64)> = sqlx::query_as(
        r#"
        SELECT t.name, COUNT(et.entry_id) as count
        FROM tags t
        JOIN entry_tags et ON et.tag_id = t.id
        JOIN entries e ON e.id = et.entry_id
        WHERE e.user_id = ?
        GROUP BY t.id
        ORDER BY t.name ASC
        "#,
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let tag_counts: Vec<TagWithCount> = tags
        .into_iter()
        .map(|(name, count)| TagWithCount { name, count })
        .collect();

    let cloud_items = build_tag_cloud(tag_counts);

    let template = TagListTemplate {
        tags: cloud_items,
        static_hash: crate::STATIC_HASH,
        user: Some(user),
    };
    Ok(Html(template.render()?))
}

async fn show_tag(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(name): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let rows: Vec<EntryWithCount> = sqlx::query_as(
        r#"
        SELECT e.*, COUNT(v.id) as visit_count
        FROM entries e
        JOIN entry_tags et ON et.entry_id = e.id
        JOIN tags t ON t.id = et.tag_id
        LEFT JOIN visits v ON v.entry_id = e.id
        WHERE t.name = ? AND e.user_id = ?
        GROUP BY e.id
        ORDER BY e.dismissed_at DESC NULLS FIRST
        "#,
    )
    .bind(&name)
    .bind(&user.id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let now = Utc::now();
    let entries: Vec<EntryView> = rows
        .into_iter()
        .map(|r| {
            let (entry, count) = r.into_entry_and_count();
            build_entry_view(entry, count, vec![name.clone()], now)
        })
        .collect();

    let entry_count = entries.len();

    let template = TagShowTemplate {
        tag_name: name,
        entry_count,
        entries,
        static_hash: crate::STATIC_HASH,
        user: Some(user),
    };
    Ok(Html(template.render()?))
}

async fn search_tags(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Form(params): Form<TagSearchParams>,
) -> Result<impl IntoResponse, AppError> {
    let prefix = params.q.as_deref().unwrap_or("").trim().to_lowercase();
    let html = if prefix.is_empty() {
        String::new()
    } else {
        let excluded: Vec<_> = params
            .exclude
            .iter()
            .flat_map(|tags| tags.split(','))
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_lowercase)
            .collect();
        let excluded = (!excluded.is_empty()).then_some(Json(excluded));

        let names = sqlx::query_scalar(
            r#"
            SELECT DISTINCT t.name
            FROM tags t
            JOIN entry_tags et ON et.tag_id = t.id
            JOIN entries e ON e.id = et.entry_id
            WHERE e.user_id = ?1
              -- Lowercasing a Greek prefix can turn its last sigma into final sigma.
              AND instr(replace(t.name, 'ς', 'σ'), replace(?2, 'ς', 'σ')) = 1
              -- Only names representable in the single-line, comma-separated field.
              AND instr(t.name, ',') = 0
              AND instr(t.name, char(0)) = 0
              AND instr(t.name, char(10)) = 0
              AND instr(t.name, char(13)) = 0
              AND t.name NOT IN (SELECT value FROM json_each(?3))
            ORDER BY (t.name = ?2) DESC, t.name
            LIMIT 10
            "#,
        )
        .bind(&user.id)
        .bind(&prefix)
        .bind(excluded)
        .fetch_all(&state.db)
        .await?;

        TagSuggestions { names }.render()?
    };

    Ok(([(header::CACHE_CONTROL, "private, no-store")], Html(html)))
}
