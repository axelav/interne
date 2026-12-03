use std::{collections::HashSet, sync::LazyLock, time::Instant};

use chrono::{DateTime, NaiveDate, Utc};
use roxmltree::{Document, Node, ParsingOptions};
use scraper::{ElementRef, Selector};
use serde::Serialize;
use url::Url;

use crate::models::entry::{Interval, MAX_TITLE_BYTES};

const MIN_POSTS: usize = 3;
const MAX_POSTS: usize = 64;
const MAX_FEED_NODES: u32 = 8192;
const ATOM: &str = "http://www.w3.org/2005/Atom";
const ATOM_THREAD: &str = "http://purl.org/syndication/thread/1.0";

#[derive(Serialize)]
pub(super) struct Revisit {
    duration: i64,
    interval: Interval,
}

pub(super) enum Evidence {
    History(Revisit),
    Advertised { feed: Url, listing: Url },
}

pub(super) fn feed_media_type(value: &[u8]) -> bool {
    [b"application/rss+xml".as_slice(), b"application/atom+xml"]
        .iter()
        .any(|mime| value.eq_ignore_ascii_case(mime))
}

pub(super) fn html(root: ElementRef<'_>, listing: Url, deadline: Instant) -> Option<Evidence> {
    static ARTICLE_PAGE: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse(concat!(
            "head > meta[property='og:type'][content='article' i], ",
            "head > meta[property='article:published_time']",
        ))
        .unwrap()
    });
    static ARTICLE_HEADING: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("article h1").unwrap());
    static POSTS: LazyLock<Selector> = LazyLock::new(|| Selector::parse("article, li").unwrap());
    static TIMES: LazyLock<Selector> = LazyLock::new(|| Selector::parse("time[datetime]").unwrap());
    static LINKS: LazyLock<Selector> = LazyLock::new(|| Selector::parse("a[href]").unwrap());
    static POST_LINK: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse(concat!(
            "a[rel~='bookmark' i][href], h1 a[href], h2 a[href], ",
            "h3 a[href], h4 a[href], h5 a[href], h6 a[href]",
        ))
        .unwrap()
    });
    static FEEDS: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("head > link[rel][type][href]").unwrap());
    static BASE: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("head > base[href]").unwrap());

    if root.select(&ARTICLE_PAGE).next().is_some() {
        return None;
    }
    let declared_base = root
        .select(&BASE)
        .next()
        .and_then(|element| element.attr("href"))
        .and_then(|href| listing.join(href).ok());
    let base = declared_base.as_ref().unwrap_or(&listing);
    // An essay's primary heading can be inside wrappers or link to its own
    // permalink. Its related cards don't make the page a publication listing.
    if root.select(&ARTICLE_HEADING).any(|heading| {
        let target = heading
            .select(&LINKS)
            .next()
            .and_then(|link| link.attr("href"));
        target.is_none_or(|href| base.join(href).is_ok_and(|url| same_page(&url, &listing)))
    }) {
        return None;
    }
    let mut history = History::new(&listing);
    for post in root.select(&POSTS) {
        if Instant::now() >= deadline {
            return None;
        }
        // A dated footnote, nested recommendation, or navigation item is not a post.
        if post.ancestors().any(|node| {
            node.value().is_fragment()
                || ElementRef::wrap(node).is_some_and(|ancestor| {
                    matches!(
                        ancestor.value().name(),
                        "article" | "li" | "aside" | "nav" | "footer"
                    ) || ancestor.attr("hidden").is_some()
                })
        }) || post.attr("hidden").is_some()
        {
            continue;
        }
        let mut times = post.select(&TIMES).filter(|time| {
            time.attr("itemprop")
                .is_none_or(|value| has_token(Some(value), "datePublished"))
                && !has_token(time.attr("class"), "updated")
        });
        let Some(time) = times.next() else { continue };
        if times.next().is_some() {
            continue;
        }
        let Some(date) = time.attr("datetime").and_then(|value| date(value, false)) else {
            continue;
        };
        // Post headings and explicit bookmarks are less ambiguous than a first body link.
        let Some(href) = post
            .select(&POST_LINK)
            .next()
            .or_else(|| post.select(&LINKS).next())
            .and_then(|link| link.attr("href"))
        else {
            continue;
        };
        if history.add(base, href, date) {
            break;
        }
    }
    if let Some(revisit) = history.revisit() {
        return Some(Evidence::History(revisit));
    }
    let feed = root.select(&FEEDS).find_map(|link| {
        if !has_token(link.attr("rel"), "alternate")
            || !feed_media_type(link.attr("type")?.trim().as_bytes())
        {
            return None;
        }
        let feed = base.join(link.attr("href")?.trim()).ok()?;
        (!same_page(&feed, &listing)).then_some(feed)
    })?;
    Some(Evidence::Advertised { feed, listing })
}

fn has_token(value: Option<&str>, token: &str) -> bool {
    value.is_some_and(|value| {
        value
            .split_ascii_whitespace()
            .any(|part| part.eq_ignore_ascii_case(token))
    })
}

pub(super) struct Feed {
    pub title: Option<String>,
    pub revisit: Option<Revisit>,
}

pub(super) enum FeedSource {
    Pasted { revisit: bool },
    Advertised(Url),
}

pub(super) fn feed(bytes: &[u8], url: &Url, source: FeedSource) -> Option<Feed> {
    let document = Document::parse_with_options(
        std::str::from_utf8(bytes).ok()?,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_FEED_NODES,
            ..ParsingOptions::default()
        },
    )
    .ok()?;
    let root = document.root_element();
    let atom = root.has_tag_name((ATOM, "feed"));
    let (channel, entry_name, date_name) = if atom {
        (root, "entry", "published")
    } else if root.tag_name().namespace().is_none() && root.has_tag_name("rss") {
        (child(root, "channel")?, "item", "pubDate")
    } else {
        return None;
    };
    let title = if matches!(source, FeedSource::Pasted { .. }) {
        text_child(channel, "title")
            .filter(|title| !title.is_empty() && title.len() <= MAX_TITLE_BYTES)
            .map(str::to_owned)
    } else {
        None
    };
    let listing = match source {
        FeedSource::Pasted { revisit: false } => {
            return Some(Feed {
                title,
                revisit: None,
            });
        }
        FeedSource::Pasted { revisit: true } => None,
        FeedSource::Advertised(listing) => Some(listing),
    };
    let link = |node| {
        if atom {
            atom_link(node)
        } else {
            text_child(node, "link")
        }
    };
    let home = link(channel)
        .and_then(|href| url.join(href).ok())
        .filter(|home| {
            listing
                .as_ref()
                .is_none_or(|listing| same_page(home, listing))
        });
    let revisit = home.and_then(|home| {
        let mut history = History::new(&home);
        for entry in children(channel, entry_name) {
            let Some((href, published)) = link(entry).zip(text_child(entry, date_name)) else {
                continue;
            };
            // Comment feeds can point at the blog itself while their items
            // are replies attached to an existing publication.
            if href.contains('#')
                || (atom
                    && entry
                        .children()
                        .any(|node| node.has_tag_name((ATOM_THREAD, "in-reply-to"))))
            {
                continue;
            }
            if let Some(date) = date(published, !atom)
                && history.add(url, href, date)
            {
                break;
            }
        }
        history.revisit()
    });
    Some(Feed { title, revisit })
}

fn children<'a, 'input>(
    node: Node<'a, 'input>,
    name: &str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children().filter(move |child| {
        child.is_element()
            && child.tag_name().name() == name
            && child.tag_name().namespace() == node.tag_name().namespace()
    })
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    children(node, name).next()
}

fn text_child<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let child = child(node, name)?;
    if child.first_element_child().is_some() {
        return None;
    }
    child.text().map(str::trim)
}

fn atom_link<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    children(node, "link").find_map(|link| {
        matches!(link.attribute("rel"), None | Some("alternate"))
            .then(|| link.attribute("href"))
            .flatten()
            .map(str::trim)
    })
}

fn date(value: &str, rss: bool) -> Option<i64> {
    let value = value.trim();
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.timestamp());
    }
    if rss && let Ok(date) = DateTime::parse_from_rfc2822(value) {
        return Some(date.timestamp());
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp())
}

fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme() == right.scheme() && left.host() == right.host() && left.port() == right.port()
}

fn same_page(left: &Url, right: &Url) -> bool {
    let (left_path, right_path) = (left.path(), right.path());
    same_origin(left, right)
        && (left_path == right_path
            || left_path.strip_suffix('/') == Some(right_path)
            || right_path.strip_suffix('/') == Some(left_path))
        && left.query() == right.query()
}

struct History<'a> {
    listing: &'a Url,
    now: i64,
    links: HashSet<Url>,
    dates: Vec<i64>,
}

impl<'a> History<'a> {
    fn new(listing: &'a Url) -> Self {
        Self {
            listing,
            now: Utc::now().timestamp(),
            links: HashSet::new(),
            dates: Vec::new(),
        }
    }

    fn add(&mut self, base: &Url, href: &str, date: i64) -> bool {
        if date <= self.now
            && let Ok(mut link) = base.join(href)
            && same_origin(&link, self.listing)
            && !same_page(&link, self.listing)
        {
            link.set_fragment(None);
            if self.links.insert(link) {
                self.dates.push(date);
            }
        }
        self.dates.len() == MAX_POSTS
    }

    fn revisit(mut self) -> Option<Revisit> {
        self.dates.sort_unstable();
        self.dates.dedup();
        if self.dates.len() < MIN_POSTS {
            return None;
        }
        // Median positive gap is less sensitive than the average to a long hiatus.
        // Reuse the date buffer for the gaps, in chronological order.
        for index in 1..self.dates.len() {
            self.dates[index - 1] = self.dates[index] - self.dates[index - 1];
        }
        self.dates.pop();
        let middle = self.dates.len() / 2;
        let seconds = *self.dates.select_nth_unstable(middle).1;
        const HOUR: i64 = 3600;
        const DAY: i64 = 24 * HOUR;
        let (interval, unit) = if seconds < DAY {
            (Interval::Hours, HOUR)
        } else if seconds < 14 * DAY {
            (Interval::Days, DAY)
        } else if seconds < 60 * DAY {
            (Interval::Weeks, 7 * DAY)
        } else if seconds < 730 * DAY {
            (Interval::Months, 30 * DAY)
        } else {
            (Interval::Years, 365 * DAY)
        };
        Some(Revisit {
            duration: ((seconds + unit / 2) / unit).max(1),
            interval,
        })
    }
}
