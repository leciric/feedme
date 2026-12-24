use axum::extract::{Query, RawForm, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Router, http::header};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use maud::{Html, html};
use serde::Deserialize;
use tokio::sync::Semaphore;

use super::comments::{self, Unsent};
use super::session::{COOKIE, csrf_token, parse_form};
use super::sidebar::Sidebar;
use super::workspaces::after_login;
use super::{CsrfForm, Session, WebResult};
use crate::http::client_address;
use crate::service::auth;
use crate::texts::say;
use crate::ui::form::Refused;
use crate::ui::layout::{Document, document};
use crate::ui::login::{login_form, wrong_login};
use crate::ui::shell::language_switch;
use crate::{App, Error, Language};

/// Identifies the browser before it has a session, so that the login form has a CSRF token too.
pub(super) const LOGIN_COOKIE: &str = "feedme_login";

/// Says that somebody logged in here before (`auth::LoggedIn::device`).
pub(super) const DEVICE_COOKIE: &str = "feedme_device";
const DEVICE_DAYS: i64 = 365;

/// Each check takes 19 MiB and a core for a moment: do not let a burst take them all.
pub(super) static PASSWORD_CHECKS: Semaphore = Semaphore::const_new(4);

pub fn router() -> Router<App> {
    Router::new()
        .route("/login", get(show).post(log_in))
        .route("/logout", post(log_out))
}

pub(super) fn cookie(
    app: &App,
    name: &'static str,
    value: String,
    path: &'static str,
    same_site: SameSite,
) -> Cookie<'static> {
    Cookie::build((name, value))
        .path(path)
        .http_only(true)
        .same_site(same_site)
        .secure(app.config().secure_cookies)
        .build()
}

/// A path on this site, or the start page: never a redirect elsewhere.
pub(super) fn local_path(next: &str) -> &str {
    let elsewhere =
        next.starts_with("//") || next.contains(['\\']) || next.contains(char::is_control);
    if next.starts_with('/') && !elsewhere {
        next
    } else {
        "/"
    }
}

fn page(
    lang: Language,
    csrf: &str,
    username: &str,
    next: &str,
    error: Option<Refused>,
    unsent: Option<&Unsent>,
) -> Html {
    let unsent =
        unsent.map(|unsent| (&*unsent.author, &*unsent.body, unsent.lost_images.is_some()));
    let form = login_form(lang, csrf, username, next, error, unsent);
    let query = serde_urlencoded::to_string([("next", next)]).unwrap_or_default();
    document(
        Document::new(lang, say!(lang, login::log_in)),
        html! {
            main.single {
                div { (form) (language_switch(lang, csrf, &format!("/login?{query}"))) }
            }
        },
    )
}

#[derive(Deserialize)]
struct Next {
    #[serde(default)]
    next: String,
}

/// The form, with the cookie its token derives from.
pub(super) fn fresh_form(
    lang: Language,
    app: &App,
    jar: CookieJar,
    username: &str,
    next: &str,
    error: Option<Refused>,
    unsent: Option<&Unsent>,
) -> WebResult<(CookieJar, Html)> {
    let secret = match jar.get(LOGIN_COOKIE) {
        Some(cookie) => cookie.value().to_owned(),
        None => auth::new_secret()?,
    };
    let markup = page(lang, &csrf_token(&secret), username, next, error, unsent);
    let jar = jar.add(cookie(
        app,
        LOGIN_COOKIE,
        secret,
        "/login",
        SameSite::Strict,
    ));
    Ok((jar, markup))
}

async fn show(
    lang: Language,
    State(app): State<App>,
    session: Result<Session, super::WebError>,
    jar: CookieJar,
    Query(Next { next }): Query<Next>,
) -> WebResult<Response> {
    if session.is_ok() {
        return Ok(Redirect::to(local_path(&next)).into_response());
    }
    Ok(fresh_form(lang, &app, jar, "", &next, None, None)?.into_response())
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
    #[serde(default)]
    next: String,
    #[serde(flatten)]
    unsent: Option<Unsent>,
}

async fn log_in(
    lang: Language,
    State(app): State<App>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    RawForm(body): RawForm,
) -> WebResult<Response> {
    let secret = jar
        .get(LOGIN_COOKIE)
        .map(|cookie| cookie.value().to_owned());
    let login: Login = match parse_form(&body, secret.as_deref().unwrap_or_default()) {
        Ok(login) if secret.is_some() => login,
        Err(error @ Error::BadRequest(_)) => return Err(error.into()),
        // The cookie went away while the form was open, or this is not our form.
        _ => {
            let error = Some(Refused {
                message: say!(lang, login::form_expired_try_again),
                field: None,
            });
            // What it carried still counts, when the browser says that it is ours.
            let (next, unsent) = comments::is_ours(&headers)
                .then(|| serde_urlencoded::from_bytes::<Login>(&body).ok())
                .flatten()
                .map_or_else(Default::default, |login| (login.next, login.unsent));
            let form = fresh_form(lang, &app, jar, "", &next, error, unsent.as_ref())?;
            return Ok((StatusCode::FORBIDDEN, form).into_response());
        }
    };

    let client = client_address(&app, &headers, &extensions);
    let Login {
        username,
        password,
        next,
        unsent,
    } = login;
    let permit = PASSWORD_CHECKS.acquire().await;
    let device = jar
        .get(DEVICE_COOKIE)
        .map(|cookie| cookie.value().to_owned());
    let opened = {
        let username = username.clone();
        let next = local_path(&next).to_owned();
        app.call(move |app| {
            let opened = auth::log_in_from(app, &username, &password, &client, device.as_deref())?;
            let session = auth::Credential::Session(opened.session.clone());
            let actor = auth::authenticate(app, &session)?;
            Ok((opened, after_login(app, &actor, &next)?))
        })
        .await
    };
    drop(permit);

    let (status, error, field, retry_after) = match opened {
        Ok((auth::LoggedIn { session, device }, to)) => {
            let written = match &unsent {
                Some(unsent) => {
                    let (secret, next) = (session.clone(), local_path(&next));
                    comments::resume(&app, lang, secret, next, unsent, Sidebar::of(&jar)).await
                }
                None => None,
            };
            let mut session = cookie(&app, COOKIE, session, "/", SameSite::Lax);
            session.set_max_age(time::Duration::days(auth::SESSION_DAYS));
            let mut device = cookie(&app, DEVICE_COOKIE, device, "/", SameSite::Lax);
            device.set_max_age(time::Duration::days(DEVICE_DAYS));
            // Not through the jar, which has no order: the same login gets the same answer.
            let set = [session, device].map(|cookie| (header::SET_COOKIE, cookie.to_string()));
            let set = AppendHeaders(set);
            return Ok(match written {
                Some(page) => (set, page).into_response(),
                None => (set, Redirect::to(&to)).into_response(),
            });
        }
        Err(Error::Unauthenticated) => {
            let wrong = wrong_login(lang);
            (
                StatusCode::UNAUTHORIZED,
                wrong.message.to_owned(),
                wrong.field,
                None,
            )
        }
        Err(Error::RateLimited { retry_after }) => (
            StatusCode::TOO_MANY_REQUESTS,
            {
                let minutes = retry_after.div_ceil(60);
                say!(lang, login::too_many_attempts_try_again, minutes = minutes)
            },
            None,
            Some([(header::RETRY_AFTER, retry_after)]),
        ),
        // Of who is suspended too: a page of its own says why.
        Err(error) => return Err(error.into()),
    };
    let form = fresh_form(
        lang,
        &app,
        jar,
        &username,
        &next,
        Some(Refused {
            message: &error,
            field,
        }),
        unsent.as_ref(),
    )?;
    Ok((status, retry_after, form).into_response())
}

#[derive(Deserialize)]
struct Empty {}

async fn log_out(
    State(app): State<App>,
    jar: CookieJar,
    CsrfForm(Empty {}): CsrfForm<Empty>,
) -> WebResult<Response> {
    if let Some(session) = jar.get(COOKIE).map(|cookie| cookie.value().to_owned()) {
        app.call(move |app| auth::log_out(app, &session)).await?;
    }
    let jar = jar.remove(Cookie::build(COOKIE).path("/"));
    Ok((jar, Redirect::to("/login")).into_response())
}

#[cfg(test)]
mod tests {
    use super::local_path;

    #[test]
    fn never_redirects_elsewhere() {
        assert_eq!(local_path("/w/casa/board?x=1"), "/w/casa/board?x=1");
        for next in [
            "",
            "//evil.example",
            "https://evil.example",
            "/\\evil",
            "/\t/evil",
        ] {
            assert_eq!(local_path(next), "/", "{next:?}");
        }
    }
}
