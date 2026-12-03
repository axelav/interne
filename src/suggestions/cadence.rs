use std::{
    borrow::Cow,
    collections::HashSet,
    sync::{Arc, LazyLock},
    time::Instant,
};

use chrono::{DateTime, NaiveDate, Utc};
use encoding_rs::Encoding;
use roxmltree::{Document, Node, ParsingOptions};
use scraper::{ElementRef, Selector};
use serde::Serialize;
use url::Url;

use crate::models::entry::{Interval, MAX_TITLE_BYTES};

const MIN_POSTS: usize = 3;
const MAX_POSTS: usize = 64;
const MAX_ADVERTISED_FEEDS: usize = 3;
const MAX_FEED_NODES: u32 = 8192;
const ATOM: &str = "http://www.w3.org/2005/Atom";
const ATOM_THREAD: &str = "http://purl.org/syndication/thread/1.0";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Serialize)]
pub(super) struct Revisit {
    duration: i64,
    interval: Interval,
}

pub(super) enum Evidence {
    History(Revisit),
    Advertised { feeds: Vec<Url>, listing: Url },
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
    let mut saw_article = false;
    let mut history = History::new(&listing);
    for post in root.select(&POSTS) {
        if Instant::now() >= deadline {
            return None;
        }
        if post_boundary(post, false) || has_enclosing_boundary(post, None) {
            continue;
        }

        let article = post.value().name() == "article";
        let mut heading_target = None;
        if article {
            if let Some(heading) = post
                .select(&HEADINGS)
                .find(|heading| heading.value().name() == "h1" && belongs_to_post(post, *heading))
            {
                heading_target = heading_link(post, heading)
                    .or_else(|| post_bookmark(post))
                    .and_then(|href| base.join(href).ok())
                    .filter(|target| same_origin(target, &listing));
                // A primary article needs a distinct card permalink to be
                // treated as part of a listing rather than as the essay itself.
                if heading_target
                    .as_ref()
                    .map_or(!saw_article, |target| same_page(target, &listing))
                {
                    return None;
                }
            }
            saw_article = true;
        }
        if history.is_full() {
            continue;
        }

        let mut times = post.select(&TIMES).filter(|time| {
            belongs_to_post(post, *time)
                && !has_token(time.attr("class"), "updated")
                && match time.attr("itemprop") {
                    Some(value) => has_token(Some(value), "datePublished"),
                    None => article || has_token(time.attr("class"), "published"),
                }
        });
        let Some(time) = times.next() else { continue };
        if times.next().is_some() {
            continue;
        }
        let Some(date) = time.attr("datetime").and_then(|value| date(value, false)) else {
            continue;
        };
        let link =
            heading_target.or_else(|| post_permalink(post).and_then(|href| base.join(href).ok()));
        if let Some(link) = link {
            history.add(link, date);
        }
    }
    if let Some(revisit) = history.revisit() {
        return Some(Evidence::History(revisit));
    }
    let mut feeds = Vec::new();
    for link in root.select(&FEEDS) {
        if !has_token(link.attr("rel"), "alternate")
            || !link
                .attr("type")
                .is_some_and(|mime| feed_media_type(mime.trim().as_bytes()))
        {
            continue;
        }
        let Some(mut feed) = link
            .attr("href")
            .and_then(|href| base.join(href.trim()).ok())
        else {
            continue;
        };
        feed.set_fragment(None);
        if !same_page(&feed, &listing) && !feeds.contains(&feed) {
            feeds.push(feed);
            if feeds.len() == MAX_ADVERTISED_FEEDS {
                break;
            }
        }
    }
    (!feeds.is_empty()).then_some(Evidence::Advertised { feeds, listing })
}

static HEADINGS: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("h1, h2, h3, h4, h5, h6").unwrap());
static LINKS: LazyLock<Selector> = LazyLock::new(|| Selector::parse("a[href]").unwrap());
static POSTS: LazyLock<Selector> = LazyLock::new(|| Selector::parse("article, li").unwrap());
static TIMES: LazyLock<Selector> = LazyLock::new(|| Selector::parse("time[datetime]").unwrap());

fn post_boundary(element: ElementRef<'_>, nested: bool) -> bool {
    let name = element.value().name();
    element.attr("hidden").is_some()
        || element.attr("popover").is_some()
        || matches!(name, "aside" | "nav" | "footer" | "template")
        || (nested && matches!(name, "article" | "li"))
}

fn has_enclosing_boundary(element: ElementRef<'_>, post: Option<ElementRef<'_>>) -> bool {
    element
        .ancestors()
        .take_while(|node| post.is_none_or(|post| node.id() != post.id()))
        .any(|node| {
            node.value().is_fragment()
                || ElementRef::wrap(node).is_some_and(|element| post_boundary(element, true))
        })
}

fn belongs_to_post(post: ElementRef<'_>, element: ElementRef<'_>) -> bool {
    !post_boundary(element, false) && !has_enclosing_boundary(element, Some(post))
}

fn heading_link<'a>(post: ElementRef<'a>, heading: ElementRef<'a>) -> Option<&'a str> {
    heading
        .select(&LINKS)
        .find(|link| belongs_to_post(post, *link))
        .or_else(|| {
            heading
                .ancestors()
                .take_while(|node| node.id() != post.id())
                .filter_map(ElementRef::wrap)
                .find(|element| element.value().name() == "a" && element.attr("href").is_some())
        })
        .and_then(|link| link.attr("href"))
}

fn post_bookmark(post: ElementRef<'_>) -> Option<&str> {
    post.select(&LINKS)
        .find(|link| belongs_to_post(post, *link) && has_token(link.attr("rel"), "bookmark"))
        .and_then(|link| link.attr("href"))
}

fn post_permalink(post: ElementRef<'_>) -> Option<&str> {
    post_bookmark(post)
        .or_else(|| {
            post.select(&HEADINGS)
                .filter(|heading| belongs_to_post(post, *heading))
                .find_map(|heading| heading_link(post, heading))
        })
        .or_else(|| {
            post.select(&LINKS)
                .find(|link| belongs_to_post(post, *link))
                .and_then(|link| link.attr("href"))
        })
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
    Advertised(Arc<Url>),
}

pub(super) fn feed(bytes: &[u8], url: &Url, source: FeedSource) -> Option<Feed> {
    let xml = match Encoding::for_bom(bytes) {
        Some((encoding, bom)) => {
            encoding.decode_without_bom_handling_and_without_replacement(&bytes[bom..])?
        }
        None => Cow::Borrowed(std::str::from_utf8(bytes).ok()?),
    };
    let document = Document::parse_with_options(
        &xml,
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
    let feed_base = if atom {
        xml_base(url, channel)
    } else {
        Some(Cow::Borrowed(url))
    };
    let revisit = feed_base.and_then(|base| {
        let declared_home = if atom {
            atom_link(&base, channel)
        } else {
            text_child(channel, "link").and_then(|href| base.join(href).ok())
        };
        let home = match (listing.as_deref(), declared_home) {
            (Some(listing), Some(home)) if same_page(listing, &home) => Cow::Borrowed(listing),
            (None, Some(home)) => Cow::Owned(home),
            (None, None) if atom => Cow::Borrowed(url),
            _ => return None,
        };
        let mut history = History::new(&home);
        for entry in children(channel, entry_name) {
            // Comment feeds can point at the blog itself while their items
            // are replies attached to an existing publication.
            if atom
                && entry
                    .children()
                    .any(|node| node.has_tag_name((ATOM_THREAD, "in-reply-to")))
            {
                continue;
            }
            let Some(date) = text_child(entry, date_name).and_then(|value| date(value, !atom))
            else {
                continue;
            };
            let link = if atom {
                xml_base(&base, entry).and_then(|base| atom_link(&base, entry))
            } else {
                text_child(entry, "link").and_then(|href| base.join(href).ok())
            };
            if let Some(link) = link.filter(|link| link.fragment().is_none()) {
                history.add(link, date);
                if history.is_full() {
                    break;
                }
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

fn xml_base<'a>(base: &'a Url, node: Node<'_, '_>) -> Option<Cow<'a, Url>> {
    match node.attribute((XML, "base")) {
        Some(value) => base.join(value).ok().map(Cow::Owned),
        None => Some(Cow::Borrowed(base)),
    }
}

fn atom_link(base: &Url, node: Node<'_, '_>) -> Option<Url> {
    children(node, "link").find_map(|link| {
        if !matches!(link.attribute("rel"), None | Some("alternate")) {
            return None;
        }
        xml_base(base, link)?
            .join(link.attribute("href")?.trim())
            .ok()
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
        && (left.query() == right.query() || content_query(left).eq(content_query(right)))
}

fn content_query(url: &Url) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
    url.query_pairs().filter(|(key, _)| {
        !matches!(
            key.as_ref(),
            "utm_source"
                | "utm_medium"
                | "utm_campaign"
                | "utm_term"
                | "utm_content"
                | "utm_id"
                | "utm_source_platform"
                | "utm_creative_format"
                | "utm_marketing_tactic"
                | "gclid"
                | "fbclid"
                | "msclkid"
        )
    })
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

    fn is_full(&self) -> bool {
        self.dates.len() == MAX_POSTS
    }

    fn add(&mut self, mut link: Url, date: i64) {
        if date <= self.now && same_origin(&link, self.listing) && !same_page(&link, self.listing) {
            link.set_fragment(None);
            if self.links.insert(link) {
                self.dates.push(date);
            }
        }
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
