//! `lyite render <templates dir> <template> <data.json> [locale]` prints the HTML.
//! `lyite bench <templates dir> <template> <data.json> <runs>` measures render time.

use std::process::ExitCode;
use std::time::Instant;

fn load(dir: &str, data_path: &str, locale: Option<&str>) -> Result<(lyite::Renderer, serde_json::Value), String> {
    let mut builder = lyite::Renderer::builder().templates_dir(dir).map_err(|e| e.to_string())?;
    if let Some(locale) = locale {
        builder = builder.locale(locale);
    }
    let text = std::fs::read_to_string(data_path).map_err(|e| format!("{data_path}: {e}"))?;
    let data = serde_json::from_str(&text).map_err(|e| format!("{data_path}: {e}"))?;
    Ok((builder.build(), data))
}

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [command, dir, template, data] if command == "render" => {
            let (renderer, data) = load(dir, data, None)?;
            print!("{}", renderer.render(template, &data).map_err(|e| format!("{e:#}"))?);
            Ok(())
        }
        [command, dir, template, data, locale] if command == "render" => {
            let (renderer, data) = load(dir, data, Some(locale))?;
            print!("{}", renderer.render(template, &data).map_err(|e| format!("{e:#}"))?);
            Ok(())
        }
        [command, dir, template, data, runs] if command == "bench" => {
            let runs: u32 = runs.parse().map_err(|_| "runs must be a number".to_string())?;
            let (renderer, data) = load(dir, data, None)?;
            let html = renderer.render(template, &data).map_err(|e| format!("{e:#}"))?;
            let started = Instant::now();
            for _ in 0..runs {
                std::hint::black_box(renderer.render(template, &data).map_err(|e| e.to_string())?);
            }
            let per = started.elapsed() / runs.max(1);
            println!("{} bytes, {:.3} ms per render over {runs} runs", html.len(), per.as_secs_f64() * 1e3);
            Ok(())
        }
        _ => Err("usage: lyite render <dir> <template> <data.json> [locale] | lyite bench <dir> <template> <data.json> <runs>".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
