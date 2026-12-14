# AGENTS.md

Local guide for contributors and coding agents working in `serialmint`.

## Invoking `dev`

All build, lint, format, test, and database recipes live in the flake-pinned `dev` CLI
(`nix/dev/default.nix`). Run commands either inside the dev shell or directly with `nix run`:

```sh
nix develop --no-update-lock-file
dev help
dev <subcommand>
```

Or without entering a shell:

```sh
nix run --no-update-lock-file .#dev -- <subcommand>
```

Always pass `--no-update-lock-file` to Nix commands so `flake.lock` is never modified
unintentionally. In flake check references below, replace `<system>` with your host system
(for example `x86_64-linux` on CI or Linux hosts).

## CI Checks (`.github/workflows/ci.yml`)

### `clippy` job

- **Clippy** (workspace + isolated crates, release profile, warnings denied):
  ```sh
  dev clippy
  ```
- **Test-only queries**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.testOnlyQueries
  ```

### `checks` job

- **Formatting and line width** (`rustfmt`, `nixfmt`, `buf format`, 100-char line width):
  ```sh
  dev fmt --check
  ```
  Run `dev fmt` without `--check` to format Rust, Nix, and Protobuf files in place.
- **Select expressions are one value**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.selectExpressionsAreOneValue
  ```
- **`vulnix.toml` whitelist entries**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.vulnixWhitelist
  ```
- **Cargo Deny** (advisories, bans, sources):
  ```sh
  dev deny
  ```
- **Repository lint** (`statix`, `deadnix`, `buf lint`, `buf breaking`, `ast-grep`, comments,
  doctests, migrations, module layout, layer boundaries, `clippy.toml` parity):
  ```sh
  dev lint
  ```
  Without `--against`, `dev lint` compares with the merge base of `HEAD` and `origin/main`,
  which is what CI compares with. CI runs `dev lint --against HEAD^1` because it checks out
  the pull request's merge commit, whose first parent is `main`. On a local branch `HEAD^1` is
  only the previous commit, so `buf breaking` and `one-migration` would miss earlier commits.
  When there is no merge base with `origin/main`, name the base commit:
  ```sh
  dev lint --against origin/main
  ```
- **Migrations only grow** (a CI-only step, with no `dev` subcommand): a change edits, deletes or
  renames no existing file under `migrations/`, and each new migration directory sorts after
  the newest one on `main`. Refer to [Repository Guardrails](#repository-guardrails).
- **Migrations check**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.migrations
  ```
  To regenerate `database/src/schema.rs` after adding a migration:
  ```sh
  dev schema
  ```
- **Test Postgres check**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.testPostgres
  ```

### Fast local Rust checks and tests

- **Type-check every target** (without Clippy lints):
  ```sh
  dev check
  ```
- **Run test suite** (`cargo nextest` on disposable test Postgres, then doctests):
  ```sh
  dev test
  ```

### `package` job

- **Build and test default package**:
  ```sh
  nix build --no-update-lock-file .#default
  ```
- **Build container image** (Linux):
  ```sh
  nix build --no-update-lock-file .#image
  ```

### `mutants` job

- **Mutation testing on a diff**:
  ```sh
  git -c core.quotepath=off diff "$(git merge-base HEAD origin/main)" HEAD \
    > /tmp/pull-request.diff
  dev mutants --in-diff /tmp/pull-request.diff
  ```
  CI diffs `HEAD^1 HEAD` on the pull request's merge commit, which also holds every branch change.
  CI shards across 4 workers with `--shard <n>/4 --sharding round-robin --jobs 2`.

## Site Checks (`.github/workflows/site.yml`)

Pull requests run a `changes` job that inspects `site/` and `.github/workflows/site.yml` to
decide whether to run `check`. The `site-gate` job is the required status check on every
non-draft pull request: it requires `check` to succeed when site files changed and to be
skipped when no site files changed.

### `check` job

- **Verify site container image builds**:
  ```sh
  docker buildx build --platform linux/arm64 -f site/Dockerfile site
  ```
- **Line width check**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.lineWidth
  ```
- **Repository lint** (CI passes `--against HEAD^1` on the merge commit; locally the default
  base matches it):
  ```sh
  dev lint
  ```

## Security Checks (`.github/workflows/security.yml`)

- **Cargo Deny**:
  ```sh
  dev deny
  ```
- **Build default package**:
  ```sh
  nix build --no-update-lock-file .#default
  ```
- **Vulnix closure scan**:
  ```sh
  dev vulnix
  ```

## Repository Guardrails

- **Zero comments in scanned files**: `dev lint` runs `ast-grep` rules from
  `.config/ast-grep/comments/rules/` and rejects comments (and Rust `#[doc = ...]`) in all
  scanned extensions (`awk`, `css`, `html`, `js`, `nix`, `proto`, `rs`, `sh`, `sql`, `toml`,
  `yaml`, `yml`, plus `.env`, `.envrc`, `.gitignore`, `Dockerfile`). Only files in
  `unscanned` (`*.lock`, `*.md`, `*.svg`, `.gitkeep`) are skipped; any other unrecognized file
  fails `dev lint`.
- **100-character maximum line width**: Every non-binary file in the repository is checked by
  `nix/line-width.nix` (and `rustfmt.toml` sets `max_width = 100` with
  `error_on_line_overflow = true`). Break long lines and commands with `\` or place long
  tokens on their own lines. Only `KEY=...` lines in `.env` and pinned `FROM ...@sha256:...`
  lines in `Dockerfile` are exempt.
- **Append-only migrations**: Never edit or delete existing files under `migrations/`. Any new
  migration directory must sort lexicographically after the newest migration on `main`, and a
  change may add at most one new migration (`dev lint` `one-migration` rule). After adding a
  migration, run `dev schema` to keep `database/src/schema.rs` in sync.
- **Lock-file stability**: Always pass `--no-update-lock-file` to Nix commands and `--locked`
  to Cargo commands unless intentionally updating dependencies.
