<div align="center">

<a href="">
  <img src="./crates/rebar/src/assets/rebar.png" alt="Rebar logo" width="110" />
</a>

# rebar

**Asset management made seemless.**

</div>

---

Rebar is a CLI tool made for Roblox developers which aims to succeed `asphalt`.

Rebar cleans up unused assets, uses put methods to update assets instead of leaving stales ones uploaded, and easily managers your gamepasses and developer products.

## Install

Get the latest binary for your platform from the [latest release](https://github.com/savruun/rebar-rbx/releases/latest)


### With ember

```sh
embr tool add rebar-rbx --global
embr i
```

## Migrate from asphalt

Migration is made seemless with the `rebar migrate` command

```sh
rebar init
rebar migrate
rebar sync
```