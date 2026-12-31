//! a sync against a fake Open Cloud: which calls go out, and what the lockfile keeps.

use rebar_core::cloud::Client;
use rebar_core::lock::Lock;
use rebar_core::plan::Action;
use rebar_core::sync::{self, Options, Project};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// the method, path and body of each request the fake server took.
type Log = Arc<Mutex<Vec<(String, String, String)>>>;

/** a fake Open Cloud on a free port. `drifted_name` is the name the pass
list reports for pass 555. with `refuse_patch`, an asset PATCH gets a 400. */
fn server(drifted_name: Arc<Mutex<String>>, refuse_patch: bool) -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Arc::default();
    let seen = log.clone();
    std::thread::spawn(move || {
        let mut next_asset = 1000;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8_lossy(&body).to_string();
            let mut parts = request_line.split_whitespace();
            let (method, path) = (
                parts.next().unwrap().to_string(),
                parts.next().unwrap().to_string(),
            );
            seen.lock()
                .unwrap()
                .push((method.clone(), path.clone(), body));

            if refuse_patch && method == "PATCH" && path.starts_with("/assets/v1/assets/") {
                let body = r#"{"message":"content update is not supported for this asset"}"#;
                let response = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                continue;
            }
            let reply = match (method.as_str(), path.as_str()) {
                ("POST", "/assets/v1/assets") => {
                    next_asset += 1;
                    format!(r#"{{"path":"operations/op{next_asset}","done":false}}"#)
                }
                ("GET", p) if p.starts_with("/assets/v1/operations/op") => {
                    let id = &p["/assets/v1/operations/op".len()..];
                    format!(
                        r#"{{"done":true,"response":{{"assetId":"{id}","moderationResult":{{"moderationState":"Approved"}}}}}}"#
                    )
                }
                ("PATCH", p) if p.starts_with("/assets/v1/assets/") => {
                    let id = &p["/assets/v1/assets/".len()..];
                    format!(r#"{{"done":true,"response":{{"assetId":"{id}","revisionId":"2"}}}}"#)
                }
                ("POST", p) if p.ends_with(":archive") => "{}".to_string(),
                ("POST", "/game-passes/v1/universes/9/game-passes") => {
                    r#"{"gamePassId":555,"name":"VIP"}"#.to_string()
                }
                ("PATCH", "/game-passes/v1/universes/9/game-passes/555") => String::new(),
                ("GET", p) if p.starts_with("/game-passes/v1/universes/9/game-passes/creator") => {
                    let name = drifted_name.lock().unwrap().clone();
                    format!(
                        r#"{{"gamePasses":[{{"gamePassId":555,"name":"{name}","description":"","isForSale":true,"priceInformation":{{"defaultPriceInRobux":499}}}}]}}"#
                    )
                }
                _ => {
                    let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    stream.write_all(response.as_bytes()).unwrap();
                    continue;
                }
            };
            let status = if reply.is_empty() {
                "204 No Content"
            } else {
                "200 OK"
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    (base, log)
}

fn calls(log: &Log) -> Vec<String> {
    let mut calls: Vec<String> = log
        .lock()
        .unwrap()
        .drain(..)
        .filter(|(method, path, _)| !(method == "GET" && path.contains("/operations/")))
        .map(|(method, path, _)| format!("{method} {path}"))
        .collect();
    calls.sort();
    calls
}

fn run(project: &Project, client: &Client) -> sync::Plan {
    let plan = sync::plan(project).unwrap();
    let options = Options {
        expected_price: None,
        workers: 2,
    };
    let summary = sync::apply(project, &plan, client, &options, &|_| {}).unwrap();
    assert_eq!(summary.failed, 0);
    plan
}

#[test]
fn creates_then_patches_replaces_archives_and_takes_off_sale() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, bytes: &[u8]| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    write("assets/tree.rbxm", b"model v1");
    write("assets/logo.png", b"not really a png");
    write("assets/theme.ogg", b"a sound");
    let config = "[experience]\ncreator = { group = 5 }\nuniverse = 9\n[assets]\nbleed = false\n";
    write(
        "rebar.toml",
        format!("{config}[passes.vip]\nname = \"VIP\"\nprice = 499\n").as_bytes(),
    );

    let drifted_name = Arc::new(Mutex::new("VIP".to_string()));
    let (base, log) = server(drifted_name.clone(), false);
    let client = Client::with_base("key".into(), base);
    let load = || Project::load(dir.path(), "dev").unwrap();

    // first sync: everything is new
    run(&load(), &client);
    assert_eq!(
        calls(&log),
        vec![
            "POST /assets/v1/assets",
            "POST /assets/v1/assets",
            "POST /assets/v1/assets",
            "POST /game-passes/v1/universes/9/game-passes",
        ]
    );
    let lock = Lock::load(dir.path()).unwrap().env("dev");
    let tree_id = lock.assets["assets/tree.rbxm"].id;
    let logo_id = lock.assets["assets/logo.png"].id;
    let theme_id = lock.assets["assets/theme.ogg"].id;
    assert_eq!(lock.passes["vip"].id, 555);

    // nothing changed: no call at all
    let plan = run(&load(), &client);
    assert_eq!(plan.changes(), 0);
    assert!(calls(&log).is_empty());

    // a changed model takes a new version at its ID; a changed image cannot, so it gets a new asset
    write("assets/tree.rbxm", b"model v2");
    write("assets/logo.png", b"a new logo");
    let plan = run(&load(), &client);
    assert_eq!(plan.assets[2].action, Action::Update { id: tree_id });
    assert_eq!(plan.assets[0].action, Action::Replace { id: logo_id });
    assert_eq!(
        calls(&log),
        vec![
            "PATCH /assets/v1/assets/".to_string() + &tree_id.to_string(),
            "POST /assets/v1/assets".into()
        ]
    );
    let lock = Lock::load(dir.path()).unwrap().env("dev");
    assert_eq!(lock.assets["assets/tree.rbxm"].id, tree_id);
    assert_ne!(lock.assets["assets/logo.png"].id, logo_id);

    // someone renamed the pass on the Creator Hub: drift sets it back with PATCH
    *drifted_name.lock().unwrap() = "Renamed".to_string();
    let mut plan = sync::plan(&load()).unwrap();
    sync::drift(&mut plan, &client, 9).unwrap();
    assert_eq!(plan.passes[0].action, Action::Update { id: 555 });
    assert!(plan.drifted.contains("pass.vip"));
    let summary = sync::apply(
        &load(),
        &plan,
        &client,
        &Options {
            expected_price: None,
            workers: 1,
        },
        &|_| {},
    )
    .unwrap();
    assert_eq!(summary.failed, 0);
    let patched = log.lock().unwrap().iter().any(|(method, path, body)| {
        method == "PATCH" && path.ends_with("/game-passes/555") && body.contains("VIP")
    });
    assert!(patched);
    calls(&log);

    /* every file leaves the project and the pass leaves the config. Roblox
    archives the sound only: an archive call for the others gets a 400. */
    for path in ["tree.rbxm", "logo.png", "theme.ogg"] {
        std::fs::remove_file(dir.path().join("assets").join(path)).unwrap();
    }
    write("rebar.toml", config.as_bytes());
    run(&load(), &client);
    let log_now: Vec<(String, String, String)> = log.lock().unwrap().clone();
    let archived: Vec<&str> = log_now
        .iter()
        .filter(|(m, p, _)| m == "POST" && p.ends_with(":archive"))
        .map(|(_, p, _)| p.as_str())
        .collect();
    assert_eq!(archived, [format!("/assets/v1/assets/{theme_id}:archive")]);
    assert!(log_now.iter().any(|(m, p, body)| m == "PATCH"
        && p.ends_with("/game-passes/555")
        && body.contains("isForSale\"\r\n\r\nfalse")));
    let lock = Lock::load(dir.path()).unwrap().env("dev");
    assert!(lock.assets.is_empty());
    assert!(lock.passes.is_empty());
}

#[test]
fn a_refused_patch_falls_back_to_a_new_asset() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/tree.rbxm"), b"model v1").unwrap();
    std::fs::write(
        dir.path().join("rebar.toml"),
        "[experience]\ncreator = { user = 7 }\n",
    )
    .unwrap();
    let (base, log) = server(Arc::default(), true);
    let client = Client::with_base("key".into(), base);
    let load = || Project::load(dir.path(), "dev").unwrap();

    run(&load(), &client);
    let first = Lock::load(dir.path()).unwrap().env("dev").assets["assets/tree.rbxm"].id;
    calls(&log);

    std::fs::write(dir.path().join("assets/tree.rbxm"), b"model v2").unwrap();
    let plan = run(&load(), &client);
    assert_eq!(plan.assets[0].action, Action::Update { id: first });
    // the PATCH carries the documented body, and the refusal leads to a create
    let patch = log
        .lock()
        .unwrap()
        .iter()
        .find(|(method, _, _)| method == "PATCH")
        .map(|(_, _, body)| body.clone())
        .unwrap();
    assert!(patch.contains(r#""assetType":"Model""#), "{patch}");
    assert!(patch.contains(r#""userId":"7""#), "{patch}");
    assert_eq!(
        calls(&log),
        vec![
            "PATCH /assets/v1/assets/".to_string() + &first.to_string(),
            "POST /assets/v1/assets".into()
        ]
    );
    let now = Lock::load(dir.path()).unwrap().env("dev").assets["assets/tree.rbxm"].id;
    assert_ne!(now, first);
}
