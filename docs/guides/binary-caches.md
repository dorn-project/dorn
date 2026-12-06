---
title: Share builds with a binary cache
description: Configure trusted remote artifacts, publish signed builds, and maintain your local cache.
---

# Share builds with a binary cache

Reuse compatible builds from a remote cache instead of rebuilding the same
dependencies on every machine. A remote cache URL alone doesn't authorize
any artifact.

## Configure a trusted cache

Ask the cache operator for its HTTPS URL and trusted Ed25519 public key.
Add both to the root `dorn.toml` for your project or workspace:

```toml
[cache]
remote = "https://cache.example.com/"
trusted-keys = ["ed25519:<base64-public-key>"]
```

Replace both example values before building. In the key string, keep the
`ed25519:` prefix and replace the placeholder with the base64-encoded public
key. With only `remote` set, Dorn trusts no remote entries.

Run `dorn install` as usual. On a local cache miss, Dorn can reuse a remote
entry only if it matches the build and has a valid signature from a trusted
key. Offline mode skips the remote cache. See the
[binary cache configuration reference](../reference/binary-cache.md).

## Publish a signed build

Build the dependency locally. To upload its artifact, you need write access
to the cache, the exact full build key of the local artifact, and the
32-byte raw Ed25519 seed that matches a public key in `trusted-keys`. The
build output from `dorn build` shows only the first 12 characters of the
key. Run `dorn config` with the same cache settings and use the path on the
`cache-dir:` line to find the full key.

Under `binary-cache/index-v1/` in that cache, the two-character directory
name and the 62-character filename form the full key. In Bash, replace
`cache_root` with your cache path and `short_key` with the prefix for the
package you want to upload:

```bash
cache_root='/path/from/dorn/config'
short_key='0123456789ab'
matches=( "$cache_root/binary-cache/index-v1/${short_key:0:2}/${short_key:2}"* )
if (( ${#matches[@]} == 1 )) && [[ -f "${matches[0]}" ]]; then
  printf '%s%s\n' "${short_key:0:2}" "${matches[0]##*/}"
else
  printf 'No unique build key for %s\n' "$short_key" >&2
fi
```

If the lookup doesn't find a unique key, check the cache path and prefix.
If multiple entries share the prefix, rebuild with a fresh cache and look
up the key there. Use that same cache when you push.

Replace the example arguments with the full build key and the path to the
seed file:

```sh
dorn cache push BUILD_KEY --allow-write --signing-key /path/to/seed
```

Run this command while connected. Keep the private seed out of source
control and share only the public key with other cache users.

## Inspect and clean the local cache

```sh
dorn cache stats
dorn cache verify
dorn cache gc --dry-run
```

`stats` prints the object count and logical size. `verify` checks that local
objects still match their stored digests. The dry run reports what cleanup
would reclaim. Run `dorn cache gc` to remove unreferenced objects at least
one hour old.
