use std::{ffi::OsString, path::PathBuf};

pub(crate) fn files(arguments: impl IntoIterator<Item = OsString>) -> Vec<PathBuf> {
    let mut only_files = false;
    arguments
        .into_iter()
        .filter(|argument| {
            if only_files {
                return true;
            }
            only_files = argument == "--";
            !argument.as_encoded_bytes().starts_with(b"-")
        })
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: &[&str]) -> Vec<PathBuf> {
        files(arguments.iter().map(OsString::from))
    }

    #[test]
    fn options_are_not_files() {
        assert!(read(&["--help", "-v", "-psn_0_12345", "--"]).is_empty());
        assert_eq!(
            read(&["--new", "one.pdf", "-x", "two.pdf"]),
            [PathBuf::from("one.pdf"), PathBuf::from("two.pdf")]
        );
    }

    #[test]
    fn files_named_like_options_still_open() {
        assert_eq!(read(&["./-draft.pdf"]), [PathBuf::from("./-draft.pdf")]);
        assert_eq!(
            read(&["--", "-draft.pdf", "--"]),
            [PathBuf::from("-draft.pdf"), PathBuf::from("--")]
        );
    }
}
