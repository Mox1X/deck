#[cfg(test)]
use crate::library::Track;
use crate::search::search_key;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Filter {
    terms: Vec<Term>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Term {
    field: Option<Field>,
    value: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Field {
    Artist,
    Album,
    Path,
}

impl Filter {
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut quoted = false;
        for character in input.chars() {
            match character {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                }
                c => current.push(c),
            }
        }
        if quoted {
            return Err("unclosed quote in filter".to_owned());
        }
        if !current.is_empty() {
            tokens.push(current);
        }
        let terms = tokens
            .into_iter()
            .map(|token| {
                let (field, value) = match token.split_once(':') {
                    Some(("artist", value)) => (Some(Field::Artist), value),
                    Some(("album", value)) => (Some(Field::Album), value),
                    Some(("path", value)) => (Some(Field::Path), value),
                    Some((name, _)) if !name.is_empty() => {
                        return Err(format!("unknown filter field: {name}"));
                    }
                    _ => (None, token.as_str()),
                };
                if value.is_empty() {
                    return Err("filter value cannot be empty".to_owned());
                }
                Ok(Term {
                    field,
                    value: search_key(value),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { terms })
    }

    #[cfg(test)]
    pub fn matches(&self, track: &Track) -> bool {
        let artist = search_key(track.artist.as_deref().unwrap_or(""));
        let album = search_key(track.album.as_deref().unwrap_or(""));
        let path = search_key(&track.relative_path.to_string_lossy());
        let title = search_key(&track.title);
        self.matches_normalized(&artist, &album, &path, &title)
    }

    pub fn matches_normalized(&self, artist: &str, album: &str, path: &str, title: &str) -> bool {
        self.terms.iter().all(|term| match term.field {
            Some(Field::Artist) => artist.contains(&term.value),
            Some(Field::Album) => album.contains(&term.value),
            Some(Field::Path) => path.contains(&term.value),
            None => {
                artist.contains(&term.value)
                    || album.contains(&term.value)
                    || path.contains(&term.value)
                    || title.contains(&term.value)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn track() -> Track {
        Track {
            absolute_path: PathBuf::from("/music/Blue Lines/Safe.mp3"),
            relative_path: PathBuf::from("Blue Lines/Safe.mp3"),
            artist: Some("Massive Attack".into()),
            title: "Safe from Harm".into(),
            album: Some("Blue Lines".into()),
            album_artist: None,
            compilation: false,
            disc_number: Some(1),
            track_number: Some(1),
            duration: None,
        }
    }

    #[test]
    fn parses_fields_quotes_and_and_semantics() {
        assert!(
            Filter::parse("artist:\"Massive Attack\" album:blue")
                .unwrap()
                .matches(&track())
        );
        assert!(
            !Filter::parse("artist:massive album:mezzanine")
                .unwrap()
                .matches(&track())
        );
    }

    #[test]
    fn rejects_invalid_queries() {
        assert!(Filter::parse("genre:trip-hop").is_err());
        assert!(Filter::parse("artist:\"unfinished").is_err());
    }

    #[test]
    fn matches_unicode_compatibility_and_full_case_fold() {
        let mut value = track();
        value.title = "Straße ﬁnal Café".into();
        assert!(
            Filter::parse("STRASSE final Cafe\u{301}")
                .unwrap()
                .matches(&value)
        );
    }
}
