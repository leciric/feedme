//! What each parameter means, by its name: the only thing here kept by hand. A parameter that is not
//! in `means` fails the test, and so does one that never works with this side's own value, since
//! then the other side's being refused would prove nothing.

use serde_json::{Value, json};

use crate::inventory::{Operation, Param, Shape};
use crate::sides::Side;

pub enum Means {
    /// Something that is there, by any of the names it answers to: keys of `Side::ids`. The first is
    /// what works.
    Is(&'static [&'static str]),
    /// A name to be given to something, as it ends. On the other side it is taken already.
    Names(&'static str, &'static [&'static str]),
    /// A place in words, "after" one of these. The first is what works.
    Beside(&'static [&'static str]),
    Cursor,
    /// Anything that is written down. Of the other side, a mention of its things.
    Text(&'static str),
    /// Something that opens to whoever has it, whatever side they are on: there is nothing to try it
    /// against.
    Key(&'static str),
    /// The address of a page, to go on to.
    Address,
    /// A number of this side's, and one that only the other side has.
    Number(&'static str, Option<&'static str>),
}

const CARD: Means = Means::Is(&["card", "card_id", "held", "archived_card", "lapsed"]);
const PAGE: Means = Means::Is(&[
    "page",
    "page_id",
    "old_slug",
    "loose",
    "archived_page",
    "home",
]);
const COLUMN: Means = Means::Is(&["column", "column_name"]);
const AGENT: Means = Means::Is(&["agent", "agent_id"]);

/// Looked up as `operation.parameter`, as `outer.parameter` for one inside another, then by name.
fn means(name: &str) -> Option<Means> {
    use Means::{Address, Beside, Cursor, Is, Key, Names, Number, Text};
    Some(match name {
        "ws" => Is(&["workspace", "workspace_id"]),

        "card" | "blocker" | "add_blocker" | "remove_blocker" | "blocked_by" | "by" => CARD,
        "before" | "after" => CARD,
        "place" => Beside(&["free", "card", "card_id"]),
        "organize_board.place" => Beside(&["column_name", "column"]),
        "column create.before"
        | "column create.after"
        | "column move.before"
        | "column move.after" => COLUMN,

        "page" | "parent" | "link_page" | "unlink_page" => PAGE,
        // The tree marks it as open.
        "current" => Is(&["page_id"]),

        "board" => Is(&["board", "board_name", "first_board", "archived_board"]),
        "column" => COLUMN,
        // What was just moved.
        "earlier" | "later" | "named" => Is(&["column"]),
        "comment" | "edit" => Is(&["comment"]),
        // People edit their own.
        "GET /w/{ws}/cards/{card}/comments/{comment}/edit.comment"
        | "POST /w/{ws}/cards/{card}/comments/{comment}/edit.comment" => {
            Is(&["person_comment", "comment"])
        }
        "author" => Is(&["user_id"]),

        "agent" => AGENT,
        "token" | "token revoke.id" | "token replace.id" => Is(&["token"]),
        // The second is on both sides, with an agent on the other.
        "DELETE /api/v1/workspaces/{ws}/members/{username}.username" | "member remove.username" => {
            Is(&["user", "both"])
        }
        "username" => Is(&["user"]),
        "assignee" => Is(&["agent", "agent_id", "user", "user_name", "user_id"]),
        "actor" => Is(&["agent_admin_id", "user_id"]),
        // Of the command and of the tool: by name, whoever it is.
        "activity.actor" | "activity.agent" => Is(&["agent", "agent_id", "user"]),
        // Of the log: any id is somebody's.
        "subject_id" => Is(&["card_id", "page_id", "comment", "agent_id", "board"]),
        "subject_type" | "kind" => Text("card"),

        "id" | "ids" | "file" | "remove" => Is(&["file", "image", "page_file"]),
        "GET /w/{ws}/files/{id}/thumbnail.id" => Is(&["image"]),
        "if-none-match" | "if-range" => Is(&["etag", "thumbnail_etag"]),
        "range" => Text("bytes=0-3"),
        // The same bytes as the other's are the same file only where they are.
        "content" => Is(&["file_text"]),
        // From the disk of whoever attaches.
        "files" => Text(concat!(env!("CARGO_MANIFEST_DIR"), "/LICENSE")),

        // Whose token was just revoked.
        "GET /w/{ws}/agents.revoked" => AGENT,

        // Of a report, by what it is about.
        "POST /api/v1/workspaces/{ws}/reports card.id" | "report card.id" => CARD,
        "POST /api/v1/workspaces/{ws}/reports comment.id" | "report comment.id" => Is(&["comment"]),
        "POST /api/v1/workspaces/{ws}/reports page.id" | "report page.id" => PAGE,
        "POST /api/v1/workspaces/{ws}/reports workspace.id" | "report workspace.id" => {
            Is(&["workspace_id"])
        }
        "POST /api/v1/workspaces/{ws}/reports file.id" | "report file.id" => {
            Is(&["file", "image", "page_file"])
        }
        "what" => Is(&[
            "card_reported",
            "comment_reported",
            "page_reported",
            "file_reported",
        ]),
        "report_abuse.comment" => Text("remark"),
        // The other has two of its own that say "remark".
        "comment_on_card.replaces" => Text("remark 0"),
        "reason" | "note" | "outcome" => Text("words"),
        "lost_images" => Text("1"),

        // Of /admin.
        "action" => Text("suspend"),
        "until" => Text("2199-12-30"),
        "shown" => Text(""),
        "GET /admin/users/{name}.name"
        | "POST /admin/users/{name}.name"
        | "GET /admin/find.name" => Is(&["user"]),
        "GET /admin/workspaces/{name}.name" | "POST /admin/workspaces/{name}.name" => {
            Is(&["workspace"])
        }
        "GET /admin/agents/{ws}/{name}.name" | "POST /admin/agents/{ws}/{name}.name" => {
            Is(&["agent"])
        }
        // What was just dealt with.
        "copies" | "removed" => Text("9"),
        "missing" => Text("true"),
        "GET /admin/reports.done" => Is(&["report"]),
        "GET /admin/reports/{id}.id" | "POST /admin/reports/{id}.id" => Is(&["report"]),

        "slug" => Names("fresh", &["page", "old_slug", "archived_page"]),
        "name" => Names(
            "fresh",
            &["agent", "board_name", "column_name", "workspace_name"],
        ),
        "prefix" => Names("", &["prefix"]),
        "label" | "labels" | "add_labels" | "remove_labels" => Is(&["label"]),
        "POST /api/v1/workspaces/{ws}/agents/{agent}/tokens.label" => Text("laptop"),
        "token create.label" => Text("laptop"),

        "q" | "query" | "words" | "search" => Is(&["workspace", "card", "page", "label", "words"]),
        "cursor" | "comments_cursor" => Cursor,
        "GET /w/{ws}/cards/{card}.comments" => Cursor,

        "title" | "body" | "description" | "summary" | "append" | "text" | "new" => Text("words"),
        "replace.old" | "old" => Text("# Heading"),
        "section" | "heading" | "section.heading" => Text("Second"),
        "command" => Text("true"),
        "theme" => Text("dark"),
        "next" => Address,
        "code" => Key("code"),
        "language" | "lang" => Text("en"),
        "sidebar" => Text("collapsed"),
        "password" => Text(crate::common::PASSWORD),

        "version" | "restore" | "from" | "to" | "diff_from" | "at" => Number("1", Some("version")),
        "base_version" => Number("2", Some("version")),
        "update_card.version" => Number("1", Some("version")),
        "PATCH /api/v1/workspaces/{ws}/cards/{card}.version" => Number("1", Some("version")),
        "card edit.base_version" => Number("1", Some("version")),
        "last-event-id" | "since" | "oldest" => Number("1", Some("event")),
        "limit" => Number("100", None),
        "days" => Number("7", None),
        "comments" => Number("10", None),
        "position" | "offset" => Number("0", None),
        "lease_seconds" | "lease" | "renew_every" => Number("600", None),
        _ => return None,
    })
}

/// Where a value for a request comes from.
#[derive(Clone, Copy)]
enum Take {
    Side(&'static str),
    Json(&'static str),
}

type Needs = &'static [(&'static str, Take)];

/// Of an operation with several actions, `operation action` comes before `operation`.
///
/// What an operation needs besides its required parameters for this side's own values to work: for
/// all of its requests ("") or, instead, for those about one parameter.
const NEEDS: &[(&str, &str, Needs)] = {
    use Take::{Json, Side};
    // The agent that asks holds it.
    const HELD: Needs = &[("card", Side("held"))];
    const LAST: Needs = &[("append", Json("\"more\""))];
    const BODY: Needs = &[("body", Json("\"more\""))];
    const WHOLE: Needs = &[("body", Json("\"more\"")), ("base_version", Json("\"2\""))];
    const BOARD: Needs = &[("board", Side("board"))];
    const FREE: Needs = &[("card", Side("card"))];
    const NEXT: Needs = &[("next", Json("true"))];
    const PASSWORD: Needs = &[("password", Side("password"))];
    const NEW: Take = Json("\"new\"");
    const ALONE: Needs = &[];
    &[
        (
            "POST /api/v1/workspaces/{ws}/cards/{card}/complete",
            "",
            HELD,
        ),
        (
            "POST /api/v1/workspaces/{ws}/cards/{card}/heartbeat",
            "",
            HELD,
        ),
        (
            "POST /api/v1/workspaces/{ws}/cards/{card}/release",
            "",
            HELD,
        ),
        (
            "PUT /api/v1/workspaces/{ws}/cards/{card}/blockers/{blocker}",
            "",
            &[("blocker", Side("free"))],
        ),
        (
            "DELETE /api/v1/workspaces/{ws}/cards/{card}/blockers/{blocker}",
            "",
            &[("card", Side("blocked"))],
        ),
        ("PATCH /api/v1/workspaces/{ws}/pages/{page}", "", LAST),
        ("PATCH /api/v1/workspaces/{ws}/pages/{page}", "body", ALONE),
        (
            "PATCH /api/v1/workspaces/{ws}/pages/{page}",
            "replace",
            ALONE,
        ),
        (
            "PATCH /api/v1/workspaces/{ws}/pages/{page}",
            "section",
            ALONE,
        ),
        ("update_card", "", &[("title", Json("\"new\""))]),
        ("update_card", "add_blocker", ALONE),
        (
            "update_card",
            "remove_blocker",
            &[("card", Side("blocked"))],
        ),
        ("update_card", "link_page", ALONE),
        ("update_card", "unlink_page", ALONE),
        ("update_claim", "", HELD),
        ("overview", "offset", &[("people", Json("true"))]),
        ("agent connect", "again", &[("name", Side("agent"))]),
        ("edit_page", "", LAST),
        ("edit_page", "body", ALONE),
        ("edit_page", "replace", ALONE),
        ("edit_page", "section", ALONE),
        ("edit_page", "restore", ALONE),
        (
            "PATCH /api/v1/workspaces/{ws}/boards/{board}",
            "",
            &[("name", Json("\"new\""))],
        ),
        (
            "PATCH /api/v1/workspaces/{ws}/boards/{board}",
            "archived",
            ALONE,
        ),
        (
            "POST /login",
            "next",
            &[("author", Side("user_id")), ("body", NEW)],
        ),
        ("report_abuse", "comment", &[("card", Side("card"))]),
        ("attach_file", "", FREE),
        ("attach_file", "page", ALONE),
        ("attach_file", "remove", ALONE),
        ("attachment get", "", &[("output", Json("\"-\""))]),
        ("POST /admin/users/{name}", "", PASSWORD),
        ("POST /admin/workspaces/{name}", "", PASSWORD),
        ("POST /admin/agents/{ws}/{name}", "", PASSWORD),
        ("organize_board", "", BOARD),
        ("organize_board create_board", "", &[("name", NEW)]),
        (
            "organize_board rename_board",
            "",
            &[("board", Side("board")), ("name", NEW)],
        ),
        (
            "organize_board create_column",
            "",
            &[
                ("board", Side("board")),
                ("name", NEW),
                ("kind", Json("\"todo\"")),
            ],
        ),
        (
            "organize_board rename_column",
            "",
            &[
                ("board", Side("board")),
                ("column", Side("column")),
                ("name", NEW),
            ],
        ),
        (
            "organize_board move_column",
            "",
            &[
                ("board", Side("board")),
                ("column", Side("column")),
                ("place", Json("\"top\"")),
            ],
        ),
        (
            "organize_board delete_column",
            "",
            &[("board", Side("board")), ("column", Side("column"))],
        ),
        ("organize_page", "", &[("labels", Json("[\"new\"]"))]),
        ("organize_page", "parent", ALONE),
        ("organize_page", "position", ALONE),
        ("organize_page", "loose", ALONE),
        ("organize_page", "archived", ALONE),
        ("organize_page", "slug", ALONE),
        ("card move", "", &[("bottom", Json("true"))]),
        ("card move", "column", ALONE),
        ("card move", "top", ALONE),
        ("card move", "before", ALONE),
        ("card move", "after", ALONE),
        ("card edit", "", &[("title", Json("\"new\""))]),
        ("card edit", "body", &[("base_version", Json("\"1\""))]),
        ("card comment", "", BODY),
        ("card block", "", &[("by", Side("free"))]),
        ("card unblock", "", &[("card", Side("blocked"))]),
        ("card claim", "", FREE),
        ("card claim", "next", ALONE),
        ("card claim", "label", NEXT),
        ("card claim", "board", NEXT),
        ("card heartbeat", "", HELD),
        ("card release", "", HELD),
        ("card done", "", HELD),
        ("card work", "", FREE),
        ("card work", "next", ALONE),
        ("card work", "label", NEXT),
        ("card work", "board", NEXT),
        ("page create", "", BODY),
        ("page edit", "", WHOLE),
        ("page append", "", BODY),
        (
            "page replace",
            "",
            &[("old", Json("\"# Heading\"")), ("new", Json("\"new\""))],
        ),
        ("page section", "", WHOLE),
        ("page restore", "", &[("base_version", Json("\"2\""))]),
        ("page label", "", &[("labels", Json("\"new\""))]),
        ("page move", "", &[("top_level", Json("true"))]),
        ("page move", "parent", ALONE),
        ("page move", "loose", &[("page", Side("child"))]),
        ("page move", "position", ALONE),
        ("column create", "", BOARD),
        ("column rename", "", BOARD),
        (
            "column move",
            "",
            &[("board", Side("board")), ("first", Json("true"))],
        ),
        ("column move", "last", BOARD),
        ("column move", "before", BOARD),
        ("column move", "after", BOARD),
        ("column delete", "", BOARD),
    ]
};

pub type Values = std::collections::BTreeMap<String, Value>;

pub struct Meaning<'a> {
    pub op: &'a Operation,
    pub side: &'a Side,
}

impl Meaning<'_> {
    fn of(&self, path: &str) -> Means {
        let last = path.rsplit('.').next().unwrap();
        means(&format!("{}.{path}", self.op.name))
            .or_else(|| means(&format!("{}.{path}", self.op.base)))
            .or_else(|| means(path))
            .or_else(|| means(last))
            .unwrap_or_else(|| {
                panic!(
                    "{} takes `{path}`: say what it means in tests/isolation/meaning.rs",
                    self.op.name
                )
            })
    }

    /// Whether what it takes opens to whoever has it, so that who asks does not matter.
    pub fn takes_a_key(&self) -> bool {
        let mut texts = self.op.params.iter().filter(|p| p.shape == Shape::Text);
        texts.any(|param| matches!(self.of(&param.name), Means::Key(_)))
    }

    /// A text as what the shape wants.
    fn value(shape: &Shape, text: &str) -> Value {
        match shape {
            Shape::Number => json!(text.parse::<i64>().unwrap()),
            _ => json!(text),
        }
    }

    /// This side's own values for a parameter. One of them must work.
    pub fn own(&self, path: &str, shape: &Shape) -> Vec<Value> {
        let side = self.side;
        match shape {
            Shape::Flag => vec![json!(true), json!(false)],
            Shape::Choice(names) => names.iter().map(|name| json!(name)).collect(),
            Shape::Actions(..) => unreachable!("each is an operation"),
            Shape::List(inner) => {
                let inner = self.own(path, inner);
                inner.into_iter().map(|value| json!([value])).collect()
            }
            Shape::Object(fields) => {
                let mut object = json!({});
                for field in fields.iter().filter(|field| field.required) {
                    let path = format!("{path}.{}", field.name);
                    object[&field.name] = self.own(&path, &field.shape).swap_remove(0);
                }
                vec![object]
            }
            Shape::Variants(variants) => variants
                .iter()
                .flat_map(|(name, inner)| match inner {
                    None => vec![json!(name)],
                    Some(inner) => {
                        let path = self.variant(path, name);
                        let inner = self.own(&path, inner);
                        inner
                            .into_iter()
                            .map(|value| json!({ name: value }))
                            .collect()
                    }
                })
                .collect(),
            Shape::Text | Shape::Number => {
                let texts = match self.of(path) {
                    Means::Is(keys) => keys.iter().map(|key| side.id(key).to_owned()).collect(),
                    Means::Names("", _) => vec!["NEW".into()],
                    Means::Names(end, _) => vec![format!("{}-{end}", side.word)],
                    Means::Beside(keys) => {
                        let one = side.id(keys[0]);
                        vec!["top".into(), "bottom".into(), format!("after {one}")]
                    }
                    Means::Cursor => side.cursors.clone(),
                    Means::Key(key) => vec![side.id(key).to_owned()],
                    Means::Address => addresses(side),
                    Means::Text(text) | Means::Number(text, _) => vec![text.into()],
                };
                texts.iter().map(|text| Self::value(shape, text)).collect()
            }
        }
    }

    /// The other side's, when `side` is that one. None for what can name nothing.
    pub fn foreign(&self, path: &str, shape: &Shape) -> Vec<Value> {
        let side = self.side;
        match shape {
            Shape::Flag | Shape::Choice(_) | Shape::Actions(..) => Vec::new(),
            Shape::List(inner) => {
                let inner = self.foreign(path, inner);
                inner.into_iter().map(|value| json!([value])).collect()
            }
            Shape::Object(fields) => {
                let whole = self.own(path, shape).swap_remove(0);
                let mut found = Vec::new();
                for field in fields {
                    for value in self.foreign(&format!("{path}.{}", field.name), &field.shape) {
                        let mut object = whole.clone();
                        object[&field.name] = value;
                        found.push(object);
                    }
                }
                found
            }
            Shape::Variants(variants) => variants
                .iter()
                .filter_map(|(name, inner)| Some((name, inner.as_ref()?)))
                .flat_map(|(name, inner)| {
                    let inner = self.foreign(&self.variant(path, name), inner);
                    inner.into_iter().map(move |value| json!({ name: value }))
                })
                .collect(),
            Shape::Text | Shape::Number => {
                let ids = |keys: &[&str]| keys.iter().map(|key| side.id(key).to_owned()).collect();
                let texts: Vec<String> = match self.of(path) {
                    Means::Is(keys) | Means::Names(_, keys) => ids(keys),
                    Means::Beside(keys) => {
                        let beside = |key: &&str| {
                            let one = side.id(key);
                            [format!("before {one}"), format!("after {one}")]
                        };
                        keys.iter().flat_map(beside).collect()
                    }
                    Means::Cursor => side.cursors.clone(),
                    Means::Key(_) => Vec::new(),
                    Means::Address => addresses(side),
                    Means::Text(_) => vec![mention(side)],
                    Means::Number(_, key) => key.iter().map(|key| side.id(key).into()).collect(),
                };
                texts.iter().map(|text| Self::value(shape, text)).collect()
            }
        }
    }

    /// `before` a column, where the operation is about columns, and a card elsewhere.
    fn variant(&self, path: &str, name: &str) -> String {
        match self.op.name.contains("/columns") {
            true => format!("{path}.column"),
            false => format!("{path}.{name}"),
        }
    }

    /// The required parameters with this side's values, and what else the operation needs for a
    /// request about `param` to work.
    pub fn request(&self, param: Option<&Param>) -> Values {
        let mut values = Values::new();
        for param in self.op.params.iter().filter(|param| param.required) {
            let own = self.own(&param.name, &param.shape).swap_remove(0);
            values.insert(param.name.clone(), own);
        }
        let needs = |about: &str| {
            let of = |name: &str| {
                let mut rows = NEEDS.iter();
                rows.find(|(op, param, _)| *op == name && *param == about)
            };
            of(&self.op.name).or_else(|| of(&self.op.base))
        };
        let needs = param
            .and_then(|param| needs(&param.name))
            .or_else(|| needs(""));
        for (name, from) in needs.into_iter().flat_map(|(_, _, needs)| *needs) {
            let value = match from {
                Take::Side(key) => json!(self.side.id(key)),
                Take::Json(text) => serde_json::from_str(text).unwrap(),
            };
            values.insert((*name).into(), value);
        }
        values
    }
}

/// Where a login may lead, with a comment to go on writing there.
fn addresses(side: &Side) -> Vec<String> {
    let card = format!("/w/{}/cards/{}", side.word, side.id("card"));
    let edit = format!("{card}/comments/{}/edit", side.id("person_comment"));
    vec![card, edit]
}

/// A text that names things of a side in every way that is a link.
pub fn mention(side: &Side) -> String {
    format!(
        "[[{}]] {} [[{}]] ![x](attachment:{}) [y](attachment:{})",
        side.id("page"),
        side.id("card"),
        side.id("page_id"),
        side.id("image"),
        side.id("file")
    )
}
