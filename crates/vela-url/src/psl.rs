//! Sufixos publicos (Public Suffix List, subconjunto embutido).
//!
//! Sem uma regra explicita, o ultimo rotulo e o sufixo (regra "*" da PSL),
//! o que ja cobre `.com`, `.org`, `.br`... Aqui ficam os sufixos de varios
//! rotulos mais comuns (registros nacionais e hospedagens onde cada
//! subdominio e de um dono diferente). TODO: gerar a lista completa da
//! https://publicsuffix.org a partir de `tools/` em tempo de build.

/// Ordenada para busca binaria (verificado em teste).
static SUFFIXES: &[&str] = &[
    "ac.jp",
    "ac.uk",
    "adv.br",
    "app.github.dev",
    "appspot.com",
    "arq.br",
    "art.br",
    "asn.au",
    "azurewebsites.net",
    "b-cdn.net",
    "bitbucket.io",
    "blog.br",
    "blogspot.com",
    "blogspot.com.br",
    "cloudfront.net",
    "co.in",
    "co.jp",
    "co.kr",
    "co.nz",
    "co.uk",
    "co.za",
    "codeberg.page",
    "com.ar",
    "com.au",
    "com.br",
    "com.cn",
    "com.co",
    "com.hk",
    "com.mx",
    "com.pt",
    "com.sg",
    "com.tr",
    "com.tw",
    "com.uy",
    "deno.dev",
    "dev.br",
    "eco.br",
    "edu.au",
    "edu.br",
    "eng.br",
    "esp.br",
    "eti.br",
    "fastly.net",
    "firebaseapp.com",
    "fly.dev",
    "github.io",
    "gitlab.io",
    "glitch.me",
    "gov.au",
    "gov.br",
    "gov.uk",
    "herokuapp.com",
    "ind.br",
    "inf.br",
    "jus.br",
    "leg.br",
    "ltd.uk",
    "me.uk",
    "mil.br",
    "mus.br",
    "ne.jp",
    "net.au",
    "net.br",
    "netlify.app",
    "ngrok.io",
    "nhs.uk",
    "nom.br",
    "ntr.br",
    "onrender.com",
    "or.jp",
    "org.au",
    "org.br",
    "org.uk",
    "pages.dev",
    "plc.uk",
    "pro.br",
    "rec.br",
    "replit.app",
    "s3.amazonaws.com",
    "sch.uk",
    "srv.br",
    "tmp.br",
    "tur.br",
    "tv.br",
    "vercel.app",
    "web.app",
    "workers.dev",
];

pub fn is_public_suffix(s: &str) -> bool {
    SUFFIXES.binary_search(&s).is_ok() || !s.contains('.')
}

/// Comprimento, em bytes, do sufixo publico no fim de `host`.
pub fn public_suffix_len(host: &str) -> usize {
    // da esquerda para a direita: o primeiro candidato listado e o mais longo
    let mut start = 0;
    loop {
        let cand = &host[start..];
        if SUFFIXES.binary_search(&cand).is_ok() {
            return cand.len();
        }
        match cand.find('.') {
            Some(i) => start += i + 1,
            None => return cand.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_sorted_and_unique() {
        for w in SUFFIXES.windows(2) {
            assert!(w[0] < w[1], "{} >= {}", w[0], w[1]);
        }
    }

    #[test]
    fn suffix_len() {
        assert_eq!(public_suffix_len("a.b.com.br"), 6);
        assert_eq!(public_suffix_len("example.com"), 3);
        assert_eq!(public_suffix_len("x.blogspot.com.br"), "blogspot.com.br".len());
        assert!(is_public_suffix("com"));
        assert!(is_public_suffix("github.io"));
        assert!(!is_public_suffix("example.com"));
    }
}
