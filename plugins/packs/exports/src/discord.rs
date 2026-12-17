//! Discord data packages. A package is a ZIP archive with the names of the
//! channels in `messages/index.json`, and one folder `messages/c<ID>` for
//! each channel with the messages of the owner of the package in
//! `messages.json`.

use weavon_ast::json::{JsonKind, JsonValue};
use weavon_ast::{Attr, Inline, Meta, Target};
use weavon_plugin_kit::doc::{DocumentWriter, words};
use weavon_plugin_kit::zip::Archive;
use weavon_plugin_sdk::{Failure, Output};

use crate::chat::{Chat, Edge, Message, Names, Style, Syntax, utc};
use crate::with_json;

pub(crate) const INDEX: &str = "messages/index.json";

const USER: &str = "account/user.json";

const SYNTAX: Syntax = Syntax {
    styles: &[
        ("**", Style::Strong, Edge::Any),
        ("__", Style::Underline, Edge::Any),
        ("~~", Style::Strike, Edge::Any),
        ("||", Style::Spoiler, Edge::Any),
        ("*", Style::Emph, Edge::Any),
        ("_", Style::Emph, Edge::Word),
    ],
    html_escaped: false,
    quote: ">",
    quote_rest: Some(">>>"),
    token,
};

const _: () = SYNTAX.check();

fn token(text: &str, _: &Names) -> Option<Vec<Inline>> {
    let digits = |id: &str| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    if let Some(id) = text.strip_prefix("@&").filter(|id| digits(id)) {
        return Some(words(&format!("@role-{id}")));
    }
    if let Some(id) = text
        .strip_prefix("@!")
        .or_else(|| text.strip_prefix('@'))
        .filter(|id| digits(id))
    {
        return Some(words(&format!("@{id}")));
    }
    if let Some(id) = text.strip_prefix('#').filter(|id| digits(id)) {
        return Some(words(&format!("#{id}")));
    }
    if let Some(time) = text.strip_prefix("t:") {
        let seconds = time.split(':').next()?.parse::<i64>().ok()?;
        let (day, time) = utc(seconds)?;
        return Some(words(&format!("{day} {time} UTC")));
    }
    let emoji = text.strip_prefix("a:").unwrap_or(text);
    if let Some((name, id)) = emoji
        .strip_prefix(':')
        .and_then(|rest| rest.split_once(':'))
        && digits(id)
    {
        return Some(words(&format!(":{name}:")));
    }
    if text.starts_with("https://") || text.starts_with("http://") {
        let link = Inline::link(Attr::default(), words(text), Target::new(text, ""));
        return Some(vec![link]);
    }
    None
}

fn text<'t>(value: Option<JsonValue<'t>>) -> String {
    match value.map(|value| value.kind()) {
        Some(JsonKind::String(text) | JsonKind::Number(text)) => text.to_owned(),
        _ => String::new(),
    }
}

fn owner(archive: &mut Archive<'_>) -> Result<String, Failure> {
    let Some(index) = archive.find(USER) else {
        return Ok(String::new());
    };
    with_json(archive, index, |root| {
        let global = text(root.lookup("global_name"));
        Ok(if global.is_empty() {
            text(root.lookup("username"))
        } else {
            global
        })
    })
}

fn file_name(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn write_channel(
    chat: &mut Chat<'_, '_>,
    author: &str,
    root: JsonValue<'_>,
) -> Result<(), Failure> {
    let mut messages: Vec<(String, JsonValue<'_>)> = root
        .items()
        .map(|message| (text(message.lookup("Timestamp")), message))
        .collect();
    messages.sort_by(|a, b| a.0.cmp(&b.0));
    for (timestamp, message) in messages {
        let (Some(day), Some(time)) = (timestamp.get(..10), timestamp.get(11..16)) else {
            continue;
        };
        let attachments = text(message.lookup("Attachments"));
        let files = attachments
            .split_whitespace()
            .map(|url| (file_name(url), url))
            .collect();
        let contents = text(message.lookup("Contents"));
        let message = Message {
            day,
            time,
            author,
            text: &contents,
            files,
            reply: false,
        };
        chat.message(&message, &Names::new())?;
    }
    Ok(())
}

pub(crate) fn write(archive: &mut Archive<'_>, output: &mut Output) -> Result<(), Failure> {
    let author = owner(archive)?;
    let index = archive.find(INDEX).ok_or(Failure::UnknownFormat)?;
    let channels: Vec<(String, String)> = with_json(archive, index, |root| {
        Ok(root
            .entries()
            .map(|(id, name)| (id.to_owned(), text(Some(name))))
            .collect())
    })?;
    let mut doc = DocumentWriter::start(output, &Meta::default())?;
    let mut chat = Chat::new(&mut doc, &SYNTAX);
    for (id, name) in channels {
        let Some(messages) = archive.find(&format!("messages/c{id}/messages.json")) else {
            continue;
        };
        let name = if name.is_empty() { id.clone() } else { name };
        chat.conversation(&format!("channel-{id}"), &name, "")?;
        with_json(archive, messages, |root| {
            write_channel(&mut chat, &author, root)
        })?;
    }
    doc.finish()
}
