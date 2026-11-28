//! HTML → Markdown for content from older panels (FluxCP's CKEditor news and pages). Not a general HTML parser: it
//! knows the tags such editors write, keeps their text and drops the rest (scripts, styles, forms, unknown tags keep
//! only their text). The result goes through `news::render` like anything typed in, so a mistake here can make the
//! text look wrong but cannot inject HTML.

#[derive(Debug)]
enum Node {
    Text(String),
    El {
        name: String,
        attrs: Vec<(String, String)>,
        kids: Vec<Node>,
    },
}

impl Node {
    fn attr(&self, key: &str) -> Option<&str> {
        match self {
            Node::El { attrs, .. } => attrs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str()),
            Node::Text(_) => None,
        }
    }
}

const VOID: &[&str] = &[
    "br", "hr", "img", "input", "meta", "link", "wbr", "col", "area", "base", "source", "embed",
    "param",
];
const RAW: &[&str] = &["script", "style", "textarea", "title"];
/// Opening one of these closes an open `<p>` (HTML's implied end tags, as editors rely on them).
const CLOSES_P: &[&str] = &[
    "p",
    "div",
    "ul",
    "ol",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "blockquote",
    "hr",
    "section",
];

struct Open {
    name: String,
    attrs: Vec<(String, String)>,
    kids: Vec<Node>,
}

fn parse(html: &str) -> Vec<Node> {
    let mut stack = vec![Open {
        name: String::new(),
        attrs: Vec::new(),
        kids: Vec::new(),
    }];
    let close_top = |stack: &mut Vec<Open>| {
        let o = stack.pop().expect("not the root");
        stack.last_mut().expect("root").kids.push(Node::El {
            name: o.name,
            attrs: o.attrs,
            kids: o.kids,
        });
    };
    let mut i = 0;
    let lower = html.to_ascii_lowercase();
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i += rest.find('>').map_or(rest.len(), |e| e + 1);
            continue;
        }
        let tag_start = rest.starts_with('<')
            && rest[1..]
                .trim_start_matches('/')
                .starts_with(|c: char| c.is_ascii_alphabetic());
        if !tag_start {
            let end = rest[1..].find('<').map_or(rest.len(), |e| e + 1);
            stack
                .last_mut()
                .expect("root")
                .kids
                .push(Node::Text(decode(&rest[..end])));
            i += end;
            continue;
        }
        let (tag, len) = read_tag(rest);
        i += len;
        let Some(tag) = tag else { continue };
        if tag.end {
            if let Some(pos) = stack.iter().rposition(|o| o.name == tag.name)
                && pos > 0
            {
                while stack.len() > pos {
                    close_top(&mut stack);
                }
            }
            continue;
        }
        if RAW.contains(&tag.name.as_str()) {
            // Skip to the end tag; the content is not shown.
            let close = format!("</{}", tag.name);
            i = lower[i..]
                .find(&close)
                .map_or(html.len(), |e| i + e + close.len());
            i += html[i..].find('>').map_or(html.len() - i, |e| e + 1);
            continue;
        }
        let top = stack.last().map(|o| o.name.as_str()).unwrap_or("");
        if (CLOSES_P.contains(&tag.name.as_str()) && top == "p")
            || (tag.name == "li" && top == "li")
            || ((tag.name == "td" || tag.name == "th") && (top == "td" || top == "th"))
        {
            close_top(&mut stack);
        }
        if tag.name == "tr"
            && let Some(pos) = stack.iter().rposition(|o| o.name == "tr")
            && stack[pos..]
                .iter()
                .all(|o| ["tr", "td", "th"].contains(&o.name.as_str()))
        {
            while stack.len() > pos {
                close_top(&mut stack);
            }
        }
        if VOID.contains(&tag.name.as_str()) || tag.self_closing {
            stack.last_mut().expect("root").kids.push(Node::El {
                name: tag.name,
                attrs: tag.attrs,
                kids: Vec::new(),
            });
        } else {
            stack.push(Open {
                name: tag.name,
                attrs: tag.attrs,
                kids: Vec::new(),
            });
        }
    }
    while stack.len() > 1 {
        close_top(&mut stack);
    }
    stack.pop().map(|o| o.kids).unwrap_or_default()
}

struct Tag {
    name: String,
    end: bool,
    self_closing: bool,
    attrs: Vec<(String, String)>,
}

/// Reads `<…>` at the start of `s`: the tag (if it is one) and its length.
fn read_tag(s: &str) -> (Option<Tag>, usize) {
    let b = s.as_bytes();
    let mut i = 1;
    let end = b.get(i) == Some(&b'/');
    if end {
        i += 1;
    }
    let start = i;
    while i < b.len() && b[i].is_ascii_alphanumeric() {
        i += 1;
    }
    let name = s[start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        match b.get(i) {
            None => return (None, s.len()),
            Some(b'>') => {
                i += 1;
                break;
            }
            Some(b'/') => {
                self_closing = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        let k0 = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let key = s[k0..i].to_ascii_lowercase();
        if i == k0 {
            i += 1;
            continue;
        }
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if b.get(i) == Some(&b'=') {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            match b.get(i) {
                Some(&q @ (b'"' | b'\'')) => {
                    let v0 = i + 1;
                    let v1 = s[v0..].find(q as char).map_or(s.len(), |e| v0 + e);
                    value = decode(&s[v0..v1]);
                    i = (v1 + 1).min(s.len());
                }
                _ => {
                    let v0 = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                        i += 1;
                    }
                    value = decode(&s[v0..i]);
                }
            }
        }
        attrs.push((key, value));
    }
    (
        Some(Tag {
            name,
            end,
            self_closing,
            attrs,
        }),
        i,
    )
}

/// HTML character references; unknown names stay as written.
fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let semi = rest[1..].find(';').map(|e| e + 1).filter(|e| *e <= 10);
        let ch = semi.and_then(|e| {
            let name = &rest[1..e];
            if let Some(num) = name.strip_prefix('#') {
                let n = match num.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok(),
                    None => num.parse().ok(),
                };
                n.and_then(char::from_u32)
                    .filter(|c| *c != '\0')
                    .map(|c| (c, e))
            } else {
                named(name).map(|c| (c, e))
            }
        });
        match ch {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named(n: &str) -> Option<char> {
    Some(match n {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bdquo" => '„',
        "euro" => '€',
        "middot" => '·',
        "bull" => '•',
        "deg" => '°',
        "times" => '×',
        "auml" => 'ä',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "Auml" => 'Ä',
        "Ouml" => 'Ö',
        "Uuml" => 'Ü',
        "szlig" => 'ß',
        "eacute" => 'é',
        "egrave" => 'è',
        "aacute" => 'á',
        "agrave" => 'à',
        "oacute" => 'ó',
        "iacute" => 'í',
        "uacute" => 'ú',
        "ntilde" => 'ñ',
        "ccedil" => 'ç',
        "atilde" => 'ã',
        "otilde" => 'õ',
        "ecirc" => 'ê',
        "acirc" => 'â',
        "ocirc" => 'ô',
        _ => return None,
    })
}

/// Links and images only to http(s), mailto and relative paths (the renderer would blank others anyway).
fn safe_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    match u.find(':') {
        None => !u.is_empty(),
        Some(i) if u[..i].contains(['/', '?', '#']) => true,
        Some(i) => matches!(&u[..i], "http" | "https" | "mailto"),
    }
}

fn dest(url: &str) -> String {
    let url = url.trim();
    if url.contains([' ', '(', ')', '<', '>']) {
        format!("<{}>", url.replace('<', "%3C").replace('>', "%3E"))
    } else {
        url.to_string()
    }
}

#[derive(Clone, Copy, Default)]
struct Cx {
    pre: bool,
    /// Inside a heading or table cell: everything stays on one line.
    one_line: bool,
    table_cell: bool,
    /// Inside bold, a link …: not the start of a line even if the buffer is empty.
    inline: bool,
}

fn at_line_start(out: &str) -> bool {
    out.is_empty() || out.ends_with('\n')
}

fn push_text(out: &mut String, text: &str, cx: Cx) {
    if cx.pre {
        out.push_str(text);
        return;
    }
    // A fresh buffer keeps its leading space: `a<b> x</b>` must not glue `a` and `x`.
    let mut prev_space = out.ends_with([' ', '\n']);
    for c in text.chars() {
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        let line = &out[out.rfind('\n').map_or(0, |p| p + 1)..];
        let block_start = !(cx.inline || cx.one_line);
        let starts_block =
            block_start && line.is_empty() && matches!(c, '-' | '+' | '=' | '#' | '>');
        // `1. x` / `1) x` at the start of a line would make a list.
        let list_number = block_start
            && matches!(c, '.' | ')')
            && !line.is_empty()
            && line.bytes().all(|d| d.is_ascii_digit());
        if starts_block
            || list_number
            || matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '~' | '&')
            || (c == '|' && cx.table_cell)
        {
            out.push('\\');
        }
        out.push(c);
        prev_space = false;
    }
}

/// Ends the current block: one blank line, no trailing spaces.
fn blank(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() || out.ends_with("\n\n") {
        return;
    }
    out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
}

fn render_all(nodes: &[Node], cx: Cx, out: &mut String) {
    for n in nodes {
        render(n, cx, out);
    }
}

fn inner(nodes: &[Node], cx: Cx) -> String {
    let mut s = String::new();
    render_all(nodes, cx, &mut s);
    s
}

/// `**text**`: markers hug the text, surrounding spaces stay outside (`** x**` is not bold).
fn wrap(out: &mut String, marker: &str, text: &str) {
    let t = text.trim();
    if t.is_empty() {
        out.push_str(text);
        return;
    }
    if text.starts_with(' ') && !out.ends_with([' ', '\n']) {
        out.push(' ');
    }
    out.push_str(marker);
    out.push_str(t);
    out.push_str(marker);
    if text.ends_with(' ') {
        out.push(' ');
    }
}

fn render(n: &Node, cx: Cx, out: &mut String) {
    let (name, kids) = match n {
        Node::Text(t) => return push_text(out, t, cx),
        Node::El { name, kids, .. } => (name.as_str(), kids),
    };
    match name {
        "br" => {
            if cx.one_line {
                out.push(' ');
            } else if !at_line_start(out) {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str("\\\n");
            }
        }
        "p" | "div" | "section" | "article" | "center" | "header" | "footer" | "main"
        | "figure" | "address" | "dl" | "dd" | "dt" | "nav" | "aside" => {
            if cx.one_line {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                render_all(kids, cx, out);
            } else {
                blank(out);
                render_all(kids, cx, out);
                blank(out);
            }
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let text = inner(
                kids,
                Cx {
                    one_line: true,
                    ..cx
                },
            );
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            if cx.one_line {
                wrap(out, "**", text);
                return;
            }
            blank(out);
            let level = name[1..].parse::<usize>().unwrap_or(2);
            out.push_str(&"#".repeat(level));
            out.push(' ');
            out.push_str(text);
            blank(out);
        }
        "strong" | "b" => wrap(out, "**", &inner(kids, Cx { inline: true, ..cx })),
        "em" | "i" | "cite" | "dfn" => wrap(out, "*", &inner(kids, Cx { inline: true, ..cx })),
        "s" | "strike" | "del" => wrap(out, "~~", &inner(kids, Cx { inline: true, ..cx })),
        "code" | "kbd" | "tt" | "samp" if !cx.pre => {
            let text: String = text_of(kids)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !text.is_empty() {
                let fence = if text.contains('`') { "`` " } else { "`" };
                out.push_str(fence);
                out.push_str(&text);
                out.push_str(&fence.chars().rev().collect::<String>());
            }
        }
        "a" => {
            let text = inner(kids, Cx { inline: true, ..cx });
            match n.attr("href").filter(|h| safe_url(h)) {
                Some(href) if !text.trim().is_empty() => {
                    if text.starts_with(' ') && !out.ends_with([' ', '\n']) {
                        out.push(' ');
                    }
                    out.push('[');
                    out.push_str(text.trim());
                    out.push_str("](");
                    out.push_str(&dest(href));
                    out.push(')');
                    if text.ends_with(' ') {
                        out.push(' ');
                    }
                }
                _ => out.push_str(&text),
            }
        }
        "img" => {
            if let Some(src) = n.attr("src").filter(|s| safe_url(s)) {
                let mut alt = String::new();
                push_text(&mut alt, n.attr("alt").unwrap_or(""), Cx::default());
                out.push_str("![");
                out.push_str(alt.trim());
                out.push_str("](");
                out.push_str(&dest(src));
                out.push(')');
            }
        }
        "ul" | "ol" => {
            if cx.one_line {
                return render_all(kids, cx, out);
            }
            blank(out);
            let mut number = n
                .attr("start")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1);
            for li in kids {
                let li_kids = match li {
                    Node::El { name, kids, .. } if name == "li" => kids.as_slice(),
                    Node::Text(t) if t.trim().is_empty() => continue,
                    other => std::slice::from_ref(other),
                };
                let marker = if name == "ol" {
                    let m = format!("{number}. ");
                    number += 1;
                    m
                } else {
                    "- ".to_string()
                };
                let body = inner(li_kids, cx);
                let body = tidy(&body);
                let pad = " ".repeat(marker.len());
                out.push_str(&marker);
                for (k, line) in body.lines().enumerate() {
                    if k > 0 {
                        out.push('\n');
                        if !line.is_empty() {
                            out.push_str(&pad);
                        }
                    }
                    out.push_str(line);
                }
                out.push('\n');
            }
            blank(out);
        }
        "li" => {
            // A stray `<li>` outside a list.
            blank(out);
            out.push_str("- ");
            render_all(kids, cx, out);
            blank(out);
        }
        "blockquote" => {
            if cx.one_line {
                return render_all(kids, cx, out);
            }
            let body = tidy(&inner(kids, cx));
            if body.is_empty() {
                return;
            }
            blank(out);
            for (k, line) in body.lines().enumerate() {
                if k > 0 {
                    out.push('\n');
                }
                out.push('>');
                if !line.is_empty() {
                    out.push(' ');
                    out.push_str(line);
                }
            }
            blank(out);
        }
        "pre" => {
            let text = text_of(kids);
            let text = text.trim_matches('\n');
            if text.trim().is_empty() {
                return;
            }
            blank(out);
            let fence = if text.contains("```") { "~~~~" } else { "```" };
            out.push_str(fence);
            out.push('\n');
            out.push_str(text);
            out.push('\n');
            out.push_str(fence);
            blank(out);
        }
        "hr" => {
            if !cx.one_line {
                blank(out);
                out.push_str("---");
                blank(out);
            }
        }
        "table" => table(kids, cx, out),
        "head" | "iframe" | "object" | "form" | "button" | "input" | "select" | "option"
        | "noscript" | "svg" | "canvas" | "video" | "audio" | "map" => {}
        _ => render_all(kids, cx, out),
    }
}

fn text_of(nodes: &[Node]) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            Node::Text(t) => s.push_str(t),
            Node::El { name, .. } if name == "br" => s.push('\n'),
            Node::El { kids, .. } => s.push_str(&text_of(kids)),
        }
    }
    s
}

fn rows<'a>(nodes: &'a [Node], into: &mut Vec<&'a [Node]>) {
    for n in nodes {
        if let Node::El { name, kids, .. } = n {
            match name.as_str() {
                "tr" => into.push(kids),
                "thead" | "tbody" | "tfoot" => rows(kids, into),
                _ => {}
            }
        }
    }
}

/// A GitHub table; the first row is the header. Cells keep their inline formatting on one line.
fn table(kids: &[Node], cx: Cx, out: &mut String) {
    let mut trs = Vec::new();
    rows(kids, &mut trs);
    let cell_cx = Cx {
        one_line: true,
        table_cell: true,
        ..cx
    };
    let grid: Vec<Vec<String>> = trs
        .iter()
        .map(|tr| {
            tr.iter()
                .filter_map(|c| match c {
                    Node::El { name, kids, .. } if name == "td" || name == "th" => {
                        Some(inner(kids, cell_cx).trim().to_string())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .filter(|r| !r.is_empty())
        .collect();
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return;
    }
    if cx.one_line {
        for row in &grid {
            out.push_str(&row.join(" · "));
            out.push(' ');
        }
        return;
    }
    blank(out);
    for (k, row) in grid.iter().enumerate() {
        out.push('|');
        for c in 0..width {
            out.push(' ');
            out.push_str(row.get(c).map_or("", String::as_str));
            out.push_str(" |");
        }
        out.push('\n');
        if k == 0 {
            out.push('|');
            out.push_str(&" --- |".repeat(width));
            out.push('\n');
        }
    }
    blank(out);
}

/// Trailing spaces off, no hard break before a blank line, at most one blank line in a row.
fn tidy(s: &str) -> String {
    let mut lines: Vec<String> = s.lines().map(|l| l.trim_end().to_string()).collect();
    for k in 0..lines.len() {
        let next_blank = lines.get(k + 1).is_none_or(|l| l.is_empty());
        if next_blank && lines[k].ends_with('\\') && !lines[k].ends_with("\\\\") {
            lines[k].pop();
            let t = lines[k].trim_end().len();
            lines[k].truncate(t);
        }
    }
    let mut out = String::with_capacity(s.len());
    let mut blank_run = 0;
    for l in lines {
        if l.is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        out.push_str(&l);
        out.push('\n');
    }
    out.trim().to_string()
}

/// Markdown for this HTML.
pub fn to_markdown(html: &str) -> String {
    let mut out = String::new();
    render_all(&parse(html), Cx::default(), &mut out);
    tidy(&out)
}

#[cfg(test)]
mod tests {
    use super::to_markdown as md;

    #[test]
    fn ckeditor_news() {
        let html = "<p>Hallo <strong>Midgard</strong>&nbsp;&amp; <em>Freunde</em>!</p>\r\n<p>&nbsp;</p>\r\n\
                    <ul>\r\n\t<li>Eins</li>\r\n\t<li>Zwei <a href=\"https://forum.example/t?id=1\">Forum</a></li>\r\n</ul>\
                    <p>Zeile 1<br />\r\nZeile 2<br /></p>";
        assert_eq!(
            md(html),
            "Hallo **Midgard** \\& *Freunde*!\n\n- Eins\n- Zwei [Forum](https://forum.example/t?id=1)\n\nZeile 1\\\nZeile 2"
        );
    }

    #[test]
    fn headings_nested_lists_quotes_and_code() {
        let html = "<h2>Patch <b>1.2</b></h2><ol><li>Neu<ul><li>Karte</li><li>Item</li></ul></li><li>Fix</li></ol>\
                    <blockquote><p>Zitat</p><p>zwei</p></blockquote><pre>@go 0\n  x</pre><p>mit <code>@warp</code></p><hr>";
        assert_eq!(
            md(html),
            "## Patch **1.2**\n\n1. Neu\n\n   - Karte\n   - Item\n2. Fix\n\n> Zitat\n>\n> zwei\n\n```\n@go 0\n  x\n```\n\nmit `@warp`\n\n---"
        );
    }

    #[test]
    fn text_that_looks_like_markdown_stays_text() {
        assert_eq!(
            md("<p>*nicht fett* _x_ [a](b) # 1</p><p>- kein Punkt</p><p>1. keine Zahl</p>"),
            "\\*nicht fett\\* \\_x\\_ \\[a\\](b) # 1\n\n\\- kein Punkt\n\n1\\. keine Zahl"
        );
    }

    #[test]
    fn scripts_styles_and_unsafe_links_are_dropped() {
        let html = "<script>alert(1)</script><style>p{}</style><p onclick=\"x()\">Hi <a href=\"javascript:alert(1)\">da</a>\
                    <img src=\"data:image/png;base64,AAA\" alt=\"x\"><img src=\"/img/logo.png\" alt=\"Logo [neu]\"></p>\
                    <iframe src=\"https://evil\"></iframe><!-- comment -->";
        let out = md(html);
        assert_eq!(out, "Hi da![Logo \\[neu\\]](/img/logo.png)");
        let rendered = crate::api::news::render(&out);
        assert!(!rendered.contains("<script") && !rendered.contains("javascript:"));
    }

    #[test]
    fn tables_entities_and_unclosed_tags() {
        let html = "<table><tbody><tr><td><b>Rate</b></td><td>Wert</td></tr><tr><td>EXP</td><td>10x | 5x</td></tr>\
                    </tbody></table><p>a<p>b &euro;&#8364;&#x20AC; &unknown; &lt;b&gt;</p>";
        assert_eq!(
            md(html),
            "| **Rate** | Wert |\n| --- | --- |\n| EXP | 10x \\| 5x |\n\na\n\nb €€€ \\&unknown; \\<b>"
        );
    }

    #[test]
    fn spaces_stay_outside_emphasis_and_links() {
        assert_eq!(
            md("Ein<strong> fettes </strong>Wort und<a href=\"/x\"> Link </a>."),
            "Ein **fettes** Wort und [Link](/x) ."
        );
        assert_eq!(md("<a href=\"/a b\">x</a>"), "[x](</a b>)");
    }
}
