//! How somebody keeps the sidebar: as wide as its words, or collapsed to its icons.

use std::convert::Infallible;

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::middleware::Next;
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::{Router, routing::post};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::SameSite;
use serde::Deserialize;

use super::login::{cookie, local_path};
use super::{CsrfForm, WebResult};
use crate::App;

const COOKIE: &str = "feedme_sidebar";
const COLLAPSED: &str = "collapsed";
/// For the one page that comes after the button: it was loaded again, and leaves the focus where it was.
const USED_COOKIE: &str = "feedme_sidebar_used";
/// Of the pages that have a sidebar.
const USED_PATH: &str = "/w/";

pub fn router() -> Router<App> {
    Router::new().route("/workspaces/sidebar", post(choose))
}

#[derive(Clone, Copy)]
pub struct Sidebar {
    pub collapsed: bool,
    /// Its button is what brought this page.
    pub used: bool,
}

impl Sidebar {
    pub(super) fn of(jar: &CookieJar) -> Self {
        let collapsed = jar
            .get(COOKIE)
            .is_some_and(|kept| kept.value() == COLLAPSED);
        let used = jar.get(USED_COOKIE).is_some();
        Self { collapsed, used }
    }
}

impl<S: Sync> FromRequestParts<S> for Sidebar {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self::of(&CookieJar::from_headers(&parts.headers)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kept {
    Collapsed,
    Expanded,
}

#[derive(Deserialize)]
struct Choice {
    sidebar: Kept,
    /// Where the person was.
    #[serde(default)]
    next: String,
}

async fn choose(
    State(app): State<App>,
    CsrfForm(Choice { sidebar, next }): CsrfForm<Choice>,
) -> WebResult<Response> {
    let value = match sidebar {
        Kept::Collapsed => COLLAPSED,
        Kept::Expanded => "expanded",
    };
    let mut kept = cookie(&app, COOKIE, value.into(), "/", SameSite::Lax);
    kept.set_max_age(time::Duration::days(365));
    let mut used = cookie(&app, USED_COOKIE, "1".into(), USED_PATH, SameSite::Lax);
    used.set_max_age(time::Duration::minutes(1));
    let set = [kept, used].map(|cookie| (header::SET_COOKIE, cookie.to_string()));
    // live.js puts the focus in a draft when the page says that it comes from itself (`drafts`), as it does after
    // choosing a language. Here it stays on the button.
    let unsaid = [(header::REFERRER_POLICY, "no-referrer")];
    Ok((AppendHeaders(set), unsaid, Redirect::to(local_path(&next))).into_response())
}

/// The first answer after the button is the page it brought: the next one is an ordinary page.
pub async fn forget_use(headers: HeaderMap, request: Request, next: Next) -> Response {
    let used = Sidebar::of(&CookieJar::from_headers(&headers)).used
        && request.uri().path().starts_with(USED_PATH);
    let mut response = next.run(request).await;
    if used {
        let gone = format!("{USED_COOKIE}=; Path={USED_PATH}; Max-Age=0");
        if let Ok(gone) = HeaderValue::from_str(&gone) {
            response.headers_mut().append(header::SET_COOKIE, gone);
        }
    }
    response
}
