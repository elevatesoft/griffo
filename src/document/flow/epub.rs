use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
    sync::{Arc, Mutex},
};

use zip::{ZipArchive, result::ZipError};

use super::{
    Block, Contents, FlowDoc, Image, Link, MAX_BLOCKS, OpenError, PREVIEW_BLOCKS, Paragraph,
    Picture,
    docx::relative,
    html::{self, Host, Sheet, Token, Tokens, decode, percent},
    image, text,
};

const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 65_536;
const MAX_TEXT: usize = 64 * 1024 * 1024;
const MAX_PART: usize = 24 * 1024 * 1024;
const MAX_CHAPTERS: usize = 10_000;
const MAX_CONTENTS: usize = 10_000;
const MAX_HEADERS: usize = 64 * 1024 * 1024;
const HEADER: usize = 64 * 1024;
const LONG_HEADER: usize = 1024 * 1024;
const CHAPTER_GAP: f64 = 36.0;

pub(super) type Archive = Arc<Mutex<ZipArchive<File>>>;

struct Book {
    archive: Archive,
    remaining: usize,
    headers: usize,
    sheets: HashMap<String, Option<Arc<Sheet>>>,
    images: HashMap<String, Option<Image>>,
    chapters: HashSet<String>,
    part: String,
}

struct Item {
    path: String,
    kind: String,
    nav: bool,
}

struct Entry {
    title: String,
    level: u8,
    target: Option<String>,
}

pub(super) fn open(
    path: &Path,
    mut preview: Option<&mut dyn FnMut(FlowDoc)>,
) -> Result<FlowDoc, OpenError> {
    let file = File::open(path).map_err(OpenError::Io)?;
    if file.metadata().map_err(OpenError::Io)?.len() > MAX_ARCHIVE {
        return Err(OpenError::TooLarge);
    }
    let zip = ZipArchive::new(file).map_err(|_| OpenError::Damaged)?;
    if zip.len() > MAX_ENTRIES {
        return Err(OpenError::TooLarge);
    }
    let mut book = Book {
        archive: Arc::new(Mutex::new(zip)),
        remaining: MAX_TEXT,
        headers: MAX_HEADERS,
        sheets: HashMap::new(),
        images: HashMap::new(),
        chapters: HashSet::new(),
        part: String::new(),
    };
    if let Some(source) = book.text("META-INF/encryption.xml")?
        && protected(&source)
    {
        return Err(OpenError::Protected);
    }
    let container = book
        .text("META-INF/container.xml")?
        .ok_or(OpenError::Damaged)?;
    let package = attribute(&container, "rootfile", "full-path")
        .and_then(|path| relative("", &path))
        .ok_or(OpenError::Damaged)?;
    let source = book.text(&package)?.ok_or(OpenError::Damaged)?;
    let (items, spine, ncx) = manifest(&source, &package);
    book.chapters = spine.iter().cloned().collect();
    let mut contents: HashMap<String, Vec<(usize, Entry)>> = HashMap::new();
    for (order, entry) in book
        .contents(&items, ncx.as_deref())?
        .into_iter()
        .enumerate()
    {
        if let Some(target) = &entry.target {
            let part = target.split('#').next().unwrap_or(target);
            contents
                .entry(part.into())
                .or_default()
                .push((order, entry));
        }
    }
    let own_contents = contents.keys().any(|part| book.chapters.contains(part));
    let mut blocks = Vec::new();
    let (mut count, mut found) = (0, false);
    for part in &spine {
        let Some(data) = book.bytes(part, MAX_PART)? else {
            continue;
        };
        book.part.clone_from(part);
        let source = html::source(&data);
        let mut chapter = html::read(&source, true, &mut book, MAX_BLOCKS - count)?;
        if chapter.is_empty() {
            chapter.push(Block::Paragraph(Paragraph::default()));
        }
        let mut paragraphs = Vec::new();
        collect(&mut chapter, &mut paragraphs);
        if let Some(first) = paragraphs.first_mut() {
            first.anchors.push(part.clone());
            if found {
                first.style.before = CHAPTER_GAP;
            }
        }
        if own_contents {
            place(&mut paragraphs, contents.remove(part).unwrap_or_default());
        }
        count += paragraphs.len();
        if count >= MAX_BLOCKS {
            return Err(OpenError::TooLarge);
        }
        found = true;
        blocks.append(&mut chapter);
        if blocks.len() >= PREVIEW_BLOCKS
            && let Some(preview) = preview.take()
        {
            preview(FlowDoc {
                blocks: std::mem::take(&mut blocks),
                ..FlowDoc::default()
            });
        }
    }
    if !found {
        return Err(OpenError::Damaged);
    }
    Ok(FlowDoc {
        blocks,
        ..FlowDoc::default()
    })
}

fn collect<'b>(blocks: &'b mut [Block], out: &mut Vec<&'b mut Paragraph>) {
    for block in blocks {
        match block {
            Block::Paragraph(p) => out.push(p),
            Block::Table(table) => {
                for cell in &mut table.cells {
                    collect(&mut cell.blocks, out);
                }
            }
        }
    }
}

fn place(paragraphs: &mut [&mut Paragraph], entries: Vec<(usize, Entry)>) {
    let mut anchors = HashMap::new();
    if !entries.is_empty() {
        for (i, p) in paragraphs.iter().enumerate() {
            for anchor in &p.anchors {
                anchors.entry(anchor.clone()).or_insert(i);
            }
        }
    }
    for p in paragraphs.iter_mut() {
        p.contents = Some(Vec::new());
    }
    for (order, entry) in entries {
        let at = entry
            .target
            .and_then(|target| anchors.get(&target).copied());
        if let Some(p) = paragraphs.get_mut(at.unwrap_or(0)) {
            p.contents.get_or_insert_default().push(Contents {
                title: entry.title,
                level: entry.level,
                order,
            });
        }
    }
}

impl Book {
    fn bytes(&mut self, path: &str, max: usize) -> Result<Option<Vec<u8>>, OpenError> {
        let mut zip = self.archive.lock().map_err(|_| OpenError::Damaged)?;
        let entry = match zip.by_name(path) {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(ZipError::UnsupportedArchive(_)) => return Err(OpenError::Unsupported),
            Err(_) => return Err(OpenError::Damaged),
        };
        let limit = self.remaining.min(max);
        let mut bytes = Vec::new();
        entry
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OpenError::Damaged)?;
        if bytes.len() > limit {
            return Err(OpenError::TooLarge);
        }
        self.remaining -= bytes.len();
        Ok(Some(bytes))
    }

    fn text(&mut self, path: &str) -> Result<Option<String>, OpenError> {
        Ok(self
            .bytes(path, MAX_PART)?
            .map(|data| text::decode(&data).into_owned()))
    }

    fn contents(
        &mut self,
        items: &HashMap<String, Item>,
        ncx: Option<&str>,
    ) -> Result<Vec<Entry>, OpenError> {
        if let Some(item) = items.values().find(|item| item.nav)
            && let Some(source) = self.text(&item.path)?
        {
            let entries = navigation(&source, &item.path);
            if !entries.is_empty() {
                return Ok(entries);
            }
        }
        let item = ncx.and_then(|id| items.get(id)).or_else(|| {
            items
                .values()
                .find(|item| item.kind == "application/x-dtbncx+xml")
        });
        if let Some(item) = item
            && let Some(source) = self.text(&item.path)?
        {
            return Ok(nav_points(&source, &item.path));
        }
        Ok(Vec::new())
    }

    fn header(&mut self, path: &str) -> Option<Image> {
        if self.headers == 0 {
            return None;
        }
        let mut zip = self.archive.lock().ok()?;
        let index = zip.index_for_name(path)?;
        let entry = zip.by_index(index).ok()?;
        if entry.size() > image::MAX_ARCHIVED {
            return None;
        }
        let mut entry = entry.take(LONG_HEADER as u64);
        let mut head = Vec::new();
        let mut size = None;
        for limit in [HEADER.min(self.headers), LONG_HEADER.min(self.headers)] {
            let wanted = limit - head.len();
            if wanted == 0 {
                break;
            }
            let read = entry.by_ref().take(wanted as u64).read_to_end(&mut head);
            if read.is_err() {
                size = None;
                break;
            }
            size = image::size(&head);
            if size.is_some() || head.len() < limit {
                break;
            }
        }
        self.headers -= head.len();
        let (width, height) = size?;
        Some(Image {
            data: Picture::Archived(self.archive.clone(), index),
            width: f64::from(width) * 0.75,
            height: f64::from(height) * 0.75,
            alt: None,
        })
    }
}

impl Host for Book {
    fn link(&self, href: &str) -> Option<Link> {
        let target = resolve(&self.part, href);
        match target {
            Some(target) => {
                let part = target.split('#').next().unwrap_or(&target);
                self.chapters
                    .contains(part)
                    .then(|| Link::Anchor(target.as_str().into()))
            }
            None => href.contains(':').then(|| Link::target(href)).flatten(),
        }
    }

    fn anchor(&self, id: &str) -> String {
        format!("{}#{id}", self.part)
    }

    fn sheet(&mut self, href: &str) -> Option<Arc<Sheet>> {
        let path = relative(&self.part, href)?;
        if let Some(sheet) = self.sheets.get(&path) {
            return sheet.clone();
        }
        let sheet = self
            .bytes(&path, 1024 * 1024)
            .ok()
            .flatten()
            .map(|data| Arc::new(Sheet::parse(&text::decode(&data))));
        self.sheets.insert(path, sheet.clone());
        sheet
    }

    fn image(&mut self, src: &str) -> Option<Image> {
        if html::is_data(src) {
            return Some(image::embedded(html::data_url(src)?)?.0);
        }
        let path = relative(&self.part, src)?;
        if let Some(image) = self.images.get(&path) {
            return image.clone();
        }
        let image = self.header(&path);
        self.images.insert(path, image.clone());
        image
    }
}

fn resolve(part: &str, href: &str) -> Option<String> {
    let (path, fragment) = href.split_once('#').unwrap_or((href, ""));
    let path = if path.is_empty() {
        part.to_owned()
    } else {
        relative(part, path)?
    };
    if fragment.is_empty() {
        return Some(path);
    }
    Some(format!("{path}#{}", percent(fragment)))
}

fn attribute(source: &str, tag: &str, name: &str) -> Option<String> {
    Tokens::new(source, true).find_map(|token| match token {
        Token::Start(t) if t.name == tag => t.attributes.get(name).map(|value| value.into_owned()),
        _ => None,
    })
}

fn protected(source: &str) -> bool {
    let (mut methods, mut items) = (0, 0);
    let mut in_key = false;
    for token in Tokens::new(source, true) {
        match token {
            Token::Start(tag) if tag.name == "encryptedkey" => in_key = !tag.slash,
            Token::End(name) if name == "encryptedkey" => in_key = false,
            Token::Start(tag) if tag.name == "encrypteddata" => items += 1,
            Token::Start(tag) if tag.name == "encryptionmethod" && !in_key => {
                match tag.attributes.get("Algorithm").as_deref() {
                    Some(
                        "http://www.idpf.org/2008/embedding" | "http://ns.adobe.com/pdf/enc#RC",
                    ) => methods += 1,
                    _ => return true,
                }
            }
            _ => {}
        }
    }
    items > methods
}

fn manifest(source: &str, package: &str) -> (HashMap<String, Item>, Vec<String>, Option<String>) {
    let mut items = HashMap::new();
    let (mut main, mut extra) = (Vec::new(), Vec::new());
    let mut ncx = None;
    for token in Tokens::new(source, true) {
        let Token::Start(tag) = token else { continue };
        let get = |name| tag.attributes.get(name);
        match &*tag.name {
            "item" if items.len() < MAX_ENTRIES => {
                if let (Some(id), Some(path)) = (
                    get("id"),
                    get("href").and_then(|href| relative(package, &href)),
                ) {
                    let nav = get("properties")
                        .is_some_and(|p| p.split_ascii_whitespace().any(|p| p == "nav"));
                    let kind = get("media-type").unwrap_or_default().to_ascii_lowercase();
                    items.insert(id.into_owned(), Item { path, kind, nav });
                }
            }
            "spine" => ncx = get("toc").map(|id| id.into_owned()),
            "itemref" if main.len() + extra.len() < MAX_CHAPTERS => {
                if let Some(id) = get("idref") {
                    if get("linear").as_deref() == Some("no") {
                        extra.push(id.into_owned());
                    } else {
                        main.push(id.into_owned());
                    }
                }
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    let spine = main
        .iter()
        .chain(&extra)
        .filter_map(|id| items.get(id))
        .filter(|item| item.kind.is_empty() || item.kind.contains("html"))
        .filter(|item| seen.insert(&item.path))
        .map(|item| item.path.clone())
        .collect();
    (items, spine, ncx)
}

fn title(source: &str) -> String {
    let words: Vec<_> = source.split_whitespace().collect();
    words.join(" ").chars().take(512).collect()
}

fn finish(mut entries: Vec<Entry>) -> Vec<Entry> {
    let mut next = None;
    for entry in entries.iter_mut().rev() {
        entry.title = title(&entry.title);
        if entry.target.is_none() {
            entry.target.clone_from(&next);
        }
        next.clone_from(&entry.target);
    }
    entries.retain(|entry| !entry.title.is_empty() && entry.target.is_some());
    entries
}

fn navigation(source: &str, part: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let typed = source.contains("\"toc\"") || source.contains("'toc'");
    let (mut inside, mut depth, mut label) = (false, 0u8, false);
    for token in Tokens::new(source, true) {
        match token {
            Token::Start(tag) if tag.name == "nav" => {
                let toc = tag
                    .attributes
                    .get("epub:type")
                    .is_some_and(|kind| kind.split_ascii_whitespace().any(|k| k == "toc"));
                inside = toc || !typed;
            }
            Token::End(name) if name == "nav" => {
                if inside && !entries.is_empty() {
                    break;
                }
                inside = false;
            }
            _ if !inside => {}
            Token::Start(tag) if tag.name == "ol" => depth = depth.saturating_add(1),
            Token::End(name) if name == "ol" => depth = depth.saturating_sub(1),
            Token::Start(tag) if tag.name == "li" && entries.len() < MAX_CONTENTS => {
                entries.push(Entry {
                    title: String::new(),
                    level: depth.max(1),
                    target: None,
                });
                label = true;
            }
            Token::End(name) if name == "a" || name == "li" => label = false,
            Token::Start(tag) if tag.name == "a" && label => {
                if let Some(entry) = entries.last_mut() {
                    entry.target = tag
                        .attributes
                        .get("href")
                        .and_then(|href| resolve(part, href.trim()));
                }
            }
            Token::Text(source) if label => {
                if let Some(entry) = entries.last_mut() {
                    entry.title.push_str(&decode(source));
                }
            }
            _ => {}
        }
    }
    finish(entries)
}

fn nav_points(source: &str, part: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut label = false;
    for token in Tokens::new(source, true) {
        match token {
            Token::Start(tag) if tag.name == "navpoint" && entries.len() < MAX_CONTENTS => {
                open.push(entries.len());
                entries.push(Entry {
                    title: String::new(),
                    level: open.len().min(255) as u8,
                    target: None,
                });
            }
            Token::End(name) if name == "navpoint" => {
                open.pop();
            }
            Token::Start(tag) if tag.name == "navlabel" => label = true,
            Token::End(name) if name == "navlabel" => label = false,
            Token::Start(tag) if tag.name == "content" => {
                if let Some(&i) = open.last() {
                    entries[i].target = tag
                        .attributes
                        .get("src")
                        .and_then(|src| resolve(part, src.trim()));
                }
            }
            Token::Text(source) if label => {
                if let Some(&i) = open.last() {
                    entries[i].title.push_str(&decode(source));
                }
            }
            _ => {}
        }
    }
    finish(entries)
}

#[cfg(test)]
mod tests;
