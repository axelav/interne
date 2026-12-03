use std::net::SocketAddr;

use axum::response::IntoResponse;

use super::*;

fn article_cards(heading: &str) -> String {
    [(1, "one"), (3, "two"), (5, "three")]
        .into_iter()
        .map(|(day, post)| {
            let title = match heading {
                "wrapped" => format!("<a href='/posts/{post}'><h1>{post}</h1></a>"),
                "unlinked" => format!(
                    "<h1>{post}</h1><a rel='bookmark' href='/posts/{post}'>Permalink</a>"
                ),
                _ => format!("<h2><a href='/posts/{post}'>{post}</a></h2>"),
            };
            let time = format!("<time datetime='2024-05-{day:02}'>May {day}</time>");
            if heading == "nested-date" {
                format!("<article>{title}<aside><a href='/related/{post}'>{time}</a></aside></article>")
            } else if heading == "nested-link" {
                format!("<article>{time}<aside><h2><a href='/related/{post}'>Related</a></h2></aside></article>")
            } else {
                format!("<article>{title}{time}</article>")
            }
        })
        .collect()
}

fn atom_with_dates(base: &str, feed_link: &str) -> String {
    let mut body = format!(
        "<feed xmlns='http://www.w3.org/2005/Atom' {base}><title>Field journal</title>{feed_link}"
    );
    for (post, day) in [("one", 1), ("two", 3), ("three", 5)] {
        body.push_str(&format!(
            "<entry xml:base='{post}/'><link xml:base='articles/' href='post'/><published>2024-05-{day:02}T00:00:00Z</published></entry>"
        ));
    }
    body.push_str("</feed>");
    body
}

pub(super) fn page(kind: &str, addr: SocketAddr) -> Html<String> {
    let head = match kind {
        "frequent" | "undated" | "calendar" | "plain-calendar" | "dated-post-list"
        | "wrapped" | "unlinked" | "nested-date" | "nested-link" => String::new(),
        "base" => r#"<base href="/cadence/base/"><link rel="alternate" type="application/atom+xml" href="feed">"#.into(),
        "multi-feed" => concat!(
            "<link rel='alternate' type='application/rss+xml' href='comments/feed'>",
            "<link rel='alternate' type='application/rss+xml' href='comments/feed#duplicate'>",
            "<link rel='alternate' type='application/atom+xml' href='multi-feed/feed'>",
            "<link rel='alternate' type='application/atom+xml' href='not-needed/feed'>",
        )
        .into(),
        "capped-feeds" => concat!(
            "<link rel='alternate' type='application/rss+xml' href='unavailable/feed'>",
            "<link rel='alternate' type='application/rss+xml' href='comments/feed'>",
            "<link rel='alternate' type='application/atom+xml' href='unreliable/feed'>",
            "<link rel='alternate' type='application/atom+xml' href='capped-feeds/feed'>",
        )
        .into(),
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
        "frequent" | "related-essay" | "self-linked-essay" => article_cards("linked"),
        "wrapped" | "unlinked" | "nested-date" | "nested-link" => article_cards(kind),
        "calendar" | "plain-calendar" | "dated-post-list" => {
            let field = match kind {
                "calendar" => "itemprop='startDate'",
                "dated-post-list" => "itemprop='datePublished'",
                _ => "",
            };
            let rows: String = [(1, "one"), (3, "two"), (5, "three")]
                .into_iter()
                .map(|(day, post)| format!(
                    "<li><a href='/items/{post}'>{post}</a><time {field} datetime='2024-05-{day:02}'>May {day}</time></li>"
                ))
                .collect();
            format!("<ul>{rows}</ul>")
        }
        _ => String::new(),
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
        "multi-feed" => (
            [(header::CONTENT_TYPE, "application/atom+xml")],
            atom_with_dates("", "<link href='/cadence/multi-feed'/>"),
        )
            .into_response(),
        "capped-feeds" => (
            [(header::CONTENT_TYPE, "application/atom+xml")],
            atom_with_dates("", "<link href='/cadence/capped-feeds'/>"),
        )
            .into_response(),
        "self-only" => (
            [(header::CONTENT_TYPE, "application/atom+xml")],
            atom_with_dates("", "<link rel='self' href='feed'/>"),
        )
            .into_response(),
        "xml-base" => (
            [(header::CONTENT_TYPE, "application/atom+xml")],
            atom_with_dates("xml:base='/cadence/xml-base/'", "<link xml:base='archive/' href='../'/>"),
        )
            .into_response(),
        "generic-xml" => (
            [(header::CONTENT_TYPE, "application/xml")],
            atom_with_dates("", "<link href='/cadence/generic-xml'/>"),
        )
            .into_response(),
        "not-feed" => (
            [(header::CONTENT_TYPE, "text/xml")],
            "<document><title>Not a feed</title></document>",
        )
            .into_response(),
        "utf16-le" | "utf16-be" => {
            let xml = format!(
                "<?xml version='1.0' encoding='UTF-16'?>{}",
                atom_with_dates("", &format!("<link href='/cadence/{kind}'/>"))
            );
            let mut bytes = Vec::with_capacity(2 + xml.len() * 2);
            bytes.extend(if kind == "utf16-le" { [0xff, 0xfe] } else { [0xfe, 0xff] });
            for unit in xml.encode_utf16() {
                bytes.extend(if kind == "utf16-le" { unit.to_le_bytes() } else { unit.to_be_bytes() });
            }
            ([(header::CONTENT_TYPE, "text/xml")], bytes).into_response()
        }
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
async fn dates_and_permalinks_must_describe_posts_on_the_requested_page() {
    let fixture = Fixture::new().await;
    for path in [
        "/cadence/self-linked-essay?utm_source=newsletter&fbclid=example",
        "/cadence/nested-date",
        "/cadence/nested-link",
        "/cadence/plain-calendar",
    ] {
        let details = fixture.details(path).await;
        assert!(details["revisit"].is_null(), "{path}: {details}");
        assert_eq!(details["description"], DESCRIPTION, "{path}");
    }
    for path in [
        "/cadence/wrapped",
        "/cadence/unlinked",
        "/cadence/dated-post-list",
        "/cadence/self-linked-essay?view=archive&utm_source=newsletter",
    ] {
        let details = fixture.details(path).await;
        assert_eq!(
            details["revisit"],
            json!({"duration": 2, "interval": "days"}),
            "{path}"
        );
    }
}

#[tokio::test]
async fn later_advertised_feeds_can_supply_history_without_fetching_duplicates_or_extras() {
    let fixture = Fixture::new().await;
    let details = fixture.details("/cadence/multi-feed").await;
    assert_eq!(
        details["revisit"],
        json!({"duration": 2, "interval": "days"})
    );
    let requests = fixture.upstream.pages.lock().unwrap();
    let paths: Vec<_> = requests.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["feed:comments", "feed:multi-feed"]);
}

#[tokio::test]
async fn unusable_feed_alternatives_do_not_add_unbounded_requests() {
    let fixture = Fixture::new().await;
    let details = fixture.details("/cadence/capped-feeds").await;
    assert!(details["revisit"].is_null());
    assert_eq!(details["description"], DESCRIPTION);
    let requests = fixture.upstream.pages.lock().unwrap();
    let paths: Vec<_> = requests.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(
        paths,
        ["feed:unavailable", "feed:comments", "feed:unreliable"]
    );
}

#[tokio::test]
async fn pasted_and_advertised_feeds_accept_valid_xml_without_treating_other_xml_as_feeds() {
    let fixture = Fixture::new().await;
    for path in [
        "/cadence/self-only/feed",
        "/cadence/xml-base",
        "/cadence/generic-xml/feed",
        "/cadence/utf16-le",
        "/cadence/utf16-le/feed",
        "/cadence/utf16-be/feed",
    ] {
        let details = fixture.details(path).await;
        assert_eq!(
            details["revisit"],
            json!({"duration": 2, "interval": "days"}),
            "{path}"
        );
        if path.ends_with("/feed") {
            assert_eq!(details["title"], "Field journal", "{path}");
        }
    }
    let details = fixture.details("/cadence/self-only").await;
    assert!(
        details["revisit"].is_null(),
        "an advertised feed still needs to identify the listing"
    );
    let response = fixture
        .suggest(&format!("{}/cadence/not-feed/feed", fixture.origin), true)
        .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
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
