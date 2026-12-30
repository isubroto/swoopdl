use crate::Song;

/// Display metadata shared by link exports and previews.
pub fn title(song: &Song) -> String {
    let title = if song.artists.is_empty() {
        song.name.clone()
    } else {
        format!("{} - {}", song.artists.join(", "), song.name)
    };
    title.replace(['\r', '\n'], " ")
}
