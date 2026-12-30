//! <https://pixabay.com/api/docs/>

use super::{
    capitalized, list, size, text, usable, Call, Filter, Input, Item, Kind, Larger, Page, Query,
};
use serde_json::Value;

const PER_PAGE: u64 = 30;
/// Searches never return more than this many results.
const REACHABLE: u64 = 500;

const CATEGORY: Filter = Filter {
    key: "category",
    title: "Category",
    input: Input::One(&[
        "backgrounds",
        "fashion",
        "nature",
        "science",
        "education",
        "feelings",
        "health",
        "people",
        "religion",
        "places",
        "animals",
        "industry",
        "computer",
        "food",
        "sports",
        "transportation",
        "travel",
        "buildings",
        "business",
        "music",
    ]),
};
const ORDER: Filter = Filter {
    key: "order",
    title: "Sort by",
    input: Input::Order(&[("popular", "Popular"), ("latest", "Latest")]),
};
const EDITORS_CHOICE: Filter =
    Filter { key: "editors_choice", title: "Editor's choice", input: Input::Switch };
const SAFE_SEARCH: Filter =
    Filter { key: "safesearch", title: "Safe search", input: Input::Switch };
const MIN_WIDTH: Filter = Filter {
    key: "min_width",
    title: "Minimum width",
    input: Input::Pixels(&["1920", "2560", "3840"]),
};
const MIN_HEIGHT: Filter = Filter {
    key: "min_height",
    title: "Minimum height",
    input: Input::Pixels(&["1080", "1440", "2160"]),
};

pub const IMAGE_FILTERS: &[Filter] = &[
    ORDER,
    Filter {
        key: "image_type",
        title: "Type",
        input: Input::One(&["photo", "illustration", "vector"]),
    },
    Filter {
        key: "orientation",
        title: "Orientation",
        input: Input::One(&["horizontal", "vertical"]),
    },
    CATEGORY,
    Filter {
        key: "colors",
        title: "Color",
        input: Input::One(&[
            "grayscale",
            "transparent",
            "red",
            "orange",
            "yellow",
            "green",
            "turquoise",
            "blue",
            "lilac",
            "pink",
            "white",
            "gray",
            "black",
            "brown",
        ]),
    },
    MIN_WIDTH,
    MIN_HEIGHT,
    EDITORS_CHOICE,
    SAFE_SEARCH,
];
pub const VIDEO_FILTERS: &[Filter] = &[
    ORDER,
    Filter { key: "video_type", title: "Type", input: Input::One(&["film", "animation"]) },
    CATEGORY,
    MIN_WIDTH,
    MIN_HEIGHT,
    EDITORS_CHOICE,
    SAFE_SEARCH,
];

pub fn call(query: &Query, key: &str, videos: bool) -> Call {
    let (url, filters) = if videos {
        ("https://pixabay.com/api/videos/", VIDEO_FILTERS)
    } else {
        ("https://pixabay.com/api/", IMAGE_FILTERS)
    };
    let mut call =
        Call::new(url).with("key", key).with("page", query.page).with("per_page", PER_PAGE);
    if !query.text.trim().is_empty() {
        call = call.with("q", query.text.trim());
    }
    filters.iter().fold(call, |call, filter| call.chosen(query, filter.key, filter.key))
}

pub fn parse(query: &Query, body: &Value, videos: bool) -> Page {
    let total = body["totalHits"].as_u64().unwrap_or(0).min(REACHABLE);
    let read = if videos { video } else { image };
    let items = usable(list(&body["hits"]).filter_map(read));
    Page { next: query.next(total, PER_PAGE), items, total }
}

fn tags(hit: &Value) -> Vec<String> {
    let tags = text(&hit["tags"]);
    tags.split(',').map(str::trim).filter(|tag| !tag.is_empty()).map(Into::into).collect()
}

fn item(hit: &Value, kind: Kind) -> Item {
    let id = text(&hit["id"]);
    let tags = tags(hit);
    let name = capitalized(&tags.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    Item {
        name: if name.is_empty() { format!("Pixabay {id}") } else { name },
        kind,
        thumbnail: String::new(),
        larger: None,
        download: String::new(),
        page: text(&hit["pageURL"]),
        size: None,
        author: hit["user"].as_str().map(Into::into),
        tags,
        facts: None,
        id,
    }
}

fn image(hit: &Value) -> Option<Item> {
    Some(Item {
        thumbnail: text(&hit["webformatURL"]),
        larger: Larger::light(&hit["largeImageURL"]),
        download: text(&hit["largeImageURL"]),
        size: size(hit, "imageWidth", "imageHeight"),
        ..item(hit, Kind::Image)
    })
}

fn video(hit: &Value) -> Option<Item> {
    // Larger ones are missing if the original was smaller.
    let best = ["large", "medium", "small", "tiny"]
        .into_iter()
        .map(|name| &hit["videos"][name])
        .find(|file| file["url"].as_str().is_some_and(|url| !url.is_empty()))?;
    Some(Item {
        thumbnail: text(&hit["videos"]["small"]["thumbnail"]),
        download: text(&best["url"]),
        size: size(best, "width", "height"),
        ..item(hit, Kind::Video)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn images() {
        let mut query = Query { text: " sea ".into(), page: 2, ..Query::default() };
        query.chosen.insert("editors_choice", vec!["true".into()]);
        query.chosen.insert("video_type", vec!["film".into()]);
        let request = call(&query, "secret", false);
        let get = |name: &str| {
            request.parameters.iter().find(|(key, _)| key == name).map(|(_, v)| v.as_str())
        };
        assert_eq!(get("q"), Some("sea"));
        assert_eq!(get("editors_choice"), Some("true"));
        assert_eq!(get("video_type"), None);

        let body = json!({ "total": 9000, "totalHits": 9000, "hits": [{
            "id": 5, "pageURL": "https://pixabay.com/photos/5/", "tags": "sea, beach, sand, sun",
            "webformatURL": "https://pixabay.com/get/5_640.jpg",
            "largeImageURL": "https://pixabay.com/get/5_1280.jpg",
            "imageWidth": 6000, "imageHeight": 4000, "user": "someone"
        }]});
        let page = parse(&query, &body, false);
        assert_eq!((page.total, page.next), (500, Some(3)));
        assert_eq!(page.items[0].name, "Sea, beach, sand");
        assert_eq!(page.items[0].tags.len(), 4);
    }

    #[test]
    fn missing_video_sizes_are_skipped() {
        let body = json!({ "totalHits": 1, "hits": [{
            "id": 5, "pageURL": "https://pixabay.com/videos/5/", "tags": "",
            "videos": {
                "large": { "url": "", "width": 0, "height": 0 },
                "medium": { "url": "https://cdn.pixabay.com/m.mp4", "width": 1920, "height": 1080 },
                "small": { "url": "https://cdn.pixabay.com/s.mp4", "thumbnail": "https://cdn.pixabay.com/s.jpg" }
            }
        }]});
        let page = parse(&Query { page: 1, ..Query::default() }, &body, true);
        assert_eq!(page.items[0].download, "https://cdn.pixabay.com/m.mp4");
        assert_eq!(page.items[0].size, Some((1920, 1080)));
        assert_eq!(page.items[0].name, "Pixabay 5");
    }
}
