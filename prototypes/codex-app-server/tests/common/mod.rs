#[path = "../../src/adapter.rs"]
pub mod adapter;
use adapter::{Binary, Fixture, Outcome, Proofs};
use processfile::model::Stage;
use serde_json::{Value, json};

use std::{fs, path::PathBuf, time::Duration};

pub struct Case {
    _temp: tempfile::TempDir,
    pub dir: PathBuf,
    pub app: Fixture,
    pub data: Value,
}
impl Case {
    pub fn new(fault: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let input = dir.join("input");
        fs::write(&input, "ok").unwrap();
        let server = PathBuf::from(env!("CARGO_BIN_EXE_fake-codex"))
            .canonicalize()
            .unwrap();
        std::os::unix::fs::symlink(&server, dir.join("codex")).unwrap();
        fs::create_dir(dir.join("config")).unwrap();
        let env = [
            ("HOME", dir.clone()),
            ("CODEX_HOME", dir.join("config")),
            ("SCENARIO", dir.join("scenario")),
            ("PATH", dir.clone()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_str().unwrap().to_owned()))
        .collect();
        let read = format!("cat {}", input.display());
        let mut app = Fixture {
            server: Binary(server, *adapter::FAKE_DIGEST),
            helpers: vec![],
            env,
            proofs: Proofs {
                contained: Some(()),
                no_charges: Some(()),
                allowance: Some(50),
            },
            input,
            prompt: format!("Read with {read}"),
            model: "fixture".into(),
            stage: Stage::Implement,
            timeout: Duration::from_secs(2),
            cancel_after: None,
        };
        let mut data = json!({"fault":fault,"script":[],"turn":"one","login":"chatgpt",
            "limits":{"primary":{"usedPercent":5,"resetsAt":123},"secondary":{"usedPercent":0},"credits":{"hasCredits":false,"unlimited":false,"balance":null}},
            "tool":{"type":"commandExecution","id":"c","command":read,"aggregatedOutput":"ok","status":"completed","exitCode":0},
            "answer":{"summary":"done","files":[],"flags":["Security"],"notes":{"feedback":[],"research":[],"judgments":[{"question":"which","category":"fixture","deterministic_check":null}]}},
            "usage":{"inputTokens":12,"cachedInputTokens":2,"outputTokens":4}});
        match fault {
            "wrong" => data["answer"]["summary"] = json!(1),
            "flags" => data["answer"]["flags"] = json!(["bad"]),
            "missing" => data["answer"] = Value::Null,
            "logout" => data["login"] = Value::Null,
            "key" => data["login"] = json!("apiKey"),
            "unrelated" => data["tool"]["command"] = json!("printf ok"),
            "unread" => data["tool"] = Value::Null,
            "cancel" | "late" => app.cancel_after = Some(Duration::from_millis(150)),
            "timeout" | "limitHang" | "preHang" | "noStart" | "ignored" => {
                app.timeout = Duration::from_millis(300)
            }
            _ => (),
        }
        Self {
            _temp: temp,
            dir,
            app,
            data,
        }
    }
    pub fn save(&self) {
        fs::write(self.dir.join("scenario"), self.data.to_string()).unwrap()
    }
    pub fn run(&mut self, session: Option<&str>) -> Outcome {
        self.save();
        self.app.run(session)
    }
    pub fn log(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.join("log"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}
