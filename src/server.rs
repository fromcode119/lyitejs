//! A small HTTP server around one set of templates: `POST /render` and `GET /health`, around compiled
//! pages (see [`crate::program`]): `GET`/`POST /page/<name>`, and around a translated program (see
//! [`crate::logic`]): `POST /logic/<entry>`.
//! Run one process per site, each with its own user, so sites stay apart.
//!
//! Every connection has a deadline for its whole request, so a client that sends slowly is cut off
//! instead of holding the server, and the number of open connections has a ceiling.

use crate::program::Page;
use crate::Renderer;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

pub struct ServeOptions {
    /// The templates directory; its files are named by their path inside it.
    pub templates: PathBuf,
    /// More template directories, each under a name prefix: `("plugins/shop", dir)`.
    pub mounts: Vec<(String, PathBuf)>,
    /// `host:port`, or `unix:/path/to.sock`.
    pub listen: String,
    /// Connections served at the same time; more are answered 503 at once.
    pub max_connections: usize,
    /// The time a client has to send its whole request.
    pub request_timeout: Duration,
    /// Reload the templates when a file under the directory changes (for development).
    pub watch: bool,
    /// The largest request body accepted, in bytes.
    pub max_body: usize,
    /// The permission bits of a unix socket, set once it exists (e.g. `0o666`). `None` keeps what the
    /// process umask gives it. The socket's directory is what decides who can reach it, so a server run as
    /// one user and called by another sets this.
    pub socket_mode: Option<u32>,
    /// A directory of compiled pages, one folder (or link to one) per page name. `None` serves templates only.
    pub pages: Option<PathBuf>,
    /// Outputs kept for each computed part of a page.
    pub max_results: usize,
    /// Turns a page's HTML into the answer sent back, with its content type. Without it the answer is the
    /// HTML itself. This is where a host adds what its own pages need (a document head, its own JSON shape).
    pub finish: Option<Finish>,
    /// The token a client must send as `Authorization: Bearer <token>` to change a page (store a computed output,
    /// reload). `None` turns page changes off.
    pub write_token: Option<String>,
    /// The text of the values stored with `PUT /shared/<name>` that is kept at once, in bytes.
    pub max_shared_bytes: usize,
    /// A translated program (`program.json`, with its `program.data/` beside it) served at `POST /logic/<entry>`.
    pub program: Option<PathBuf>,
    /// What the program reads as `process.env`.
    pub program_env: serde_json::Value,
    /// A React app built by `lyite build`: its pages are rendered by the program and answered inside the app's own
    /// `index.html`, and its built files are served. `program` must be the app's program.
    pub app: Option<crate::app::site::Site>,
    /// Where a program's `fetch` may go. `None` leaves `fetch` off: every call is refused with the flag to set.
    pub fetch: Option<crate::fetch::Policy>,
    /// The address visitors reach this server at, given to an app's render as the origin of its request URL.
    /// Without it, the address the server listens on.
    pub origin: Option<String>,
}

impl ServeOptions {
    /// The origin a render's request URL has.
    pub fn origin(&self) -> String {
        match (&self.origin, self.listen.strip_prefix("unix:")) {
            (Some(origin), _) => origin.trim_end_matches('/').to_string(),
            (None, None) => format!("http://{}", self.listen),
            (None, Some(_)) => "http://localhost".to_string(),
        }
    }
}

/// See [`ServeOptions::finish`].
pub type Finish = Arc<dyn Fn(&Page, String) -> Result<(String, &'static str), String> + Send + Sync>;

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions {
            templates: PathBuf::from("templates"),
            mounts: Vec::new(),
            listen: "127.0.0.1:7070".into(),
            max_connections: 256,
            request_timeout: Duration::from_secs(10),
            watch: false,
            max_body: 8 << 20,
            socket_mode: None,
            pages: None,
            max_results: crate::program::DEFAULT_MAX_RESULTS,
            finish: None,
            write_token: None,
            max_shared_bytes: DEFAULT_MAX_SHARED_BYTES,
            program: None,
            program_env: serde_json::json!({}),
            app: None,
            fetch: None,
            origin: None,
        }
    }
}

const MAX_HEADER_BYTES: usize = 16 << 10;
/// Shared values kept at once; storing one more forgets the one used longest ago.
const MAX_SHARED: usize = 32;
/// The text of the shared values kept at once, in bytes; storing past it forgets the ones used longest ago (the
/// one just stored stays). The host stores a value it finds forgotten again.
pub const DEFAULT_MAX_SHARED_BYTES: usize = 8 << 20;

/// Values a client stored with `PUT /shared/<name>` and names in a render's `"shared"`, the one used last at the end.
#[derive(Default)]
struct Shared {
    values: std::collections::BTreeMap<String, (Arc<crate::frozen::Frozen>, usize)>,
    order: std::collections::VecDeque<String>,
    bytes: usize,
}

impl Shared {
    fn put(&mut self, name: String, value: crate::frozen::Frozen, bytes: usize, max_bytes: usize) {
        self.forget(&name);
        self.order.push_back(name.clone());
        self.values.insert(name, (Arc::new(value), bytes));
        self.bytes += bytes;
        while self.order.len() > 1 && (self.order.len() > MAX_SHARED || self.bytes > max_bytes) {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((_, size)) = self.values.remove(&oldest) {
                    self.bytes -= size;
                }
            }
        }
        crate::frozen::forget_unused();
    }

    fn forget(&mut self, name: &str) {
        self.order.retain(|stored| stored != name);
        if let Some((_, size)) = self.values.remove(name) {
            self.bytes -= size;
        }
    }

    /// The value stored under `name`, now the one used last.
    fn use_value(&mut self, name: &str) -> Option<Arc<crate::frozen::Frozen>> {
        let (value, _) = self.values.get(name)?;
        let value = value.clone();
        if let Some(at) = self.order.iter().position(|stored| stored == name) {
            if let Some(used) = self.order.remove(at) {
                self.order.push_back(used);
            }
        }
        Some(value)
    }
}

struct Loaded {
    renderer: Renderer,
    stamp: SystemTime,
}

fn newest_change(dir: &Path) -> SystemTime {
    let mut newest = SystemTime::UNIX_EPOCH;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let stamp = if path.is_dir() {
                newest_change(&path)
            } else if path.is_file() {
                entry.metadata().and_then(|m| m.modified()).unwrap_or(newest)
            } else {
                continue;
            };
            newest = newest.max(stamp);
        }
    }
    newest
}

fn load(options: &ServeOptions) -> Result<Loaded, String> {
    let stamp = newest_stamp(options);
    if (options.pages.is_some() || options.program.is_some()) && !options.templates.exists() {
        return Ok(Loaded {
            renderer: Renderer::builder().build(),
            stamp,
        });
    }
    let mut builder = Renderer::builder()
        .templates_dir(&options.templates)
        .map_err(|e| format!("{e:#}"))?;
    for (prefix, dir) in &options.mounts {
        builder = builder.templates_dir_as(prefix, dir).map_err(|e| format!("{e:#}"))?;
    }
    Ok(Loaded {
        renderer: builder.build(),
        stamp,
    })
}

fn newest_stamp(options: &ServeOptions) -> SystemTime {
    options
        .mounts
        .iter()
        .map(|(_, dir)| newest_change(dir))
        .fold(newest_change(&options.templates), SystemTime::max)
}

/// One render asked of the program: the entry, the request body as it arrived, and where the answer goes.
///
/// The body is parsed on the program's thread, not the connection's. That thread keeps the small blocks it
/// frees for reuse (`alloc`), so a request parsed elsewhere and freed there added its tens of thousands of small
/// blocks to the kept ones on every render, never to be asked for again: the process grew by megabytes a minute.
struct Job {
    work: Work,
    answer: mpsc::Sender<Progress>,
}

/// What the program's thread is asked to do.
enum Work {
    /// Render an entry with a `POST /logic/<entry>` body.
    Render { entry: String, body: Vec<u8> },
    /// Keep a value by name for later renders (`PUT /shared/<name>`).
    Keep { name: String, body: Vec<u8> },
}

/// What the program's thread tells a waiting request: that its render has begun, then how it ended, or that the
/// body was not a request at all.
enum Progress {
    Started,
    Done(Result<String, String>),
    Rejected(String),
    /// A value the render names is not kept (any more): the client stores it again and retries.
    NotKept(String),
    Kept,
}

/// The clock of a render whose body gives none: milliseconds since 1970.
fn clock_now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1e3)
}

/// Requests waiting for the program's thread; one more is answered 503 at once.
const MAX_QUEUED: usize = 64;

/// How long the program's thread has nothing to do before it gives back the memory its renders left behind
/// ([`crate::logic::World::rest`]). Long enough that the requests of one page view find the thread still warm.
const REST_AFTER: Duration = Duration::from_secs(2);

/// The translated program, run by a thread of its own. Its values are not shared between threads, so every
/// render goes through that thread, one at a time, in one world that stays: modules are evaluated by the first
/// render and keep their state, as in a Node process.
struct Program {
    jobs: mpsc::SyncSender<Job>,
    entries: Vec<String>,
}

impl Program {
    fn start(file: &Path, env: serde_json::Value, max_shared_bytes: usize) -> Result<Program, String> {
        let (jobs, queue) = mpsc::sync_channel::<Job>(MAX_QUEUED);
        let (ready, started) = mpsc::channel::<Result<Vec<String>, String>>();
        let file = file.to_path_buf();
        std::thread::Builder::new()
            .name("program".into())
            .spawn(move || {
                let logic = match crate::logic::Logic::from_file(&file) {
                    Ok(logic) => logic,
                    Err(message) => {
                        let _ = ready.send(Err(message));
                        return;
                    }
                };
                // Loading comes first, so what the loader frees goes back to the system; from here on this
                // thread keeps the small blocks its renders free, for reuse.
                crate::alloc::keep_freed_blocks();
                let world = logic.world(&env);
                world.limit_kept(max_shared_bytes);
                let mut entries: Vec<String> = logic.entries();
                entries.sort();
                let _ = ready.send(Ok(entries));
                run_loop(&world, queue);
            })
            .map_err(|e| format!("cannot start the program's thread: {e}"))?;
        let entries = started
            .recv()
            .map_err(|_| "the program's thread stopped while loading".to_string())??;
        Ok(Program { jobs, entries })
    }
}

fn run_loop(world: &crate::logic::World<'_>, queue: mpsc::Receiver<Job>) {
    // Whether the thread has worked since it last rested.
    let mut worked = false;
    loop {
        let job = if worked {
            match queue.recv_timeout(REST_AFTER) {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    world.rest();
                    worked = false;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match queue.recv() {
                Ok(job) => job,
                Err(mpsc::RecvError) => break,
            }
        };
        // A request that stopped waiting (it was answered 503) is not rendered.
        if job.answer.send(Progress::Started).is_ok() {
            let answer = match job.work {
                Work::Render { entry, body } => match world.render_body(&entry, &body, clock_now) {
                    Ok(html) => Progress::Done(Ok(html)),
                    Err(crate::logic::Unrendered::NotKept(name)) => Progress::NotKept(name),
                    Err(crate::logic::Unrendered::Failed(message)) => Progress::Done(Err(message)),
                    Err(crate::logic::Unrendered::Rejected(message)) => Progress::Rejected(message),
                },
                Work::Keep { name, body } => match world.keep_body(&name, &body) {
                    Ok(()) => Progress::Kept,
                    Err(message) => Progress::Rejected(message),
                },
            };
            let _ = job.answer.send(answer);
            world.collect_if_grown();
            worked = true;
        }
    }
}

/// `POST /logic/<entry>` with `{"args": [...], "now": <ms since 1970>}` answers what the entry returns: the HTML
/// of an element, a string as it is, anything else as JSON. Requests render one at a time: one that waits longer
/// than the request timeout for its turn, or finds `MAX_QUEUED` already waiting, is answered 503 and not rendered.
/// A render that runs longer than the timeout holds the only thread that renders, so the process then exits, for
/// whoever started it to start it again; so does a program whose thread has stopped.
fn route_logic(request: &Request, entry: &str, program: Option<&Program>, options: &ServeOptions) -> Response {
    let Some(program) = program else {
        return Response::text(404, "this server runs no program");
    };
    if request.method != "POST" {
        return Response::text(405, "method not allowed");
    }
    if !program.entries.iter().any(|e| e == entry) {
        return Response::text(404, format!("{entry} is not an entry of the program"));
    }
    let work = Work::Render {
        entry: entry.to_string(),
        body: request.body.clone(),
    };
    let started = Instant::now();
    match run_job(program, work, options, entry) {
        Ok(Progress::Done(Ok(body))) => Response {
            status: 200,
            kind: "text/plain; charset=utf-8",
            body,
            timing: Some(format!("{:.3}", started.elapsed().as_secs_f64() * 1e3)),
            ..Response::text(200, "")
        },
        // What went wrong goes to the log of whoever runs the process, not to the client.
        Ok(Progress::Done(Err(message))) => {
            eprintln!("lyite: {entry}: {message}");
            Response::text(500, "render failed")
        }
        Ok(Progress::NotKept(name)) => Response::text(409, format!("shared value not stored: {name}")),
        Ok(Progress::Rejected(message)) => Response::text(400, message),
        Ok(Progress::Started | Progress::Kept) => Response::text(500, "unexpected answer"),
        Err(response) => response,
    }
}

/// `PUT /shared/<name>` on a server that runs a program: the value is kept in the program's world, made into
/// its values once, for renders that name it in `"shared"`.
fn route_keep(request: &Request, name: &str, program: &Program, options: &ServeOptions) -> Response {
    let work = Work::Keep {
        name: name.to_string(),
        body: request.body.clone(),
    };
    match run_job(program, work, options, "a shared value") {
        Ok(Progress::Kept) => Response::text(204, ""),
        Ok(Progress::Rejected(message)) => Response::text(400, message),
        Ok(_) => Response::text(500, "unexpected answer"),
        Err(response) => response,
    }
}

/// Hands work to the program's thread and waits for how it ended. Work that waits longer than the request
/// timeout for its turn, or finds `MAX_QUEUED` already waiting, is answered 503 and not done. Work that runs
/// longer than the timeout holds the only thread, so the process then exits, for whoever started it to start it
/// again; so does a program whose thread has stopped.
fn run_job(program: &Program, work: Work, options: &ServeOptions, what: &str) -> Result<Progress, Response> {
    let (answer, answered) = mpsc::channel();
    let stopped = || -> ! {
        eprintln!("lyite: the program's thread has stopped; exiting");
        std::process::exit(1)
    };
    match program.jobs.try_send(Job { work, answer }) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => return Err(Response::text(503, "busy")),
        Err(mpsc::TrySendError::Disconnected(_)) => stopped(),
    }
    match answered.recv_timeout(options.request_timeout) {
        Ok(Progress::Started) => {}
        Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => stopped(),
        // Dropping `answered` tells the thread to skip this work when its turn comes.
        Err(mpsc::RecvTimeoutError::Timeout) => return Err(Response::text(503, "busy")),
    }
    match answered.recv_timeout(options.request_timeout) {
        Ok(Progress::Started) | Err(mpsc::RecvTimeoutError::Disconnected) => stopped(),
        Ok(progress) => Ok(progress),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("lyite: {what} did not finish in {:?}; exiting", options.request_timeout);
            std::process::exit(1);
        }
    }
}

/// The compiled pages, loaded by name. A publisher replaces one with `POST /page/<name>/reload`.
type Pages = RwLock<HashMap<String, Arc<RwLock<Page>>>>;

fn page_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn load_page(options: &ServeOptions, name: &str) -> Result<Page, String> {
    let dir = options.pages.as_ref().ok_or("this server has no pages")?.join(name);
    Page::load_with(&dir, options.max_results)
}

fn load_pages(options: &ServeOptions) -> Result<HashMap<String, Arc<RwLock<Page>>>, String> {
    let mut pages = HashMap::new();
    let Some(dir) = &options.pages else {
        return Ok(pages);
    };
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if page_name_ok(&name) && entry.path().join("program.json").is_file() {
            pages.insert(name.clone(), Arc::new(RwLock::new(load_page(options, &name)?)));
        }
    }
    Ok(pages)
}

/// May this request change a page? Only with the server's write token, compared in constant time.
fn may_write(request: &Request, options: &ServeOptions) -> Result<(), Response> {
    let Some(token) = options.write_token.as_deref().filter(|t| !t.is_empty()) else {
        return Err(Response::text(
            403,
            "page changes are off; start the server with a write token",
        ));
    };
    let sent = request
        .authorization
        .as_deref()
        .and_then(|a| a.strip_prefix("Bearer "))
        .unwrap_or("");
    let same = sent.len() == token.len() && sent.bytes().zip(token.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
    if same {
        Ok(())
    } else {
        Err(Response::text(401, "a page change needs the write token"))
    }
}

fn json(status: u16, value: serde_json::Value) -> Response {
    Response {
        status,
        kind: "application/json",
        body: value.to_string(),
        ..Response::text(status, "")
    }
}

/// `GET /page/<name>` renders with the data the page was published with, `POST /page/<name>` with the data in
/// the body. A computed part with no output for that data is 409 with `{"missing": {"page", "part", "key",
/// "values"}}`: the caller computes it and stores it with `PUT /page/<name>/computed/<part>` `{"key", "tree"}`,
/// then asks again.
fn route_page(request: &Request, rest: &str, pages: &Pages, options: &ServeOptions) -> Response {
    let (name, action) = rest.split_once('/').unwrap_or((rest, ""));
    if !page_name_ok(name) {
        return Response::text(400, "a page name is letters, digits, '-', '_' and '.'");
    }
    if (request.method.as_str(), action) == ("POST", "reload") {
        if let Err(refused) = may_write(request, options) {
            return refused;
        }
        return match load_page(options, name) {
            Ok(page) => match pages.write() {
                Ok(mut all) => {
                    all.insert(name.to_string(), Arc::new(RwLock::new(page)));
                    Response::text(204, "")
                }
                Err(_) => Response::text(500, "pages unavailable"),
            },
            Err(message) => Response::text(404, message),
        };
    }
    let found = pages.read().ok().and_then(|all| all.get(name).cloned());
    let page = match found {
        Some(page) => page,
        None => match load_page(options, name) {
            Ok(page) => {
                let page = Arc::new(RwLock::new(page));
                if let Ok(mut all) = pages.write() {
                    all.entry(name.to_string()).or_insert_with(|| page.clone());
                }
                page
            }
            Err(_) => return Response::text(404, format!("no page {name}")),
        },
    };
    if let Some(part) = action.strip_prefix("computed/") {
        if request.method != "PUT" {
            return Response::text(405, "method not allowed");
        }
        if let Err(refused) = may_write(request, options) {
            return refused;
        }
        let Ok(part) = part.parse::<usize>() else {
            return Response::text(400, "a computed part is a number");
        };
        let input: serde_json::Value = match serde_json::from_slice(&request.body) {
            Ok(input) => input,
            Err(error) => return Response::text(400, format!("body is not JSON: {error}")),
        };
        let (Some(key), Some(tree)) = (input.get("key").and_then(|k| k.as_str()), input.get("tree")) else {
            return Response::text(400, "\"key\" and \"tree\" are required");
        };
        // The key is the values' JSON; written again here, so any client's spelling of it matches the page's own.
        let Ok(key) = serde_json::from_str::<serde_json::Value>(key).map(|v| v.to_string()) else {
            return Response::text(400, "\"key\" is the JSON of the values");
        };
        let key = key.as_str();
        return match page.write() {
            Ok(mut page) if part < page.computed_parts() => {
                if page.store(part, key.to_string(), tree) {
                    Response::text(204, "")
                } else {
                    Response::text(409, "the page was published with this output; it is not replaced")
                }
            }
            Ok(_) => Response::text(404, format!("no computed part {part}")),
            Err(_) => Response::text(500, "page unavailable"),
        };
    }
    if !action.is_empty() {
        return Response::text(404, "not found");
    }
    let posted: Option<serde_json::Value> = match request.method.as_str() {
        "GET" => None,
        "POST" => match serde_json::from_slice(&request.body) {
            Ok(data) => Some(data),
            Err(error) => return Response::text(400, format!("body is not JSON: {error}")),
        },
        _ => return Response::text(405, "method not allowed"),
    };
    let started = Instant::now();
    let Ok(page) = page.read() else {
        return Response::text(500, "page unavailable");
    };
    let data = posted.as_ref().unwrap_or(&page.data);
    let html = match page.render(data) {
        Ok(html) => html,
        Err(missing) => {
            let values: serde_json::Value = serde_json::from_str(&missing.key).unwrap_or(serde_json::Value::Null);
            return json(
                409,
                serde_json::json!({ "missing": { "page": name, "part": missing.part, "key": missing.key, "values": values } }),
            );
        }
    };
    let (body, kind) = match &options.finish {
        Some(finish) => match finish(&page, html) {
            Ok(answer) => answer,
            Err(message) => return Response::text(500, message),
        },
        None => (html, "text/html; charset=utf-8"),
    };
    Response {
        status: 200,
        kind,
        body,
        timing: Some(format!("{:.3}", started.elapsed().as_secs_f64() * 1e3)),
        ..Response::text(200, "")
    }
}

/// A connected client, over TCP or a unix socket.
trait Connection: Read + Write + Send {
    fn set_timeouts(&self, timeout: Option<Duration>) -> std::io::Result<()>;
}

impl Connection for std::net::TcpStream {
    fn set_timeouts(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.set_read_timeout(timeout)?;
        self.set_write_timeout(timeout)
    }
}

#[cfg(unix)]
impl Connection for std::os::unix::net::UnixStream {
    fn set_timeouts(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.set_read_timeout(timeout)?;
        self.set_write_timeout(timeout)
    }
}

struct Response {
    status: u16,
    kind: &'static str,
    body: String,
    timing: Option<String>,
    /// A body that is not text (a font, an image): written instead of `body`.
    raw: Option<Vec<u8>>,
    /// Headers beyond the ones every answer has.
    headers: Vec<(&'static str, String)>,
    /// A HEAD request: the headers a GET would have, and no body.
    head_only: bool,
}

impl Response {
    fn text(status: u16, body: impl Into<String>) -> Self {
        Response {
            status,
            kind: "text/plain; charset=utf-8",
            body: body.into(),
            timing: None,
            raw: None,
            headers: Vec::new(),
            head_only: false,
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// Whether `value` can be a header's value: no CR, LF or NUL (which would end the line or the head), and no other
/// control character but a tab.
fn header_value_ok(value: &str) -> bool {
    value.chars().all(|c| c == '\t' || !(c.is_control()))
}

/// Writes the response within one deadline for the whole write, so a client that reads slowly is
/// dropped when the time is up instead of holding the connection one chunk at a time.
fn write_response(stream: &mut dyn Connection, response: &Response, deadline: Instant) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        reason(response.status),
        response.kind,
        response.raw.as_ref().map_or(response.body.len(), Vec::len)
    );
    if let Some(timing) = &response.timing {
        head.push_str(&format!("Server-Timing: render;dur={timing}\r\n"));
    }
    for (name, value) in &response.headers {
        // A value that could end its line and start another is never written.
        if header_value_ok(value) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    let body = response.raw.as_deref().unwrap_or(response.body.as_bytes());
    let body = if response.head_only { &[][..] } else { body };
    for part in [head.as_bytes(), body] {
        let mut rest = part;
        while !rest.is_empty() {
            // Each single write may wait only for what is left of the deadline.
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || stream.set_timeouts(Some(left)).is_err() {
                return;
            }
            match stream.write(&rest[..rest.len().min(16 << 10)]) {
                Ok(0) | Err(_) => return,
                Ok(written) => rest = &rest[written..],
            }
        }
    }
    let _ = stream.flush();
}

/// Reads into `buffer` until `done` says enough, never past the deadline and never past `limit` bytes.
fn read_until(
    stream: &mut dyn Connection,
    buffer: &mut Vec<u8>,
    deadline: Instant,
    done: impl Fn(&[u8]) -> bool,
    limit: usize,
    too_large: u16,
) -> Result<(), u16> {
    let mut chunk = [0u8; 8192];
    while !done(buffer) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(408);
        }
        stream.set_timeouts(Some(left)).map_err(|_| 400u16)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(400),
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(408)
            }
            Err(_) => return Err(400),
        }
        if buffer.len() > limit {
            return Err(too_large);
        }
    }
    Ok(())
}

struct Request {
    method: String,
    path: String,
    /// What follows `?` in the request line, as sent.
    query: String,
    body: Vec<u8>,
    authorization: Option<String>,
}

fn header_end(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|w| w == b"\r\n\r\n").map(|at| at + 4)
}

fn read_request(stream: &mut dyn Connection, options: &ServeOptions) -> Result<Request, u16> {
    let deadline = Instant::now() + options.request_timeout;
    let mut buffer = Vec::new();
    read_until(
        stream,
        &mut buffer,
        deadline,
        |data| header_end(data).is_some(),
        MAX_HEADER_BYTES,
        431,
    )?;
    let split = header_end(&buffer).ok_or(400u16)?;
    let head = std::str::from_utf8(&buffer[..split]).map_err(|_| 400u16)?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_string();
    let target = first.next().unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (path, query) = (path.to_string(), query.to_string());
    let mut length = 0usize;
    let mut authorization = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        if name == "authorization" {
            authorization = Some(value.trim().to_string());
        } else if name == "content-length" {
            length = value.trim().parse().map_err(|_| 400u16)?;
        } else if name == "transfer-encoding" {
            return Err(411);
        }
    }
    if length > options.max_body {
        return Err(413);
    }
    let mut body = buffer[split..].to_vec();
    read_until(
        stream,
        &mut body,
        deadline,
        |data| data.len() >= length,
        length.max(1) + MAX_HEADER_BYTES,
        413,
    )?;
    body.truncate(length);
    Ok(Request {
        method,
        path,
        query,
        body,
        authorization,
    })
}

fn route(
    request: Request,
    state: &RwLock<Loaded>,
    shared: &RwLock<Shared>,
    pages: &Pages,
    program: Option<&Program>,
    options: &ServeOptions,
) -> Response {
    if let Some(entry) = request.path.strip_prefix("/logic/") {
        return route_logic(&request, entry, program, options);
    }
    if let Some(rest) = request.path.strip_prefix("/page/") {
        if options.pages.is_none() {
            return Response::text(404, "this server has no pages");
        }
        return route_page(&request, rest, pages, options);
    }
    if let Some(name) = request.path.strip_prefix("/shared/") {
        if request.method != "PUT" {
            return Response::text(405, "method not allowed");
        }
        if name.is_empty() || name.len() > 200 || name.contains('/') {
            return Response::text(400, "a shared value needs a name of up to 200 characters, without '/'");
        }
        if let Some(program) = program {
            return route_keep(&request, name, program, options);
        }
        let value = match crate::frozen::Frozen::from_slice(&request.body) {
            Ok(value) => value,
            Err(error) => return Response::text(400, format!("body is not JSON: {error}")),
        };
        return match shared.write() {
            Ok(mut stored) => {
                stored.put(name.to_string(), value, request.body.len(), options.max_shared_bytes);
                Response::text(204, "")
            }
            Err(_) => Response::text(500, "shared values unavailable"),
        };
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/health") => {
            let count = state.read().map(|loaded| loaded.renderer.template_count()).unwrap_or(0);
            let mut pages_field = match options.pages {
                Some(_) => format!(",\"pages\":{}", pages.read().map(|all| all.len()).unwrap_or(0)),
                None => String::new(),
            };
            if let Some(program) = program {
                pages_field += &format!(",\"entries\":{}", serde_json::json!(program.entries));
            }
            Response {
                status: 200,
                kind: "application/json",
                body: format!(
                    "{{\"status\":\"ok\",\"templates\":{count}{pages_field},\"pid\":{}}}",
                    std::process::id()
                ),
                ..Response::text(200, "")
            }
        }
        ("POST", "/render") => {
            if options.watch {
                let changed = state
                    .read()
                    .map(|loaded| newest_stamp(options) > loaded.stamp)
                    .unwrap_or(false);
                if changed {
                    match load(options) {
                        Ok(fresh) => {
                            if let Ok(mut loaded) = state.write() {
                                *loaded = fresh;
                            }
                        }
                        Err(message) => return Response::text(500, message),
                    }
                }
            }
            let input: serde_json::Value = match serde_json::from_slice(&request.body) {
                Ok(input) => input,
                Err(error) => return Response::text(400, format!("body is not JSON: {error}")),
            };
            let Some(template) = input.get("template").and_then(|t| t.as_str()) else {
                return Response::text(400, "\"template\" is required");
            };
            let data = input.get("data").cloned().unwrap_or(serde_json::Value::Null);
            // "shared": {"key": "name"} places the value stored under that name at `key`. A name not stored
            // (never sent, or forgotten to make room) is 409, so the client stores it and renders again.
            let mut values = Vec::new();
            if let Some(names) = input.get("shared").and_then(|s| s.as_object()) {
                let Ok(mut stored) = shared.write() else {
                    return Response::text(500, "shared values unavailable");
                };
                for (key, name) in names {
                    let name = name.as_str().unwrap_or("");
                    match stored.use_value(name) {
                        Some(value) => values.push((key.clone(), value)),
                        None => return Response::text(409, format!("shared value not stored: {name}")),
                    }
                }
            }
            let started = Instant::now();
            // With "report": true the answer is JSON: the HTML, the templates used and the paths read
            // under each key named in "track".
            let wants_report = input.get("report").and_then(|r| r.as_bool()).unwrap_or(false);
            let track: Vec<String> = input
                .get("track")
                .and_then(|t| t.as_array())
                .map(|keys| keys.iter().filter_map(|k| k.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            // A template the render needs that does not exist — the entry or any include — is 404, so a
            // caller can tell "not converted yet" from a broken template.
            let failed = |e: minijinja::Error| (crate::is_missing_template(&e), crate::describe(&e));
            let result: Result<(String, &'static str), (bool, String)> = match state.read() {
                Ok(loaded) if wants_report => loaded
                    .renderer
                    .render_report_frozen(template, data, values, &track)
                    .map_err(failed)
                    .and_then(|report| serde_json::to_string(&report).map_err(|e| (false, e.to_string())))
                    .map(|body| (body, "application/json")),
                Ok(loaded) => loaded
                    .renderer
                    .render(template, &data)
                    .map_err(failed)
                    .map(|body| (body, "text/html; charset=utf-8")),
                Err(_) => Err((false, "renderer unavailable".into())),
            };
            match result {
                Ok((body, kind)) => Response {
                    status: 200,
                    kind,
                    body,
                    timing: Some(format!("{:.3}", started.elapsed().as_secs_f64() * 1e3)),
                    ..Response::text(200, "")
                },
                Err((true, message)) => Response::text(404, message),
                Err((false, message)) => Response::text(500, message),
            }
        }
        (_, "/health") | (_, "/render") => Response::text(405, "method not allowed"),
        _ => route_app(&request, program, options),
    }
}

/// What is left once the server's own paths are taken: a file the app's build wrote, or a page of the app.
fn route_app(request: &Request, program: Option<&Program>, options: &ServeOptions) -> Response {
    let (Some(site), Some(program)) = (&options.app, program) else {
        return Response::text(404, "not found");
    };
    let head_only = request.method == "HEAD";
    if request.method != "GET" && !head_only {
        return Response::text(405, "method not allowed");
    }
    let mut response = match site.file(&request.path) {
        Some(file) => Response {
            status: 200,
            kind: file.kind,
            raw: Some(file.bytes),
            headers: vec![("Cache-Control", file.cache.into())],
            ..Response::text(200, "")
        },
        None if site.inside(&request.path).is_none() || site.is_file_path(&request.path) => {
            Response::text(404, "not found")
        }
        None => {
            let url = if request.query.is_empty() {
                request.path.clone()
            } else {
                format!("{}?{}", request.path, request.query)
            };
            let work = Work::Render {
                entry: site.entry().to_string(),
                body: serde_json::json!({ "args": [url, options.origin()] })
                    .to_string()
                    .into_bytes(),
            };
            let started = Instant::now();
            // A page that does not render is answered with the app's own document, empty, so the browser renders it
            // as it would without lyite; what went wrong is on this process's standard error.
            let failed = |what: &str| {
                eprintln!("lyite: {}: {what}", request.path);
                Response {
                    status: 200,
                    kind: "text/html; charset=utf-8",
                    body: site.document(None),
                    headers: vec![
                        ("Cache-Control", "no-cache".into()),
                        ("X-Lyite", "render-failed".into()),
                    ],
                    ..Response::text(200, "")
                }
            };
            match run_job(program, work, options, &request.path) {
                Ok(Progress::Done(Ok(answer))) => match site.rendered(answer) {
                    Ok(page) => match page.redirect {
                        Some(location) if !header_value_ok(&location) => {
                            failed("the redirect's Location holds a line break or a control character")
                        }
                        Some(location) => Response {
                            status: if (300..400).contains(&page.status) {
                                page.status
                            } else {
                                302
                            },
                            headers: vec![("Location", location), ("Cache-Control", "no-cache".into())],
                            ..Response::text(302, "")
                        },
                        None => Response {
                            status: page.status,
                            kind: "text/html; charset=utf-8",
                            body: site.document(Some(&page.html)),
                            timing: Some(format!("{:.3}", started.elapsed().as_secs_f64() * 1e3)),
                            headers: vec![("Cache-Control", "no-cache".into())],
                            ..Response::text(200, "")
                        },
                    },
                    Err(message) => failed(&message),
                },
                Ok(Progress::Done(Err(message))) => failed(&message),
                Ok(_) => failed("unexpected answer"),
                Err(busy) => return busy,
            }
        }
    };
    response.head_only = head_only;
    response
}

fn serve_connection(
    mut stream: Box<dyn Connection>,
    state: &RwLock<Loaded>,
    shared: &RwLock<Shared>,
    pages: &Pages,
    program: Option<&Program>,
    options: &ServeOptions,
) {
    let response = match read_request(stream.as_mut(), options) {
        Ok(request) => route(request, state, shared, pages, program, options),
        Err(status) => Response::text(status, reason(status)),
    };
    write_response(stream.as_mut(), &response, Instant::now() + options.request_timeout);
}

enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixListener),
}

impl Listener {
    fn bind(address: &str, socket_mode: Option<u32>) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("cannot listen on {address}: {e}");
        if let Some(socket) = address.strip_prefix("unix:") {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileTypeExt;
                if std::fs::symlink_metadata(socket).is_ok_and(|m| m.file_type().is_socket()) {
                    let _ = std::fs::remove_file(socket);
                }
                let listener = std::os::unix::net::UnixListener::bind(socket).map_err(failed)?;
                if let Some(mode) = socket_mode {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(mode))
                        .map_err(|e| format!("cannot set the mode of {socket}: {e}"))?;
                }
                return Ok(Listener::Unix(listener));
            }
            #[cfg(not(unix))]
            return Err(format!("unix sockets are not available here: {socket}"));
        }
        TcpListener::bind(address).map(Listener::Tcp).map_err(failed)
    }

    fn accept(&self) -> std::io::Result<Box<dyn Connection>> {
        match self {
            Listener::Tcp(listener) => listener
                .accept()
                .map(|(stream, _)| Box::new(stream) as Box<dyn Connection>),
            #[cfg(unix)]
            Listener::Unix(listener) => listener
                .accept()
                .map(|(stream, _)| Box::new(stream) as Box<dyn Connection>),
        }
    }
}

/// Serves until the process is stopped.
pub fn serve(options: ServeOptions) -> Result<(), String> {
    if let Some(policy) = &options.fetch {
        crate::fetch::set_policy(policy.clone());
    }
    let program: Option<Arc<Program>> = match &options.program {
        Some(file) => Some(Arc::new(Program::start(
            file,
            options.program_env.clone(),
            options.max_shared_bytes,
        )?)),
        None => None,
    };
    serve_rest(options, program)
}

/// A program loaded, run and read whole by a process that others are made from (`lyite parent`), so that each of
/// them starts with it and shares its memory instead of loading it again ([`serve_from`]).
pub struct Base {
    logic: &'static crate::logic::Logic,
    world: crate::logic::World<'static>,
    file: PathBuf,
}

impl Base {
    /// Loads `file` with `env` as its `process.env`, adds each program of `add` to it, answers each request of `warm`
    /// once (a file holding a request line, `POST /logic/<entry>` or `PUT /shared/<name>`, then the body), so what the
    /// first render makes is made here, and reads what `add` added whole, or with `read_all` the whole program
    /// ([`crate::logic::Logic::read_all`]). What `add` added is read, never run.
    pub fn load(
        file: &Path,
        add: &[PathBuf],
        env: &serde_json::Value,
        warm: &[PathBuf],
        read_all: bool,
    ) -> Result<Base, String> {
        // Kept for the life of the process, as is everything made from it: what is read of the program here is sealed.
        let _kept = crate::logic::KeepRead::start();
        crate::alloc::keep_freed_blocks();
        let logic: &'static crate::logic::Logic = Box::leak(Box::new(crate::logic::Logic::from_file(file)?));
        let added_from = logic.file_count();
        for program in add {
            logic.add(program)?;
        }
        let world = logic.world(env);
        warm_with(&world, warm)?;
        if read_all {
            logic.read_all();
        } else if !add.is_empty() {
            logic.read_from(added_from);
        }
        // Everything held now is kept for the life of the process: sealed, servers made from it read it without
        // writing it.
        world.seal();
        world.rest();
        Ok(Base {
            logic,
            world,
            file: file.to_path_buf(),
        })
    }

    /// Adds each program of `add` to the base and answers each request of `warm`, as [`Base::load`] does, in a process
    /// made from the one that loaded it: what this one adds, runs and reads is shared with the servers made from it,
    /// and what it shares with the process it was made from stays shared.
    pub fn extend(&self, add: &[PathBuf], warm: &[PathBuf]) -> Result<(), String> {
        let _kept = crate::logic::KeepRead::start();
        let added_from = self.logic.file_count();
        for program in add {
            self.logic.add(program)?;
        }
        self.world.fit();
        warm_with(&self.world, warm)?;
        if !add.is_empty() {
            self.logic.read_from(added_from);
        }
        self.world.seal();
        self.world.rest();
        Ok(())
    }
}

/// Answers each request of `warm` once in `world` (a file holding a request line, `POST /logic/<entry>` or
/// `PUT /shared/<name>`, then the body).
fn warm_with(world: &crate::logic::World<'static>, warm: &[PathBuf]) -> Result<(), String> {
    for request in warm {
        let text = std::fs::read(request).map_err(|e| format!("{}: {e}", request.display()))?;
        let split = text.iter().position(|&b| b == b'\n').unwrap_or(text.len());
        let line = String::from_utf8_lossy(&text[..split]).to_string();
        let body = text.get(split + 1..).unwrap_or_default();
        match line.split_once(' ') {
            Some(("POST", path)) if path.starts_with("/logic/") => {
                world
                    .render_body(&path["/logic/".len()..], body, clock_now)
                    .map_err(|e| {
                        format!(
                            "{}: {}",
                            request.display(),
                            match e {
                                crate::logic::Unrendered::Failed(m)
                                | crate::logic::Unrendered::Rejected(m)
                                | crate::logic::Unrendered::NotKept(m) => m,
                            }
                        )
                    })?;
            }
            Some(("PUT", path)) if path.starts_with("/shared/") => {
                world
                    .keep_body(&path["/shared/".len()..], body)
                    .map_err(|e| format!("{}: {e}", request.display()))?;
            }
            _ => {
                return Err(format!(
                    "{}: the first line is not POST /logic/<entry> or PUT /shared/<name>",
                    request.display()
                ))
            }
        }
        world.collect_if_grown();
    }
    Ok(())
}

/// [`serve`] in a process made from one holding `base`: the program of `options` is added to the base's, which it
/// shares; one not built on what the base loaded is loaded on its own, as by [`serve`]. Call it on the process's only
/// thread.
pub fn serve_from(base: &Base, options: ServeOptions) -> Result<(), String> {
    // The code the base ran is shared with every process made from it: a call keeps no spare scope in it.
    crate::logic::FROZEN.store(true, Ordering::Relaxed);
    let Some(file) = options.program.clone() else {
        return serve(options);
    };
    if file != base.file {
        if let Err(message) = base.logic.add(&file) {
            eprintln!("lyite: {message}; loading {} on its own", file.display());
            return serve(options);
        }
    }
    if let Some(policy) = &options.fetch {
        crate::fetch::set_policy(policy.clone());
    }
    base.world.grow(&options.program_env);
    base.world.limit_kept(options.max_shared_bytes);
    let mut entries: Vec<String> = base.logic.entries();
    entries.sort();
    let (jobs, queue) = mpsc::sync_channel::<Job>(MAX_QUEUED);
    let program = Arc::new(Program { jobs, entries });
    std::thread::Builder::new()
        .name("serve".into())
        .spawn(move || {
            if let Err(message) = serve_rest(options, Some(program)) {
                eprintln!("{message}");
            }
            std::process::exit(1)
        })
        .map_err(|e| format!("cannot start the server's thread: {e}"))?;
    run_loop(&base.world, queue);
    Ok(())
}

fn serve_rest(options: ServeOptions, program: Option<Arc<Program>>) -> Result<(), String> {
    let state = Arc::new(RwLock::new(load(&options)?));
    let shared = Arc::new(RwLock::new(Shared::default()));
    let pages: Arc<Pages> = Arc::new(RwLock::new(load_pages(&options)?));
    let listener = Listener::bind(&options.listen, options.socket_mode)?;
    let options = Arc::new(options);
    let open = Arc::new(AtomicUsize::new(0));
    eprintln!(
        "lyite: serving {} templates, {} pages and {} program entries on {}",
        state.read().map(|l| l.renderer.template_count()).unwrap_or(0),
        pages.read().map(|p| p.len()).unwrap_or(0),
        program.as_ref().map_or(0, |p| p.entries.len()),
        options.listen
    );
    loop {
        let mut stream = match listener.accept() {
            Ok(stream) => stream,
            // One client's failure (it hung up before being accepted, a signal): take the next one at once.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                ) =>
            {
                continue
            }
            // Out of file descriptors or memory: wait for some to free instead of spinning.
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if open.fetch_add(1, Ordering::SeqCst) >= options.max_connections.max(1) {
            open.fetch_sub(1, Ordering::SeqCst);
            write_response(
                stream.as_mut(),
                &Response::text(503, "busy"),
                Instant::now() + Duration::from_secs(1),
            );
            continue;
        }
        let (state, shared, pages, program, options, counter) = (
            state.clone(),
            shared.clone(),
            pages.clone(),
            program.clone(),
            options.clone(),
            open.clone(),
        );
        let spawned = std::thread::Builder::new().spawn(move || {
            serve_connection(stream, &state, &shared, &pages, program.as_deref(), &options);
            counter.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod header_tests {
    use super::header_value_ok;

    #[test]
    fn a_header_value_cannot_end_its_line() {
        assert!(header_value_ok("/docs/about?x=1"));
        assert!(header_value_ok("/caf\u{e9}\tx"));
        for bad in ["/a\r\nSet-Cookie: x=1", "/a\nX: y", "/a\rX", "/a\0b", "/a\u{7f}"] {
            assert!(!header_value_ok(bad), "{bad:?}");
        }
    }
}
