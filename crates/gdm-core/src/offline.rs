// SPDX-License-Identifier: RPL-1.5
//! Offline copy of explored pages (IDM grabber "convert links in downloaded HTML files to local for offline
//! browsing"). A saved page may only point into its own folder tree: every link to a page or file that is on disk
//! becomes a relative path, a link the user clicks to anything else stays its web address, and anything a browser
//! would load by itself from elsewhere is removed. Scripts, frames, plugins, forms' targets and event handlers go;
//! a CSP meta comes first in <head>. Never a `file:` URL, `//host` or `\\host`: on Windows those are UNC paths, and
//! an SMB request sends the user's Windows login (council 2026-12-24).
use dom_query::Document;
use std::path::{Component, Path};
use url::Url;

/// a page the crawl parsed (kept only when the offline copy is asked for): its address after redirects, the one
/// that was asked for (a link may use either), and its text
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Page {
    pub url: String,
    pub asked: String,
    pub html: String,
}

pub const CSP: &str = "default-src 'none'; base-uri 'none'; form-action 'none'; script-src 'none'; connect-src 'none'; \
object-src 'none'; frame-src 'none'; worker-src 'none'; manifest-src 'none'; img-src file: data:; \
style-src 'unsafe-inline'; font-src file: data:; media-src file:";

/// removed with their content: nothing in them is shown offline, or they would load or run something
const DROP: &str = "script, noscript, template, object, embed, applet, iframe, frame, portal, base, meta[http-equiv], \
meta[charset], meta[name=referrer], set, animate, animateMotion, animateTransform, animatemotion, animatetransform, discard, \
xmp, noembed, noframes, plaintext, math, svg style, svg script";

/// removed again in every pass after the first (GDM's own metas stay)
const DROP_AGAIN: &str = "script, noscript, template, object, embed, applet, iframe, frame, portal, base, set, animate, animateMotion, \
animateTransform, animatemotion, animatetransform, discard, xmp, noembed, noframes, plaintext, math, svg style, svg script";

/// attributes that hold one URL
const URL_ATTRS: [&str; 10] = ["href", "src", "poster", "background", "lowsrc", "dynsrc", "longdesc", "cite", "data", "icon"];

/// first in every saved page's <head>
fn meta() -> String {
    format!("<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\"><meta name=\"referrer\" content=\"no-referrer\">")
}

fn attr_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// the file name of a saved page: its last path segment, `index.html` for a folder, always ending in .html/.htm
pub fn page_leaf(u: &Url) -> String {
    let last = u.path().rsplit('/').next().unwrap_or("");
    if last.is_empty() {
        return "index.html".into();
    }
    let n = crate::name::sanitize(&crate::name::pct_decode(last));
    let l = n.to_ascii_lowercase();
    if l.ends_with(".html") || l.ends_with(".htm") {
        n
    } else {
        format!("{n}.html")
    }
}

/// `to` from a page in `from`, as a relative URL (each segment percent-encoded); None on another drive
pub fn rel_path(from: &Path, to: &Path) -> Option<String> {
    let norm = |p: &Path| -> Vec<String> {
        p.components()
            .filter_map(|c| match c {
                Component::Prefix(x) => Some(x.as_os_str().to_string_lossy().to_lowercase()),
                Component::Normal(x) => Some(x.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect()
    };
    let (a, b) = (norm(from), norm(to));
    if a.first() != b.first() || a.is_empty() {
        return None;
    }
    let same = a.iter().zip(&b).take_while(|(x, y)| x.to_lowercase() == y.to_lowercase()).count();
    let mut parts: Vec<String> = vec!["..".into(); a.len() - same];
    parts.extend(b[same..].iter().map(|s| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20")));
    Some(parts.join("/"))
}

fn http(u: &Url) -> bool {
    matches!(u.scheme(), "http" | "https")
}

/// a URL that could reach another computer from a file:// page: read as the browser does first (tabs and new
/// lines removed, C0 controls and spaces trimmed, `\` the same as `/`)
fn far(s: &str) -> bool {
    let t: String = s.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let t = t.trim_matches(|c: char| c <= ' ').to_ascii_lowercase();
    let mut c = t.chars();
    matches!((c.next(), c.next()), (Some('/' | '\\'), Some('/' | '\\'))) || t.starts_with("file:")
}

/// attributes read as CSS (SVG presentation attributes and style): always cleaned, escapes included
const AS_CSS: [&str; 11] = ["style", "fill", "stroke", "filter", "mask", "clip-path", "marker", "marker-start", "marker-mid", "marker-end", "cursor"];

/// at most this much stylesheet text is put into one page
const SHEETS_MAX: usize = 4 << 20;

/// CSS with every url() and src() made local (or `none`), @import dropped, any string that names another
/// computer emptied. Escapes, comments and nesting are the CSS tokenizer's (cssparser), not a pattern's.
pub fn css(text: &str, base: &Url, local: &dyn Fn(&Url) -> Option<String>) -> String {
    let mut p = cssparser::Parser::new(text);
    let mut out = String::with_capacity(text.len());
    walk(&mut p, base, local, &mut out);
    // a `<` that could open markup is written as a CSS escape: the text never ends the <style> it is put in,
    // nor becomes an element when the page is read again (in SVG or MathML, <style> holds markup)
    let mut esc = String::with_capacity(out.len());
    let mut it = out.chars().peekable();
    while let Some(c) = it.next() {
        if c == '<' && it.peek().is_some_and(|n| n.is_ascii_alphabetic() || matches!(n, '/' | '!' | '?')) {
            esc.push_str("\\3c ");
        } else {
            esc.push(c);
        }
    }
    let out = esc;
    // read once more as the browser will: anything still pointing away (a token the tokenizer reads otherwise
    // than it was written) and the whole CSS goes
    if safe(&mut cssparser::Parser::new(&out)) {
        out
    } else {
        String::new()
    }
}

/// a url() / src() that stays in the folder: a fragment, data:, or a relative path
fn stays(u: &str) -> bool {
    let t = u.trim();
    let head = t.split(['/', '?', '#']).next().unwrap_or("");
    t.starts_with('#') || t.to_ascii_lowercase().starts_with("data:") || (!far(t) && !head.contains(':'))
}

fn safe(p: &mut cssparser::Parser) -> bool {
    use cssparser::Token;
    while let Ok(t) = p.next_including_whitespace_and_comments() {
        let ok = match t.clone() {
            Token::UnquotedUrl(u) => stays(&u),
            Token::QuotedString(s) => !far(&s),
            Token::AtKeyword(k) => !k.eq_ignore_ascii_case("import"),
            Token::BadUrl(_) => false,
            Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                let url = matches!(&t, Token::Function(f) if f.eq_ignore_ascii_case("url") || f.eq_ignore_ascii_case("src"));
                let mut inner = true;
                let _ = p.parse_nested_block(|p| {
                    inner = if url {
                        let mut ok = true;
                        while let Ok(t) = p.next() {
                            if let Token::QuotedString(s) = t {
                                ok &= stays(s);
                            }
                        }
                        ok
                    } else {
                        safe(p)
                    };
                    Ok::<_, cssparser::ParseError<()>>(())
                });
                inner
            }
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn css_url(raw: &str, base: &Url, local: &dyn Fn(&Url) -> Option<String>) -> String {
    let raw = raw.trim();
    let to = if raw.starts_with('#') || raw.to_ascii_lowercase().starts_with("data:") {
        Some(raw.to_string())
    } else if far(raw) {
        None
    } else {
        base.join(raw).ok().filter(http).and_then(|u| local(&u))
    };
    match to {
        Some(t) => {
            let mut s = String::from("url(");
            let _ = cssparser::serialize_string(&t, &mut s);
            s.push(')');
            s
        }
        None => "none".into(),
    }
}

fn walk(p: &mut cssparser::Parser, base: &Url, local: &dyn Fn(&Url) -> Option<String>, out: &mut String) {
    use cssparser::{ToCss, Token};
    let mut skip_to_semicolon = false;
    while let Ok(t) = p.next_including_whitespace_and_comments() {
        let t = t.clone();
        if skip_to_semicolon {
            skip_to_semicolon = !matches!(t, Token::Semicolon);
            if matches!(t, Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock) {
                let _ = p.parse_nested_block(|_| Ok::<_, cssparser::ParseError<()>>(()));
            }
            continue;
        }
        match &t {
            // what is put in or taken out is fenced with comments: nothing on either side can join it
            Token::UnquotedUrl(u) => {
                out.push_str("/**/");
                out.push_str(&css_url(u, base, local));
                out.push_str("/**/");
            }
            Token::Function(f) if f.eq_ignore_ascii_case("url") || f.eq_ignore_ascii_case("src") => {
                let mut arg = None;
                let _ = p.parse_nested_block(|p| {
                    while let Ok(t) = p.next() {
                        if let Token::QuotedString(s) = t {
                            arg.get_or_insert_with(|| s.to_string());
                        }
                    }
                    Ok::<_, cssparser::ParseError<()>>(())
                });
                out.push_str("/**/");
                out.push_str(&arg.map(|a| css_url(&a, base, local)).unwrap_or_else(|| "none".into()));
                out.push_str("/**/");
            }
            Token::AtKeyword(k) if k.eq_ignore_ascii_case("import") => {
                out.push_str("/**/");
                skip_to_semicolon = true;
            }
            Token::QuotedString(s) if far(s) => out.push_str("/**/\"\"/**/"),
            Token::BadUrl(_) | Token::BadString(_) => out.push_str("/**/"),
            Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                let close = match t {
                    Token::SquareBracketBlock => ']',
                    Token::CurlyBracketBlock => '}',
                    _ => ')',
                };
                let _ = t.to_css(out);
                let _ = p.parse_nested_block(|p| {
                    walk(p, base, local, out);
                    Ok::<_, cssparser::ParseError<()>>(())
                });
                out.push(close);
            }
            _ => {
                let _ = t.to_css(out);
            }
        }
    }
}

/// srcset candidates (WHATWG): URL = a run of non-whitespace (trailing commas removed), descriptors to the comma
fn candidates(s: &str) -> Vec<(&str, &str)> {
    let mut v = vec![];
    let mut rest = s;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            return v;
        }
        let e = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let url = &rest[..e];
        rest = &rest[e..];
        if url.ends_with(',') {
            v.push((url.trim_end_matches(','), ""));
            continue;
        }
        let d = rest.find(',').unwrap_or(rest.len());
        v.push((url, rest[..d].trim()));
        rest = &rest[d..];
    }
}

/// the offline copy of one page. `local(u)`: the relative path of `u` (fragment removed) when that page or file is
/// on disk; `sheet(u)`: a stylesheet that is on disk, with the address it really came from (after redirects): it
/// is put into the page, its links resolved from that address.
pub fn render(html: &str, page: &Url, local: &dyn Fn(&Url) -> Option<String>, sheet: &dyn Fn(&Url) -> Option<(String, Url)>) -> String {
    let doc = Document::from(html);
    let base = doc.select("base[href]").first().attr("href").and_then(|h| page.join(h.trim()).ok()).filter(http).unwrap_or_else(|| page.clone());
    doc.select(DROP).remove();
    let fix = |raw: &str, nav: bool| -> Option<String> {
        let raw = raw.trim();
        if raw.starts_with('#') {
            return Some(raw.to_string());
        }
        if far(raw) {
            return None;
        }
        let u = base.join(raw).ok()?;
        match u.scheme() {
            "http" | "https" => {
                let mut bare = u.clone();
                bare.set_fragment(None);
                match local(&bare) {
                    Some(p) => Some(match u.fragment() {
                        Some(f) => format!("{p}#{f}"),
                        None => p,
                    }),
                    None => nav.then(|| u.to_string()),
                }
            }
            "mailto" | "tel" if nav => Some(u.to_string()),
            "data" if !nav => Some(raw.to_string()),
            _ => None,
        }
    };
    let all = doc.select("*");
    for el in all.nodes() {
        let tag = el.node_name().map(|n| n.to_ascii_lowercase()).unwrap_or_default();
        if tag == "link" {
            continue; // below, once
        }
        let mut drop: Vec<String> = vec![];
        let mut set: Vec<(String, String)> = vec![];
        for a in el.attrs() {
            let name = a.name.local.to_string().to_ascii_lowercase();
            let v: &str = &a.value;
            let new = if name.starts_with("on") || matches!(name.as_str(), "ping" | "action" | "formaction" | "srcdoc" | "manifest" | "integrity") {
                None
            } else if matches!(name.as_str(), "srcset" | "imagesrcset") {
                let kept: Vec<String> = candidates(v)
                    .into_iter()
                    .filter_map(|(u, d)| fix(u, false).filter(|x| !x.starts_with("data:")).map(|x| if d.is_empty() { x } else { format!("{x} {d}") }))
                    .collect();
                (!kept.is_empty()).then(|| kept.join(", "))
            } else if matches!(name.as_str(), "href" | "src" | "poster" | "background" | "lowsrc" | "dynsrc" | "longdesc" | "cite" | "data" | "icon")
            {
                fix(v, name == "href" && matches!(tag.as_str(), "a" | "area") || name == "cite" || name == "longdesc")
            } else if AS_CSS.contains(&name.as_str()) || v.to_ascii_lowercase().contains("url(") {
                Some(css(v, &base, local))
            } else {
                Some(v.to_string())
            };
            match new {
                Some(n) if n == v => {}
                Some(n) => set.push((a.name.local.to_string(), n)),
                None => drop.push(a.name.local.to_string()),
            }
        }
        if !drop.is_empty() || !set.is_empty() {
            let names: Vec<&str> = drop.iter().chain(set.iter().map(|(n, _)| n)).map(String::as_str).collect();
            el.remove_attrs(&names);
            for (n, v) in &set {
                el.set_attr(n, v);
            }
        }
        if tag == "style" {
            el.set_text(css(&el.text(), &base, local).as_str());
        }
    }
    // stylesheets on disk go into the page once (their links resolved from where they came from); an icon on
    // disk stays; every other <link> goes
    let mut budget = SHEETS_MAX;
    let mut put = std::collections::HashSet::new();
    for l in doc.select("link").iter() {
        let rel = l.attr("rel").map(|r| r.to_ascii_lowercase()).unwrap_or_default();
        let is = |w: &str| rel.split_ascii_whitespace().any(|x| x == w);
        let href = l.attr("href").map(|h| h.to_string());
        let mut u = href.as_deref().filter(|h| !far(h)).and_then(|h| base.join(h.trim()).ok()).filter(http);
        if let Some(u) = u.as_mut() {
            u.set_fragment(None);
        }
        match u {
            // each sheet once, read only while the budget lasts
            Some(u) if is("stylesheet") && !is("alternate") => {
                match (budget > 0 && put.insert(u.to_string())).then(|| sheet(&u)).flatten().filter(|(t, _)| t.len() <= budget) {
                    Some((text, from)) => {
                        budget -= text.len();
                        l.replace_with_html(format!("<style>{}</style>", css(&text, &from, local)));
                    }
                    None => l.remove(),
                }
            }
            // an icon on disk stays, made again from nothing but its address
            Some(_) if is("icon") => match href.as_deref().and_then(|h| fix(h, false)) {
                Some(n) => l.replace_with_html(format!("<link rel=\"icon\" href=\"{}\">", attr_escape(&n))),
                None => l.remove(),
            },
            _ => l.remove(),
        }
    }
    doc.select("head").first().prepend_html(meta());
    // what the browser reads from this file may differ from what was written (SVG and MathML read markup in
    // places HTML reads text): read it again and clean it until nothing changes, else the page is left empty
    let mut out = doc.html().to_string();
    for _ in 0..4 {
        let next = clean(&out);
        if next == out {
            return out;
        }
        out = next;
    }
    format!("<!DOCTYPE html><html><head>{}</head><body></body></html>", meta())
}

/// a URL that is allowed to stay as written: relative (inside the folder), a fragment, data: for what is loaded,
/// http(s)/mailto/tel only for what the user clicks
fn ok_url(v: &str, nav: bool) -> bool {
    let t: String = v.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let t = t.trim_matches(|c: char| c <= ' ');
    if far(t) {
        return false;
    }
    let head = t.split(['/', '?', '#']).next().unwrap_or("");
    match head.split_once(':') {
        None => true,
        Some((s, _)) => {
            let s = s.to_ascii_lowercase();
            if nav {
                matches!(s.as_str(), "http" | "https" | "mailto" | "tel")
            } else {
                s == "data"
            }
        }
    }
}

/// one cleaning pass over a page already written by `render` (nothing rewritten, only taken out)
fn clean(html: &str) -> String {
    let doc = Document::from(html);
    doc.select(DROP_AGAIN).remove();
    for m in doc.select("meta[http-equiv]").iter() {
        if !m.attr("http-equiv").is_some_and(|v| v.trim().eq_ignore_ascii_case("content-security-policy")) {
            m.remove();
        }
    }
    let css_ok = |v: &str| safe(&mut cssparser::Parser::new(v));
    let all = doc.select("*");
    for el in all.nodes() {
        let tag = el.node_name().map(|n| n.to_ascii_lowercase()).unwrap_or_default();
        if tag == "link" {
            let icon = el.attr("rel").is_some_and(|r| r.trim().eq_ignore_ascii_case("icon"));
            if !icon || el.attrs().len() != 2 || !el.attr("href").is_some_and(|h| ok_url(&h, false)) {
                el.remove_from_parent();
            }
            continue;
        }
        let mut drop: Vec<String> = vec![];
        for a in el.attrs() {
            let name = a.name.local.to_string().to_ascii_lowercase();
            let v: &str = &a.value;
            let nav = name == "href" && matches!(tag.as_str(), "a" | "area") || name == "cite" || name == "longdesc";
            let bad = name.starts_with("on")
                || matches!(name.as_str(), "ping" | "action" | "formaction" | "srcdoc" | "manifest" | "integrity")
                || (URL_ATTRS.contains(&name.as_str()) && !ok_url(v, nav))
                || (matches!(name.as_str(), "srcset" | "imagesrcset") && candidates(v).iter().any(|(u, _)| !ok_url(u, false)))
                || ((AS_CSS.contains(&name.as_str()) || v.to_ascii_lowercase().contains("url(")) && !css_ok(v));
            if bad {
                drop.push(a.name.local.to_string());
            }
        }
        if !drop.is_empty() {
            el.remove_attrs(&drop.iter().map(String::as_str).collect::<Vec<_>>());
        }
        if tag == "style" && !css_ok(&el.text()) {
            el.set_text("");
        }
    }
    doc.html().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Url {
        Url::parse("https://e.com/docs/index.html").unwrap()
    }

    /// e.com/docs/* is on disk (as the same relative path), everything else is not
    fn local(u: &Url) -> Option<String> {
        (u.host_str() == Some("e.com") && u.path().starts_with("/docs/")).then(|| u.path()["/docs/".len()..].to_string())
    }

    fn sheet(u: &Url) -> Option<(String, Url)> {
        (u.path() == "/docs/site.css")
            .then(|| ("@import url(//evil/x.css); body { background: url(img/bg.png) } .x { background: url('//evil/a') }".into(), u.clone()))
    }

    fn out(html: &str) -> String {
        render(html, &page(), &local, &sheet)
    }

    #[test]
    fn links_on_disk_become_relative_others_stay_web_links_and_nothing_else_loads() {
        let o = out(r##"<html><head><title>T</title><link rel="stylesheet" href="site.css"><link rel=preload href="https://cdn.x/a.js">
            <link rel=stylesheet href="https://cdn.x/remote.css"></head><body>
            <a href="a.zip#top">a</a> <a href="https://other.org/p">o</a> <a href="mailto:x@e.com">m</a> <a href="#s">s</a>
            <img src="pic.png" srcset="pic-2x.png 2x, https://cdn.x/big.png 3x, data:image/png;base64,AAAA 4x">
            <img src="https://cdn.x/remote.png"> <video poster="https://cdn.x/p.jpg"><source src="v.mp4"></video></body></html>"##);
        assert!(o.contains("<title>T</title>"), "{o}");
        assert!(o.contains(r#"href="a.zip#top""#) && o.contains(r#"href="https://other.org/p""#) && o.contains(r##"href="#s""##));
        assert!(o.contains(r#"href="mailto:x@e.com""#));
        assert!(o.contains(r#"src="pic.png""#) && o.contains(r#"srcset="pic-2x.png 2x""#), "{o}");
        assert!(o.contains(r#"src="v.mp4""#));
        assert!(!o.contains("cdn.x"), "nothing loads from the net: {o}");
        assert!(o.contains(r#"url("img/bg.png")"#), "the sheet's links are made local: {o}");
        assert!(!o.contains("evil") && !o.contains("@import"), "{o}");
        assert!(o.find("Content-Security-Policy").unwrap() < o.find("<title>").unwrap(), "the CSP comes first");
    }

    #[test]
    fn hostile_markup_is_inert() {
        let o = out(r##"<html><head><meta http-equiv="refresh" content="0;url=https://evil/"><base href="javascript:alert(1)//">
            <meta charset="windows-1252"><script>alert(1)</script></head><body onload="x()">
            <img src=x onerror="alert(1)"><a href="javascript:alert(1)">j</a><a href="JaVaScRiPt:alert(1)">j2</a>
            <a href="file://evil/share/x">f</a><a href="//evil/x">p</a><img src="\\evil\share\x.png"><img src="/\evil/x">
            <iframe srcdoc="<script>alert(1)</script>"></iframe><iframe src="a.html"></iframe>
            <object data="x.swf"></object><embed src="x.swf"><form action="https://evil/post"><button formaction="https://evil/">b</button></form>
            <a href="a.zip" ping="https://evil/ping">p</a><noscript><img src="https://evil/n"></noscript><template><img src=//evil/t></template>
            <svg><image href="//evil/i"/><use xlink:href="file://evil/s#a"/><set attributeName="href" to="//evil/z"/>
            <animate attributeName="href" values="//evil/y"/><rect fill="url(//evil/f#g)" style="background:url(\2f\2f evil/e)"/></svg>
            <div style="background: u\72l(//evil/esc); content: '\2f\2f evil'">d</div>
            <style>/* it's */ .a { background: url( "//evil/c" ) } @import "//evil/i.css"; .b { background-image: image-set("//evil/s" 1x) }</style>
            <style>.c{}</style><p>&lt;/style&gt;</p></body></html>"##);
        let low = o.split("no-referrer").nth(1).unwrap().to_ascii_lowercase(); // after GDM's own CSP
        for bad in [
            "evil",
            "<script",
            "javascript:",
            "onerror",
            "onload",
            "<iframe",
            "<object",
            "<embed",
            "srcdoc",
            "ping=",
            "action=",
            "<noscript",
            "<template",
            "<set",
            "<animate",
            "refresh",
            "windows-1252",
            "<base",
            "file:",
            "@import",
        ] {
            assert!(!low.contains(bad), "{bad} is left in: {o}");
        }
        assert!(o.contains("<form>"), "the form stays, it just goes nowhere: {o}");
        // the result parsed again has nothing that runs or loads
        let again = Document::from(o.as_str());
        assert_eq!(again.select("script, iframe, object, embed, base").length(), 0);
        assert!(again.select("*").iter().all(|e| e.attrs().iter().all(|a| !a.name.local.to_ascii_lowercase().starts_with("on"))));
    }

    /// a stylesheet that was redirected resolves its links from where it came from, and is made local once: a
    /// file saved under another name is not looked up again from the page
    #[test]
    fn a_sheet_is_converted_once_from_its_own_address() {
        let local = |u: &Url| match u.path() {
            "/docs/img/a.png" => Some("renamed/a%20(1).png".to_string()),
            p if p.starts_with("/docs/renamed/") => None,
            p => p.strip_prefix("/docs/").map(str::to_string),
        };
        let sheet = |u: &Url| {
            (u.path() == "/docs/old.css")
                .then(|| (".a { background: url(../img/a.png) }".to_string(), Url::parse("https://e.com/docs/css/new.css").unwrap()))
        };
        let o = render(r#"<link rel=stylesheet href="old.css"><link rel=stylesheet href="old.css">"#, &page(), &local, &sheet);
        assert!(o.contains(r#"url("renamed/a%20(1).png")"#), "{o}");
        assert_eq!(o.matches("<style>").count(), 1, "the same sheet once: {o}");
    }

    /// what the browser reads as another computer, however it is written
    #[test]
    fn unc_in_any_spelling_is_removed() {
        for s in ["//evil/x", "\\\\evil\\x", "/\\evil/x", "\\/evil/x", "/\t/evil/x", " \n//evil/x", "FiLe://evil/x", "fi\tle:///c:/x"] {
            assert!(far(s), "{s:?}");
        }
        for s in ["x.png", "/a/b.png", "data:,x", "#frag", "Note: x"] {
            assert!(!far(s), "{s:?}");
        }
        let o = out(
            r#"<svg><rect fill="\75 rl(//evil/f)" stroke="u\72l('//evil/s')"/></svg><div style="background-image:image-set('/\9/evil/i' 1x)">x</div>"#,
        );
        assert!(!o.split("no-referrer").nth(1).unwrap().contains("evil"), "{o}");
    }

    /// a token taken out never joins its neighbours into a url() (security review 2026-12-24)
    #[test]
    fn removed_tokens_never_glue_into_a_url() {
        let base = Url::parse("https://e.com/docs/").unwrap();
        for s in ["a{b:u@import;rl(//evil/x)}", "a{b:u@import 'x';rl(//evil/x)}", "a{b:u\"\\\n\"rl(//evil/x)}", "a{b:u url(//evil/y)rl(//evil/x)}"] {
            let c = css(s, &base, &|_| None);
            assert!(safe(&mut cssparser::Parser::new(&c)), "{s} -> {c}");
            assert!(!c.replace("/**/", " ").contains("url(//"), "{s} -> {c}");
        }
        assert!(!safe(&mut cssparser::Parser::new("a{b:url(//evil/x)}")) && !safe(&mut cssparser::Parser::new("@import 'a.css';")));
        assert!(safe(&mut cssparser::Parser::new(r#"a{b:url("img/a%20b.png") url(#g) url(data:,x)}"#)));
    }

    /// markup that reads differently the second time (SVG/MathML <style>, nested forms) never ends with a link
    /// to another computer (security review 2026-12-24: mutation XSS)
    #[test]
    fn what_the_browser_reads_again_is_still_clean() {
        let payloads = [
            "<svg><style>&lt;img src=//evil/a&gt;</style></svg>",
            "<math><mtext><table><mglyph><style><img src=//evil/b></style></mglyph></table></mtext></math>",
            "<form><math><mtext></form><form><mglyph><style></math><img src=//evil/c>",
            "<svg><p><style><img src=//evil/d></style></svg>",
            "<style>a{b:'&lt;/style&gt;&lt;img src=//evil/e&gt;'}</style>",
            "<link rel=icon href=fav.png onload=x() style='background:url(//evil/f)'>",
            "<noembed>&lt;img src=//evil/g&gt;</noembed><xmp><img src=//evil/h></xmp>",
        ];
        for p in payloads {
            let o = out(&format!("<html><head></head><body>{p}</body></html>"));
            let mut cur = o.clone();
            for _ in 0..3 {
                let d = Document::from(cur.as_str());
                for el in d.select("*").nodes() {
                    for a in el.attrs() {
                        assert!(!far(&a.value) && !a.value.contains("evil"), "{p} -> {o}");
                        assert!(!a.name.local.to_ascii_lowercase().starts_with("on"), "{p} -> {o}");
                    }
                }
                cur = d.html().to_string();
            }
        }
        assert!(out("<link rel=icon href=fav.png onload=x()>").contains(r#"<link rel="icon" href="fav.png">"#));
        // a page that is clean reads the same again
        let o = out("<html><head><title>x</title></head><body><a href=a.zip>a</a><svg><rect fill=red/></svg></body></html>");
        assert_eq!(clean(&o), o);
    }

    /// CSS a page may hold never makes the converter stop (security review: parse_nested_block on a non-block)
    #[test]
    fn broken_css_never_panics() {
        let base = Url::parse("https://e.com/docs/").unwrap();
        for s in ["@import );", "@import ) url(x);", "@import 'x", "@import url(", "a{b:url(", "@import ]}) ;b{}", "\\", "a{}}}}}"] {
            let _ = css(s, &base, &|_| None);
        }
    }

    /// a <base> is followed as the browser would, then removed (the page's links are already resolved)
    #[test]
    fn base_is_followed_then_removed() {
        let o = out(r#"<html><head><base href="https://e.com/docs/sub/"></head><body><a href="x.html">x</a><a href="../y.zip">y</a></body></html>"#);
        assert!(o.contains(r#"href="sub/x.html""#) && o.contains(r#"href="y.zip""#) && !o.contains("<base"), "{o}");
    }

    #[test]
    fn page_names_and_relative_paths() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert_eq!(page_leaf(&u("https://e.com/")), "index.html");
        assert_eq!(page_leaf(&u("https://e.com/a/")), "index.html");
        assert_eq!(page_leaf(&u("https://e.com/a/about")), "about.html");
        assert_eq!(page_leaf(&u("https://e.com/a/p.php?id=2")), "p.php.html");
        assert_eq!(page_leaf(&u("https://e.com/a/Read%20Me.HTM")), "Read Me.HTM");
    }

    #[cfg(windows)]
    #[test]
    fn relative_paths() {
        let p = |s: &str| std::path::PathBuf::from(s);
        assert_eq!(rel_path(&p(r"C:\dl\e.com\docs"), &p(r"C:\dl\e.com\docs\a.zip")).as_deref(), Some("a.zip"));
        assert_eq!(rel_path(&p(r"C:\dl\e.com\docs\x"), &p(r"C:\dl\e.com\img\a b#1.png")).as_deref(), Some("../../img/a%20b%231.png"));
        assert_eq!(rel_path(&p(r"C:\dl"), &p(r"D:\dl\a.zip")), None, "another drive");
    }
}
