use crate::extraction_xml::attr_any_string;
use crate::zip::ZipArchive;
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OpenXmlError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("ZIP error: {0}")]
    Zip(#[from] crate::zip::result::ZipError),

    #[error("XML error: {0}")]
    Xml(String),

    #[allow(dead_code)]
    #[error("Invalid file: {0}")]
    Invalid(String),
}

// ---------------------------- DOCX extraction ----------------------------

/// Extract text from a DOCX file, optionally labeling parts and normalizing newlines.
pub fn extract_docx_all_text(
    docx_path: impl AsRef<Path>,
    include_part_headings: bool,
    normalize_newlines: bool,
) -> Result<String, OpenXmlError> {
    extract_docx_all_text_from_reader(
        File::open(docx_path)?,
        include_part_headings,
        normalize_newlines,
    )
}

/// Extract text from a seekable source containing a DOCX archive.
pub fn extract_docx_all_text_from_reader(
    source: impl Read + Seek,
    include_part_headings: bool,
    normalize_newlines: bool,
) -> Result<String, OpenXmlError> {
    let mut zip = ZipArchive::new(source)?;

    // numbering context (simplified / disabled)
    let mut ctx = NumberingContext::load(&mut zip)?;

    // base parts
    let mut parts: Vec<String> = vec![
        "word/document.xml".into(),
        "word/footnotes.xml".into(),
        "word/endnotes.xml".into(),
        "word/comments.xml".into(),
    ];

    // headers/footers
    let mut headers: Vec<String> = Vec::new();
    let mut footers: Vec<String> = Vec::new();

    for i in 0..zip.len() {
        let name = zip.by_index(i)?.name().to_string();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("word/header") && lower.ends_with(".xml") {
            headers.push(name);
        } else if lower.starts_with("word/footer") && lower.ends_with(".xml") {
            footers.push(name);
        }
    }

    headers.sort_by_key(|a| a.to_ascii_lowercase());
    footers.sort_by_key(|a| a.to_ascii_lowercase());

    parts.extend(headers);
    parts.extend(footers);

    let distinct_parts = distinct_ignore_case_preserve_order(parts);

    let mut out = String::with_capacity(128 * 1024);

    for part in distinct_parts {
        let entry = match zip.by_name(&part) {
            Ok(entry) => entry,
            Err(_) => continue,
        };

        if include_part_headings {
            if !out.is_empty() && !ends_with_newline_str(&out) {
                out.push('\n');
            }
            out.push_str("=== ");
            out.push_str(&part);
            out.push_str(" ===\n");
        }

        // Reset counters per part (kept for parity)
        ctx.reset_counters_for_part();

        extract_wordprocessingml_text(entry, &mut ctx, &mut out)?;

        if !ends_with_newline_str(&out) {
            out.push('\n');
        }
    }

    let mut result = out;
    if normalize_newlines && result.contains('\r') {
        result = normalize_newlines_to_lf(&result);
    }
    Ok(result)
}

// ---------------------------- WordprocessingML parsing ----------------------------
// NOTE: we simplify namespace handling: we match local names ignoring prefix.
// In DOCX, that’s almost always `w:*`, so this is safe enough in practice.

fn extract_wordprocessingml_text(
    xml: impl Read,
    ctx: &mut NumberingContext,
    sb: &mut String,
) -> Result<(), OpenXmlError> {
    fn set_opt_i32_from_val(
        in_para: bool,
        e: &quick_xml::events::BytesStart,
        slot: &mut Option<i32>,
    ) {
        if !in_para {
            return;
        }
        if let Some(v) = attr_any_string(e, "val").and_then(|s| s.trim().parse::<i32>().ok()) {
            *slot = Some(v);
        }
    }
    let mut r = Reader::from_reader(BufReader::new(xml));
    r.config_mut().trim_text(false);
    r.config_mut().expand_empty_elements = true;

    let mut buf = Vec::new();
    let part_start = sb.len();

    // table handling
    let mut in_table = false;
    let mut in_row = false;
    let mut in_cell = false;
    let mut row = String::new();
    let mut row_has_cell = false;
    let mut current_cell = String::new();

    // paragraph/list prefix
    let mut in_paragraph = false;
    let mut para_prefix_emitted = false;
    let mut para_num_id: Option<i32> = None;
    let mut para_ilvl: Option<i32> = None;
    let mut para_style_id: Option<String> = None;

    // notes
    let mut in_footnote = false;
    let mut in_endnote = false;
    let mut skip_this_note = false;

    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,

            Ok(Event::Start(e)) => {
                let name = e.local_name();

                if name.as_ref() == b"footnote" {
                    in_footnote = true;
                    skip_this_note = should_skip_note_element(&e);
                } else if name.as_ref() == b"endnote" {
                    in_endnote = true;
                    skip_this_note = should_skip_note_element(&e);
                } else if name.as_ref() == b"tbl" {
                    in_table = true;
                } else if name.as_ref() == b"tr" {
                    if in_table {
                        in_row = true;
                        row.clear();
                        row_has_cell = false;
                    }
                } else if name.as_ref() == b"tc" {
                    if in_row {
                        in_cell = true;
                        current_cell.clear();
                    }
                } else if name.as_ref() == b"p" {
                    in_paragraph = true;
                    para_prefix_emitted = false;
                    para_num_id = None;
                    para_ilvl = None;
                    para_style_id = None;
                } else if name.as_ref() == b"pStyle" {
                    if in_paragraph {
                        if let Some(val) = attr_any_string(&e, "val") {
                            if !val.is_empty() {
                                para_style_id = Some(val);
                            }
                        }
                    }
                } else if name.as_ref() == b"numId" {
                    set_opt_i32_from_val(in_paragraph, &e, &mut para_num_id);
                } else if name.as_ref() == b"ilvl" {
                    set_opt_i32_from_val(in_paragraph, &e, &mut para_ilvl);
                } else if name.as_ref() == b"t" {
                    if skip_this_note && (in_footnote || in_endnote) {
                        skip_element(&mut r, &mut buf)?;
                    } else {
                        para_prefix_emitted = write_list_prefix(
                            ctx,
                            in_paragraph,
                            para_prefix_emitted,
                            para_num_id,
                            para_ilvl,
                            para_style_id.as_deref(),
                            in_cell,
                            &mut current_cell,
                            sb,
                        );

                        let target = current_target(in_cell, &mut current_cell, sb);
                        append_text_until_end(&mut r, "t", &mut buf, target)?;
                    }
                } else if name.as_ref() == b"tab" {
                    if !(skip_this_note && (in_footnote || in_endnote)) {
                        para_prefix_emitted = write_list_prefix(
                            ctx,
                            in_paragraph,
                            para_prefix_emitted,
                            para_num_id,
                            para_ilvl,
                            para_style_id.as_deref(),
                            in_cell,
                            &mut current_cell,
                            sb,
                        );
                        current_target(in_cell, &mut current_cell, sb).push('\t');
                    }
                } else if (name.as_ref() == b"br" || name.as_ref() == b"cr")
                    && !(skip_this_note && (in_footnote || in_endnote))
                {
                    para_prefix_emitted = write_list_prefix(
                        ctx,
                        in_paragraph,
                        para_prefix_emitted,
                        para_num_id,
                        para_ilvl,
                        para_style_id.as_deref(),
                        in_cell,
                        &mut current_cell,
                        sb,
                    );
                    current_target(in_cell, &mut current_cell, sb).push('\n');
                }
            }

            Ok(Event::End(e)) => {
                let name = e.local_name();

                if name.as_ref() == b"p" {
                    if !(skip_this_note && (in_footnote || in_endnote)) {
                        current_target(in_cell, &mut current_cell, sb).push('\n');
                    }
                    in_paragraph = false;
                    para_prefix_emitted = false;
                } else if name.as_ref() == b"tc" {
                    if in_cell {
                        if row_has_cell {
                            row.push('\t');
                        }
                        row.push_str(current_cell.trim_end_matches(['\r', '\n']));
                        row_has_cell = true;
                        in_cell = false;
                        current_cell.clear();
                    }
                } else if name.as_ref() == b"tr" {
                    if in_row {
                        sb.push_str(&row);
                        if !sb[part_start..].ends_with('\n') {
                            sb.push('\n');
                        }
                        in_row = false;
                        row.clear();
                        row_has_cell = false;
                    }
                } else if name.as_ref() == b"tbl" {
                    if in_table {
                        if !ends_with_newline_str(&sb[part_start..]) {
                            sb.push('\n');
                        }
                        in_table = false;
                    }
                } else if name.as_ref() == b"footnote" {
                    in_footnote = false;
                    skip_this_note = false;
                } else if name.as_ref() == b"endnote" {
                    in_endnote = false;
                    skip_this_note = false;
                }
            }

            // Text events: Word text usually comes via <w:t>, but keep other text safe.
            Ok(Event::Text(_)) => {}

            Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e).into()),
            Err(e) => return Err(OpenXmlError::Xml(e.to_string())),
            _ => {}
        }

        buf.clear();
    }

    Ok(())
}

// ---------------------------- Note skipping ----------------------------

fn should_skip_note_element(e: &quick_xml::events::BytesStart) -> bool {
    // In WordprocessingML: <w:footnote w:type="separator" w:id="0"> ...
    if let Some(t) = attr_any_string(e, "type") {
        let tt = t.trim();
        if tt.eq_ignore_ascii_case("separator") || tt.eq_ignore_ascii_case("continuationSeparator")
        {
            return true;
        }
    }

    if let Some(id) = attr_any_string(e, "id") {
        if let Ok(v) = id.trim().parse::<i32>() {
            if v <= 0 {
                return true;
            }
        }
    }

    false
}

// ---------------------------- Numbering prefix (REAL) ----------------------------

#[allow(clippy::too_many_arguments)]
fn write_list_prefix(
    ctx: &mut NumberingContext,
    in_paragraph: bool,
    list_prefix_written: bool,
    para_num_id: Option<i32>,
    para_ilvl: Option<i32>,
    para_style_id: Option<&str>,
    in_cell: bool,
    current_cell: &mut String,
    sb: &mut String,
) -> bool {
    if !in_paragraph || list_prefix_written {
        return list_prefix_written;
    }

    let Some(rn) = ctx.resolve_num(para_num_id, para_ilvl, para_style_id) else {
        return false;
    };

    let prefix = ctx.next_prefix(rn.num_id, rn.ilvl);
    if prefix.is_empty() {
        return false;
    }

    current_target(in_cell, current_cell, sb).push_str(&prefix);
    true
}

#[derive(Clone, Debug, Default)]
struct LevelDef {
    num_fmt: String,   // decimal, lowerLetter, bullet, ...
    lvl_text: String,  // %1) or "" etc
    font_hint: String, // Symbol / Wingdings / Courier New ...
}

struct NumberingContext {
    // numId -> abstractNumId
    num_to_abs: HashMap<i32, i32>,
    // (abstractNumId, ilvl) -> LevelDef
    abs_lvl: HashMap<(i32, i32), LevelDef>,
    // styleId -> (numId, ilvl)
    style_num: HashMap<String, (i32, i32)>,
    // numId -> counters[0..9)
    counters: HashMap<i32, [i32; 9]>,
}

impl NumberingContext {
    pub fn load<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<Self, OpenXmlError> {
        let mut ctx = Self {
            num_to_abs: HashMap::new(),
            abs_lvl: HashMap::new(),
            style_num: HashMap::new(),
            counters: HashMap::new(),
        };

        ctx.load_numbering(zip)?;
        ctx.load_styles(zip)?;
        Ok(ctx)
    }

    pub fn reset_counters_for_part(&mut self) {
        // same behavior as your C# version
        self.counters.clear();
    }

    pub fn resolve_num(
        &self,
        direct_num_id: Option<i32>,
        direct_ilvl: Option<i32>,
        style_id: Option<&str>,
    ) -> Option<ResolvedNum> {
        // Word behavior: if numId exists but ilvl missing, treat as 0
        if let Some(num_id) = direct_num_id {
            return Some(ResolvedNum {
                num_id,
                ilvl: direct_ilvl.unwrap_or(0),
                source: NumSource::Direct,
            });
        }

        if let Some(sid) = style_id {
            if let Some((num_id, ilvl)) = self.style_num.get(sid).copied() {
                return Some(ResolvedNum {
                    num_id,
                    ilvl,
                    source: NumSource::Style,
                });
            }
        }

        None
    }

    pub fn next_prefix(&mut self, num_id: i32, ilvl: i32) -> String {
        let ilvl = ilvl.clamp(0, 8);

        let abs = match self.num_to_abs.get(&num_id).copied() {
            Some(v) => v,
            None => return String::new(),
        };

        let def = match self.abs_lvl.get(&(abs, ilvl)).cloned() {
            Some(d) => d,
            None => return String::new(),
        };

        // Update counters.
        let counters = self.counters.entry(num_id).or_insert([0; 9]);
        let u = ilvl as usize;

        counters[u] += 1;
        counters[(u + 1)..].fill(0);

        // bullets
        if def.num_fmt.eq_ignore_ascii_case("bullet") {
            let b = resolve_bullet_glyph(&def.lvl_text, &def.font_hint, ilvl);
            if b.is_empty() {
                return String::new();
            }
            return format!("{b} ");
        }

        // numbering template
        let lvl_text = if def.lvl_text.is_empty() {
            "%1.".to_string()
        } else {
            def.lvl_text
        };

        // substitute %1..%9
        let mut out = lvl_text;
        for n in 1..=9 {
            let idx = (n - 1) as usize;
            let v = counters[idx];
            let ref_fmt = self
                .abs_lvl
                .get(&(abs, idx as i32))
                .map(|d| d.num_fmt.as_str())
                .unwrap_or("decimal");
            let rep = format_counter(v, ref_fmt);
            out = out.replace(&format!("%{n}"), &rep);
        }

        // normalize whitespace (like your C#)
        out = out.replace(['\t', '\u{00A0}'], " ");
        if !out.is_empty() && !out.chars().last().unwrap().is_whitespace() {
            out.push(' ');
        }
        out
    }

    fn load_numbering<R: Read + Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
    ) -> Result<(), OpenXmlError> {
        let entry = match zip.by_name("word/numbering.xml") {
            Ok(e) => e,
            Err(_) => return Ok(()),
        };

        let mut r = Reader::from_reader(BufReader::new(entry));
        r.config_mut().trim_text(true);
        r.config_mut().expand_empty_elements = true;

        let mut buf = Vec::new();

        let mut cur_abs: Option<i32> = None;
        let mut cur_ilvl: Option<i32> = None;
        let mut cur_num: Option<i32> = None;

        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Eof) => break,

                Ok(Event::Start(e)) => {
                    let name = e.local_name();

                    match name.as_ref() {
                        b"num" => {
                            cur_num = attr_any_string(&e, "numId").and_then(|s| s.parse().ok());
                        }
                        b"abstractNumId" => {
                            if let Some(num_id) = cur_num {
                                if let Some(abs) =
                                    attr_any_string(&e, "val").and_then(|s| s.parse().ok())
                                {
                                    self.num_to_abs.insert(num_id, abs);
                                }
                            }
                        }
                        b"abstractNum" => {
                            cur_abs =
                                attr_any_string(&e, "abstractNumId").and_then(|s| s.parse().ok());
                        }
                        b"lvl" => {
                            cur_ilvl = attr_any_string(&e, "ilvl").and_then(|s| s.parse().ok());
                            if let (Some(abs), Some(ilvl)) = (cur_abs, cur_ilvl) {
                                self.abs_lvl.entry((abs, ilvl)).or_default();
                            }
                        }
                        b"numFmt" => {
                            if let (Some(abs), Some(ilvl)) = (cur_abs, cur_ilvl) {
                                let v = attr_any_string(&e, "val").unwrap_or_default();
                                self.abs_lvl.entry((abs, ilvl)).or_default().num_fmt = v;
                            }
                        }
                        b"lvlText" => {
                            if let (Some(abs), Some(ilvl)) = (cur_abs, cur_ilvl) {
                                let v = attr_any_string(&e, "val").unwrap_or_default();
                                self.abs_lvl.entry((abs, ilvl)).or_default().lvl_text = v;
                            }
                        }
                        b"rFonts" => {
                            if let (Some(abs), Some(ilvl)) = (cur_abs, cur_ilvl) {
                                // prefer ascii then hAnsi (like your C#)
                                let ascii = attr_any_string(&e, "ascii").unwrap_or_default();
                                let hansi = attr_any_string(&e, "hAnsi").unwrap_or_default();
                                let font = if !ascii.is_empty() { ascii } else { hansi };
                                if !font.is_empty() {
                                    self.abs_lvl.entry((abs, ilvl)).or_default().font_hint = font;
                                }
                            }
                        }
                        _ => {}
                    }
                }

                Ok(Event::End(e)) => {
                    let name = e.local_name();
                    match name.as_ref() {
                        b"num" => cur_num = None,
                        b"abstractNum" => {
                            cur_abs = None;
                            cur_ilvl = None;
                        }
                        b"lvl" => cur_ilvl = None,
                        _ => {}
                    }
                }

                Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e).into()),
                Err(e) => return Err(OpenXmlError::Xml(e.to_string())),
                _ => {}
            }

            buf.clear();
        }

        Ok(())
    }

    fn load_styles<R: Read + Seek>(&mut self, zip: &mut ZipArchive<R>) -> Result<(), OpenXmlError> {
        let entry = match zip.by_name("word/styles.xml") {
            Ok(e) => e,
            Err(_) => return Ok(()),
        };

        let mut r = Reader::from_reader(BufReader::new(entry));
        r.config_mut().trim_text(true);
        r.config_mut().expand_empty_elements = true;

        let mut buf = Vec::new();

        let mut cur_style_id: Option<String> = None;
        let mut style_num_id: Option<i32> = None;
        let mut style_ilvl: Option<i32> = None;

        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Eof) => break,

                Ok(Event::Start(e)) => {
                    let name = e.local_name();
                    match name.as_ref() {
                        b"style" => {
                            cur_style_id = attr_any_string(&e, "styleId");
                            style_num_id = None;
                            style_ilvl = None;
                        }
                        b"numId" if cur_style_id.is_some() => {
                            style_num_id = attr_any_string(&e, "val").and_then(|s| s.parse().ok());
                        }
                        b"ilvl" if cur_style_id.is_some() => {
                            style_ilvl = attr_any_string(&e, "val").and_then(|s| s.parse().ok());
                        }
                        _ => {}
                    }
                }

                Ok(Event::End(e)) => {
                    let name = e.local_name();
                    if name.as_ref() == b"style" {
                        if let (Some(sid), Some(num_id), Some(ilvl)) =
                            (cur_style_id.take(), style_num_id, style_ilvl)
                        {
                            self.style_num.insert(sid, (num_id, ilvl));
                        } else {
                            cur_style_id = None;
                        }
                        style_num_id = None;
                        style_ilvl = None;
                    }
                }

                Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e).into()),
                Err(e) => return Err(OpenXmlError::Xml(e.to_string())),
                _ => {}
            }

            buf.clear();
        }

        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum NumSource {
    Direct,
    Style,
}

#[derive(Clone, Copy, Debug)]
struct ResolvedNum {
    pub num_id: i32,
    pub ilvl: i32,
    #[allow(dead_code)]
    pub source: NumSource,
}

// ---------------------------- format helpers ----------------------------

fn format_counter(v: i32, fmt: &str) -> String {
    let v = if v <= 0 { 1 } else { v };
    match fmt {
        "lowerLetter" => to_letters(v, false),
        "upperLetter" => to_letters(v, true),
        "lowerRoman" => roman(v).to_lowercase(),
        "upperRoman" => roman(v),
        "decimalZero" => {
            if v < 10 {
                format!("0{v}")
            } else {
                v.to_string()
            }
        }
        _ => v.to_string(), // decimal + fallback
    }
}

fn to_letters(mut v: i32, upper: bool) -> String {
    // 1->a, 26->z, 27->aa...
    if v <= 0 {
        v = 1;
    }
    let mut s = String::new();
    while v > 0 {
        v -= 1;
        let c = ((v % 26) as u8 + b'a') as char;
        s.insert(0, c);
        v /= 26;
    }
    if upper {
        s.to_uppercase()
    } else {
        s
    }
}

fn roman(mut v: i32) -> String {
    if v <= 0 {
        return "I".into();
    }
    let map = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for (n, sym) in map {
        while v >= n {
            s.push_str(sym);
            v -= n;
        }
    }
    s
}

// ---------------------------- bullet helpers ----------------------------

fn resolve_bullet_glyph(lvl_text: &str, font_hint: &str, ilvl: i32) -> String {
    let t = lvl_text
        .replace('\t', "")
        .replace('\u{00A0}', " ")
        .trim()
        .to_string();
    if t.is_empty() {
        return fallback_bullet(ilvl).to_string();
    }

    let ch = t.chars().next().unwrap();
    if is_good_unicode_bullet(ch) {
        return ch.to_string();
    }

    let font = font_hint.trim();

    if font.eq_ignore_ascii_case("Symbol") {
        // Word default: '' in Symbol font means •
        if ch == '' {
            return "•".into();
        }
        return "•".into();
    }

    if font.to_ascii_lowercase().starts_with("wingdings") {
        return match ch {
            '' => "✓".into(),
            '' => "➤".into(),
            '' => "▪".into(),
            _ => "•".into(),
        };
    }

    if font.eq_ignore_ascii_case("Courier New") && ch == 'o' {
        return "○".into();
    }

    // last resort: if it looks like 'o', it's often an open circle bullet
    if ch == 'o' {
        return "○".into();
    }

    fallback_bullet(ilvl).to_string()
}

fn fallback_bullet(ilvl: i32) -> &'static str {
    // simple 3-cycle
    match (if ilvl < 0 { 0 } else { ilvl }) % 3 {
        0 => "•",
        1 => "○",
        _ => "▪",
    }
}

fn is_good_unicode_bullet(c: char) -> bool {
    matches!(
        c,
        '•' | '●' | '○' | '■' | '▪' | '◆' | '◇' | '✓' | '✔' | '➤' | '➔' | '➢'
    )
}

// ---------------------------- small utils ----------------------------

fn distinct_ignore_case_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for s in items {
        let k = s.to_ascii_lowercase();
        if seen.insert(k) {
            out.push(s);
        }
    }
    out
}

fn normalize_newlines_to_lf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn ends_with_newline_str(s: &str) -> bool {
    s.ends_with('\n') || s.ends_with("\r\n")
}

fn current_target<'a>(
    in_cell: bool,
    current_cell: &'a mut String,
    sb: &'a mut String,
) -> &'a mut String {
    if in_cell {
        current_cell
    } else {
        sb
    }
}

fn append_text_until_end<R: BufRead>(
    r: &mut Reader<R>,
    end_local: &str,
    buf: &mut Vec<u8>,
    out: &mut String,
) -> Result<(), OpenXmlError> {
    buf.clear();

    loop {
        match r.read_event_into(buf) {
            Ok(Event::Text(t)) => {
                let text = t
                    .xml10_content()
                    .map_err(|e| OpenXmlError::Xml(e.to_string()))?;
                out.push_str(&text);
            }

            Ok(Event::CData(t)) => {
                let text = t
                    .xml10_content()
                    .map_err(|e| OpenXmlError::Xml(e.to_string()))?;
                out.push_str(&text);
            }

            Ok(Event::End(e)) => {
                if e.local_name().as_ref() == end_local.as_bytes() {
                    break;
                }
            }

            // Match the existing extractor, which only emits Text and CData.
            Ok(Event::GeneralRef(_)) => (),
            Ok(Event::Eof) => break,
            Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e).into()),
            Err(e) => return Err(OpenXmlError::Xml(e.to_string())),
            _ => {}
        }

        buf.clear();
    }

    Ok(())
}

fn skip_element<R: BufRead>(r: &mut Reader<R>, buf: &mut Vec<u8>) -> Result<(), OpenXmlError> {
    let mut depth: usize = 1;
    buf.clear();

    while depth > 0 {
        match r.read_event_into(buf) {
            Ok(Event::Start(_)) => depth += 1,
            Ok(Event::End(_)) => depth -= 1,
            Ok(Event::Eof) => break,
            Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e).into()),
            Err(e) => return Err(OpenXmlError::Xml(e.to_string())),
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

#[allow(dead_code)]
fn skip_element_named<R: BufRead>(
    r: &mut Reader<R>,
    start_local: &str,
    buf: &mut Vec<u8>,
) -> Result<(), OpenXmlError> {
    let mut depth: usize = 1;
    buf.clear();

    while depth > 0 {
        match r.read_event_into(buf) {
            Ok(Event::Start(_)) => depth += 1,
            Ok(Event::End(e)) => {
                let end_name = e.local_name();
                depth -= 1;

                if depth == 0 && end_name.as_ref() != start_local.as_bytes() {
                    // Optional strict mode:
                    // return Err(OpenXmlError::Xml(
                    //     "skip_element_named: mismatched end tag".into(),
                    // ));
                }
            }
            Ok(Event::Eof) => break,
            Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e).into()),
            Err(e) => return Err(OpenXmlError::Xml(e.to_string())),
            _ => {}
        }

        buf.clear();
    }

    Ok(())
}
