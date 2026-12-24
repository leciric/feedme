//! assets/live.js in a real browser: what people would lose if it broke. Each of these did break once, or nearly.
//!
//! They need Chrome or Chromium and its ChromeDriver, so a plain `cargo test` leaves them out:
//!
//!     cargo test --test browser -- --ignored
//!
//! ChromeDriver is the one in CHROMEWEBDRIVER, where GitHub's runners say theirs is, or else on the PATH. It is
//! driven over HTTP, with nothing in between. Waits are for something to happen, never for a time.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{PASSWORD, World};
use feedme::service::board::cards;
use feedme::service::{Actor, Role, auth};
use serde_json::{Value, json};
use tokio::runtime::Runtime;

const PATIENCE: Duration = Duration::from_secs(15);
/// How WebDriver names an element in JSON.
const ELEMENT: &str = "element-6066-11e4-a52e-4f735466cecf";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn client() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .new_agent()
}

// ---- feedme, with an agent at work ----

struct Site {
    w: World,
    /// Dropping it drops every connection, as a server that ends does.
    runtime: Option<Runtime>,
    address: SocketAddr,
    agent_id: String,
    token: String,
    client: ureq::Agent,
}

impl Site {
    fn new() -> Self {
        let w = World::new();
        let agent = w.agent("casa", "codex", Role::Member);
        let mut site = Self {
            w,
            runtime: None,
            address: "127.0.0.1:0".parse().unwrap(),
            agent_id: agent.id,
            token: agent.token,
            client: client(),
        };
        site.start();
        site
    }

    fn start(&mut self) {
        let runtime = Runtime::new().unwrap();
        let listener = runtime.block_on(async {
            let start = Instant::now();
            loop {
                match tokio::net::TcpListener::bind(self.address).await {
                    Ok(listener) => break listener,
                    // Its connections from before may take a moment to go.
                    Err(e) if start.elapsed() > PATIENCE => panic!("{e}"),
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        });
        self.address = listener.local_addr().unwrap();
        let service = self.w.router();
        let service = service.into_make_service_with_connect_info::<SocketAddr>();
        runtime.spawn(async move { axum::serve(listener, service).await });
        self.runtime = Some(runtime);
    }

    fn stop(&mut self) {
        self.runtime.take().unwrap().shutdown_background();
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn send(&self, method: &str, path: &str, body: &[u8]) -> Value {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(self.url(&format!("/api/v1/workspaces/casa{path}")))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .body(body)
            .unwrap();
        let mut answer = self.client.run(request).unwrap();
        let text = answer.body_mut().read_to_string().unwrap();
        assert!(answer.status().is_success(), "{method} {path}: {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// What the agent does.
    fn agent(&self, method: &str, path: &str, body: Value) -> Value {
        self.send(method, path, body.to_string().as_bytes())
    }

    /// A new card, by its key and id.
    fn card(&self, title: &str) -> (String, String) {
        let card = self.agent("POST", "/cards", json!({ "title": title }));
        let field = |name: &str| card[name].as_str().unwrap().to_owned();
        (field("key"), field("id"))
    }

    fn comment(&self, card: &str, body: &str) {
        self.agent(
            "POST",
            &format!("/cards/{card}/comments"),
            json!({ "body": body }),
        );
    }
}

// ---- The browser ----

struct Browser {
    driver: Child,
    session: String,
    client: ureq::Agent,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // The driver leaves the browser running if it is only killed.
        let _ = self.client.delete(&self.session).call();
        let _ = self.driver.kill();
        let _ = self.driver.wait();
    }
}

fn chromedriver() -> PathBuf {
    let folder = std::env::var_os("CHROMEWEBDRIVER").map(PathBuf::from);
    folder.unwrap_or_default().join("chromedriver")
}

/// ChromeDriver and its port, unless it ended without one.
fn start_driver() -> Option<(Child, u16)> {
    let mut driver = Command::new(chromedriver())
        .arg("--port=0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("these tests need ChromeDriver: see the top of tests/browser.rs");
    let mut lines = BufReader::new(driver.stdout.take().unwrap()).lines();
    let port = lines.by_ref().map(Result::unwrap).find_map(|line| {
        let (_, port) = line.split_once("started successfully on port ")?;
        port.trim_end_matches('.').parse::<u16>().ok()
    });
    let Some(port) = port else {
        driver.wait().unwrap();
        return None;
    };
    std::thread::spawn(move || lines.for_each(drop));
    Some((driver, port))
}

impl Browser {
    fn new() -> Self {
        // It takes a port that is free in IPv6, and ends if IPv4 has it in use: then another one is.
        let (driver, port) = (0..20)
            .find_map(|_| start_driver())
            .expect("ChromeDriver's port");
        let root = format!("http://127.0.0.1:{port}");
        let options = json!({
            "args": [
                "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage",
                "--window-size=1280,900", "--lang=en-US", "--force-prefers-reduced-motion",
            ],
        });
        let wanted = json!({"capabilities": {"alwaysMatch": {"goog:chromeOptions": options}}});
        let mut browser = Self {
            driver,
            session: String::new(),
            client: client(),
        };
        let new = browser.request("POST", format!("{root}/session"), &wanted);
        let id = new["sessionId"].as_str().unwrap();
        browser.session = format!("{root}/session/{id}");
        browser
    }

    /// Signed in as ana, in English.
    fn of(site: &Site) -> Self {
        Self::signed_in(site, "ana")
    }

    fn signed_in(site: &Site, username: &str) -> Self {
        Self::signed_in_at(site, username, &site.url("/healthz"))
    }

    /// At an address that may have another name for the same server.
    fn signed_in_at(site: &Site, username: &str, healthz: &str) -> Self {
        let browser = Self::new();
        browser.open(healthz);
        let session = auth::log_in(&site.w.app, username, PASSWORD, "test").unwrap();
        let cookie =
            json!({"name": "feedme_session", "value": session, "path": "/", "httpOnly": true});
        browser.post("cookie", &json!({ "cookie": cookie }));
        browser
    }

    fn request(&self, method: &str, url: String, body: &Value) -> Value {
        let request = ureq::http::Request::builder().method(method).uri(&url);
        let request = request.header("Content-Type", "application/json");
        let mut answer = match method {
            "GET" => self.client.run(request.body(()).unwrap()),
            _ => self.client.run(request.body(body.to_string()).unwrap()),
        }
        .unwrap();
        let mut json: Value =
            serde_json::from_str(&answer.body_mut().read_to_string().unwrap()).unwrap();
        assert!(
            answer.status().is_success(),
            "{method} {url} {body}: {json}"
        );
        json["value"].take()
    }

    fn post(&self, path: &str, body: &Value) -> Value {
        self.request("POST", format!("{}/{path}", self.session), body)
    }

    /// Of Chrome's own protocol.
    fn chrome(&self, command: &str, params: Value) -> Value {
        self.post(
            "goog/cdp/execute",
            &json!({ "cmd": command, "params": params }),
        )
    }

    fn open(&self, url: &str) {
        self.post("url", &json!({ "url": url }));
    }

    /// Opens a page, and waits until it follows what happens.
    fn follow(&self, url: &str) {
        self.open(url);
        self.wait(
            "the stream",
            "document.documentElement.dataset.stream === 'on'",
        );
    }

    /// The value of an expression in the page.
    fn see(&self, expression: &str) -> Value {
        let script = format!("return ({expression})");
        self.post("execute/sync", &json!({ "script": script, "args": [] }))
    }

    fn run(&self, statements: &str) {
        self.post("execute/sync", &json!({ "script": statements, "args": [] }));
    }

    fn holds(&self, expression: &str) -> bool {
        self.see(&format!("!!({expression})")) == true
    }

    #[track_caller]
    fn wait(&self, what: &str, expression: &str) {
        self.wait_for(PATIENCE, what, expression);
    }

    #[track_caller]
    fn wait_for(&self, patience: Duration, what: &str, expression: &str) {
        let start = Instant::now();
        while !self.holds(expression) {
            if start.elapsed() > patience {
                let page = self.see("document.body.innerText");
                panic!(
                    "{what} never came: {expression}\n{}",
                    page.as_str().unwrap_or("")
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn find(&self, css: &str) -> String {
        let found = self.post("element", &json!({"using": "css selector", "value": css}));
        found[ELEMENT].as_str().unwrap().to_owned()
    }

    /// With the mouse: refused if something covers it.
    fn click(&self, css: &str) {
        self.post(&format!("element/{}/click", self.find(css)), &json!({}));
    }

    /// Twice, 150 ms apart, as people do when nothing seems to happen.
    fn click_twice(&self, css: &str) {
        let at = json!({ ELEMENT: self.find(css) });
        let (down, up) = (
            json!({"type": "pointerDown", "button": 0}),
            json!({"type": "pointerUp", "button": 0}),
        );
        let clicks = json!([{"type": "pointer", "id": "mouse", "actions": [
            {"type": "pointerMove", "origin": at, "x": 0, "y": 0, "duration": 0},
            down, up, {"type": "pause", "duration": 150}, down, up,
        ]}]);
        self.post("actions", &json!({ "actions": clicks }));
    }

    /// How long each answer takes to come, in milliseconds.
    fn slow(&self, latency: u32) {
        self.chrome("Network.enable", json!({}));
        let conditions = json!({"offline": false, "latency": latency, "downloadThroughput": -1, "uploadThroughput": -1});
        self.chrome("Network.emulateNetworkConditions", conditions);
    }

    fn width(&self, width: u32) {
        let phone = json!({"width": width, "height": 800, "deviceScaleFactor": 1, "mobile": false});
        self.chrome("Emulation.setDeviceMetricsOverride", phone);
    }

    fn type_in(&self, css: &str, text: &str) {
        self.post(
            &format!("element/{}/value", self.find(css)),
            &json!({ "text": text }),
        );
    }

    /// A key, to whatever has the focus.
    fn press(&self, key: &str) {
        let actions = json!([{"type": "key", "id": "keyboard", "actions": [
            {"type": "keyDown", "value": key}, {"type": "keyUp", "value": key},
        ]}]);
        self.post("actions", &json!({ "actions": actions }));
    }

    /// A page that is loaded again is another one: it forgets this.
    fn mark(&self) {
        self.run("window.mark = 'the same page'");
    }

    fn is_marked(&self) -> bool {
        self.holds("window.mark === 'the same page'")
    }
}

const TAB: &str = "\u{E004}";
const ESCAPE: &str = "\u{E00C}";
const END: &str = "\u{E010}";

// ---- Live updates ----

#[test]
#[ignore = "needs ChromeDriver"]
fn a_board_follows_the_agents_and_stays_where_it_was() {
    let site = Site::new();
    for n in 0..12 {
        site.card(&format!("Card {n}"));
    }
    let (key, id) = site.card("Move me");
    let browser = Browser::of(&site);
    // A phone, where a column fills the screen: a swap once took people back to the first one.
    browser.width(390);
    browser.follow(&site.url("/w/casa/board"));
    browser.mark();
    browser.run("const b = document.querySelector('#columns'); b.scrollTo({left: b.scrollWidth, behavior: 'instant'})");
    let scrolled = browser.see("document.querySelector('#columns').scrollLeft");
    assert!(scrolled.as_f64().unwrap() > 100.0, "{scrolled}");

    site.agent("POST", "/cards/claim", json!({ "card": key }));
    browser.wait(
        "the claim",
        &format!("document.querySelector('#card-{id}.working')"),
    );
    site.agent("POST", &format!("/cards/{key}/complete"), json!({}));
    let last = "document.querySelector('.column:last-child')";
    browser.wait(
        "the move",
        &format!("{last}.contains(document.querySelector('#card-{id}'))"),
    );
    assert_eq!(
        browser.see("document.querySelector('#columns').scrollLeft"),
        scrolled
    );
    // Only what is new is shown as new.
    let (_, new) = site.card("Brand new");
    browser.wait(
        "the new card",
        &format!("document.querySelector('#card-{new}.is-new')"),
    );
    assert!(!browser.holds(&format!("document.querySelector('#card-{id}.is-new')")));
    assert!(browser.is_marked(), "the page was loaded again");
}

/// Where the top of an element is on the screen.
fn top_of(browser: &Browser, css: &str) -> f64 {
    let top = browser.see(&format!(
        "document.querySelector('{css}').getBoundingClientRect().top"
    ));
    top.as_f64().unwrap()
}

/// Scrolls until an element is this far from the top of the screen.
fn scroll_to(browser: &Browser, css: &str, top: u32) {
    let by = top_of(browser, css) - f64::from(top);
    browser.run(&format!("scrollBy({{ top: {by}, behavior: 'instant' }})"));
    assert!((top_of(browser, css) - f64::from(top)).abs() < 2.0, "{css}");
}

/// Eight cards, each created, claimed and finished. The last one's id.
fn finish_eight(site: &Site) -> String {
    let mut last = String::new();
    for n in 0..8 {
        let (key, id) = site.card(&format!("Later {n}"));
        site.agent("POST", "/cards/claim", json!({ "card": key }));
        site.agent("POST", &format!("/cards/{key}/complete"), json!({}));
        last = id;
    }
    last
}

#[test]
#[ignore = "needs ChromeDriver"]
fn the_line_being_read_stays_where_it_is() {
    let site = Site::new();
    for n in 0..45 {
        site.card(&format!("Card {n}"));
    }
    let browser = Browser::of(&site);
    // The last one leaves the first fifty meanwhile.
    for line in [20, 44] {
        browser.follow(&site.url("/w/casa/activity"));
        let id = browser.see(&format!(
            "document.querySelectorAll('.activity')[{line}].id"
        ));
        let read = format!("#{}", id.as_str().unwrap());
        browser.run(&format!(
            "document.querySelector('{read}').scrollIntoView({{ block: 'center', behavior: 'instant' }})"
        ));
        let top = top_of(&browser, &read);
        finish_eight(&site);
        browser.wait(
            "all that is new",
            "/completed.*Later 7/.test(document.querySelector('.activity').textContent)",
        );
        let now = top_of(&browser, &read);
        assert!((now - top).abs() < 2.0, "line {line}: from {top} to {now}");
    }
    // Who is at the top is there to see what is new.
    browser.run("scrollTo({ top: 0, behavior: 'instant' })");
    site.card("At the top");
    browser.wait(
        "the new line",
        "document.querySelector('.activity.is-new')?.textContent.includes('At the top')",
    );
    assert_eq!(browser.see("scrollY"), 0);
    assert!(top_of(&browser, ".activity") > 0.0);
}

#[test]
#[ignore = "needs ChromeDriver"]
fn the_card_being_read_stays_where_it_is() {
    let site = Site::new();
    let mut done = Vec::new();
    for n in 0..30 {
        let (key, id) = site.card(&format!("Card {n}"));
        site.agent("POST", "/cards/claim", json!({ "card": key }));
        site.agent("POST", &format!("/cards/{key}/complete"), json!({}));
        done.push(id);
    }
    let read = format!("#card-{}", done[15]);
    let browser = Browser::of(&site);
    let there = |id: &str| format!("document.querySelector('.column:last-child #card-{id}')");
    for width in [1280, 390] {
        browser.width(width);
        browser.follow(&site.url("/w/casa/board"));
        browser.run("const b = document.querySelector('#columns'); b.scrollTo({left: b.scrollWidth, behavior: 'instant'})");
        scroll_to(&browser, &read, 300);
        let last = finish_eight(&site);
        browser.wait("the last card", &there(&last));
        let now = top_of(&browser, &read);
        assert!((now - 300.0).abs() < 2.0, "{width} wide: at {now}");
    }

    // The columns scroll together: of two that change, the one under the pointer is the one being read.
    let mut waiting = Vec::new();
    for n in 0..30 {
        waiting.push(site.card(&format!("Waiting {n}")));
    }
    browser.width(1280);
    browser.follow(&site.url("/w/casa/board"));
    let waits = format!("#card-{}", waiting[15].1);
    for (n, read) in [read, waits].iter().enumerate() {
        scroll_to(&browser, read, 300);
        let at = json!({ ELEMENT: browser.find(read) });
        let to = json!([{"type": "pointer", "id": "mouse", "actions": [
            {"type": "pointerMove", "origin": at, "x": 0, "y": 0, "duration": 0},
        ]}]);
        browser.post("actions", &json!({ "actions": to }));
        let (key, id) = &waiting[n];
        site.agent("POST", "/cards/claim", json!({ "card": key }));
        site.agent("POST", &format!("/cards/{key}/complete"), json!({}));
        browser.wait("the move", &there(id));
        let now = top_of(&browser, read);
        assert!((now - 300.0).abs() < 2.0, "{read}: at {now}");
    }
}

#[test]
#[ignore = "needs ChromeDriver"]
fn the_tree_of_pages_stays_where_it_was_scrolled_to() {
    let site = Site::new();
    let page = |title: &str| {
        site.agent(
            "POST",
            "/pages",
            json!({ "title": title, "body": "text\n\n".repeat(80), "position": 0 }),
        )
    };
    for n in 10..70 {
        page(&format!("Page {n}"));
    }
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/pages/page-10"));
    let read = ".wiki-side a[href$=\"/page-50\"]";
    browser.run(&format!(
        "document.querySelector('{read}').scrollIntoView({{ block: 'center', behavior: 'instant' }})"
    ));
    browser.run("scrollTo({ top: 0, behavior: 'instant' })");
    let top = top_of(&browser, read);
    page("A page before them");
    browser.wait(
        "the new page",
        "document.querySelector('.wiki-side a[href$=\"/a-page-before-them\"]')",
    );
    let now = top_of(&browser, read);
    assert!((now - top).abs() < 2.0, "from {top} to {now}");

    // It is beside the text, which does not move when only the tree changes.
    browser.run("document.querySelector('.wiki-side').scrollTop = 0; scrollTo({ top: 500, behavior: 'instant' })");
    page("Another before them");
    browser.wait(
        "the other page",
        "document.querySelector('.wiki-side a[href$=\"/another-before-them\"]')",
    );
    assert_eq!(browser.see("scrollY"), 500);
}

#[test]
#[ignore = "needs ChromeDriver"]
fn the_keyboard_s_focus_survives_an_update() {
    let site = Site::new();
    // Each comment links to the same agent twice: its avatar, which the keyboard skips, and its name.
    let (key, _) = site.card("Talk");
    for n in 0..3 {
        site.comment(&key, &format!("comment {n}"));
    }
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    let link = "[...document.querySelectorAll('.comment')][1].querySelector('header a[href]:not([tabindex=\"-1\"])')";
    browser.run(&format!(
        "{link}.focus(); window.before = document.activeElement"
    ));
    let place = "document.activeElement.closest('.comment')?.id + document.activeElement.getAttribute('href')
        + document.activeElement.tabIndex";
    let before = browser.see(place);

    site.comment(&key, "one more");
    browser.wait(
        "the comment",
        "document.querySelectorAll('.comment').length === 4",
    );
    assert!(
        !browser.holds("window.before.isConnected"),
        "nothing was swapped"
    );
    assert_eq!(browser.see(place), before);

    // The same on the board, where the next Tab goes on from there.
    let (_, first) = site.card("First");
    let (_, second) = site.card("Second");
    browser.follow(&site.url("/w/casa/board"));
    browser.run(&format!(
        "document.querySelector('#card-{first} a').focus()"
    ));
    let (_, third) = site.card("Third");
    browser.wait(
        "the card",
        &format!("document.querySelector('#card-{third}')"),
    );
    let focused = "document.activeElement.closest('.card')?.id";
    assert_eq!(browser.see(focused), format!("card-{first}"));
    browser.press(TAB);
    assert_eq!(browser.see(focused), format!("card-{second}"));
}

#[test]
#[ignore = "needs ChromeDriver"]
fn an_update_waits_for_who_is_using_what_it_would_replace() {
    let site = Site::new();
    // The boxes of a task list are disabled fields, which once held every update of the page back for ever.
    let text = "Some words to select.\n\n- [x] done\n- [ ] open";
    let card = json!({"title": "Plan", "description": text});
    let card = site.agent("POST", "/cards", card);
    let key = card["key"].as_str().unwrap();
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    assert!(browser.holds("document.querySelector('.card-page input[type=checkbox]:disabled')"));
    let comments = "document.querySelectorAll('.comment').length";
    // The other live part of the page, which the same events change.
    let history = "document.querySelector('[data-live$=\"/history\"]').innerText.split('commented').length - 1";
    site.comment(key, "first");
    browser.wait(
        "the first comment",
        &format!("{comments} === 1 && {history} === 1"),
    );

    // Text being copied is not pulled away.
    browser.run(
        "getSelection().selectAllChildren(
            [...document.querySelectorAll('.card-page p')].find((p) => p.innerText.includes('select')))",
    );
    site.comment(key, "second");
    browser.wait("the history", &format!("{history} === 2"));
    assert_eq!(
        browser.see(comments),
        1,
        "the text was replaced while it was selected"
    );
    assert_eq!(
        browser.see("getSelection().toString().trim()"),
        "Some words to select."
    );
    browser.run("getSelection().removeAllRanges()");
    browser.wait("the second comment", &format!("{comments} === 2"));
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_page_catches_up_after_the_server_was_away() {
    let mut site = Site::new();
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/board"));
    let (_, before) = site.card("Before");
    browser.wait(
        "the first card",
        &format!("document.querySelector('#card-{before}')"),
    );
    browser.mark();

    site.stop();
    browser.wait(
        "the loss",
        "document.documentElement.dataset.stream === 'off'",
    );
    // Nothing else happens after it is back, so that only catching up brings this one.
    let new = json!({"title": "While you were away"});
    let new = serde_json::from_value(new).unwrap();
    let agent = Actor::agent(&site.agent_id);
    let missed = cards::create(&site.w.app, &agent, "casa", new).unwrap().id;
    site.start();
    browser.wait(
        "the missed card",
        &format!("document.querySelector('#card-{missed}')"),
    );
    assert!(browser.is_marked(), "the page was loaded again");
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_page_whose_session_ended_says_so() {
    let site = Site::new();
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/board"));
    browser.run("fetch('/w/casa/board').then(() => { window.ready = true; })");
    browser.wait("an answer", "window.ready");
    site.w.execute("DELETE FROM sessions", []).unwrap();
    // The stream is refused from then on, so no event says that there is something to ask for.
    site.card("Not for you");
    browser.wait("the login page", "location.pathname === '/login'");
}

/// What stands between a browser and feedme, and can go silent: connections that are open then stay open, and
/// nothing comes through them any more. New ones work. So do a firewall that forgets, and a network that was changed.
struct Between {
    address: SocketAddr,
    /// How often it went silent. A connection from before the last time is dead.
    silences: Arc<AtomicUsize>,
}

impl Between {
    fn new(site: &Site) -> Self {
        let (listener, to) = (TcpListener::bind("127.0.0.1:0").unwrap(), site.address);
        let address = listener.local_addr().unwrap();
        let silences = Arc::new(AtomicUsize::new(0));
        let now = Arc::clone(&silences);
        std::thread::spawn(move || {
            for browser in listener.incoming() {
                let (browser, server) = (browser.unwrap(), TcpStream::connect(to).unwrap());
                let born = now.load(Ordering::SeqCst);
                for (mut from, mut to) in [
                    (browser.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, browser),
                ] {
                    let now = Arc::clone(&now);
                    std::thread::spawn(move || {
                        let mut bytes = [0; 8192];
                        while let Ok(count @ 1..) = from.read(&mut bytes) {
                            let dead = now.load(Ordering::SeqCst) != born;
                            if !dead && to.write_all(&bytes[..count]).is_err() {
                                break;
                            }
                        }
                        // Of a dead one, nobody hears that it ended either.
                        if now.load(Ordering::SeqCst) == born {
                            let _ = to.shutdown(Shutdown::Write);
                        } else {
                            std::mem::forget(to);
                        }
                    });
                }
            }
        });
        Self { address, silences }
    }

    fn go_silent(&self) {
        self.silences.fetch_add(1, Ordering::SeqCst);
    }
}

/// The stream's connection dies without a word. The page notices, says so, and shows what it missed.
#[test]
#[ignore = "needs ChromeDriver"]
fn a_page_notices_that_its_connection_went_silent() {
    let site = Site::new();
    let (key, _) = site.card("The old title");
    let between = Between::new(&site);
    let browser = Browser::of(&site);
    // The page's own steps of 10 s are taken by hand, and what it hears is counted.
    let source = "const every = window.setInterval;
        window.setInterval = (what, time, ...more) => {
            if (time === 10000) window.step = what;
            else return every(what, time, ...more);
        };
        window.heard = 0;
        const listen = EventSource.prototype.addEventListener;
        EventSource.prototype.addEventListener = function (type, what) {
            listen.call(this, type, (event) => { if (type === 'ping') window.heard += 1; what(event); });
        };";
    browser.chrome(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": source }),
    );
    browser.follow(&format!("http://{}/w/casa/cards/{key}", between.address));
    browser.mark();
    browser.run(
        "window.said = document.getElementById('said');
        window.states = [];
        new MutationObserver(() => states.push(document.documentElement.dataset.stream))
            .observe(document.documentElement, { attributeFilter: ['data-stream'] });",
    );
    // Quiet is not silent, for as long as the server says that it is there: it does so every 15 s.
    for _ in 0..2 {
        browser.run("window.before = heard; for (let n = 0; n < 4; n += 1) step()");
        browser.wait_for(Duration::from_secs(40), "a ping", "heard > before");
    }
    assert_eq!(browser.see("states"), json!([]));
    assert_eq!(browser.see("said.textContent"), "");

    between.go_silent();
    let path = format!("/cards/{key}");
    site.agent("PATCH", &path, json!({ "title": "The new title" }));
    assert!(browser.holds("document.querySelector('main').innerText.includes('The old title')"));
    browser.run("for (let n = 0; n < 5; n += 1) step(); window.first = said.textContent");
    assert_eq!(browser.see("states[0]"), "off");
    assert!(browser.holds("first && first === document.querySelector('.live .off').textContent"));
    // What the browser kept open for its next requests died as well, and each of them is given up in its turn.
    let start = Instant::now();
    while !browser.holds(
        "document.documentElement.dataset.stream === 'on'
            && document.querySelector('main').innerText.includes('The new title')",
    ) {
        assert!(start.elapsed() < Duration::from_secs(90), "no way back");
        browser.run("step()");
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(browser.holds(
        "said.isConnected && said.textContent === document.querySelector('.live .on').textContent"
    ));
    assert!(browser.is_marked(), "the page was loaded again");
}

/// What a screen reader announces is one element, there from the start, which no update makes again.
#[test]
#[ignore = "needs ChromeDriver"]
fn an_update_announces_nothing_again() {
    let site = Site::new();
    let (key, _) = site.card("Code");
    site.comment(&key, "```sh\nls\n```");
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.run(
        "window.said = document.querySelector('#said[role=status]');
        Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async () => {} } });",
    );
    browser.click(".markdown .copy button");
    browser.wait(
        "the word",
        "said.textContent && said.textContent === document.querySelector('.markdown .copy button').dataset.done",
    );
    browser.wait("the end of it", "!said.textContent");
    site.comment(&key, "```sh\npwd\n```");
    browser.wait(
        "the update",
        "document.querySelectorAll('.markdown .copy button').length === 2",
    );
    assert!(browser.holds("said.isConnected && !said.textContent"));
    assert_eq!(
        browser.see("document.querySelectorAll('[data-live] :is([role=status], [role=alert], [aria-live])').length"),
        0
    );
}

/// Drafts go away on logging out, for who comes to the computer next. What is on the screen of another tab stays.
#[test]
#[ignore = "needs ChromeDriver"]
fn logging_out_in_another_tab_leaves_what_is_being_written() {
    let site = Site::new();
    let (key, _) = site.card("Discuss");
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.type_in(".comment-form textarea", "Half a thought");
    browser.mark();
    // Told apart from the page that would be loaded instead.
    browser.run(
        "const ask = window.fetch;
        window.fetch = async (...what) => {
            const answer = await ask(...what);
            if (answer.redirected) window.refused = true;
            return answer;
        };",
    );
    let writing = browser.request("GET", format!("{}/window", browser.session), &json!({}));
    let other = browser.post("window/new", &json!({ "type": "tab" }));
    browser.post("window", &json!({ "handle": other["handle"] }));
    browser.open(&site.url("/w/casa/board"));
    browser.run("document.querySelector('form[action=\"/logout\"]').requestSubmit()");
    browser.wait("the login page", "location.pathname === '/login'");
    assert_eq!(
        browser.see("Object.keys(localStorage).filter((key) => key.startsWith('draft:')).length"),
        0
    );

    browser.post("window", &json!({ "handle": writing }));
    site.comment(&key, "Not for who is logged out");
    browser.wait("the refusal", "window.refused");
    // Loading the page again would have begun by now.
    browser.run("setTimeout(() => { window.later = true; }, 500)");
    browser.wait("a moment", "window.later");
    assert!(browser.is_marked());
    let value = "document.querySelector('.comment-form textarea').value";
    assert_eq!(browser.see(value), "Half a thought");
    // Posting it asks who it is from, and takes the text along.
    browser.click(".comment-form button.primary");
    browser.wait(
        "the login page",
        "document.querySelector('input[type=password]')",
    );
    assert!(browser.holds("[...document.querySelectorAll('form input, form textarea')].some((one) => one.value === 'Half a thought')"));
}

/// Of an image and of a diagram. Leaving it is not leaving the viewer, and leaving that is to be where one was.
#[test]
#[ignore = "needs ChromeDriver"]
fn the_viewer_fills_the_screen_and_comes_back() {
    let site = Site::new();
    let (key, _) = site.card("Larger");
    site.comment(&key, "```mermaid\nflowchart LR\n  A --> B\n```");
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.run(
        "const link = document.createElement('a');
        Object.assign(link, { href: '/assets/favicon.svg', textContent: 'an image', id: 'image' });
        link.dataset.image = 'made.png';
        document.querySelector('main').prepend(link);",
    );
    browser.wait(
        "the drawing",
        "document.querySelector('.drawing iframe')?.offsetHeight > 20",
    );
    for (opener, shown) in [("#image", "img"), (".diagram .larger", "iframe")] {
        browser.click(opener);
        browser.wait(
            "the viewer",
            &format!("document.querySelector('.viewer[open] .stage {shown}')?.offsetWidth"),
        );
        let full = ".viewer[open] [data-do=full]";
        browser.click(full);
        browser.wait(
            "the full screen",
            "document.fullscreenElement?.closest('.viewer')",
        );
        assert!(browser.holds(&format!(
            "document.fullscreenElement.contains(document.querySelector('.viewer .stage {shown}'))
                && document.fullscreenElement.contains(document.activeElement)
                && document.querySelector('.viewer .stage').clientHeight > innerHeight / 2"
        )));
        // By the button, and by the keyboard, which goes back one step at a time.
        browser.click(full);
        browser.wait("the way back", "!document.fullscreenElement");
        browser.click(full);
        browser.wait("the full screen again", "document.fullscreenElement");
        browser.press(ESCAPE);
        browser.wait("the way back by Escape", "!document.fullscreenElement");
        assert!(
            browser
                .holds("document.querySelector('.viewer[open]')?.contains(document.activeElement)")
        );
        browser.press(ESCAPE);
        browser.wait("the end", "!document.querySelector('.viewer[open]')");
        browser.wait(
            "the focus",
            &format!("document.activeElement.matches('{opener}')"),
        );
    }
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_server_may_have_live_in_its_name() {
    let site = Site::new();
    let (key, _) = site.card("Pictures");
    let at = format!("http://live.localhost:{}", site.address.port());
    let browser = Browser::signed_in_at(&site, "ana", &format!("{at}/healthz"));
    browser.follow(&format!("{at}/w/casa/cards/{key}"));
    browser.wait(
        "what takes images",
        "performance.getEntriesByType('resource').some(({ name }) => name.includes('/assets/images.js'))",
    );
}

// ---- Writing ----

#[test]
#[ignore = "needs ChromeDriver"]
fn what_is_being_written_is_never_lost() {
    let site = Site::new();
    let (key, _) = site.card("Discuss");
    let browser = Browser::of(&site);
    // Enough of them for the page to scroll.
    for n in 0..8 {
        site.comment(
            &key,
            &format!("Long before, {n}.\n\nWith\n\nsome\n\nheight."),
        );
    }
    let url = site.url(&format!("/w/casa/cards/{key}"));
    let field = ".comment-form textarea";
    let value = "document.querySelector('.comment-form textarea').value";
    let drafts = "Object.keys(localStorage).filter((key) => key.startsWith('draft:')).length";
    browser.follow(&url);
    browser.type_in(field, "Half a thou");

    // Agents go on commenting above it, and the box stays under the eyes, with the caret in it.
    let top =
        "Math.round(document.querySelector('.comment-form textarea').getBoundingClientRect().top)";
    browser.run("document.querySelector('.comment-form textarea').scrollIntoView({block: 'center', behavior: 'instant'})");
    let at = browser.see(top);
    for n in 0..5 {
        site.comment(
            &key,
            &format!("From an agent, {n}.\n\nWith\n\nsome\n\nheight."),
        );
    }
    browser.wait(
        "the comments",
        "document.querySelectorAll('.comment').length === 13",
    );
    let moved = (browser.see(top).as_i64().unwrap() - at.as_i64().unwrap()).abs();
    assert!(moved <= 2, "the box moved by {moved} pixels");
    browser.press("g");
    assert_eq!(browser.see(value), "Half a thoug");

    // Gone and back: it is there, and says why.
    browser.open(&site.url("/w/casa/board"));
    browser.follow(&url);
    assert_eq!(browser.see(value), "Half a thoug");
    assert!(browser.holds("!document.querySelector('.comment-form .notice').hidden"));

    // Posted: it is a comment, and the box is empty from now on.
    browser.type_in(field, "ht, finished");
    browser.click(".comment-form button.primary");
    browser.wait("the comment", POSTED);
    browser.wait(
        "the text",
        "document.querySelector(location.hash).innerText.includes('Half a thought, finished')",
    );
    assert_eq!(browser.see(drafts), 0);
    browser.follow(&url);
    assert_eq!(browser.see(value), "");

    // Whoever comes to this browser next does not find it.
    browser.type_in(field, "a secret");
    assert_eq!(browser.see(drafts), 1);
    browser.open(&site.url("/w/casa/board"));
    browser.run("document.querySelector('form[action=\"/logout\"]').requestSubmit()");
    browser.wait("the login page", "location.pathname === '/login'");
    assert_eq!(browser.see(drafts), 0);
}

/// The text in the box for a comment, and whether it says that it was not sent.
#[track_caller]
fn assert_box(browser: &Browser, text: &str, unsent: bool) {
    let form = "document.querySelector('.comment-form')";
    assert_eq!(browser.see(&format!("{form}.elements.body.value")), text);
    let hidden = browser.see(&format!("{form}.querySelector('.notice').hidden"));
    assert_eq!(hidden, !unsent, "the notice");
}

/// The card's page, all of it, after a comment was taken.
const POSTED: &str = "document.readyState === 'complete' && location.hash.startsWith('#comment-')";

/// Back to a form's answer that never came, and loads it again, which sends the form. Chrome may send it by
/// itself on the way back, now that the server answers: then the comment is there already.
fn send_again(browser: &Browser) {
    browser.run("history.back()");
    let failed = "location.protocol === 'chrome-error:'";
    let settled = format!("{failed} || {POSTED}");
    browser.wait("the failure, or the comment", &settled);
    if browser.see(failed) == true {
        browser.post("refresh", &json!({}));
    }
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_comment_sent_again_is_not_offered_once_more() {
    let mut site = Site::new();
    let (key, _) = site.card("Discuss");
    let (other, _) = site.card("Another");
    let browser = Browser::of(&site);
    let url = site.url(&format!("/w/casa/cards/{key}"));
    let field = ".comment-form textarea";
    browser.open(&url);
    browser.type_in(field, "Only once");
    site.stop();
    browser.click(".comment-form button.primary");
    browser.wait("the failure", "!document.querySelector('.comment-form')");
    site.start();

    // Another page meanwhile, then back, and sent again.
    browser.open(&site.url(&format!("/w/casa/cards/{other}")));
    assert_box(&browser, "", false);
    send_again(&browser);
    browser.wait("the comment", POSTED);
    assert_eq!(
        browser.see("document.querySelectorAll('.comment').length"),
        1
    );
    assert_box(&browser, "", false);
    browser.open(&url);
    assert_box(&browser, "", false);

    // So with the correction of one.
    browser.click(".comment a[href$='/edit']");
    browser.wait("the form", "location.pathname.endsWith('/edit')");
    let edit = browser.see("location.href");
    browser.type_in(field, &format!("{END} more"));
    site.stop();
    browser.click(".comment-form button.primary");
    browser.wait("the failure", "!document.querySelector('.comment-form')");
    site.start();
    browser.open(&site.url("/w/casa/board"));
    send_again(&browser);
    browser.wait("the comment", POSTED);
    browser.open(edit.as_str().unwrap());
    assert_box(&browser, "Only once more", false);
    assert_eq!(browser.see("document.cookie"), "");
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_comment_that_was_not_posted_is_kept() {
    let mut site = Site::new();
    let (key, _) = site.card("Discuss");
    site.comment(&key, "From before");
    let browser = Browser::of(&site);
    let url = site.url(&format!("/w/casa/cards/{key}"));
    let field = ".comment-form textarea";
    browser.open(&url);
    let comment = browser.see("document.querySelector('.comment').id");
    let comment = format!("{url}#{}", comment.as_str().unwrap());
    browser.type_in(field, "Not sent");
    site.stop();
    browser.click(".comment-form button.primary");
    browser.wait("the failure", "!document.querySelector('.comment-form')");
    site.start();

    // A link to a comment is not the answer to having posted one.
    browser.open(&site.url("/w/casa/board"));
    browser.open(&comment);
    assert_box(&browser, "Not sent", true);

    // What is written while another tab posts what was there before stays.
    browser.run("window.other = open(location.pathname)");
    let tabs = browser.request(
        "GET",
        format!("{}/window/handles", browser.session),
        &json!({}),
    );
    let tab = |n: usize| browser.post("window", &json!({ "handle": tabs[n] }));
    tab(1);
    browser.wait(
        "the form",
        "document.querySelector('.comment-form textarea')?.value",
    );
    browser.type_in(field, ", and more");
    tab(0);
    browser.click(".comment-form button.primary");
    browser.wait(
        "the comment",
        "document.querySelectorAll('.comment').length === 2",
    );
    tab(1);
    browser.type_in(field, " of it");
    browser.open(&site.url("/w/casa/board"));
    browser.open(&url);
    assert_box(&browser, "Not sent, and more of it", true);
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_form_on_its_way_is_not_sent_again() {
    let site = Site::new();
    let (key, _) = site.card("Discuss");
    let browser = Browser::signed_in(&site, "root");
    let boards = || {
        let casa = site.w.raw_of("casa");
        let count = casa.query_row("SELECT count(*) FROM boards", [], |row| row.get(0));
        count.map(|n: i64| n).unwrap()
    };
    let casa = site.w.raw_of("casa");
    let board = casa.query_row("SELECT id FROM boards", [], |row| row.get::<_, String>(0));
    let board = board.unwrap();
    let before = boards();

    // What the button says goes along: without it there is nothing to do.
    let settings = site.url(&format!("/w/casa/boards/{board}"));
    let (button, name) = (
        "button[value=create_board]",
        "form:has(button[value=create_board]) [name=name]",
    );
    browser.open(&settings);
    browser.type_in(name, "Site");
    browser.slow(500);
    browser.click_twice(button);
    browser.wait(
        "the new board",
        &format!("!location.pathname.endsWith('{board}')"),
    );
    assert!(!browser.holds("document.querySelector('[role=alert]')"));
    assert_eq!(boards(), before + 1);

    // Back on the page, it can be sent once more.
    browser.slow(0);
    browser.run("history.back()");
    browser.wait(
        "the form",
        &format!("location.pathname.endsWith('{board}') && document.readyState === 'complete'"),
    );
    browser.type_in(name, " two");
    browser.click(button);
    browser.wait(
        "the other board",
        &format!("!location.pathname.endsWith('{board}')"),
    );
    assert_eq!(boards(), before + 2);

    // A comment, too, and what is written after it was sent stays.
    browser.open(&site.url(&format!("/w/casa/cards/{key}")));
    browser.type_in(".comment-form textarea", "Only once");
    browser.slow(500);
    browser.click_twice(".comment-form button.primary");
    browser.wait("the comment", POSTED);
    let shown = "document.querySelectorAll('.comment').length";
    assert_eq!(browser.see(shown), 1);
    assert_box(&browser, "", false);
}

#[test]
#[ignore = "needs ChromeDriver"]
fn the_administration_fits_a_phone() {
    let site = Site::new();
    let title = format!("Revert {} on main", "9f2c4e7a1b8d3f60".repeat(4));
    let (key, _) = site.card(&title);
    let report = json!({ "type": "card", "id": key, "reason": "9f2c4e7a1b8d3f60".repeat(4) });
    let reference = site.agent("POST", "/reports", report)["reference"].clone();
    let browser = Browser::signed_in(&site, "root");
    let fits = "document.documentElement.scrollWidth <= innerWidth";
    let (report, usage) = (
        format!("/admin/reports/{}", reference.as_str().unwrap()),
        "/admin/usage",
    );
    browser.width(320);
    for path in [
        "/admin",
        "/admin/reports",
        &report,
        "/admin/files",
        "/admin/overview",
        usage,
        "/admin/database",
        "/admin/log",
    ] {
        browser.open(&site.url(path));
        assert!(browser.holds(fits), "{path} is wider than the screen");
        if path == report {
            continue;
        }
        // Where the person is shows, without a scroll.
        let tab = "document.querySelector('nav.tabs [aria-current=page]').getBoundingClientRect()";
        assert!(
            browser.holds(&format!("{tab}.left >= 0 && {tab}.right <= innerWidth")),
            "the tab of {path} is off the screen"
        );
    }

    // Japanese and Chinese may break between any two characters: a head of one to a line is not read.
    browser.chrome("Network.enable", json!({}));
    for language in ["ja", "zh-Hans", "zh-Hant", "ko"] {
        let headers = json!({"headers": {"Accept-Language": language}});
        browser.chrome("Network.setExtraHTTPHeaders", headers);
        for width in [320, 390] {
            browser.width(width);
            browser.open(&site.url(usage));
            assert_eq!(browser.see("document.documentElement.lang"), language);
            let tallest = "Math.max(...[...document.querySelectorAll('.usage thead th')].map((head) => head.offsetHeight))";
            let tallest = browser.see(tallest).as_f64().unwrap();
            assert!(tallest < 60.0, "{language} at {width}: {tallest}");
            assert!(browser.holds(fits), "{language} at {width}");
        }
    }
}

/// On a phone the tables of the administration are wider than the screen: that shows, what they are about fits beside
/// the names of the rows, and each row keeps its line under the column that stays.
#[test]
#[ignore = "needs ChromeDriver"]
fn a_wide_table_of_the_administration_is_read_on_a_phone() {
    let site = Site::new();
    let browser = Browser::signed_in(&site, "root");
    browser.width(390);
    let table = "document.querySelector('.usage')";
    for path in ["/admin/usage", "/admin/overview", "/admin/database"] {
        browser.open(&site.url(path));
        assert!(
            browser.holds(&format!("{table}.scrollWidth > {table}.clientWidth")),
            "{path} has nothing to scroll: this tests nothing"
        );
        // The background of what scrolls is the shade, and what covers it at the end.
        let shade = format!("getComputedStyle({table}).backgroundAttachment");
        assert_eq!(browser.see(&shade), "local, scroll", "{path}");
    }
    // Of the files' table, still open: the whole of the first one's column, and the start of the second's.
    let left = format!("{table}.getBoundingClientRect().left + {table}.clientWidth");
    let files = "document.querySelectorAll('.usage')[0].querySelectorAll('thead th.number')";
    assert!(
        browser.holds(&format!(
            "{files}[1].getBoundingClientRect().right <= {left}"
        )),
        "two files do not fit beside the names of the rows"
    );
}

/// The column that stays is rounded to pixels by itself: a line that each cell drew was lost under the next one's
/// background, or a pixel off. So this looks at the pixels, at the ratios phones have, where rows end between two.
#[test]
#[ignore = "needs ChromeDriver"]
fn a_row_of_a_table_that_scrolls_has_one_line() {
    let site = Site::new();
    let browser = Browser::signed_in(&site, "root");
    browser.chrome("Network.enable", json!({}));
    // On a phone it lies over the last row, for as long as something scrolls.
    browser.chrome("Emulation.setScrollbarsHidden", json!({"hidden": true}));
    let mut rows = 0;
    let all = ["/admin/overview", "/admin/usage", "/admin/database"];
    for (language, paths) in [("es", &all[..]), ("ar", &all[..1])] {
        let headers = json!({"headers": {"Accept-Language": language}});
        browser.chrome("Network.setExtraHTTPHeaders", headers);
        for path in paths {
            browser.open(&site.url(path));
            browser.run("document.querySelectorAll('details').forEach((more) => more.open = true)");
            for ratio in [1.0, 2.625, 3.0] {
                let phone = json!({"width": 390, "height": 844, "deviceScaleFactor": ratio, "mobile": true});
                browser.chrome("Emulation.setDeviceMetricsOverride", phone);
                let tables = browser.see("document.querySelectorAll('.usage').length");
                for table in 0..tables.as_u64().unwrap() {
                    browser.run(&format!(
                        "document.querySelectorAll('.usage')[{table}].scrollIntoView({{ behavior: 'instant' }})"
                    ));
                    let shot = browser.chrome("Page.captureScreenshot", json!({}));
                    let seen = browser.see(
                        &LINES
                            .replace("TABLE", &table.to_string())
                            .replace("SHOT", shot["data"].as_str().unwrap()),
                    );
                    let at = format!("table {table} of {path} in {language} at {ratio}");
                    assert_eq!(seen["wrong"], json!([]), "{at}");
                    rows += seen["rows"].as_u64().unwrap();
                }
            }
        }
    }
    assert!(rows > 100, "{rows} rows: this tests next to nothing");
}

/// Of the rows of a table that are on the screen, those without the same line under their first two cells: a row of
/// pixels that differs from the ground from end to end, and as much in the one as in the other.
const LINES: &str = "(async () => {
    const bytes = Uint8Array.from(atob('SHOT'), (c) => c.charCodeAt());
    const image = await createImageBitmap(new Blob([bytes], { type: 'image/png' }));
    const canvas = new OffscreenCanvas(image.width, image.height).getContext('2d', { willReadFrequently: true });
    canvas.drawImage(image, 0, 0);
    const box = document.querySelectorAll('.usage')[TABLE], ratio = devicePixelRatio, wrong = [];
    // Without the end, where a shade says that there is more.
    const sides = box.getBoundingClientRect(), rtl = document.documentElement.dir === 'rtl';
    const from = sides.left + (rtl ? 20 : 0), to = sides.right - (rtl ? 0 : 20);
    let rows = 0;
    for (const row of box.querySelectorAll('tr')) {
        const [first, second] = [...row.children].map((cell) => cell.getBoundingClientRect());
        const top = Math.floor((first.bottom - 3) * ratio), high = Math.ceil(5 * ratio);
        if (!second || top < 0 || top + high > image.height) continue;
        // How far each row of pixels is from the ground: at the least, and on average.
        const measure = (cell) => {
            const left = Math.ceil(Math.max(cell.left, from) * ratio) + 1;
            const wide = Math.floor(Math.min(cell.right, to) * ratio) - 1 - left;
            const { data } = canvas.getImageData(left, top, wide, high);
            return Array.from({ length: high }, (_, y) => {
                const apart = Array.from({ length: wide }, (_, x) => [0, 1, 2].reduce((sum, colour) =>
                    sum + Math.abs(data[(y * wide + x) * 4 + colour] - data[x * 4 + colour]), 0));
                return [Math.min(...apart), apart.reduce((sum, value) => sum + value) / wide];
            });
        };
        const [a, b] = [measure(first), measure(second)];
        rows++;
        const drawn = (lines) => lines.some(([least]) => least > 20);
        if (!drawn(a) || !drawn(b) || a.some(([, mean], y) => Math.abs(mean - b[y][1]) > 6)) wrong.push([row.innerText, a, b]);
    }
    return { rows, wrong };
})()";

#[test]
#[ignore = "needs ChromeDriver"]
fn spaces_are_no_draft() {
    let site = Site::new();
    let (key, _) = site.card("Discuss");
    let browser = Browser::of(&site);
    let url = site.url(&format!("/w/casa/cards/{key}"));
    browser.open(&url);
    browser.type_in(".comment-form textarea", "  \n ");
    browser.open(&site.url("/w/casa/board"));
    browser.open(&url);
    assert_box(&browser, "", false);
    // Nor one that was kept by a version from before.
    browser.run("document.querySelector('.comment-form textarea').value = 'a'; document.querySelector('.comment-form textarea').dispatchEvent(new Event('input'))");
    browser.run("for (const key of Object.keys(localStorage)) localStorage[key] = '\\n   '");
    browser.open(&url);
    assert_box(&browser, "", false);
}

#[test]
#[ignore = "needs ChromeDriver"]
fn images_are_pasted_dropped_and_looked_at() {
    let site = Site::new();
    let (key, _) = site.card("Pictures");
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.wait(
        "what takes images",
        "performance.getEntriesByType('resource').some(({ name }) => name.includes('/assets/images.js'))",
    );
    browser.run(&format!(
        "window.png = (name, more = 0) => new File([Uint8Array.from(atob('{PNG}'), (c) => c.charCodeAt()),
            new Uint8Array(more)], name, {{ type: 'image/png' }});
         window.give = (type, on, files, text) => {{
            const data = new DataTransfer();
            for (const file of files) data.items.add(file);
            if (text) data.setData('text/plain', text);
            const event = type === 'paste'
                ? new ClipboardEvent(type, {{ clipboardData: data, bubbles: true, cancelable: true }})
                : new DragEvent(type, {{ dataTransfer: data, bubbles: true, cancelable: true }});
            on.dispatchEvent(event);
            return event.defaultPrevented;
         }};
         window.box = document.querySelector('.comment-form textarea');
         window.field = document.querySelector('.comment-form [type=file]');"
    ));
    let names = "[...field.files].map((file) => file.name).join()";
    // Without an image, a comment needs text.
    assert!(browser.holds("box.required && !box.form.checkValidity()"));
    assert!(browser.holds("give('paste', box, [png('one.png')])"));
    assert!(browser.holds("give('drop', box, [png('two.png')])"));
    assert_eq!(browser.see(names), "one.png,two.png");
    assert!(browser.holds("box.form.checkValidity()"));
    // A picture that only comes along with text is left out, and one dropped elsewhere does not replace the page.
    assert!(!browser.holds("give('paste', box, [png('of-the-text.png')], 'the text')"));
    assert!(browser.holds("give('drop', document.querySelector('h2'), [png('missed.png')])"));
    assert_eq!(browser.see(names), "one.png,two.png");
    // Too much is said before it is sent.
    browser.run("give('paste', box, [png('huge.png', Number(field.dataset.max))])");
    assert_eq!(
        browser.see("field.validationMessage"),
        browser.see("field.dataset.tooLarge")
    );
    browser.run("field.value = ''; field.dispatchEvent(new Event('change', { bubbles: true })); give('paste', box, [png('one.png')])");
    assert_eq!(browser.see("field.validationMessage"), "");

    browser.click(".comment-form button.primary");
    browser.wait("the comment", POSTED);
    browser.wait(
        "the stream",
        "document.documentElement.dataset.stream === 'on'",
    );
    let image = ".comment a[data-image]";
    browser.click(image);
    browser.wait(
        "the image",
        "document.querySelector('.viewer[open] img')?.naturalWidth === 1",
    );
    // Nothing of the window was on the page before.
    assert!(browser.holds("document.activeElement.matches('.viewer .stage')"));
    let level = "document.querySelector('.viewer output').textContent";
    assert_eq!(browser.see(level), "100%");
    browser.press("+");
    assert_eq!(browser.see(level), "125%");
    browser.press("-");
    browser.press("-");
    assert_eq!(browser.see(level), "80%");
    browser.press("0");
    assert_eq!(browser.see(level), "100%");
    // One pixel, 8 times as large, is still in the middle, and larger than the window it can be moved.
    let places = "(() => { const [a, b] = ['.stage', '.stage img'].map((css) =>
        document.querySelector(`.viewer ${css}`).getBoundingClientRect());
        return Math.abs(a.left + a.width / 2 - b.left - b.width / 2) < 1; })()";
    for _ in 0..12 {
        browser.press("+");
    }
    assert_eq!(browser.see(level), "800%");
    assert!(browser.holds(places));
    browser.click(".viewer [data-do=fit]");
    assert_eq!(browser.see(level), "100%");
    // An update meanwhile replaces the link that it came from: the focus goes back to the one in
    // its place, and not to the same image in the list of files, further up.
    browser.run("window.link = document.querySelector('.comment a[data-image]')");
    site.comment(&key, "meanwhile");
    browser.wait(
        "the update",
        "document.querySelectorAll('.comment').length === 2",
    );
    assert!(browser.holds("document.querySelector('.viewer[open]') && !link.isConnected"));
    browser.press(ESCAPE);
    browser.wait("the end", "!document.querySelector('.viewer[open]')");
    browser.wait(
        "the focus",
        "document.activeElement === document.querySelector('.comment a[data-image]')",
    );
}

// ---- The sidebar ----

/// Where something is: its left, top, right and bottom, in whole pixels.
fn place(browser: &Browser, css: &str) -> [i64; 4] {
    let place = browser.see(&format!(
        "(({{ left, top, right, bottom }}) => [left, top, right, bottom].map(Math.round))\
         (document.querySelector('{css}').getBoundingClientRect())"
    ));
    serde_json::from_value(place).unwrap()
}

/// With the button, and waits for the page that it brings.
fn toggle_sidebar(browser: &Browser, collapsed: bool) {
    browser.mark();
    browser.click(".fold button");
    browser.wait(
        "the page again",
        &format!(
            "!window.mark && document.documentElement.dataset.stream === 'on' &&
             !!document.querySelector('.app.narrow') === {collapsed}"
        ),
    );
}

#[test]
#[ignore = "needs ChromeDriver"]
fn the_sidebar_collapses_under_someone_who_writes() {
    let site = Site::new();
    let (key, _) = site.card("Discuss");
    for n in 0..3 {
        site.comment(&key, &format!("Before, {n}."));
    }
    let browser = Browser::of(&site);
    let at = format!("/w/casa/cards/{key}?all=1&x=a%20b");
    browser.follow(&site.url(&at));
    let field = ".comment-form textarea";
    let value = "document.querySelector('.comment-form textarea').value";
    let focused = "document.activeElement.matches('.fold button')";
    browser.type_in(field, "Half a thou");
    let [_, _, side, _] = place(&browser, ".shell");
    let icons = [
        ".switcher .symbol",
        ".shell nav svg",
        ".me .avatar",
        ".language svg",
        ".fold svg",
    ];
    let before = icons.map(|css| place(&browser, css)[0]);
    let button = place(&browser, ".fold svg");

    for collapsed in [true, false] {
        toggle_sidebar(&browser, collapsed);
        assert_eq!(browser.see("location.pathname + location.search"), at);
        assert_eq!(browser.see(value), "Half a thou");
        // After live.js, which would go on in the draft.
        assert!(browser.holds(focused), "collapsed: {collapsed}");
        // The next click finds the button where it was.
        assert_eq!(place(&browser, ".fold svg"), button);
        let [_, _, now, _] = place(&browser, ".shell");
        assert_eq!(place(&browser, "main")[0], now);
        assert_eq!(now, if collapsed { 49 } else { side });
        if collapsed {
            for (css, was) in icons.iter().zip(before) {
                let [left, _, right, _] = place(&browser, css);
                assert!((left - was).abs() <= 2 && right <= 40, "{css} at {left}");
            }
        }
    }
    // From the page that has the focus there, the keyboard takes the same way.
    browser.mark();
    browser.press("\u{E007}");
    browser.wait(
        "the page again",
        "!window.mark && document.querySelector('.app.narrow')",
    );
    browser.wait("the focus", focused);

    // Loaded once more, it is an ordinary page.
    browser.follow(&site.url("/w/casa/board"));
    assert!(browser.holds("document.querySelector('.app.narrow')"));
    assert!(!browser.holds("document.querySelector('.fold [autofocus]')"));
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_collapsed_sidebar_still_leads_everywhere() {
    let site = Site::new();
    let browser = Browser::signed_in(&site, "root");
    browser.chrome("Network.enable", json!({}));
    for (language, right_to_left) in [("en", false), ("ar", true)] {
        let headers = json!({"headers": {"Accept-Language": language}});
        browser.chrome("Network.setExtraHTTPHeaders", headers);
        browser.width(1280);
        browser.follow(&site.url("/w/casa/board"));
        let button = place(&browser, ".fold svg");
        toggle_sidebar(&browser, true);
        assert_eq!(place(&browser, ".fold svg"), button);
        // Nothing of the words is left to be seen, nor scrolled to.
        assert!(browser.holds(
            "document.querySelector('.shell').scrollWidth <= document.querySelector('.shell').clientWidth"
        ));
        assert!(browser.holds(
            "[...document.querySelectorAll('.shell > .switcher, .shell nav a, .me form > button')].every((one) =>
                one.offsetWidth === 32 && one.title && one.textContent.includes(one.title))"
        ));

        // Each icon is whole, and no part of a word shows beside it.
        let wrong = browser.see(
            "[...document.querySelectorAll('.shell > .switcher, .shell nav a, .me form > button')].filter((one) => {
                const box = one.getBoundingClientRect();
                const icon = one.querySelector('svg').getBoundingClientRect();
                const words = document.createRange();
                words.selectNodeContents(one.lastElementChild.matches('svg') ? one.lastChild : one.querySelector('.name'));
                const shows = [...words.getClientRects()].some(({ left, right }) =>
                    one.querySelector('.name')?.offsetWidth !== 0 && left < box.right - 1 && right > box.left + 1);
                return icon.width < 14 || icon.left < box.left || icon.right > box.right || shows;
            }).map((one) => one.textContent)",
        );
        assert_eq!(wrong, json!([]), "in {language}");

        // The menus open beside the strip or over the page, whole, and at what opens them.
        for (opener, menu) in [
            (".switcher", "#workspaces"),
            (".language > button", "#languages"),
        ] {
            browser.click(opener);
            browser.wait(
                "the menu",
                &format!("document.querySelector('{menu}:popover-open')"),
            );
            let [left, top, right, bottom] = place(&browser, menu);
            let [from, above, to, below] = place(&browser, opener);
            assert!(
                left >= 0 && right <= 1280 && top >= 0 && bottom <= 800,
                "{menu} in {language}"
            );
            if right_to_left {
                assert_eq!(right, to, "{menu} in {language}");
            } else {
                assert_eq!(left, from, "{menu} in {language}");
            }
            assert!(
                top - below == 2 || above - bottom == 2,
                "{menu} in {language}"
            );
            browser.press(ESCAPE);
        }

        // A phone has its bars, whatever was chosen.
        browser.width(640);
        let bars = "[...document.querySelectorAll('.shell nav a')].map((one) => [one.offsetWidth, one.offsetHeight]).join()";
        assert!(browser.holds("document.querySelector('.fold').offsetWidth === 0"));
        assert!(browser.holds(
            "document.querySelector('main').offsetWidth === document.documentElement.clientWidth"
        ));
        let collapsed = browser.see(bars);
        browser.run("document.querySelector('.app').classList.remove('narrow')");
        assert_eq!(browser.see(bars), collapsed);

        browser.width(1280);
        browser.follow(&site.url("/w/casa/board"));
        toggle_sidebar(&browser, false);
    }
}

// ---- What people write ----

#[test]
#[ignore = "needs ChromeDriver"]
fn a_text_is_laid_out_as_it_was_meant() {
    let site = Site::new();
    let text = "\
- [ ] loose

  its second paragraph

- [x] done

| left | right |
|---|--:|
| a | 1 |

#### Four

##### Five

مرحبا بالعالم، مع كلمة English في الوسط.

English with عربي in it.

1. أولاً

   > اقتباس";
    let card = site.agent(
        "POST",
        "/cards",
        json!({"title": "عنوان", "description": text}),
    );
    let browser = Browser::of(&site);
    let key = card["key"].as_str().unwrap();
    browser.open(&site.url(&format!("/w/casa/cards/{key}")));
    browser.run(
        "window.all = (css) => [...document.querySelectorAll('.markdown ' + css)];
         window.style = (element) => getComputedStyle(element);
         // How far the first line of a text is from each side of its block.
         window.sides = (block) => {
            const range = document.createRange();
            range.selectNodeContents(block);
            const line = range.getBoundingClientRect(), box = block.getBoundingClientRect();
            return [line.left - box.left, box.right - line.right];
         };",
    );
    // A box, and not a bullet beside it.
    assert!(browser.holds(
        "all('ul li').length === 2 && all('ul li').every((li) => style(li).listStyleType === 'none')"
    ));
    assert!(browser.holds("parseFloat(style(all('li p')[1]).marginTop) > 0"));
    assert_eq!(browser.see("style(all('td')[0]).textAlign"), "start");
    assert_eq!(browser.see("style(all('td')[1]).textAlign"), "right");
    // The smaller headings are no smaller than the text, and as close to what follows as the others.
    assert!(browser.holds(
        "all('h4, h5').every((h) => style(h).fontSize === '13px' && style(h).marginBottom === '0px')"
    ));
    // Each paragraph starts on the side of its language.
    assert!(browser.holds("(([left, right]) => right < 1 && left > 1)(sides(all('> p')[0]))"));
    assert!(browser.holds("(([left, right]) => left < 1 && right > 1)(sides(all('> p')[1]))"));
    assert!(browser.holds(
        "(([left, right]) => right < 1 && left > 1)(sides(document.querySelector('.card-heading')))"
    ));
    // So do the number of a list and the line beside a quote.
    assert_eq!(browser.see("style(all('ul')[0]).direction"), "ltr");
    assert_eq!(browser.see("style(all('ol')[0]).direction"), "rtl");
    assert_eq!(
        browser.see("style(all('blockquote')[0]).borderRightWidth"),
        "2px"
    );
}

/// What a list shows of a text is laid out as the text is: on the side of its paragraph, though it begins with a word of
/// another one, and with code from left to right, though its marks are gone.
#[test]
#[ignore = "needs ChromeDriver"]
fn an_excerpt_is_laid_out_as_its_text_is() {
    let site = Site::new();
    let text = format!("مرحبا {}الخادم بطيء", "server ".repeat(40));
    let card = json!({"title": "عنوان", "description": text});
    let card = site.agent("POST", "/cards", card);
    site.comment(card["key"].as_str().unwrap(), "الدالة `total()` خاطئة");
    let browser = Browser::of(&site);
    browser.chrome("Network.enable", json!({}));
    let headers = json!({"headers": {"Accept-Language": "ar"}});
    browser.chrome("Network.setExtraHTTPHeaders", headers);
    let find = "
        window.at = (block, start, length) => {
            const texts = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
            const range = document.createRange();
            for (let text; (text = texts.nextNode());) {
                const from = text.data.indexOf(start);
                if (from < 0) continue;
                range.setStart(text, from), range.setEnd(text, from + length);
                return range.getBoundingClientRect();
            }
        };";

    browser.open(&site.url("/w/casa/search?q=الخادم"));
    browser.run(find);
    let excerpt = "document.querySelector('.result > p')";
    assert!(browser.holds(&format!("{excerpt}.textContent.startsWith('…server')")));
    assert_eq!(
        browser.see(&format!("getComputedStyle({excerpt}).direction")),
        "rtl"
    );

    for (path, quote) in [
        ("/w/casa/search?q=خاطئة", ".result > p"),
        ("/w/casa/activity", ".quote"),
    ] {
        browser.open(&site.url(path));
        browser.run(find);
        let quote = format!(
            "[...document.querySelectorAll('{quote}')].find((p) => p.textContent.includes('total()'))"
        );
        assert!(
            browser.holds(&format!(
                "at({quote}, 'total', 5).right <= at({quote}, '()', 2).left + 1"
            )),
            "{path}"
        );
        // And the text around it from right to left.
        assert!(
            browser.holds(&format!(
                "at({quote}, 'total', 5).left > at({quote}, 'خاطئة', 5).left"
            )),
            "{path}"
        );
    }
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_long_line_stays_where_it_was_read_while_an_agent_comments() {
    let site = Site::new();
    let wide = "x".repeat(900);
    let text = format!("```\nshort\n```\n\n```\n{wide}\n```\n\n| a |\n|---|\n| {wide} |");
    let card = json!({"title": "A log", "description": text});
    let card = site.agent("POST", "/cards", card);
    let key = card["key"].as_str().unwrap();
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.run("document.querySelectorAll('pre')[1].scrollLeft = 300");
    browser.run("document.querySelector('.markdown table').scrollLeft = 200");
    site.comment(key, "meanwhile");
    browser.wait("the comment", "document.querySelector('.comment')");
    assert_eq!(
        browser.see(
            "[...document.querySelectorAll('.markdown :is(pre, table)')].map((e) => e.scrollLeft)"
        ),
        json!([0, 300, 200])
    );
}

/// What people fold in a text has no address of its own, and is as open after an update as they left it.
#[test]
#[ignore = "needs ChromeDriver"]
fn what_was_opened_in_a_text_stays_open_while_an_agent_writes() {
    let site = Site::new();
    let fold = |summary: &str, body: &str| {
        format!("<details>\n<summary>{summary}</summary>\n\n{body}\n\n</details>\n\n")
    };
    let text = fold("Closed", "a") + &fold("Outer", &fold("Inner", "Read this."));
    let open = "[...document.querySelectorAll('.markdown details')].map((one) => one.open)";
    let read = |browser: &Browser| {
        browser.wait(
            "the stream",
            "document.documentElement.dataset.stream === 'on'",
        );
        browser.run(
            "for (const at of [1, 2]) document.querySelectorAll('.markdown details > summary')[at].click()",
        );
        assert_eq!(browser.see(open), json!([false, true, true]));
    };

    let page = site.agent("POST", "/pages", json!({ "title": "Plan", "body": text }));
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/pages/plan"));
    read(&browser);
    let more = format!("{}{text}Appended.", fold("New", "b"));
    let edit = json!({ "body": more, "base_version": page["version"] });
    site.agent("PATCH", "/pages/plan", edit);
    browser.wait(
        "the edit",
        "document.querySelector('.markdown').textContent.includes('Appended')",
    );
    assert_eq!(browser.see(open), json!([false, false, true, true]));

    let card = json!({ "title": "Folded", "description": text });
    let card = site.agent("POST", "/cards", card);
    let key = card["key"].as_str().unwrap();
    let address = site.url(&format!("/w/casa/cards/{key}"));
    browser.follow(&address);
    read(&browser);
    let edit = json!({ "description": format!("Before.\n\n{text}") });
    site.agent("PATCH", &format!("/cards/{key}"), edit);
    browser.wait(
        "the edit",
        "document.querySelector('.markdown').textContent.includes('Before')",
    );
    assert_eq!(browser.see(open), json!([false, true, true]));

    // In a comment, with one more that has the same text.
    let (key, _) = site.card("Talked about");
    site.comment(&key, &text);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    read(&browser);
    site.comment(&key, &text);
    browser.wait(
        "the comment",
        "document.querySelectorAll('.comment').length === 2",
    );
    assert_eq!(
        browser.see(open),
        json!([false, true, true, false, false, false])
    );
}

#[test]
#[ignore = "needs ChromeDriver"]
fn each_of_two_equal_blocks_of_code_keeps_its_own_scroll() {
    let site = Site::new();
    let block = format!("```\n{}\n```\n\n", "x".repeat(900));
    let body = block.repeat(3);
    let page = site.agent("POST", "/pages", json!({ "title": "Twice", "body": body }));
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/pages/twice"));
    browser.run("document.querySelectorAll('.markdown pre')[1].scrollLeft = 300");
    let edit = json!({ "body": format!("{body}Appended."), "base_version": page["version"] });
    site.agent("PATCH", "/pages/twice", edit);
    browser.wait(
        "the edit",
        "document.querySelector('.markdown').textContent.includes('Appended')",
    );
    assert_eq!(
        browser.see("[...document.querySelectorAll('.markdown pre')].map((e) => e.scrollLeft)"),
        json!([0, 300, 0])
    );
}

/// Pictures of two sizes: one that is moved and zoomed, and a tall one, which opens as wide as it is.
#[test]
#[ignore = "needs ChromeDriver"]
fn a_large_image_is_moved_and_a_tall_one_is_read_from_its_top() {
    let site = Site::new();
    let (key, _) = site.card("Large");
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    // The viewer takes any link that says it is an image.
    browser.run(
        "window.show = async (width, height) => {
            const canvas = new OffscreenCanvas(width, height);
            canvas.getContext('2d').fillRect(0, 0, width, height);
            const link = document.createElement('a');
            Object.assign(link, { href: '/assets/favicon.svg', textContent: 'x' });
            link.dataset.image = 'made.png';
            document.querySelector('main').append(link);
            link.click();
            while (!document.querySelector('.viewer[open]')) await new Promise(requestAnimationFrame);
            const image = document.querySelector('.viewer img');
            Object.defineProperties(image, { naturalWidth: { value: width, configurable: true },
                naturalHeight: { value: height, configurable: true } });
            await image.onload();
            window.shown = true;
        };
        window.stage = () => document.querySelector('.viewer .stage').getBoundingClientRect();
        window.picture = () => document.querySelector('.viewer .stage img').getBoundingClientRect();
        window.turn = (deltaY, more) => document.querySelector('.viewer .stage').dispatchEvent(
            new WheelEvent('wheel', { deltaY, clientX: innerWidth / 2, clientY: innerHeight / 2,
                bubbles: true, cancelable: true, ...more }));
        show(4000, 3000);",
    );
    browser.wait("the image", "window.shown");
    assert!(
        browser.holds("picture().height <= stage().height && picture().width <= stage().width")
    );
    browser.run("window.was = picture().width; turn(-500)");
    assert!(browser.holds("picture().width > was * 2"));
    // It follows the pointer, and never leaves a gap at the edge.
    browser.run(
        "window.x = picture().left;
         const box = document.querySelector('.viewer .stage');
         box.setPointerCapture = () => {};
         const at = (type, clientX) => box.dispatchEvent(new PointerEvent(type,
            { pointerId: 1, clientX, clientY: 300, bubbles: true }));
         at('pointerdown', 300); at('pointermove', 260);
         window.moved = picture().left - x;
         at('pointermove', 9000); at('pointerup', 9000);",
    );
    assert_eq!(browser.see("Math.round(moved)"), -40);
    assert!(browser.holds("Math.abs(picture().left - stage().left) < 1"));
    browser.press("0");
    browser.press("+");
    // Two fingers that part.
    browser.run(
        "window.was = picture().width;
         const box = document.querySelector('.viewer .stage');
         const at = (type, pointerId, clientX) => box.dispatchEvent(new PointerEvent(type,
            { pointerId, clientX, clientY: 300, bubbles: true }));
         at('pointerdown', 1, 300); at('pointerdown', 2, 400); at('pointermove', 2, 500);
         at('pointerup', 1, 300); at('pointerup', 2, 500);",
    );
    assert!(browser.holds("Math.abs(picture().width / was - 2) < 0.01"));
    browser.press(ESCAPE);
    browser.wait("the end", "!document.querySelector('.viewer[open]')");

    browser.run("window.shown = false; show(800, 9000)");
    browser.wait("the tall one", "window.shown");
    assert!(browser.holds("picture().width > 600 && Math.abs(picture().top - stage().top) < 1"));
    browser.run("window.was = picture().width; turn(300)");
    assert!(
        browser.holds("picture().width === was && Math.abs(picture().top - stage().top + 300) < 1")
    );
    browser.run("turn(-100, { ctrlKey: true })");
    assert!(browser.holds("picture().width > was"));
}

// ---- Diagrams ----

#[test]
#[ignore = "needs ChromeDriver"]
fn a_diagram_is_drawn_apart_from_the_page_and_opens_larger() {
    let site = Site::new();
    let (key, _) = site.card("Diagrams");
    let browser = Browser::of(&site);
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.wait(
        "the stream",
        "document.documentElement.dataset.stream === 'on'",
    );
    // A page without diagrams, images or marks has nothing of theirs.
    let extra = "performance.getEntriesByType('resource').map((one) => one.name)
        .filter((name) => /draw|view|rich|mermaid|diagram/.test(name)).length";
    assert_eq!(browser.see(extra), 0);

    // One comes with a live update, and draws.
    site.comment(
        &key,
        "```mermaid\nflowchart LR\n  A[Start] --> B{Ready?}\n  B -- yes --> C[Go]\n```",
    );
    browser.wait(
        "the drawing",
        "document.querySelector('.drawing iframe')?.offsetHeight > 20",
    );
    assert!(browser.holds("!document.querySelector('.diagram details').open"));
    // Neither frame can be reached from the page, nor the page from it.
    assert!(browser.holds(
        "[...document.querySelectorAll('iframe')].every((one) => one.contentDocument === null
            && one.getAttribute('sandbox') === 'allow-scripts')"
    ));

    // It has its colours, which only a look inside of the frame tells.
    let frame = browser.see("document.querySelector('.drawing iframe')");
    browser.post("frame", &json!({ "id": frame }));
    browser.wait("the colours", "document.querySelector('.node')");
    assert!(browser.holds(
        "[...document.querySelectorAll('.node :is(rect, polygon, path)')].some((one) =>
            !['none', 'rgb(0, 0, 0)'].includes(getComputedStyle(one).fill))"
    ));
    browser.post("frame", &json!({ "id": null }));

    // A broken one is its text, with what is wrong in a line.
    site.comment(
        &key,
        "```mermaid\nflowchart TD\n  A --> B\n  B -->|oops C\n```",
    );
    browser.wait(
        "what is wrong",
        "document.querySelector('.failed')?.textContent.includes('Error at line 3')",
    );
    assert!(
        browser
            .holds("document.querySelector('.failed').parentElement.querySelector('details').open")
    );
    assert!(browser.holds("!document.querySelector('.failed').textContent.includes('\\n')"));
    // The first is still there after that update, without being asked for again.
    browser.wait(
        "the first again",
        "document.querySelectorAll('.drawing iframe').length === 1",
    );

    browser.click(".diagram .larger");
    browser.wait(
        "the viewer",
        "document.querySelector('.viewer[open] .stage iframe')?.offsetWidth > 100",
    );
    browser.run("window.was = document.querySelector('.viewer .stage iframe').offsetWidth");
    browser.press("+");
    assert!(browser.holds("document.querySelector('.viewer .stage iframe').offsetWidth > was"));
    site.comment(&key, "meanwhile");
    browser.wait(
        "the update",
        "document.querySelectorAll('.comment').length === 3",
    );
    browser.press(ESCAPE);
    browser.wait("the end", "!document.querySelector('.viewer[open]')");
    browser.wait(
        "the focus",
        "document.activeElement.matches('.diagram .larger')",
    );
    assert!(browser.holds("!document.querySelector('.viewer iframe')"));
}

/// The addresses in a text are its own: they move when it changes, and what is read, open or drawn does not.
#[test]
#[ignore = "needs ChromeDriver"]
fn what_is_read_in_a_text_stays_when_the_text_changes() {
    let site = Site::new();
    let words = "Words to read.\n\n".repeat(12);
    let code = |name: &str| format!("```\n{}```\n\n", format!("{name}\n").repeat(60));
    let drawn = |name: &str| format!("```mermaid\nflowchart TD\n  A --> {name}\n```\n\n");
    let body = format!(
        "{}{}## Notes\n\n{words}## 2026: what is next?\n\n{words}## Notes\n\n{words}See[^1].\n\n[^1]: Small.",
        code("kept"),
        drawn("Kept")
    );
    let page = site.agent("POST", "/pages", json!({ "title": "Plan", "body": body }));
    let version = page["version"].as_i64().unwrap();
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/pages/plan"));
    browser.wait(
        "the drawing",
        "document.querySelector('.drawing iframe')?.offsetHeight > 20",
    );
    browser.click(".markdown .long summary");
    // Of the drawing, the frame itself is what must stay: one that leaves the page starts again.
    browser.run(
        "window.kept = document.querySelector('.drawing iframe');
         window.loads = 0;
         kept.addEventListener('load', () => loads++);
         window.fresh = [];
         new MutationObserver((all) => {
            for (const { addedNodes } of all) for (const node of addedNodes) {
                if (node.querySelectorAll) fresh.push(...node.querySelectorAll('.markdown .is-new'));
            }
         }).observe(document.querySelector('main'), { childList: true, subtree: true });",
    );
    let read = "[id=\"2026-what-is-next\"]";
    scroll_to(&browser, read, 200);

    // Before all of it: another block of code, another diagram and another heading that says the same.
    let more = format!("## Notes\n\n{words}{}{}{body}", code("new"), drawn("New"));
    let edit = json!({ "body": more, "base_version": version });
    site.agent("PATCH", "/pages/plan", edit);
    browser.wait(
        "the other drawing",
        "document.querySelectorAll('.drawing iframe').length === 2",
    );
    let now = top_of(&browser, read);
    assert!((now - 200.0).abs() < 2.0, "at {now}");
    assert_eq!(browser.see("fresh.length"), 0);
    assert!(browser.holds("kept.isConnected && loads === 0"));
    assert!(browser.holds("document.querySelectorAll('.drawing iframe')[1] === kept"));
    assert_eq!(
        browser.see("[...document.querySelectorAll('.long details')].map((one) => one.open)"),
        json!([false, true])
    );
    // The addresses lead where they say, the numbered ones too.
    for (address, text) in [("notes-3", "Notes"), ("2026-what-is-next", "2026")] {
        browser.run(&format!("location.hash = '#{address}'"));
        assert!(browser.holds(&format!(
            "document.querySelector(':target').closest('h2').textContent.startsWith('{text}')"
        )));
    }
    assert!(
        browser
            .holds("(location.hash = '#fn:1') && document.querySelector('li > :target') !== null")
    );

    // In a comment, with an answer that comes while it is read.
    let (key, _) = site.card("Talked about");
    site.comment(&key, &format!("First.\n\n{words}"));
    site.comment(
        &key,
        &format!("## 1st: why?\n\n{words}## Notes\n\n{words}## Notes\n\n{words}"),
    );
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.wait(
        "the stream",
        "document.documentElement.dataset.stream === 'on'",
    );
    let read = ".comment h2[id$=\"-1st-why\"]";
    scroll_to(&browser, read, 250);
    let description = json!({ "description": format!("## Notes\n\n{words}{words}") });
    site.agent("PATCH", &format!("/cards/{key}"), description);
    site.comment(&key, "## An answer\n\nYes.");
    browser.wait(
        "the answer",
        "document.querySelectorAll('.comment').length === 3",
    );
    browser.wait("the description", "document.querySelector('#notes')");
    let now = top_of(&browser, read);
    assert!((now - 250.0).abs() < 2.0, "in a comment: at {now}");
    // The comment is new, and nothing in it.
    assert!(browser.holds("!document.querySelector('.markdown .is-new')"));
    assert!(browser.holds("document.querySelector('.comment:last-of-type, .comment:last-child').closest('.is-new') !== null"));
}

/// A slow connection, stood in for by keeping what the frame of a drawing asks for from being heard.
#[test]
#[ignore = "needs ChromeDriver"]
fn the_text_of_a_diagram_stays_until_it_is_drawn() {
    let site = Site::new();
    let (key, _) = site.card("Slow");
    site.comment(&key, "```mermaid\nflowchart LR\n  A --> B\n```");
    let browser = Browser::of(&site);
    let hold = "window.held = [];
        addEventListener('message', (event) => {
            if (event.data !== 'ready' || !held) return;
            event.stopImmediatePropagation();
            held.push(event);
        });";
    browser.chrome(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": hold }),
    );
    browser.open(&site.url(&format!("/w/casa/cards/{key}")));
    browser.wait("its frame", "held.length");
    assert!(browser.holds("document.querySelector('.diagram details').open"));
    assert!(browser.holds("!document.querySelector('.diagram .drawing')"));
    browser.run(
        "const { source, data } = held[0];
         held = null;
         dispatchEvent(new MessageEvent('message', { source, data }));",
    );
    browser.wait("the drawing", "document.querySelector('.diagram .drawing')");
    assert!(browser.holds("!document.querySelector('.diagram details').open"));
}

/// The reader's side of an agent that works on a diagram.
#[test]
#[ignore = "needs ChromeDriver"]
fn an_edited_diagram_stays_as_the_reader_left_it() {
    let site = Site::new();
    let drawn =
        |name: &str| format!("Before.\n\n```mermaid\nflowchart TD\n  A --> {name}\n```\n\nAfter.");
    let page = json!({ "title": "Plan", "body": drawn("One") });
    site.agent("POST", "/pages", page);
    let edit = |body: String| {
        let page = site.agent("GET", "/pages/plan", json!({}));
        let edit = json!({ "body": body, "base_version": page["version"] });
        site.agent("PATCH", "/pages/plan", edit);
    };
    let browser = Browser::of(&site);
    browser.follow(&site.url("/w/casa/pages/plan"));
    browser.wait("the drawing", "document.querySelector('.drawing')");
    // At each frame: whether there is a drawing, and where what is below it is.
    browser.run(
        "window.errors = []; window.gone = 0; window.jumps = 0;
         addEventListener('error', ({ message }) => errors.push(message));
         addEventListener('unhandledrejection', ({ reason }) => errors.push(String(reason)));
         window.last = () => [...document.querySelectorAll('.markdown > p')].at(-1).getBoundingClientRect().top;
         const was = last();
         (function look() {
            gone += !document.querySelector('.drawing');
            jumps += Math.abs(last() - was) > 2;
            requestAnimationFrame(look);
         })();",
    );
    let has = |name: &str| {
        format!("document.querySelector('.diagram pre').textContent.includes('{name}') && !document.querySelector('.coming')
            && document.querySelector('.larger').id === document.querySelector('.diagram details').id + ':larger'")
    };
    for name in ["Two", "One", "Two"] {
        edit(drawn(name));
        browser.wait(name, &has(name));
        assert!(
            browser.holds("!document.querySelector('.diagram details').open"),
            "{name}"
        );
    }
    assert_eq!(browser.see("[gone, jumps]"), json!([0, 0]));

    // Open, it stays open.
    browser.click(".diagram summary");
    for name in ["One", "Two"] {
        edit(drawn(name));
        browser.wait(name, &has(name));
        assert!(
            browser.holds("document.querySelector('.diagram details').open"),
            "{name}"
        );
    }
    browser.click(".diagram summary");
    // A mistake shows the text, and its correction puts it away again.
    edit(drawn("|oops"));
    browser.wait("what is wrong", "document.querySelector('.failed')");
    assert!(browser.holds("document.querySelector('.diagram details').open"));
    edit(drawn("Right"));
    browser.wait("the right one", "document.querySelector('.drawing')");
    assert!(browser.holds("!document.querySelector('.diagram details').open"));

    // Edits that come while it is being drawn.
    for i in 0..12 {
        edit(drawn(&format!("Fast{i}")));
        std::thread::sleep(Duration::from_millis(30 * (i % 4)));
    }
    // The same text again, while its drawing may be on its way.
    edit(format!("{}\n\nMore.", drawn("Fast11")));
    browser.wait("the last", &has("Fast11"));
    assert_eq!(browser.see("errors"), json!([]));

    // Larger, while it is edited.
    browser.click(".diagram .larger");
    browser.wait(
        "the viewer",
        "document.querySelector('.viewer[open] .stage iframe')",
    );
    edit(drawn("Meanwhile"));
    browser.wait("the edit", &has("Meanwhile"));
    browser.press(ESCAPE);
    browser.wait("the end", "!document.querySelector('.viewer[open]')");
    browser.wait(
        "the focus",
        "document.activeElement.matches('.diagram .larger')",
    );
}

#[test]
#[ignore = "needs ChromeDriver"]
fn a_wide_diagram_opens_where_it_begins() {
    let site = Site::new();
    let (key, _) = site.card("Wide");
    let boxes: String = (1..=150).map(|i| format!("  Root --> Box{i}\n")).collect();
    site.comment(&key, &format!("```mermaid\nflowchart TD\n{boxes}```"));
    let browser = Browser::of(&site);
    browser.open(&site.url(&format!("/w/casa/cards/{key}")));
    browser.wait("the drawing", "document.querySelector('.drawing')");
    assert!(browser.holds("document.querySelector('.drawing').scrollWidth > 5000"));
    let place = browser.see("(({ scrollLeft, clientWidth }) => [scrollLeft, clientWidth])(document.querySelector('.drawing'))");
    let (from, width) = (place[0].as_f64().unwrap(), place[1].as_f64().unwrap());
    let frame = browser.see("document.querySelector('.drawing iframe')");
    browser.post("frame", &json!({ "id": frame }));
    let root = browser.see("(({ left, right }) => [left, right])(document.querySelector('.node').getBoundingClientRect())");
    let (left, right) = (root[0].as_f64().unwrap(), root[1].as_f64().unwrap());
    assert!(
        from < left && right < from + width,
        "{left} to {right}, from {from}"
    );
}

/// The width of a phone, and a finger.
#[test]
#[ignore = "needs ChromeDriver"]
fn a_text_on_a_phone_is_covered_by_nothing() {
    let site = Site::new();
    let (key, _) = site.card("Code");
    let line = "const a_line_that_is_as_long_as_a_phone_is_wide = 'and longer still than that';";
    site.comment(
        &key,
        &format!(
            "```js\n{line}\n```\n\n$$\\begin{{cases}} 1 & x>0 \\\\ 0 & x \\le 0 \\end{{cases}}$$"
        ),
    );
    let browser = Browser::of(&site);
    let phone = json!({"width": 390, "height": 800, "deviceScaleFactor": 1, "mobile": true});
    browser.chrome("Emulation.setDeviceMetricsOverride", phone);
    browser.chrome(
        "Emulation.setTouchEmulationEnabled",
        json!({ "enabled": true }),
    );
    browser.open(&site.url(&format!("/w/casa/cards/{key}")));
    assert!(browser.holds("matchMedia('(hover: none) and (pointer: coarse)').matches"));
    browser.wait(
        "its style",
        "getComputedStyle(document.querySelector('.code button')).position === 'absolute'",
    );
    let covered = "document.querySelector('.code button').getBoundingClientRect().bottom
        - document.querySelector('.code code').getClientRects()[0].top";
    assert!(
        browser.holds(&format!("{covered} <= 0")),
        "{}",
        browser.see(covered)
    );
    // The columns of a formula.
    let gap = "((cells) => cells[1].firstElementChild.getBoundingClientRect().left
        - cells[0].firstElementChild.getBoundingClientRect().right)(document.querySelectorAll('mtd'))";
    assert!(
        browser.see(gap).as_f64().unwrap() > 10.0,
        "{}",
        browser.see(gap)
    );
}

/// Whatever a diagram asks for, nobody hears of it, and the page goes on.
#[test]
#[ignore = "needs ChromeDriver"]
fn a_hostile_diagram_reaches_nobody() {
    let site = Site::new();
    let (key, _) = site.card("Hostile");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let evil = format!("http://{}", listener.local_addr().unwrap());
    let branches: String = (0..1500).map(|i| format!("  n{i}\n")).collect();
    let many = |name: &str| {
        (0..300)
            .map(|i| format!("{name}{i}"))
            .collect::<Vec<_>>()
            .join(" & ")
    };
    let diagrams = [
        format!(
            "%%{{init: {{\"securityLevel\": \"loose\", \"themeCSS\": \"@import url({evil}/a.css); * {{ background: url({evil}/b) }}\"}}}}%%\nflowchart LR\n  A --> B"
        ),
        format!(
            "flowchart LR\n  A[\"<img src='{evil}/c.png' onerror='top.hit = 1'>\"] --> B[\"<script>top.hit = 1</script>b\"]"
        ),
        format!("flowchart LR\n  A --> C@{{ img: \"{evil}/d.png\", label: \"x\", w: 60, h: 60 }}"),
        format!(
            "flowchart LR\n  A --> B\n  click A \"{evil}/e\" _self\n  click B href \"javascript:top.hit = 1\""
        ),
        format!(
            "flowchart LR\n  A --> B\n  style A fill:url({evil}/f)\n  linkStyle 0 stroke:url({evil}/g)"
        ),
        format!(
            "sequenceDiagram\n  participant A\n  link A: x @ {evil}/h\n  A->>A: <iframe src='{evil}/i'></iframe>"
        ),
        format!("mindmap\n  root\n{branches}"),
        format!("flowchart LR\n  {} --> {}", many("a"), many("b")),
    ];
    for diagram in &diagrams {
        site.comment(&key, &format!("```mermaid\n{diagram}\n```"));
    }
    let browser = Browser::of(&site);
    browser.run("window.name = 'x'");
    browser.follow(&site.url(&format!("/w/casa/cards/{key}")));
    browser.run("window.worst = 0; window.last = performance.now();
        setInterval(() => { const now = performance.now(); worst = Math.max(worst, now - last); last = now; }, 20)");
    for _ in 0..4 {
        // Each wait is of some seconds, and the largest take theirs.
        let done = "document.querySelectorAll('.drawing, .failed').length";
        if browser.see(done) == diagrams.len() {
            break;
        }
        std::thread::sleep(Duration::from_secs(4));
    }
    browser.wait(
        "all of them",
        &format!(
            "document.querySelectorAll('.drawing, .failed').length === {}",
            diagrams.len()
        ),
    );
    assert!(
        browser.holds("window.hit === undefined && location.pathname.startsWith('/w/casa/cards/')")
    );
    assert!(browser.holds("document.querySelectorAll('.drawing').length >= 3"));
    let error = listener.accept().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert!(browser.holds("worst < 3000"), "{}", browser.see("worst"));
}

// ---- What is shown once, copied and counted ----

#[test]
#[ignore = "needs ChromeDriver"]
fn a_token_is_copied_whole_and_not_made_again() {
    let site = Site::new();
    let browser = Browser::of(&site);
    let session = auth::log_in(&site.w.app, "root", PASSWORD, "test").unwrap();
    let cookie = json!({"name": "feedme_session", "value": session, "path": "/", "httpOnly": true});
    browser.post("cookie", &json!({ "cookie": cookie }));
    browser.open(&site.url("/w/casa/connect"));
    browser.type_in("form input[name=name]", "newcomer");
    browser.click("form:has(input[name=name]) button");
    browser.wait("the token", "document.querySelector('[data-once]')");
    // Whoever follows a link comes back to the token.
    assert!(browser.holds(
        "[...document.querySelectorAll('main .hint a')].every((a) => a.target === '_blank')
            && document.querySelector('main .hint a')"
    ));
    let tokens = || site.w.count("SELECT count(*) FROM agent_tokens");
    let made = tokens();

    // The clipboard is stood in for: a headless browser has none to read from.
    browser.run(
        "Object.defineProperty(navigator, 'clipboard', { configurable: true,
            value: { writeText: async (text) => { window.copied = text; } } })",
    );
    let button = "[...document.querySelectorAll('.copy button')].find((b) => b.checkVisibility())";
    let words = browser.see(&format!("{button}.textContent"));
    browser.run(&format!("window.button = {button}; button.click()"));
    browser.wait("the copy", "window.copied !== undefined");
    assert!(
        browser.holds("copied === button.previousElementSibling.textContent && copied.length > 20")
    );
    browser.wait("the word", "button.textContent === button.dataset.done");
    browser.wait(
        "the words again",
        &format!("button.textContent === {words}"),
    );

    // Loading the page again is not sending the form again.
    browser.post("refresh", &json!({}));
    browser.wait("a page", "document.readyState === 'complete'");
    assert_eq!(tokens(), made);
}

#[test]
#[ignore = "needs ChromeDriver"]
fn times_are_counted_as_the_server_counts_them() {
    let site = Site::new();
    // Around each change of unit. Some seconds on, so that the minute does not turn during the test.
    let minutes = [
        0, 1, 2, 59, 60, 61, 119, 120, 1439, 1440, 2879, 2880, 10079, 10080, 20000,
    ];
    for age in minutes {
        let (_, id) = site.card(&format!("Of {age}"));
        let sql = "UPDATE cards SET updated_at = (unixepoch() - ?1 * 60 - 10) * 1000 WHERE id = ?2";
        site.w.execute(sql, (age, id)).unwrap();
    }
    let browser = Browser::of(&site);
    // The page counts every 30 seconds. Here, when it is told to.
    let source = "const set = window.setInterval;
        window.setInterval = (f, time) => { if (time === 30000) window.tick = f; else return set(f, time); }";
    browser.chrome(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": source }),
    );
    for language in ["en", "pt-BR", "en-XA"] {
        browser.chrome("Network.enable", json!({}));
        let headers = json!({"headers": {"Accept-Language": language}});
        browser.chrome("Network.setExtraHTTPHeaders", headers);
        browser.follow(&site.url("/w/casa/board"));
        assert_eq!(browser.see("document.documentElement.lang"), language);
        let words = "[...document.querySelectorAll('.card time')].map((time) => time.textContent)";
        let server = browser.see(words);
        assert_eq!(server.as_array().unwrap().len(), minutes.len());
        browser.run("for (const time of document.querySelectorAll('.card time')) if (/\\d+\\s(min|h|d)|now|agora|⟦/.test(time.textContent)) time.textContent = '?'; tick()");
        assert_eq!(browser.see(words), server, "{language}");
    }
}
