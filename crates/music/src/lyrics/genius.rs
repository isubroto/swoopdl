pub const NAME: &str = "genius";

pub fn extract(html: &str) -> Option<String> {
    if let Some(legacy) = super::blocks(html, "div.lyrics").into_iter().next() {
        return Some(legacy);
    }
    let lines = super::blocks(
        html,
        "div[class^='Lyrics__Container'], div[data-lyrics-container='true']",
    );
    (!lines.is_empty()).then(|| lines.join("\n"))
}
