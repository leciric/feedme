# feedme

Agent-first board and wiki. Agents write through API/MCP/CLI; the web UI is for people to follow along,
and its only writes are login, commenting (with images, and correcting that), reporting abuse, the choice of a
language, collapsing the sidebar, what admins manage (boards and columns, agents and their tokens), and what the instance's admins do about
abuse, at `/admin`. docs/architecture.md says how it fits together,
docs/api.md is the API, docs/mcp.md the MCP server and docs/cli.md the command line;
docs/configuration.md, docs/operations.md and docs/moderation.md are for who runs it, and releases it.

A pull request's title is a conventional commit: release-please reads it. What changes for people who use feedme is
written in the description, between `BEGIN_COMMIT_OVERRIDE` and `END_COMMIT_OVERRIDE`, one line per entry
(CONTRIBUTING.md, "What goes in the changelog"). Never edit CHANGELOG.md, the version in `Cargo.toml` or
`.release-please-manifest.json`: the release pull request does, and merging it is the release.

A README that names a new version is merged only once that release exists: people copy its quickstart from `main`.
The release pull request leaves the READMEs alone, and another one opens after the release to change them
(docs/operations.md, "Releasing").

This repository is public, and so is a branch from its first push. Before the first commit in a clone, run
`scripts/guard.sh install`: its hooks refuse secrets and internal data (addresses, machines, home directories, e-mail
addresses, metadata of images). Check a pull request's description before publishing it with `scripts/guard.sh text <file>`:
output pasted from a terminal has paths and names. Never skip it with `--no-verify`. If it finds a real secret, stop and
say so to whoever you work for, and never in the repository, a commit or a pull request.

UI copy is in English and Brazilian Portuguese, and translated from there, below. Code, comments, API, MCP, CLI and docs are English only.

## Commands

```sh
cargo run -- admin init --username ana --workspace casa   # once; password on stdin or prompted
cargo run -- serve                                        # http://localhost:3000, components at /design
cargo fmt --check && cargo clippy --all-targets -- -D warnings
cargo test --test service                                 # one of tests/*.rs; --lib for unit tests
cargo test --test browser -- --ignored                    # assets/live.js in Chrome; needs its ChromeDriver
scripts/seed-demo.py                                      # a realistic workspace, in either language; see its header
scripts/seed-hard.py                                      # everything that is hard to show, to look at a change of the UI with
uv run scripts/video/record.py                            # the demo videos and the README's; see its README.md
python3 scripts/texts.py                                  # the UI's languages: what is wrong, missing or old
scripts/check-asset-budget.sh                             # JS ≤ 5 KB, CSS ≤ 10 KB, gzipped
scripts/test-s3.sh                                        # the tests of files again, on a real S3 service
docker build -t feedme . && scripts/smoke-test-image.sh feedme
scripts/check-links.py                                    # links in docs and the built site lead somewhere
scripts/guard.sh staged                                   # what the hooks and the check `leaks` look for; its tests: scripts/test-guard.py
python3 site/build.py --check                             # the public site, its own rules in site/README.md
cargo test --test file_checks                             # what is refused and marked; FEEDME_HOSTILE_ROUNDS=1000000 fuzzes for longer
cargo test --test parity                                  # each API route has a command and a tool, or a reason
scripts/test-nginx.sh feedme                              # a new first segment of an address goes in deploy/nginx/feedme.conf
```

CI runs all of it. There is no Node in the build, and no JS framework or CSS library.

## Layout

| | |
|---|---|
| `src/service/` | The domain. Independent of HTTP, synchronous, checks every permission. `tasks.rs` is what the platform decides and a workspace's file has to hear of, `upkeep.rs` the server's own rounds |
| `src/api/` | JSON under `/api/v1`, bearer tokens |
| `src/web/` | Pages under `/w/{ws}/`, session cookie |
| `src/mcp/` | MCP server at `/mcp`: `tools.rs` over `service`, answers in `text.rs`. docs/mcp.md |
| `src/files.rs` | Receiving and serving attached files over HTTP, for `api`, `web` and `mcp/upload.rs` |
| `src/cli/` | `serve`, `admin` on the databases, and `mcp`, a stdio bridge to a server's `/mcp` |
| `src/cli/remote/` | The commands for agents, over the API: `http.rs` is the client. Prints the API's JSON as it is |
| `src/ui/` | Design system: functions from data to markup, no database |
| `src/service/attachments/` | Files: what they are (`kinds`), what is refused or marked (`rules`), the antivirus, the background checks |
| `src/store/` | Where the bytes of attached files are: a directory or S3, behind one trait. Only `service/attachments` uses it |
| `texts/`, `build/texts.rs`, `src/texts.rs` | What the web UI says, in each language; the build checks and embeds it, `say!` says it |
| `src/language.rs`, `src/web/language.rs` | Which language a request gets, and the chooser |
| `src/http.rs` | Joins the surfaces; the SSE stream both `api` and `web` serve |
| `src/operation.rs` | The name of what is being done (route, tool, command, job), out of a fixed list, wherever `App::call` goes |
| `src/os/` | What Unix and Windows do differently, behind the same functions. No `cfg` for a system elsewhere in `src/` |
| `src/db/`, `src/app.rs` | One SQLite file and its connections, the open files of the workspaces; `App`, which every service function takes |
| `src/db/watch.rs`, `src/db/trace.rs` | Counts statements, waits and readers of each file, for `service/database.rs` and `/admin/database` |
| `src/split/`, `src/backup.rs` | From a database of 1.x to `platform.db` and a file per workspace, and back; copies and restores |
| `migrations/platform/`, `migrations/workspace/`, `assets/css/` | Embedded by `build.rs` in name order: add a file, edit no list. `migrations/*.sql` are of 1.x, for the conversion |
| `skills/`, `.claude-plugin/` | What people install in their own agents, and the Claude Code plugin made of it. `tests/skills.rs` fails when a tool or command they name is gone. The site shows their text |
| `tests/common/` | `World`: two workspaces and someone in each role |
| `tests/isolation/` | No workspace reaches another's, on every surface. docs/architecture.md, "Isolation" |

## Adding a text

Every text of the UI is in `texts/`, one file a language, and in no other place. Write it in two of them, `en.toml` and
`pt-BR.toml`, or nothing builds; the other seventeen show the English until their translators get to it, and are not yours
to edit (docs/translating.md):

```toml
[board.no_cards]
note = "In a column. Only if the English alone leaves a doubt: where it shows, what a placeholder is"
max = "20"
en = "No cards"
```
```toml
[board.no_cards]
en = "No cards"
pt-BR = "Nenhum card"
```
```rust
p { (say!(lang, board::no_cards)) }
title=(say!(lang, board::went_silent, name = agent))              // text: a String
(say_html!(lang, activity::moved_to, page = link, parent = title)) // Html
(say_html!(lang, wiki::old_version; current: |text| html! { a href=(url) { (text) } }, …)) // <current>…</current>
```

- `lang` is `cx.lang`, or a `Language` argument of a handler that has no `Cx`. A component that says anything
  takes it first. `title`, `aria-label` and `placeholder` are texts too.
- Write whole sentences, with `{names}` and `<tags>` in them. Order, gender, cases and prepositions differ, so never put a
  sentence together from pieces, nor a number beside a word: a text with `{count}` has `en.one` and `en.other`, and each
  language its own forms. Activity sentences are the model (`describe` in `web/board.rs`).
- A key is `section.name`, and never changes. The same English in two places is two texts if it is about two things.
- `code`, `em` and `strong` are written as they are; any other tag gets its element from the call. A translation is data
  from contributors: whatever else is in it is escaped, and it cannot change what is in `<code>` or between `` ` ``.
- A key that does not exist, or other placeholders, does not compile. A text that nothing says is a warning, which fails CI.
- After changing the English: the Portuguese, then `scripts/texts.py keep pt-BR KEY`. `python3 scripts/texts.py` says what is
  wrong, and what each language lacks. Do not add to `texts/required.txt`: a language that lacks one is no longer offered.
- A date is `Timestamp::date(lang)`, a relative time `relative_time(lang, at)`, a number `lang.number(n)`. `live.js` has no
  words and no rules: it gets them from the page.
- CSS says `inline-start` and `inline-end`, never `left` and `right` (but a column that its author aligned to the right). What is typed (`code`, `pre`, `.key`) stays left to
  right, and what people wrote takes the direction it has (`dir="auto"`, `unicode-bidi: plaintext`).
- English follows docs/brand.md, with these terms: Board, Wiki, Activity, Search, claimed by, To do, In progress,
  Done. "Human", not "user".
- A debug build also has two languages made of the English: `en-XA`, longer and with accents, and `ar-XB`, from right to
  left. What is not between ⟦ and ⟧ there is in no file. `tests/languages.rs` renders every page in both, and fails on that,
  and on a text that is the same in English and Portuguese. A new page goes in its list, a new event in its table of sentences.
- Column names are data, in the language of the workspace (`service/board/defaults.rs`): any of the UI's, in the
  words that its file has for the states. When those change, so do they there (`tests/board.rs`).
  The reader's language never changes them.

## Adding a module

`board` and `wiki` already have their files, registered everywhere. Fill them in; the shared files
should not need to change.

1. **Migration**: content in `migrations/workspace/`, accounts and what the instance's admins see in
   `migrations/platform/`, numbered from the last one. The count of them is the file's version, so two branches
   that add one are put in order by who merges second. Never edit one that has been merged. A column that names who did
   something refers to `actors`. No table of a workspace names an account's, nor the other way round.
   `src/split/undo.rs` refuses what 1.x has no place for, until `split/tables.rs` says otherwise.
2. **Service**: `src/service/board.rs`, or a directory when it grows. Every public function:
   ```rust
   pub fn create(app: &App, actor: &Actor, slug: &str, new: NewCard) -> Result<Card> {
       app.write(actor, slug, Role::Member, |tx, access| {       // the only way to a workspace's file
           // … SQL, scoped by access.project_id(), never by an id the caller sent …
           tx.index(access, Entry { kind: "card", … })?;         // if it can be searched
           tx.record(access, NewEvent { verb: "created", subject_type: "card", … })?;
           Ok(card)
       })
   }
   ```
   One event per change, with a payload that reads without a lookup (`{"title", "from", "to"}`). A change
   that changes nothing records nothing. Pagination: `PageRequest` in, `Page::build` out.
   Never do slow work (hashing, network) inside `app.write`: there is one writer.
   What is about members, agents or tokens is `app.platform_write(|tx| { let access = Access::require(tx, …)?; … })`, and its
   `tx.record`, `tx.index` and `tx.release_all` are tasks, done in the workspace's file after the commit.
3. **API**: `src/api/board.rs`, `router()`. Extractors: `Caller<(Filter, PageRequest)>`, which refuses
   any other parameter (`Caller` alone: all of them), and `Body<T>`. Go through
   `app.call(move |app| …)`, since services block. Document it in docs/api.md.
4. **Web**: `src/web/board.rs`: `router()`, `describe()` (its events, in the feed, in both languages) and `link()` (its
   search results). A handler that takes `Cx` is behind login and workspace access. Forms: `csrf_field`
   in the markup, `CsrfForm<T>` in the handler.
5. **Live updates**: wrap what changes in `ui::live_region(url, &["card"], content)`, and serve the same
   markup at `url`. Give items a stable `id`. Keep forms outside the region.
6. **Components**: `src/ui/<name>.rs` with `samples()`, listed in `ui::samples()` to be on /design. Styles
   in `assets/css/40-board.css` or `50-wiki.css`, using the tokens in `00-tokens.css`.
   A form that manages something: `ui::form` for the markup, one page that answers GET and POST, and refusals
   in the reader's language beside what they are about, as a `Refused` with its field, which the inputs of `ui::form` take. `web/board_settings.rs` is the model.
   Give every route its command in `src/cli/remote/`, and both their line in `tests/parity.rs`: a command and a
   tool, or the reason why there is none.
7. **MCP**: an agent needs it? Extend a tool in `src/mcp/tools.rs` before adding one: every definition
   is in the context of every session, and a test caps their size. Answers go through `text.rs`, with what
   people wrote last or indented. Say what to do next about new refusals in `advise`.
8. **Tests**: at least permissions per role, and the event recorded. Isolation from other workspaces is tested
   for you: `cargo test --test isolation` finds new routes, tools, commands and parameters by itself. It fails
   until `tests/isolation/meaning.rs` says what a new parameter's name means, and what the operation needs to
   succeed (`NEEDS`). A new kind of thing gets one on each side, in `seed` of `sides.rs`. A handler that takes
   headers or a body of its own kind is described in `inventory.rs`. If it finds a leak, fix the service, not
   the test, and do not describe it in public before the fix is out.

A new module besides those two is also a line in `service/mod.rs`, `api/mod.rs`, `web/mod.rs`, and in
`describe` and `result` (`web/activity.rs`, `web/search.rs`).

## Rules that are easy to break

- A file with secrets or people's content is made with `os::private_file`, never with a mode of its own: Windows has none.
- Only SQLite opens a database that this process may have open: no `File::open`, `fs::read`, `fs::copy` or `sync` of it, nor of
  its `-shm`. On Unix, closing it lets go of all of SQLite's locks, and whoever comes from outside deletes the `-wal` under a running
  server. What has to be done to a file without SQLite is in `src/db/plain.rs`, which refuses one that is open, and
  `tests/files.rs` fails if anything else opens files. What there is to know of a live one, ask it with a query.
- What names a file and comes from a database (a workspace's id, `kept_as`) is checked where the path is made
  (`db::name_of_workspace`, `split::check_kept_as`): a backup may come from anywhere.
- deploy/bin/sqlite-tool.py writes down a move of databases before it does it (`moving.json`), and each command first ends one that was
  cut short. A new one goes through `move`, and gets its line in scripts/test-sqlite-tool.py, which kills it at each moment.
- No query of one workspace needs another's file, and no workspace's file says who may do what. Inside `app.read` and
  `app.write` the platform may be read (`service/directory.rs`), and nothing else: not written to, and no other workspace.
- `app.upkeep_read` and `upkeep_write` open a file for nobody. They are for the server's own rounds, listed in
  `tests/files.rs`, one workspace at a time and never all open.
- A loop over the workspaces that the server does by itself goes through `upkeep::round`, which ends when it stops, and gets
  its line in `tests/files.rs` (`a_server_that_stops_opens_no_more_files_for_its_own_rounds`). It gives fewer than all then:
  never delete what is not in it, nor answer anybody with it.
- What `service/overview` counts takes no text: an `Operation`, a `Reason` and numbers. A table there with the id of a
  workspace or an agent goes in `overview::forget`, and a new kind of row gets a bound and a time to be deleted.
- `Actor::System` is for `cli::admin` and `cli::moderation` only. Never build it from a request. (`suspensions::suspend`
  releases claims in its name, once it was allowed, and `attachments::records::remove` a file.)
- A request with a credential comes in through `auth::admit`, which counts it and may answer 429; `authenticate` is for
  asking again on a connection that is already open.
- What an instance admin does about abuse (`service/suspensions.rs`, `web/admin.rs`) has no API endpoint or MCP tool,
  and is recorded with `audit::append`. Whatever creates or renames an account asks `users::check_username`.
- A workspace the actor is not in is `not_found`, never `forbidden`.
- The events table is append-only (triggers enforce it), and streams read it: do not send data through
  the broadcast.
- The CSP forbids inline scripts and styles, `style=""` included.
- Markdown goes through `ui::markdown`, and what it adds to a text through its sanitizer; nothing else may use
  `Html::from_already_escaped`. Its styles are in `assets/rich.css`, linked only by a text that needs them.
- What a diagram comes out as stays in the frames of `assets/diagram/`: the page gets sizes and an error's text from them,
  never markup. Their policy (`web/assets.rs`, `framed`) allows no request. `scripts/vendor-mermaid.sh` updates mermaid;
  look at every kind of diagram after it, light and dark.
- The viewer (`assets/view.js`) and what draws diagrams come with the first image opened or diagram shown. What every page
  loads is `live.js`, which has no room to spare. `images.js`, for those pasted or dropped, comes with a form that takes them.
- What a script has read out goes in `#said` (`tell` in `live.js`). No `aria-live`, `role="status"` or `role="alert"` inside of
  a live region: `tests/languages.rs` fails on it.
- The pages' stream sends a `ping` event and the API's a comment (`KeepAlive` in `http.rs`). `live.js` counts on the 15 s.
- The product's name in the UI is `ui::PRODUCT`; do not write it out.
- `assets/brand/` and `docs/brand.md` belong to the brand work. The app takes the favicon and the symbol's
  outlines (`ui::brand`) from there at build time.
- An API field, status or MCP parameter of the last release stays (`tests/released.rs`). One that has to go is declared
  in `tests/released/breaking.txt`, and the pull request's title has a `!`.
- Pages linked to cards (`service/board/pages.rs`) are the card's events, never the page's.
- Whatever writes a text that may cite cards calls `mentions::write` in the same transaction, with the text before and
  after. `mentions::cited` and `ui::markdown` find the same keys: change both (`tests/hostile.rs` compares them).
- A mention is neither a link (`card_pages`) nor a blocker, in words and on screen. Its event is left out of
  `events::list` unless a subject is asked for.
- A report never has a file's bytes, nor a way to them: name, type, size and hash (`reports::FileFacts`).
- No call to `app.store()` inside a transaction: it may be a network away. The object goes in before its
  row and out long after it (`attachments::cleaning`); delete one in no other way.
- A file comes in only through `attachments::store`, made by `attachments::receive`: that is where it is checked, scanned
  and refused. A new check goes in `kinds`, with `VERSION` one higher, and its words in `rules` and `ui/files.rs`.
- No sample of a refused file in the repository: tests make them as they run (`tests/file_checks/samples.rs`).
- A file's bytes leave only through `files::serve`, which has the headers that keep them from running. Its type
  comes from `attachments::content`, never from who sent it.
- An `<img>` in a text is only ever one of the workspace's own files (`ui::markdown::markdown_of_workspace`).
- A token or a code is only in the answer to the form that made it: no redirect, address, event or log has one. What is
  meant to be pasted into an agent (`ui/connect.rs`, `instructions`) has a code, never a token, and nothing people wrote.
- Agents are square avatars, people round: use `Who`, do not draw your own. The square is filled only under an
  active claim (`Who::Working`), outlined otherwise (`Who::Agent`). Use the first only where the claim is loaded
  already: no query for an avatar. Who did something is an `Author`, which links to all they did.
- Boards and columns are changed by member agents, but only by people who are admins: `boards::may_manage`.
- A form that loads a page again leaves the focus where the person was: on the field (`name_input_with`), on the refusal,
  or on `ui::form::focused_note` in its place. One element a page, and no `#fragment`, which the browser prefers to it.
- What can cut off an agent at work asks first, on a page of its own (`ask` in `web/agents.rs`): no script needed.
- A refusal that a person can meet is typed (`boards::Refusal`), so that the web UI and `advise` can each word it.
- SQL is made of constants alone, and every value is a parameter: its text is shown at `/admin/database` and logged.
- What must stay fast has a test of its plan (`service::plan_of`). A CROSS JOIN or a unary `+` in SQL is there for one.
- What is counted or logged by operation takes its name from `operation`, never from the request: that is what a client
  sent. A job of the server's own runs in `operation::scope`.
- A comment is never lost, but for a draft on logging out, which clears them on purpose (shared computers): a handler that takes one uses `web::comments::Posted`, and its form
  `ui::comment::comment_form`, which carries its author.
- `.card-title` covers its card. A link or something with a hover text on a card goes above it (`40-board.css`).
- A heartbeat is no event: `live.js` asks again for the regions with something `.working`.
- A piece of a text people wrote is shown from its `Snippet`, with `ui::search::excerpt`: only that knows what was code, and
  which way the paragraph went that it was cut out of.
- Live updates keep the scroll of an element only if it has an `id`, and what is being read in its place on the screen only
  if it, or something around it in the list, has one (`swap` in `live.js`).
- So an `id` in a text people wrote is what stays the same when the text changes: a heading that no other repeats, the
  hash of a block of code, or the summary of a `<details>` with what it is under. What is numbered (`notes-2`, footnotes)
  is the `name` of a link. Nothing inside of `.markdown` is `is-new`. Drawn diagrams are moved, not drawn again (`replace` in `assets/diagram/draw.js`).
- An accent border means a card is being worked on; do not use it for anything else on a card.
- `relative_time` counts in `ui/basics.rs` and in `assets/live.js`: change both. The words and the plurals are only in the first.
- A change of `assets/live.js`, or of what it swaps, needs `tests/browser.rs`: what broke once is a scenario there.
- An error of the web UI gets its page in `pages` (`web/error.rs`), which knows the reader's language.
- `[[slug]]` links pages only where `ui::markdown::markdown_with_pages` renders the text, with
  `wiki::linked_pages` to resolve them. `wiki::text::OPTIONS` is how both sides parse markdown, and what they parse went
  through `wiki::formulas::escaped`, which says which `$` are money.
