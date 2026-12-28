//! Both protocols render one disposable scenario. No shell or provider calls.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    process::{Command, Stdio},
};

fn log(dir: &Path, event: Value) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log"))
        .unwrap();
    writeln!(f, "{event}").unwrap();
}
fn hang() -> ! {
    loop {
        std::thread::park()
    }
}
fn main() {
    let file = env::var("SCENARIO").unwrap();
    let dir = Path::new(&file).parent().unwrap();
    let s: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    let names: Vec<_> = env::vars_os().map(|(k, _)| k).collect();
    let inside = |name| Path::new(&env::var(name).unwrap()).starts_with(dir);
    log(
        dir,
        json!({"argv":args,"names":names.iter().map(|k|k.to_str().unwrap()).collect::<Vec<_>>(),"home":inside("HOME"),"config":inside("CODEX_HOME")}),
    );
    match args[0].as_str() {
        "--version" => println!("fixture 1"),
        "login" => println!(
            "{}",
            match s["login"].as_str() {
                Some("chatgpt") => "Logged in using ChatGPT",
                Some("apiKey") => "Logged in using API key",
                _ => "Not logged in",
            }
        ),
        "exec" => exec(&s, &args, dir),
        "app-server" => server(&s, dir),
        _ => panic!("unexpected command"),
    }
}
fn exec(s: &Value, args: &[String], dir: &Path) {
    let prompt = io::read_to_string(io::stdin()).unwrap();
    log(dir, json!({"prompt":prompt}));
    if s["fault"] == "lost" && args.iter().any(|a| a == "resume") {
        eprintln!("no rollout found for thread id");
        std::process::exit(1)
    }
    if s["fault"] == "early" {
        hang()
    }
    println!("{}", json!({"type":"thread.started","thread_id":"t"}));
    match s["fault"].as_str() {
        Some("crash") => std::process::exit(1),
        Some("malformed") => {
            println!("{{");
            return;
        }
        Some("failure") => {
            println!(
                "{}",
                json!({"type":"turn.failed","error":{"message":"unknown"}})
            );
            return;
        }
        Some("limit" | "limitHang") => {
            println!(
                "{}",
                json!({"type":"turn.failed","error":{"message":"hit your usage limit, try again at 123"}})
            );
            if s["fault"] == "limitHang" {
                hang()
            }
            return;
        }
        Some("timeout" | "cancel" | "ignored" | "silent" | "stopReading") => hang(),
        _ => (),
    }
    for item in s["extra"].as_array().into_iter().flatten() {
        let mut item = item.clone();
        if item["type"] == "mcpToolCall" {
            item["type"] = json!("mcp_tool_call");
        } else {
            item["type"] = json!("command_execution");
            item["aggregated_output"] = item["aggregatedOutput"].take();
            item["exit_code"] = item["exitCode"].take();
        }
        println!("{}", json!({"type":"item.completed","item":item}));
    }
    if !s["tool"].is_null() {
        let mut item = s["tool"].clone();
        item["type"] = json!("command_execution");
        item["aggregated_output"] = item["aggregatedOutput"].take();
        item["exit_code"] = item["exitCode"].take();
        println!("{}", json!({"type":"item.completed","item":item}));
    }
    if !s["answer"].is_null() {
        println!(
            "{}",
            json!({"type":"item.completed","item":{"type":"agent_message","text":s["answer"].to_string()}})
        )
    }
    let u = &s["usage"];
    println!(
        "{}",
        json!({"type":"turn.completed","usage":{"input_tokens":u["inputTokens"],"cached_input_tokens":u["cachedInputTokens"],"output_tokens":u["outputTokens"]}})
    );
}
fn server(s: &Value, dir: &Path) {
    let fault = s["fault"].as_str().unwrap();
    let mut pending = 0;
    for line in io::stdin().lock().lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        log(dir, v.clone());
        let id = &v["id"];
        let reply = |result: Value| println!("{}", json!({"id":id,"result":result}));
        match v["method"].as_str() {
            Some("initialize") => {
                if fault == "preHang" {
                    hang()
                }
                if fault == "stale" {
                    println!("{}", json!({"id":-1,"error":{}}))
                }
                reply(json!({"userAgent":"fixture"}));
                if fault == "stale" {
                    reply(json!({}))
                }
            }
            Some("initialized") => (),
            Some("account/read") => reply(json!({"account":{"type":s["login"]}})),
            Some("account/rateLimits/read") => reply(json!({"rateLimits":s["limits"]})),
            Some("thread/resume") if fault == "lost" => println!(
                "{}",
                json!({"id":id,"error":{"code":-1,"message":"no rollout found for thread id"}})
            ),
            Some("thread/start" | "thread/resume") => reply(json!({"thread":{"id":"t"}})),
            Some("turn/start") => {
                if fault == "noStart" || fault == "early" {
                    hang()
                }
                if fault == "stopReading" {
                    // Holds the read end of stdin past the server's end, for a bounded time.
                    let mut descendant = Command::new("/bin/sleep")
                        .arg("10")
                        .stdin(Stdio::inherit())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .unwrap();
                    fs::write(dir.join("descendant"), descendant.id().to_string()).unwrap();
                    std::thread::spawn(move || descendant.wait());
                }
                reply(json!({"turn":{"id":s["turn"],"status":"inProgress"}}));
                if fault == "stale" {
                    reply(json!({"turn":{"id":"old"}}))
                }
                for raw in s["script"].as_array().unwrap() {
                    println!("{raw}");
                    if raw.get("id").is_some() {
                        pending += 1
                    }
                }
                match fault {
                    "crash" => std::process::exit(1),
                    "malformed" => println!("{{"),
                    // Valid and harmless apart from its length.
                    "oversized" => {
                        println!(
                            "{}",
                            json!({"method":"fixture/noise","params":{"pad":"x".repeat(16 * 1024 * 1024)}})
                        );
                        finish(s)
                    }
                    "timeout" | "cancel" | "late" => (),
                    "ignored" | "stopReading" => hang(),
                    "credit" | "exhausted" | "limitHang" => {
                        let mut limits = s["limits"].clone();
                        if fault == "credit" {
                            limits["credits"]["hasCredits"] = json!(true)
                        } else {
                            limits["primary"]["usedPercent"] = json!(100)
                        }
                        println!(
                            "{}",
                            json!({"method":"account/rateLimits/updated","params":{"rateLimits":limits}})
                        )
                    }
                    "silent" if pending == 0 => hang(),
                    _ if pending == 0 => finish(s),
                    _ => (),
                }
            }
            None => {
                pending -= 1;
                if pending == 0 && fault == "silent" {
                    hang()
                }
                if pending == 0 {
                    finish(s)
                }
            }
            Some("turn/interrupt") => {
                reply(json!({}));
                if let Some(after) = s["after_interrupt"].as_array() {
                    for raw in after {
                        println!("{raw}")
                    }
                } else if fault == "late" {
                    finish(s)
                } else {
                    println!(
                        "{}",
                        json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":s["turn"],"status":"interrupted"}}})
                    )
                }
            }
            _ => panic!("unexpected method"),
        }
    }
}
fn finish(s: &Value) {
    let event = |method: &str, mut p: Value| {
        p["threadId"] = json!("t");
        p["turnId"] = s["turn"].clone();
        println!("{}", json!({"method":method,"params":p}));
    };
    for item in s["extra"].as_array().into_iter().flatten() {
        event("item/completed", json!({"item":item}))
    }
    if !s["tool"].is_null() {
        event("item/completed", json!({"item":s["tool"]}))
    }
    if !s["answer"].is_null() {
        event(
            "item/completed",
            json!({"item":{"id":"a","type":"agentMessage","text":s["answer"].to_string()}}),
        )
    }
    event(
        "thread/tokenUsage/updated",
        json!({"tokenUsage":{"total":s["usage"]}}),
    );
    let mut turn = json!({"id":s["turn"],"status":"completed"});
    match s["fault"].as_str() {
        Some("failure") => turn["status"] = json!("failed"),
        Some("limit" | "noReset") => {
            turn["status"] = json!("failed");
            turn["error"] = json!({"codexErrorInfo":"usageLimitExceeded"});
            if s["fault"] == "limit" {
                turn["error"]["resetsAt"] = json!(123)
            }
        }
        _ => (),
    }
    println!(
        "{}",
        json!({"method":"turn/completed","params":{"threadId":"t","turn":turn}})
    )
}
