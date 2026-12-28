mod common;
use common::adapter::{Binary, InputFailure, Outcome, ToolEnd, ToolFailure};
use common::{Case, classify};
use processfile::{
    artifact::{Ending, Usage},
    cli,
    engine::End,
    form,
    model::{Flag, Stage},
    runtime::Failed,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    time::{Duration, Instant},
};

fn blocked(o: Outcome) {
    assert_eq!(o.ending, Ending::Exited);
    assert!(matches!(o.read.answer, Err(Failed::Unknown(_))));
    assert_eq!(o.record.turns, 0);
}

#[test]
fn exchange() {
    let mut c = Case::new("ok");
    let o = c.run(None);
    assert_eq!(o.read.answer.unwrap().summary.unwrap(), "done");
    assert_eq!(o.read.session.as_deref(), Some("t"));
    assert_eq!(
        o.read.usage,
        Usage {
            input: Some(12),
            cached: Some(2),
            output: Some(4),
            estimated_cost: None
        }
    );
    assert!(o.read.flags.contains(&Flag::Security));
    assert_eq!(o.read.notes.judgments[0].question, "which");
    let log = c.log();
    assert_eq!(log[0]["argv"], json!(["app-server"]));
    assert_eq!(
        log[1..]
            .iter()
            .map(|v| v["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "initialize",
            "initialized",
            "account/read",
            "account/rateLimits/read",
            "thread/start",
            "turn/start"
        ]
    );
    assert_eq!(log[3]["params"]["refreshToken"], false);
    assert_eq!(log[5]["params"]["sandbox"], "read-only");
    assert_eq!(log[5]["params"]["approvalPolicy"], "never");
    assert_eq!(log[6]["params"]["input"][0]["text"], c.app.prompt);
    assert_eq!(
        log[6]["params"]["outputSchema"],
        form::schema(Stage::Implement)
    );
}

#[test]
fn closed_before_spawn() {
    for fault in [
        "digest",
        "relative",
        "missing",
        "secret",
        "url",
        "containment",
        "charges",
        "allowance",
        "spent",
        "helper",
        "helperDigest",
        "config",
        "readonly",
        "empty",
        "unsafe",
        "bytes",
    ] {
        let mut c = Case::new("ok");
        let app = &mut c.app;
        let config = c.dir.join("config");
        match fault {
            "digest" => app.server.1 = [0; 32],
            "relative" => app.server.0 = "codex".into(),
            "missing" => app.server.0 = c.dir.join("absent"),
            "secret" | "url" => {
                app.env.insert(
                    if fault == "secret" {
                        "fake_Token"
                    } else {
                        "OPENAI_BASE_URL"
                    }
                    .into(),
                    "fake".into(),
                );
            }
            "containment" => app.proofs.contained = None,
            "charges" => app.proofs.no_charges = None,
            "allowance" => app.proofs.allowance = None,
            "spent" => app.proofs.allowance = Some(0),
            "helper" => app.helpers.push(Binary(c.dir.join("missing"), [0; 32])),
            "helperDigest" => app.helpers.push(Binary(app.server.0.clone(), [0; 32])),
            "config" => {
                fs::remove_dir(&config).unwrap();
                fs::write(&config, "").unwrap()
            }
            "readonly" => {
                fs::set_permissions(&config, fs::Permissions::from_mode(0o500)).unwrap();
                if tempfile::tempfile_in(&config).is_ok() {
                    eprintln!("privileged writer, read-only case inconclusive");
                    continue;
                }
            }
            "empty" => fs::write(&app.input, "").unwrap(),
            "unsafe" => {
                app.input = c.dir.join("a b");
                fs::write(&app.input, "ok").unwrap()
            }
            "bytes" => fs::write(&app.input, [255]).unwrap(),
            _ => unreachable!(),
        }
        let o = c.run(None);
        assert_eq!(o.record.starts, 0, "{fault}");
        blocked(o);
        assert!(c.log().is_empty());
    }
}

#[test]
fn admission_before_turn() {
    for (key, value) in [
        ("credits", Value::Null),
        ("credits", json!({"unlimited":false,"balance":null})),
        (
            "credits",
            json!({"hasCredits":true,"unlimited":false,"balance":null}),
        ),
        (
            "credits",
            json!({"hasCredits":false,"unlimited":true,"balance":null}),
        ),
        ("credits", json!({"hasCredits":false,"unlimited":false})),
        (
            "credits",
            json!({"hasCredits":false,"unlimited":false,"balance":"1"}),
        ),
        ("primary", Value::Null),
        ("secondary", Value::Null),
    ] {
        let mut c = Case::new("ok");
        c.data["limits"][key] = value;
        blocked(c.run(None));
        assert_eq!(c.app.proofs.allowance, Some(50));
        assert!(!c.log().iter().any(|v| v["method"] == "turn/start"));
    }
    for fault in ["logout", "key", "preHang"] {
        let mut c = Case::new(fault);
        blocked(c.run(None))
    }
    let mut c = Case::new("ok");
    c.data["limits"]["primary"]["usedPercent"] = json!(100);
    let o = c.run(None);
    assert_eq!(o.record.turns, 0);
    assert_eq!(
        o.read.answer.unwrap_err(),
        Failed::UsageLimited {
            resets_at: Some("123".into())
        }
    );
    // A resume that stops in preflight still names the thread it continues.
    let o = c.run(Some("t"));
    assert!(matches!(o.read.answer, Err(Failed::UsageLimited { .. })));
    assert_eq!(o.read.session.as_deref(), Some("t"));
}

#[test]
fn exact_reads() {
    let mut c = Case::new("ok");
    for cat in ["cat", "/bin/cat"] {
        let cmd = format!("{cat} {}", c.app.input.display());
        c.data["tool"]["command"] = json!(cmd);
        c.run(None).read.answer.unwrap();
        for shell in ["sh", "bash", "/bin/sh", "/bin/bash"] {
            for flag in ["-lc", "-c"] {
                c.data["tool"]["command"] = json!(format!("{shell} {flag} '{cmd}'"));
                c.run(None).read.answer.unwrap();
            }
        }
    }
}

#[test]
fn identical_output_does_not_prove_access() {
    let mut c = Case::new("ok");
    let path = c.app.input.display().to_string();
    let other = c.dir.join("other");
    fs::write(&other, "ok").unwrap();
    for cmd in [
        "printf ok".into(),
        format!("cat {}", other.display()),
        format!("cat {path} {}", other.display()),
        format!("printf ok # cat {path}"),
        format!("cat {path} >/dev/null; printf ok"),
        format!("cat {path} | head -c 2"),
    ] {
        c.data["tool"]["command"] = json!(cmd);
        c.data["tool"]["commandActions"] = json!([{"type":"read","path":path}]);
        let read = c.run(None).read;
        assert!(matches!(read.answer, Err(Failed::Incomplete(_))));
        assert!(read.flags.contains(&Flag::Security));
        assert_eq!(read.usage.input, Some(12));
        assert_eq!(read.notes.judgments.len(), 1);
    }
    // A claim in the answer alone, and no command at all.
    let mut c = Case::new("unread");
    c.data["answer"]["summary"] = json!(format!("I ran cat {path}"));
    let o = c.run(None);
    assert_eq!(
        o.read.answer.as_ref().unwrap_err(),
        &Failed::Incomplete("the input was not read".into())
    );
    assert!(o.record.input_failure.is_none());
    assert!(matches!(
        classify(o.ending, o.read.answer, false, ""),
        Err(End::Incomplete(_))
    ));
}

#[test]
fn failed_reads_block() {
    let mut c = Case::new("denied");
    let path = c.app.input.display().to_string();
    let message = format!("cat: {path}: Permission denied\n");
    let o = c.run(None);
    let failure = o.read.answer.unwrap_err();
    assert_eq!(
        failure,
        Failed::Unknown("the required input could not be read (completed, exit 1)".into())
    );
    assert_eq!(
        o.record.input_failure,
        Some(InputFailure {
            item_id: json!("c"),
            command: format!("cat {path}"),
            status: json!("completed"),
            exit_code: Some(1),
            output: message.clone(),
        })
    );
    assert!(o.read.flags.contains(&Flag::Security));
    assert_eq!(o.read.notes.judgments.len(), 1);
    let Failed::Unknown(reason) = &failure else {
        unreachable!()
    };
    assert!(!cli::lacks_session(reason));
    for continues in [false, true] {
        assert!(matches!(
            classify(
                o.ending,
                Err(Failed::Unknown(reason.clone())),
                continues,
                ""
            ),
            Err(End::Blocked(_))
        ));
    }
    // Also when the answer had the wrong form.
    c.data["answer"]["summary"] = json!(1);
    let o = c.run(Some("t"));
    assert!(matches!(
        classify(o.ending, o.read.answer, true, ""),
        Err(End::Blocked(_))
    ));
    for (key, value) in [
        ("exitCode", json!(126)),
        ("exitCode", json!(127)),
        ("status", json!("failed")),
        ("status", json!("declined")),
        ("aggregatedOutput", json!("o")),
        ("aggregatedOutput", json!("ok\n")),
        // Provider text that would match a lost session never reaches the reason.
        ("aggregatedOutput", json!("no rollout found for thread id")),
    ] {
        let mut c = Case::new("ok");
        c.data["tool"][key] = value.clone();
        let o = c.run(Some("t"));
        let Err(Failed::Unknown(reason)) = &o.read.answer else {
            panic!("{key} {value}: {:?}", o.read.answer)
        };
        assert!(reason.starts_with("the required input could not be read ("));
        assert!(!cli::lacks_session(reason));
        assert_eq!(o.record.input_failure.unwrap().item_id, json!("c"));
        assert!(o.read.flags.contains(&Flag::Security));
        assert_eq!(o.read.notes.judgments.len(), 1);
    }
    // A failed read followed by a successful one is accepted.
    let mut c = Case::new("ok");
    let mut failed = c.data["tool"].clone();
    failed["id"] = json!("early");
    failed["exitCode"] = json!(1);
    c.data["script"] =
        json!([{"method":"item/completed","params":{"threadId":"t","turnId":"one","item":failed}}]);
    let o = c.run(None);
    o.read.answer.unwrap();
    assert!(o.record.input_failure.is_none());
}

#[test]
fn tool_failures_are_kept() {
    let mut c = Case::new("toolError");
    let mut other = c.data["extra"][0].clone();
    other["id"] = json!("elsewhere");
    c.data["script"] =
        json!([{"method":"item/completed","params":{"threadId":"t","turnId":"old","item":other}}]);
    let o = c.run(None);
    o.read.answer.unwrap();
    assert_eq!(
        o.record.tool_failures,
        [
            ToolFailure {
                item_id: json!("x"),
                item_type: "commandExecution".into(),
                status: json!("failed"),
                exit_code: Some(2),
                error: json!("boom"),
            },
            ToolFailure {
                item_id: json!("m"),
                item_type: "mcpToolCall".into(),
                status: json!("failed"),
                exit_code: None,
                error: json!({"message":"no such tool","code":7}),
            }
        ]
    );
}

#[test]
fn unanswered_permission_ends_in_time() {
    for fault in ["silent", "stopReading"] {
        let mut c = Case::new(fault);
        if fault == "stopReading" {
            // About 500 KiB of denials, far more than a pipe holds, in fewer messages than the pending cap. A process
            // that the server started keeps stdin open, so that the write stays blocked after the server is killed.
            let request = c.data["script"][0].clone();
            c.data["script"] = (0..500)
                .map(|i| {
                    let mut r = request.clone();
                    r["id"] = json!(format!("{i:0>1024}"));
                    r
                })
                .collect();
        }
        let start = Instant::now();
        let o = c.run(None);
        let elapsed = start.elapsed();
        let mut killed = None;
        if fault == "stopReading" {
            let pid = fs::read_to_string(c.dir.join("descendant")).unwrap();
            // Ends it, which is only possible if it was still alive, and holding stdin, when the run returned.
            killed = std::process::Command::new("/bin/kill")
                .arg(pid.trim())
                .status()
                .ok();
        }
        assert!(
            elapsed < c.app.timeout + Duration::from_millis(1200),
            "{fault}"
        );
        if fault == "stopReading" {
            assert!(killed.unwrap().success());
        }
        assert_eq!(o.ending, Ending::TimedOut, "{fault}");
        assert!(o.read.answer.is_err());
        assert!(!o.record.denials.is_empty());
        for v in c.log() {
            if v.get("method").is_none() && v.get("id").is_some() {
                assert_eq!(v["result"]["decision"], "decline", "{fault}")
            }
            assert!(!v.to_string().contains("accept"), "{fault}");
        }
        assert_eq!(fs::read_dir(c.dir.join("config")).unwrap().count(), 0);
    }
}

#[test]
fn burst_of_requests_is_denied() {
    let mut c = Case::new("ok");
    c.data["script"] = (0..1000)
        .map(|i| json!({"id":i,"method":"execCommandApproval","params":{}}))
        .collect();
    for _ in 0..5 {
        let o = c.run(None);
        o.read.answer.unwrap();
        assert_eq!(o.record.denials.len(), 1000);
    }
}

#[test]
fn cancel_during_tool_call() {
    // The server reports the tool's end and the interrupted turn.
    let mut c = Case::new("toolCancel");
    let o = c.run(None);
    assert_eq!(o.ending, Ending::Cancelled);
    assert_eq!(o.record.tool_end, ToolEnd::Reported);
    assert!(o.read.answer.is_err());
    // The server ignores the interrupt and is killed.
    let mut c = Case::new("toolIgnored");
    let start = Instant::now();
    let o = c.run(None);
    assert!(start.elapsed() < Duration::from_millis(150 + 200 + 1000));
    assert_eq!(o.ending, Ending::Cancelled);
    assert!(matches!(o.record.tool_end, ToolEnd::Uncertain(ref r) if r.contains("tool call c")));
    // A successful read, an answer and a completed turn after the interrupt count for nothing.
    let mut c = Case::new("toolCancel");
    let tool = c.data["tool"].clone();
    let answer = c.data["answer"].to_string();
    c.data["after_interrupt"] = json!([
        {"method":"item/completed","params":{"threadId":"t","turnId":"one","item":tool}},
        {"method":"item/completed","params":{"threadId":"t","turnId":"one","item":{"id":"a","type":"agentMessage","text":answer}}},
        {"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":"completed"}}}
    ]);
    let o = c.run(None);
    assert_eq!(o.ending, Ending::Cancelled);
    assert!(matches!(o.read.answer, Err(Failed::Unknown(_))));
    assert!(o.record.input_failure.is_none());
    assert!(o.record.late >= 3);
    assert!(matches!(o.record.tool_end, ToolEnd::Uncertain(_)));
}

#[test]
fn tool_started_after_interrupt() {
    // The start crosses the interrupt, and no end follows: the call may run when the child is killed.
    let mut c = Case::new("toolCancel");
    let started = c.data["script"][0].clone();
    c.data["script"] = json!([]);
    let completed = json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":"interrupted"}}});
    c.data["after_interrupt"] = json!([started, completed]);
    let o = c.run(None);
    assert_eq!(o.ending, Ending::Cancelled);
    assert!(matches!(o.record.tool_end, ToolEnd::Uncertain(ref r) if r.contains("tool call c")));
    assert!(o.read.answer.is_err());
    // A late start and end, then the interrupted turn, is only the server's word, and a late answer counts for nothing.
    let mut c = Case::new("toolCancel");
    let mut after = c.data["after_interrupt"].as_array().unwrap().clone();
    let answer = c.data["answer"].to_string();
    after.insert(0, started);
    after.insert(
        2,
        json!({"method":"item/completed","params":{"threadId":"t","turnId":"one","item":{"id":"a","type":"agentMessage","text":answer}}}),
    );
    c.data["script"] = json!([]);
    c.data["after_interrupt"] = json!(after);
    let o = c.run(None);
    assert_eq!(o.ending, Ending::Cancelled);
    assert_eq!(o.record.tool_end, ToolEnd::Reported);
    assert!(matches!(o.read.answer, Err(Failed::Unknown(_))));
    assert_eq!(o.record.late, 4);
}

#[test]
fn uncertain_names_the_open_call() {
    // Calls c and d run at the cancel. The end of c is reported, that of d is not.
    let mut c = Case::new("toolCancel");
    let first = c.data["script"][0].clone();
    let mut second = first.clone();
    second["params"]["item"]["id"] = json!("d");
    c.data["script"] = json!([first, second]);
    let o = c.run(None);
    assert_eq!(o.ending, Ending::Cancelled);
    assert!(
        matches!(o.record.tool_end, ToolEnd::Uncertain(ref r) if r.contains("tool call d")),
        "{:?}",
        o.record.tool_end
    );
}

#[test]
fn stale_messages() {
    let mut c = Case::new("stale");
    c.data["script"] = json!([
 {"method":"item/completed","params":{"threadId":"t","turnId":"old","item":c.data["tool"]}},
 {"method":"item/completed","params":{"threadId":"other","turnId":"one","item":c.data["tool"]}},
 {"method":"turn/completed","params":{"threadId":"t","turn":{"id":"old","status":"failed"}}}]);
    c.data["tool"] = Value::Null;
    c.data["answer"]["summary"] = json!("I read the input");
    let o = c.run(None);
    assert_eq!(o.record.stale, 6);
    assert!(matches!(o.read.answer, Err(Failed::Incomplete(_))));
}

#[test]
fn denies_repeated_requests() {
    let mut c = Case::new("ok");
    let methods = [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
        "execCommandApproval",
        "applyPatchApproval",
        "account/chatgptAuthTokens/refresh",
        "item/tool/call",
        "item/permissions/requestApproval",
        "unknown",
    ];
    for (id, method) in methods.iter().enumerate() {
        for _ in 0..2 {
            c.data["script"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id,"method":method,"params":{}}))
        }
    }
    let o = c.run(None);
    o.read.answer.unwrap();
    assert_eq!(o.record.denials.len(), 16);
    for (i, (id, method)) in o.record.denials.iter().enumerate() {
        assert_eq!((id, method.as_str()), (&json!(i / 2), methods[i / 2]));
    }
    let log = c.log();
    for (i, v) in log[7..].iter().enumerate() {
        assert_eq!(v["id"], i / 2);
        match i / 2 {
            0 | 1 => assert_eq!(v["result"]["decision"], "decline"),
            2 | 3 => assert_eq!(v["result"]["decision"], "denied"),
            _ => {
                assert!(v.get("result").is_none());
                assert_eq!(v["error"]["code"], -32601)
            }
        }
    }
}

#[test]
fn objections_are_for_the_engine() {
    let mut c = Case::new("ok");
    c.app.stage = Stage::CheckPlan;
    let objections = json!([{"kind":"WrongFact","summary":"same concern"}]);
    c.data["answer"] =
        json!({"objections":objections,"flags":[],"notes":c.data["answer"]["notes"]});
    for _ in 0..2 {
        let o = c.run(None);
        assert_eq!(o.record.turns, 1);
        assert_eq!(
            serde_json::to_value(o.read.answer.unwrap().result.unwrap()).unwrap(),
            json!({"CheckPlan":objections})
        );
    }
}

#[test]
fn accounting() {
    let mut c = Case::new("ok");
    c.data["usage"] = json!({"inputTokens":3});
    c.data["script"] = json!([{"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"one","tokenUsage":{"total":{"inputTokens":1}}}}]);
    assert_eq!(
        c.run(None).read.usage,
        Usage {
            input: Some(3),
            ..Usage::default()
        }
    );
    c.data["script"] = json!([{"method":"item/started","params":{"threadId":"t","turnId":"one","item":{"type":"collabAgentToolCall"}}}]);
    assert_eq!(c.run(None).read.usage, Usage::default());
    for fault in ["limit", "noReset", "credit", "exhausted"] {
        let o = Case::new(fault).run(None);
        assert_eq!(
            o.record.interrupted,
            matches!(fault, "credit" | "exhausted")
        );
        assert_eq!(
            o.read.answer.unwrap_err(),
            Failed::UsageLimited {
                resets_at: matches!(fault, "limit" | "exhausted").then(|| "123".into())
            }
        )
    }
}

#[test]
fn bounded_failures() {
    for fault in [
        "timeout",
        "noStart",
        "cancel",
        "ignored",
        "late",
        "malformed",
        "oversized",
        "crash",
    ] {
        let mut c = Case::new(fault);
        let o = c.run(None);
        let ending = match fault {
            "timeout" | "noStart" | "ignored" => Ending::TimedOut,
            "cancel" | "late" => Ending::Cancelled,
            _ => Ending::Exited,
        };
        assert_eq!(o.ending, ending);
        assert!(matches!(o.read.answer, Err(Failed::Unknown(_))));
        assert_eq!(
            o.record.interrupted,
            ending != Ending::Exited && fault != "noStart"
        );
        if matches!(fault, "timeout" | "cancel" | "late") {
            assert_eq!(c.log().last().unwrap()["method"], "turn/interrupt")
        }
    }
}

#[test]
fn explicit_restart() {
    let mut c = Case::new("crash");
    let copy = c.dir.join("copy");
    assert!(
        Command::new("/bin/cp")
            .env_clear()
            .arg(&c.app.server.0)
            .arg(&copy)
            .status()
            .unwrap()
            .success()
    );
    c.app.server.0 = copy.clone();
    let first = c.run(None);
    assert!(first.read.answer.is_err());
    let session = first.read.session.as_deref();
    assert_eq!(session, Some("t"));
    c.data["turn"] = json!("two");
    c.data["fault"] = json!("ok");
    c.data["script"] = json!([{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":"failed"}}}]);
    let o = c.run(session);
    o.read.answer.unwrap();
    assert_eq!(o.record.stale, 1);
    let log = c.log();
    assert_eq!(log[12]["method"], "thread/resume");
    assert!(log[8]["id"].as_u64() > log[6]["id"].as_u64());
    assert_eq!(c.app.proofs.allowance, Some(48));
    c.data["fault"] = json!("lost");
    assert!(matches!(
        c.run(session).read.answer,
        Err(Failed::Incomplete(_))
    ));
    fs::write(copy, "changed").unwrap();
    let o = c.run(session);
    assert_eq!(o.record.starts, 0);
    blocked(o)
}

#[test]
fn malformed_envelopes_cannot_supply_an_answer() {
    for raw in [
        json!({}),
        json!({"method":"item/completed","params":{"threadId":"t","turnId":"one","item":{"type":"agentMessage","phase":"unexpected","text":"{}"}}}),
        json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":false}}}),
    ] {
        let mut c = Case::new("ok");
        c.data["script"] = json!([raw]);
        let o = c.run(None);
        assert!(matches!(o.read.answer, Err(Failed::Unknown(_))), "{raw}");
        assert_eq!(o.ending, Ending::Exited);
    }
}
