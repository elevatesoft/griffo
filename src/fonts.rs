use std::io::Read;

use flate2::read::ZlibDecoder;

const NEEDED: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789#.,’";

pub(crate) fn code() -> Vec<u8> {
    let packed = include_bytes!("../assets/fonts/JetBrainsMono.ttf.z").as_slice();
    let mut font = Vec::new();
    match ZlibDecoder::new(packed).read_to_end(&mut font) {
        Ok(_) => font,
        Err(_) => Vec::new(),
    }
}

pub(crate) struct Member {
    pub name: String,
    pub weight: isize,
    pub italic: bool,
    pub width: usize,
}

pub(crate) fn needed() -> impl Iterator<Item = char> {
    NEEDED.chars()
}

pub(crate) fn weights(members: &[Member]) -> Option<[String; 3]> {
    let regular = members
        .iter()
        .filter(|member| !member.italic)
        .min_by_key(|member| ((member.weight - 5).abs(), member.width))
        .or_else(|| members.first())?;
    let heavier = |weights: std::ops::RangeInclusive<isize>| {
        members
            .iter()
            .filter(|member| {
                member.italic == regular.italic
                    && member.width == regular.width
                    && member.weight > regular.weight
                    && weights.contains(&member.weight)
            })
            .min_by_key(|member| member.weight)
    };
    let pick = |member: Option<&Member>| member.unwrap_or(regular).name.clone();
    Some([
        regular.name.clone(),
        pick(heavier(6..=6).or_else(|| heavier(7..=8))),
        pick(heavier(7..=8).or_else(|| heavier(9..=9))),
    ])
}

pub(crate) fn matching(names: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    let (mut first, mut later) = (Vec::new(), Vec::new());
    for name in names {
        let lower = name.to_lowercase();
        if lower.starts_with(&query) {
            first.push(name.clone());
        } else if lower
            .match_indices(' ')
            .any(|(at, _)| lower[at + 1..].starts_with(&query))
        {
            later.push(name.clone());
        }
    }
    first.extend(later);
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(name: &str, weight: isize, italic: bool, width: usize) -> Member {
        Member {
            name: name.into(),
            weight,
            italic,
            width,
        }
    }

    #[test]
    fn the_code_font_unpacks() {
        assert_eq!(code().len(), 80_476);
        assert!(code().starts_with(&[0, 1, 0, 0]));
    }

    #[test]
    fn missing_weights_fall_back_without_faking_bold() {
        let family = [
            member("Italic", 5, true, 0),
            member("Regular", 5, false, 0),
            member("Condensed", 9, false, 64),
            member("Bold", 9, false, 0),
        ];
        assert_eq!(weights(&family).unwrap(), ["Regular", "Regular", "Bold"]);
        let family = [
            member("Regular", 5, false, 0),
            member("SemiBold", 8, false, 0),
            member("Bold", 9, false, 0),
        ];
        assert_eq!(
            weights(&family).unwrap(),
            ["Regular", "SemiBold", "SemiBold"]
        );
        assert_eq!(
            weights(&[member("Only", 11, false, 64)]).unwrap(),
            ["Only", "Only", "Only"]
        );
        assert!(weights(&[]).is_none());
    }

    #[test]
    fn typing_finds_the_start_of_a_name_before_the_start_of_a_later_word() {
        let names = [
            "Avenir Next Condensed",
            "Cochin",
            "Comic Sans MS",
            "Discotheque",
        ]
        .map(String::from);
        assert_eq!(
            matching(&names, "co"),
            ["Cochin", "Comic Sans MS", "Avenir Next Condensed"]
        );
        assert!(matching(&names, "zz").is_empty());
    }
}
