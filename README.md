<div align="center">

<a href="https://github.com/savruun/rebar-rbx">
  <img src="./crates/rebar/src/assets/rebar.png" alt="Rebar logo" width="110" />
</a>

# rebar

**Asset management made seamless.**

<a href="https://github.com/savruun/rebar-rbx/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/savruun/rebar-rbx/ci.yml?branch=main&style=flat-square&label=CI" alt="CI" /></a>
<a href="https://github.com/savruun/rebar-rbx/releases/latest"><img src="https://img.shields.io/github/v/release/savruun/rebar-rbx?style=flat-square&color=6D3BE8" alt="Latest release" /></a>
<a href="https://github.com/savruun/rebar-rbx/releases"><img src="https://img.shields.io/github/downloads/savruun/rebar-rbx/total?style=flat-square&color=6D3BE8" alt="Downloads" /></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2ea44f?style=flat-square" alt="MIT license" /></a>

</div>

---

Rebar is a CLI tool made for Roblox developers which aims to succeed `asphalt`.

Rebar archives sounds and videos that leave your project. It updates models in place
with PATCH, so a model keeps its asset ID where Roblox allows it. It also manages your game passes
and developer products.

Each `rebar sync` shows a plan first. Nothing changes on Roblox until you
see the plan.

## Install

Get the latest binary for your platform from the [latest release](https://github.com/savruun/rebar-rbx/releases/latest).

### With ember

```sh
embr tool add rebar-rbx --global
embr i
```

### With Rokit

```sh
rokit add savruun/rebar-rbx rebar
```

### With Cargo

```sh
cargo install --git https://github.com/savruun/rebar-rbx rebar --locked
```

## Start

```sh
rebar init     # writes rebar.toml and makes the assets folder
rebar login    # keeps your Open Cloud API key in the OS keychain
rebar plan     # shows what a sync will do
rebar sync     # does it, then writes the Luau module
```

Rebar reads the API key from `REBAR_API_KEY`, then from a `.env` file, then
from the OS keychain. `REBAR_API_KEY_PROD` sets the key for the `prod`
environment. Rebar never writes the key to `rebar.toml` or `rebar.lock`.

## Migrate from asphalt

The `rebar migrate` command makes migration seamless. It takes the asset IDs
from `asphalt.lock.toml`, so no file uploads twice.

```sh
rebar init
rebar migrate
rebar sync
```

## Configure

```toml
[experience]
universe = 123456789
creator = { group = 987654 }

[env.prod]
universe = 555555555

[assets]
paths = ["assets"]

[codegen]
output = "src/shared/assets"
typescript = true

# each model becomes a function that returns a copy of the model
model_instances = true
render_fidelity = "Precise"

[passes.vip]
name = "VIP"
description = "Extra perks"
price = 499
icon = "assets/icons/vip.png"

[products.coins_100]
name = "100 Coins"
price = 49
```

## Generated code

The generated module has one table per kind: `images`, `sounds`, `videos`,
`models` and `animations`. Each table mirrors your folders, so
`assets/ui/logo.png` is `images.ui.logo`.

A root folder with the name of its table adds no second level.
`assets/images/ui/logo.png` is also `images.ui.logo`. The flat style keeps
the full path as the key.

## Assets that are on Roblox already

`[assets.web]` lists assets that rebar did not upload. Rebar writes their
IDs to the generated code and never changes them on Roblox.

```toml
[assets.web]
"sounds/theme.ogg" = 123456

[assets.web.anims]
kind = "animation"

[assets.web.anims.ak47]
Aim = 119246832777323
"Put Away" = 88830961373456
```

A table is a folder of the key, so the last entry is
`animations.anims.ak47.Put_Away` in the generated code. The extension of
a key sets its kind. A key with no extension takes the `kind` of its
table, or of a table above it: `image`, `audio`, `video`, `model` or
`animation`. With neither, the asset is an image.

Rebar also reads each `web.toml` under the asset paths. The file holds
the same tables, and its keys start with its own folder. In
`assets/anims/web.toml`, this gives the same two entries:

```toml
kind = "animation"

[ak47]
Aim = 119246832777323
"Put Away" = 88830961373456
```

A tool that mounts the asset folder into the place, such as Rojo, makes a
ModuleScript of a `.toml` file. With such a tool, keep the list in
`rebar.toml`, or tell the tool to ignore the file.

## How a change goes to Roblox

Open Cloud has no delete, and only some asset kinds accept a new version.
Rebar does this for each change:

| Change | What rebar does |
|---|---|
| A model changes | Sends a new version to the same asset ID. If Roblox refuses it, uploads a new asset. |
| An image, sound or video changes | Uploads a new asset. The old asset stays on Roblox. |
| A file moves or gets a new name | Keeps the asset ID and uploads nothing. |
| A sound or video leaves the project | Archives the asset. `archive_removed = false` stops this. |
| An image, model or animation leaves the project | Stops tracking it. Roblox does not archive these kinds, so the asset stays on Roblox. |
| A pass or product changes | Updates it, also after an edit on the Creator Hub. |
| A pass or product leaves `rebar.toml` | Takes it off sale. Players who bought it keep it. |

`rebar sync` asks before it archives an asset, stops tracking one or takes
an item off sale. In CI, it needs `--yes` for these steps.

## Commands

| Command | What it does |
|---|---|
| `init` | Creates `rebar.toml` and the assets folder. |
| `plan` | Shows what a sync will create, update and remove. |
| `sync` | Applies the plan, then writes the generated code. |
| `check` | Fails when `rebar.lock` or the generated code is out of date. |
| `import` | Adds the passes and products of the experience to `rebar.toml`. |
| `watch` | Syncs again each time a file changes. |
| `login`, `logout` | Stores or removes an API key in the OS keychain. |
| `doctor` | Checks the config, the API key and the Studio install. |
| `upload` | Uploads one file and prints its asset ID. |
| `migrate` | Uses the asset IDs of an Asphalt lockfile. |

## License

[MIT](LICENSE)
