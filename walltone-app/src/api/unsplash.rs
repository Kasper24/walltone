//! <https://unsplash.com/documentation#search-photos>

use super::{
    capitalized, list, size, text, usable, Call, Filter, Input, Item, Kind, Larger, Page, Query,
};
use serde_json::Value;

const PER_PAGE: u64 = 30;

pub const FILTERS: &[Filter] = &[
    Filter {
        key: "order_by",
        title: "Sort by",
        input: Input::Order(&[("relevant", "Relevance"), ("latest", "Date added")]),
    },
    Filter {
        key: "orientation",
        title: "Orientation",
        input: Input::One(&["landscape", "portrait", "squarish"]),
    },
    Filter {
        key: "color",
        title: "Color",
        input: Input::One(&[
            "black_and_white",
            "black",
            "white",
            "yellow",
            "orange",
            "red",
            "purple",
            "magenta",
            "green",
            "teal",
            "blue",
        ]),
    },
];

pub fn call(query: &Query, key: &str) -> Call {
    let call = Call::new("https://api.unsplash.com/search/photos")
        .with("client_id", key)
        .with("query", query.text_or("wallpaper"))
        .with("page", query.page)
        .with("per_page", PER_PAGE);
    FILTERS.iter().fold(call, |call, filter| call.chosen(query, filter.key, filter.key))
}

pub fn parse(query: &Query, body: &Value) -> Page {
    let total = body["total"].as_u64().unwrap_or(0);
    let items = usable(list(&body["results"]).map(photo));
    Page { next: query.next(total, PER_PAGE), items, total }
}

fn photo(photo: &Value) -> Item {
    let id = text(&photo["id"]);
    let name = [&photo["description"], &photo["alt_description"]]
        .into_iter()
        .map(|name| capitalized(&text(name)))
        .find(|name| !name.is_empty());
    Item {
        name: name.unwrap_or_else(|| format!("Photo {id}")),
        kind: Kind::Image,
        thumbnail: text(&photo["urls"]["small"]),
        larger: Larger::light(&photo["urls"]["regular"]),
        download: text(&photo["urls"]["full"]),
        page: text(&photo["links"]["html"]),
        size: size(photo, "width", "height"),
        author: photo["user"]["name"].as_str().map(Into::into),
        tags: list(&photo["tags"])
            .map(|tag| text(&tag["title"]))
            .filter(|t| !t.is_empty())
            .collect(),
        facts: None,
        id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn photos() {
        let body = json!({ "total": 31, "total_pages": 2, "results": [{
            "id": "x-1", "width": 10, "height": 20, "description": null, "alt_description": "a hill",
            "urls": { "full": "https://images.unsplash.com/1", "small": "https://images.unsplash.com/1s" },
            "links": { "html": "https://unsplash.com/photos/x-1" }, "user": { "name": "Someone" }
        }]});
        let page = parse(&Query { page: 1, ..Query::default() }, &body);
        assert_eq!(page.next, Some(2));
        assert_eq!(page.items[0].name, "A hill");
        assert_eq!(page.items[0].author.as_deref(), Some("Someone"));
        assert_eq!(parse(&Query { page: 2, ..Query::default() }, &body).next, None);
    }
}
