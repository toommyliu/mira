pub(super) struct Asset {
    pub(super) path: &'static str,
    pub(super) content_type: &'static str,
    pub(super) etag: &'static str,
    pub(super) immutable: bool,
    pub(super) identity: &'static [u8],
    pub(super) gzip: Option<&'static [u8]>,
    pub(super) brotli: Option<&'static [u8]>,
}

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Encoding {
    Identity,
    Gzip,
    Brotli,
}

impl Encoding {
    pub(super) fn header(self) -> Option<&'static str> {
        match self {
            Encoding::Identity => None,
            Encoding::Gzip => Some("gzip"),
            Encoding::Brotli => Some("br"),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Accepted {
    pub(super) gzip: bool,
    pub(super) brotli: bool,
}

impl Accepted {
    pub(super) fn parse(header: Option<&str>) -> Self {
        let mut accepted = Accepted::default();
        for item in header.unwrap_or_default().split(',') {
            let mut parts = item.split(';');
            let name = parts.next().unwrap_or_default().trim();
            let refused = parts.any(|parameter| {
                parameter
                    .trim()
                    .strip_prefix("q=")
                    .and_then(|q| q.trim().parse::<f32>().ok())
                    .is_some_and(|q| q <= 0.0)
            });
            match name {
                "gzip" => accepted.gzip = !refused,
                "br" => accepted.brotli = !refused,
                _ => {}
            }
        }
        accepted
    }
}

pub(super) fn find(path: &str) -> Option<&'static Asset> {
    if path == "/assets" {
        return None;
    }
    let exact = ASSETS.iter().find(|asset| asset.path == path);
    if path.starts_with("/assets/") {
        return exact;
    }
    exact.or_else(|| ASSETS.iter().find(|asset| asset.path == "/index.html"))
}

impl Asset {
    pub(super) fn body(&self, accepted: Accepted) -> (Encoding, &'static [u8]) {
        match (self.brotli, self.gzip) {
            (Some(brotli), _) if accepted.brotli => (Encoding::Brotli, brotli),
            (_, Some(gzip)) if accepted.gzip => (Encoding::Gzip, gzip),
            _ => (Encoding::Identity, self.identity),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_path_serves_the_shell_and_missing_assets_are_not_found() {
        let shell = find("/").unwrap();
        assert_eq!(shell.content_type, "text/html; charset=utf-8");
        assert!(!shell.immutable);
        assert_eq!(find("/pair").unwrap().path, "/index.html");
        assert!(find("/assets/missing.js").is_none());
        let script = ASSETS
            .iter()
            .find(|asset| asset.path.ends_with(".js"))
            .unwrap();
        assert!(find(script.path).unwrap().immutable);
    }

    #[test]
    fn root_files_serve_with_their_own_type() {
        for (path, content_type) in [
            ("/manifest.webmanifest", "application/manifest+json"),
            ("/icon.svg", "image/svg+xml"),
            ("/apple-touch-icon.png", "image/png"),
        ] {
            let asset = find(path).unwrap();
            assert_eq!((asset.path, asset.content_type), (path, content_type));
            assert!(!asset.immutable);
        }
        assert_eq!(find("/manifest").unwrap().path, "/index.html");
    }

    #[test]
    fn a_first_visit_downloads_less_than_235_kb() {
        let brotli = Accepted::parse(Some("br"));
        let sent: usize = ASSETS
            .iter()
            .filter(|asset| {
                [".html", ".js", ".css"]
                    .iter()
                    .any(|end| asset.path.ends_with(end))
            })
            .map(|asset| asset.body(brotli).1.len())
            .sum();
        assert!(sent < 235_000, "a first visit downloads {sent} bytes");
    }

    #[test]
    fn the_smallest_accepted_encoding_wins() {
        let shell = find("/").unwrap();
        let both = Accepted::parse(Some("gzip, deflate, br, zstd"));
        let gzip_only = Accepted::parse(Some("gzip, br;q=0"));
        let none = Accepted::parse(None);
        assert_eq!(shell.body(both).0, Encoding::Brotli);
        assert_eq!(shell.body(gzip_only).0, Encoding::Gzip);
        assert_eq!(shell.body(none), (Encoding::Identity, shell.identity));
    }
}
