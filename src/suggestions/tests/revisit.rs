use std::net::SocketAddr;

use axum::response::IntoResponse;

use super::*;

pub(super) fn page(kind: &str, addr: SocketAddr) -> Html<String> {
    let head = match kind {
        "frequent" | "undated" | "calendar" => String::new(),
        "base" => r#"<base href="/cadence/base/"><link rel="alternate" type="application/atom+xml" href="feed">"#.into(),
        "essay" => r#"<link rel="alternate" type="application/rss+xml" href="sporadic/feed">"#.into(),
        "marked-essay" => r#"<meta property="og:type" content="article"><link rel="alternate" type="application/rss+xml" href="sporadic/feed">"#.into(),
        "private" => format!(r#"<link rel="alternate" type="application/rss+xml" href="http://{addr}/private">"#),
        "private-dns" => format!(r#"<link rel="alternate" type="application/rss+xml" href="http://localhost:{}/private">"#, addr.port()),
        "credentials" => format!(r#"<link rel="alternate" type="application/rss+xml" href="http://reader:secret@public.example:{}/private">"#, addr.port()),
        _ => format!(r#"<link rel="alternate" type="application/atom+xml" href="{kind}/feed">"#),
    };
    let essay = match kind {
        "related-essay" => {
            "<div><article><h1>One essay</h1><p>The post in full.</p></article></div>"
        }
        "self-linked-essay" => {
            "<article><h1><a href='/cadence/self-linked-essay'>One essay</a></h1><p>The post in full.</p></article>"
        }
        _ => "",
    };
    let posts = match kind {
        "frequent" | "related-essay" | "self-linked-essay" => {
            concat!(
                "<article><h2><a href='/posts/one'>First</a></h2><time datetime='2024-05-01'>May 1</time></article>",
                "<article><h2><a href='/posts/two'>Second</a></h2><time datetime='2024-05-03'>May 3</time></article>",
                "<article><h2><a href='/posts/three'>Third</a></h2><time datetime='2024-05-05'>May 5</time></article>",
            )
        }
        "calendar" => concat!(
            "<ul><li><a href='/events/one'>First event</a><time itemprop='startDate' datetime='2024-05-01'>May 1</time></li>",
            "<li><a href='/events/two'>Second event</a><time itemprop='startDate' datetime='2024-05-03'>May 3</time></li>",
            "<li><a href='/events/three'>Third event</a><time itemprop='startDate' datetime='2024-05-05'>May 5</time></li></ul>",
        ),
        _ => "",
    };
    Html(format!(
        "<head><title>Field journal: {kind}</title>{head}</head><main><p>Notes on coastal plants.</p>{essay}{posts}</main>"
    ))
}

pub(super) fn feed(kind: &str, addr: SocketAddr) -> Response {
    match kind {
        "sporadic" => (
            [(header::CONTENT_TYPE, "application/rss+xml")],
            concat!(
                "<rss version='2.0'><channel><title>Field journal</title><link>/cadence/sporadic</link>",
                "<item><link>/posts/one</link><pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item>",
                "<item><link>/posts/two</link><pubDate>Wed, 01 May 2024 00:00:00 GMT</pubDate></item>",
                "<item><link>/posts/three</link><pubDate>Sun, 01 Sep 2024 00:00:00 GMT</pubDate></item>",
                "</channel></rss>",
            ),
        )
            .into_response(),
        "comments" => (
            [(header::CONTENT_TYPE, "application/rss+xml")],
            concat!(
                "<rss version='2.0'><channel><title>Comments for Field journal</title><link>/cadence/comments</link>",
                "<item><link>/posts/one#comment-3</link><pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item>",
                "<item><link>/posts/two#comment-2</link><pubDate>Wed, 01 May 2024 00:00:00 GMT</pubDate></item>",
                "<item><link>/posts/three#comment-1</link><pubDate>Sun, 01 Sep 2024 00:00:00 GMT</pubDate></item>",
                "</channel></rss>",
            ),
        )
            .into_response(),
        "long-title" => (
            [(header::CONTENT_TYPE, "application/atom+xml")],
            format!(
                "<feed xmlns='http://www.w3.org/2005/Atom'><title>{}</title></feed>",
                "é".repeat(251)
            ),
        )
            .into_response(),
        "atom" | "base" | "unreliable" => {
            let date = if kind == "unreliable" { "updated" } else { "published" };
            let mut body = format!(
                "<feed xmlns='http://www.w3.org/2005/Atom'><title>Field journal</title><link href='/cadence/{kind}'/>"
            );
            for (post, day) in [("one", 1), ("two", 3), ("three", 5)] {
                body.push_str(&format!(
                    "<entry><link href='/posts/{post}'/><{date}>2024-05-{day:02}T00:00:00Z</{date}></entry>"
                ));
            }
            body.push_str("</feed>");
            ([(header::CONTENT_TYPE, "application/atom+xml")], body).into_response()
        }
        "redirect" => Redirect::temporary(&format!("http://{addr}/private")).into_response(),
        "oversized" => (
            [(header::CONTENT_TYPE, "application/rss+xml")],
            " ".repeat(513 * 1024),
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::test]
async fn suggests_revisit_intervals_only_from_the_links_own_publication_history() {
    let fixture = Fixture::new().await;
    for (path, expected) in [
        (
            "/cadence/frequent",
            json!({"duration": 2, "interval": "days"}),
        ),
        (
            "/cadence/sporadic",
            json!({"duration": 4, "interval": "months"}),
        ),
        ("/cadence/atom", json!({"duration": 2, "interval": "days"})),
        ("/cadence/base", json!({"duration": 2, "interval": "days"})),
        (
            "/cadence/sporadic/feed",
            json!({"duration": 4, "interval": "months"}),
        ),
        ("/cadence/essay", Value::Null),
        ("/cadence/unreliable", Value::Null),
        ("/cadence/undated", Value::Null),
        ("/cadence/unavailable", Value::Null),
        ("/cadence/related-essay", Value::Null),
        ("/cadence/self-linked-essay", Value::Null),
        ("/cadence/calendar", Value::Null),
        ("/cadence/comments", Value::Null),
    ] {
        let details = fixture.details(path).await;
        assert_eq!(details["revisit"], expected, "{path}");
        assert!(details["title"].is_string(), "{path}");
        if !path.ends_with("/feed") {
            assert_eq!(details["description"], DESCRIPTION, "{path}");
            assert_eq!(details["tags"], json!(["cycling"]), "{path}");
        }
    }
    assert!(!fixture.get("/all").await.contains(&fixture.origin));
}

#[tokio::test]
async fn feed_requests_use_the_public_page_policy_and_respect_field_eligibility() {
    let fixture = Fixture::new().await;
    for kind in [
        "marked-essay",
        "private",
        "private-dns",
        "credentials",
        "redirect",
        "oversized",
    ] {
        let details = fixture.details(&format!("/cadence/{kind}")).await;
        assert!(details["revisit"].is_null(), "{kind}");
        assert_eq!(details["title"], format!("Field journal: {kind}"));
        assert_eq!(details["description"], DESCRIPTION, "{kind}");
    }
    for (path, expected_title) in [
        ("/cadence/sporadic", json!("Field journal: sporadic")),
        ("/cadence/sporadic/feed", json!("Field journal")),
        ("/cadence/long-title/feed", Value::Null),
    ] {
        let url = format!("{}{path}", fixture.origin);
        let response = fixture
            .suggest_fields(
                &url,
                true,
                json!({"title": true, "description": false, "tags": false, "revisit": false}),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let details: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(details["title"], expected_title, "{path}");
        assert!(details["revisit"].is_null(), "{path}");
    }
    let pages = fixture.upstream.pages.lock().unwrap();
    assert_eq!(
        pages
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        [
            "feed:redirect",
            "feed:oversized",
            "feed:sporadic",
            "feed:long-title"
        ],
    );
    assert!(pages.iter().all(|(_, headers)| {
        !headers.contains_key(header::AUTHORIZATION) && !headers.contains_key(header::COOKIE)
    }));
}
