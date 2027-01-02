use std::fs;
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    process::Command,
};

use super::{FixedPdf, OpenError, OutlineEntry, SaveError, SaveGate, Theme, file_save};
use crate::document::PageRect;
use hayro::hayro_syntax::object::{Name, Object};

fn bookmarked_pdf() -> Vec<u8> {
    bookmarked_pdf_with_section(b"/A << /S /GoTo /D [4 0 R /Fit] >>", false)
}

fn bookmarked_pdf_with_invisible_text() -> Vec<u8> {
    bookmarked_pdf_with_section(b"/A << /S /GoTo /D [4 0 R /Fit] >>", true)
}

fn bookmarked_pdf_with_section(section: &[u8], invisible: bool) -> Vec<u8> {
    let stream = |word, shade| {
        let draw_mode = if invisible { "3 Tr " } else { "" };
        let body = format!(
            "{shade} g 30 150 45 55 re f\nBT /F1 24 Tf {draw_mode}50 55 Td ({word}) Tj ET\n"
        );
        format!("<< /Length {} >>\nstream\n{body}endstream", body.len())
    };
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 7 0 R >> >> /Contents 5 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".into(),
        stream("First page, REMOVED-7D92A1", 0.0),
        stream("Second page", 0.5),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /Outlines /First 9 0 R /Last 9 0 R /Count 2 >>".into(),
        "<< /Title (Chapter) /Parent 8 0 R /First 10 0 R /Last 10 0 R /Count 1 /Dest [3 0 R /Fit] >>".into(),
        format!("<< /Title (Section) /Parent 9 0 R {} >>", std::str::from_utf8(section).unwrap()),
    ])
}

#[test]
fn outline_tolerates_a_bad_destination_and_next_cycle() {
    let warning = bookmarked_pdf_with_section(b"/Dest [99 0 R /Fit] /Next 10 0 R", false);
    let doc = FixedPdf::from_bytes(warning, None).unwrap();
    let entries = doc.outline();
    assert!(
        entries
            .iter()
            .any(|entry| entry.title == "Chapter" && entry.page == Some(0))
    );
    assert!(
        entries
            .iter()
            .all(|entry| entry.title != "Section" || entry.page.is_none())
    );
    assert!(entries.len() < 20_000);
}

fn pdf(objects: &[String]) -> Vec<u8> {
    let mut file = String::from("%PDF-1.4\n");
    let mut xref = String::from("0000000000 65535 f \n");
    for (i, object) in objects.iter().enumerate() {
        xref += &format!("{:010} 00000 n \n", file.len());
        file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let start = file.len();
    let size = objects.len() + 1;
    file += &format!(
        "xref\n0 {size}\n{xref}trailer\n<< /Root 1 0 R /Size {size} >>\nstartxref\n{start}\n%%EOF\n"
    );
    file.into_bytes()
}

fn incremental_fixture() -> Vec<u8> {
    let mut bytes = bookmarked_pdf_with_invisible_text();
    let text = std::str::from_utf8(&bytes).unwrap();
    let prior = text
        .rsplit_once("startxref\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let prior: usize = prior.parse().unwrap();
    let size: usize = text
        .rsplit_once("/Size ")
        .unwrap()
        .1
        .split_ascii_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let object_offset = bytes.len();
    bytes.extend(format!("{size} 0 obj\n<< /Title (Updated PDF) >>\nendobj\n").bytes());
    let xref = bytes.len();
    bytes.extend(format!("xref\n{size} 1\n{object_offset:010} 00000 n \ntrailer\n<< /Size {} /Root 1 0 R /Info {size} 0 R /Prev {prior} >>\nstartxref\n{xref}\n%%EOF\n", size+1).bytes());
    bytes
}

#[test]
fn outline_resolves_nested_bookmarks_and_local_go_to_actions() {
    let doc = FixedPdf::from_bytes(bookmarked_pdf(), None).unwrap();
    assert_eq!(
        doc.outline(),
        &[
            OutlineEntry {
                title: "Chapter".into(),
                page: Some(0),
                depth: 0
            },
            OutlineEntry {
                title: "Section".into(),
                page: Some(1),
                depth: 1
            },
        ],
    );
}

#[test]
fn saves_a_readable_copy_without_touching_an_existing_file() {
    let dir = std::env::temp_dir().join(format!("griffo-engine-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let input = dir.join("original.pdf");
    let output = dir.join("edited.pdf");
    let verbatim = bookmarked_pdf();
    fs::write(&input, &verbatim).unwrap();
    let verbatim_doc = FixedPdf::open(&input, None).unwrap();
    let original_raster = verbatim_doc.render(1, 240, Theme::Light).unwrap();
    verbatim_doc.save_in_place(&[1]).unwrap();
    let saved = FixedPdf::open(&input, None).unwrap();
    assert_eq!(
        saved.render(0, 240, Theme::Light).unwrap().rgba,
        original_raster.rgba
    );
    let source = incremental_fixture();
    fs::write(&input, &source).unwrap();
    let attr = "com.apple.metadata:_kMDItemUserTags";
    assert!(
        Command::new("/usr/bin/xattr")
            .args(["-w", attr, "(Blue)"])
            .arg(&input)
            .status()
            .unwrap()
            .success()
    );
    fs::set_permissions(&input, fs::Permissions::from_mode(0o4640)).unwrap();
    let doc = FixedPdf::open(&input, None).unwrap();
    for invalid in [&[][..], &[1, 0], &[0, 0], &[2]] {
        assert!(matches!(
            doc.save_copy(&output, invalid),
            Err(SaveError::InvalidPages)
        ));
    }
    assert!(matches!(
        doc.save_copy(&input, &[1]),
        Err(SaveError::Exists)
    ));
    doc.save_copy(&output, &[1]).unwrap();
    assert_eq!(fs::metadata(&output).unwrap().mode() & 0o7777, 0o640);
    let output_attrs = Command::new("/usr/bin/xattr")
        .arg(&output)
        .output()
        .unwrap();
    assert!(output_attrs.status.success());
    assert!(!String::from_utf8_lossy(&output_attrs.stdout).contains(attr));
    assert_eq!(doc.pages().len(), 2);
    assert_eq!(fs::read(input).unwrap(), source);
    let edited = fs::read(&output).unwrap();
    let copy = FixedPdf::open(&output, None).unwrap();
    assert_eq!(copy.pages().len(), 1);
    assert_eq!(copy.search_page(0, "second page").len(), 1);
    assert!(copy.search_page(0, "first page").is_empty());
    assert!(
        copy.outline()
            .iter()
            .any(|entry| entry.title == "Section" && entry.page == Some(0)),
        "{:?}",
        copy.outline()
    );
    let mut physical_pages = 0;
    for object in copy.pdf.objects() {
        match object {
            Object::Dict(dict)
                if dict
                    .get::<Name<'_>>(b"Type")
                    .is_some_and(|n| n.as_ref() == b"Page") =>
            {
                physical_pages += 1
            }
            Object::Stream(stream) => assert!(
                !stream
                    .decoded()
                    .unwrap()
                    .windows(b"REMOVED-7D92A1".len())
                    .any(|w| w == b"REMOVED-7D92A1")
            ),
            _ => {}
        }
    }
    assert_eq!(physical_pages, 1);
    assert!(
        !edited
            .windows(b"REMOVED-7D92A1".len())
            .any(|w| w == b"REMOVED-7D92A1")
    );
    assert_eq!(edited.windows(9).filter(|w| *w == b"startxref").count(), 1);
    assert!(matches!(
        doc.save_copy(&output, &[0]),
        Err(SaveError::Exists)
    ));
    assert_eq!(fs::read(output).unwrap(), edited);

    let truncated = source.strip_suffix(b"%%EOF\n").unwrap().to_vec();
    let recovered = FixedPdf::from_bytes(truncated, None).unwrap();
    let rejected = dir.join("rejected.pdf");
    assert!(matches!(
        recovered.save_copy(&rejected, &[1]),
        Err(SaveError::Damaged)
    ));
    assert!(!rejected.exists());
}

#[test]
fn corrupt_page_content_does_not_prevent_rendering_other_pages() {
    let mut bytes = bookmarked_pdf();
    let at = bytes
        .windows(15)
        .position(|w| w == b"/Contents 5 0 R")
        .unwrap();
    bytes[at + 10] = b'0';
    let doc = FixedPdf::from_bytes(bytes, None).unwrap();
    assert_eq!(doc.pages().len(), 2);
    assert!(matches!(
        doc.render(0, 300, Theme::Light),
        Err(OpenError::Damaged)
    ));
    assert!(doc.render(1, 300, Theme::Light).is_ok());
}

#[test]
fn find_recognizes_a_tight_implicit_word_space() {
    let content = "BT /F1 20 Tf 30 40 Td [(type) -190 (theory)] TJ ET\n";
    let doc = FixedPdf::from_bytes(
        pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".into(),
            format!("<< /Length {} >>\nstream\n{content}endstream", content.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        ]),
        None,
    )
    .unwrap();
    assert_eq!(doc.search_page(0, "TYPE THEORY").len(), 1);
    assert!(doc.search_page(0, "typetheory").is_empty());
}

#[test]
fn thin_butt_capped_rule_does_not_widen_the_reader_column() {
    let content = "0 J 0.4 w 79 700 m 540 700 l S\n";
    let doc = FixedPdf::from_bytes(
        pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>".into(),
            format!(
                "<< /Length {} >>\nstream\n{content}endstream",
                content.len()
            ),
        ]),
        None,
    )
    .unwrap();
    let bounds = doc.content_bounds(0).unwrap();
    assert_eq!((bounds.visible.x, bounds.visible.width), (79.0, 461.0));
    assert!(bounds.all_sides.x < 79.0);
    let crop = PageRect {
        x: 78.0,
        y: 91.0,
        width: 463.0,
        height: 2.0,
    };
    for theme in [Theme::Light, Theme::Dark] {
        let raster = doc.render(0, 1224, theme).unwrap();
        assert!(doc.pages()[0].crop_is_clear(
            crop,
            (raster.width, raster.height),
            &raster.rgba,
            theme
        ));
    }
}

#[test]
fn object_copy_retains_inheritance_streams_named_links_and_labels() {
    use super::write_pdf;
    use hayro::hayro_syntax::object::{Array, Dict, ObjectIdentifier, Stream};

    let content = "0.57 g 25 25 40 40 re f\n";
    let bytes = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [0 << /P (A-) /S /D >>] >> /Names << /Dests 10 0 R >> >>".into(),
        "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] /MediaBox [0 0 140 160] /Rotate 90 /Resources << >> >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Annots [8 0 R 9 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 7 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{content}endstream", content.len()),
        "<< /Length 4 >>\nstream\nq Q\nendstream".into(),
        "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest (deleted) >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [12 12 30 30] /A << /S /GoTo /D (retained) >> >>".into(),
        "<< /Names [(deleted) [4 0 R /Fit] (retained) [5 0 R /XYZ 0 100 1]] >>".into(),
    ]);
    let source = FixedPdf::from_bytes(bytes, None).unwrap();
    let saved = source.rewrite(&[0, 2]).unwrap();
    let copy = FixedPdf::from_bytes(saved, None).unwrap();
    assert_eq!(copy.pdf.xref().raw_trailers().unwrap().len(), 1);
    let xref = copy.pdf.xref();
    let id = |number| ObjectIdentifier::new(number, 0);
    assert!(xref.raw_object(id(4)).is_none());
    assert!(xref.raw_object(id(7)).is_none());
    assert_eq!(
        xref.get::<Stream<'_>>(id(6)).unwrap().raw_data(),
        content.as_bytes()
    );
    let no_target = xref.get::<Dict<'_>>(id(8)).unwrap();
    assert!(!no_target.contains_key(b"Dest"));
    let retained = xref.get::<Dict<'_>>(id(9)).unwrap();
    assert!(retained.contains_key(b"A"));
    let tree = xref.get::<Dict<'_>>(id(10)).unwrap();
    assert_eq!(
        tree.get::<Array<'_>>(b"Names").unwrap().raw_iter().count(),
        2
    );
    assert_eq!(copy.pages()[0].width, 160.0);
    assert_eq!(copy.pages()[0].height, 140.0);
    let rewritten_again = write_pdf::delete(&copy.pdf, &[1]).unwrap();
    assert_eq!(
        FixedPdf::from_bytes(rewritten_again, None)
            .unwrap()
            .pages()
            .len(),
        1
    );
}

#[test]
fn refuses_signed_documents_before_rewriting() {
    let mut bytes = bookmarked_pdf();
    let at = bytes.windows(11).position(|w| w == b"/Type /Font").unwrap();
    bytes[at..at + 11].copy_from_slice(b"/Type /Sig ");
    let doc = FixedPdf::from_bytes(bytes, None).unwrap();
    assert!(matches!(
        doc.save_copy(std::path::Path::new("unused.pdf"), &[1]),
        Err(SaveError::Signed)
    ));
}

#[test]
fn editability_reports_document_wide_restrictions_without_saving() {
    let open = |catalog: &str, count: usize, form: &str, child: &str| {
        let kids = if count == 1 { "3 0 R" } else { "3 0 R 4 0 R" };
        FixedPdf::from_bytes(
            pdf(&[
                format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
                format!("<< /Type /Pages /Kids [{kids}] /Count {count} /MediaBox [0 0 300 300] >>"),
                "<< /Type /Page /Parent 2 0 R >>".into(),
                "<< /Type /Page /Parent 2 0 R >>".into(),
                form.into(),
                child.into(),
            ]),
            None,
        )
        .unwrap()
    };
    assert!(open("", 2, "null", "null").check_editability().is_ok());
    assert!(matches!(
        open("", 1, "null", "null").check_editability(),
        Err(SaveError::OnePage)
    ));
    assert!(matches!(
        open("/Perms <<>>", 2, "null", "null").check_editability(),
        Err(SaveError::Signed)
    ));
    assert!(matches!(
        open("/AcroForm 5 0 R", 2, "<< /XFA [] >>", "null").check_editability(),
        Err(SaveError::Xfa)
    ));
    assert!(matches!(
        open(
            "/AcroForm 5 0 R",
            2,
            "<< /Fields [<< /T (group) /Kids [6 0 R] >>] >>",
            "<< /FT /Sig /T (signature) >>",
        )
        .check_editability(),
        Err(SaveError::Signed)
    ));
}

#[test]
fn raster_validation_rejects_a_changed_page_in_a_large_batch() {
    let count = 36usize;
    let last = count + 3;
    let make = |change: bool| {
        let kids: String = (3..last).map(|id| format!("{id} 0 R ")).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} /MediaBox [0 0 300 300] >>"),
        ];
        for id in 3..last {
            let contents = if change && id == last - 1 {
                format!("/Contents {last} 0 R")
            } else {
                String::new()
            };
            objects.push(format!("<< /Type /Page /Parent 2 0 R {contents} >>"));
        }
        let stream = "0 0 300 300 re f\n";
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}endstream",
            stream.len()
        ));
        FixedPdf::from_bytes(pdf(&objects), None).unwrap()
    };
    let original = make(false);
    let kept: Vec<_> = (0..count).collect();
    assert!(original.validate_rasters(&make(false), &kept).is_ok());
    assert!(matches!(
        original.validate_rasters(&make(true), &kept),
        Err(SaveError::Fidelity)
    ));
}

#[test]
fn in_place_save_preserves_mode_and_xattrs_and_refuses_external_edits() {
    let dir = std::env::temp_dir().join(format!("griffo-in-place-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("original.pdf");
    let moved = dir.join("other.pdf");
    let bytes = bookmarked_pdf_with_invisible_text();
    fs::write(&source, &bytes).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).unwrap();
    let attr = "com.apple.metadata:_kMDItemUserTags";
    assert!(
        Command::new("/usr/bin/xattr")
            .args(["-w", attr, "(Blue)"])
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    let before = FixedPdf::open(&source, None).unwrap();
    let inode = fs::metadata(&source).unwrap().ino();
    assert!(matches!(
        before.save_in_place(&[]),
        Err(SaveError::InvalidPages)
    ));
    assert_eq!(fs::read(&source).unwrap(), bytes);
    before.save_in_place(&[1]).unwrap();
    assert_eq!(before.pages().len(), 2);
    let after = FixedPdf::open(&source, None).unwrap();
    let meta = fs::metadata(&source).unwrap();
    assert_ne!(meta.ino(), inode);
    assert_eq!(meta.permissions().mode() & 0o777, 0o640);
    let xattr = Command::new("/usr/bin/xattr")
        .args(["-p", attr])
        .arg(&source)
        .output()
        .unwrap();
    assert!(xattr.status.success());
    assert_eq!(xattr.stdout, b"(Blue)\n");
    assert_eq!(after.pages().len(), 1);
    assert_eq!(after.search_page(0, "second page").len(), 1);
    let saved = fs::read(&source).unwrap();
    assert!(matches!(
        before.save_in_place(&[0]),
        Err(SaveError::SourceChanged)
    ));
    assert_eq!(fs::read(&source).unwrap(), saved);

    fs::rename(&source, &moved).unwrap();
    fs::write(&source, &saved).unwrap();
    assert!(matches!(
        after.save_in_place(&[0]),
        Err(SaveError::SourceChanged)
    ));
    assert_eq!(fs::read(&source).unwrap(), saved);
    assert_eq!(fs::read(&moved).unwrap(), saved);

    let external = FixedPdf::open(&source, None).unwrap();
    fs::write(&source, &bytes).unwrap();
    assert!(matches!(
        external.save_in_place(&[0]),
        Err(SaveError::SourceChanged)
    ));
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_file(source).unwrap();
    fs::remove_file(moved).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn an_abandoned_save_leaves_the_original_and_no_other_file() {
    let dir = std::env::temp_dir().join(format!("griffo-abandon-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("original.pdf");
    let bytes = bookmarked_pdf_with_invisible_text();
    fs::write(&source, &bytes).unwrap();
    let document = FixedPdf::open(&source, None).unwrap();
    let gate = SaveGate::default();
    assert!(gate.abandon());
    assert!(matches!(
        document.replace_original(&[1], &gate),
        Err(SaveError::Io(_))
    ));
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    let gate = SaveGate::default();
    document.replace_original(&[1], &gate).unwrap();
    assert!(!gate.abandon());
    assert_eq!(FixedPdf::open(&source, None).unwrap().pages().len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn metadata_changes_neither_look_like_damage_nor_block_or_leave_a_save() {
    let dir = std::env::temp_dir().join(format!("griffo-metadata-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let source = dir.join("original.pdf");
    let copy = dir.join("copy.pdf");
    fs::write(&source, bookmarked_pdf_with_invisible_text()).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
    let set = |name: &str, value: &str| {
        let done = Command::new("/usr/bin/xattr")
            .args(["-w", name, value])
            .arg(&source)
            .status()
            .unwrap();
        assert!(done.success());
    };
    let read = |name: &str| {
        let shown = Command::new("/usr/bin/xattr")
            .args(["-p", name])
            .arg(&source)
            .output()
            .unwrap();
        assert!(shown.status.success());
        shown.stdout
    };
    let used = "com.elevatesoft.griffo.test-used";
    let tags = "com.apple.metadata:_kMDItemUserTags";

    let meta = fs::metadata(&source).unwrap();
    let opening = file_save::Source::for_open(source.clone(), source.clone(), &meta);
    set(used, "1");
    let later = fs::metadata(&source).unwrap();
    assert_ne!(
        (meta.ctime(), meta.ctime_nsec()),
        (later.ctime(), later.ctime_nsec())
    );
    opening.check().unwrap();

    let document = FixedPdf::open(&source, None).unwrap();
    set(tags, "(Red)");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    document.save_copy(&copy, &[1]).unwrap();
    assert_eq!(fs::metadata(&copy).unwrap().mode() & 0o777, 0o600);
    document.save_in_place(&[1]).unwrap();
    assert_eq!(FixedPdf::open(&source, None).unwrap().pages().len(), 1);
    assert_eq!(fs::metadata(&source).unwrap().mode() & 0o777, 0o600);
    assert_eq!(read(tags), b"(Red)\n");
    assert_eq!(read(used), b"1\n");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn maps_paper_chart_and_scan_without_recoloring_rgb_images_or_changing_opacity() {
    let content = "1 g 0 0 100 100 re f\n0.7 0.45 0.2 rg 10 50 30 30 re f\nq /Fade gs 0 g 10 10 30 30 re f Q\nq 30 0 0 30 60 50 cm /Photo Do Q\n";
    let scan = "q 100 0 0 100 0 0 cm /Scan Do Q\n";
    let doc = FixedPdf::from_bytes(pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /ExtGState << /Fade << /ca 0.5 >> >> /XObject << /Photo 7 0 R >> >> /Contents 5 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject << /Scan 8 0 R >> >> /Contents 6 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{content}endstream", content.len()),
        format!("<< /Length {} >>\nstream\n{scan}endstream", scan.len()),
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 26 >>\nstream\n644c329acb318a1d4a0959aa>\nendstream".into(),
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 10 >>\nstream\n002080ff>\nendstream".into(),
    ]), None).unwrap();
    let light = doc.render(0, 100, Theme::Light).unwrap();
    let dark = doc.render(0, 100, Theme::Dark).unwrap();
    let sample = |raster: &crate::document::Raster, x: usize, y: usize| {
        raster.rgba.as_chunks::<4>().0[y * raster.width + x]
    };
    assert_eq!(sample(&light, 5, 5), [255; 4]);
    assert_eq!(sample(&dark, 5, 5), [26, 26, 26, 255]);
    let chart = sample(&light, 20, 30);
    assert_eq!(sample(&dark, 20, 30), super::dark_paint(chart));
    assert_eq!(sample(&light, 20, 75), [127, 127, 127, 255]);
    assert_eq!(sample(&dark, 20, 75), [128, 128, 128, 255]);
    for y in 20..50 {
        for x in 60..90 {
            assert_eq!(sample(&light, x, y), sample(&dark, x, y));
        }
    }
    assert_ne!(sample(&light, 65, 25), sample(&light, 80, 40));
    let scan_light = doc.render(1, 100, Theme::Light).unwrap();
    let scan_dark = doc.render(1, 100, Theme::Dark).unwrap();
    assert_eq!(sample(&scan_light, 25, 25), [0, 0, 0, 255]);
    assert_eq!(sample(&scan_dark, 25, 25), [230, 230, 230, 255]);
    assert_eq!(sample(&scan_dark, 75, 75), [26, 26, 26, 255]);
}

fn margin_pdf(contents: &str, extras: &str, objects: &[&str]) -> FixedPdf {
    let bytes = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 4 0 R {extras} >>"),
        format!(
            "<< /Length {} >>\nstream\n{contents}\nendstream",
            contents.len()
        ),
    ]
    .into_iter()
    .chain(objects.iter().map(|s| s.to_string()))
    .collect::<Vec<_>>());
    FixedPdf::from_bytes(bytes, None).unwrap()
}

#[test]
fn content_bounds_keep_faint_marks_footer_and_widget_on_white_paper() {
    let doc = margin_pdf(
        "1 g 0 0 200 300 re f\n0.995 g 27 251 1 1 re f\n0 g BT /F1 10 Tf 91 23 Td (12) Tj ET",
        "/Resources << /Font << /F1 5 0 R >> >> /Annots [6 0 R]",
        &[
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            "<< /Type /Annot /Subtype /Widget /FT /Tx /Rect [145 129 180 154] /V (Note) >>",
        ],
    );
    let measured = doc.content_bounds(0).unwrap();
    let bounds = measured.all_sides;
    assert!(bounds.x > 0.0 && bounds.x <= 27.0);
    assert!(bounds.y > 0.0 && bounds.y <= 48.0);
    assert!(bounds.x + bounds.width >= 180.0 && bounds.x + bounds.width < 200.0);
    assert!(bounds.y + bounds.height >= 277.0 && bounds.y + bounds.height < 300.0);
    assert_eq!(
        measured.top_bottom,
        PageRect {
            x: 0.0,
            width: 200.0,
            ..bounds
        }
    );
    for theme in [Theme::Light, Theme::Dark] {
        let raster = doc.render(0, 400, theme).unwrap();
        for proposed in [bounds, measured.top_bottom] {
            assert_eq!(
                doc.checked_content_bounds(0, proposed, &raster, theme),
                Some(proposed)
            );
        }
    }
    assert_eq!(doc.content_bounds(1), None);
}

#[test]
fn content_bounds_leave_edge_images_and_nonpaper_fills_whole() {
    let full = PageRect {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 300.0,
    };
    for content in [
        "0.995 g 0 0 200 300 re f",
        "q 160 0 0 200 0 40 cm /Picture Do Q",
        "q 160 0 0 200 3 40 cm /Picture Do Q",
        "q 200 0 0 300 0 0 cm /Picture Do Q",
        "0 g 30 140 20 10 re f\nq 0 0 200 300 re 20 20 160 260 re W* n 1 g 0 0 200 300 re f Q",
    ] {
        let doc = margin_pdf(
            content,
            "/Resources << /XObject << /Picture 5 0 R >> >>",
            &[
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 4 >>\nstream\n80>\nendstream",
            ],
        );
        let measured = doc.content_bounds(0).unwrap();
        assert_eq!(measured.all_sides, full, "{content}");
        assert_eq!(measured.top_bottom, full, "{content}");
    }
}

#[test]
fn content_bounds_include_a_visible_annotation_appearance() {
    let ink = "0 g 0 0 12 12 re f";
    let appearance = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 12 12] /Resources <<>> /Length {} >>\nstream\n{ink}\nendstream",
        ink.len()
    );
    let doc = margin_pdf(
        "1 g 0 0 200 300 re f\n0 g 100 140 4 4 re f",
        "/Annots [5 0 R]",
        &[
            "<< /Type /Annot /Subtype /Square /Rect [23 260 35 272] /AP << /N 6 0 R >> >>",
            &appearance,
        ],
    );
    let bounds = doc.content_bounds(0).unwrap().all_sides;
    assert!(bounds.x > 0.0 && bounds.x <= 23.0);
    assert!(bounds.y > 0.0 && bounds.y <= 28.0);
    let raster = doc.render(0, 200, Theme::Light).unwrap();
    let offset = (31 * raster.width + 26) * 4;
    assert_eq!(raster.rgba[offset..offset + 4], [0, 0, 0, 255]);
    assert_eq!(
        doc.checked_content_bounds(0, bounds, &raster, Theme::Light),
        Some(bounds)
    );
}

#[test]
fn content_bounds_use_rotated_crop_coordinates_and_include_strokes() {
    let doc = margin_pdf(
        "1 g 20 40 160 220 re f\n0 G 2 w 40 70 m 150 200 l S\n0 g 90 160 10 10 re f",
        "/CropBox [20 40 180 260] /Rotate 90",
        &[],
    );
    let bounds = doc.content_bounds(0).unwrap().all_sides;
    assert!(bounds.x > 0.0 && bounds.x < 30.0);
    assert!(bounds.y > 0.0 && bounds.y < 20.0);
    assert!(bounds.x + bounds.width > 160.0 && bounds.x + bounds.width < 220.0);
    assert!(bounds.y + bounds.height > 130.0 && bounds.y + bounds.height < 160.0);
    let raster = doc.render(0, 480, Theme::Light).unwrap();
    assert_eq!(
        doc.checked_content_bounds(0, bounds, &raster, Theme::Light),
        Some(bounds)
    );
    let too_small = PageRect {
        x: 130.0,
        y: 75.0,
        width: 10.0,
        height: 10.0,
    };
    assert_eq!(
        doc.checked_content_bounds(0, too_small, &raster, Theme::Light),
        Some(PageRect {
            x: 0.0,
            y: 0.0,
            width: 220.0,
            height: 160.0
        }),
    );
}

#[test]
fn pdf_bounds_can_run_on_an_independent_worker() {
    let doc = margin_pdf("0 g 90 130 10 10 re f", "", &[]);
    std::thread::scope(|scope| {
        let result = scope.spawn(|| doc.content_bounds(0));
        let raster = doc.render(0, 200, Theme::Light).unwrap();
        assert_eq!(raster.width, 200);
        assert!(result.join().unwrap().unwrap().all_sides.width < 200.0);
    });
}
