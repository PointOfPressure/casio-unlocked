//! My files: people's own notes, formula sheets, tables, pictures and PDFs, converted on this computer into the
//! form CG100+'s Database > My files reads (cg100-addins docs/cudb.md, CUDB version 1) and copied to the
//! calculator's \CUDB\ folder with the apps. The calculator only reads; everything is checked here.
//!
//! Bad files are safe: each is read with a size cap, converted on its own thread with panics caught, and a file
//! that fails is listed with why and never copied. Nothing is written to the drive before the space check.

use crate::storage::{self, Copy};
use std::fs;
use std::path::{Path, PathBuf};

/// The folder on the drive, and its index (docs/cudb.md).
pub const DIR: &str = "CUDB";
pub const INDEX: &str = "INDEX.TXT";
const HEAD: &str = "CUDB 1";
pub const MAX_ENTRIES: usize = 200;
const INDEX_MAX: usize = 32 << 10;
const TITLE_MAX: usize = 40;
/// What the calculator shows of a note or sheet, and of a table. More is copied, with a note in the app.
const NOTE_SHOWN: usize = 64 << 10;
const CSV_SHOWN: usize = 256 << 10;
/// Text files bigger than this aren't notes: refused.
const TEXT_MAX: u64 = 1 << 20;
/// Pictures and PDFs bigger than this on the computer are refused before they're opened.
const SOURCE_MAX: u64 = 64 << 20;
const PAGE_W: u32 = 2048;
const PAGE_H: u32 = 4096;
const PAGES: usize = 999;
const PAGE_DATA_MAX: usize = 1 << 20;
const FILE_MAX: usize = 16 << 20;
/// A picture is fitted into 3 screens' worth (384 x 216 at 3x); the calculator zooms.
const PIC_BOX: (u32, u32) = (1152, 648);
/// PDF pages: this wide first (readable at 1:1 on the calculator), narrower if a page is over 1 MB.
const PDF_WIDTHS: [f32; 3] = [768.0, 576.0, 384.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Note,
    Sheet,
    Table,
    Image,
    Pdf,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Note => "note",
            Kind::Sheet => "sheet",
            Kind::Table => "table",
            Kind::Image => "image",
            Kind::Pdf => "pdf",
        }
    }
    /// What the app calls it.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Note => "Note",
            Kind::Sheet => "Formula sheet",
            Kind::Table => "Table",
            Kind::Image => "Picture",
            Kind::Pdf => "PDF",
        }
    }
}

/// One file, converted and ready to copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub src: PathBuf,
    pub kind: Kind,
    /// What the calculator's list shows (the file's name, at most 40 characters).
    pub title: String,
    /// ".TXT", ".MD", ".CSV" or ".CUI".
    pub ext: &'static str,
    pub data: Vec<u8>,
    /// Pages of a PDF (1 for a picture, 0 for text).
    pub pages: usize,
    /// Something worth knowing, e.g. "the calculator shows the first 64 KB".
    pub note: Option<String>,
}

/// The kind a file name says, before reading it. None: not a file My files takes.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    Some(match ext.as_str() {
        "txt" => Kind::Note,
        "md" | "markdown" => Kind::Note, // a sheet if it has maths in it (convert decides)
        "csv" => Kind::Table,
        "png" | "jpg" | "jpeg" => Kind::Image,
        "pdf" => Kind::Pdf,
        _ => return None,
    })
}

/// What the app says a file can be, for the drop area.
pub const TAKES: &str = "notes (.txt, .md), formula sheets (.md), tables (.csv), pictures (.png, .jpg) and PDFs";

/// Converts one file. Runs the work on its own thread with panics caught, so no file can take the app down.
/// \`progress\`: (pages done, pages) for PDFs.
pub fn convert(path: &Path, progress: impl FnMut(usize, usize) + Send + 'static) -> Result<Item, String> {
    let p = path.to_path_buf();
    let h = std::thread::Builder::new()
        .name("cudb convert".into())
        .stack_size(16 << 20)
        .spawn(move || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert_here(&p, progress))))
        .map_err(|e| format!("couldn't start: {e}"))?;
    match h.join() {
        Ok(Ok(r)) => r,
        _ => Err("this file couldn't be read (it may be damaged)".into()),
    }
}

fn convert_here(path: &Path, mut progress: impl FnMut(usize, usize)) -> Result<Item, String> {
    let kind = kind_of(path).ok_or_else(|| format!("not a file My files takes: {TAKES}"))?;
    let meta = fs::metadata(path).map_err(|e| format!("can't open it ({e})"))?;
    anyhow_free(meta.is_file(), "it's a folder, not a file")?;
    let cap = if matches!(kind, Kind::Note | Kind::Sheet | Kind::Table) { TEXT_MAX } else { SOURCE_MAX };
    anyhow_free(meta.len() <= cap, &format!("it's {} MB; files up to {} MB are taken", mb10(meta.len()), cap >> 20))?;
    anyhow_free(meta.len() > 0, "it's empty")?;
    let raw = fs::read(path).map_err(|e| format!("can't read it ({e})"))?;
    let title = title_of(path);
    let (kind, ext, data, pages, note) = match kind {
        Kind::Note | Kind::Sheet | Kind::Table => {
            let text = to_utf8(&raw).ok_or("it isn't text")?.replace("\r\n", "\n");
            let md = path.extension().is_some_and(|e| !e.eq_ignore_ascii_case("txt") && !e.eq_ignore_ascii_case("csv"));
            let kind = if kind == Kind::Table { Kind::Table } else if md && has_maths(&text) { Kind::Sheet } else { Kind::Note };
            let ext = match kind {
                Kind::Table => ".CSV",
                _ if md => ".MD",
                _ => ".TXT",
            };
            if kind == Kind::Table {
                check_csv(&text)?;
            }
            let shown = if kind == Kind::Table { CSV_SHOWN } else { NOTE_SHOWN };
            let note = (text.len() > shown).then(|| format!("the calculator shows the first {} KB", shown >> 10));
            (kind, ext, text.into_bytes(), 0, note)
        }
        Kind::Image => {
            let img = decode_picture(&raw)?;
            let (w0, h0) = (img.width(), img.height());
            let page = picture_page(img)?;
            let (w, h) = (u16::from_be_bytes([page[0], page[1]]), u16::from_be_bytes([page[2], page[3]]));
            let note = (w as u32 != w0 || h as u32 != h0).then(|| format!("made {w} x {h} (it was {w0} x {h0})"));
            (Kind::Image, ".CUI", cui(&[page])?, 1, note)
        }
        Kind::Pdf => {
            let (pages, cut) = pdf_pages(raw, &mut progress)?;
            let n = pages.len();
            let note = cut.then(|| format!("only the first {PAGES} pages"));
            (Kind::Pdf, ".CUI", cui(&pages)?, n, note)
        }
    };
    Ok(Item { src: path.to_path_buf(), kind, title, ext, data, pages, note })
}

fn anyhow_free(ok: bool, why: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(why.to_string()) }
}

fn mb10(n: u64) -> String {
    format!("{:.1}", n as f64 / 1_000_000.0)
}

/// The file's name without its extension: TABs and line ends become spaces, at most 40 characters.
pub fn title_of(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let clean: String = stem.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let t: String = clean.trim().chars().take(TITLE_MAX).collect();
    let t = t.trim().to_string();
    if t.is_empty() { "File".into() } else { t }
}

/// UTF-8 as it is (a byte-order mark is fine: the calculator skips it); anything else is read as Windows-1252,
/// which is what Notepad and Excel write on a UK Windows PC. Binary files (NUL bytes) are not text.
pub fn to_utf8(raw: &[u8]) -> Option<String> {
    if raw.contains(&0) {
        return None;
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return Some(s.to_string());
    }
    const C1: [char; 32] = [
        '€', '?', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '?', 'Ž', '?', '?', '‘', '’', '“', '”', '•', '–', '—', '˜', '™',
        'š', '›', 'œ', '?', 'ž', 'Ÿ',
    ];
    Some(raw.iter().map(|&b| if (0x80..0xA0).contains(&b) { C1[(b - 0x80) as usize] } else { b as char }).collect())
}

/// A formula sheet has maths between dollar signs on a line: \`$...$\` (a \\$ is a plain dollar).
pub fn has_maths(text: &str) -> bool {
    text.lines().any(|l| {
        let mut n = 0;
        let mut prev = ' ';
        for c in l.chars() {
            if c == '$' && prev != '\\' {
                n += 1;
            }
            prev = c;
        }
        n >= 2
    })
}

/// A table needs a first row of headings; quoted fields may not run over a line end (version 1).
fn check_csv(text: &str) -> Result<(), String> {
    let first = text.trim_start_matches('\u{feff}').lines().find(|l| !l.trim().is_empty()).ok_or("the table is empty")?;
    let _ = first;
    for (i, l) in text.lines().enumerate() {
        if l.chars().filter(|&c| c == '"').count() % 2 == 1 {
            return Err(format!("row {} has a quoted cell that runs onto the next line, which the calculator can't read", i + 1));
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------------------------- pictures

pub fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3)
}

/// One row of RGB565 pixels as packets (docs/cudb.md): h < 128 then h+1 pixels; h >= 128 then one pixel
/// repeated h-127 times. The same packets as cg100-addins tools/cudb.py.
pub fn encode_row(px: &[u16], out: &mut Vec<u8>) {
    let mut lit: Vec<u16> = vec![];
    let flush = |lit: &mut Vec<u16>, out: &mut Vec<u8>| {
        for chunk in lit.chunks(128) {
            out.push(chunk.len() as u8 - 1);
            for v in chunk {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        lit.clear();
    };
    let mut i = 0;
    while i < px.len() {
        let mut j = i;
        while j < px.len() && j - i < 128 && px[j] == px[i] {
            j += 1;
        }
        if j - i >= 2 {
            flush(&mut lit, out);
            out.push((127 + (j - i)) as u8);
            out.extend_from_slice(&px[i].to_be_bytes());
            i = j;
        } else {
            lit.push(px[i]);
            i += 1;
        }
    }
    flush(&mut lit, out);
}

/// A page from RGB rows (3 bytes a pixel): width, height, row data length, row offsets, row data.
pub fn encode_page(w: u32, h: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    if !(1..=PAGE_W).contains(&w) || !(1..=PAGE_H).contains(&h) || rgb.len() != (w * h * 3) as usize {
        return Err(format!("a page of {w} x {h} doesn't fit (2048 x 4096 at most)"));
    }
    let mut body = vec![];
    let mut offs = Vec::with_capacity(h as usize);
    let mut row = Vec::with_capacity(w as usize);
    for y in 0..h as usize {
        row.clear();
        row.extend(rgb[y * w as usize * 3..(y + 1) * w as usize * 3].chunks(3).map(|p| rgb565(p[0], p[1], p[2])));
        offs.push(body.len() as u32);
        encode_row(&row, &mut body);
    }
    let mut out = Vec::with_capacity(8 + 4 * h as usize + body.len());
    out.extend_from_slice(&(w as u16).to_be_bytes());
    out.extend_from_slice(&(h as u16).to_be_bytes());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    for o in offs {
        out.extend_from_slice(&o.to_be_bytes());
    }
    out.extend_from_slice(&body);
    Ok(out)
}

/// The row data length of an encoded page.
fn page_data(page: &[u8]) -> usize {
    u32::from_be_bytes([page[4], page[5], page[6], page[7]]) as usize
}

/// Pages -> a .CUI file.
pub fn cui(pages: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if pages.is_empty() || pages.len() > PAGES {
        return Err(format!("{} pages (1 to {PAGES} fit)", pages.len()));
    }
    let mut out = b"CUIM".to_vec();
    out.push(1);
    out.push(0);
    out.extend_from_slice(&(pages.len() as u16).to_be_bytes());
    let mut at = 8 + 4 * pages.len();
    for p in pages {
        out.extend_from_slice(&(at as u32).to_be_bytes());
        at += p.len();
    }
    for p in pages {
        out.extend_from_slice(p);
    }
    if out.len() > FILE_MAX {
        return Err(format!("it comes to {} MB on the calculator, over the 16 MB a file can be", mb10(out.len() as u64)));
    }
    Ok(out)
}

/// Reads a page back to RGB (selftest, and a check of every page before it's copied): what the calculator draws.
pub fn decode_page(file: &[u8], page: usize) -> Result<(u32, u32, Vec<u8>), String> {
    let be16 = |o: usize| file.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize).ok_or("cut short");
    let be32 = |o: usize| file.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or("cut short");
    if file.get(..5) != Some(b"CUIM\x01") {
        return Err("not a version 1 picture".into());
    }
    let n = be16(6)?;
    if page >= n {
        return Err("no such page".into());
    }
    let off = be32(8 + 4 * page)?;
    let (w, h, l) = (be16(off)?, be16(off + 2)?, be32(off + 4)?);
    let data = file.get(off + 8 + 4 * h..off + 8 + 4 * h + l).ok_or("row data outside the file")?;
    let mut rgb = vec![255u8; w * h * 3];
    for y in 0..h {
        let mut at = be32(off + 8 + 4 * y)?;
        let mut x = 0;
        let mut put = |x: usize, v: u16| {
            if x < w {
                let i = (y * w + x) * 3;
                rgb[i] = ((v >> 11) << 3) as u8;
                rgb[i + 1] = (((v >> 5) & 63) << 2) as u8;
                rgb[i + 2] = ((v & 31) << 3) as u8;
            }
        };
        while at < data.len() && x < w {
            let c = data[at] as usize;
            at += 1;
            let px = |at: usize| data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or(format!("page {}: row {y} outside the data", page + 1));
            if c < 128 {
                for _ in 0..=c {
                    put(x, px(at)?);
                    at += 2;
                    x += 1;
                }
            } else {
                let v = px(at)?;
                at += 2;
                for _ in 0..c - 127 {
                    put(x, v);
                    x += 1;
                }
            }
        }
    }
    Ok((w as u32, h as u32, rgb))
}

/// PNG or JPEG, with limits so a hostile file can't eat the computer's memory. Transparency goes on white.
fn decode_picture(raw: &[u8]) -> Result<image::RgbImage, String> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(raw)).with_guessed_format().map_err(|e| e.to_string())?;
    if !matches!(r.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)) {
        return Err("it isn't a PNG or JPEG picture".into());
    }
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(16384);
    lim.max_image_height = Some(16384);
    lim.max_alloc = Some(512 << 20);
    r.limits(lim);
    let img = r.decode().map_err(|e| match e {
        image::ImageError::Limits(_) => "the picture is too big to open (16384 x 16384 at most)".to_string(),
        _ => "the picture couldn't be read: it may be damaged".to_string(),
    })?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = image::RgbImage::new(w, h);
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = p[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        *o = image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])]);
    }
    Ok(out)
}

/// Fitted into 1152 x 648 (never made bigger), then smaller still if a page would be over 1 MB.
fn picture_page(img: image::RgbImage) -> Result<Vec<u8>, String> {
    let (w0, h0) = img.dimensions();
    let mut s = (PIC_BOX.0 as f64 / w0 as f64).min(PIC_BOX.1 as f64 / h0 as f64).min(1.0);
    loop {
        let (w, h) = (((w0 as f64 * s).round() as u32).max(1), ((h0 as f64 * s).round() as u32).max(1));
        let im = if (w, h) == (w0, h0) { img.clone() } else { image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3) };
        let page = encode_page(w, h, im.as_raw())?;
        if page_data(&page) <= PAGE_DATA_MAX {
            return Ok(page);
        }
        s *= 0.8;
    }
}

/// Every page of a PDF, drawn in pure Rust (hayro) on white. (pages, cut at 999)
fn pdf_pages(raw: Vec<u8>, progress: &mut dyn FnMut(usize, usize)) -> Result<(Vec<Vec<u8>>, bool), String> {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
    let pdf = Pdf::new(raw).map_err(|e| match format!("{e:?}") {
        s if s.contains("ncrypt") => "the PDF has a password: save a copy without one first".to_string(),
        _ => "the PDF couldn't be read: it may be damaged".to_string(),
    })?;
    let all = pdf.pages();
    if all.is_empty() {
        return Err("the PDF has no pages".into());
    }
    let n = all.len().min(PAGES);
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let mut out = vec![];
    for (i, page) in all.iter().take(n).enumerate() {
        progress(i, n);
        let (pw, ph) = page.render_dimensions();
        if !(pw > 1.0 && ph > 1.0) {
            return Err(format!("page {} has no size", i + 1));
        }
        let mut done = None;
        for want in PDF_WIDTHS {
            let s = (want / pw).min(PAGE_H as f32 / ph);
            let px = render(page, &cache, &settings, &RenderSettings::default(), &PixmapSettings { x_scale: s, y_scale: s, bg_color: WHITE });
            let (w, h) = (px.width() as u32, px.height() as u32);
            if w == 0 || h == 0 {
                return Err(format!("page {} has no size", i + 1));
            }
            let rgb: Vec<u8> = px.data_as_u8_slice().chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let enc = encode_page(w.min(PAGE_W), h.min(PAGE_H), &rgb)?;
            if page_data(&enc) <= PAGE_DATA_MAX {
                done = Some(enc);
                break;
            }
        }
        out.push(done.ok_or_else(|| format!("page {} is too detailed for the calculator", i + 1))?);
    }
    progress(n, n);
    Ok((out, all.len() > PAGES))
}

// ----------------------------------------------------------------------------------------- the drive

/// What goes to the drive: files (named under CUDB/), then INDEX.TXT last, so a copy cut short leaves the old
/// index as it was (a file it doesn't name isn't shown).
pub struct Plan {
    /// Items already on the calculator (same type, title and bytes) are left out.
    pub files: Vec<Copy>,
}

/// The drive's CUDB folder as it is: its index (if any) and the files in it.
pub struct Have {
    pub index: Option<Vec<u8>>,
    /// (upper-case name, bytes) of each file in the folder.
    pub files: Vec<(String, Vec<u8>)>,
}

pub fn read_drive(root: &Path) -> Have {
    let dir = root.join(DIR);
    let index = fs::read(dir.join(INDEX)).ok();
    let mut files = vec![];
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_uppercase();
            if n != INDEX && e.path().is_file() {
                files.push((n, fs::read(e.path()).unwrap_or_default()));
            }
        }
    }
    Have { index, files }
}

/// 1-8 of A-Z 0-9 _ from the title, then the extension; a number at the end if the name is taken.
fn file_name(title: &str, ext: &str, taken: &mut Vec<String>) -> String {
    let up: String = title.to_uppercase().chars().map(|c| if c == ' ' || c == '-' { '_' } else { c }).filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let mut squeezed = String::new();
    for c in up.chars() {
        if !(c == '_' && (squeezed.is_empty() || squeezed.ends_with('_'))) {
            squeezed.push(c);
        }
    }
    let base: String = squeezed.chars().take(8).collect::<String>().trim_end_matches('_').to_string();
    let base = if base.is_empty() { "FILE".to_string() } else { base };
    let mut name = format!("{base}{ext}");
    let mut k = 1;
    while taken.contains(&name) {
        let s = k.to_string();
        name = format!("{}{s}{ext}", &base[..base.len().min(8 - s.len())]);
        k += 1;
    }
    taken.push(name.clone());
    name
}

/// The files to write for \`items\` on a drive that has \`have\`: the existing index kept line for line, a line per
/// new item. Refuses (nothing written) past 200 entries, a 32 KB index, or an index of a newer version.
pub fn plan(have: &Have, items: &[Item]) -> Result<Plan, String> {
    let old = match &have.index {
        Some(b) => {
            let t = String::from_utf8_lossy(b).into_owned();
            let first = t.trim_start_matches('\u{feff}').lines().next().unwrap_or("").trim().to_string();
            if first != HEAD {
                if first.starts_with("CUDB ") {
                    return Err("the calculator's My files were made by a newer Casio Unlocked: update this app first".into());
                }
                return Err("the calculator's CUDB\\INDEX.TXT isn't a My files index: rename or delete it first".into());
            }
            t
        }
        None => format!("{HEAD}\n"),
    };
    let lines: Vec<&str> = old.lines().collect();
    let entries: Vec<(&str, &str, &str)> = lines[1..]
        .iter()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            Some((f.next()?, f.next()?, f.next()?))
        })
        .collect();
    let mut taken: Vec<String> = have.files.iter().map(|(n, _)| n.clone()).chain(entries.iter().map(|e| e.1.to_uppercase())).collect();
    let mut files = vec![];
    let mut add = String::new();
    let mut count = entries.len();
    for it in items {
        let already = entries.iter().any(|(t, f, title)| {
            *t == it.kind.tag() && *title == it.title && have.files.iter().any(|(n, d)| n.eq_ignore_ascii_case(f) && *d == it.data)
        });
        if already {
            continue;
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Err(format!("My files holds {MAX_ENTRIES} files at most; the calculator has {} already", entries.len()));
        }
        let name = file_name(&it.title, it.ext, &mut taken);
        add.push_str(&format!("{}\t{}\t{}\n", it.kind.tag(), name, it.title));
        files.push(Copy { name: format!("{DIR}/{name}"), data: it.data.clone() });
    }
    if files.is_empty() {
        return Ok(Plan { files });
    }
    let mut index = old;
    if !index.ends_with('\n') {
        index.push('\n');
    }
    index.push_str(&add);
    if index.len() > INDEX_MAX {
        return Err("the list of My files would be over 32 KB: delete some on the calculator first".into());
    }
    files.push(Copy { name: format!("{DIR}/{INDEX}"), data: index.into_bytes() });
    Ok(Plan { files })
}

/// Bytes the files take on the drive (whole clusters, the folder's own cluster when it's new, INDEX.TXT's growth).
pub fn need(root: &Path, plan: &Plan) -> u64 {
    if plan.files.is_empty() {
        return 0;
    }
    let dir = if root.join(DIR).is_dir() { 0 } else { 4096 };
    dir + storage::bytes_needed(root, &plan.files)
}

#[derive(Debug, PartialEq)]
pub enum Fail {
    NoSpace { need: u64, free: u64 },
    Refused(String),
    Io(String),
}

/// Copies \`items\` into the drive's CUDB folder: plan, space check, then the files (each read back), INDEX.TXT last.
/// Returns how many were copied (items already there are skipped).
pub fn install(root: &Path, free: u64, items: &[Item], progress: &mut dyn FnMut(usize, usize)) -> Result<usize, Fail> {
    let plan = plan(&read_drive(root), items).map_err(Fail::Refused)?;
    let need = need(root, &plan);
    if need > free {
        return Err(Fail::NoSpace { need, free });
    }
    if plan.files.is_empty() {
        return Ok(0);
    }
    fs::create_dir_all(root.join(DIR)).map_err(|e| Fail::Io(e.to_string()))?;
    storage::copy_all(root, &plan.files, progress).map_err(|e| Fail::Io(e.to_string()))?;
    Ok(plan.files.len() - 1)
}

/// The CLI: \`casio-unlocked cudb DIR FILE...\` converts files into DIR (a stand-in for the calculator's drive root:
/// DIR/CUDB/...), as the Apps step does. One line per file.
pub fn cli(args: &[String]) -> i32 {
    let Some((dir, srcs)) = args.split_first() else {
        eprintln!("casio-unlocked cudb DIR FILE...");
        return 2;
    };
    let mut items = vec![];
    let mut bad = 0;
    for s in srcs {
        match convert(Path::new(s), |_, _| {}) {
            Ok(it) => {
                println!("{}: {} \"{}\", {} B{}", s, it.kind.tag(), it.title, it.data.len(), it.note.as_ref().map_or(String::new(), |n| format!(" ({n})")));
                items.push(it);
            }
            Err(e) => {
                println!("{s}: not added: {e}");
                bad += 1;
            }
        }
    }
    let root = Path::new(dir);
    if let Err(e) = fs::create_dir_all(root) {
        eprintln!("{dir}: {e}");
        return 1;
    }
    match install(root, u64::MAX, &items, &mut |_, _| {}) {
        Ok(n) => {
            println!("copied {n} to {}", root.join(DIR).display());
            if bad > 0 { 1 } else { 0 }
        }
        Err(e) => {
            eprintln!("{e:?}");
            1
        }
    }
}
