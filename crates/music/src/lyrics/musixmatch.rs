pub const NAME: &str = "musixmatch";

pub fn extract(html: &str) -> Option<String> {
    let lines = super::blocks(html, "p.mxm-lyrics__content");
    (!lines.is_empty()).then(|| lines.join("\n"))
}
