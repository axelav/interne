use sqlx::{AssertSqlSafe, Connection, Row, SqliteConnection};

#[tokio::test]
async fn github_auth_migration_preserves_users_and_related_data() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../migrations/001_initial.sql"))
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../migrations/002_timestamps.sql"))
        .execute(&mut db)
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO users (id, name, invite_code, created_at, updated_at) VALUES ('u1', 'Axel', 'legacy', '2025-01-02T03:04:05+00:00', '2026-06-07T08:09:10+00:00')",
    )
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO entries (id, user_id, url, title, duration, interval) VALUES ('e1', 'u1', 'https://example.com', 'Example', 1, 'days')")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO visits (id, entry_id, user_id) VALUES ('v1', 'e1', 'u1')")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO collections (id, owner_id, name, invite_code) VALUES ('c1', 'u1', 'Reading', 'collection')")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO collection_members (collection_id, user_id) VALUES ('c1', 'u1')")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tags (id, name) VALUES ('t1', 'rust')")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO entry_tags (entry_id, tag_id) VALUES ('e1', 't1')")
        .execute(&mut db)
        .await
        .unwrap();

    sqlx::raw_sql(include_str!("../migrations/003_github_auth.sql"))
        .execute(&mut db)
        .await
        .unwrap();

    let user = sqlx::query(
        "SELECT invite_code, github_user_id, auth_version, created_at, updated_at FROM users WHERE id = 'u1'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        user.get::<Option<String>, _>("invite_code").as_deref(),
        Some("legacy")
    );
    assert_eq!(user.get::<Option<String>, _>("github_user_id"), None);
    assert_eq!(user.get::<i64, _>("auth_version"), 1);
    assert_eq!(
        user.get::<String, _>("created_at"),
        "2025-01-02T03:04:05+00:00"
    );
    assert_eq!(
        user.get::<String, _>("updated_at"),
        "2026-06-07T08:09:10+00:00"
    );

    for table in [
        "entries",
        "visits",
        "collections",
        "collection_members",
        "tags",
        "entry_tags",
    ] {
        let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(count, 1, "{table} rows must survive the users rebuild");
    }

    let violations = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert!(violations.is_empty());

    let foreign_keys_enabled: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(foreign_keys_enabled, 1);

    let orphan_result = sqlx::query(
        "INSERT INTO visits (id, entry_id, user_id) VALUES ('v-orphan', 'e1', 'missing-user')",
    )
    .execute(&mut db)
    .await;
    assert!(
        orphan_result.is_err(),
        "foreign keys must reject orphan rows"
    );
}

#[tokio::test]
async fn dropping_user_invite_codes_preserves_accounts_and_related_rows() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let migrator = sqlx::migrate!("./migrations");
    migrator.run_to(3, &mut db).await.unwrap();

    sqlx::raw_sql(
        "INSERT INTO users
            (id, name, email, invite_code, github_user_id, github_login, auth_version, created_at, updated_at)
         VALUES
            ('linked', 'Axel', 'axel@example.com', NULL, '321', 'axelav', 7, '2025-01-02T03:04:05Z', '2026-06-07T08:09:10Z'),
            ('legacy', 'Unlinked', NULL, 'legacy-code', NULL, NULL, 1, '2025-01-02T03:04:05Z', '2025-01-02T03:04:05Z');
         INSERT INTO collections (id, owner_id, name, invite_code, created_at, updated_at)
            VALUES ('collection', 'linked', 'Reading', 'collection-code', '2025-01-02T03:04:05Z', '2025-01-02T03:04:05Z');
         INSERT INTO collection_members (collection_id, user_id, joined_at)
            VALUES ('collection', 'legacy', '2025-01-02T03:04:05Z');
         INSERT INTO entries (id, user_id, collection_id, url, title, duration, interval, created_at, updated_at)
            VALUES ('entry', 'linked', 'collection', 'https://example.com', 'Example', 1, 'days', '2025-01-02T03:04:05Z', '2025-01-02T03:04:05Z');
         INSERT INTO visits (id, entry_id, user_id, visited_at)
            VALUES ('visit', 'entry', 'legacy', '2025-01-02T03:04:05Z');
         INSERT INTO tags (id, name, created_at) VALUES ('tag', 'rust', '2025-01-02T03:04:05Z');
         INSERT INTO entry_tags (entry_id, tag_id) VALUES ('entry', 'tag');
         INSERT INTO auth_connection_tokens (id, user_id, token_hash, purpose, created_at, expires_at)
            VALUES ('token', 'legacy', 'hash', 'recovery', '2026-06-07T08:09:10Z', '2026-06-07T12:09:10Z');",
    )
    .execute(&mut db)
    .await
    .unwrap();

    migrator.run(&mut db).await.unwrap();
    assert_user_invite_code_removed(&mut db).await;

    let users: Vec<interne::models::User> = sqlx::query_as("SELECT * FROM users ORDER BY id")
        .fetch_all(&mut db)
        .await
        .unwrap();
    let [legacy, linked] = users.as_slice() else {
        panic!("both user records must survive");
    };
    assert_eq!(legacy.id, "legacy");
    assert_eq!(legacy.name, "Unlinked");
    assert_eq!(legacy.github_user_id, None);
    assert_eq!(linked.id, "linked");
    assert_eq!(linked.name, "Axel");
    assert_eq!(linked.email.as_deref(), Some("axel@example.com"));
    assert_eq!(linked.github_user_id.as_deref(), Some("321"));
    assert_eq!(linked.github_login.as_deref(), Some("axelav"));
    assert_eq!(linked.auth_version, 7);
    assert_eq!(linked.created_at, "2025-01-02T03:04:05Z");
    assert_eq!(linked.updated_at, "2026-06-07T08:09:10Z");

    let data: (String, String, String, String, String) = sqlx::query_as(
        "SELECT e.url, c.invite_code, g.name, t.token_hash, t.expires_at
         FROM entries e
         JOIN collections c ON c.id = e.collection_id AND c.owner_id = e.user_id
         JOIN visits v ON v.entry_id = e.id
         JOIN collection_members m ON m.collection_id = c.id AND m.user_id = v.user_id
         JOIN entry_tags et ON et.entry_id = e.id
         JOIN tags g ON g.id = et.tag_id
         JOIN auth_connection_tokens t ON t.user_id = m.user_id
         WHERE e.user_id = 'linked' AND m.user_id = 'legacy'
           AND t.purpose = 'recovery' AND t.consumed_at IS NULL",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        data,
        (
            "https://example.com".into(),
            "collection-code".into(),
            "rust".into(),
            "hash".into(),
            "2026-06-07T12:09:10Z".into(),
        )
    );
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&mut db)
            .await
            .unwrap()
            .is_empty()
    );
    let duplicate_identity =
        sqlx::query("UPDATE users SET github_user_id = '321' WHERE id = 'legacy'")
            .execute(&mut db)
            .await
            .unwrap_err();
    assert!(
        duplicate_identity
            .as_database_error()
            .unwrap()
            .is_unique_violation()
    );
    let orphan_token =
        sqlx::query("UPDATE auth_connection_tokens SET user_id = 'missing' WHERE id = 'token'")
            .execute(&mut db)
            .await
            .unwrap_err();
    assert!(
        orphan_token
            .as_database_error()
            .unwrap()
            .is_foreign_key_violation()
    );
}

#[tokio::test]
async fn fresh_database_has_no_user_invite_code_column() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("./migrations").run(&mut db).await.unwrap();
    assert_user_invite_code_removed(&mut db).await;
}

async fn assert_user_invite_code_removed(db: &mut SqliteConnection) {
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('users')")
        .fetch_all(db)
        .await
        .unwrap();
    assert!(columns.iter().any(|name| name == "github_user_id"));
    assert!(!columns.iter().any(|name| name == "invite_code"));
}
