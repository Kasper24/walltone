//! <https://wallhaven.cc/help/api>

use super::{list, text, usable, Call, Filter, Input, Item, Kind, Larger, Page, Query};
use serde_json::Value;

const CATEGORIES: &[&str] = &["general", "anime", "people"];
const PURITY: &[&str] = &["sfw", "sketchy"];

pub const FILTERS: &[Filter] = &[
    Filter {
        key: "sorting",
        title: "Sort by",
        input: Input::Order(&[
            ("date_added", "Date added"),
            ("random", "Random"),
            ("views", "Views"),
            ("favorites", "Favorites"),
            ("toplist", "Top list"),
        ]),
    },
    Filter { key: "categories", title: "Categories", input: Input::Many(CATEGORIES) },
    Filter { key: "purity", title: "Purity", input: Input::Many(PURITY) },
    Filter {
        key: "resolutions",
        title: "Resolutions",
        input: Input::Many(&[
            "1920x1080",
            "2560x1440",
            "3840x2160",
            "5120x2880",
            "7680x4320",
            "10240x5760",
        ]),
    },
    Filter {
        key: "ratios",
        title: "Ratios",
        input: Input::Many(&["16x9", "16x10", "4x3", "21x9", "32x9"]),
    },
];

pub fn call(query: &Query) -> Call {
    let mut call = Call::new("https://wallhaven.cc/api/v1/search")
        .with("page", query.page)
        .with("sorting", query.one("sorting").unwrap_or("date_added"));
    if !query.text.trim().is_empty() {
        call = call.with("q", query.text.trim());
    }
    // One digit per option. All zeros would match nothing at all.
    for (key, options, digits) in [("categories", CATEGORIES, 3), ("purity", PURITY, 3)] {
        let chosen = query.many(key);
        if !chosen.is_empty() {
            let mut flags: String = options
                .iter()
                .map(|option| if chosen.iter().any(|c| c == option) { '1' } else { '0' })
                .collect();
            while flags.len() < digits {
                flags.push('0');
            }
            call = call.with(key, flags);
        }
    }
    for key in ["resolutions", "ratios"] {
        if !query.many(key).is_empty() {
            call = call.with(key, query.many(key).join(","));
        }
    }
    call
}

pub fn parse(query: &Query, body: &Value) -> Page {
    let meta = &body["meta"];
    let last = meta["last_page"].as_u64().unwrap_or(0);
    let items = usable(list(&body["data"]).map(|wallpaper| {
        let id = text(&wallpaper["id"]);
        Item {
            name: id.clone(),
            kind: Kind::Image,
            thumbnail: text(&wallpaper["thumbs"]["large"]),
            // They have nothing in between.
            larger: Larger::light(&wallpaper["path"]).map(|full| Larger { heavy: true, ..full }),
            download: text(&wallpaper["path"]),
            page: text(&wallpaper["url"]),
            size: super::size(wallpaper, "dimension_x", "dimension_y"),
            author: None,
            tags: vec![text(&wallpaper["category"])],
            facts: None,
            id,
        }
    }));
    Page {
        items,
        total: meta["total"].as_u64().unwrap_or(0),
        next: (u64::from(query.page) < last).then_some(query.page + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_become_flags() {
        let mut query = Query { text: "space".into(), page: 1, ..Query::default() };
        let names = |query: &Query| {
            call(query).parameters.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>()
        };
        assert_eq!(names(&query), ["page=1", "sorting=date_added", "q=space"]);
        query.chosen.insert("categories", vec!["people".into(), "general".into()]);
        query.chosen.insert("purity", vec!["sfw".into()]);
        query.chosen.insert("ratios", vec!["16x9".into(), "21x9".into()]);
        assert_eq!(
            names(&query)[3..],
            ["categories=101", "purity=100", "ratios=16x9,21x9"].map(String::from)
        );
    }

    #[test]
    fn results() {
        let body = json!({
            "data": [{ "id": "abc", "url": "https://wallhaven.cc/w/abc", "category": "anime",
                "dimension_x": 3840, "dimension_y": 2160, "path": "https://w.wallhaven.cc/abc.png",
                "thumbs": { "large": "https://th.wallhaven.cc/abc.jpg" } }],
            "meta": { "current_page": 1, "last_page": 3, "per_page": 24, "total": 60 }
        });
        let page = parse(&Query { page: 1, ..Query::default() }, &body);
        assert_eq!((page.total, page.next), (60, Some(2)));
        assert_eq!(page.items[0].size, Some((3840, 2160)));
    }
}
