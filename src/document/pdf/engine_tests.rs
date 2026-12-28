use std::fs;

use super::{FixedPdf, OutlineEntry, SaveError};

fn bookmarked_pdf() -> Vec<u8> {
    let stream = |word| {
        let body = format!("BT /F1 24 Tf 50 55 Td ({word}) Tj ET\n");
        format!("<< /Length {} >>\nstream\n{body}endstream", body.len())
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 7 0 R >> >> /Contents 5 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".into(),
        stream("First page"),
        stream("Second page"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /Outlines /First 9 0 R /Last 9 0 R /Count 2 >>".into(),
        "<< /Title (Chapter) /Parent 8 0 R /First 10 0 R /Last 10 0 R /Count 1 /Dest [3 0 R /Fit] >>".into(),
        "<< /Title (Section) /Parent 9 0 R /A << /S /GoTo /D [4 0 R /Fit] >> >>".into(),
    ];
    let mut file = String::from("%PDF-1.4\n");
    let mut xref = String::from("0000000000 65535 f \n");
    for (i, object) in objects.iter().enumerate() {
        xref += &format!("{:010} 00000 n \n", file.len());
        file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let start = file.len();
    file += &format!(
        "xref\n0 11\n{xref}trailer\n<< /Root 1 0 R /Size 11 >>\nstartxref\n{start}\n%%EOF\n"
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
    let source = bookmarked_pdf();
    fs::write(&input, &source).unwrap();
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
    assert_eq!(doc.pages().len(), 2);
    assert_eq!(fs::read(input).unwrap(), source);
    let edited = fs::read(&output).unwrap();
    let copy = FixedPdf::open(&output, None).unwrap();
    assert_eq!(copy.pages().len(), 1);
    assert_eq!(copy.search_page(0, "second page").len(), 1);
    assert!(copy.search_page(0, "first page").is_empty());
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
