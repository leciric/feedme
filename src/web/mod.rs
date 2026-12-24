//! The web UI, for people: server-rendered pages behind a session cookie. It reads; its only
//! writes are logging in and out, commenting (with images, which are attached to the card, and correcting
//! that), reports of abuse, cookies with the language and the state of the sidebar, and what admins manage: boards
//! and columns, agents and their tokens. What the instance's admins do about abuse is under /admin.

mod activity;
mod admin;
mod admin_overview;
mod agents;
mod assets;
mod board;
mod board_settings;
mod comments;
mod connect;
mod design;
mod error;
mod files;
mod language;
mod live;
mod login;
mod report;
mod search;
mod session;
mod sidebar;
mod wiki;
mod workspaces;

use axum::extract::Request;
use axum::http::Method;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Router, routing::get};

use crate::{App, Error};
pub use error::{WebError, WebResult};
pub use session::{CsrfForm, Cx, Session};

pub fn router() -> Router<App> {
    Router::new()
        .route("/", get(workspaces::home))
        .route("/workspaces", get(workspaces::picker))
        .route("/w/{ws}", get(workspaces::open))
        .merge(admin::router())
        .merge(login::router())
        .merge(language::router())
        .merge(sidebar::router())
        .merge(board::router())
        .merge(board_settings::router())
        .merge(agents::router())
        .merge(comments::router())
        .merge(connect::router())
        .merge(wiki::router())
        .merge(activity::router())
        .merge(search::router())
        .merge(files::router())
        .merge(report::router())
        .merge(live::router())
        .merge(design::router())
        .merge(assets::router())
        .fallback(async || WebError::from(Error::NotFound("page")))
        .layer(middleware::from_fn(same_origin))
        .layer(middleware::from_fn(sidebar::forget_use))
        .layer(middleware::from_fn(error::pages))
}

/// Refuses writes that a browser says come from another site, before any handler. Every form also
/// carries a token (`CsrfForm`), for the browsers that do not say.
async fn same_origin(request: Request, next: Next) -> Response {
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    let site = request.headers().get("sec-fetch-site");
    if !safe && site.is_some_and(|site| site != "same-origin" && site != "none") {
        return WebError::from(Error::Forbidden("cross-site request".into())).into_response();
    }
    next.run(request).await
}
