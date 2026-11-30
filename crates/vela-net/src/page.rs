//! Subrecursos de uma pagina HTML: o que um navegador baixaria ao abri-la
//! (scripts, folhas de estilo, imagens, iframes, fontes pre-carregadas).
//! Scanner tolerante; nao e um parser HTML completo, so acha as tags.

use vela_shield::ResourceType;
use vela_url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subresource {
    pub url: Url,
    pub rtype: ResourceType,
}

/// Atributos de uma tag (`nome` minusculo, valor sem aspas).
fn attrs(tag: &str) -> Vec<(String, String)> {
    let b = tag.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // pula o nome da tag
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'/' {
        i += 1;
    }
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let ns = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        if ns == i {
            break;
        }
        let name = tag[ns..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vs = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = tag[vs..i].to_string();
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = tag[vs..i].to_string();
            }
        }
        out.push((name, decode_entities(&value)));
    }
    out
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&").replace("&#38;", "&").replace("&quot;", "\"").replace("&#x2F;", "/").replace("&#47;", "/")
}

fn get<'a>(a: &'a [(String, String)], k: &str) -> Option<&'a str> {
    a.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

/// Lista os subrecursos de `html`, resolvidos contra `base` (respeita `<base href>`).
pub fn subresources(html: &str, base: &Url) -> Vec<Subresource> {
    let mut base = base.clone();
    let mut out: Vec<Subresource> = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(off) = lower[i..].find('<') {
        let start = i + off;
        if lower[start..].starts_with("<!--") {
            i = lower[start..].find("-->").map_or(lower.len(), |e| start + e + 3);
            continue;
        }
        let Some(end_off) = lower[start..].find('>') else { break };
        let end = start + end_off;
        let tag = &html[start + 1..end];
        let ltag = &lower[start + 1..end];
        let name = ltag.split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or("");
        i = end + 1;
        let a = || attrs(tag);
        let mut push = |raw: Option<&str>, rtype: ResourceType| {
            if let Some(u) = raw.filter(|r| !r.trim().is_empty()).and_then(|r| vela_url::resolve(&base, r)) {
                if !out.iter().any(|s| s.url == u) {
                    out.push(Subresource { url: u, rtype });
                }
            }
        };
        match name {
            "base" => {
                if let Some(b) = get(&a(), "href").and_then(|h| vela_url::resolve(&base, h)) {
                    base = b;
                }
            }
            "script" => {
                let at = a();
                push(get(&at, "src"), ResourceType::Script);
                // pula o corpo do script (pode conter "<" a vontade)
                i = lower[i..].find("</script").map_or(lower.len(), |e| i + e);
            }
            "style" => i = lower[i..].find("</style").map_or(lower.len(), |e| i + e),
            "link" => {
                let at = a();
                let rel = get(&at, "rel").unwrap_or("").to_ascii_lowercase();
                let rels: Vec<&str> = rel.split_whitespace().collect();
                let rtype = if rels.contains(&"stylesheet") {
                    Some(ResourceType::Stylesheet)
                } else if rels.contains(&"preload") || rels.contains(&"modulepreload") {
                    Some(match get(&at, "as").unwrap_or("script") {
                        "style" => ResourceType::Stylesheet,
                        "font" => ResourceType::Font,
                        "image" => ResourceType::Image,
                        "fetch" => ResourceType::Xhr,
                        _ => ResourceType::Script,
                    })
                } else if rels.contains(&"icon") {
                    Some(ResourceType::Image)
                } else {
                    None
                };
                if let Some(t) = rtype {
                    push(get(&at, "href"), t);
                }
            }
            "img" => {
                let at = a();
                push(get(&at, "src"), ResourceType::Image);
            }
            "iframe" => {
                let at = a();
                push(get(&at, "src"), ResourceType::Subdocument);
            }
            "video" | "audio" | "source" => {
                let at = a();
                push(get(&at, "src"), ResourceType::Media);
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_resources() {
        let html = r#"<!doctype html><html><head>
            <base href="https://site.com/app/">
            <link rel="stylesheet" href="css/a.css"><link rel=preload as=font href="/f.woff2">
            <script src="//cdn.x.net/lib.js?v=1&amp;b=2"></script>
            <script>if (a < b) { document.write('<img src="nao.png">') }</script>
            <!-- <img src="comentado.png"> -->
            <style>.x{background:url(nao-conta.png)}</style>
        </head><body><IMG SRC='logo.png' alt=x><iframe src="https://ads.tracker.com/f"></iframe>
            <img src="data:image/png;base64,AAA"><img src="logo.png"></body></html>"#;
        let base = Url::parse("https://site.com/").unwrap();
        let got: Vec<(String, ResourceType)> = subresources(html, &base).into_iter().map(|s| (s.url.to_string(), s.rtype)).collect();
        assert_eq!(
            got,
            vec![
                ("https://site.com/app/css/a.css".to_string(), ResourceType::Stylesheet),
                ("https://site.com/f.woff2".to_string(), ResourceType::Font),
                ("https://cdn.x.net/lib.js?v=1&b=2".to_string(), ResourceType::Script),
                ("https://site.com/app/logo.png".to_string(), ResourceType::Image),
                ("https://ads.tracker.com/f".to_string(), ResourceType::Subdocument),
            ]
        );
    }
}
