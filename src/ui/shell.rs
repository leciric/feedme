use maud::{Html, html};

use super::brand::symbol;
use super::{Sample, Who, avatar};
use crate::Language;
use crate::texts::say;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Board,
    Wiki,
    Activity,
    Agents,
    Search,
}

impl Nav {
    const ALL: [Self; 5] = [
        Self::Board,
        Self::Wiki,
        Self::Activity,
        Self::Agents,
        Self::Search,
    ];

    /// The label, the path under the workspace, and the icon's outline on a 16-unit grid.
    fn parts(self, lang: Language) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Board => (
                say!(lang, shell::board),
                "board",
                "M2.5 2.5h3v11h-3zM6.5 2.5h3v7h-3zM10.5 2.5h3v9h-3z",
            ),
            Self::Wiki => (
                say!(lang, shell::wiki),
                "wiki",
                "M3.5 2.5h9v11h-9zM6 5.5h4M6 8h4",
            ),
            Self::Activity => (
                say!(lang, shell::activity),
                "activity",
                "M1.5 8.5h3l2-5 3 9 2-4h3",
            ),
            Self::Agents => (
                say!(lang, shell::agents),
                "agents",
                "M3 5.5h10v8H3zM8 5.5v-3M6 8.5v2M10 8.5v2",
            ),
            Self::Search => (
                say!(lang, shell::search),
                "search",
                "M7 2.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zM10.5 10.5l3 3",
            ),
        }
    }
}

pub struct Shell<'a> {
    pub lang: Language,
    pub workspace: (&'a str, &'a str),
    /// Every workspace the person can switch to, as (slug, name).
    pub workspaces: &'a [(String, String)],
    pub user: &'a str,
    /// Instance admins get the way to /admin.
    pub is_admin: bool,
    /// All that the person did here.
    pub user_href: &'a str,
    pub csrf: &'a str,
    pub current: Nav,
    /// The page's own address, to come back to in another language, or with the sidebar in its other state.
    pub here: &'a str,
    /// The sidebar is only its icons. A narrow screen has bars instead, and nothing of it.
    pub collapsed: bool,
    /// The button that collapses it brought this page, and keeps the focus.
    pub toggled: bool,
}

/// The navigation: a sidebar, or a top bar plus a bottom bar on a narrow screen.
pub fn navigation(shell: &Shell) -> Html {
    let lang = shell.lang;
    let (slug, name) = shell.workspace;
    // The words are still there to be read out, but cut off: whoever sees the icons gets them on hover.
    let title = |words| shell.collapsed.then_some(words);
    html! {
        header.shell {
            button.switcher type="button" popovertarget="workspaces" title=[title(name)] {
                (symbol())
                span.name { (name) }
                span.chevron aria-hidden="true" {}
            }
            div.menu #workspaces popover {
                @for (other, name) in shell.workspaces {
                    a href={ "/w/" (other) "/board" } aria-current=[(other == slug).then_some("true")] {
                        (name)
                    }
                }
                @if shell.is_admin { a.apart href="/admin" { (say!(lang, shell::administration)) } }
            }
            nav aria-label=(say!(lang, shell::main)) {
                @for item in Nav::ALL {
                    @let (label, path, icon) = item.parts(lang);
                    a href={ "/w/" (slug) "/" (path) } title=[title(label)]
                      aria-current=[(item == shell.current).then_some("page")] {
                        svg viewBox="0 0 16 16" aria-hidden="true" { path d=(icon) {} }
                        (label)
                    }
                }
            }
            div.me {
                a.who href=(shell.user_href) {
                    (avatar(lang, Who::Human(shell.user)))
                    span.name { (shell.user) }
                }
                (language_switch(lang, shell.csrf, shell.here))
                form.logout method="post" action="/logout" {
                    (csrf_field(shell.csrf))
                    button.quiet title=[title(say!(lang, shell::log_out))] {
                        svg viewBox="0 0 16 16" aria-hidden="true" { path d="M6.5 2.5h-4v11h4M6 8h7.5M10.5 5l3 3-3 3" {} }
                        (say!(lang, shell::log_out))
                    }
                }
                (sidebar_switch(shell))
            }
        }
    }
}

/// Collapses the sidebar to its icons, or expands it. No script: it sets a cookie and leads back to `here`.
fn sidebar_switch(shell: &Shell) -> Html {
    let (value, label) = if shell.collapsed {
        ("expanded", say!(shell.lang, shell::expand_sidebar))
    } else {
        ("collapsed", say!(shell.lang, shell::collapse_sidebar))
    };
    html! {
        form.fold method="post" action="/workspaces/sidebar" {
            (csrf_field(shell.csrf))
            input type="hidden" name="next" value=(shell.here);
            button.quiet name="sidebar" value=(value) aria-expanded=(!shell.collapsed)
              title=[shell.collapsed.then_some(label)] autofocus[shell.toggled] {
                svg viewBox="0 0 16 16" aria-hidden="true" { path d="M2 3h12v10H2zM6 3v10" {} }
                (label)
            }
        }
    }
}

/// The languages, each named in itself, behind a button with the one of the page. It leads back to `here`. No script:
/// the list is a popover, and each language in it sends the form.
pub fn language_switch(lang: Language, csrf: &str, here: &str) -> Html {
    html! {
        form.language method="post" action="/login/language" {
            (csrf_field(csrf))
            input type="hidden" name="next" value=(here);
            button.quiet type="button" popovertarget="languages" title=(say!(lang, shell::change_language)) {
                svg viewBox="0 0 16 16" aria-hidden="true" {
                    path d="M8 1.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM1.5 8h13M8 1.5c-5 5-5 8 0 13M8 1.5c5 5 5 8 0 13" {}
                }
                span.unseen { (say!(lang, shell::change_language)) }
                span.name lang=(lang.code()) { (lang.name()) }
            }
            div.menu.languages #languages popover role="group" aria-label=(say!(lang, shell::language)) {
                @for other in Language::offered() {
                    button.quiet name="language" value=(other.code()) lang=(other.code()) dir=(other.direction())
                      aria-current=[(other == lang).then_some("true")] { (other.name()) }
                }
            }
        }
    }
}

/// Every form that posts needs this: `web::CsrfForm` refuses it otherwise.
pub fn csrf_field(token: &str) -> Html {
    html! { input type="hidden" name="csrf" value=(token); }
}

/// The page's heading row. With `live`, it shows whether the page is following events,
/// and live.js tells a screen reader when that changes.
pub fn page_header(lang: Language, title: &str, live: bool) -> Html {
    page_header_with(lang, title, live, html! {})
}

/// `page_header`, with links to what else can be done here at its end.
pub fn page_header_with(lang: Language, title: &str, live: bool, links: Html) -> Html {
    html! {
        div.page-header {
            h1 { (title) }
            @if live { span.live { span.on { (say!(lang, shell::live)) } span.off { (say!(lang, shell::reconnecting)) } } }
            (links)
        }
    }
}

pub fn samples(lang: Language) -> Vec<Sample> {
    let workspaces = [
        ("casa".into(), say!(lang, design::home).into()),
        ("loja".into(), say!(lang, design::shop).into()),
    ];
    let shell = Shell {
        lang,
        workspace: ("casa", say!(lang, design::home)),
        workspaces: &workspaces,
        user: "Ana Lima",
        is_admin: false,
        user_href: "#",
        csrf: "",
        current: Nav::Board,
        here: "/design",
        collapsed: false,
        toggled: false,
    };
    vec![(
        say!(lang, design::navigation),
        html! { div.shell-sample { (navigation(&shell)) } },
    )]
}
