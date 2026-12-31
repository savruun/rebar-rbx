/*! plan and apply. [`plan`] reads the project and the lockfile and makes
no network call. [`drift`] compares the passes and products on Roblox with
the config. [`apply`] runs the plan and writes the lockfile after each step,
so a sync that stops halfway keeps what it did. */

use crate::cloud::assets::{self, Upload};
use crate::cloud::commerce::{self, Commerce, Fields, Icon};
use crate::cloud::{Client, CloudError};
use crate::codegen::{self, Tree, Value, sanitize};
use crate::config::{Config, Creator, Style};
use crate::error::Error;
use crate::lock::{Entry, EnvLock, Lock, hash};
use crate::plan::{Action, Desired, Step, diff};
use crate::process;
use crate::scan::{self, File, Kind, classify};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// a project folder, its config and the environment of this run.
pub struct Project {
    pub dir: PathBuf,
    pub config: Config,
    pub env: String,
}

impl Project {
    pub fn load(dir: &Path, env: &str) -> Result<Project, Error> {
        Ok(Project {
            dir: dir.to_path_buf(),
            config: Config::load(dir)?,
            env: env.to_string(),
        })
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        std::fs::read(self.dir.join(path)).map_err(|source| Error::io(path, source))
    }
}

/// a pass or product as the config wants it.
#[derive(Debug, Clone)]
pub struct Item {
    pub fields: Fields,
    /// path of the icon file, from the project.
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// every scanned file, by its path from the project.
    pub files: BTreeMap<String, File>,
    pub assets: Vec<Step>,
    pub passes: Vec<Step>,
    pub products: Vec<Step>,
    pub items: BTreeMap<(&'static str, String), Item>,
    /// passes and products that someone changed on Roblox, by `pass.<key>` or `product.<key>`.
    pub drifted: BTreeSet<String>,
}

impl Plan {
    pub fn steps(&self) -> impl Iterator<Item = (&'static str, &Step)> {
        self.assets
            .iter()
            .map(|step| ("asset", step))
            .chain(self.passes.iter().map(|step| ("pass", step)))
            .chain(self.products.iter().map(|step| ("product", step)))
    }

    pub fn changes(&self) -> usize {
        self.steps().filter(|(_, step)| step.changes()).count()
    }
}

/// the hash of a pass or product: its fields and the bytes of its icon.
fn item_hash(fields: &Fields, icon: Option<&str>) -> String {
    hash(
        format!(
            "{}\0{}\0{:?}\0{}\0{}",
            fields.name,
            fields.description,
            fields.price,
            fields.managed_pricing,
            icon.unwrap_or("")
        )
        .as_bytes(),
    )
}

/// the plan of a project against its lockfile. no network call.
pub fn plan(project: &Project) -> Result<Plan, Error> {
    let config = &project.config;
    let lock = Lock::load(&project.dir)?;
    let known = lock.env(&project.env);

    let files = scan::scan(&project.dir, &config.assets)?;
    let desired: Vec<Desired> = files
        .iter()
        .map(|file| Desired {
            key: file.path.clone(),
            kind: file.kind.name().to_string(),
            hash: file.hash.clone(),
            size: Some(file.size),
        })
        .collect();
    let mut asset_steps = diff(&desired, &known.assets, |kind| {
        Kind::from_name(kind).is_some_and(assets::updatable)
    });
    share_new_uploads(&mut asset_steps);

    let mut items = BTreeMap::new();
    let mut commerce_steps = |commerce: Commerce,
                              wanted: Vec<(String, Fields, Option<String>)>,
                              known: &BTreeMap<String, Entry>| {
        let mut desired = Vec::new();
        for (key, fields, icon) in wanted {
            let icon_hash = match &icon {
                Some(path) => Some(hash(&project.read(path)?)),
                None => None,
            };
            desired.push(Desired {
                key: key.clone(),
                kind: commerce.name().to_string(),
                hash: item_hash(&fields, icon_hash.as_deref()),
                size: None,
            });
            items.insert((commerce.name(), key), Item { fields, icon });
        }
        let mut steps = diff(&desired, known, |_| true);
        // two items with equal fields are still two items
        for step in &mut steps {
            if let Action::Reuse { .. } = step.action {
                step.action = Action::Create;
            }
        }
        Ok::<_, Error>(steps)
    };
    let passes = commerce_steps(
        Commerce::Pass,
        config
            .passes
            .iter()
            .map(|(key, pass)| {
                let fields = Fields {
                    name: pass.name.clone(),
                    description: pass.description.clone(),
                    price: pass.price,
                    managed_pricing: pass.managed_pricing,
                };
                (key.clone(), fields, pass.icon.clone())
            })
            .collect(),
        &known.passes,
    )?;
    let products = commerce_steps(
        Commerce::Product,
        config
            .products
            .iter()
            .map(|(key, product)| {
                let fields = Fields {
                    name: product.name.clone(),
                    description: product.description.clone(),
                    price: product.price,
                    managed_pricing: product.managed_pricing,
                };
                (key.clone(), fields, product.icon.clone())
            })
            .collect(),
        &known.products,
    )?;

    Ok(Plan {
        files: files
            .into_iter()
            .map(|file| (file.path.clone(), file))
            .collect(),
        assets: asset_steps,
        passes,
        products,
        items,
        drifted: BTreeSet::new(),
    })
}

/** a file that is new in this run and has the bytes of another new file
shares its upload, the way Asphalt sends one copy of each duplicate. the
`Reuse` gets its ID when the first upload is done. */
fn share_new_uploads(steps: &mut [Step]) {
    let mut first: BTreeMap<(String, String), String> = BTreeMap::new();
    for step in steps.iter_mut() {
        if !matches!(step.action, Action::Create) {
            continue;
        }
        let at = (step.kind.clone(), step.hash.clone());
        match first.get(&at) {
            Some(of) => {
                step.action = Action::Reuse {
                    of: of.clone(),
                    id: 0,
                }
            }
            None => {
                first.insert(at, step.key.clone());
            }
        }
    }
}

/** compares the passes and products on Roblox with the config. an item
that someone changed on the Creator Hub gets an `Update`, and its key goes
in `plan.drifted`. */
pub fn drift(plan: &mut Plan, client: &Client, universe: u64) -> Result<(), CloudError> {
    for (commerce, steps) in [
        (Commerce::Pass, &mut plan.passes),
        (Commerce::Product, &mut plan.products),
    ] {
        if steps.is_empty() {
            continue;
        }
        let remote: BTreeMap<u64, commerce::Remote> = commerce::list(client, commerce, universe)?
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        for step in steps.iter_mut() {
            let Action::Keep { id } = step.action else {
                continue;
            };
            let wanted = &plan.items[&(commerce.name(), step.key.clone())].fields;
            if remote.get(&id).is_some_and(|item| &item.fields != wanted) {
                step.action = Action::Update { id };
                plan.drifted
                    .insert(format!("{}.{}", commerce.name(), step.key));
            }
        }
    }
    Ok(())
}

/// what happened to one step that went to Roblox.
#[derive(Debug, Clone)]
pub enum Event {
    Done {
        kind: &'static str,
        key: String,
        action: Action,
        id: u64,
        note: Option<String>,
    },
    Failed {
        kind: &'static str,
        key: String,
        error: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// the Robux to accept for an upload that costs some. overrides `[assets] expected_price`.
    pub expected_price: Option<u64>,
    /// uploads at once.
    pub workers: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub done: usize,
    pub failed: usize,
}

/** runs `plan` against Roblox and writes `rebar.lock` after each step.
a failed step is reported through `on_event` and the rest go on; the
lockfile keeps the old entry of a failed step, so the next sync tries it
again. */
pub fn apply(
    project: &Project,
    plan: &Plan,
    client: &Client,
    options: &Options,
    on_event: &(dyn Fn(Event) + Sync),
) -> Result<Summary, Error> {
    let config = &project.config;
    let lock = Mutex::new(Lock::load(&project.dir)?);
    let summary = Mutex::new(Summary::default());
    let edit = |change: &dyn Fn(&mut EnvLock)| -> Result<(), Error> {
        let mut lock = lock.lock().expect("the lock mutex is never poisoned");
        change(lock.envs.entry(project.env.clone()).or_default());
        lock.save(&project.dir)
            .map_err(|source| Error::io(crate::lock::FILE, source))
    };
    let report = |event: Event| {
        let mut summary = summary.lock().expect("the summary mutex is never poisoned");
        match event {
            Event::Done { .. } => summary.done += 1,
            Event::Failed { .. } => summary.failed += 1,
        }
        drop(summary);
        on_event(event);
    };

    let entry = |step: &Step, id: u64| Entry {
        id,
        kind: step.kind.clone(),
        hash: step.hash.clone(),
        size: step.size,
    };

    // the steps with no network call first, so a rename never waits on an upload
    for step in &plan.assets {
        match &step.action {
            Action::Rename { from, id } => {
                let (from, entry) = (from.clone(), entry(step, *id));
                edit(&|env| {
                    env.assets.remove(&from);
                    env.assets.insert(step.key.clone(), entry.clone());
                })?;
                report(Event::Done {
                    kind: "asset",
                    key: step.key.clone(),
                    action: step.action.clone(),
                    id: *id,
                    note: None,
                });
            }
            Action::Reuse { id, .. } if *id != 0 => {
                let entry = entry(step, *id);
                edit(&|env| {
                    env.assets.insert(step.key.clone(), entry.clone());
                })?;
                report(Event::Done {
                    kind: "asset",
                    key: step.key.clone(),
                    action: step.action.clone(),
                    id: *id,
                    note: None,
                });
            }
            _ => {}
        }
    }

    let creator = if plan
        .assets
        .iter()
        // an update can fall back to a create, so it needs the creator too
        .any(|step| {
            matches!(
                step.action,
                Action::Create | Action::Replace { .. } | Action::Update { .. }
            )
        }) {
        Some(config.creator(&project.env)?)
    } else {
        None
    };
    let expected_price = options.expected_price.or(config.assets.expected_price);
    let network: Vec<&Step> = plan
        .assets
        .iter()
        .filter(|step| {
            matches!(
                step.action,
                Action::Create | Action::Replace { .. } | Action::Update { .. }
            ) || matches!(step.action, Action::Remove { .. }) && config.assets.archive_removed
        })
        .collect();
    let next = AtomicUsize::new(0);
    let failure = Mutex::new(None::<Error>);
    std::thread::scope(|scope| {
        for _ in 0..options.workers.clamp(1, 32) {
            scope.spawn(|| {
                while let Some(step) = network.get(next.fetch_add(1, Ordering::Relaxed)).copied() {
                    let result = run_asset(project, plan, client, step, creator, expected_price);
                    let outcome = match result {
                        Ok((id, note)) => {
                            let entry = entry(step, id);
                            let saved = edit(&|env| match step.action {
                                Action::Remove { .. } => {
                                    env.assets.remove(&step.key);
                                }
                                _ => {
                                    env.assets.insert(step.key.clone(), entry.clone());
                                }
                            });
                            saved.map(|()| Event::Done {
                                kind: "asset",
                                key: step.key.clone(),
                                action: step.action.clone(),
                                id,
                                note,
                            })
                        }
                        Err(error) => Ok(Event::Failed {
                            kind: "asset",
                            key: step.key.clone(),
                            error: error.to_string(),
                        }),
                    };
                    match outcome {
                        Ok(event) => report(event),
                        // a lockfile that cannot be written stops every worker
                        Err(error) => {
                            *failure.lock().expect("never poisoned") = Some(error);
                            next.store(usize::MAX / 2, Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().expect("never poisoned") {
        return Err(error);
    }

    // a file that leaves the project with archive off: rebar only stops tracking it
    for step in &plan.assets {
        if matches!(step.action, Action::Remove { .. }) && !config.assets.archive_removed {
            edit(&|env| {
                env.assets.remove(&step.key);
            })?;
            report(Event::Done {
                kind: "asset",
                key: step.key.clone(),
                action: step.action.clone(),
                id: 0,
                note: Some("no longer tracked".into()),
            });
        }
    }

    // new duplicates take the ID that their first copy got in this run
    for step in &plan.assets {
        let Action::Reuse { of, id: 0 } = &step.action else {
            continue;
        };
        let id = lock
            .lock()
            .expect("never poisoned")
            .env(&project.env)
            .assets
            .get(of)
            .map(|entry| entry.id);
        match id {
            Some(id) => {
                let entry = entry(step, id);
                edit(&|env| {
                    env.assets.insert(step.key.clone(), entry.clone());
                })?;
                report(Event::Done {
                    kind: "asset",
                    key: step.key.clone(),
                    action: step.action.clone(),
                    id,
                    note: None,
                });
            }
            None => report(Event::Failed {
                kind: "asset",
                key: step.key.clone(),
                error: format!("the upload of its copy {of} failed"),
            }),
        }
    }

    let commerce_work =
        plan.passes.iter().any(Step::changes) || plan.products.iter().any(Step::changes);
    if commerce_work {
        let universe = config
            .universe(&project.env)?
            .expect("passes and products need a universe");
        for (commerce, steps) in [
            (Commerce::Pass, &plan.passes),
            (Commerce::Product, &plan.products),
        ] {
            for step in steps.iter().filter(|step| step.changes()) {
                let item = plan.items.get(&(commerce.name(), step.key.clone()));
                match run_item(project, client, commerce, universe, step, item) {
                    Ok(id) => {
                        let entry = entry(step, id);
                        edit(&|env| {
                            let table = match commerce {
                                Commerce::Pass => &mut env.passes,
                                Commerce::Product => &mut env.products,
                            };
                            match &step.action {
                                Action::Remove { .. } => {
                                    table.remove(&step.key);
                                }
                                Action::Rename { from, .. } => {
                                    table.remove(from);
                                    table.insert(step.key.clone(), entry.clone());
                                }
                                _ => {
                                    table.insert(step.key.clone(), entry.clone());
                                }
                            }
                        })?;
                        report(Event::Done {
                            kind: commerce.name(),
                            key: step.key.clone(),
                            action: step.action.clone(),
                            id,
                            note: None,
                        });
                    }
                    Err(error) => report(Event::Failed {
                        kind: commerce.name(),
                        key: step.key.clone(),
                        error: error.to_string(),
                    }),
                }
            }
        }
    }

    Ok(summary.into_inner().expect("never poisoned"))
}

/// one asset step that goes to Roblox: its ID after the step, and a note for the log.
fn run_asset(
    project: &Project,
    plan: &Plan,
    client: &Client,
    step: &Step,
    creator: Option<Creator>,
    expected_price: Option<u64>,
) -> Result<(u64, Option<String>), Error> {
    if let Action::Remove { id } = step.action {
        assets::archive(client, id)?;
        return Ok((id, Some("archived".to_string())));
    }
    let file = &plan.files[&step.key];
    let (bytes, mime) = prepared(project, file)?;
    let name = Path::new(&file.path)
        .file_name()
        .map_or(file.path.clone(), |name| {
            name.to_string_lossy().into_owned()
        });
    let description = file
        .description
        .clone()
        .unwrap_or_else(|| "Uploaded by rebar".to_string());
    let upload = Upload {
        kind: file.kind,
        name: &name,
        description: &description,
        mime,
        bytes: &bytes,
    };
    let create = || {
        assets::create(
            client,
            &upload,
            creator.expect("a create has a creator"),
            expected_price,
        )
    };
    let mut notes = Vec::new();
    let done = match step.action {
        Action::Update { id } => {
            match assets::update(client, id, &upload, creator, expected_price) {
                /* the guide allows a content update for .fbx only. a model
                Roblox refuses gets a new asset, as an image does. ponytail:
                the next change to it tries PATCH again first. */
                Err(error) if creator.is_some() && refused(&error) => {
                    notes.push(format!(
                        "Roblox refused a new version ({error}), so it got a new asset; {id} stays as it is"
                    ));
                    create()?
                }
                result => result?,
            }
        }
        _ => create()?,
    };
    match done.moderation.as_deref() {
        Some("Rejected") => notes.push("Roblox moderation rejected it".to_string()),
        Some("Reviewing") => notes.push("in moderation review".to_string()),
        _ => {}
    }
    Ok((done.id, (!notes.is_empty()).then(|| notes.join("; "))))
}

/** whether Roblox turned an update down for what it is, not for the key
or the rate: a 4xx other than 401, 403 and 429. */
fn refused(error: &CloudError) -> bool {
    matches!(error.status(), Some(400..=499)) && !matches!(error.status(), Some(401 | 403 | 429))
}

/// the bytes to send for a file: an SVG rendered, an image bled when its rule says so.
pub fn prepared(project: &Project, file: &File) -> Result<(Vec<u8>, &'static str), Error> {
    let bytes = project.read(&file.path)?;
    let extension = Path::new(&file.path)
        .extension()
        .map_or(String::new(), |ext| ext.to_string_lossy().into_owned());
    process::prepare(bytes, &extension, file.mime, file.bleed).map_err(|source| Error::Process {
        path: file.path.clone(),
        source,
    })
}

fn run_item(
    project: &Project,
    client: &Client,
    commerce: Commerce,
    universe: u64,
    step: &Step,
    item: Option<&Item>,
) -> Result<u64, Error> {
    match &step.action {
        Action::Remove { id } => {
            commerce::take_off_sale(client, commerce, universe, *id)?;
            Ok(*id)
        }
        Action::Rename { id, .. } | Action::Keep { id } => Ok(*id),
        action => {
            let item = item.expect("a wanted item is in the plan");
            let icon_bytes = match &item.icon {
                Some(path) => {
                    let extension = Path::new(path)
                        .extension()
                        .map_or(String::new(), |e| e.to_string_lossy().into_owned());
                    let (_, mime) = classify(&extension)
                        .filter(|(kind, _)| *kind == Kind::Image)
                        .ok_or_else(|| {
                            Error::Message(format!("the icon {path} is not an image"))
                        })?;
                    let (bytes, mime) =
                        process::prepare(project.read(path)?, &extension, mime, false).map_err(
                            |source| Error::Process {
                                path: path.clone(),
                                source,
                            },
                        )?;
                    Some((path.clone(), bytes, mime))
                }
                None => None,
            };
            let icon = icon_bytes.as_ref().map(|(path, bytes, mime)| Icon {
                name: Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("icon.png"),
                mime,
                bytes,
            });
            match action {
                Action::Update { id } => {
                    commerce::update(client, commerce, universe, *id, &item.fields, icon.as_ref())?;
                    Ok(*id)
                }
                _ => Ok(commerce::create(
                    client,
                    commerce,
                    universe,
                    &item.fields,
                    icon.as_ref(),
                )?),
            }
        }
    }
}

/// the value of each asset in the generated code, by its path from the project.
pub type Values = BTreeMap<String, Value>;

/// the cloud values: each file that the lockfile has an ID for.
pub fn cloud_values(project: &Project, plan: &Plan) -> Result<Values, Error> {
    let env = Lock::load(&project.dir)?.env(&project.env);
    Ok(plan
        .files
        .keys()
        .filter_map(|path| Some((path.clone(), Value::Asset(env.assets.get(path)?.id))))
        .collect())
}

/** the generated Luau module, and the `.d.ts` when the config asks for
one, from `values` and the lockfile's passes and products. */
pub fn generate(
    project: &Project,
    plan: &Plan,
    values: &Values,
) -> Result<(String, Option<String>), Error> {
    let codegen_config = &project.config.codegen;
    let strip = codegen_config.strips_extensions();
    let env = Lock::load(&project.dir)?.env(&project.env);
    let mut tree = Tree::default();
    let fidelity = codegen_config.render_fidelity.map(|f| f.name());

    let mut add = |group: &str, key: &str, value: Value, source: &str| -> Result<(), Error> {
        let key = if strip {
            match key.rsplit_once('.') {
                Some((stem, _)) if !stem.ends_with('/') && !stem.is_empty() => stem,
                _ => key,
            }
        } else {
            key
        };
        let path: Vec<String> = match codegen_config.style {
            Style::Nested => {
                // a root folder named after the group is the group: `images/a.png` is `images.a`
                let key = key
                    .strip_prefix(group)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .unwrap_or(key);
                std::iter::once(group.to_string())
                    .chain(key.split('/').map(sanitize))
                    .collect()
            }
            Style::Flat => vec![group.to_string(), key.to_string()],
        };
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let value = match value {
            Value::Asset(id) if group == Kind::Model.group() && codegen_config.model_instances => {
                Value::Model {
                    id,
                    fidelity,
                    shape: None,
                }
            }
            value => value,
        };
        tree.insert(&path, value, source)?;
        Ok(())
    };

    for (path, value) in values {
        let Some(file) = plan.files.get(path) else {
            continue;
        };
        // an .rbxm or .rbxmx is read again for the types of its children
        let value = match value {
            Value::Asset(id)
                if file.kind == Kind::Model
                    && codegen_config.model_instances
                    && file.mime == "model/x-rbxm" =>
            {
                Value::Model {
                    id: *id,
                    fidelity,
                    shape: process::shape(&project.read(path)?),
                }
            }
            value => value.clone(),
        };
        add(file.kind.group(), &file.key, value, path)?;
    }
    for asset in scan::web(&project.dir, &project.config.assets)? {
        add(
            asset.group(),
            &asset.key,
            Value::Asset(asset.id),
            &asset.source,
        )?;
    }
    for (group, table) in [("passes", &env.passes), ("products", &env.products)] {
        for (key, entry) in table {
            let key = match codegen_config.style {
                Style::Nested => sanitize(key),
                Style::Flat => key.clone(),
            };
            tree.insert(
                &[group, &key],
                Value::Id(entry.id),
                &format!("[{group}.{key}]"),
            )?;
        }
    }

    let luau = codegen::luau(&tree, codegen_config.content);
    let dts = codegen_config
        .typescript
        .then(|| codegen::dts(&tree, codegen_config.content));
    Ok((luau, dts))
}

/// the paths of the generated files, from the project.
pub fn output_paths(project: &Project) -> (PathBuf, PathBuf) {
    let base = project.dir.join(&project.config.codegen.output);
    (base.with_extension("luau"), base.with_extension("d.ts"))
}

/// writes the generated files. returns the ones whose bytes changed.
pub fn write_outputs(
    project: &Project,
    luau: &str,
    dts: Option<&str>,
) -> Result<Vec<PathBuf>, Error> {
    let (luau_path, dts_path) = output_paths(project);
    let mut changed = Vec::new();
    for (path, text) in [(luau_path, Some(luau)), (dts_path, dts)] {
        let Some(text) = text else { continue };
        if std::fs::read_to_string(&path).ok().as_deref() == Some(text) {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|source| Error::io(parent.display(), source))?;
        }
        std::fs::write(&path, text).map_err(|source| Error::io(path.display(), source))?;
        changed.push(path);
    }
    Ok(changed)
}

/// the generated files that are not what a sync would write now, for `rebar check`.
pub fn stale_outputs(project: &Project, luau: &str, dts: Option<&str>) -> Vec<PathBuf> {
    let (luau_path, dts_path) = output_paths(project);
    [(luau_path, Some(luau)), (dts_path, dts)]
        .into_iter()
        .filter_map(|(path, text)| {
            let text = text?;
            (std::fs::read_to_string(&path).ok().as_deref() != Some(text)).then_some(path)
        })
        .collect()
}

/** the studio target: images, sounds and videos go into Roblox Studio's
content folder, and the code points at them with `rbxasset://`. nothing
goes to Roblox. models and animations cannot load from there, so they keep
the ID from the lockfile, or stay out of the code until a cloud sync. */
pub fn studio(project: &Project, plan: &Plan, content: &Path) -> Result<Values, Error> {
    let slug: String = project
        .dir
        .canonicalize()
        .unwrap_or_else(|_| project.dir.clone())
        .file_name()
        .map_or("project".to_string(), |name| {
            name.to_string_lossy().to_lowercase()
        })
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    let folder = content.join(".rebar").join(&slug);
    if folder.exists() {
        std::fs::remove_dir_all(&folder).map_err(|source| Error::io(folder.display(), source))?;
    }
    std::fs::create_dir_all(&folder).map_err(|source| Error::io(folder.display(), source))?;

    let mut values = cloud_values(project, plan)?;
    for file in plan.files.values() {
        if matches!(file.kind, Kind::Model | Kind::Animation) {
            continue;
        }
        let (bytes, mime) = prepared(project, file)?;
        let extension = match mime {
            "image/png" => "png".to_string(),
            _ => Path::new(&file.path)
                .extension()
                .map_or(String::new(), |e| e.to_string_lossy().to_lowercase()),
        };
        let name = format!("{}.{extension}", file.hash);
        let target = folder.join(&name);
        std::fs::write(&target, bytes).map_err(|source| Error::io(target.display(), source))?;
        values.insert(
            file.path.clone(),
            Value::Uri(format!("rbxasset://.rebar/{slug}/{name}")),
        );
    }
    Ok(values)
}

/** the debug target: every file as rebar would send it, under
`.rebar-debug/`, to check what SVG rendering and bleeding did. */
pub fn debug(project: &Project, plan: &Plan) -> Result<PathBuf, Error> {
    let folder = project.dir.join(".rebar-debug");
    if folder.exists() {
        std::fs::remove_dir_all(&folder).map_err(|source| Error::io(folder.display(), source))?;
    }
    for file in plan.files.values() {
        let (bytes, _) = prepared(project, file)?;
        let target = folder.join(&file.path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|source| Error::io(parent.display(), source))?;
        }
        std::fs::write(&target, bytes).map_err(|source| Error::io(target.display(), source))?;
    }
    Ok(folder)
}

/** adopts an Asphalt lockfile: each file whose hash Asphalt recorded keeps
Asphalt's asset ID, so moving to rebar uploads nothing again. returns how
many files it adopted. */
pub fn adopt_asphalt(project: &Project, plan: &Plan, asphalt_lock: &str) -> Result<usize, Error> {
    let value: toml::Value = toml::from_str(asphalt_lock)
        .map_err(|error| Error::Message(format!("asphalt.lock.toml is not valid: {error}")))?;
    let mut ids: BTreeMap<String, u64> = BTreeMap::new();
    match value.get("version").and_then(toml::Value::as_integer) {
        Some(2) => {
            for input in value
                .get("inputs")
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(|t| t.values())
            {
                for (hash, entry) in input.as_table().into_iter().flatten() {
                    if let Some(id) = entry.get("asset_id").and_then(toml::Value::as_integer) {
                        ids.insert(hash.clone(), id as u64);
                    }
                }
            }
        }
        _ => {
            // v0 and v1 key by path and keep the hash beside the ID
            let tables = value.get("entries").into_iter().chain(
                value
                    .get("inputs")
                    .and_then(toml::Value::as_table)
                    .into_iter()
                    .flat_map(|t| t.values()),
            );
            for table in tables {
                for entry in table.as_table().into_iter().flat_map(|t| t.values()) {
                    if let (Some(hash), Some(id)) = (
                        entry.get("hash").and_then(toml::Value::as_str),
                        entry.get("asset_id").and_then(toml::Value::as_integer),
                    ) {
                        ids.insert(hash.to_string(), id as u64);
                    }
                }
            }
        }
    }

    let mut lock = Lock::load(&project.dir)?;
    let env = lock.envs.entry(project.env.clone()).or_default();
    let mut adopted = 0;
    for file in plan.files.values() {
        if env.assets.contains_key(&file.path) {
            continue;
        }
        if let Some(&id) = ids.get(&file.hash) {
            env.assets.insert(
                file.path.clone(),
                Entry {
                    id,
                    kind: file.kind.name().to_string(),
                    hash: file.hash.clone(),
                    size: Some(file.size),
                },
            );
            adopted += 1;
        }
    }
    lock.save(&project.dir)
        .map_err(|source| Error::io(crate::lock::FILE, source))?;
    Ok(adopted)
}

/** adopts the passes and products of the universe that the lockfile does
not track: each gets a table in rebar.toml and an entry in the lockfile.
returns the keys it added, as `passes.<key>` or `products.<key>`. */
pub fn import(project: &Project, client: &Client, universe: u64) -> Result<Vec<String>, Error> {
    let config_path = project.dir.join(crate::config::FILE);
    let text = std::fs::read_to_string(&config_path)
        .map_err(|source| Error::io(crate::config::FILE, source))?;
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| Error::Message(format!("{}: {error}", crate::config::FILE)))?;
    let mut lock = Lock::load(&project.dir)?;
    let mut added = Vec::new();

    for (commerce, table_name) in [(Commerce::Pass, "passes"), (Commerce::Product, "products")] {
        let env = lock.envs.entry(project.env.clone()).or_default();
        let tracked: BTreeSet<u64> = match commerce {
            Commerce::Pass => env.passes.values().map(|entry| entry.id).collect(),
            Commerce::Product => env.products.values().map(|entry| entry.id).collect(),
        };
        for remote in commerce::list(client, commerce, universe)? {
            if tracked.contains(&remote.id) {
                continue;
            }
            let table = document
                .entry(table_name)
                .or_insert_with(|| {
                    let mut table = toml_edit::Table::new();
                    table.set_implicit(true);
                    toml_edit::Item::Table(table)
                })
                .as_table_mut()
                .ok_or_else(|| {
                    Error::Message(format!("[{table_name}] in rebar.toml is not a table"))
                })?;
            let base = sanitize(&remote.fields.name.to_lowercase());
            let mut key = base.clone();
            let mut n = 2;
            while table.contains_key(&key) {
                key = format!("{base}_{n}");
                n += 1;
            }
            let mut item = toml_edit::Table::new();
            item["name"] = toml_edit::value(remote.fields.name.clone());
            if !remote.fields.description.is_empty() {
                item["description"] = toml_edit::value(remote.fields.description.clone());
            }
            if let Some(price) = remote.fields.price {
                item["price"] = toml_edit::value(price as i64);
            }
            if remote.fields.managed_pricing {
                item["managed_pricing"] = toml_edit::value(true);
            }
            table.insert(&key, toml_edit::Item::Table(item));

            let entry = Entry {
                id: remote.id,
                kind: commerce.name().to_string(),
                hash: item_hash(&remote.fields, None),
                size: None,
            };
            match commerce {
                Commerce::Pass => env.passes.insert(key.clone(), entry),
                Commerce::Product => env.products.insert(key.clone(), entry),
            };
            added.push(format!("{table_name}.{key}"));
        }
    }

    std::fs::write(&config_path, document.to_string())
        .map_err(|source| Error::io(crate::config::FILE, source))?;
    lock.save(&project.dir)
        .map_err(|source| Error::io(crate::lock::FILE, source))?;
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &[u8])], config: &str) -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        for (path, bytes) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        std::fs::write(dir.path().join("rebar.toml"), config).unwrap();
        let project = Project::load(dir.path(), "dev").unwrap();
        (dir, project)
    }

    #[test]
    fn a_new_project_plans_creates_and_shares_duplicates() {
        let (_dir, project) = project(
            &[
                ("assets/a.ogg", b"same"),
                ("assets/b.ogg", b"same"),
                ("assets/c.ogg", b"other"),
            ],
            "[experience]\ncreator = { user = 1 }\nuniverse = 9\n[passes.vip]\nname = \"VIP\"\nprice = 10",
        );
        let plan = plan(&project).unwrap();
        let actions: Vec<Action> = plan.assets.iter().map(|step| step.action.clone()).collect();
        assert_eq!(
            actions,
            vec![
                Action::Create,
                Action::Reuse {
                    of: "assets/a.ogg".into(),
                    id: 0
                },
                Action::Create
            ]
        );
        assert_eq!(plan.passes[0].action, Action::Create);
        assert_eq!(plan.changes(), 4);
    }

    #[test]
    fn codegen_reads_ids_from_the_lockfile() {
        let (dir, project) = project(
            &[
                ("assets/icons/sword.png", b"png"),
                ("assets/ui/click.ogg", b"ogg"),
            ],
            "[experience]\ncreator = { user = 1 }\n[assets.web]\n\"sounds/theme.ogg\" = 5",
        );
        let plan = plan(&project).unwrap();
        let mut lock = Lock::default();
        let env = lock.envs.entry("dev".into()).or_default();
        for (path, id) in [("assets/icons/sword.png", 1), ("assets/ui/click.ogg", 2)] {
            env.assets.insert(
                path.into(),
                Entry {
                    id,
                    kind: "x".into(),
                    hash: String::new(),
                    size: None,
                },
            );
        }
        env.passes.insert(
            "vip".into(),
            Entry {
                id: 7,
                kind: "pass".into(),
                hash: String::new(),
                size: None,
            },
        );
        lock.save(dir.path()).unwrap();

        let values = cloud_values(&project, &plan).unwrap();
        let (luau, dts) = generate(&project, &plan, &values).unwrap();
        assert!(luau.contains("sword = \"rbxassetid://1\""), "{luau}");
        assert!(luau.contains("click = \"rbxassetid://2\""), "{luau}");
        assert!(luau.contains("theme = \"rbxassetid://5\""), "{luau}");
        assert!(luau.contains("vip = 7"), "{luau}");
        assert!(dts.is_none());

        assert_eq!(write_outputs(&project, &luau, None).unwrap().len(), 1);
        assert!(stale_outputs(&project, &luau, None).is_empty());
        assert!(write_outputs(&project, &luau, None).unwrap().is_empty());
    }

    #[test]
    fn a_root_folder_named_after_its_group_does_not_nest() {
        let files: &[(&str, &[u8])] = &[
            ("assets/images/generic/vignette.png", b"1"),
            ("assets/ui/images/logo.png", b"2"),
            ("assets/images/click.ogg", b"3"),
        ];
        let config = "[experience]\ncreator = { user = 1 }\n";
        let code = |config: &str| {
            let (_dir, project) = project(files, config);
            let plan = plan(&project).unwrap();
            let values = plan
                .files
                .keys()
                .map(|path| (path.clone(), Value::Asset(1)))
                .collect();
            generate(&project, &plan, &values).unwrap().0
        };
        let nested = code(config);
        // only the root folder of the same group folds into the group
        let expected = "return {
\timages = {
\t\tgeneric = {
\t\t\tvignette = \"rbxassetid://1\",
\t\t},
\t\tui = {
\t\t\timages = {
\t\t\t\tlogo = \"rbxassetid://1\",
\t\t\t},
\t\t},
\t},
\tsounds = {
\t\timages = {
\t\t\tclick = \"rbxassetid://1\",
\t\t},
\t},
}";
        assert!(nested.contains(expected), "{nested}");
        let flat = code(&format!("{config}[codegen]\nstyle = \"flat\"\n"));
        assert!(flat.contains("[\"images/generic/vignette"), "{flat}");
    }

    #[test]
    fn model_instances_turn_models_into_loaders() {
        let (dir, project) = project(
            &[("assets/tree.fbx", b"fbx"), ("assets/icon.png", b"png")],
            "[experience]\ncreator = { user = 1 }\n[codegen]\nmodel_instances = true\nrender_fidelity = \"Performance\"",
        );
        let plan = plan(&project).unwrap();
        let mut lock = Lock::default();
        let env = lock.envs.entry("dev".into()).or_default();
        for (path, id) in [("assets/tree.fbx", 3), ("assets/icon.png", 4)] {
            let entry = Entry {
                id,
                kind: "x".into(),
                hash: String::new(),
                size: None,
            };
            env.assets.insert(path.into(), entry);
        }
        lock.save(dir.path()).unwrap();
        let values = cloud_values(&project, &plan).unwrap();
        let (luau, _) = generate(&project, &plan, &values).unwrap();
        assert!(
            luau.contains("tree = model(3, Enum.RenderFidelity.Performance)"),
            "{luau}"
        );
        assert!(luau.contains("icon = \"rbxassetid://4\""), "{luau}");
    }

    #[test]
    fn an_asphalt_lockfile_is_adopted_by_hash() {
        let (dir, project) = project(&[("assets/a.png", b"a"), ("assets/b.png", b"b")], "");
        let plan = plan(&project).unwrap();
        let asphalt = format!(
            "version = 2\n[inputs.assets.{}]\nasset_id = 77\n",
            hash(b"a")
        );
        assert_eq!(adopt_asphalt(&project, &plan, &asphalt).unwrap(), 1);
        let lock = Lock::load(dir.path()).unwrap();
        assert_eq!(lock.env("dev").assets["assets/a.png"].id, 77);
        // the adopted file now plans as kept
        let plan = super::plan(&project).unwrap();
        assert_eq!(plan.assets[0].action, Action::Keep { id: 77 });
        assert_eq!(plan.assets[1].action, Action::Create);
    }

    #[test]
    fn the_debug_target_writes_prepared_files() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2"/></svg>"#;
        let (dir, project) = project(&[("assets/icon.svg", svg)], "");
        let plan = plan(&project).unwrap();
        let folder = debug(&project, &plan).unwrap();
        let written = std::fs::read(folder.join("assets/icon.svg")).unwrap();
        assert!(written.starts_with(b"\x89PNG"));
        drop(dir);
    }
}
