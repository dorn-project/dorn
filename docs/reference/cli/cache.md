---
title: dorn cache
description: "Inspect and maintain local caches, or publish an entry to a remote binary cache"
---

# dorn cache

Inspect and maintain local caches, or publish an entry to a remote binary cache.

## Synopsis

```sh
dorn cache [OPTIONS] <COMMAND>
```

Also accepts [global options](./index.md#global-options).

## `dorn cache stats`

Count unique local CAS objects and their total bytes.

### Synopsis

```sh
dorn cache stats [OPTIONS]
```

## `dorn cache gc`

Remove unreferenced CAS objects and cached foreign archives at least one hour old.

### Synopsis

```sh
dorn cache gc [OPTIONS]
```

### Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--dry-run` | — | `false` | No | Report what would be removed without deleting it. |

## `dorn cache verify`

Rehash CAS objects and report corruption.

### Synopsis

```sh
dorn cache verify [OPTIONS]
```

## `dorn cache push`

Publish an exact local build key to the configured remote.

### Synopsis

```sh
dorn cache push [OPTIONS] --allow-write --signing-key <SIGNING_KEY> <KEY>
```

### Arguments

| Name | Required | Default | Description |
| --- | --- | --- | --- |
| `KEY` | Yes | — | Exact local build key (64 hexadecimal characters). |

### Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--allow-write` | — | — | Yes | Explicitly authorize writing to the remote. |
| `--signing-key` | `<SIGNING_KEY>` | — | Yes | File containing the 32-byte Ed25519 seed for a configured pin. |

## Examples

```sh
dorn cache stats
dorn cache gc --dry-run
dorn cache verify
```

## See also

- [`dorn build`](./build.md)
- [`dorn config`](./config.md)
