//! lyitejs render <templates> <template> <data.json>
//! lyitejs parity <templates> <template> <data.json> <expected.html>
//! lyitejs bench  <templates> <template> <data.json> <runs>
//! lyitejs serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--mount prefix=dir]... [--watch] [--max-body bytes] [--socket-mode octal]

use lyitejs::server::{serve, ServeOptions};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  lyitejs render <templates> <template> <data.json>
  lyitejs parity <templates> <template> <data.json> <expected.html>
  lyitejs bench  <templates> <template> <data.json> <runs>
  lyitejs serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--mount prefix=dir]... [--watch] [--max-body bytes] [--socket-mode octal]";

fn render(
    dir: &str,
    template: &str,
    data_path: &str,
) -> Result<(lyitejs::Renderer, serde_json::Value, String), String> {
    let renderer = lyitejs::Renderer::builder()
        .templates_dir(dir)
        .map_err(|e| format!("{e:#}"))?
        .build();
    let text = std::fs::read_to_string(data_path).map_err(|e| format!("{data_path}: {e}"))?;
    let data: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{data_path}: {e}"))?;
    let html = renderer.render(template, &data).map_err(|e| lyitejs::describe(&e))?;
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
        "first difference at byte {at} (line {line})\n  lyitejs: {}\n  react: {}",
        around(actual),
        around(expected)
    ))
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let Some(command) = args.first() else {
        return Err(USAGE.into());
    };
    match (command.as_str(), &args[1..]) {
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
        ("serve", [dir, rest @ ..]) => {
            let mut options = ServeOptions {
                templates: dir.into(),
                ..ServeOptions::default()
            };
            let mut flags = rest.iter();
            while let Some(flag) = flags.next() {
                let mut value = || flags.next().cloned().ok_or(format!("{flag} needs a value"));
                match flag.as_str() {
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
                    "--socket-mode" => {
                        let mode = value()?;
                        options.socket_mode = Some(
                            u32::from_str_radix(mode.trim_start_matches("0o"), 8)
                                .ok()
                                .filter(|m| *m <= 0o777)
                                .ok_or("--socket-mode takes octal permission bits, like 666")?,
                        )
                    }
                    "--mount" => {
                        let mount = value()?;
                        let (prefix, dir) = mount.split_once('=').ok_or("--mount takes prefix=dir")?;
                        options.mounts.push((prefix.to_string(), dir.into()));
                    }
                    other => return Err(format!("unknown flag {other}\n{USAGE}")),
                }
            }
            serve(options)?;
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(&args).unwrap_or_else(|message| {
        eprintln!("{message}");
        ExitCode::FAILURE
    })
}
