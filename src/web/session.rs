//! Who is looking at the page, and the forms they can post.

use std::collections::HashMap;

use axum::RequestPartsExt;
use axum::extract::{FromRequest, FromRequestParts, Path, RawForm, Request};
use axum::http::request::Parts;
use axum_extra::extract::CookieJar;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use maud::{Html, html};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use super::login::DEVICE_COOKIE;
use super::sidebar::Sidebar;
use super::{WebError, WebResult, activity};
use crate::http::client_address;
use crate::page::PageRequest;
use crate::service::users::{self, User};
use crate::service::{Access, Actor, auth, auth::Credential, events, workspaces};
use crate::texts::say;
use crate::ui::layout::{Document, document};
use crate::ui::shell::{Nav, Shell, navigation};
use crate::{App, Error, Language};

pub const COOKIE: &str = "feedme_session";

/// The CSRF token of a browser, derived from a cookie only it and we know.
pub fn csrf_token(cookie: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(format!("csrf:{cookie}")))
}

/// Parses a posted form after checking its `csrf` field against the browser's cookie.
pub fn parse_form<T: DeserializeOwned>(body: &[u8], cookie: &str) -> Result<T, Error> {
    #[derive(Deserialize)]
    struct Csrf {
        csrf: String,
    }
    let invalid = |error: serde_urlencoded::de::Error| Error::BadRequest(error.to_string());
    let Csrf { csrf } = serde_urlencoded::from_bytes(body).map_err(invalid)?;
    if csrf != csrf_token(cookie) {
        return Err(Error::Forbidden("invalid CSRF token".into()));
    }
    serde_urlencoded::from_bytes(body).map_err(invalid)
}

/// A logged-in person.
pub struct Session {
    pub actor: Actor,
    pub user: User,
    pub credential: Credential,
    pub csrf: String,
}

impl FromRequestParts<App> for Session {
    type Rejection = WebError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> WebResult<Self> {
        let here = parts.uri.path_and_query().map_or("/", |path| path.as_str());
        let login = || WebError::Login(here.to_owned());
        let client = client_address(app, &parts.headers, &parts.extensions);
        let jar = CookieJar::from_headers(&parts.headers);
        let secret = jar.get(COOKIE).ok_or_else(login)?.value().to_owned();
        let device = jar
            .get(DEVICE_COOKIE)
            .map(|cookie| cookie.value().to_owned());
        Self::open(app, secret, Some((client, device)))
            .await
            .map_err(|error| match error {
                Error::Unauthenticated => login(),
                other => other.into(),
            })
    }
}

impl Session {
    /// The session that a cookie's secret opens. `from` is the address of a request that comes in
    /// with it, and its browser's device, for `auth::admit_from`; None for the one that has just logged in.
    pub(super) async fn open(
        app: &App,
        secret: String,
        from: Option<(String, Option<String>)>,
    ) -> Result<Self, Error> {
        let csrf = csrf_token(&secret);
        let credential = Credential::Session(secret);
        let found = {
            let credential = credential.clone();
            app.call(move |app| {
                let actor = match &from {
                    Some((client, device)) => {
                        auth::admit_from(app, &credential, client, device.as_deref())?
                    }
                    None => auth::authenticate(app, &credential)?,
                };
                let user = users::current(app, &actor)?.ok_or(Error::Unauthenticated)?;
                Ok((actor, user))
            })
        };
        let (actor, user) = found.await?;
        Ok(Self {
            actor,
            user,
            credential,
            csrf,
        })
    }
}

/// The context of a page under `/w/{ws}`: a session with access to that workspace. A handler that
/// takes one cannot be reached by anybody else.
pub struct Cx {
    pub lang: Language,
    pub session: Session,
    pub access: Access,
    /// The workspaces to switch to, as (slug, name).
    workspaces: Vec<(String, String)>,
    /// The newest event when the page began to render: its live updates start there.
    since: i64,
    /// The address asked for.
    here: String,
    sidebar: Sidebar,
}

impl FromRequestParts<App> for Cx {
    type Rejection = WebError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> WebResult<Self> {
        let Ok(lang) = Language::from_request_parts(parts, app).await;
        let Ok(sidebar) = Sidebar::from_request_parts(parts, app).await;
        let here = parts.uri.path_and_query().map(ToString::to_string);
        let session = Session::from_request_parts(parts, app).await?;
        let Path(mut path) = parts
            .extract::<Path<HashMap<String, String>>>()
            .await
            .map_err(|_| Error::NotFound("page"))?;
        let slug = path.remove("ws").ok_or(Error::NotFound("page"))?;
        let here = here.unwrap_or_default();
        Ok(Self::open(app, lang, session, slug, here, sidebar).await?)
    }
}

impl Cx {
    /// For a page of the workspace `slug` that is at `here`.
    pub(super) async fn open(
        app: &App,
        lang: Language,
        session: Session,
        slug: String,
        here: String,
        sidebar: Sidebar,
    ) -> Result<Self, Error> {
        let actor = session.actor.clone();
        let (access, workspaces, since) = app
            .call(move |app| {
                let since = events::latest_id(app, &actor, &slug)?;
                let access = workspaces::get(app, &actor, &slug)?;
                app.usage().visit(&access.workspace.id);
                let all = PageRequest {
                    limit: Some(100),
                    cursor: None,
                };
                let workspaces = workspaces::list(app, &actor, &all)?;
                Ok((access, workspaces, since))
            })
            .await?;
        Ok(Self {
            lang,
            here,
            sidebar,
            session,
            access,
            workspaces: workspaces
                .items
                .into_iter()
                .map(|workspace| (workspace.slug, workspace.name))
                .collect(),
            since,
        })
    }

    pub fn slug(&self) -> &str {
        &self.access.workspace.slug
    }

    /// A path under this workspace: `cx.path("board")` is `/w/casa/board`.
    pub fn path(&self, rest: &str) -> String {
        format!("/w/{}/{rest}", self.slug())
    }

    /// The full page: the navigation around `content`, following the workspace's events.
    pub fn page(&self, title: &str, current: Nav, content: Html) -> Html {
        let workspace = &self.access.workspace;
        let mine = activity::path_of(self.slug(), &self.session.user.id);
        let shell = Shell {
            lang: self.lang,
            workspace: (&workspace.slug, &workspace.name),
            workspaces: &self.workspaces,
            user: &self.session.user.display_name,
            is_admin: self.session.user.is_admin,
            user_href: &mine,
            csrf: &self.session.csrf,
            current,
            here: &self.here,
            collapsed: self.sidebar.collapsed,
            toggled: self.sidebar.used,
        };
        document(
            Document {
                events: Some(format!("{}?since={}", self.path("events"), self.since)),
                ..Document::new(self.lang, &format!("{title} · {}", workspace.name))
            },
            html! {
                a.skip href="#main" { (say!(self.lang, shell::skip_to_content)) }
                div.app.narrow[self.sidebar.collapsed] {
                    (navigation(&shell))
                    main #main { (content) }
                }
            },
        )
    }
}

/// A form posted by a logged-in person, its CSRF token checked. Take it last in a handler.
pub struct CsrfForm<T>(pub T);

impl<T: DeserializeOwned> FromRequest<App> for CsrfForm<T> {
    type Rejection = WebError;

    async fn from_request(request: Request, app: &App) -> WebResult<Self> {
        let jar = CookieJar::from_headers(request.headers());
        let cookie = jar.get(COOKIE).ok_or(Error::Unauthenticated)?;
        let RawForm(body) = RawForm::from_request(request, app)
            .await
            .map_err(|rejection| Error::BadRequest(rejection.body_text()))?;
        Ok(Self(parse_form(&body, cookie.value())?))
    }
}
