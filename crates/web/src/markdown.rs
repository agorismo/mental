//! Markdown das mensagens. Gera elementos diretamente (nunca HTML em texto).

use leptos::prelude::*;
use mental_protocol::{Id, Message};

use crate::store::{Modal, Store};

#[derive(Debug, PartialEq)]
pub enum Node {
    Text(String),
    Bold(Vec<Node>),
    Italic(Vec<Node>),
    Underline(Vec<Node>),
    Strike(Vec<Node>),
    Spoiler(Vec<Node>),
    Code(String),
    Link(String),
    User(Id),
    Role(Id),
    Channel(Id),
    Everyone(String),
    Emoji(String, Id),
}

#[derive(Debug, PartialEq)]
pub enum Block {
    Line(Vec<Node>),
    Code(String, String),
    Quote(Vec<Node>),
    Heading(u8, Vec<Node>),
    Item(Vec<Node>),
}

pub fn parse(src: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut rest = src;
    loop {
        match rest.find("```") {
            Some(start) if rest[start + 3..].contains("```") => {
                lines(&rest[..start], &mut out);
                let after = &rest[start + 3..];
                let end = after.find("```").unwrap_or(after.len());
                let body = &after[..end];
                let (lang, code) = match body.split_once('\n') {
                    Some((l, c)) if l.len() <= 16 && !l.contains(' ') => (l, c),
                    _ => ("", body),
                };
                out.push(Block::Code(lang.to_owned(), code.trim_end_matches('\n').to_owned()));
                rest = after[end + 3..].strip_prefix('\n').unwrap_or(&after[end + 3..]);
            }
            _ => {
                lines(rest, &mut out);
                return out;
            }
        }
    }
}

fn lines(src: &str, out: &mut Vec<Block>) {
    if src.is_empty() {
        return;
    }
    for line in src.strip_suffix('\n').unwrap_or(src).split('\n') {
        let block = if let Some(t) = line.strip_prefix("> ") {
            Block::Quote(inline(t, 0))
        } else if let Some(t) = line.strip_prefix("### ") {
            Block::Heading(3, inline(t, 0))
        } else if let Some(t) = line.strip_prefix("## ") {
            Block::Heading(2, inline(t, 0))
        } else if let Some(t) = line.strip_prefix("# ") {
            Block::Heading(1, inline(t, 0))
        } else if let Some(t) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Block::Item(inline(t, 0))
        } else {
            Block::Line(inline(line, 0))
        };
        out.push(block);
    }
}

type Wrap = fn(Vec<Node>) -> Node;

const PAIRS: [(&str, Wrap); 6] = [
    ("**", Node::Bold),
    ("__", Node::Underline),
    ("~~", Node::Strike),
    ("||", Node::Spoiler),
    ("*", Node::Italic),
    ("_", Node::Italic),
];

fn token(rest: &str) -> Option<(Node, usize)> {
    if let Some(tail) = rest.strip_prefix("<@") {
        let (role, tail, skip) = match tail.strip_prefix('&') {
            Some(t) => (true, t, 3),
            None => (false, tail, 2),
        };
        let end = tail.find('>')?;
        let id: Id = tail[..end].parse().ok()?;
        return Some((if role { Node::Role(id) } else { Node::User(id) }, skip + end + 1));
    }
    if let Some(tail) = rest.strip_prefix("<#") {
        let end = tail.find('>')?;
        return Some((Node::Channel(tail[..end].parse().ok()?), 2 + end + 1));
    }
    if let Some(tail) = rest.strip_prefix("<:") {
        let end = tail.find('>')?;
        let (name, id) = tail[..end].rsplit_once(':')?;
        return Some((Node::Emoji(name.to_owned(), id.parse().ok()?), 2 + end + 1));
    }
    for word in ["@everyone", "@here"] {
        if rest.starts_with(word) {
            return Some((Node::Everyone(word.to_owned()), word.len()));
        }
    }
    if rest.starts_with("http://") || rest.starts_with("https://") {
        let end = rest.find(|c: char| c.is_whitespace() || c == '<').unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches(|c: char| ".,;:!?)]}'\"".contains(c));
        if url.len() > 8 {
            return Some((Node::Link(url.to_owned()), url.len()));
        }
    }
    None
}

fn inline(s: &str, depth: u8) -> Vec<Node> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    let flush = |text: &mut String, out: &mut Vec<Node>| {
        if !text.is_empty() {
            out.push(Node::Text(std::mem::take(text)));
        }
    };
    while i < s.len() {
        let rest = &s[i..];
        // barra invertida escapa a marcação
        if let Some(tail) = rest.strip_prefix('\\')
            && let Some(c) = tail.chars().next()
            && c.is_ascii_punctuation()
        {
            text.push(c);
            i += 1 + c.len_utf8();
            continue;
        }
        if let Some(tail) = rest.strip_prefix('`')
            && let Some(end) = tail.find('`')
            && end > 0
        {
            flush(&mut text, &mut out);
            out.push(Node::Code(tail[..end].to_owned()));
            i += end + 2;
            continue;
        }
        if let Some((node, len)) = token(rest) {
            flush(&mut text, &mut out);
            out.push(node);
            i += len;
            continue;
        }
        let mut matched = false;
        if depth < 6 {
            for (delim, wrap) in PAIRS {
                let Some(tail) = rest.strip_prefix(delim) else { continue };
                // `_` dentro de palavra (nome_de_variavel) não formata
                let word_before = s[..i].chars().next_back().is_some_and(char::is_alphanumeric);
                if delim.starts_with('_') && word_before {
                    continue;
                }
                if tail.starts_with(char::is_whitespace) && delim.len() == 1 {
                    continue;
                }
                let Some(end) = tail.find(delim).filter(|e| *e > 0) else { continue };
                let after = tail[end + delim.len()..].chars().next();
                if delim == "_" && after.is_some_and(char::is_alphanumeric) {
                    continue;
                }
                flush(&mut text, &mut out);
                out.push(wrap(inline(&tail[..end], depth + 1)));
                i += end + 2 * delim.len();
                matched = true;
                break;
            }
        }
        if !matched && let Some(c) = rest.chars().next() {
            text.push(c);
            i += c.len_utf8();
        }
    }
    flush(&mut text, &mut out);
    out
}

/// Texto sem marcação, para notificações e prévias.
pub fn plain(store: Store, m: &Message) -> String {
    let mut s = m.content.clone();
    for &u in &m.mentions {
        s = s.replace(&format!("<@{u}>"), &format!("@{}", store.name_in(m.guild_id, u)));
    }
    s.chars().take(200).collect()
}

fn nodes(store: Store, guild: Option<Id>, list: Vec<Node>) -> Vec<AnyView> {
    list.into_iter().map(|n| node(store, guild, n)).collect()
}

fn node(store: Store, guild: Option<Id>, n: Node) -> AnyView {
    let inner = move |v: Vec<Node>| nodes(store, guild, v);
    match n {
        Node::Text(t) => t.into_any(),
        Node::Bold(v) => view! { <strong>{inner(v)}</strong> }.into_any(),
        Node::Italic(v) => view! { <em>{inner(v)}</em> }.into_any(),
        Node::Underline(v) => view! { <u>{inner(v)}</u> }.into_any(),
        Node::Strike(v) => view! { <s>{inner(v)}</s> }.into_any(),
        Node::Spoiler(v) => {
            let open = RwSignal::new(false);
            view! {
                <span class="spoiler" class:open=open on:click=move |_| open.set(true)>{inner(v)}</span>
            }
            .into_any()
        }
        Node::Code(t) => view! { <code>{t}</code> }.into_any(),
        Node::Link(url) => view! {
            <a href=url.clone() target="_blank" rel="noopener noreferrer nofollow">{url.clone()}</a>
        }
        .into_any(),
        Node::User(id) => view! {
            <span class="mention" on:click=move |_| store.modal.set(Some(Modal::Profile(id)))>
                {move || format!("@{}", store.name_in(guild, id))}
            </span>
        }
        .into_any(),
        Node::Role(id) => {
            let role = move || guild.and_then(|g| store.guild(g)).and_then(|g| g.roles.into_iter().find(|r| r.id == id));
            view! {
                <span class="mention" style:color=move || role().map(|r| r.color).unwrap_or_default()>
                    {move || format!("@{}", role().map(|r| r.name).unwrap_or_else(|| "cargo".into()))}
                </span>
            }
            .into_any()
        }
        Node::Everyone(w) => view! { <span class="mention">{w}</span> }.into_any(),
        Node::Channel(id) => view! {
            <span class="mention" on:click=move |_| store.go_channel(id)>
                {move || format!("#{}", store.channel(id).map(|c| c.name).unwrap_or_else(|| "canal-privado".into()))}
            </span>
        }
        .into_any(),
        Node::Emoji(name, id) => {
            let url = move || {
                store.guilds.with(|g| {
                    g.iter().flat_map(|g| &g.emojis).find(|e| e.id == id).map(|e| crate::api::file(&e.url))
                })
            };
            let label = format!(":{name}:");
            view! {
                {move || match url() {
                    Some(u) => view! { <img class="emoji" src=u alt=label.clone() title=label.clone()/> }.into_any(),
                    None => label.clone().into_any(),
                }}
            }
            .into_any()
        }
    }
}

/// Uma mensagem só de emojis aparece maior.
fn only_emoji(src: &str) -> bool {
    let mut count = 0;
    for word in src.split_whitespace() {
        let custom = word.starts_with("<:") && word.ends_with('>');
        if !custom && !word.chars().all(|c| (c as u32) >= 0x2000) {
            return false;
        }
        count += 1;
    }
    (1..=8).contains(&count)
}

pub fn render(store: Store, guild: Option<Id>, src: &str) -> AnyView {
    let jumbo = only_emoji(src);
    let blocks: Vec<AnyView> = parse(src)
        .into_iter()
        .map(|b| match b {
            Block::Line(v) if v.is_empty() => view! { <div class="blank"></div> }.into_any(),
            Block::Line(v) => view! { <div>{nodes(store, guild, v)}</div> }.into_any(),
            Block::Quote(v) => view! { <blockquote>{nodes(store, guild, v)}</blockquote> }.into_any(),
            Block::Heading(1, v) => view! { <h2>{nodes(store, guild, v)}</h2> }.into_any(),
            Block::Heading(2, v) => view! { <h3>{nodes(store, guild, v)}</h3> }.into_any(),
            Block::Heading(_, v) => view! { <h4>{nodes(store, guild, v)}</h4> }.into_any(),
            Block::Item(v) => view! { <div class="li">{nodes(store, guild, v)}</div> }.into_any(),
            Block::Code(lang, code) => {
                let copy = code.clone();
                view! {
                    <div class="codeblock">
                        <div class="codehead">
                            <span>{lang}</span>
                            <button class="link" on:click=move |_| crate::platform::copy(&copy)>"copiar"</button>
                        </div>
                        <pre><code>{code}</code></pre>
                    </div>
                }
                .into_any()
            }
        })
        .collect();
    view! { <div class="md" class:jumbo=jumbo>{blocks}</div> }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Node {
        Node::Text(s.into())
    }

    #[test]
    fn inline_formats() {
        assert_eq!(
            inline("a **b _c_** ~~d~~", 0),
            vec![
                text("a "),
                Node::Bold(vec![text("b "), Node::Italic(vec![text("c")])]),
                text(" "),
                Node::Strike(vec![text("d")]),
            ]
        );
    }

    #[test]
    fn snake_case_and_escapes_are_literal() {
        assert_eq!(inline("nome_de_var", 0), vec![text("nome_de_var")]);
        assert_eq!(inline(r"\*nao\*", 0), vec![text("*nao*")]);
        assert_eq!(inline("2 * 3 * 4", 0), vec![text("2 * 3 * 4")]);
    }

    #[test]
    fn code_is_not_formatted() {
        assert_eq!(inline("`**x**`", 0), vec![Node::Code("**x**".into())]);
        assert_eq!(parse("```rs\nlet a = 1;\n```"), vec![Block::Code("rs".into(), "let a = 1;".into())]);
    }

    #[test]
    fn mentions_links_and_emoji() {
        assert_eq!(
            inline("<@5> <@&6> <:ola:7> https://a.io/x.", 0),
            vec![
                Node::User(5),
                text(" "),
                Node::Role(6),
                text(" "),
                Node::Emoji("ola".into(), 7),
                text(" "),
                Node::Link("https://a.io/x".into()),
                text("."),
            ]
        );
    }

    #[test]
    fn html_stays_text() {
        assert_eq!(inline("<img src=x onerror=alert(1)>", 0), vec![text("<img src=x onerror=alert(1)>")]);
        assert_eq!(inline("javascript:alert(1)", 0), vec![text("javascript:alert(1)")]);
    }

    #[test]
    fn jumbo_detection() {
        assert!(only_emoji("😀 🎉"));
        assert!(!only_emoji("oi 😀"));
    }
}
