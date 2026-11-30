//! Limpeza de URLs: tira parametros que so servem para rastrear o clique
//! (`utm_*`, `fbclid`, `gclid`...) antes de navegar.

use alloc::string::String;

/// Parametros removidos de qualquer site.
const EXACT: &[&str] = &[
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "yclid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "igshid",
    "mc_cid",
    "mc_eid",
    "_hsenc",
    "_hsmi",
    "__hssc",
    "__hstc",
    "__hsfp",
    "hsctatracking",
    "mkt_tok",
    "oly_anon_id",
    "oly_enc_id",
    "vero_id",
    "vero_conv",
    "_openstat",
    "s_cid",
    "srsltid",
    "rb_clickid",
    "ef_id",
    "zanpid",
];
/// Prefixos removidos (`utm_source`, `utm_medium`, ...).
const PREFIX: &[&str] = &["utm_", "pk_", "mtm_"];

fn is_tracking(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    EXACT.contains(&k.as_str()) || PREFIX.iter().any(|p| k.starts_with(p))
}

/// URL sem os parametros de rastreamento; `None` se nada mudou.
pub fn clean_url(url: &str) -> Option<String> {
    let (base, frag) = match url.find('#') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    let (path, query) = base.split_once('?')?;
    let mut kept = String::new();
    let mut removed = false;
    for pair in query.split('&') {
        let key = pair.split('=').next().unwrap_or("");
        if pair.is_empty() || is_tracking(key) {
            removed |= !pair.is_empty();
            continue;
        }
        if !kept.is_empty() {
            kept.push('&');
        }
        kept.push_str(pair);
    }
    if !removed {
        return None;
    }
    let mut out = String::from(path);
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept);
    }
    out.push_str(frag);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tracking_params() {
        assert_eq!(
            clean_url("https://loja.com/p?id=7&utm_source=news&utm_medium=email&fbclid=abc#topo").as_deref(),
            Some("https://loja.com/p?id=7#topo")
        );
        assert_eq!(clean_url("https://x.com/?gclid=1").as_deref(), Some("https://x.com/"));
        assert_eq!(clean_url("https://x.com/?q=utm"), None);
        assert_eq!(clean_url("https://x.com/"), None);
    }
}
