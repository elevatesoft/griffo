use std::{collections::HashMap, ffi::CString, sync::Arc};

use gtk4_sys as gtk;

use crate::document::flow::Link;

use super::Shell;

#[derive(Default)]
pub(super) struct Links {
    anchors: HashMap<String, usize>,
    ranges: Vec<(usize, usize, Link)>,
}

impl Links {
    pub fn anchor(&mut self, anchor: String, offset: usize) {
        self.anchors.entry(anchor).or_insert(offset);
    }

    pub fn range(&mut self, from: usize, to: usize, link: Link) {
        if from < to {
            self.ranges.push((from, to, link));
        }
    }

    pub fn at(&self, offset: usize) -> Option<Link> {
        self.ranges
            .get(self.ranges.partition_point(|&(_, end, _)| end <= offset))
            .filter(|&&(from, _, _)| from <= offset)
            .map(|(_, _, link)| link.clone())
    }

    pub fn destination(&self, target: &str) -> Option<usize> {
        self.anchors.get(target).copied()
    }
}

pub(super) unsafe fn launch(shell: &Shell, target: &str) {
    if allowed(target)
        && let Ok(uri) = CString::new(target)
    {
        unsafe {
            let launcher = gtk::gtk_uri_launcher_new(uri.as_ptr());
            gtk::gtk_uri_launcher_launch(
                launcher,
                shell.window,
                std::ptr::null_mut(),
                None,
                std::ptr::null_mut(),
            );
            gobject_sys::g_object_unref(launcher.cast());
        }
    }
}

pub(super) fn from_uri(uri: &str) -> Link {
    uri.strip_prefix('#').map_or_else(
        || Link::External(Arc::from(uri)),
        |target| Link::Anchor(Arc::from(target)),
    )
}

pub(super) fn allowed(uri: &str) -> bool {
    uri.split_once(':').is_some_and(|(scheme, rest)| {
        !rest.is_empty()
            && !uri.chars().any(|c| c.is_control() || c.is_whitespace())
            && ["https", "http", "mailto"]
                .iter()
                .any(|name| scheme.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_keep_the_first_anchor_and_only_hit_their_own_text() {
        let mut links = Links::default();
        links.anchor("note".into(), 9);
        links.anchor("note".into(), 13);
        links.range(4, 7, from_uri("#note"));
        assert_eq!(links.anchors["note"], 9);
        assert_eq!(links.at(3), None);
        assert_eq!(links.at(6), Some(from_uri("#note")));
        assert_eq!(links.at(7), None);
    }

    #[test]
    fn desktop_launch_is_limited_to_explicit_web_and_email_links() {
        for good in [
            "https://example.com",
            "HTTP://example.com",
            "mailto:a@example.net",
        ] {
            assert!(allowed(good), "{good}");
        }
        for bad in [
            "#note",
            "file:///tmp/test",
            "data:text/html,test",
            "javascript:alert(1)",
            "https:\n//example.com",
            "https:",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }
}
