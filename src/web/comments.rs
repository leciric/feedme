//! Correcting a comment, and never losing one. A comment that is posted when the session has ended goes
//! through the login page, inside its form, and comes back in its box: never in an address or a log. Its
//! images do not: their bytes are held only for who has a session and the token of it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Poll, ready};

use axum::body::{Body, Bytes};
use axum::extract::multipart::{Field, Multipart};
use axum::extract::{
    DefaultBodyLimit, FromRequest, FromRequestParts, Path, RawForm, Request, State,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::{RequestExt, Router, routing::get};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::SameSite;
use futures_util::StreamExt;
use maud::{Html, html};
use serde::Deserialize;

use super::board::{card_page, card_path, comment_path};
use super::session::{COOKIE, csrf_token, parse_form};
use super::sidebar::Sidebar;
use super::{Cx, Session, WebError, WebResult, login};
use crate::files::Reading;
use crate::service::attachments::{self, Upload};
use crate::service::board::comments;
use crate::texts::say;
use crate::ui::comment::{CommentForm, comment_form};
use crate::ui::form::Refused;
use crate::ui::shell::{Nav, page_header};
use crate::{App, Error, Language, files};

/// How many images a comment can bring.
const MOST: usize = 10;

const MB: u64 = 1024 * 1024;

/// The most that the text fields of a multipart form have together, when its images are not taken.
const TEXT: u64 = 256 * 1024;

/// The most bytes of a comment and its images. docs/operations.md and the nginx site go by it.
fn form_limit(app: &App) -> u64 {
    4 * app.config().max_file
}

pub fn router() -> Router<App> {
    Router::new().route(
        "/w/{ws}/cards/{card}/comments/{comment}/edit",
        get(show).post(save),
    )
}

pub(super) fn edit_path(ws: &str, card: &str, comment: &str) -> String {
    format!("{}/comments/{comment}/edit", card_path(ws, card))
}

/// Tells `drafts` in assets/live.js that this comment was taken, so that its draft goes: only an answer
/// says so, whichever page is loaded first after it.
const POSTED_COOKIE: &str = "feedme_posted";

/// The answer to a comment that was posted from the form with this `action`: on to `to`. The cookie has who
/// wrote it and where, as the draft's name does, and nothing of the text.
pub(super) fn posted(app: &App, cx: &Cx, action: &str, to: &str) -> Response {
    let draft = format!("draft:{}:{action}", cx.session.user.id);
    let mut cookie = login::cookie(app, POSTED_COOKIE, draft, "/", SameSite::Lax);
    cookie.set_http_only(false);
    cookie.set_max_age(time::Duration::minutes(5));
    let set = AppendHeaders([(header::SET_COOKIE, cookie.to_string())]);
    (set, Redirect::to(to)).into_response()
}

/// A comment that could not be taken when it was posted.
#[derive(Deserialize)]
pub(super) struct Unsent {
    /// The id of who wrote it. Whoever else logs in does not get it, nor anyone if it is missing, as in
    /// a page from before an upgrade.
    #[serde(default)]
    pub author: String,
    pub body: String,
    /// There if images came with it, which were not kept. (A string: that is what `flatten` hands over.)
    #[serde(default)]
    pub lost_images: Option<String>,
}

/// What a comment form that comes back holds.
#[derive(Clone, Copy)]
pub(super) enum Back<'a> {
    /// It was sent already and could not be taken: the session had ended.
    Unsent { text: &'a str, lost_images: bool },
    /// It was not accepted, and why. A browser does not send a file field back filled in, so the images
    /// that came with it are lost, too.
    Refused {
        text: &'a str,
        why: Refused<'a>,
        lost_images: bool,
    },
}

impl<'a> Back<'a> {
    /// Puts it in the form.
    pub fn fill(back: Option<Self>, form: &mut CommentForm<'a>) {
        match back {
            Some(Self::Unsent { text, lost_images }) => {
                (form.text, form.unsent, form.lost_images) = (text, true, lost_images);
            }
            Some(Self::Refused {
                text,
                why,
                lost_images,
            }) => (form.text, form.refused, form.lost_images) = (text, Some(why), lost_images),
            None => {}
        }
    }
}

/// Why `error` kept a comment from being accepted, for the person who wrote it, if it is something
/// that they can put right, and the field that it is about. `images`: whether the form takes them.
pub(super) fn why_refused(
    lang: Language,
    error: &Error,
    body: &str,
    images: bool,
) -> Option<(&'static str, Option<&'static str>)> {
    let field = match error {
        Error::Invalid { field, .. } => *field,
        Error::File(refusal) if refusal.code() == "infected" => {
            return Some((say!(lang, comment::malware_in_image), Some("images")));
        }
        Error::File(_) => "images",
        // The image is as good as before, later.
        Error::ScannerDown(_) => return Some((say!(lang, comment::antivirus_down), None)),
        _ => return None,
    };
    Some(match field {
        "body" if body.trim().is_empty() && images => (
            say!(lang, comment::write_something_or_choose_image),
            Some("body"),
        ),
        "body" if body.trim().is_empty() => (say!(lang, comment::write_something), Some("body")),
        "body" => (say!(lang, comment::comment_too_long_can_have), Some("body")),
        "images" => (say!(lang, comment::only_png_jpeg_webp_and), Some("images")),
        _ => return None,
    })
}

/// Why an image was not taken, for the page that has the text back.
pub(super) struct NotTaken {
    pub status: StatusCode,
    pub why: String,
    /// The field of the form that it is about.
    pub field: Option<&'static str>,
    /// Whether the page has to say that the images are to be chosen again: `why` does not.
    pub lost_images: bool,
}

impl NotTaken {
    fn new(status: StatusCode, why: impl Into<String>) -> Self {
        Self {
            status,
            why: why.into(),
            field: Some("images"),
            lost_images: true,
        }
    }

    /// None if it is nothing that the person can put right.
    fn from_error(lang: Language, error: &Error) -> Option<Self> {
        let status = StatusCode::from_u16(error.status()).ok()?;
        if let Error::Invalid { field: "file", .. } = error {
            // The one thing left that `attachments::receive` has against an image: its measures.
            return Some(Self::new(
                status,
                say!(lang, comment::image_too_many_pixels),
            ));
        }
        let (why, field) = why_refused(lang, error, "", true)?;
        Some(Self {
            field,
            lost_images: false,
            ..Self::new(status, why)
        })
    }
}

/// Browsers send a form's line breaks as CRLF.
fn lines(sent: &str) -> String {
    sent.replace("\r\n", "\n")
}

/// Whether the browser says that one of our pages sent this. Without a session there is no token to go
/// by, and another site must not put words in someone's box. (`web::same_origin` lets through the
/// browsers that say nothing, as they do over plain HTTP.)
pub(super) fn is_ours(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_some_and(|site| site == "same-origin")
}

/// A comment posted by `ui::comment_form`, its CSRF token checked. Without a session, the answer is the
/// login page, which takes the text along. The route that takes images must lift axum's own limit on
/// bodies: this sets its own.
pub(super) struct Posted {
    pub cx: Cx,
    pub body: String,
    pub images: Vec<Upload>,
    /// The memory the images are in. Hold on to it until they are saved.
    pub room: Option<files::Room>,
    /// The form is from an earlier session of the same person: show it again, with the text.
    pub expired: bool,
    /// Images came with a form that is `expired`, and were not kept.
    pub lost_images: bool,
    pub refused: Option<NotTaken>,
}

impl FromRequest<App> for Posted {
    type Rejection = Response;

    async fn from_request(request: Request, app: &App) -> Result<Self, Response> {
        let (mut parts, body) = request.into_parts();
        let cx = Cx::from_request_parts(&mut parts, app).await;
        let kind = parts.headers.get(header::CONTENT_TYPE);
        let multipart =
            kind.is_some_and(|kind| kind.as_bytes().starts_with(b"multipart/form-data"));
        if multipart {
            with_images(app, parts, body, cx).await
        } else {
            text_alone(app, parts, body, cx).await
        }
    }
}

fn refuse(error: Error) -> Response {
    WebError::from(error).into_response()
}

fn cookie_of(headers: &HeaderMap) -> String {
    let jar = CookieJar::from_headers(headers);
    jar.get(COOKIE)
        .map_or_else(String::new, |cookie| cookie.value().to_owned())
}

/// The login page, with the comment that came without a session inside its form.
async fn log_in_first(
    app: &App,
    mut parts: Parts,
    next: String,
    unsent: Option<Unsent>,
) -> Response {
    let Some(unsent) = unsent.filter(|unsent| is_ours(&parts.headers) && !unsent.author.is_empty())
    else {
        return WebError::Login(next).into_response();
    };
    let Ok(lang) = Language::from_request_parts(&mut parts, app).await;
    let jar = CookieJar::from_headers(&parts.headers);
    match login::fresh_form(lang, app, jar, "", &next, None, Some(&unsent)) {
        Ok(form) => (StatusCode::UNAUTHORIZED, form).into_response(),
        Err(error) => error.into_response(),
    }
}

/// Whether a comment with a token that is not this session's is from an earlier session of the same
/// person, who gets it back.
fn is_from_before(headers: &HeaderMap, cx: &Cx, unsent: &Unsent) -> bool {
    is_ours(headers) && unsent.author == cx.session.user.id
}

async fn text_alone(
    app: &App,
    parts: Parts,
    body: Body,
    cx: WebResult<Cx>,
) -> Result<Posted, Response> {
    let mut request = Request::from_parts(parts.clone(), body);
    // The route may have none, for the images.
    DefaultBodyLimit::max(2 * 1024 * 1024).apply(&mut request);
    let RawForm(form) = RawForm::from_request(request, app)
        .await
        .map_err(|rejection| refuse(Error::BadRequest(rejection.body_text())))?;
    let unsent = || serde_urlencoded::from_bytes::<Unsent>(&form).ok();
    let (cx, text, expired) = match cx {
        Ok(cx) => match parse_form::<Unsent>(&form, &cookie_of(&parts.headers)) {
            Ok(sent) => (cx, sent.body, false),
            Err(error @ Error::Forbidden(_)) => match unsent() {
                Some(sent) if is_from_before(&parts.headers, &cx, &sent) => (cx, sent.body, true),
                _ => return Err(refuse(error)),
            },
            Err(error) => return Err(refuse(error)),
        },
        Err(WebError::Login(next)) => {
            return Err(log_in_first(app, parts, next, unsent()).await);
        }
        Err(error) => return Err(error.into_response()),
    };
    Ok(Posted {
        cx,
        body: lines(&text),
        images: Vec::new(),
        room: None,
        expired,
        lost_images: false,
        refused: None,
    })
}

/// The fields come in the order of the form: csrf, author, body, images. Images are held in memory
/// only after a session and its token; else they are thrown away as they come, so that the browser gets
/// an answer rather than a closed connection.
async fn with_images(
    app: &App,
    parts: Parts,
    body: Body,
    cx: WebResult<Cx>,
) -> Result<Posted, Response> {
    // Refused at once, as there is nothing to take along.
    let cx = match cx {
        Err(error) if !matches!(error, WebError::Login(_)) => return Err(error.into_response()),
        other => other,
    };
    let token = cx.is_ok().then(|| csrf_token(&cookie_of(&parts.headers)));
    let limit = form_limit(app);
    // The fields around the images take a little too.
    let most = limit + 1024 * 1024;
    let declared = files::declared_size(&parts.headers);
    if declared.is_some_and(|size| size > most) {
        return Err(refuse(too_much()));
    }
    let (body, unread) = metered(body);
    let mut request = Request::from_parts(parts.clone(), body);
    DefaultBodyLimit::max(usize::try_from(most).unwrap_or(usize::MAX)).apply(&mut request);
    let form: Multipart = request
        .extract()
        .await
        .map_err(|_| refuse(not_the_form()))?;

    let mut reader = FieldReader {
        reading: Reading::start(declared.unwrap_or(limit)),
        unread,
        left: limit,
        text_left: TEXT,
    };
    let fields = reader.read(app, form, cx.as_ref().ok(), token, declared);
    let fields = fields.await.map_err(refuse)?;
    let cx = match cx {
        Ok(cx) => cx,
        Err(WebError::Login(next)) => {
            let lost_images = fields.lost_images.then(|| "1".into());
            let unsent = fields.body.map(|body| Unsent {
                author: fields.author,
                body,
                lost_images,
            });
            return Err(log_in_first(app, parts, next, unsent).await);
        }
        Err(error) => return Err(error.into_response()),
    };
    let body = fields.body.unwrap_or_default();
    let expired = match fields.allowed {
        Some(true) => false,
        allowed => {
            let unsent = Unsent {
                author: fields.author,
                body: body.clone(),
                lost_images: None,
            };
            if allowed.is_none() || !is_from_before(&parts.headers, &cx, &unsent) {
                return Err(refuse(invalid_token()));
            }
            true
        }
    };
    Ok(Posted {
        cx,
        body: lines(&body),
        images: fields.images,
        room: fields.room,
        expired,
        lost_images: fields.lost_images,
        refused: fields.refused,
    })
}

fn invalid_token() -> Error {
    Error::Forbidden("invalid CSRF token".into())
}

fn too_much() -> Error {
    Error::TooLarge("too much for a comment".into())
}

fn not_the_form() -> Error {
    Error::BadRequest("not the comment form".into())
}

/// The most of a body that may go by with no field or piece of one coming out of it.
const UNREAD: usize = 256 * 1024;

/// The multipart reader keeps all that is ready until it can make something of it, and a part's headers
/// that never end would be kept whole. This hands a body over a small piece at a time, and gives up when
/// `UNREAD` has gone by since the count, which the reader of the fields resets, was last at zero.
fn metered(body: Body) -> (Body, Arc<AtomicUsize>) {
    let unread = Arc::new(AtomicUsize::new(0));
    let count = unread.clone();
    let mut frames = body.into_data_stream();
    let (mut rest, mut pause) = (Bytes::new(), false);
    let pieces = futures_util::stream::poll_fn(move |context| {
        if std::mem::take(&mut pause) {
            context.waker().wake_by_ref();
            return Poll::Pending;
        }
        while rest.is_empty() {
            match ready!(frames.poll_next_unpin(context)) {
                Some(Ok(frame)) => rest = frame,
                other => return Poll::Ready(other),
            }
        }
        let piece = rest.split_to(rest.len().min(64 * 1024));
        if count.fetch_add(piece.len(), Ordering::Relaxed) > UNREAD {
            return Poll::Ready(Some(Err(axum::Error::new("headers without end"))));
        }
        pause = true;
        Poll::Ready(Some(Ok(piece)))
    });
    (Body::from_stream(pieces), unread)
}

/// What a multipart comment form had.
#[derive(Default)]
struct Fields {
    /// Whether the token was this session's. None if none came.
    allowed: Option<bool>,
    author: String,
    body: Option<String>,
    images: Vec<Upload>,
    room: Option<files::Room>,
    /// Images came that were not held.
    lost_images: bool,
    /// Why one of them was not taken. Those after it were not looked at.
    refused: Option<NotTaken>,
}

struct FieldReader {
    reading: Reading,
    unread: Arc<AtomicUsize>,
    /// Of what the form can have.
    left: u64,
    /// Of what its text can have, while images are not taken.
    text_left: u64,
}

impl FieldReader {
    async fn read(
        &mut self,
        app: &App,
        mut form: Multipart,
        cx: Option<&Cx>,
        token: Option<String>,
        declared: Option<u64>,
    ) -> Result<Fields, Error> {
        let mut fields = Fields::default();
        while let Some(mut field) = self.reading.next(form.next_field()).await? {
            self.unread.store(0, Ordering::Relaxed);
            let name = field.name().unwrap_or_default().to_owned();
            match name.as_str() {
                "csrf" => {
                    let sent = self.text(&mut field, fields.room.is_some()).await?;
                    let allowed = token.as_deref() == Some(sent.as_str());
                    fields.allowed = Some(allowed);
                    if let Some(cx) = cx.filter(|_| allowed && fields.room.is_none()) {
                        let size = declared.unwrap_or_else(|| form_limit(app));
                        fields.room = Some(files::reserve(app, &cx.session.actor, size).await?);
                        // Its time starts once there is room.
                        self.reading = Reading::start(size);
                    }
                }
                "author" => fields.author = self.text(&mut field, fields.room.is_some()).await?,
                "body" => fields.body = Some(self.text(&mut field, fields.room.is_some()).await?),
                "images" if cx.is_some() && fields.allowed.is_none() => return Err(invalid_token()),
                "images"
                    if fields.room.is_some()
                        && fields.allowed == Some(true)
                        && fields.refused.is_none() =>
                {
                    let file = field.file_name().unwrap_or_default().to_owned();
                    let bytes = self.bytes(&mut field).await?;
                    // What a browser sends when none was chosen.
                    if bytes.is_empty() && file.is_empty() {
                        continue;
                    }
                    let cx = cx.ok_or_else(invalid_token)?;
                    match self
                        .image(app, cx, file, bytes, fields.images.len())
                        .await?
                    {
                        Ok(image) => fields.images.push(image),
                        // The text goes back to who wrote it. It may be yet to come.
                        Err(why) => fields.refused = Some(why),
                    }
                }
                name => {
                    let image = name == "images";
                    while let Some(piece) = self.piece(&mut field).await? {
                        fields.lost_images |= image && !piece.is_empty();
                    }
                }
            }
        }
        Ok(fields)
    }

    /// An image that was sent after `before` others, or why it is not taken.
    async fn image(
        &self,
        app: &App,
        cx: &Cx,
        file: String,
        bytes: Vec<u8>,
        before: usize,
    ) -> Result<Result<Upload, NotTaken>, Error> {
        let lang = cx.lang;
        let max = app.config().max_file;
        let refused = StatusCode::UNPROCESSABLE_ENTITY;
        if bytes.is_empty() {
            return Ok(Err(NotTaken::new(
                refused,
                say!(lang, comment::image_empty),
            )));
        }
        if bytes.len() as u64 > max {
            let (mb, all) = (max / MB, form_limit(app) / MB);
            let why = say!(lang, comment::each_image_can_have_up, mb = mb, all = all);
            return Ok(Err(NotTaken::new(StatusCode::PAYLOAD_TOO_LARGE, why)));
        }
        if before == MOST {
            let why = say!(lang, comment::up_to_images, most = MOST);
            return Ok(Err(NotTaken::new(refused, why)));
        }
        let (actor, ws) = (cx.session.actor.clone(), cx.slug().to_owned());
        let received = app.call(move |app| attachments::receive(app, &actor, &ws, &file, bytes));
        match received.await {
            Ok(image) => Ok(Ok(image)),
            Err(error) => NotTaken::from_error(lang, &error).map(Err).ok_or(error),
        }
    }

    /// The next piece of a field, counted.
    async fn piece(&mut self, field: &mut Field<'_>) -> Result<Option<Bytes>, Error> {
        let piece = self.reading.next(field.chunk()).await?;
        self.unread.store(0, Ordering::Relaxed);
        if let Some(piece) = &piece {
            let left = self.left.checked_sub(piece.len() as u64);
            self.left = left.ok_or_else(too_much)?;
        }
        Ok(piece)
    }

    async fn bytes(&mut self, field: &mut Field<'_>) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        while let Some(piece) = self.piece(field).await? {
            bytes.extend_from_slice(&piece);
        }
        Ok(bytes)
    }

    /// A field of text. Without room reserved, all of them together have `TEXT` at most.
    async fn text(&mut self, field: &mut Field<'_>, reserved: bool) -> Result<String, Error> {
        let mut bytes = Vec::new();
        while let Some(piece) = self.piece(field).await? {
            if !reserved {
                let left = self.text_left.checked_sub(piece.len() as u64);
                self.text_left = left.ok_or_else(too_much)?;
            }
            bytes.extend_from_slice(&piece);
        }
        String::from_utf8(bytes).map_err(|_| not_the_form())
    }
}

/// The page at `next` with the comment in its box, for who just logged in with `secret`. None if it is
/// not theirs, or cannot be posted there any more.
pub(super) async fn resume(
    app: &App,
    lang: Language,
    secret: String,
    next: &str,
    unsent: &Unsent,
    sidebar: Sidebar,
) -> Option<Html> {
    let session = Session::open(app, secret, None).await.ok()?;
    if session.user.id != unsent.author {
        return None;
    }
    let path: Vec<&str> = next.split('/').skip(1).collect();
    let (ws, card, comment) = match path[..] {
        ["w", ws, "cards", card] => (ws, card, None),
        ["w", ws, "cards", card, "comments", id, "edit"] => (ws, card, Some(id)),
        _ => return None,
    };
    let cx = Cx::open(app, lang, session, ws.into(), next.into(), sidebar).await;
    let cx = cx.ok()?;
    let text = lines(&unsent.body);
    let back = Some(Back::Unsent {
        text: &text,
        lost_images: unsent.lost_images.is_some(),
    });
    let page = match comment {
        None => card_page(app, &cx, card, None, back).await,
        Some(id) => edit_page(app, &cx, card, id, back).await,
    };
    page.ok()
}

async fn edit_page(
    app: &App,
    cx: &Cx,
    card: &str,
    comment: &str,
    back: Option<Back<'_>>,
) -> WebResult<Html> {
    let lang = cx.lang;
    let found = {
        let (actor, slug) = (cx.session.actor.clone(), cx.slug().to_owned());
        let (card, comment) = (card.to_owned(), comment.to_owned());
        app.call(move |app| comments::get_own(app, &actor, &slug, &card, &comment))
    };
    let (card, comment) = found.await?;
    let path = card_path(cx.slug(), &card.key);
    let title = say!(lang, comment::edit_your_comment);
    let action = edit_path(cx.slug(), &card.key, &comment.id);
    let cancel = comment_path(app, cx, &card.key, &comment.id).await?;
    let mut form = CommentForm {
        action: &action,
        csrf: &cx.session.csrf,
        author: &cx.session.user.id,
        text: &comment.body,
        unsent: false,
        lost_images: false,
        refused: None,
        // Its images are in its text, and stay.
        images: None,
        edited_at: comment.edited_at,
        cancel: Some(&cancel),
    };
    Back::fill(back, &mut form);
    let content = html! {
        (page_header(lang, title, false))
        p { a href=(path) { (card.key) " " (card.title) } }
        (comment_form(lang, &form))
    };
    Ok(cx.page(&format!("{title} · {}", card.key), Nav::Board, content))
}

type At = Path<(String, String, String)>;

async fn show(State(app): State<App>, cx: Cx, Path((_, card, comment)): At) -> WebResult<Html> {
    edit_page(&app, &cx, &card, &comment, None).await
}

async fn save(
    State(app): State<App>,
    Path((_, card, comment)): At,
    Posted {
        cx, body, expired, ..
    }: Posted,
) -> WebResult<Response> {
    if expired {
        let back = Back::Unsent {
            text: &body,
            lost_images: false,
        };
        let page = edit_page(&app, &cx, &card, &comment, Some(back)).await?;
        return Ok(page.into_response());
    }
    let (actor, slug) = (cx.session.actor.clone(), cx.slug().to_owned());
    let edited = {
        let (card, comment, body) = (card.clone(), comment.clone(), body.clone());
        app.call(move |app| comments::edit(app, &actor, &slug, &card, &comment, body))
    };
    let Err(error) = edited.await else {
        let to = comment_path(&app, &cx, &card, &comment).await?;
        let action = edit_path(cx.slug(), &card, &comment);
        return Ok(posted(&app, &cx, &action, &to));
    };
    let Some((why, field)) = why_refused(cx.lang, &error, &body, false) else {
        return Err(error.into());
    };
    let back = Back::Refused {
        text: &body,
        why: Refused {
            message: why,
            field,
        },
        lost_images: false,
    };
    let page = edit_page(&app, &cx, &card, &comment, Some(back)).await?;
    Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
}
