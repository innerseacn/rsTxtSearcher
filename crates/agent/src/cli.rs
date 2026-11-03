//! The `rstxt-agent` command line.
//!
//! Success writes one compact JSON document to stdout (JSON-first, pipe into
//! `jq`); failures write a compact JSON error to stderr and exit non-zero.
//! Usage errors exit 2 and print the usage block to stderr, per 票 #106.

use std::io::Write;

use serde_json::json;

use crate::error::Error;
use crate::ops;
use crate::params::{
    FailuresParams, Filters, Mode, PreviewParams, SearchParams, SortKey, SortSpec,
};
use rstxt_core::agent_api::DataPaths;

const USAGE: &str = "\
rstxt-agent — read-only search/preview/stats/failures over the rsTxtSearcher index

USAGE:
  rstxt-agent search <query> [options]
  rstxt-agent preview <path> [--offset N]
  rstxt-agent stats
  rstxt-agent failures [--limit N] [--offset N] [--group KEY]
  rstxt-agent open <path>
  rstxt-agent reveal <path>
  rstxt-agent mcp
  rstxt-agent help | --version

SEARCH OPTIONS:
  --mode precise|fuzzy     precise (default) literal match; fuzzy n-gram recall
  --limit N                page size (default 20, max 20000)
  --offset N               rows to skip (default 0)
  --sort name|path|category|mtime|size
                           client-side sort (default order is descending,
                           matching the UI's first click)
  --asc | --desc           sort direction (default descending)
  FILTERS (all optional, dimensions are ANDed, values ORed):
  --name SUBSTRING         file name contains (case-insensitive)
  --path SUBSTRING         full path contains (case-insensitive)
  --group G                extension group: document|sheet|image|other
  --ext EXT                extension, with or without the dot (repeatable)
  --time PRESET            today|yesterday|60d (local time, UI presets)
  --after YYYY-MM-DD       modified on/after this local day (inclusive)
  --before YYYY-MM-DD      modified on/before this local day (inclusive)
  --min-size BYTES         size lower bound (inclusive)
  --max-size BYTES         size upper bound (inclusive)

FAILURES OPTIONS (five groups of 未索引 files):
  --limit N                drilldown page size (default 50, max 20000)
  --offset N               rows to skip (default 0)
  --group KEY              drill down into parse|encrypted|archive|image|other

MCP:
  `rstxt-agent mcp` speaks line-delimited JSON-RPC 2.0 on stdin/stdout
  (initialize / tools/list / tools/call). Read-only: no scan trigger is exposed.

The data directory follows the app precedence: $RSTXT_HOME, then the
~/.rstxt-location pointer, then ~/.rstxt. Nothing is created or modified.
";

#[derive(Debug)]
enum Command {
    Search(Box<SearchParams>),
    Preview(PreviewParams),
    Stats,
    Failures(FailuresParams),
    Open(String, bool),
    Mcp,
    Help,
    Version,
}

pub fn run(args: Vec<String>) -> i32 {
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    run_with(args, &mut out, &mut err)
}

pub fn run_with<W: Write, E: Write>(args: Vec<String>, out: &mut W, err: &mut E) -> i32 {
    let command = match parse(args) {
        Ok(command) => command,
        Err(Error::Usage(message)) => {
            let _ = writeln!(err, "error: {message}\n\n{USAGE}");
            return 2;
        }
        Err(other) => {
            let _ = writeln!(err, "error: {other}");
            return 1;
        }
    };

    match command {
        Command::Help => {
            let _ = write!(out, "{USAGE}");
            0
        }
        Command::Version => {
            let _ = writeln!(out, "rstxt-agent {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Command::Mcp => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            crate::mcp::serve(stdin.lock(), stdout.lock());
            0
        }
        other => execute(other, out, err),
    }
}

fn execute<W: Write, E: Write>(command: Command, out: &mut W, err: &mut E) -> i32 {
    let paths = DataPaths::resolve();
    let result = match command {
        Command::Search(params) => ops::search(&paths, &params).map(to_value),
        Command::Preview(params) => ops::preview(&paths, &params).map(to_value),
        Command::Stats => ops::stats(&paths).map(to_value),
        Command::Failures(params) => ops::failures(&paths, &params).map(to_value),
        Command::Open(path, reveal) => ops::open(&path, reveal).map(to_value),
        Command::Mcp | Command::Help | Command::Version => unreachable!("handled above"),
    };
    match result {
        Ok(value) => {
            let _ = writeln!(out, "{value}");
            0
        }
        Err(Error::Usage(message)) => {
            let _ = writeln!(err, "error: {message}\n\n{USAGE}");
            2
        }
        Err(error) => {
            let payload = json!({
                "error": {
                    "code": error.code(),
                    "message": error.message(),
                }
            });
            let _ = writeln!(err, "{payload}");
            1
        }
    }
}

fn to_value<T: serde::Serialize>(value: T) -> serde_json::Value {
    serde_json::to_value(value).expect("output model is serialisable")
}

fn parse(args: Vec<String>) -> Result<Command, Error> {
    let Some(command) = args.first().map(String::as_str) else {
        return Ok(Command::Help);
    };
    let rest = &args[1..];
    match command {
        "help" | "--help" | "-h" => Ok(Command::Help),
        "--version" | "-V" => Ok(Command::Version),
        "mcp" => {
            no_extra(rest, "mcp")?;
            Ok(Command::Mcp)
        }
        "search" => parse_search(rest),
        "preview" => parse_preview(rest),
        "stats" => {
            no_extra(rest, "stats")?;
            Ok(Command::Stats)
        }
        "failures" => parse_failures(rest),
        "open" => parse_path(rest, "open", false),
        "reveal" => parse_path(rest, "reveal", true),
        other => Err(Error::usage(format!("unknown command '{other}'"))),
    }
}

fn no_extra(args: &[String], command: &str) -> Result<(), Error> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(Error::usage(format!(
            "`{command}` takes no arguments (got '{}')",
            args[0]
        )))
    }
}

fn parse_path(args: &[String], command: &str, reveal: bool) -> Result<Command, Error> {
    if args.is_empty() {
        return Err(Error::usage(format!("{command} requires <path>")));
    }
    if args.iter().any(|arg| arg.starts_with("--")) {
        return Err(Error::usage(format!("{command} takes only a path")));
    }
    let path = args.join(" ");
    Ok(if reveal {
        Command::Open(path, true)
    } else {
        Command::Open(path, false)
    })
}

fn parse_search(args: &[String]) -> Result<Command, Error> {
    let mut query_parts: Vec<String> = Vec::new();
    let mut params = SearchParams {
        query: String::new(),
        mode: None,
        limit: None,
        offset: None,
        sort: None,
        filters: Some(Filters::default()),
    };
    let mut filters = Filters::default();
    let mut sort_key: Option<SortKey> = None;
    let mut sort_asc = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "--mode" => {
                let value = take(args, &mut i, "--mode")?;
                if Mode::parse(&value).is_none() {
                    return Err(Error::usage(format!(
                        "--mode expects precise|fuzzy, got '{value}'"
                    )));
                }
                params.mode = Some(value);
            }
            "--limit" => params.limit = Some(parse_usize(&take(args, &mut i, "--limit")?, "--limit")?),
            "--offset" => {
                params.offset = Some(parse_usize(&take(args, &mut i, "--offset")?, "--offset")?)
            }
            "--sort" => {
                let value = take(args, &mut i, "--sort")?;
                sort_key = Some(SortKey::parse(&value).ok_or_else(|| {
                    Error::usage(format!(
                        "--sort expects name|path|category|mtime|size, got '{value}'"
                    ))
                })?);
            }
            "--asc" => sort_asc = true,
            "--desc" => sort_asc = false,
            "--name" => filters.name = Some(take(args, &mut i, "--name")?),
            "--path" => filters.path = Some(take(args, &mut i, "--path")?),
            "--group" => filters.groups.push(take(args, &mut i, "--group")?),
            "--ext" => filters.exts.push(take(args, &mut i, "--ext")?),
            "--time" => filters.time = Some(take(args, &mut i, "--time")?),
            "--after" => filters.after = Some(take(args, &mut i, "--after")?),
            "--before" => filters.before = Some(take(args, &mut i, "--before")?),
            "--min-size" => {
                let value = take(args, &mut i, "--min-size")?;
                filters.min_size = Some(parse_i64(&value, "--min-size")?);
            }
            "--max-size" => {
                let value = take(args, &mut i, "--max-size")?;
                filters.max_size = Some(parse_i64(&value, "--max-size")?);
            }
            "--" => {
                query_parts.extend(args[i + 1..].iter().cloned());
                break;
            }
            other if other.starts_with('-') => {
                return Err(Error::usage(format!("unknown search option '{other}'")));
            }
            other => query_parts.push(other.to_string()),
        }
        i += 1;
    }

    if query_parts.is_empty() {
        return Err(Error::usage("search requires <query>"));
    }
    params.query = query_parts.join(" ");
    params.sort = sort_key.map(|key| SortSpec {
        key: key.as_str().to_string(),
        asc: sort_asc,
    });
    params.filters = Some(filters);
    Ok(Command::Search(Box::new(params)))
}

fn parse_preview(args: &[String]) -> Result<Command, Error> {
    let mut path: Option<String> = None;
    let mut offset: Option<u64> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--offset" => {
                let value = take(args, &mut i, "--offset")?;
                offset = Some(value.parse().map_err(|_| {
                    Error::usage(format!("--offset expects a non-negative integer, got '{value}'"))
                })?);
            }
            other if other.starts_with('-') => {
                return Err(Error::usage(format!("unknown preview option '{other}'")));
            }
            other => {
                if path.is_some() {
                    return Err(Error::usage("preview takes exactly one <path>"));
                }
                path = Some(other.to_string());
            }
        }
        i += 1;
    }
    let path = path.ok_or_else(|| Error::usage("preview requires <path>"))?;
    Ok(Command::Preview(PreviewParams { path, offset }))
}

fn parse_failures(args: &[String]) -> Result<Command, Error> {
    let mut params = FailuresParams::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                params.limit = Some(parse_usize(&take(args, &mut i, "--limit")?, "--limit")?)
            }
            "--offset" => {
                params.offset = Some(parse_usize(&take(args, &mut i, "--offset")?, "--offset")?)
            }
            "--group" => params.group = Some(take(args, &mut i, "--group")?),
            other => return Err(Error::usage(format!("unknown failures option '{other}'"))),
        }
        i += 1;
    }
    Ok(Command::Failures(params))
}

fn take(args: &[String], i: &mut usize, flag: &str) -> Result<String, Error> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| Error::usage(format!("{flag} requires a value")))
}

fn parse_usize(value: &str, flag: &str) -> Result<usize, Error> {
    value.parse().map_err(|_| {
        Error::usage(format!(
            "{flag} expects a non-negative integer, got '{value}'"
        ))
    })
}

fn parse_i64(value: &str, flag: &str) -> Result<i64, Error> {
    value
        .parse()
        .map_err(|_| Error::usage(format!("{flag} expects an integer, got '{value}'")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> (i32, String, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with(
            args.iter().map(|s| s.to_string()).collect(),
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn search_parses_query_words_and_every_filter() {
        let command = parse(
            [
                "search",
                "报告",
                "&",
                "备忘",
                "--mode",
                "fuzzy",
                "--limit",
                "5",
                "--offset",
                "2",
                "--sort",
                "mtime",
                "--asc",
                "--name",
                "notes",
                "--path",
                "docs",
                "--group",
                "document",
                "--ext",
                ".md",
                "--time",
                "today",
                "--after",
                "2026-01-01",
                "--before",
                "2026-12-31",
                "--min-size",
                "1",
                "--max-size",
                "9",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        )
        .unwrap();
        let Command::Search(params) = command else {
            panic!("expected search");
        };
        assert_eq!(params.query, "报告 & 备忘");
        assert_eq!(params.mode.as_deref(), Some("fuzzy"));
        assert_eq!(params.limit, Some(5));
        assert_eq!(params.offset, Some(2));
        let sort = params.sort.unwrap();
        assert_eq!(sort.key, "mtime");
        assert!(sort.asc);
        let filters = params.filters.unwrap();
        assert_eq!(filters.name.as_deref(), Some("notes"));
        assert_eq!(filters.groups, vec!["document"]);
        assert_eq!(filters.exts, vec![".md"]);
        assert_eq!(filters.min_size, Some(1));
        assert_eq!(filters.max_size, Some(9));
    }

    #[test]
    fn unknown_subcommands_and_flags_exit_2_with_usage() {
        let (code, out, err) = run(&["bogus"]);
        assert_eq!(code, 2);
        assert!(out.is_empty());
        assert!(err.contains("unknown command 'bogus'"));
        assert!(err.contains("USAGE:"));

        let (code, _, err) = run(&["search", "x", "--bogus"]);
        assert_eq!(code, 2);
        assert!(err.contains("unknown search option '--bogus'"));

        let (code, _, err) = run(&["search"]);
        assert_eq!(code, 2);
        assert!(err.contains("search requires <query>"));

        let (code, _, err) = run(&["preview"]);
        assert_eq!(code, 2);
        assert!(err.contains("preview requires <path>"));

        let (code, _, err) = run(&["stats", "extra"]);
        assert_eq!(code, 2);
        assert!(err.contains("takes no arguments"));
    }

    #[test]
    fn missing_flag_value_is_a_usage_error() {
        let (code, _, err) = run(&["search", "x", "--limit"]);
        assert_eq!(code, 2);
        assert!(err.contains("--limit requires a value"));
    }

    #[test]
    fn double_dash_stops_option_parsing() {
        let command = parse(
            ["search", "--", "--literal", "query"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        )
        .unwrap();
        let Command::Search(params) = command else {
            panic!("expected search");
        };
        assert_eq!(params.query, "--literal query");
    }

    #[test]
    fn open_and_reveal_keep_paths_with_spaces() {
        let Command::Open(path, reveal) =
            parse(["reveal", "/tmp/my", "dir/a.txt"].iter().map(|s| s.to_string()).collect())
                .unwrap()
        else {
            panic!("expected open");
        };
        assert_eq!(path, "/tmp/my dir/a.txt");
        assert!(reveal);

        let Command::Open(path, reveal) =
            parse(["open", "/tmp/a.txt"].iter().map(|s| s.to_string()).collect()).unwrap()
        else {
            panic!("expected open");
        };
        assert_eq!(path, "/tmp/a.txt");
        assert!(!reveal);
    }

    #[test]
    fn help_and_version_are_successful() {
        let (code, out, _) = run(&["help"]);
        assert_eq!(code, 0);
        assert!(out.contains("rstxt-agent search <query>"));

        let (code, out, _) = run(&["--version"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("rstxt-agent "));
    }
}
