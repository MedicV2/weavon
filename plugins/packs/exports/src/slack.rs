use std::collections::BTreeMap;

use weavon_ast::json::JsonValue;
use weavon_ast::{Attr, Inline, Meta, Target};
use weavon_plugin_kit::doc::{DocumentWriter, words};
use weavon_plugin_kit::zip::Archive;
use weavon_plugin_sdk::{Failure, Output};

use crate::chat::{Chat, Edge, Message, Names, Style, Syntax, decode, utc};
use crate::with_json;

/// The lists of the public channels, the private channels, the group
/// messages, and the direct messages of an export.
const LISTS: [&str; 4] = ["channels.json", "groups.json", "mpims.json", "dms.json"];

const USERS: &str = "users.json";

const SYNTAX: Syntax = Syntax {
    styles: &[
        ("*", Style::Strong, Edge::Word),
        ("_", Style::Emph, Edge::Word),
        ("~", Style::Strike, Edge::Word),
    ],
    html_escaped: true,
    quote: "&gt;",
    quote_rest: None,
    token,
};

const _: () = SYNTAX.check();

pub(crate) fn is_export(archive: &Archive<'_>) -> bool {
    LISTS
        .iter()
        .chain([&USERS])
        .any(|name| archive.find(name).is_some())
}

fn str_at<'t>(value: JsonValue<'t>, path: &[&str]) -> &'t str {
    path.iter()
        .try_fold(value, |value, key| value.lookup(key))
        .and_then(|value| value.as_str())
        .unwrap_or_default()
}

fn token(text: &str, names: &Names) -> Option<Vec<Inline>> {
    let (target, label) = text.split_once('|').unwrap_or((text, ""));
    let label = decode(label);
    let named = |id: &str| {
        if label.is_empty() {
            names.get(id).cloned().unwrap_or_else(|| id.to_owned())
        } else {
            label.to_string()
        }
    };
    let shown = match target.as_bytes().first() {
        Some(b'@') => format!("@{}", named(&target[1..])),
        Some(b'#') => format!("#{}", named(&target[1..])),
        Some(b'!') if label.is_empty() => format!("@{}", &target[1..]),
        Some(b'!') => label.into_owned(),
        _ => {
            let url = decode(target);
            let text = if label.is_empty() { &url } else { &label };
            let link = Inline::link(Attr::default(), words(text), Target::new(&*url, ""));
            return Some(vec![link]);
        }
    };
    Some(words(&shown))
}

struct Conversation {
    id: String,
    folder: String,
    name: String,
    about: String,
}

fn conversations(
    archive: &mut Archive<'_>,
    list: &str,
    names: &Names,
) -> Result<Vec<Conversation>, Failure> {
    let Some(index) = archive.find(list) else {
        return Ok(Vec::new());
    };
    with_json(archive, index, |root| {
        let found = root.items().map(|item| {
            let id = str_at(item, &["id"]).to_owned();
            let name = str_at(item, &["name"]);
            let (folder, name) = if list == "dms.json" {
                let members: Vec<String> = item
                    .lookup("members")
                    .map(|members| {
                        members
                            .items()
                            .filter_map(|m| m.as_str())
                            .map(|m| names.get(m).cloned().unwrap_or_else(|| m.to_owned()))
                            .collect()
                    })
                    .unwrap_or_default();
                (id.clone(), members.join(", "))
            } else if list == "channels.json" {
                (name.to_owned(), format!("#{name}"))
            } else {
                (name.to_owned(), name.to_owned())
            };
            let about = [
                str_at(item, &["topic", "value"]),
                str_at(item, &["purpose", "value"]),
            ]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or_default()
            .to_owned();
            Conversation {
                id,
                folder,
                name,
                about,
            }
        });
        Ok(found.collect())
    })
}

fn users(archive: &mut Archive<'_>) -> Result<Names, Failure> {
    let Some(index) = archive.find(USERS) else {
        return Ok(Names::new());
    };
    with_json(archive, index, |root| {
        let names = root.items().map(|user| {
            let shown = [
                str_at(user, &["profile", "display_name"]),
                str_at(user, &["profile", "real_name"]),
                str_at(user, &["real_name"]),
                str_at(user, &["name"]),
            ];
            let name = shown
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or_default();
            (str_at(user, &["id"]).to_owned(), name.to_owned())
        });
        Ok(names.collect())
    })
}

fn days(archive: &Archive<'_>) -> BTreeMap<String, Vec<(String, usize)>> {
    let mut folders: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for (index, entry) in archive.entries().iter().enumerate() {
        let Some((folder, file)) = entry.name.rsplit_once('/') else {
            continue;
        };
        let Some(day) = file.strip_suffix(".json") else {
            continue;
        };
        let is_day = day.len() == 10
            && day.bytes().enumerate().all(|(at, byte)| {
                if at == 4 || at == 7 {
                    byte == b'-'
                } else {
                    byte.is_ascii_digit()
                }
            });
        if is_day {
            folders
                .entry(folder.to_owned())
                .or_default()
                .push((day.to_owned(), index));
        }
    }
    for files in folders.values_mut() {
        files.sort();
    }
    folders
}

fn write_day(chat: &mut Chat<'_, '_>, names: &Names, root: JsonValue<'_>) -> Result<(), Failure> {
    for item in root.items() {
        let kind = str_at(item, &["type"]);
        if !kind.is_empty() && kind != "message" {
            continue;
        }
        let ts = str_at(item, &["ts"]);
        let seconds = ts
            .split('.')
            .next()
            .and_then(|whole| whole.parse::<i64>().ok());
        let Some((day, time)) = seconds.and_then(utc) else {
            continue;
        };
        let user = str_at(item, &["user"]);
        let author = names
            .get(user)
            .map(String::as_str)
            .into_iter()
            .chain([
                str_at(item, &["user_profile", "real_name"]),
                str_at(item, &["username"]),
                user,
            ])
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        let thread = str_at(item, &["thread_ts"]);
        let files = item
            .lookup("files")
            .map(|files| {
                files
                    .items()
                    .map(|file| {
                        let name = [str_at(file, &["title"]), str_at(file, &["name"])]
                            .into_iter()
                            .find(|name| !name.is_empty())
                            .unwrap_or_default();
                        (name, str_at(file, &["url_private"]))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let message = Message {
            day: &day,
            time: &time,
            author,
            text: str_at(item, &["text"]),
            files,
            reply: !thread.is_empty() && thread != ts,
        };
        chat.message(&message, names)?;
    }
    Ok(())
}

pub(crate) fn write(archive: &mut Archive<'_>, output: &mut Output) -> Result<(), Failure> {
    let names = users(archive)?;
    let mut all = Vec::new();
    for list in LISTS {
        all.extend(conversations(archive, list, &names)?);
    }
    let days = days(archive);
    let mut doc = DocumentWriter::start(output, &Meta::default())?;
    let mut chat = Chat::new(&mut doc, &SYNTAX);
    for conversation in all {
        chat.conversation(&conversation.id, &conversation.name, &conversation.about)?;
        for (_, index) in days.get(&conversation.folder).into_iter().flatten() {
            with_json(archive, *index, |root| write_day(&mut chat, &names, root))?;
        }
    }
    doc.finish()
}
