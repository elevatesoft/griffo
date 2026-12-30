use super::{FixedPdf, OpenError, OutlineEntry, Theme};
use crate::document::PageRect;

fn bookmarked_pdf() -> Vec<u8> {
    bookmarked_pdf_with_section(b"/A << /S /GoTo /D [4 0 R /Fit] >>")
}

fn bookmarked_pdf_with_section(section: &[u8]) -> Vec<u8> {
    let stream = |word, shade| {
        let body = format!("{shade} g 30 150 45 55 re f\nBT /F1 24 Tf 50 55 Td ({word}) Tj ET\n");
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
    let warning = bookmarked_pdf_with_section(b"/Dest [99 0 R /Fit] /Next 10 0 R");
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
