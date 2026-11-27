"""Generate small regression archives and large deterministic benchmark archives."""
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent / "fixtures"
ROOT.mkdir(parents=True, exist_ok=True)


def archive(name, entries):
    with ZipFile(ROOT / name, "w", ZIP_DEFLATED) as z:
        for path, data in entries.items():
            z.writestr(ZipInfo(path), data, compress_type=ZIP_DEFLATED)


def epub(name, chapters):
    entries = {"META-INF/container.xml": '<container><rootfile fullpath="OPS/book.opf"/></container>'}
    manifest = []
    spine = []
    for i, data in enumerate(chapters):
        path = f"{i}.xhtml"
        entries[f"OPS/{path}"] = data
        manifest.append(f'<item id="c{i}" href="./{path}" media-type="application/xhtml+xml"/>')
        spine.append(f'<itemref idref="c{i}"/>')
    entries["OPS/nav.xhtml"] = "<html><body>navigation</body></html>"
    entries["OPS/book.opf"] = (
        "<package><manifest>" + "".join(manifest)
        + '<item id="nav" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>'
        + "</manifest><spine>" + "".join(spine) + '<itemref idref="nav"/></spine></package>'
    )
    archive(name, entries)


def xhtml(body):
    return '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Hidden</title></head><body>' + body + '</body></html>'


para = "<p>漢<span> 字</span> 𠀀 &amp; &nbsp; &shy; &NotEqualTilde; &#x20000;<br/>next</p>"
epub("sample.epub", [
    xhtml("<h1>Title</h1><section><div>" + para + "</div></section>"
          "<script>hidden</script><style>hidden</style><noscript>hidden</noscript>"
          "<svg><text>hidden</text></svg><math><mi>hidden</mi></math>"
          "<p>break<br/><br/><br/><br/>after</p>"),
    xhtml("<p>a<![CDATA[not HTML text]]>b</p>"),
    "<html><body><p>rollback first<div>legacy &copy<p>last<br>end",
    xhtml("<table>outside<tr><td><p>cell</p></td></tr></table>"),
    xhtml("<p>before<textarea>\nraw &amp; &lt;p&gt;</textarea>after</p>"),
    "<html><body><p>invalid</p></body></html>".encode().replace(b"invalid", b"invalid \xff"),
    xhtml("<p>numeric &#128; and &#0;</p>"),
    xhtml("<p>bare & ampersand and &notit;</p>"),
])
epub("large.epub", [xhtml(para * 100_000)])

odt_p = '<text:p>漢𠀀<text:span> span</text:span><text:s text:c="3"/>X<text:tab/>T<text:line-break/>end &amp; <![CDATA[raw]]></text:p>'
odt_header = '<office:document-content xmlns:office="urn:office" xmlns:text="urn:text" xmlns:table="urn:table">'
archive("sample.odt", {"content.xml": odt_header + "<text:h>Heading</text:h>" + odt_p
    + "<table:table><table:table-row><table:table-cell><text:p>A</text:p></table:table-cell>"
    + "<table:table-cell><text:p>B</text:p><text:p>C</text:p></table:table-cell>"
    + "</table:table-row></table:table></office:document-content>"})
archive("large.odt", {"content.xml": odt_header + odt_p * 100_000 + "</office:document-content>"})


def word(tag, body):
    return f'<w:{tag} xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{body}</w:{tag}>'


def paragraph(body, props=""):
    return f'<w:p>{props}<w:r><w:t xml:space="preserve">{body}</w:t></w:r></w:p>'


def numbered(num, level, body):
    return paragraph(body, f'<w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{num}"/></w:numPr></w:pPr>')


def level(i, fmt, label, font=""):
    return (f'<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/>'
            f'<w:lvlText w:val="{label}"/><w:rPr><w:rFonts w:ascii="{font}"/></w:rPr></w:lvl>')


numbering = word("numbering", '<w:abstractNum w:abstractNumId="1">'
    + level(0, "decimal", "%1.") + level(1, "lowerLetter", "%1.%2)")
    + level(2, "bullet", "&#xF0B7;", "Symbol") + level(3, "bullet", "&#xF0FC;", "Wingdings")
    + '</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>')
word_p = '<w:p><w:r><w:t xml:space="preserve"> 漢𠀀 &amp;  <![CDATA[raw]]></w:t><w:tab/><w:t>tab</w:t><w:br/><w:t>break</w:t></w:r></w:p>'
archive("sample.docx", {
    "word/footer2.xml": word("ftr", paragraph("Footer 2")),
    "word/header2.xml": word("hdr", paragraph("Header 2")),
    "word/endnotes.xml": word("endnotes", '<w:endnote w:id="1">' + paragraph("Endnote") + "</w:endnote>"),
    "word/numbering.xml": numbering,
    "word/styles.xml": word("styles", '<w:style w:styleId="List"><w:pPr><w:numPr><w:numId w:val="1"/><w:ilvl w:val="0"/></w:numPr></w:pPr></w:style>'),
    "word/document.xml": word("document", "<w:body>" + word_p + numbered(1, 0, "First")
        + numbered(1, 1, "Nested") + numbered(1, 2, "Symbol") + numbered(1, 3, "Wingdings")
        + paragraph("Styled", '<w:pPr><w:pStyle w:val="List"/></w:pPr>')
        + "<w:tbl><w:tr><w:tc>" + paragraph("A") + "</w:tc><w:tc>"
        + paragraph("B") + paragraph("C") + "</w:tc></w:tr></w:tbl></w:body>"),
    "word/footnotes.xml": word("footnotes", '<w:footnote w:type="separator" w:id="0">'
        + paragraph("Hidden") + '</w:footnote><w:footnote w:id="1">' + paragraph("Footnote") + "</w:footnote>"),
    "word/header1.xml": word("hdr", paragraph("Header 1")),
    "word/footer1.xml": word("ftr", paragraph("Footer 1")),
    "word/comments.xml": word("comments", "<w:comment>" + paragraph("Comment") + "</w:comment>"),
})
archive("large.docx", {"word/document.xml": word("document", "<w:body>" + word_p * 100_000 + "</w:body>")})

