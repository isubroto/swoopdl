pub const NAME: &str = "azlyrics";

pub fn extract(html: &str) -> Option<String> {
    super::blocks(html, "div:not([class]):not([id])")
        .into_iter()
        .max_by_key(|s| s.chars().count())
}
