//! <https://www.pexels.com/api/documentation/>

use super::{
    capitalized, list, size, text, usable, Call, Filter, Input, Item, Kind, Larger, Page, Query,
};
use serde_json::Value;

const PER_PAGE: u64 = 80;

const ORIENTATION: Filter = Filter {
    key: "orientation",
    title: "Orientation",
    input: Input::One(&["landscape", "portrait", "square"]),
};
const SIZE: Filter =
    Filter { key: "size", title: "Size", input: Input::One(&["small", "medium", "large"]) };

pub const IMAGE_FILTERS: &[Filter] = &[
    ORIENTATION,
    SIZE,
    Filter {
        key: "color",
        title: "Color",
        input: Input::One(&[
            "red",
            "orange",
            "yellow",
            "green",
            "turquoise",
            "blue",
            "violet",
            "pink",
            "brown",
            "black",
            "gray",
            "white",
        ]),
    },
];
pub const VIDEO_FILTERS: &[Filter] = &[ORIENTATION, SIZE];

pub fn call(query: &Query, key: &str, videos: bool) -> Call {
    let url = if videos {
        "https://api.pexels.com/videos/search"
    } else {
        "https://api.pexels.com/v1/search"
    };
    let call = Call { authorization: Some(key.into()), ..Call::new(url) };
    call.with("query", query.text_or("wallpaper"))
        .with("page", query.page)
        .with("per_page", PER_PAGE)
        .chosen(query, "orientation", "orientation")
        .chosen(query, "size", "size")
        .chosen(query, "color", "color")
}

pub fn parse(query: &Query, body: &Value, videos: bool) -> Page {
    let total = body["total_results"].as_u64().unwrap_or(0);
    let items = if videos {
        usable(list(&body["videos"]).filter_map(video))
    } else {
        usable(list(&body["photos"]).map(photo))
    };
    Page { next: query.next(total, PER_PAGE), items, total }
}

fn photo(photo: &Value) -> Item {
    let id = text(&photo["id"]);
    let name = capitalized(&text(&photo["alt"]));
    Item {
        name: if name.is_empty() { format!("Photo {id}") } else { name },
        kind: Kind::Image,
        thumbnail: text(&photo["src"]["large"]),
        larger: Larger::light(&photo["src"]["large2x"]),
        download: text(&photo["src"]["original"]),
        page: text(&photo["url"]),
        size: size(photo, "width", "height"),
        author: photo["photographer"].as_str().map(Into::into),
        tags: Vec::new(),
        facts: None,
        id,
    }
}

fn video(video: &Value) -> Option<Item> {
    let id = text(&video["id"]);
    let largest =
        list(&video["video_files"]).filter(|file| file["link"].is_string()).max_by_key(|file| {
            size(file, "width", "height").map(|(w, h)| u64::from(w) * u64::from(h))
        })?;
    let page = text(&video["url"]);
    Some(Item {
        name: from_address(&page).unwrap_or_else(|| format!("Video {id}")),
        kind: Kind::Video,
        thumbnail: text(&video["image"]),
        larger: None,
        download: text(&largest["link"]),
        size: size(largest, "width", "height"),
        author: video["user"]["name"].as_str().map(Into::into),
        tags: Vec::new(),
        facts: None,
        page,
        id,
    })
}

/// Videos have no title, but their address has a description:
/// `https://www.pexels.com/video/waves-at-night-12345/`
fn from_address(url: &str) -> Option<String> {
    let slug = url.trim_end_matches('/').rsplit('/').next()?;
    let (words, _) = slug.rsplit_once('-')?;
    Some(capitalized(&words.replace('-', " ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn photos() {
        let mut query = Query { page: 1, ..Query::default() };
        query.chosen.insert("color", vec!["blue".into()]);
        let request = call(&query, "secret", false);
        assert_eq!(request.authorization.as_deref(), Some("secret"));
        assert!(request.parameters.contains(&("query".into(), "wallpaper".into())));
        assert!(request.parameters.contains(&("color".into(), "blue".into())));
        assert!(!request.parameters.iter().any(|(_, value)| value == "secret"));

        let body = json!({ "total_results": 100, "photos": [{
            "id": 7, "width": 4000, "height": 3000, "url": "https://www.pexels.com/photo/7/",
            "photographer": "Someone", "alt": "a lake",
            "src": { "original": "https://images.pexels.com/7.jpeg", "large": "https://images.pexels.com/7l.jpeg" }
        }]});
        let page = parse(&query, &body, false);
        assert_eq!((page.total, page.next), (100, Some(2)));
        assert_eq!(page.items[0].name, "A lake");
        assert_eq!(page.items[0].size, Some((4000, 3000)));
        assert_eq!(page.items[0].download, "https://images.pexels.com/7.jpeg");
    }

    #[test]
    fn the_largest_video_is_used() {
        let body = json!({ "total_results": 1, "videos": [{
            "id": 9, "url": "https://www.pexels.com/video/waves-at-night-9/",
            "image": "https://images.pexels.com/9.jpeg", "user": { "name": "Someone" },
            "video_files": [
                { "link": "https://videos.pexels.com/hd.mp4", "width": 1920, "height": 1080 },
                { "link": "https://videos.pexels.com/uhd.mp4", "width": 3840, "height": 2160 },
                { "link": "https://videos.pexels.com/unknown.mp4", "width": null, "height": null }
            ]
        }]});
        let page = parse(&Query { page: 1, ..Query::default() }, &body, true);
        assert_eq!(page.next, None);
        assert_eq!(page.items[0].download, "https://videos.pexels.com/uhd.mp4");
        assert_eq!(page.items[0].name, "Waves at night");
        assert_eq!(page.items[0].kind, Kind::Video);
    }
}
