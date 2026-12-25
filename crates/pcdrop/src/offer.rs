//! What a sender offers, in words for the person asked.
//!
//! Every string here comes from a stranger's device, so it's cut short and
//! stripped of what could change how the rest reads.

use owly_airdrop::proto::messages::{AskFile, AskRequest, Offer};

const NAME_MAX: usize = 60;

/// What to tell the person asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub who: String,
    /// Such as "a photo" or "3 files".
    pub what: String,
    /// The file's name, when there's one and it tells something, or the link.
    pub name: String,
    pub count: usize,
    /// Bytes in all, if the sender said.
    pub total: Option<u64>,
    /// The offer is links, which accepting opens.
    pub links: bool,
    /// Something in it can run.
    pub program: bool,
    pub kind: Kind,
}

/// One line of someone else's text, safe to show.
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, ch) in text
        .chars()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .map(|c| if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c })
        .enumerate()
    {
        if i == max {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut n = bytes as f64;
    let mut unit = 0;
    while n >= 1024.0 && unit + 1 < UNITS.len() {
        n /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} bytes"),
        _ if n < 10.0 => format!("{n:.1} {}", UNITS[unit]),
        _ => format!("{n:.0} {}", UNITS[unit]),
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Kind {
    Photo,
    Video,
    Folder,
    File,
    Link,
}

/// Whether opening it by itself could run a stranger's program.
pub fn is_program(name: &str) -> bool {
    // Windows leaves dots and spaces at the end of a name out.
    let name = name.trim_end_matches(['.', ' ']);
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    const MORE: &[&str] = &[
        "appinstaller", "appref-ms", "appx", "appxbundle", "chm", "cpl", "diagcab", "hta", "img",
        "iso", "jar", "jnlp", "library-ms", "lnk", "msix", "msixbundle", "one", "ps1", "psm1",
        "py", "pyw", "rdp", "scf", "search-ms", "settingcontent-ms", "sh", "theme", "themepack",
        "url", "vhd", "vhdx", "vbs", "website", "wsf", "xll",
    ];
    if MORE.contains(&ext.as_str()) {
        return true;
    }
    let dotted = crate::wide(format!(".{ext}"));
    // SAFETY: a zero-terminated string.
    unsafe { windows_sys::Win32::UI::Shell::AssocIsDangerous(dotted.as_ptr()) != 0 }
}

pub fn kind_of(name: &str, is_directory: bool) -> Kind {
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    let is = |list: &[&str]| list.iter().any(|x| x.eq_ignore_ascii_case(ext));
    if is_directory {
        Kind::Folder
    } else if is(&["jpg", "jpeg", "heic", "heif", "png", "gif", "webp", "tiff", "dng"]) {
        Kind::Photo
    } else if is(&["mov", "mp4", "m4v", "hevc"]) {
        Kind::Video
    } else {
        Kind::File
    }
}

/// Says how many of what there are.
fn count(files: &[AskFile]) -> (Kind, String) {
    let kind = |f: &AskFile| kind_of(&f.name, f.is_directory);
    let first = files.first().map_or(Kind::File, kind);
    let same = files.iter().all(|f| kind(f) == first);
    let (one, many) = match first {
        Kind::Photo if same => ("photo", "photos"),
        Kind::Video if same => ("video", "videos"),
        Kind::Folder if same => ("folder", "folders"),
        _ if same => ("file", "files"),
        _ => ("item", "items"),
    };
    let text = match files.len() {
        1 => format!("a {one}"),
        n => format!("{n} {many}"),
    };
    (if same { first } else { Kind::File }, text)
}

pub fn describe(ask: &AskRequest) -> Description {
    let who = match clean(&ask.sender_computer_name, NAME_MAX) {
        name if name.is_empty() => "Someone nearby".into(),
        name => name,
    };
    match &ask.offer {
        Offer::Files(files) => {
            let (kind, what) = count(files);
            let name = match files.as_slice() {
                // "IMG_3381.PNG" says less than the picture itself.
                [one] if !matches!(kind, Kind::Photo | Kind::Video) => clean(&one.name, NAME_MAX),
                _ => String::new(),
            };
            Description {
                who,
                what,
                name,
                count: files.len(),
                total: files
                    .iter()
                    .map(|f| f.size)
                    .try_fold(0u64, |sum, n| sum.checked_add(n?))
                    .filter(|&t| t > 0),
                links: false,
                program: files.iter().any(|f| !f.is_directory && is_program(&f.name)),
                kind,
            }
        }
        Offer::Urls(urls) => Description {
            who,
            what: match urls.len() {
                1 => "a link".into(),
                n => format!("{n} links"),
            },
            name: urls.first().map(|u| clean(u, 200)).unwrap_or_default(),
            count: urls.len(),
            total: None,
            links: true,
            program: false,
            kind: Kind::Link,
        },
    }
}

/// Whether a shared link is one to open in the browser. Others could start
/// any program that registered for them.
pub fn is_web(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c == '"' || c == ' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> AskFile {
        AskFile {
            name: name.into(),
            file_type: "public.data".into(),
            size: Some(size),
            bom_path: format!("./{name}"),
            is_directory: false,
        }
    }

    fn ask(from: &str, offer: Offer) -> AskRequest {
        AskRequest {
            transfer_id: None,
            transfer_type: None,
            sender_computer_name: from.into(),
            sender_model_name: "iPhone".into(),
            sender_id: String::new(),
            bundle_id: String::new(),
            sender_record: None,
            file_icon: None,
            offer,
            described: String::new(),
        }
    }

    #[test]
    fn describes_files() {
        let d = describe(&ask("My iPhone", Offer::Files(vec![file("IMG_1.jpeg", 3 << 20)])));
        assert_eq!((d.who.as_str(), d.what.as_str(), d.name.as_str()), ("My iPhone", "a photo", ""));
        assert_eq!((d.total, d.kind), (Some(3 << 20), Kind::Photo));
        let many: Vec<_> = (0..7).map(|i| file(&format!("{i}.MOV"), 1 << 30)).collect();
        let d = describe(&ask("", Offer::Files(many)));
        assert_eq!((d.who.as_str(), d.what.as_str()), ("Someone nearby", "7 videos"));
        assert_eq!(size(d.total.unwrap()), "7.0 GB");
        let mixed = vec![file("a.jpg", 1), file("b.pdf", 2)];
        assert_eq!(describe(&ask("x", Offer::Files(mixed))).what, "2 items");
        // Sizes that add up to more than there are.
        let huge = vec![file("a", u64::MAX), file("b", 9)];
        assert_eq!(describe(&ask("x", Offer::Files(huge))).total, None);
        let d = describe(&ask("x", Offer::Urls(vec!["https://example.com/a".into()])));
        assert_eq!((d.what.as_str(), d.name.as_str()), ("a link", "https://example.com/a"));
        assert!(d.links);
    }

    #[test]
    fn a_name_cannot_disguise_itself() {
        let d = describe(&ask(
            "Mum\n\nPC Drop: safe\u{202e}",
            Offer::Files(vec![file("photo\u{202e}gpj.exe", 1)]),
        ));
        assert_eq!(d.who.lines().count(), 1);
        assert_eq!(d.name, "photogpj.exe");
        assert!(d.program);
        assert_eq!(clean(&"a".repeat(99), 60).chars().count(), 61);
    }

    #[test]
    fn knows_programs() {
        for bad in ["a.exe", "A.EXE", "b.lnk", "c.ps1", "d.msi", "e.bat", "f.js", "g.exe.", "h.scr. ", "i.iso"] {
            assert!(is_program(bad), "{bad}");
        }
        for good in ["a.jpg", "b.HEIC", "c.pdf", "d.docx", "e.mov", "f", "g.zip", "exe", "h.txt"] {
            assert!(!is_program(good), "{good}");
        }
    }

    #[test]
    fn opens_only_web_links() {
        assert!(is_web("https://example.com/a?b=c"));
        assert!(is_web("HTTP://example.com"));
        for bad in ["file:///c:/x.exe", "ms-settings:", "C:\\x.exe", "https://a\" b", "", "https://a b"] {
            assert!(!is_web(bad), "{bad}");
        }
    }
}
