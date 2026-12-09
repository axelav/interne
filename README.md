# Interne

Spaced repetition for websites. Track URLs you want to revisit periodically, mark them read, see them again when they're due.

New links default to a one-week revisit interval. Choose a shorter or longer interval in the Add Link form.

When adding or editing a link, type in any comma-separated segment of the Tags
field to find matching tags from your own links. Tags already in another
segment are not suggested, and an exact match appears first. Click a suggestion
or use ↑/↓ and Enter to select it. Escape closes the list without changing the tags.

## Stack

- **Rust 1.94 + Axum** — language and web framework
- **SQLite** via sqlx 0.9 — async database access
- **Askama** — type-safe Jinja2-style HTML templates
- **htmx** — partial page updates without custom JS
- **Docker** — multi-stage build for deployment

## Suggested link details

On Add Link, **Suggest details** reads the page title directly. If you also need
a bookmark note or tags, Interne sends a short public-page excerpt to OpenAI.
Only tag suggestions include names from your own saved links. Interne suggests
up to four tags, preferring existing labels but allowing new ones. It omits hidden elements,
closed panel bodies, datalists, struck-out or deleted text, fallback notices,
canvas, SVG graphics, and MathML formulas. In a named disclosure group, only
the first initially open panel contributes its body. Embedded resources are
not fetched; their contents are omitted without joining adjacent text. Interne
reads static shadow-root content but skips hosts that need slot assignment. It uses
image alternative text, native dropdown labels, and listbox rows. A one-row
multiple dropdown contributes a label only when exactly one option is selected.
Ruby text keeps the base spelling without its annotations; superscripts and subscripts
are marked explicitly.
If a script cannot fit, the excerpt drops the incomplete expression and marks
the cutoff with an ellipsis. Interne does not run page scripts or apply CSS.
Pasting or editing the URL does not fetch it.
Interne uses the page’s declared title and keeps the original link target,
even after a redirect.
For listings, **Suggest details** can also suggest a revisit interval from
dated posts on the page or from a public RSS or Atom feed associated with
that listing. It needs at least three distinct publication dates. An article
does not inherit the cadence of related posts, and calendar dates do not
count as publication dates. If an advertised feed is unusable, Interne can
try up to two more within the same time budget. RSS and Atom feed URLs also
work when pasted directly.
Without usable dates, the current interval stays as it is. Editing either the
duration or the unit protects both, and a suggestion never changes the link URL.
You can edit or clear any proposed field. Retrying replaces earlier suggestions,
including removing tags the new result no longer suggests. It keeps your edits
and any fields the retry failed to read. Only **Save** creates the link and
keeps the chosen interval and tags. If the HTML exceeds the markup limit,
Interne looks for a title and meta description near the start of the document
head. It offers whichever it can read without fetching the page again, sending
anything to OpenAI, or suggesting tags or a revisit interval. A refused page
request, timeout, or oversized download still fails. An unavailable feed
does not prevent other suggestions. You can always fill in the form and save
manually. Page and feed read failures log a category and, when the site
refuses the request, its HTTP status, without the URL, content, or your tags.

## Project Structure

```
src/
├── main.rs              # server + CLI entrypoint
├── lib.rs               # app builder (shared by server + tests)
├── auth.rs              # session auth, AuthUser extractor
├── cli.rs               # import, invitation, and recovery commands
├── db.rs                # connection pool + migrations
├── error.rs             # AppError type for route handlers
├── models/
│   ├── entry.rs         # Entry, Interval enum
│   ├── collection.rs    # Collection, CollectionMember
│   ├── user.rs          # User
│   └── visit.rs         # Visit
└── routes/
    ├── auth.rs          # GitHub sign-in, invitation, recovery, and logout
    ├── entries.rs       # CRUD, visit, availability logic
    ├── collections.rs   # CRUD, join/leave, member management
    ├── tags.rs          # tag cloud, per-tag entry views, and tag suggestions
    └── export.rs        # JSON export

templates/               # Askama HTML templates
static/                  # CSS, htmx, and tag autocomplete
migrations/              # SQLite schema
tests/                   # integration tests (TestApp + in-memory SQLite)
build.rs                 # static asset cache-busting hash
```

## Development

The server requires Rust 1.94 and a GitHub OAuth app. GitHub OAuth apps accept only
one configured callback URL, so create a separate app for local development with:

- Homepage URL: `http://127.0.0.1:3000`
- Authorization callback URL: `http://127.0.0.1:3000/auth/github/callback`
- Scopes: leave blank

Copy `.env.example` to `.env`, replace both GitHub credential placeholders, and
make these explicit local-only overrides:

```dotenv
PUBLIC_BASE_URL=http://127.0.0.1:3000
GITHUB_SIGNUP_MODE=closed
SECURE_COOKIES=false
```

`SECURE_COOKIES=false` is a local-only override for HTTP. Do not use it when the
site is served over HTTPS; `.env.example` and Compose default it to `true`. Start
the server with `cargo run`, then open
[http://127.0.0.1:3000](http://127.0.0.1:3000). A bare `cargo run` without
`GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET`, and `PUBLIC_BASE_URL` exits with a
configuration error.

Run the test suite:

```bash
cargo test
```

## CLI

```bash
interne                                   # start the web server
interne invite-user <name>                # create a user and invitation URL
interne reset-auth <user-id>              # reset auth and create a recovery URL
interne import <file.json> <user-id>      # import entries from legacy JSON
interne help                              # show usage
```

`invite-user` and `reset-auth` print URLs that expire after four hours, work once,
and must be sent to the intended person manually. Treat either URL as a secret.
`reset-auth` immediately logs out every session for that user and lets whoever
holds the recovery URL attach a different GitHub identity. Keep this command
available for emergency recovery.

The invitation and recovery commands require `PUBLIC_BASE_URL` but do not need the
GitHub client credentials. The web server requires the complete OAuth
configuration.

## Deployment

Register the production GitHub OAuth app with exactly these values:

- Homepage URL: `https://interne.honkytonk.in`
- Authorization callback URL: `https://interne.honkytonk.in/auth/github/callback`
- Scopes: leave blank

Set the OAuth variables below in the deployment environment, store
`GITHUB_CLIENT_SECRET` in the deployment's existing secret mechanism, and then run
`docker compose up -d`. Compose passes the variables through substitution; no real
credential belongs in this repository. Compose refuses to render without the
client ID, client secret, and public base URL; secure cookies default to `true`.
The multi-stage image stores SQLite in the mounted `./data/` directory. Configure
the reverse proxy for port 3000. Never set `SECURE_COOKIES=false` in production.

Configure every proxy, CDN, and log destination to log request paths without
query strings. The first request to `/recover?token=…` does not consume the
token, so a full URL in a log is a usable credential. Before issuing real links,
send a non-secret canary through the deployed stack:

```bash
canary="INTERNE_QUERY_CANARY_$(openssl rand -hex 12)"
curl -sS -o /dev/null "https://interne.honkytonk.in/recover?token=${canary}"
```

Check the application, proxy, CDN, and shipped logs for that request. Any request
log entry should show `/recover` without the query string; the canary must not
appear anywhere. Fix any leak and recheck with a new canary before issuing links.

Outbound GitHub HTTPS uses reqwest's embedded WebPKI roots, not the operating
system CA store. The eMudhra incident fixes are locked at `rustls-webpki 0.103.16`
and `webpki-roots 1.0.10`; rebuild and redeploy after updating these dependencies.
Updating `ca-certificates` alone does not fix an older application binary.

## Environment

| Variable | Default | Description |
|---|---|---|
| `DATABASE_URL` | `sqlite:data/interne.db` | SQLite database path |
| `GITHUB_CLIENT_ID` | required | GitHub OAuth app client ID |
| `GITHUB_CLIENT_SECRET` | required | GitHub OAuth app client secret; never commit it |
| `PUBLIC_BASE_URL` | required | Public origin used to build callbacks and connection URLs |
| `OPENAI_API_KEY` | unset | Optional instance-wide key for Add Link descriptions. Unset or blank disables suggestions. |
| `GITHUB_SIGNUP_MODE` | `closed` | `closed` rejects unknown identities; `public` creates users |
| `SECURE_COOKIES` | `true` | Set to `false` only for local HTTP development |
| `RUST_LOG` | `info` | Tracing filter, such as `info` or `interne=debug`; invalid filters stop startup. HTML parser logs are suppressed so diagnostics don't include raw page contents. |

In closed mode, an unknown GitHub user sees exactly: “Access isn’t open yet. Email
webmaster@honkytonk.in for an invite.” Create their account and URL with
`interne invite-user "Name"`. To open registration, set
`GITHUB_SIGNUP_MODE=public` and restart; no schema or code change is needed.

To enable suggestions, set `OPENAI_API_KEY` in the server environment (or local
`.env`) and restart Interne. For Compose, supply it through the deployment’s
existing secret mechanism as an environment variable. The key stays on the
server. Interne uses OpenAI’s Responses API (`gpt-4.1-mini`) with response storage
disabled. When suggesting tags it includes up to 100 of the reader’s most-used
short tag names. It does not send the pasted URL as a separate field, other saved
links, visit history, or tag names used only by other readers.

Every signed-in reader can use the shared OpenAI key through suggestions. Before
enabling suggestions with public signup, set request limits for
`POST /entries/suggest` at the reverse proxy and configure OpenAI project usage
alerts and rate limits. Neither public signup nor suggestions is enabled by
default.

## Production rollout

Back up the SQLite database before upgrading. The migration that removes user
invite codes also makes the previous application version incompatible with the
upgraded database. The [original GitHub authentication rollout runbook](docs/github-auth-production-rollout.md)
is a historical record of the transition, not the procedure for new deployments.

Existing users sign in directly with GitHub. If an account still needs a GitHub
identity, use `interne reset-auth <user-id>` and send the recovery URL privately.

## Data Model

- **users** — GitHub identity and session revocation version; no passwords
- **entries** — URLs with title, description, duration/interval for spaced repetition
- **visits** — full history of entry views per user
- **collections** — shared groups of entries with invite codes
- **collection_members** — join table for collection membership
- **tags** / **entry_tags** — tagging system for entries
