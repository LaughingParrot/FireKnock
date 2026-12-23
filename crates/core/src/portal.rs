//! Reads Fortinet pages. Works on text only and never touches the network.

/// The login form as the portal wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// Where the form is sent. May be relative, or empty for the same page.
    pub action: String,
    /// Hidden fields, including Fortinet's `magic` and `4Tredir`.
    pub hidden: Vec<(String, String)>,
    pub user_field: String,
    pub password_field: String,
}

/// Undoes HTML entities and script escapes that appear in Fortinet links.
fn decode(text: &str) -> String {
    text.replace("\\/", "/")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#47;", "/")
        .replace("&#x2F;", "/")
        .replace("&#x2f;", "/")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Finds a link to `/<page>?<token>`, such as `fgtauth` or `keepalive`.
/// The link can be absolute or relative and can sit in HTML, script or a header.
pub fn find_link(text: &str, page: &str) -> Option<String> {
    let text = decode(text);
    let marker = format!("{page}?");
    let stop = |c: char| c.is_whitespace() || "\"'<>;()\\,".contains(c);
    for (at, _) in text.match_indices(&marker) {
        let before = &text[..at];
        if before.chars().next_back().is_some_and(|c| !(stop(c) || c == '=' || c == '/')) {
            continue; // part of a longer word, such as `nokeepalive?`
        }
        // `=` also ends the left side, for `url=https://...` in a meta tag.
        let start = before
            .rfind(|c: char| stop(c) || c == '=')
            .map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
        let token_at = at + marker.len();
        let rest = &text[token_at..];
        let end = rest.find(stop).unwrap_or(rest.len());
        if end > 0 {
            return Some(text[start..token_at + end].to_string());
        }
    }
    None
}

/// Returns the Fortinet login form, or `None` if the page has no `magic` field
/// and password field.
pub fn parse_form(html: &str) -> Option<Form> {
    let mut action = String::new();
    let (mut hidden, mut user, mut password) = (Vec::new(), None, None);
    for (name, attrs) in tags(html) {
        let get = |key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        if name == "form" {
            // A page can hold several forms. Keep the one with the password.
            if password.is_some() {
                break;
            }
            action = get("action").unwrap_or_default();
            hidden.clear();
            user = None;
        } else if name == "input" {
            let Some(field) = get("name").filter(|n| !n.is_empty()) else { continue };
            match get("type").unwrap_or_default().to_ascii_lowercase().as_str() {
                "hidden" => hidden.push((field, get("value").unwrap_or_default())),
                "password" => password = password.or(Some(field)),
                "" | "text" | "email" => user = user.or(Some(field)),
                _ => {}
            }
        }
    }
    if !hidden.iter().any(|(k, _)| k == "magic") {
        return None;
    }
    Some(Form { action, hidden, user_field: user.unwrap_or_else(|| "username".into()), password_field: password? })
}

/// Lists opening tags with their attributes, skipping comments, scripts and styles.
fn tags(html: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
            continue;
        }
        let name_len = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
        if name_len == 0 {
            continue;
        }
        let name = rest[..name_len].to_ascii_lowercase();
        let (attrs, after) = attributes(&rest[name_len..]);
        rest = after;
        if name == "script" || name == "style" {
            let close = format!("</{name}");
            let end = rest.as_bytes().windows(close.len()).position(|w| w.eq_ignore_ascii_case(close.as_bytes()));
            rest = end.map_or("", |i| &rest[i..]);
        }
        out.push((name, attrs));
    }
    out
}

fn attributes(mut s: &str) -> (Vec<(String, String)>, &str) {
    let mut out = Vec::new();
    loop {
        s = s.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if s.is_empty() {
            return (out, s);
        }
        if let Some(after) = s.strip_prefix('>') {
            return (out, after);
        }
        let end = s
            .char_indices()
            .skip(1) // always move forward, even on a stray `=`
            .find(|(_, c)| c.is_whitespace() || "=>/".contains(*c))
            .map_or(s.len(), |(i, _)| i);
        let key = s[..end].to_ascii_lowercase();
        s = s[end..].trim_start();
        let mut value = "";
        if let Some(after) = s.strip_prefix('=') {
            s = after.trim_start();
            if let Some(quote) = s.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let body = &s[1..];
                let close = body.find(quote).unwrap_or(body.len());
                value = &body[..close];
                s = body.get(close + 1..).unwrap_or("");
            } else {
                let close = s.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(s.len());
                value = &s[..close];
                s = &s[close..];
            }
        }
        out.push((key, decode(value)));
    }
}

/// True if the page says the login failed.
pub fn says_rejected(html: &str) -> bool {
    let text = html.to_ascii_lowercase();
    [
        "authentication failed",
        "authentication failure",
        "invalid credential",
        "invalid username",
        "invalid password",
        "wrong username",
        "wrong password",
        "incorrect username",
        "incorrect password",
        "login failed",
    ]
    .iter()
    .any(|p| text.contains(p))
}

/// True if the page hands the login over to another sign-in system.
pub fn needs_other_sign_in(html: &str) -> bool {
    let text = html.to_ascii_lowercase();
    ["samlrequest", "/saml", "remote/saml", "name=\"tokencode\"", "fortitoken"].iter().any(|p| text.contains(p))
}

/// Removes query strings and known secrets, so text is safe to log.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut text = text.to_string();
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        text = text.replace(*s, "[removed]");
    }
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find('?') {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let end = rest.find(|c: char| c.is_whitespace() || "\"'<>);,".contains(c)).unwrap_or(rest.len());
        if end > 0 {
            out.push_str("[removed]");
        }
        rest = &rest[end..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_in_every_place_fortinet_puts_them() {
        for (text, want) in [
            (
                r#"<script>window.location="https://fw.example:8090/fgtauth?034ea021";</script>"#,
                "https://fw.example:8090/fgtauth?034ea021",
            ),
            (
                r#"<meta http-equiv="refresh" content="0;url=https://fw.example:1003/fgtauth?ab12">"#,
                "https://fw.example:1003/fgtauth?ab12",
            ),
            (r#"location.href='https:\/\/fw.example:8090\/fgtauth?ab12'"#, "https://fw.example:8090/fgtauth?ab12"),
            ("https://fw.example/fgtauth?a&amp;b", "https://fw.example/fgtauth?a&b"),
            (r#"<a href="/fgtauth?ab12">"#, "/fgtauth?ab12"),
        ] {
            assert_eq!(find_link(text, "fgtauth").as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn ignores_words_that_only_look_like_links() {
        assert_eq!(find_link("nokeepalive?abc", "keepalive"), None);
        assert_eq!(find_link(r#""/keepalive?""#, "keepalive"), None);
        assert_eq!(find_link(r#"<a href="/logout?77">"#, "keepalive"), None);
        assert_eq!(find_link("é keepalive?ab", "keepalive").as_deref(), Some("keepalive?ab"));
    }

    #[test]
    fn reads_a_login_form() {
        let html = r#"<!-- <input type=password name=old> --><style>a>b{}</style>
          <form action="/" method="post"><input type="hidden" name="4Tredir" value="http://x/?a=1&amp;b=2">
          <INPUT TYPE=hidden NAME=magic VALUE=034ea02187c4c8d7><input name="username" id=ft_un>
          <input type='password' name='password'/><input type=submit name=go></form>"#;
        let form = parse_form(html).unwrap();
        assert_eq!(form.action, "/");
        assert_eq!(
            form.hidden,
            [("4Tredir".into(), "http://x/?a=1&b=2".into()), ("magic".into(), "034ea02187c4c8d7".into())]
        );
        assert_eq!((form.user_field.as_str(), form.password_field.as_str()), ("username", "password"));
    }

    #[test]
    fn picks_the_form_with_the_password() {
        let html = r#"<form action=/search><input name=q></form>
          <form action=/go><input type=hidden name=magic value=1><input name=u><input type=password name=p></form>
          <form action=/other><input type=hidden name=x value=2></form>"#;
        let form = parse_form(html).unwrap();
        assert_eq!((form.action.as_str(), form.user_field.as_str()), ("/go", "u"));
        assert_eq!(form.hidden.len(), 1);
    }

    #[test]
    fn other_login_pages_are_not_fortinet() {
        assert_eq!(parse_form("<form><input name=u><input type=password name=p></form>"), None);
        assert_eq!(parse_form("<form><input type=hidden name=magic value=1></form>"), None);
    }

    #[test]
    fn broken_html_never_panics_or_hangs() {
        for html in [
            "<",
            "<input",
            "<input =",
            "<input name='",
            "<form <<< >",
            "<script>",
            "<!--",
            "<é",
            "<input name==\"é",
            "<a =é>",
        ] {
            assert_eq!(parse_form(html), None, "{html}");
        }
    }

    #[test]
    fn redacts_tokens_and_secrets() {
        let text = redact("https://fw/keepalive?0e05 user=student01 pw=hunter2", &["student01", "hunter2"]);
        assert_eq!(text, "https://fw/keepalive?[removed] user=[removed] pw=[removed]");
    }

    /// Pages of up to 1 MB come from whoever runs the network.
    #[test]
    fn hostile_pages_are_read_quickly() {
        let big = |piece: &str| piece.repeat((1 << 20) / piece.len());
        let pages = [
            big("<script></script>"),
            big("<script>"),
            big("xfgtauth?"),
            big("<form><input "),
            big("<a b='"),
            big("<!-- -->"),
            big("&amp;"),
            big("é<"),
            big("?"),
        ];
        for page in pages {
            let start = std::time::Instant::now();
            let _ = (
                parse_form(&page),
                find_link(&page, "fgtauth"),
                says_rejected(&page),
                needs_other_sign_in(&page),
                redact(&page, &["é"]),
            );
            assert!(start.elapsed().as_secs() < 5, "took {:?} for a page of {:?}", start.elapsed(), &page[..12]);
        }
    }

    #[test]
    fn random_pages_never_panic() {
        let pieces = [
            "<",
            ">",
            "\"",
            "'",
            "=",
            "/",
            "?",
            "&amp;",
            "é",
            "😀",
            "\0",
            " ",
            "<form",
            "<input",
            "type=password",
            "name=",
            "magic",
            "hidden",
            "<script>",
            "</script",
            "<!--",
            "-->",
            "fgtauth?",
            "https:\\/\\/",
            "keepalive?",
        ];
        let mut seed = 7u64;
        for _ in 0..20_000 {
            let mut page = String::new();
            for _ in 0..30 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                page += pieces[(seed >> 33) as usize % pieces.len()];
            }
            let _ = (parse_form(&page), find_link(&page, "fgtauth"), redact(&page, &["magic"]));
        }
    }

    #[test]
    fn reads_unusual_but_valid_forms() {
        // Fields without quotes, in another order, in capitals, with line breaks.
        let form = parse_form("<FORM\nACTION='/x?a=1&amp;b=2'><INPUT\tVALUE=p1 TYPE=PASSWORD NAME=pw><INPUT VALUE='' NAME=magic TYPE=HIDDEN></FORM>").unwrap();
        assert_eq!(
            (form.action.as_str(), form.password_field.as_str(), form.user_field.as_str()),
            ("/x?a=1&b=2", "pw", "username")
        );
        assert_eq!(form.hidden, [("magic".into(), String::new())]);
        // No form tag at all, and a field without a name.
        let form =
            parse_form("<input type=hidden name=magic value=1><input type=password><input type=password name=p>")
                .unwrap();
        assert_eq!((form.action.as_str(), form.password_field.as_str()), ("", "p"));
    }
}
