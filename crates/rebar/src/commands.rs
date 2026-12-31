//! one function per command. each returns the exit code of the run.

use crate::auth;
use crate::cli::{Scope, Target};
use crate::error::Error;
use crate::ui::{self, Stylize};
use rebar_core::cloud::introspect::{self, Needs};
use rebar_core::cloud::{Client, assets};
use rebar_core::config::{Config, Creator};
use rebar_core::plan::{Action, Step};
use rebar_core::scan::classify;
use rebar_core::sync::{self, Event, Options, Plan, Project};
use std::path::Path;
use std::time::Duration;

fn load(scope: &Scope) -> Result<Project, Error> {
    Ok(Project::load(&scope.project, &scope.env)?)
}

/// what the plan needs the key to allow.
fn needs(project: &Project, plan: &Plan) -> Result<Needs, Error> {
    let config = &project.config;
    let assets = plan.assets.iter().any(|step| match step.action {
        Action::Create | Action::Replace { .. } | Action::Update { .. } => true,
        Action::Remove { .. } => config.assets.archives(&step.kind),
        _ => false,
    });
    Ok(Needs {
        creator: config.experience(&project.env).creator,
        assets,
        universe: config.universe(&project.env)?,
        passes: !plan.passes.is_empty(),
        products: !plan.products.is_empty(),
    })
}

fn wants_network(needs: &Needs) -> bool {
    needs.assets || needs.passes || needs.products
}

/** a client for `project`, after the preflight: the key is found, and
Roblox says it may do what `needs` asks. each problem is one line of the
error. */
fn connect(project: &Project, needs: &Needs) -> Result<Client, Error> {
    let (key, _) = auth::resolve(&project.dir, &project.env)
        .ok_or_else(|| Error::Message(auth::missing(&project.env)))?;
    let client = Client::new(key.clone());
    let spinner = ui::spinner("Checking the API key");
    let introspection = introspect::introspect(&client, &key);
    spinner.finish_and_clear();
    let problems = introspection?.problems(needs);
    if !problems.is_empty() {
        return Err(Error::Message(format!(
            "The API key cannot do this sync:\n  - {}",
            problems.join("\n  - ")
        )));
    }
    Ok(client)
}

/// the plan, with the drift of passes and products when a client is at hand.
fn online_plan(project: &Project, client: Option<&Client>) -> Result<Plan, Error> {
    let mut plan = sync::plan(project)?;
    if let (Some(client), Some(universe)) = (client, project.config.universe(&project.env)?)
        && (!plan.passes.is_empty() || !plan.products.is_empty())
    {
        let spinner = ui::spinner("Comparing passes and products with Roblox");
        let drift = sync::drift(&mut plan, client, universe);
        spinner.finish_and_clear();
        drift?;
    }
    Ok(plan)
}

fn line(kind: &str, step: &Step, plan: &Plan, archive: bool) -> Option<String> {
    let key = ui::printable(&step.key);
    let what = if kind == "asset" {
        step.kind.as_str()
    } else {
        kind
    };
    Some(match &step.action {
        Action::Keep { .. } => return None,
        Action::Create => format!("{} {what} {key}", "+ create ".with(ui::accent())),
        Action::Update { id } => {
            let why = if plan.drifted.contains(&format!("{kind}.{}", step.key)) {
                "changed on Roblox, set back".to_string()
            } else if kind == "asset" {
                format!("new version of {id}")
            } else {
                format!("PATCH {id}")
            };
            format!(
                "{} {what} {key} {}",
                "~ update ".yellow(),
                format!("({why})").dark_grey()
            )
        }
        Action::Replace { id } => format!(
            "{} {what} {key} {}",
            "± replace".yellow(),
            format!("(a {what} takes no new version: new asset, {id} stays on Roblox)").dark_grey()
        ),
        Action::Rename { from, id } => format!(
            "{} {what} {} → {key} {}",
            "→ rename ".with(ui::accent()),
            ui::printable(from),
            format!("({id})").dark_grey()
        ),
        Action::Reuse { of, id } => {
            let detail = if *id == 0 {
                format!("(same bytes as {of})")
            } else {
                format!("(uses {id}, same bytes as {of})")
            };
            format!(
                "{} {what} {key} {}",
                "= share  ".with(ui::accent()),
                detail.dark_grey()
            )
        }
        Action::Remove { id } if kind != "asset" => format!(
            "{} {kind} {key} {}",
            "- off sale".red(),
            format!("({id}; Roblox has no delete for {kind}s, buyers keep it)").dark_grey()
        ),
        Action::Remove { id } if archive => format!(
            "{} {what} {key} {}",
            "- archive".red(),
            format!("({id}; it stops loading in experiences until restored)").dark_grey()
        ),
        Action::Remove { id } => format!(
            "{} {what} {key} {}",
            "- untrack".red(),
            format!("({id} stays on Roblox)").dark_grey()
        ),
    })
}

fn print_plan(project: &Project, plan: &Plan) {
    let mut kept = 0;
    for (kind, step) in plan.steps() {
        let archive = project.config.assets.archives(&step.kind);
        match line(kind, step, plan, archive) {
            Some(line) => println!("  {line}"),
            None => kept += 1,
        }
    }
    let changes = plan.changes();
    if changes == 0 {
        ui::print_success(&format!(
            "Nothing to change in {} ({kept} up to date)",
            project.env
        ));
    } else {
        println!(
            "\n{changes} change{} in {}, {kept} up to date",
            ui::plural(changes),
            project.env
        );
    }
}

fn removals(plan: &Plan) -> usize {
    plan.steps()
        .filter(|(_, step)| matches!(step.action, Action::Remove { .. }))
        .count()
}

pub fn plan(scope: &Scope, offline: bool) -> Result<i32, Error> {
    let project = load(scope)?;
    let plan = sync::plan(&project)?;
    let needs = needs(&project, &plan)?;
    let client = if offline || !wants_network(&needs) {
        None
    } else if auth::resolve(&project.dir, &project.env).is_none() {
        eprintln!(
            "{}",
            format!(
                "No API key, so no key check and no drift check: {}",
                auth::missing(&project.env)
            )
            .dark_grey()
        );
        None
    } else {
        Some(connect(&project, &needs)?)
    };
    let plan = if client.is_some() {
        online_plan(&project, client.as_ref())?
    } else {
        plan
    };
    print_plan(&project, &plan);
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
pub fn sync(
    scope: &Scope,
    target: Target,
    expected_price: Option<u64>,
    yes: bool,
    workers: usize,
) -> Result<i32, Error> {
    let project = load(scope)?;
    match target {
        Target::Cloud => sync_cloud(&project, expected_price, yes, workers),
        Target::Studio => {
            let plan = sync::plan(&project)?;
            let studio = roblox_install::RobloxStudio::locate().map_err(|error| {
                Error::Message(format!(
                    "could not find Roblox Studio ({error}); set ROBLOX_STUDIO_PATH"
                ))
            })?;
            let values = sync::studio(&project, &plan, studio.content_path())?;
            write_code(&project, &plan, &values)?;
            // models and animations stay on Roblox, so only Uri values were copied
            let copied = values
                .values()
                .filter(|value| matches!(value, rebar_core::codegen::Value::Uri(_)))
                .count();
            ui::print_success(&format!(
                "Copied {copied} file{} into Studio",
                ui::plural(copied)
            ));
            Ok(0)
        }
        Target::Debug => {
            let plan = sync::plan(&project)?;
            let folder = sync::debug(&project, &plan)?;
            write_code(&project, &plan, &sync::cloud_values(&project, &plan)?)?;
            ui::print_success(&format!(
                "Wrote {} file{} to {}",
                plan.files.len(),
                ui::plural(plan.files.len()),
                folder.display()
            ));
            Ok(0)
        }
    }
}

fn sync_cloud(
    project: &Project,
    expected_price: Option<u64>,
    yes: bool,
    workers: usize,
) -> Result<i32, Error> {
    let plan = sync::plan(project)?;
    let needs = needs(project, &plan)?;
    let client = if wants_network(&needs) {
        Some(connect(project, &needs)?)
    } else {
        None
    };
    let plan = online_plan(project, client.as_ref())?;
    print_plan(project, &plan);

    let removing = removals(&plan);
    if removing > 0 && !yes {
        let question = format!(
            "The plan removes {removing} item{}. Go on?",
            ui::plural(removing)
        );
        if !ui::can_prompt() {
            return Err(Error::Message(format!(
                "{question} No terminal can answer; pass --yes"
            )));
        }
        let go = inquire::Confirm::new(&question)
            .with_default(false)
            .with_render_config(ui::render_config())
            .prompt()?;
        if !go {
            return Ok(1);
        }
    }

    let mut failed = 0;
    if plan.changes() > 0 {
        // renames and untracked files change only rebar.lock, so no key was asked for and no call goes out
        let client = client.unwrap_or_else(|| Client::new(String::new()));
        let bar = indicatif::ProgressBar::new(plan.changes() as u64);
        bar.set_style(
            indicatif::ProgressStyle::with_template("{spinner} {pos}/{len} {wide_msg}")
                .expect("the template is valid"),
        );
        bar.enable_steady_tick(Duration::from_millis(80));
        let on_event = |event: Event| {
            match event {
                Event::Done {
                    kind,
                    key,
                    action,
                    id,
                    note,
                } => {
                    let verb = match action {
                        Action::Create | Action::Replace { .. } => "created",
                        Action::Update { .. } => "updated",
                        Action::Rename { .. } => "renamed",
                        Action::Reuse { .. } => "shared",
                        Action::Remove { .. } if kind == "asset" => {
                            let archived = plan.assets.iter().any(|step| {
                                step.key == key && project.config.assets.archives(&step.kind)
                            });
                            if archived { "archived" } else { "untracked" }
                        }
                        Action::Remove { .. } => "took off sale",
                        Action::Keep { .. } => "kept",
                    };
                    let note = note
                        .map(|note| format!(" ({note})").yellow().to_string())
                        .unwrap_or_default();
                    bar.println(ui::success_line(&format!(
                        "{verb} {kind} {} {}{note}",
                        ui::printable(&key),
                        id.to_string().dark_grey()
                    )));
                }
                Event::Failed { kind, key, error } => {
                    bar.println(format!(
                        "{}",
                        format!(
                            "✗ {kind} {}: {}",
                            ui::printable(&key),
                            ui::printable(&error)
                        )
                        .red()
                    ));
                }
            }
            bar.inc(1);
        };
        let options = Options {
            expected_price,
            workers,
        };
        let summary = sync::apply(project, &plan, &client, &options, &on_event)?;
        bar.finish_and_clear();
        failed = summary.failed;
    }

    let plan = sync::plan(project)?;
    write_code(project, &plan, &sync::cloud_values(project, &plan)?)?;
    if failed > 0 {
        ui::print_error(&format!(
            "{failed} step{} failed; run `rebar sync` again to retry",
            ui::plural(failed)
        ));
        return Ok(1);
    }
    Ok(0)
}

fn write_code(project: &Project, plan: &Plan, values: &sync::Values) -> Result<(), Error> {
    let (luau, dts) = sync::generate(project, plan, values)?;
    for path in sync::write_outputs(project, &luau, dts.as_deref())? {
        let shown = path.strip_prefix(&project.dir).unwrap_or(&path);
        ui::print_success(&format!("Wrote {}", shown.display()));
    }
    Ok(())
}

pub fn check(scope: &Scope) -> Result<i32, Error> {
    let project = load(scope)?;
    let plan = sync::plan(&project)?;
    let (luau, dts) = sync::generate(&project, &plan, &sync::cloud_values(&project, &plan)?)?;
    let stale = sync::stale_outputs(&project, &luau, dts.as_deref());
    if plan.changes() == 0 && stale.is_empty() {
        ui::print_success(&format!(
            "rebar.lock and the generated code are up to date for {}",
            project.env
        ));
        return Ok(0);
    }
    if plan.changes() > 0 {
        print_plan(&project, &plan);
    }
    for path in &stale {
        let shown = path.strip_prefix(&project.dir).unwrap_or(path);
        ui::print_error(&format!("{} is out of date", shown.display()));
    }
    ui::print_error("Run `rebar sync` and commit the result");
    Ok(1)
}

pub fn import(scope: &Scope) -> Result<i32, Error> {
    let project = load(scope)?;
    let universe = project
        .config
        .experience(&project.env)
        .universe
        .ok_or_else(|| {
            Error::Message(format!(
                "set `universe` under [experience] or [env.{}] to import from it",
                project.env
            ))
        })?;
    let needs = Needs {
        universe: Some(universe),
        passes: true,
        products: true,
        ..Needs::default()
    };
    let client = connect(&project, &needs)?;
    let added = sync::import(&project, &client, universe)?;
    if added.is_empty() {
        ui::print_success("rebar.toml already has every pass and product of the experience");
    }
    for key in &added {
        ui::print_success(&format!("Added [{key}]"));
    }
    Ok(0)
}

pub fn watch(scope: &Scope, target: Target) -> Result<i32, Error> {
    use notify::{RecursiveMode, Watcher};
    let run = || match sync(scope, target, None, false, 8) {
        Ok(_) => {}
        Err(error) => ui::print_error(&error.to_string()),
    };
    run();

    let (sender, receiver) = std::sync::mpsc::channel();
    let mut watcher =
        notify::recommended_watcher(sender).map_err(|error| Error::Message(error.to_string()))?;
    watcher
        .watch(&scope.project, RecursiveMode::Recursive)
        .map_err(|error| Error::Message(error.to_string()))?;
    println!("{}", "Watching for changes, Ctrl+C to stop".dark_grey());

    let root = scope
        .project
        .canonicalize()
        .unwrap_or_else(|_| scope.project.clone());
    loop {
        let Ok(first) = receiver.recv() else {
            return Ok(0);
        };
        let mut events = vec![first];
        // a save often fires several events, so wait for them to settle
        while let Ok(event) = receiver.recv_timeout(Duration::from_millis(300)) {
            events.push(event);
        }
        let config = Config::load(&scope.project).unwrap_or_default();
        let roots: Vec<String> = config
            .assets
            .paths
            .iter()
            .map(|path| {
                path.split(['*', '?', '[', '{'])
                    .next()
                    .unwrap_or(path)
                    .trim_end_matches('/')
                    .to_string()
            })
            .collect();
        let relevant = events
            .iter()
            .flatten()
            .flat_map(|event| &event.paths)
            .any(|path| {
                let relative = path
                    .strip_prefix(&root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/");
                relative == rebar_core::config::FILE
                    || roots.iter().any(|root| relative.starts_with(root.as_str()))
                    || config
                        .passes
                        .values()
                        .filter_map(|pass| pass.icon.as_deref())
                        .any(|icon| icon == relative)
                    || config
                        .products
                        .values()
                        .filter_map(|product| product.icon.as_deref())
                        .any(|icon| icon == relative)
            });
        if relevant {
            run();
        }
    }
}

pub fn login(env: Option<&str>) -> Result<i32, Error> {
    let key = if ui::can_prompt() {
        inquire::Password::new("Open Cloud API key:")
            .without_confirmation()
            .with_display_mode(inquire::PasswordDisplayMode::Masked)
            .with_render_config(ui::render_config())
            .prompt()?
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line
    };
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err(Error::Message("no key given".to_string()));
    }
    let client = Client::new(key.clone());
    let introspection = introspect::introspect(&client, &key)?;
    let account = auth::store(env, &key).map_err(Error::Message)?;
    let scopes: Vec<String> = introspection
        .scopes
        .iter()
        .flat_map(|scope| {
            scope
                .operations
                .iter()
                .map(move |op| format!("{}:{op}", scope.name))
        })
        .collect();
    ui::print_success(&format!(
        "Stored '{}' in the OS keychain as {account}",
        ui::printable(&introspection.name)
    ));
    println!("  scopes: {}", scopes.join(", "));
    if let Some(expires) = &introspection.expiration_time_utc {
        println!("  expires: {expires}");
    }
    Ok(0)
}

pub fn logout(env: Option<&str>) -> Result<i32, Error> {
    if auth::forget(env).map_err(Error::Message)? {
        ui::print_success("Removed the key from the OS keychain");
    } else {
        ui::print_success("The OS keychain holds no key for rebar there");
    }
    Ok(0)
}

pub fn doctor(scope: &Scope) -> Result<i32, Error> {
    let mut bad = 0;
    let mut report = |ok: bool, message: String| {
        if ok {
            ui::print_success(&message);
        } else {
            bad += 1;
            ui::print_error(&message);
        }
    };

    let project = match load(scope) {
        Ok(project) => {
            report(true, "rebar.toml reads".to_string());
            project
        }
        Err(error) => {
            report(false, error.to_string());
            return Ok(1);
        }
    };
    let config = &project.config;
    match config.creator(&project.env) {
        Ok(Creator::User(id)) => report(true, format!("uploads as user {id}")),
        Ok(Creator::Group(id)) => report(true, format!("uploads as group {id}")),
        Err(error) => report(false, error.to_string()),
    }
    if let Err(error) = config.universe(&project.env) {
        report(false, error.to_string());
    }

    let plan = match sync::plan(&project) {
        Ok(plan) => {
            report(
                true,
                format!(
                    "{} asset file{} found",
                    plan.files.len(),
                    ui::plural(plan.files.len())
                ),
            );
            Some(plan)
        }
        Err(error) => {
            report(false, error.to_string());
            None
        }
    };
    if let Some(plan) = &plan {
        match sync::cloud_values(&project, plan)
            .and_then(|values| sync::generate(&project, plan, &values))
        {
            Ok(_) => report(true, "the generated code has no key collisions".to_string()),
            Err(error) => report(false, error.to_string()),
        }
    }

    match auth::resolve(&project.dir, &project.env) {
        None => report(false, auth::missing(&project.env)),
        Some((key, source)) => {
            report(true, format!("API key from {source}"));
            let needs = Needs {
                creator: config.experience(&project.env).creator,
                assets: true,
                universe: config.experience(&project.env).universe,
                passes: !config.passes.is_empty(),
                products: !config.products.is_empty(),
            };
            match introspect::introspect(&Client::new(key.clone()), &key) {
                Ok(introspection) => {
                    let problems = introspection.problems(&needs);
                    if problems.is_empty() {
                        report(
                            true,
                            format!(
                                "the key '{}' allows everything rebar.toml needs",
                                ui::printable(&introspection.name)
                            ),
                        );
                    }
                    for problem in problems {
                        report(false, problem);
                    }
                }
                Err(error) => report(false, error.to_string()),
            }
        }
    }

    if project.dir.join(".env").exists() {
        let ignored = std::fs::read_to_string(project.dir.join(".gitignore")).is_ok_and(|text| {
            text.lines()
                .any(|line| matches!(line.trim(), ".env" | "/.env" | ".env*"))
        });
        report(
            ignored,
            if ignored {
                ".env is in .gitignore".to_string()
            } else {
                ".env is not in .gitignore; add it, or the key goes into git".to_string()
            },
        );
    }

    match roblox_install::RobloxStudio::locate() {
        Ok(studio) => println!(
            "  {}",
            format!("Roblox Studio content: {}", studio.content_path().display()).dark_grey()
        ),
        Err(_) => println!(
            "  {}",
            "Roblox Studio not found; `--target studio` needs ROBLOX_STUDIO_PATH".dark_grey()
        ),
    }
    Ok(if bad > 0 { 1 } else { 0 })
}

#[allow(clippy::too_many_arguments)]
pub fn upload(
    file: &Path,
    scope: &Scope,
    user: Option<u64>,
    group: Option<u64>,
    no_bleed: bool,
    link: bool,
    expected_price: Option<u64>,
) -> Result<i32, Error> {
    let creator = match (user, group) {
        (Some(id), _) => Creator::User(id),
        (_, Some(id)) => Creator::Group(id),
        _ => Config::load(&scope.project)?.creator(&scope.env)?,
    };
    let extension = file
        .extension()
        .map_or(String::new(), |e| e.to_string_lossy().into_owned());
    let (mut kind, mime) = classify(&extension)
        .ok_or_else(|| Error::Message(format!("rebar does not upload .{extension} files")))?;
    let bytes = std::fs::read(file)?;
    if mime == "model/x-rbxm" && rebar_core::process::is_animation(&bytes) {
        kind = rebar_core::scan::Kind::Animation;
    }
    let (bytes, mime) = rebar_core::process::prepare(bytes, &extension, mime, !no_bleed)
        .map_err(|error| Error::Message(format!("{}: {error}", file.display())))?;

    let needs = Needs {
        creator: Some(creator),
        assets: true,
        ..Needs::default()
    };
    let project = Project {
        dir: scope.project.clone(),
        config: Config::default(),
        env: scope.env.clone(),
    };
    let client = connect(&project, &needs)?;
    let name = file.file_name().map_or("file".to_string(), |name| {
        name.to_string_lossy().into_owned()
    });
    let upload = assets::Upload {
        kind,
        name: &name,
        description: "Uploaded by rebar",
        mime,
        bytes: &bytes,
    };
    let spinner = ui::spinner(&format!("Uploading {name}"));
    let done = assets::create(&client, &upload, creator, expected_price);
    spinner.finish_and_clear();
    let done = done?;
    if link {
        println!("https://create.roblox.com/store/asset/{}", done.id);
    } else {
        println!("{}", done.id);
    }
    Ok(0)
}

pub fn migrate(scope: &Scope, lockfile: &Path) -> Result<i32, Error> {
    let project = load(scope)?;
    let path = project.dir.join(lockfile);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| Error::Message(format!("{}: {error}", path.display())))?;
    let plan = sync::plan(&project)?;
    let adopted = sync::adopt_asphalt(&project, &plan, &text)?;
    ui::print_success(&format!(
        "Adopted {adopted} asset ID{} from {} into rebar.lock ({})",
        ui::plural(adopted),
        lockfile.display(),
        project.env
    ));
    let left = plan.files.len() - adopted.min(plan.files.len());
    if left > 0 {
        println!(
            "  {}",
            format!(
                "{left} file{} had no entry there and upload on the next sync",
                ui::plural(left)
            )
            .dark_grey()
        );
    }
    Ok(0)
}

pub fn init(dir: &Path) -> Result<i32, Error> {
    let config_path = dir.join(rebar_core::config::FILE);
    if config_path.exists() {
        return Err(Error::Message(format!(
            "{} already exists",
            config_path.display()
        )));
    }
    let creator = if ui::can_prompt() {
        let kind = inquire::Select::new("Who owns the uploads?", vec!["a group", "my account"])
            .with_render_config(ui::render_config())
            .prompt()?;
        let id = inquire::CustomType::<u64>::new(if kind == "a group" {
            "Group ID:"
        } else {
            "User ID:"
        })
        .with_render_config(ui::render_config())
        .prompt()?;
        if kind == "a group" {
            format!("{{ group = {id} }}")
        } else {
            format!("{{ user = {id} }}")
        }
    } else {
        "{ user = 0 } # your user ID, or { group = <id> }".to_string()
    };
    let typescript = dir.join("package.json").exists();
    let text = format!(
        "[experience]\ncreator = {creator}\n# universe = 0 # needed for passes and products\n\n\
         # [env.prod]\n# universe = 0\n\n\
         [codegen]\noutput = \"src/shared/assets\"\n{}\n\
         # [passes.vip]\n# name = \"VIP\"\n# price = 499\n# icon = \"assets/icons/vip.png\"\n\n\
         # [products.coins_100]\n# name = \"100 Coins\"\n# price = 49\n",
        if typescript {
            "typescript = true\n"
        } else {
            ""
        }
    );
    std::fs::create_dir_all(dir.join("assets"))?;
    std::fs::write(&config_path, text)?;
    ui::print_success("Wrote rebar.toml and made assets/");

    let gitignore = dir.join(".gitignore");
    let current = std::fs::read_to_string(&gitignore).unwrap_or_default();
    if !current
        .lines()
        .any(|line| matches!(line.trim(), ".env" | "/.env"))
    {
        let separator = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        std::fs::write(&gitignore, format!("{current}{separator}.env\n"))?;
        ui::print_success("Added .env to .gitignore");
    }
    println!("  {}", "Next: `rebar login`, then `rebar plan`".dark_grey());
    Ok(0)
}
