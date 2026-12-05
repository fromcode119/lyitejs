//! A small HTTP server around one set of templates: `POST /render` and `GET /health`.
//! Run one process per site, each with its own user, so sites stay apart.

use crate::Renderer;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Instant, SystemTime};
use tiny_http::{Header, Method, Request, Response, Server};

pub struct ServeOptions {
    /// The templates directory.
    pub templates: PathBuf,
    /// `host:port`, or `unix:/path/to.sock`.
    pub listen: String,
    /// Worker threads answering requests.
    pub threads: usize,
    /// Reload the templates when a file under the directory changes (for development).
    pub watch: bool,
    /// The largest request body accepted, in bytes.
    pub max_body: usize,
}

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions {
            templates: PathBuf::from("templates"),
            listen: "127.0.0.1:7070".into(),
            threads: 2,
            watch: false,
            max_body: 8 << 20,
        }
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

fn load(dir: &Path) -> Result<Loaded, String> {
    let stamp = newest_change(dir);
    let renderer = Renderer::builder()
        .templates_dir(dir)
        .map_err(|e| format!("{e:#}"))?
        .build();
    Ok(Loaded { renderer, stamp })
}

fn header(text: &str) -> Header {
    text.parse::<Header>().expect("static header")
}

fn reply(request: Request, status: u16, kind: &str, body: String) {
    let response = Response::from_string(body)
        .with_status_code(status)
        .with_header(header(&format!("Content-Type: {kind}")));
    let _ = request.respond(response);
}

fn read_body(request: &mut Request, limit: usize) -> Result<Vec<u8>, u16> {
    if request.body_length().is_some_and(|length| length > limit) {
        return Err(413);
    }
    let mut body = Vec::new();
    request
        .as_reader()
        .take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| 400u16)?;
    if body.len() > limit {
        return Err(413);
    }
    Ok(body)
}

fn handle(mut request: Request, state: &RwLock<Loaded>, options: &ServeOptions) {
    let path = request.url().split('?').next().unwrap_or("").to_string();
    match (request.method().clone(), path.as_str()) {
        (Method::Get, "/health") => {
            let count = state.read().map(|loaded| loaded.renderer.template_count()).unwrap_or(0);
            reply(
                request,
                200,
                "application/json",
                format!("{{\"status\":\"ok\",\"templates\":{count}}}"),
            );
        }
        (Method::Post, "/render") => {
            if options.watch {
                let changed = state
                    .read()
                    .map(|loaded| newest_change(&options.templates) > loaded.stamp)
                    .unwrap_or(false);
                if changed {
                    match load(&options.templates) {
                        Ok(fresh) => {
                            if let Ok(mut loaded) = state.write() {
                                *loaded = fresh;
                            }
                        }
                        Err(message) => return reply(request, 500, "text/plain; charset=utf-8", message),
                    }
                }
            }
            let body = match read_body(&mut request, options.max_body) {
                Ok(body) => body,
                Err(status) => {
                    return reply(
                        request,
                        status,
                        "text/plain; charset=utf-8",
                        "request body rejected".into(),
                    )
                }
            };
            let input: serde_json::Value = match serde_json::from_slice(&body) {
                Ok(input) => input,
                Err(error) => {
                    return reply(
                        request,
                        400,
                        "text/plain; charset=utf-8",
                        format!("body is not JSON: {error}"),
                    )
                }
            };
            let Some(template) = input.get("template").and_then(|t| t.as_str()) else {
                return reply(
                    request,
                    400,
                    "text/plain; charset=utf-8",
                    "\"template\" is required".into(),
                );
            };
            let data = input.get("data").cloned().unwrap_or(serde_json::Value::Null);
            let started = Instant::now();
            let result = match state.read() {
                Ok(loaded) => loaded.renderer.render(template, &data).map_err(|e| format!("{e:#}")),
                Err(_) => Err("renderer unavailable".into()),
            };
            match result {
                Ok(html) => {
                    let timing = format!("Server-Timing: render;dur={:.3}", started.elapsed().as_secs_f64() * 1e3);
                    let response = Response::from_string(html)
                        .with_header(header("Content-Type: text/html; charset=utf-8"))
                        .with_header(header(&timing));
                    let _ = request.respond(response);
                }
                Err(message) => reply(request, 500, "text/plain; charset=utf-8", message),
            }
        }
        (_, "/health") | (_, "/render") => {
            reply(request, 405, "text/plain; charset=utf-8", "method not allowed".into())
        }
        _ => reply(request, 404, "text/plain; charset=utf-8", "not found".into()),
    }
}

/// Serves until the process is stopped.
pub fn serve(options: ServeOptions) -> Result<(), String> {
    let state = Arc::new(RwLock::new(load(&options.templates)?));
    let server = match options.listen.strip_prefix("unix:") {
        Some(socket) => {
            if std::fs::symlink_metadata(socket).is_ok_and(|m| !m.is_file() && !m.is_dir()) {
                let _ = std::fs::remove_file(socket);
            }
            Server::http_unix(Path::new(socket))
        }
        None => Server::http(options.listen.as_str()),
    }
    .map_err(|e| format!("cannot listen on {}: {e}", options.listen))?;
    let server = Arc::new(server);
    let options = Arc::new(options);
    eprintln!(
        "lyite: serving {} templates on {}",
        state.read().map(|l| l.renderer.template_count()).unwrap_or(0),
        options.listen
    );
    let workers: Vec<_> = (0..options.threads.max(1))
        .map(|_| {
            let (server, state, options) = (server.clone(), state.clone(), options.clone());
            std::thread::spawn(move || {
                for request in server.incoming_requests() {
                    handle(request, &state, &options);
                }
            })
        })
        .collect();
    for worker in workers {
        let _ = worker.join();
    }
    Ok(())
}
