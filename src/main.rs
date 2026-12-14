//! lyite render <templates> <template> <data.json>
//! lyite parity <templates> <template> <data.json> <expected.html>
//! lyite bench  <templates> <template> <data.json> <runs>
//! lyite builtins <candidates.json|->   which of the built-ins asked about the runtime provides
//! lyite page        <page dir> [data.json]
//! lyite page-parity <page dir> <data.json> <expected.html>
//! lyite page-bench  <page dir> <runs>
//! lyite serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--mount prefix=dir]... [--watch] [--max-body bytes] [--socket-mode octal] [--pages dir] [--max-results n] [--max-shared-bytes n] [--write-token-file path]

use lyite::server::{serve, ServeOptions};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  lyite render <templates> <template> <data.json>
  lyite parity <templates> <template> <data.json> <expected.html>
  lyite bench  <templates> <template> <data.json> <runs>
  lyite page        <page dir> [data.json]
  lyite page-parity <page dir> <data.json> <expected.html>
  lyite page-bench  <page dir> <runs>
  lyite logic  <program.json> <entry> <call.json> [expected.html]
  lyite image  <program.json>...
  lyite builtins <candidates.json|->
  lyite build [app dir | build.json] [--allow-problems] [--max-memory <MB>]
  lyite dev   [app dir] [--listen host:port]
  lyite serve <app dir> [--allow-problems] [--listen host:port] [--timeout seconds] [--origin url] [--fetch-base url] [--fetch-allow host[:port],...] [--fetch-timeout seconds] [--fetch-ca file.pem]
  lyite serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--mount prefix=dir]... [--watch] [--max-body bytes] [--socket-mode octal] [--pages dir] [--max-results n] [--max-shared-bytes n] [--write-token-file path] [--program program.json] [--program-env env.json]
  lyite parent --program program.json [--program-env env.json] [--add program.json]... [--warm request]... [--read-all] [--as uid:gid --server-users uid:gid,...]   (orders on standard input)";

fn render(dir: &str, template: &str, data_path: &str) -> Result<(lyite::Renderer, serde_json::Value, String), String> {
    let renderer = lyite::Renderer::builder()
        .templates_dir(dir)
        .map_err(|e| format!("{e:#}"))?
        .build();
    let text = std::fs::read_to_string(data_path).map_err(|e| format!("{data_path}: {e}"))?;
    let data: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{data_path}: {e}"))?;
    let html = renderer.render(template, &data).map_err(|e| lyite::describe(&e))?;
    Ok((renderer, data, html))
}

/// Where two renders first differ, with the text around it from each side.
fn first_difference(actual: &str, expected: &str) -> Option<String> {
    let at = actual
        .bytes()
        .zip(expected.bytes())
        .position(|(a, b)| a != b)
        .or_else(|| (actual.len() != expected.len()).then(|| actual.len().min(expected.len())))?;
    let around = |text: &str| {
        let mut start = at.saturating_sub(60);
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (at + 60).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        text[start..end].to_string()
    };
    let line = expected[..at.min(expected.len())].matches('\n').count() + 1;
    Some(format!(
        "first difference at byte {at} (line {line})\n  lyite: {}\n  react: {}",
        around(actual),
        around(expected)
    ))
}

fn load_page(dir: &str, data_path: Option<&String>) -> Result<(lyite::program::Page, serde_json::Value), String> {
    let page = lyite::program::Page::load(std::path::Path::new(dir))?;
    let data = match data_path {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?
        }
        None => page.data.clone(),
    };
    Ok((page, data))
}

fn page_html(page: &lyite::program::Page, data: &serde_json::Value) -> Result<String, String> {
    page.render(data).map_err(|m| {
        format!(
            "computed part {} has no output for {}; publish the page with this data",
            m.part, m.key
        )
    })
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let Some(command) = args.first() else {
        return Err(USAGE.into());
    };
    match (command.as_str(), &args[1..]) {
        ("page", [dir, rest @ ..]) if rest.len() <= 1 => {
            let (page, data) = load_page(dir, rest.first())?;
            print!("{}", page_html(&page, &data)?);
            Ok(ExitCode::SUCCESS)
        }
        ("page-parity", [dir, data, expected]) => {
            let (page, data) = load_page(dir, Some(data))?;
            let html = page_html(&page, &data)?;
            let expected = std::fs::read_to_string(expected).map_err(|e| format!("{expected}: {e}"))?;
            match first_difference(&html, &expected) {
                None => {
                    println!("identical: {} bytes", html.len());
                    Ok(ExitCode::SUCCESS)
                }
                Some(report) => {
                    println!("{report}");
                    Ok(ExitCode::FAILURE)
                }
            }
        }
        ("page-bench", [dir, runs]) => {
            let runs: u32 = runs.parse().map_err(|_| "runs must be a number".to_string())?;
            let (page, data) = load_page(dir, None)?;
            let html = page_html(&page, &data)?;
            let started = Instant::now();
            for _ in 0..runs {
                std::hint::black_box(page_html(&page, &data)?);
            }
            let per = started.elapsed() / runs.max(1);
            println!(
                "{} bytes, {:.4} ms per page over {runs} runs",
                html.len(),
                per.as_secs_f64() * 1e3
            );
            Ok(ExitCode::SUCCESS)
        }
        // The index of each program file named, written beside it, so every process that loads the same file maps
        // one copy of it. A prelude is a program file of its own: name it too.
        ("image", programs) if !programs.is_empty() => {
            for program in programs {
                let (path, written) = lyite::logic::image::Image::write(std::path::Path::new(program))?;
                println!("{} {}", if written { "wrote" } else { "current" }, path.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        ("builtins", [file]) => {
            let text = if file == "-" {
                std::io::read_to_string(std::io::stdin()).map_err(|e| format!("stdin: {e}"))?
            } else {
                std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?
            };
            let candidates: lyite::logic::registry::Candidates =
                serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            let provided = lyite::logic::registry::probe(&candidates)?;
            println!("{}", serde_json::to_string(&provided).map_err(|e| e.to_string())?);
            Ok(ExitCode::SUCCESS)
        }
        ("logic", [program, entry, call, rest @ ..]) if rest.len() <= 1 => {
            let logic = lyite::logic::Logic::from_file(program)?;
            // This thread runs the renders: from here on it keeps their small blocks for reuse. Loading comes
            // first, so what the loader frees goes back to the system instead.
            lyite::alloc::keep_freed_blocks();
            let call_text = std::fs::read_to_string(call).map_err(|e| format!("{call}: {e}"))?;
            let call: serde_json::Value = serde_json::from_str(&call_text).map_err(|e| format!("{call}: {e}"))?;
            let args = call.get("args").and_then(|a| a.as_array()).cloned().unwrap_or_default();
            let host = lyite::logic::Host {
                env: call.get("env").cloned().unwrap_or_else(|| serde_json::json!({})),
                now: call.get("now").and_then(|n| n.as_f64()).unwrap_or(0.0),
            };
            let html = logic.render(entry, &args, &host)?;
            let Some(expected) = rest.first() else {
                print!("{html}");
                return Ok(ExitCode::SUCCESS);
            };
            let expected = std::fs::read_to_string(expected).map_err(|e| format!("{expected}: {e}"))?;
            match first_difference(&html, &expected) {
                None => {
                    // As a server runs it: one world, its modules evaluated by the first render.
                    let world = logic.world(&host.env);
                    let started = Instant::now();
                    world.render(entry, &args, host.now)?;
                    let first = started.elapsed();
                    let runs = 200u32;
                    // The render alone, as a request waits for it: the collector runs after it, as the server runs it.
                    let mut spent = std::time::Duration::ZERO;
                    for _ in 0..runs {
                        let started = Instant::now();
                        std::hint::black_box(world.render(entry, &args, host.now)?);
                        spent += started.elapsed();
                        world.collect_if_grown();
                    }
                    let per = spent / runs;
                    println!(
                        "identical: {} bytes, {:.3} ms per render ({:.3} ms the first, which evaluates the modules)",
                        html.len(),
                        per.as_secs_f64() * 1e3,
                        first.as_secs_f64() * 1e3
                    );
                    Ok(ExitCode::SUCCESS)
                }
                Some(report) => {
                    println!("{report}");
                    Ok(ExitCode::FAILURE)
                }
            }
        }
        // Many requests through one world, several times over, each compared with what it must render.
        ("logic-world", [program, entry, passes, pairs @ ..]) if !pairs.is_empty() && pairs.len() % 2 == 0 => {
            let passes: u32 = passes.parse().map_err(|_| "passes must be a number".to_string())?;
            let logic = lyite::logic::Logic::from_file(program)?;
            // This thread runs the renders: from here on it keeps their small blocks for reuse.
            lyite::alloc::keep_freed_blocks();
            // Each request is read from its files when its turn comes, as a server receives it, so the process
            // holds only what one request needs besides the world: its memory is the server's.
            let read = |call: &String, expected: &String| -> Result<(serde_json::Value, String), String> {
                let text = std::fs::read_to_string(call).map_err(|e| format!("{call}: {e}"))?;
                let call = serde_json::from_str(&text).map_err(|e| format!("{call}: {e}"))?;
                let expected = std::fs::read_to_string(expected).map_err(|e| format!("{expected}: {e}"))?;
                Ok((call, expected))
            };
            let env = read(&pairs[0], &pairs[1])?
                .0
                .get("env")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let world = logic.world(&env);
            let (mut same, mut different, mut renders) = (0u32, 0u32, 0u32);
            let mut elapsed = std::time::Duration::ZERO;
            for pass in 0..passes {
                for pair in pairs.chunks(2) {
                    let (name, (call, expected)) = (&pair[0], read(&pair[0], &pair[1])?);
                    let args = call
                        .get("args")
                        .and_then(|a| a.as_array())
                        .map_or(&[][..], |a| a.as_slice());
                    let now = call.get("now").and_then(|n| n.as_f64()).unwrap_or(0.0);
                    renders += 1;
                    let started = Instant::now();
                    let rendered = world.render(entry, args, now);
                    elapsed += started.elapsed();
                    world.collect_if_grown();
                    match rendered {
                        Ok(html) => match first_difference(&html, &expected) {
                            None => same += 1,
                            Some(report) => {
                                different += 1;
                                println!("pass {pass} {name}: {report}");
                            }
                        },
                        Err(e) => {
                            different += 1;
                            println!("pass {pass} {name}: {e}");
                        }
                    }
                }
            }
            let before = world.heap_size();
            let freed = world.collect();
            println!("{same} identical, {different} different, {renders} renders in one world, {:.3} ms per render; heap {before} -> {} after collecting ({freed} freed)", elapsed.as_secs_f64() * 1e3 / renders as f64, world.heap_size());
            Ok(if different == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        ("render", [dir, template, data]) => {
            print!("{}", render(dir, template, data)?.2);
            Ok(ExitCode::SUCCESS)
        }
        ("parity", [dir, template, data, expected]) => {
            let html = render(dir, template, data)?.2;
            let expected = std::fs::read_to_string(expected).map_err(|e| format!("{expected}: {e}"))?;
            let expected = expected.strip_suffix('\n').unwrap_or(&expected);
            match first_difference(&html, expected) {
                None => {
                    println!("identical: {} bytes", html.len());
                    Ok(ExitCode::SUCCESS)
                }
                Some(report) => {
                    println!("{report}");
                    Ok(ExitCode::FAILURE)
                }
            }
        }
        ("bench", [dir, template, data, runs]) => {
            let runs: u32 = runs.parse().map_err(|_| "runs must be a number".to_string())?;
            let (renderer, data, html) = render(dir, template, data)?;
            let started = Instant::now();
            for _ in 0..runs {
                std::hint::black_box(renderer.render(template, &data).map_err(|e| e.to_string())?);
            }
            let per = started.elapsed() / runs.max(1);
            println!(
                "{} bytes, {:.3} ms per render over {runs} runs",
                html.len(),
                per.as_secs_f64() * 1e3
            );
            Ok(ExitCode::SUCCESS)
        }
        // An app directory (Vite builds it, the translator translates its server build), or a build file (the
        // translator alone).
        ("build", rest) if rest.iter().filter(|a| *a != "--allow-problems").count() <= 1 => {
            let allow = rest.iter().any(|a| a == "--allow-problems");
            let target = rest
                .iter()
                .find(|a| *a != "--allow-problems")
                .map_or(".", String::as_str);
            let target = std::path::Path::new(target);
            if !target.is_file() {
                let built = lyite::app::build(target, allow)?;
                eprintln!("lyite: built {}", built.out.display());
                return Ok(ExitCode::SUCCESS);
            }
            let built = lyite::translator::build::build_file(target).map_err(|e| e.to_string())?;
            println!(
                "{}: {} declarations, {} modules, entries {}; {:.0} ms",
                built.out.display(),
                built.declarations,
                built.modules,
                built.entries.join(", "),
                built.ms
            );
            if built.problems.is_empty() {
                return Ok(ExitCode::SUCCESS);
            }
            println!("{} part(s) could not be translated:", built.problems.len());
            for p in &built.problems {
                println!("  {p}");
            }
            Ok(if allow { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        ("dev", rest) => {
            let (dir, flags) = match rest.first() {
                Some(first) if !first.starts_with("--") => (first.as_str(), &rest[1..]),
                _ => (".", rest),
            };
            lyite::app::dev(std::path::Path::new(dir), flags)?;
            Ok(ExitCode::SUCCESS)
        }
        ("serve", [dir, rest @ ..]) => {
            lyite::alloc::return_memory_to_system();
            serve(serve_options(dir, rest)?)?;
            Ok(ExitCode::SUCCESS)
        }
        ("parent", rest) => {
            lyite::alloc::return_memory_to_system();
            lyite::parent::run(&parent_options(rest)?, &|args: &[String]| match args {
                [serve, dir, rest @ ..] if serve == "serve" => serve_options(dir, rest),
                _ => Err("a server is started with serve <dir> [flags], as `lyite serve` takes them".into()),
            })?;
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(USAGE.into()),
    }
}

/// The options of `lyite serve <dir> [flags]`.
fn serve_options(dir: &str, rest: &[String]) -> Result<ServeOptions, String> {
    let app = std::path::Path::new(dir);
    let is_app = lyite::app::is_app(app);
    let mut options = ServeOptions {
        templates: dir.into(),
        ..ServeOptions::default()
    };
    let mut fetch = lyite::fetch::Policy::new(std::time::Duration::from_secs(5), 8 << 20);
    if is_app {
        if lyite::app::is_stale(app) {
            lyite::app::build(app, rest.iter().any(|a| a == "--allow-problems"))?;
        }
        options.templates = app.join(lyite::app::OUT).join("no-templates");
        options.program = Some(app.join(lyite::app::OUT).join("program.json"));
        options.app = Some(lyite::app::site::Site::load(app)?);
        options.listen = "127.0.0.1:3000".into();
    }
    let mut flags = rest.iter();
    while let Some(flag) = flags.next() {
        let mut value = || flags.next().cloned().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--allow-problems" => {}
            "--listen" => options.listen = value()?,
            "--max-connections" => {
                options.max_connections = value()?.parse().map_err(|_| "--max-connections must be a number")?
            }
            "--timeout" => {
                let seconds: f64 = value()?.parse().map_err(|_| "--timeout must be a number of seconds")?;
                options.request_timeout = std::time::Duration::from_secs_f64(seconds.max(0.1));
            }
            "--max-body" => options.max_body = value()?.parse().map_err(|_| "--max-body must be a number")?,
            "--watch" => options.watch = true,
            "--pages" => options.pages = Some(value()?.into()),
            "--write-token-file" => {
                let file = value()?;
                let token = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
                options.write_token = Some(token.trim().to_string());
            }
            "--max-shared-bytes" => {
                options.max_shared_bytes = value()?.parse().map_err(|_| "--max-shared-bytes must be a number")?
            }
            "--max-results" => options.max_results = value()?.parse().map_err(|_| "--max-results must be a number")?,
            "--socket-mode" => {
                let mode = value()?;
                options.socket_mode = Some(
                    u32::from_str_radix(mode.trim_start_matches("0o"), 8)
                        .ok()
                        .filter(|m| *m <= 0o777)
                        .ok_or("--socket-mode takes octal permission bits, like 666")?,
                )
            }
            "--fetch-base" => fetch.base = Some(value()?),
            "--fetch-allow" => fetch.allow.extend(
                value()?
                    .split(',')
                    .map(|h| h.trim().to_string())
                    .filter(|h| !h.is_empty()),
            ),
            "--fetch-timeout" => {
                let seconds: f64 = value()?
                    .parse()
                    .map_err(|_| "--fetch-timeout must be a number of seconds")?;
                fetch.timeout = std::time::Duration::from_secs_f64(seconds.max(0.1));
            }
            "--fetch-ca" => {
                let file = value()?;
                let text = std::fs::read(&file).map_err(|e| format!("{file}: {e}"))?;
                fetch
                    .ca
                    .extend(lyite::fetch::read_pem_certificates(&text).map_err(|e| format!("{file}: {e}"))?);
            }
            "--origin" => options.origin = Some(value()?),
            "--program" => options.program = Some(value()?.into()),
            "--program-env" => {
                let file = value()?;
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
                options.program_env = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            }
            "--mount" => {
                let mount = value()?;
                let (prefix, dir) = mount.split_once('=').ok_or("--mount takes prefix=dir")?;
                options.mounts.push((prefix.to_string(), dir.into()));
            }
            other => return Err(format!("unknown flag {other}\n{USAGE}")),
        }
    }
    if fetch.base.is_some() || !fetch.allow.is_empty() {
        options.fetch = Some(fetch);
    }
    Ok(options)
}

/// The options of `lyite parent [flags]`.
fn parent_options(rest: &[String]) -> Result<lyite::parent::Options, String> {
    let mut options = lyite::parent::Options::default();
    let mut flags = rest.iter();
    while let Some(flag) = flags.next() {
        let mut value = || flags.next().cloned().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--program" => options.program = Some(value()?.into()),
            "--program-env" => {
                let file = value()?;
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
                options.program_env = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            }
            "--add" => options.add.push(value()?.into()),
            "--warm" => options.warm.push(value()?.into()),
            "--read-all" => options.read_all = true,
            "--as" => options.as_user = Some(lyite::confine::Ids::parse(&value()?)?),
            "--server-users" => options.server_users = lyite::confine::Ids::parse_list(&value()?)?,
            other => return Err(format!("unknown flag {other}\n{USAGE}")),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = match lyite::alloc::take_limit_flag(&args) {
        Ok((limit, rest)) => {
            if let Some(megabytes) = limit {
                lyite::alloc::limit_memory(megabytes);
            }
            rest
        }
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    run(&args).unwrap_or_else(|message| {
        eprintln!("{message}");
        ExitCode::FAILURE
    })
}

/// Most of what a render allocates is small and short-lived: the small-block allocator reuses it.
#[global_allocator]
static ALLOC: lyite::alloc::Small = lyite::alloc::Small;
