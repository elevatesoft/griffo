import sys
from pathlib import Path
from zipfile import ZIP_STORED, ZipFile, ZipInfo


def pdf():
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [4 0 R 6 0 R 8 0 R] /Count 3 >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    for n, phrase in enumerate(["First page: needle.", "Second page: a needle and a needle.", "Third page: end of sample."]):
        content = f"BT /F1 18 Tf 96 632 Td ({phrase}) Tj ET\n".encode("ascii")
        objects.extend([
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {5 + 2*n} 0 R >>".encode("ascii"),
            f"<< /Length {len(content)} >>\nstream\n".encode("ascii") + content + b"endstream",
        ])
    data = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for index, body in enumerate(objects, 1):
        offsets.append(len(data))
        data.extend(f"{index} 0 obj\n".encode("ascii") + body + b"\nendobj\n")
    xref = len(data)
    data.extend(f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode("ascii"))
    data.extend(b"".join(f"{offset:010d} 00000 n \n".encode("ascii") for offset in offsets))
    data.extend(f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode("ascii"))
    return bytes(data), xref


def docx(path):
    main = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
    relationships = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    package = "http://schemas.openxmlformats.org/package/2006"
    parts = {
        "[Content_Types].xml": (
            f'<Types xmlns="{package}/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
            "</Types>"
        ),
        "_rels/.rels": (
            f'<Relationships xmlns="{package}/relationships">'
            f'<Relationship Id="rId1" Type="{relationships}/officeDocument" Target="word/document.xml"/>'
            "</Relationships>"
        ),
        "word/document.xml": (
            f'<w:document xmlns:w="{main}"><w:body>'
            '<w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Fixture heading</w:t></w:r></w:p>'
            "<w:p><w:r><w:t>An original DOCX line: café, Needle, needle.</w:t></w:r></w:p>"
            "</w:body></w:document>"
        ),
    }
    with ZipFile(path, "w", compression=ZIP_STORED) as archive:
        for name, content in parts.items():
            archive.writestr(ZipInfo(name), content)


def main(output):
    output.mkdir(parents=True, exist_ok=True)
    data, xref = pdf()
    (output / "pages.pdf").write_bytes(data)
    (output / "truncated.pdf").write_bytes(data[:xref])
    (output / "sample.txt").write_text("Synthetic text: café, needle, needle.\n", encoding="utf-8")
    (output / "sample.md").write_text("# Fixture heading\n\nA **needle** and a needle.\n\n## Second heading\n\nEnd.\n", encoding="utf-8")
    (output / "sample.rtf").write_bytes(br"{\rtf1\ansi First line: \b Needle\b0, needle.\par End.}")
    (output / "unsupported.odp").write_bytes(b"Synthetic unsupported extension.\n")
    docx(output / "sample.docx")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 make-fixtures.py OUTPUT_DIRECTORY")
    main(Path(sys.argv[1]))
