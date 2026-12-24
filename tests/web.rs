mod common;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use common::{PASSWORD, World, text};
use feedme::page::PageRequest;
use feedme::service::board::cards::{self, NewCard};
use feedme::service::board::comments;
use feedme::service::{Role, agents, workspaces};

/// A browser, as far as cookies and forms go.
struct Browser<'w> {
    world: &'w World,
    cookies: Vec<(String, String)>,
    /// What it says of where a request comes from. Nothing over plain HTTP.
    site: Option<&'static str>,
}

impl<'w> Browser<'w> {
    fn new(world: &'w World) -> Self {
        let cookies = Vec::new();
        Self {
            world,
            cookies,
            site: Some("same-origin"),
        }
    }

    async fn request(&mut self, method: &str, path: &str, form: &[(&str, &str)]) -> Response<Body> {
        let cookies: Vec<String> = self
            .cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut request = Request::builder().method(method).uri(path);
        if let Some(site) = self.site {
            request = request.header("sec-fetch-site", site);
        }
        let request = request
            .header(header::COOKIE, cookies.join("; "))
            .header(header::ACCEPT_LANGUAGE, "pt-BR")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(serde_urlencoded::to_string(form).unwrap()))
            .unwrap();
        let response = self.world.send(request).await;
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            let cookie = cookie.to_str().unwrap();
            // The one that the script reads: which draft was posted, and nothing of what it said.
            assert!(
                cookie.contains("HttpOnly")
                    || cookie.contains("Max-Age=0")
                    || cookie.starts_with("feedme_posted=draft:"),
                "{cookie}"
            );
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            self.cookies.retain(|(known, _)| known != name);
            if !value.is_empty() {
                self.cookies.push((name.into(), value.into()));
            }
        }
        response
    }

    async fn get(&mut self, path: &str) -> (StatusCode, String) {
        let response = self.request("GET", path, &[]).await;
        (response.status(), text(response).await)
    }

    fn forget_session(&mut self) {
        self.cookies.retain(|(name, _)| name != "feedme_session");
    }

    async fn log_in(&mut self, username: &str, password: &str, next: &str) -> Response<Body> {
        let (_, page) = self.get("/login").await;
        let csrf = csrf(&page);
        let form = [
            ("csrf", csrf.as_str()),
            ("username", username),
            ("password", password),
            ("next", next),
        ];
        self.request("POST", "/login", &form).await
    }
}

fn csrf(page: &str) -> String {
    let (_, rest) = page
        .split_once("name=\"csrf\" value=\"")
        .expect("a CSRF field");
    rest.split_once('"').unwrap().0.to_owned()
}

fn location(response: &Response<Body>) -> &str {
    response.headers()[header::LOCATION].to_str().unwrap()
}

#[tokio::test]
async fn logs_in_and_out() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    let asked = browser.request("GET", "/w/casa/search?q=a", &[]).await;
    assert_eq!(location(&asked), "/login?next=%2Fw%2Fcasa%2Fsearch%3Fq%3Da");

    let wrong = browser.log_in("ana", "wrong", "/").await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let entered = browser.log_in("Ana", PASSWORD, "/w/casa/search?q=a").await;
    assert_eq!(entered.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&entered), "/w/casa/search?q=a");
    let set = entered.headers().get_all(header::SET_COOKIE);
    let set: Vec<&str> = set.iter().map(|cookie| cookie.to_str().unwrap()).collect();
    let [cookie, device] = set[..] else {
        panic!("{set:?}")
    };
    assert!(cookie.starts_with("feedme_session=") && device.starts_with("feedme_device="));
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
        "{cookie}"
    );
    assert!(cookie.contains("Max-Age=2592000"), "{cookie}");

    let (status, page) = browser.get("/w/casa/board").await;
    assert_eq!(status, StatusCode::OK);
    let kept = browser.cookies.clone();
    let out = browser
        .request("POST", "/logout", &[("csrf", &csrf(&page))])
        .await;
    assert_eq!(location(&out), "/login");
    // The session is gone, not only its cookie.
    browser.cookies = kept;
    assert_eq!(browser.get("/w/casa/board").await.0, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn forms_need_their_token() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    let login = [("csrf", "x"), ("username", "ana"), ("password", PASSWORD)];
    // Without a cookie, then with one that the token is not from.
    for _ in 0..2 {
        let refused = browser.request("POST", "/login", &login).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    }
    browser.log_in("ana", PASSWORD, "/").await;
    let refused = browser.request("POST", "/logout", &[("csrf", "x")]).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(browser.get("/w/casa/board").await.0, StatusCode::OK);
}

#[tokio::test]
async fn cross_site_posts_are_refused() {
    let w = World::new();
    let request = Request::post("/login").header("sec-fetch-site", "cross-site");
    let response = w.send(request.body(Body::empty()).unwrap()).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn guessing_is_throttled() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    for _ in 0..5 {
        let wrong = browser.log_in("ana", "wrong", "/").await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    }
    // Even the right password, now.
    let refused = browser.log_in("ana", PASSWORD, "/").await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.headers().contains_key(header::RETRY_AFTER));
    assert_eq!(
        browser.log_in("rui", PASSWORD, "/").await.status(),
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn failed_logins_elsewhere_do_not_reach_a_browser_that_was_here_before() {
    let w = World::new();
    let mut known = Browser::new(&w);
    known.log_in("ana", PASSWORD, "/").await;
    let mut stranger = Browser::new(&w);
    for _ in 0..5 {
        stranger.log_in("ana", "wrong", "/").await;
    }
    // From the same address, both of them.
    let refused = stranger.log_in("ana", PASSWORD, "/").await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    known.forget_session();
    let entered = known.log_in("ana", PASSWORD, "/").await;
    assert_eq!(entered.status(), StatusCode::SEE_OTHER);

    // Being known to one account says nothing to another, and the browser has a limit of its own.
    let device = known
        .cookies
        .iter()
        .find(|(name, _)| name == "feedme_device");
    let device = device.unwrap().clone();
    for _ in 0..5 {
        known.forget_session();
        known.log_in("ana", "wrong", "/").await;
    }
    known.forget_session();
    let refused = known.log_in("ana", PASSWORD, "/").await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    stranger.cookies.push(device);
    for _ in 0..5 {
        stranger.log_in("rui", "wrong", "/").await;
    }
    let refused = stranger.log_in("rui", PASSWORD, "/").await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn pages_show_only_ones_own_workspaces() {
    let w = World::new();
    w.agent("casa", "codex", Role::Member);
    w.agent("loja", "hidden-agent", Role::Member);
    agents::set_role(&w.app, &w.root, "casa", "codex", Role::Viewer).unwrap();
    workspaces::rename(&w.app, &w.root, "casa", "<b>Casa</b>").unwrap();
    let mut browser = Browser::new(&w);
    browser.log_in("ana", PASSWORD, "/").await;

    let (_, picker) = browser.get("/workspaces").await;
    assert!(picker.contains("/w/casa/board") && !picker.contains("loja"));
    for path in [
        "board",
        "wiki",
        "activity",
        "activity/feed",
        "search",
        "events",
    ] {
        let (status, _) = browser.get(&format!("/w/loja/{path}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }

    let (_, activity) = browser.get("/w/casa/activity").await;
    assert!(activity.contains("criou o agente <em><a class=\"who\""));
    assert!(activity.contains(">codex</a></em> como membro"));
    assert!(activity.contains(">codex</a></em> de membro para leitor"));
    assert!(activity.contains("&lt;b&gt;Casa") && !activity.contains("<b>Casa"));
    assert!(activity.contains("data-live=\"/w/casa/activity/feed?oldest="));
    // The live region swaps in exactly what the page rendered.
    let (_, feed) = browser.get("/w/casa/activity/feed").await;
    assert!(feed.starts_with("<ol") && activity.contains(&feed));

    let (_, found) = browser.get("/w/casa/search?q=cod").await;
    assert!(found.contains("codex"));
    let (_, nothing) = browser.get("/w/casa/search?q=hidden").await;
    assert!(nothing.contains("Nada encontrado"));
}

/// The button of the sidebar, up to its icon.
fn fold(page: &str) -> &str {
    let (_, form) = page.split_once("<form class=\"fold\"").unwrap();
    let (_, button) = form.split_once("<button").unwrap();
    button.split_once('>').unwrap().0
}

#[tokio::test]
async fn the_sidebar_stays_as_it_was_left() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    browser.log_in("ana", PASSWORD, "/").await;
    let address = "/workspaces/sidebar";
    let here = "/w/casa/search?q=a&kind=card";
    let names = ["Board", "Wiki", "Atividade", "Agentes", "Buscar", "Sair"];

    let (_, page) = browser.get(here).await;
    assert!(page.contains("<div class=\"app\">"));
    assert!(page.contains("name=\"next\" value=\"/w/casa/search?q=a&amp;kind=card\""));
    let button = fold(&page);
    assert!(button.contains("value=\"collapsed\" aria-expanded=\"true\""));
    assert!(!button.contains("autofocus"));
    assert!(page.contains("</svg>Recolher menu</button>"));
    for name in names {
        assert!(!page.contains(&format!("title=\"{name}\"")), "{name}");
    }

    let token = csrf(&page);
    let form = [("csrf", &*token), ("sidebar", "collapsed"), ("next", here)];
    let chosen = browser.request("POST", address, &form).await;
    assert_eq!(chosen.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&chosen), here);
    // Or live.js would take the focus from the button, to a comment being written.
    assert_eq!(chosen.headers()[header::REFERRER_POLICY], "no-referrer");
    let set = chosen.headers()[header::SET_COOKIE].to_str().unwrap();
    for part in [
        "feedme_sidebar=collapsed",
        "HttpOnly",
        "SameSite=Lax",
        "Path=/",
        "Max-Age=31536000",
    ] {
        assert!(set.contains(part), "{part} in {set}");
    }

    // The page that comes back has the focus on the button; those after it only the sidebar as it is.
    for (path, focus) in [(here, true), (here, false), ("/w/casa/board", false)] {
        let (_, page) = browser.get(path).await;
        assert!(page.contains("<div class=\"app narrow\">"), "{path}");
        let button = fold(&page);
        assert!(button.contains("value=\"expanded\" aria-expanded=\"false\""));
        assert!(button.contains("title=\"Expandir menu\""));
        assert_eq!(button.contains("autofocus"), focus, "{path}");
        // Every name is still there, and shows on hover.
        for name in names {
            assert!(page.contains(&format!("title=\"{name}\"")), "{name}");
            assert!(page.contains(&format!("</svg>{name}</")), "{name}");
        }
    }

    // It outlives the session.
    let out = [("csrf", &*token)];
    browser.request("POST", "/logout", &out).await;
    browser.log_in("ana", PASSWORD, "/").await;
    let (_, page) = browser.get("/w/casa/board").await;
    assert!(page.contains("<div class=\"app narrow\">"));

    let token = csrf(&page);
    let back = "/w/casa/board";
    let form = [("csrf", &*token), ("sidebar", "expanded"), ("next", back)];
    let chosen = browser.request("POST", address, &form).await;
    assert_eq!(location(&chosen), back);
    let (_, page) = browser.get(back).await;
    assert!(page.contains("<div class=\"app\">"));
    assert!(fold(&page).contains("aria-expanded=\"true\" autofocus"));
}

#[tokio::test]
async fn the_form_of_the_sidebar_is_checked() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    browser.log_in("ana", PASSWORD, "/").await;
    let (_, page) = browser.get("/w/casa/board").await;
    let token = csrf(&page);
    let address = "/workspaces/sidebar";

    for next in [
        "//evil.example",
        "https://evil.example/",
        "/\\evil.example",
        "",
    ] {
        let form = [("csrf", &*token), ("sidebar", "expanded"), ("next", next)];
        let elsewhere = browser.request("POST", address, &form).await;
        assert_eq!(location(&elsewhere), "/", "{next}");
    }

    let (ours, elsewhere) = (Some("same-origin"), Some("cross-site"));
    let known = browser.cookies.clone();
    for (cookies, site, token, sidebar, status) in [
        (&known, ours, "x", "collapsed", StatusCode::FORBIDDEN),
        (&known, ours, &*token, "hidden", StatusCode::BAD_REQUEST),
        (
            &known,
            elsewhere,
            &*token,
            "collapsed",
            StatusCode::FORBIDDEN,
        ),
        // Whoever has no session is asked to log in.
        (&vec![], ours, &*token, "collapsed", StatusCode::SEE_OTHER),
    ] {
        (browser.cookies, browser.site) = (cookies.clone(), site);
        let form = [("csrf", token), ("sidebar", sidebar), ("next", "/")];
        let refused = browser.request("POST", address, &form).await;
        assert_eq!(refused.status(), status, "{token} {sidebar}");
        assert!(!refused.headers().contains_key(header::SET_COOKIE));
        if status == StatusCode::SEE_OTHER {
            assert!(location(&refused).starts_with("/login"));
        }
    }
}

#[tokio::test]
async fn design_and_assets_need_no_login() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    for path in [
        "/design",
        "/design?theme=dark",
        "/assets/app.css",
        "/assets/live.js",
        "/assets/images.js",
        "/assets/rich.css",
        "/assets/view.css",
        "/assets/view.js",
        "/assets/viewer.html",
        "/assets/draw.js",
        "/assets/mermaid.js",
        "/assets/favicon.svg",
        "/healthz",
    ] {
        let response = browser.request("GET", path, &[]).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert!(
            response
                .headers()
                .contains_key(header::CONTENT_SECURITY_POLICY)
        );
    }
    assert_eq!(browser.get("/nothing").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn nothing_is_for_search_engines() {
    let w = World::new();
    let mut browser = Browser::new(&w);
    // The login page, where strangers and crawlers end up, a redirect to it, and what is not there.
    for path in ["/login", "/", "/design", "/assets/app.css", "/nothing"] {
        let response = browser.request("GET", path, &[]).await;
        assert_eq!(response.headers()["x-robots-tag"], "noindex", "{path}");
    }
}

// ---- Comments that are not lost ----

const CARD: &str = "/w/casa/cards/CAS-1";
const WRITTEN: &str = "\n<b>Um</b> \"texto\"\r\n</textarea>";

/// What the browser has in a field of the page, as the parser would read it.
fn field(page: &str, start: &str, end: &str) -> Option<String> {
    let (_, rest) = page.split_once(start)?;
    let raw = rest.split_once(end)?.0;
    let read = raw.replace("&lt;", "<").replace("&gt;", ">");
    Some(read.replace("&quot;", "\"").replace("&amp;", "&"))
}

fn hidden(page: &str, name: &str) -> Option<String> {
    field(page, &format!("name=\"{name}\" value=\""), "\"")
}

/// The text in the comment's box, without the line break that the parser drops.
fn boxed(page: &str) -> Option<String> {
    let (_, rest) = page.split_once("<textarea")?;
    field(rest, ">\n", "</textarea>")
}

fn in_its_box(page: &str) -> bool {
    boxed(page).as_deref() == Some(&*WRITTEN.replace("\r\n", "\n"))
        && page.contains("role=\"status\">Você saiu desta página")
}

fn count(w: &World) -> usize {
    let all = PageRequest::default();
    comments::list(&w.app, &w.ana, "casa", "CAS-1", &all)
        .unwrap()
        .items
        .len()
}

fn with_card() -> World {
    let w = World::new();
    let new = NewCard {
        title: "Card".into(),
        ..NewCard::default()
    };
    cards::create(&w.app, &w.ana, "casa", new).unwrap();
    w
}

/// The session ends while `browser` writes at `path`, and it posts: the page that answers.
async fn post_too_late(browser: &mut Browser<'_>, path: &str) -> (StatusCode, String) {
    let (_, page) = browser.get(path).await;
    assert!(page.contains("role=\"status\" hidden>Você saiu"));
    let (_, form) = page.split_once("class=\"comment-form\"").unwrap();
    let (token, author) = (csrf(form), hidden(form, "author").unwrap());
    browser
        .world
        .raw()
        .execute("DELETE FROM sessions", [])
        .unwrap();
    let form = [
        ("csrf", token.as_str()),
        ("author", &author),
        ("body", WRITTEN),
    ];
    let response = browser.request("POST", path, &form).await;
    assert!(
        response
            .headers()
            .get(header::LOCATION)
            .is_none_or(|to| !to.to_str().unwrap().contains("texto"))
    );
    (response.status(), text(response).await)
}

/// Sends the login form as `page` has it.
async fn log_in_from(
    browser: &mut Browser<'_>,
    page: &str,
    username: &str,
    password: &str,
) -> Response<Body> {
    let [token, next, author, body] =
        ["csrf", "next", "author", "body"].map(|name| hidden(page, name).unwrap());
    let form = [
        ("csrf", token.as_str()),
        ("next", &next),
        ("author", &author),
        ("body", &body),
        ("username", username),
        ("password", password),
    ];
    browser.request("POST", "/login", &form).await
}

#[tokio::test]
async fn a_comment_survives_the_end_of_the_session() {
    let w = with_card();
    let comment = comments::create(&w.app, &w.ana, "casa", "CAS-1", "oi".into()).unwrap();
    let edit = format!("{CARD}/comments/{}/edit", comment.id);
    for path in [CARD, &edit] {
        let mut ana = Browser::new(&w);
        ana.log_in("ana", PASSWORD, "/").await;
        let (status, page) = post_too_late(&mut ana, path).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(page.contains("Sua sessão terminou antes"));
        assert_eq!(hidden(&page, "next").as_deref(), Some(path));

        // A wrong password, and a login form that expired meanwhile, keep it too.
        let wrong = log_in_from(&mut ana, &page, "ana", "wrong").await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        let page = text(wrong).await;
        let known = std::mem::take(&mut ana.cookies);
        let expired = log_in_from(&mut ana, &page, "ana", PASSWORD).await;
        assert_eq!(expired.status(), StatusCode::FORBIDDEN);
        assert_ne!(ana.cookies, known);
        let page = text(expired).await;

        let entered = log_in_from(&mut ana, &page, "ana", PASSWORD).await;
        assert_eq!(entered.status(), StatusCode::OK);
        let page = text(entered).await;
        assert!(in_its_box(&page), "{page}");
        assert!(page.contains(&format!("method=\"post\" action=\"{path}\"")));
        // Nothing was posted for them, and now it can be.
        assert_eq!(count(&w), 1);
        assert_eq!(ana.get(path).await.0, StatusCode::OK);
    }
}

#[tokio::test]
async fn an_unsent_comment_is_only_for_who_wrote_it() {
    let w = with_card();
    let mut browser = Browser::new(&w);
    browser.log_in("ana", PASSWORD, "/").await;
    let (_, page) = post_too_late(&mut browser, CARD).await;
    let entered = log_in_from(&mut browser, &page, "root", PASSWORD).await;
    assert_eq!(location(&entered), CARD);
    let (_, page) = browser.get(CARD).await;
    assert_eq!(boxed(&page).as_deref(), Some(""));

    // Not known to come from our own page: it may be another site's words.
    let mut browser = Browser::new(&w);
    browser.site = None;
    browser.log_in("ana", PASSWORD, "/").await;
    let (status, page) = post_too_late(&mut browser, CARD).await;
    assert_eq!(
        (status, page.contains("texto")),
        (StatusCode::SEE_OTHER, false)
    );
}

#[tokio::test]
async fn a_form_from_an_earlier_session_is_shown_again() {
    let w = with_card();
    let mut ana = Browser::new(&w);
    ana.log_in("ana", PASSWORD, "/").await;
    let (_, page) = ana.get(CARD).await;
    let author = hidden(&page, "author").unwrap();
    let form = |token: &str, author: &str| {
        [("csrf", token), ("author", author), ("body", WRITTEN)]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
    };
    let mut send = async |token: &str, author: &str| {
        let form = form(token, author);
        let form = form.each_ref().map(|(name, value)| (&**name, &**value));
        let response = ana.request("POST", CARD, &form).await;
        (response.status(), text(response).await)
    };
    let (status, page) = send("of another session", &author).await;
    assert_eq!(status, StatusCode::OK);
    assert!(in_its_box(&page));
    assert_eq!(count(&w), 0);
    // The form of somebody else.
    let refused = send("of another session", "somebody").await.0;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    assert_eq!(send(&csrf(&page), &author).await.0, StatusCode::SEE_OTHER);
    assert_eq!(count(&w), 1);
}

#[tokio::test]
async fn people_correct_their_own_comments() {
    let w = with_card();
    let bot = w.agent("casa", "bot", Role::Member).actor;
    let create = |actor, body: &str| {
        let comment = comments::create(&w.app, actor, "casa", "CAS-1", body.into());
        comment.unwrap().id
    };
    let (own, other) = (create(&w.ana, "\nerado"), create(&bot, "do bot"));
    let edit = |id: &str| format!("{CARD}/comments/{id}/edit");

    let mut ana = Browser::new(&w);
    ana.log_in("ana", PASSWORD, "/").await;
    for path in [CARD.to_owned(), format!("{CARD}/content")] {
        let (_, page) = ana.get(&path).await;
        assert!(page.contains(&edit(&own)) && !page.contains(&edit(&other)));
    }
    let (_, page) = ana.get(&edit(&own)).await;
    assert_eq!(boxed(&page).as_deref(), Some("\nerado"));
    assert!(!page.contains("data-edited"));
    let (_, form) = page.split_once("class=\"comment-form\"").unwrap();
    let form = [
        ("csrf", &*csrf(form)),
        ("author", &*hidden(form, "author").unwrap()),
        ("body", "certo\r\nagora"),
    ];
    let saved = ana.request("POST", &edit(&own), &form).await;
    assert_eq!(location(&saved), format!("{CARD}#comment-{own}"));
    let list = comments::list(&w.app, &bot, "casa", "CAS-1", &PageRequest::default());
    let list = list.unwrap().items;
    let edited = list.iter().find(|comment| comment.id == own).unwrap();
    assert_eq!(edited.body, "certo\nagora");
    // A draft in the browser is held to the text that it was made from.
    let version = format!("data-edited=\"{}\"", edited.edited_at.unwrap().rfc3339());
    assert!(ana.get(&edit(&own)).await.1.contains(&version));

    // Not somebody else's comment, not as a viewer, not from outside.
    for method in ["GET", "POST"] {
        let refused = ana.request(method, &edit(&other), &form).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let unknown = ana.request(method, &edit("nothing"), &form).await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    }
    for (username, status) in [
        ("rui", StatusCode::FORBIDDEN),
        ("outsider", StatusCode::NOT_FOUND),
    ] {
        let mut browser = Browser::new(&w);
        browser.log_in(username, PASSWORD, "/").await;
        assert_eq!(browser.get(&edit(&own)).await.0, status, "{username}");
    }
}
