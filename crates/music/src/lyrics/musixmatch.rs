pub const NAME: &str = "musixmatch";

pub fn extract(html: &str) -> Option<String> {
    let mut lines = super::blocks(html, "p.mxm-lyrics__content");
    if lines.is_empty() {
        lines = super::blocks(
            html,
            "div[data-testid='lyrics-line'], span.lyrics__content__ok",
        );
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}
