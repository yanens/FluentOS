//! v3.4 "New file" from the Smart Capsule: TXT / MD (empty UTF-8) and minimal,
//! valid Office Open XML packages (Word / Excel / PowerPoint) that Microsoft
//! Office and WPS open without a repair prompt.
//!
//! Creation never overwrites: the first free `stem.ext`, `stem_1.ext`, … from
//! [`jobs::unique_path`], opened with `create_new(true)` (a race loses to the
//! other file and retries the next name). Packages are built in memory first.

use crate::win32::jobs::unique_path;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewFileKind {
    Txt,
    Md,
    Xlsx,
    Docx,
    Pptx,
}

impl NewFileKind {
    pub const ALL: [NewFileKind; 5] = [Self::Txt, Self::Md, Self::Xlsx, Self::Docx, Self::Pptx];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "txt" => Self::Txt,
            "md" => Self::Md,
            "xlsx" => Self::Xlsx,
            "docx" => Self::Docx,
            "pptx" => Self::Pptx,
            _ => return None,
        })
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Md => "md",
            Self::Xlsx => "xlsx",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
        }
    }

    /// Localized default name (without the extension).
    pub fn stem(self) -> String {
        match self {
            Self::Txt => crate::tr!("新建文本文档", "New Text Document"),
            Self::Md | Self::Docx => crate::tr!("新建文档", "New Document"),
            Self::Xlsx => crate::tr!("新建工作表", "New Worksheet"),
            Self::Pptx => crate::tr!("新建演示文稿", "New Presentation"),
        }
    }

    /// The file's initial bytes.
    pub fn contents(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Txt | Self::Md => Ok(Vec::new()),
            Self::Docx => zip_package(DOCX),
            Self::Xlsx => zip_package(XLSX),
            Self::Pptx => zip_package(PPTX),
        }
    }
}

/// Creates a new `kind` file in `dir` under the first free name; returns its path.
pub fn create_new_file(dir: &Path, kind: NewFileKind) -> Result<PathBuf, String> {
    let bytes = kind.contents()?;
    let stem = kind.stem();
    for _ in 0..8 {
        let p = unique_path(dir, &stem, Some(kind.ext()), |p| p.exists());
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(&bytes).and_then(|()| f.flush()) {
                    drop(f);
                    // Only the file we just created (never a pre-existing one).
                    let _ = std::fs::remove_file(&p);
                    return Err(crate::tr!("无法写入新文件：{e}", "Could not write the new file: {e}"));
                }
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(crate::tr!("无法新建文件：{e}", "Could not create the file: {e}")),
        }
    }
    Err(crate::tr!("找不到可用的文件名", "No free file name found"))
}

fn zip_package(parts: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in parts {
        z.start_file(*name, opts).map_err(|e| format!("zip {name}: {e}"))?;
        z.write_all(body.as_bytes()).map_err(|e| format!("zip {name}: {e}"))?;
    }
    Ok(z.finish().map_err(|e| format!("zip: {e}"))?.into_inner())
}

// ───────────────────────────── OOXML parts ─────────────────────────────

#[cfg(test)]
const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

macro_rules! xml {
    ($($s:expr),* $(,)?) => { concat!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#, $($s),*) };
}

const ROOT_RELS_DOC: &str = xml!(
    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
    r#"</Relationships>"#
);

const DOCX: &[(&str, &str)] = &[
    (
        "[Content_Types].xml",
        xml!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
            r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
            r#"</Types>"#
        ),
    ),
    ("_rels/.rels", ROOT_RELS_DOC),
    (
        "word/document.xml",
        xml!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            r#"<w:body><w:p/><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="851" w:footer="992" w:gutter="0"/></w:sectPr></w:body>"#,
            r#"</w:document>"#
        ),
    ),
];

const XLSX: &[(&str, &str)] = &[
    (
        "[Content_Types].xml",
        xml!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
            r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
            r#"<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#,
            r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
            r#"</Types>"#
        ),
    ),
    (
        "_rels/.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    (
        "xl/workbook.xml",
        xml!(
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            r#"<bookViews><workbookView/></bookViews>"#,
            r#"<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>"#,
            r#"</workbook>"#
        ),
    ),
    (
        "xl/_rels/workbook.xml.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    (
        "xl/worksheets/sheet1.xml",
        xml!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            r#"<sheetViews><sheetView workbookViewId="0" tabSelected="1"/></sheetViews><sheetFormatPr defaultRowHeight="15"/><sheetData/>"#,
            r#"</worksheet>"#
        ),
    ),
    (
        "xl/styles.xml",
        xml!(
            r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<fonts count="1"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts>"#,
            r#"<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>"#,
            r#"<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>"#,
            r#"<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>"#,
            r#"<cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs>"#,
            r#"<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>"#,
            r#"</styleSheet>"#
        ),
    ),
];

/// Shared empty shape tree (`p:cSld` body) of the master, layout and slide.
macro_rules! sp_tree {
    () => {
        concat!(
            r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"#,
            r#"<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree>"#
        )
    };
}

macro_rules! p_ns {
    () => {
        r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#
    };
}

const PPTX: &[(&str, &str)] = &[
    (
        "[Content_Types].xml",
        xml!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
            r#"<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>"#,
            r#"<Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#,
            r#"<Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>"#,
            r#"<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>"#,
            r#"<Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#,
            r#"</Types>"#
        ),
    ),
    (
        "_rels/.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    (
        "ppt/presentation.xml",
        xml!(
            "<p:presentation ",
            p_ns!(),
            r#" saveSubsetFonts="1">"#,
            r#"<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>"#,
            r#"<p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst>"#,
            r#"<p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/>"#,
            r#"<p:defaultTextStyle><a:defPPr><a:defRPr lang="en-US"/></a:defPPr></p:defaultTextStyle>"#,
            r#"</p:presentation>"#
        ),
    ),
    (
        "ppt/_rels/presentation.xml.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    (
        "ppt/slides/slide1.xml",
        xml!("<p:sld ", p_ns!(), "><p:cSld>", sp_tree!(), r#"</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#),
    ),
    (
        "ppt/slides/_rels/slide1.xml.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    (
        "ppt/slideLayouts/slideLayout1.xml",
        xml!(
            "<p:sldLayout ",
            p_ns!(),
            r#" type="blank" preserve="1"><p:cSld name="Blank">"#,
            sp_tree!(),
            r#"</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
        ),
    ),
    (
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    (
        "ppt/slideMasters/slideMaster1.xml",
        xml!(
            "<p:sldMaster ",
            p_ns!(),
            r#"><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>"#,
            sp_tree!(),
            r#"</p:cSld>"#,
            r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#,
            r#"<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>"#,
            r#"<p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz="4400"/></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr><a:defRPr sz="2800"/></a:lvl1pPr></p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr></p:otherStyle></p:txStyles>"#,
            r#"</p:sldMaster>"#
        ),
    ),
    (
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        xml!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>"#,
            r#"</Relationships>"#
        ),
    ),
    ("ppt/theme/theme1.xml", THEME),
];

/// A complete (12-colour, 2-font, 3×4-style) Office theme — PowerPoint
/// rejects a theme with an incomplete format scheme.
const THEME: &str = xml!(
    r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office Theme"><a:themeElements>"#,
    r#"<a:clrScheme name="Office">"#,
    r#"<a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>"#,
    r#"<a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>"#,
    r#"<a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2>"#,
    r#"<a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4>"#,
    r#"<a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6>"#,
    r#"<a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme>"#,
    r#"<a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>"#,
    r#"<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme>"#,
    r#"<a:fmtScheme name="Office"><a:fillStyleLst>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"</a:fillStyleLst><a:lnStyleLst>"#,
    r#"<a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#,
    r#"</a:lnStyleLst><a:effectStyleLst>"#,
    r#"<a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle>"#,
    r#"</a:effectStyleLst><a:bgFillStyleLst>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"</a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>"#
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fluentos-newfile-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn entries(p: &Path) -> Vec<String> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
        (0..z.len())
            .map(|i| {
                let mut f = z.by_index(i).unwrap();
                let mut s = String::new();
                f.read_to_string(&mut s).unwrap();
                assert!(s.starts_with(XML), "{} is an XML part", f.name());
                f.name().to_string()
            })
            .collect()
    }

    #[test]
    fn parses_the_five_kinds() {
        for k in NewFileKind::ALL {
            assert_eq!(NewFileKind::parse(k.ext()), Some(k));
        }
        assert_eq!(NewFileKind::parse("exe"), None);
        assert_eq!(NewFileKind::parse("TXT"), None);
    }

    #[test]
    fn creates_all_kinds_without_overwriting() {
        let dir = temp_dir("all");
        for k in NewFileKind::ALL {
            let a = create_new_file(&dir, k).unwrap();
            let b = create_new_file(&dir, k).unwrap();
            assert_ne!(a, b);
            assert_eq!(a.extension().unwrap(), k.ext());
            assert!(b.file_stem().unwrap().to_string_lossy().ends_with("_1"), "{b:?}");
            // The first file keeps its own contents after the second create.
            assert_eq!(std::fs::read(&a).unwrap().len(), k.contents().unwrap().len());
            let len = std::fs::metadata(&a).unwrap().len();
            match k {
                NewFileKind::Txt | NewFileKind::Md => assert_eq!(len, 0),
                _ => assert!(len > 300),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn office_packages_are_valid_zips_with_every_part() {
        let dir = temp_dir("ooxml");
        let need: [(NewFileKind, &[&str]); 3] = [
            (NewFileKind::Docx, &["[Content_Types].xml", "_rels/.rels", "word/document.xml"]),
            (NewFileKind::Xlsx, &["[Content_Types].xml", "_rels/.rels", "xl/workbook.xml", "xl/_rels/workbook.xml.rels", "xl/worksheets/sheet1.xml"]),
            (
                NewFileKind::Pptx,
                &[
                    "[Content_Types].xml",
                    "_rels/.rels",
                    "ppt/presentation.xml",
                    "ppt/_rels/presentation.xml.rels",
                    "ppt/slides/slide1.xml",
                    "ppt/slides/_rels/slide1.xml.rels",
                    "ppt/slideLayouts/slideLayout1.xml",
                    "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
                    "ppt/slideMasters/slideMaster1.xml",
                    "ppt/slideMasters/_rels/slideMaster1.xml.rels",
                    "ppt/theme/theme1.xml",
                ],
            ),
        ];
        for (k, parts) in need {
            let p = create_new_file(&dir, k).unwrap();
            let got = entries(&p);
            assert_eq!(got[0], "[Content_Types].xml", "content types first");
            for part in parts {
                assert!(got.iter().any(|g| g == part), "{k:?} misses {part}");
            }
            // Every override in [Content_Types].xml names a real part.
            let ct = std::str::from_utf8(&zip_read(&p, "[Content_Types].xml")).unwrap().to_string();
            for seg in ct.split("PartName=\"/").skip(1) {
                let part = &seg[..seg.find('"').unwrap()];
                assert!(got.iter().any(|g| g == part), "{k:?}: override for missing {part}");
            }
        }
        // 16:9 slide size.
        let p = create_new_file(&dir, NewFileKind::Pptx).unwrap();
        let pres = String::from_utf8(zip_read(&p, "ppt/presentation.xml")).unwrap();
        assert!(pres.contains(r#"<p:sldSz cx="12192000" cy="6858000"/>"#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// QA: `FLUENTOS_NEWFILE_DUMP=<dir> cargo test dump_samples -- --ignored`
    /// writes one file of each kind there (to open in Office / WPS).
    #[test]
    #[ignore]
    fn dump_samples() {
        let dir = PathBuf::from(std::env::var("FLUENTOS_NEWFILE_DUMP").expect("set FLUENTOS_NEWFILE_DUMP"));
        std::fs::create_dir_all(&dir).unwrap();
        for k in NewFileKind::ALL {
            println!("{}", create_new_file(&dir, k).unwrap().display());
        }
    }

    fn zip_read(p: &Path, name: &str) -> Vec<u8> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
        let mut f = z.by_name(name).unwrap();
        let mut v = Vec::new();
        f.read_to_end(&mut v).unwrap();
        v
    }
}
