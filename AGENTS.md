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

Entering `nix develop --no-update-lock-file` also installs a `pre-commit` shim at
`<git-common-dir>/hooks/pre-commit` that delegates to `.githooks/pre-commit` (configured in
`flake.nix`). If `core.hooksPath` is set to a path other than `.githooks`, or if a different
`pre-commit` hook already exists, the shell hook leaves it untouched and prints a warning on
stderr that `.githooks/pre-commit` will not run.

## Pre-commit Hook (`.githooks/pre-commit`)

The pre-commit hook requires `dev` on `PATH` (enter `nix develop --no-update-lock-file` or
pass `--no-verify` to bypass it). It compares against `git merge-base HEAD origin/main`
(falling back to `HEAD` when no merge base exists) and runs:

- `dev fmt --check` and `dev lint --against <base>` on every commit.
- `dev deny` when staged changes touch `Cargo.toml`, `*/Cargo.toml`, `Cargo.lock`, or
  `deny.toml`.
- The migration growth check when staged changes touch `migrations/*`: rejects edits,
  deletions, or renames of any existing file under `migrations/` and checks that each newly
  added migration directory sorts lexicographically after the newest one on the base commit.

## Local Checks and Builds

garimpo (`garimpo / all`, the sole required status check on `main`) enforces the flake checks and
`ci.toml` steps below on every push and same-repo pull request.

### Clippy and test-only queries

- **Clippy** (workspace + isolated crates, release profile, warnings denied):
  ```sh
  dev clippy
  ```
- **Test-only queries**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.testOnlyQueries
  ```

### Lint, formatting, deny, and migrations

- **Every check that only reads the source**, as [one check](#the-lint-check):
  ```sh
  nix build -L --no-update-lock-file .#checks.<system>.lint
  ```
- **Formatting and line width** (`rustfmt`, `nixfmt`, `buf format`, 100-char line width), which
  `lint` checks too:
  ```sh
  dev fmt --check
  ```
  Run `dev fmt` without `--check` to format Rust, Nix, and Protobuf files in place.
- **Cargo Deny** (advisories, bans, sources):
  ```sh
  dev deny
  ```
- **Repository lint** (`statix`, `deadnix`, `buf lint`, `buf breaking`, `ast-grep`, comments,
  doctests, migrations, module layout, layer boundaries, `clippy.toml` parity, `actionlint` with
  `shellcheck` for workflows, `shellcheck` for standalone shell scripts, `hadolint` for
  Dockerfiles, `biome` for `site/` JS and CSS, `superhtml` for `site/` HTML, `site-drift`
  (`.github/scripts/check-site-drift.sh`: the facts on the page and the endpoint, NUT, cron
  interval and admin method tables in `README.md` against the code), `admin-refusal-drift`
  (`.github/scripts/check-admin-refusal-drift.sh`: the reasons in
  `handlers/src/grpc/admin/refusal.rs` against the messages in `admin/src/lib/api/failure.ts`),
  the guarded `.env.override` snippet and the `Day-2 Runbooks` index in `README.md`, and
  `docs-drift` (`.github/scripts/check-docs-drift.sh`: the environment variables, `serialmint.*`
  metrics, crons, `doctor` checks and admin subcommands in the code against `README.md`, `.env`
  and the top-level help)):
  ```sh
  dev lint
  ```
  Without `--against`, `dev lint` compares with the merge base of `HEAD` and `origin/main`,
  which is what CI compares with. Two rules need that commit, `breaking` (`buf breaking`) and
  `one-migration`. `dev lint --compare-only <commit>` runs only those, and
  `dev lint --without-base` runs only the others, as the `lint` check does. `site.yml` runs
  `dev lint --against HEAD^1` because it checks out the pull request's merge commit, whose
  first parent is `main`. On a local branch `HEAD^1` is only the previous commit, so the two
  rules would miss earlier commits.
  When there is no merge base with `origin/main`, name the base commit:
  ```sh
  dev lint --against origin/main
  ```
- **Migrations only grow** (`.githooks/pre-commit` has its own copy for staged
  `migrations/*` changes): a change edits, deletes or renames no existing file under
  `migrations/`, and each new migration directory sorts after the newest one on `main`. Refer
  to [Repository Guardrails](#repository-guardrails). It reads commits, not the working tree:
  ```sh
  dev migrations-grow --against "$(git merge-base HEAD origin/main)"
  ```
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

The test Postgres server stays warm for 15 minutes after the last run of `dev test` or
`dev mutants`. Set `SERIALMINT_TEST_POSTGRES_IDLE_SECONDS` for the run to change the timeout in
seconds. Set it to `0` to disable idle cleanup. Starting tests also sweeps unused servers whose
checkout is gone, even with idle cleanup disabled. Use `dev test-stop` for immediate removal.

### Workspace tests and packages

- **Run workspace nextest and doctests** (`dev` profile with `CARGO_PROFILE_DEV_DEBUG=0` and
  `mold` on Linux):
  ```sh
  nix build --no-update-lock-file .#checks.<system>.tests
  ```
- **Build default package** (release profile, without running tests):
  ```sh
  nix build --no-update-lock-file .#default
  ```
- **Build container image** (Linux):
  ```sh
  nix build --no-update-lock-file .#image
  ```
- **Build and serve the admin page's image** (Linux; builds `adminWeb` first):
  ```sh
  nix build --no-update-lock-file .#checks.<system>.adminImage
  ```
- **Build and verify the Garimpo fuzz image** (Linux; compiles `fuzz/` with libFuzzer
  instrumentation, replays seed corpora, and checks `garimpo.toml` parity):
  ```sh
  nix build --no-update-lock-file .#fuzzImage
  nix build --no-update-lock-file .#checks.<system>.fuzzImage
  ```
- **Build and verify the offline `cargo-mutants` image** (Linux; vendors crates and checks
  `cargo mutants --list` and `cargo nextest run --offline --locked` for the packages in
  `garimpo.toml`):
  ```sh
  nix build --no-update-lock-file .#mutantsImage
  nix build --no-update-lock-file .#checks.<system>.mutantsImage
  ```

### Admin page (`admin/`)

`admin/` is a SvelteKit app, prerendered to static files, that calls the admin API over gRPC-web.
`npm run gen` writes its client from `proto/`, and nothing generated is committed.

- **Install its packages** (once, and after `package-lock.json` changes):
  ```sh
  dev admin install
  ```
- **Type-check, lint, test and build**, as `.#adminWeb` does:
  ```sh
  dev admin check
  ```
- **Format**: `dev admin fmt`. `dev fmt` doesn't format `admin/`.
- After `package-lock.json` changes, set `npmDepsHash` in `nix/admin-web.nix` to the hash that
  `nix build --no-update-lock-file .#adminWeb` prints.
- Prettier leaves some long lines in `.svelte` files. Shorten those by hand for `lineWidth`.

## CI Checks (`.github/workflows/ci.yml`)

`.github/workflows/ci.yml` runs only GitHub-only guardrails, shared Nix cache warmers on `main`,
and a fork pull request fallback. Same-repo pull requests run only `changes` and `mutants`
alongside `garimpo / all`.

### `changes` job

Runs only on non-draft pull requests. Diffs `HEAD^1 HEAD` excluding `site/**` and
`.github/workflows/site.yml` to set `run_ci` (`true` when any other file changed, `false` for
site-only pull requests). Downstream `mutants` and `fork-check` jobs only run on pull requests
when `run_ci == 'true'`.

### `image-smoke` job

Runs only on pushes to `main`. Restores `nix-deps-*` in read-only mode (`save: false`), builds
`.#image`, verifies its `org.opencontainers.image.revision` label matches `$GITHUB_SHA`, and runs
the container under Docker with `--read-only` as its non-root user against a local Postgres with
no LND, asserting that migrations log and the server exits with status 1 without listening.

### `dev-cache` job

Runs only on pushes to `main`. Checks for `nix-checks-<os>-<arch>-<hash>` (covering `flake.nix`,
`flake.lock`, `nix/**`, and `rust-toolchain.toml`) with `lookup-only: true` first. An exact hit
skips Nix setup and the cache download. On a miss it installs Nix, restores a previous
`nix-checks-*` cache if available, builds `.#dev` and `.#checks.x86_64-linux.lint.lineWidth`, and
saves the Nix store with a garbage collection target of 2 GiB. `.github/workflows/site.yml`,
`mutants-cache`, and `mutants` restore `nix-checks-*` in read-only mode (`save: false`).

### `deps-cache` job

Runs only on pushes to `main`. The shared `nix-deps` key covers `flake.nix`, `flake.lock`,
`nix/**`, `rust-toolchain.toml`, `Cargo.lock`, and `**/Cargo.toml`. An exact hit skips Nix setup
and the cache download. On a miss it restores a previous cache if available, builds `.#deps` and
`.#depsCheck`, and saves the Nix store with a garbage collection target of 3 GiB.

```sh
nix build --no-update-lock-file .#deps .#depsCheck
nix build --no-update-lock-file .#depsTest
```

- `deps`: the release build that `.#default` starts from.
- `depsCheck`: `cargo check` for every package selection that the `clippy` and `testOnlyQueries`
  checks run. Each selection resolves its own dependency features, so one that is missing here
  makes those checks compile its dependencies again on every run. `clippyRuns` and
  `testOnlyQueriesRun` in `flake.nix` set the selections for the checks and for `depsCheck`.
  All three take their flags from `common`: with different flags, cargo would compile the
  dependencies again. They rely on rustc's default of 1 front end thread, and so do `image` and
  `tests`. From `nightly-2026-11-14` the default is 2, so with a newer `rust-toolchain.toml` all of
  these builds need `-Zunstable-options --jobs-frontend=1` to stay as they are. If you set that as
  `RUSTFLAGS` in `common`, add `-C link-arg=-fuse-ld=mold` to it in `testCommon` on Linux: cargo
  ignores `CARGO_TARGET_*_RUSTFLAGS`, which gives the tests `mold`, when `RUSTFLAGS` is set.
- `depsTest`: the `dev` profile build that the `tests` check starts from.

`clippy`, `testOnlyQueries`, `tests` and the server's build fail, and name the package, when they
compile a third-party package that their dependency build leaves out (`onDeps` in `flake.nix`).

`image-smoke`, `fork-check`, `.github/workflows/security.yml` (`scan`), and
`.github/workflows/filters.yml` (`filters`) restore `nix-deps-*` in read-only mode (`save: false`).

### `prune-nix-caches` job

After `dev-cache`, `deps-cache`, and `mutants-cache` finish on `main` (unless cancelled), this job
lists up to 100 caches per key prefix (`nix-checks-*`, `nix-deps-*`, `cargo-registry-*`, and
`mutants-sccache-*`) for each producer job that succeeded. Only after listing does it check that
the commit is still the tip of `main`, so it never deletes a cache that a newer commit saved. For
each prefix it deletes superseded entries by ID only if the list includes the current key. Only
this job needs `actions: write`.

### `mutants-cache` and `mutants` jobs

- **Warm mutation test caches** (runs in `mutants-cache` on pushes to `main` when the Cargo
  registry or `sccache` cache misses):
  ```sh
  dev mutants --warm-cache
  ```
  Pre-compiles workspace test binaries (`cargo test --no-run --workspace --locked`) with the
  mutants build environment (`CARGO_PROFILE_DEV_DEBUG=0`, `mold` on Linux, unset
  `CARGO_TARGET_DIR`) to populate `sccache` and Cargo registry caches.
- **Mutation testing on a diff**:
  ```sh
  git -c core.quotepath=off diff "$(git merge-base HEAD origin/main)" HEAD \
    > /tmp/pull-request.diff
  dev mutants --in-diff /tmp/pull-request.diff
  ```
  CI diffs `HEAD^1 HEAD` on the pull request's merge commit, which also holds every branch
  change, and shards across 4 workers with `--shard <n>/4 --sharding round-robin --jobs 2`.
  Both `mutants-cache` and `mutants` use `RUSTC_WRAPPER=sccache`,
  `SCCACHE_DIR=$RUNNER_TEMP/sccache`, `SCCACHE_CACHE_SIZE=4G`, and `CARGO_INCREMENTAL=0`, and
  `mutants` restores the Cargo registry and `sccache` caches before running.

### `fork-check` job

Runs only on non-draft cross-repository fork pull requests
(`github.event.pull_request.head.repo.full_name != github.repository`) when `run_ci == 'true'`,
because garimpo refuses fork pull requests by design. Checks out with `fetch-depth: 2`, restores
`nix-deps-*` in read-only mode (`save: false`), runs `nix flake check -L --no-update-lock-file`,
and runs `ci.toml`'s non-flake checks (`dev deny` and `bash nix/against-base.sh`).

## Flake Checks (`nix flake check`)

garimpo, the homelab CI, runs `nix flake check` and `ci.toml` on every push and same-repo pull
request (`garimpo / all` is the sole required status check on `main`). It builds every check in
`checks.<system>`, each as a job of its own that can run on another worker: `clippy`,
`testOnlyQueries`, `lint`, `migrations`, and `testPostgres` above, plus these, which stand in for
the other gates of a pull request:

- `tests`: workspace nextest on a sandbox Postgres (with SSI check) and doctests, built under the
  `dev` profile with `CARGO_PROFILE_DEV_DEBUG=0` and `mold` on Linux. nextest gets
  `NIX_BUILD_CORES` threads, and at least `threadsMin` (`flake.nix`), because most tests wait on
  Postgres and not on the CPU. Put tests that can't run side by side in a nextest test group in
  `.config/nextest.toml`, and don't lower `threadsMin` for them.
- `image` (Linux): `.#default`, the release binary build, then the image around it with a made-up
  commit, its revision label, and its entrypoint run from the unpacked, read-only layers, on the
  loader and libraries they hold, with the image's `Env`, against a sandbox Postgres with no LND: it
  logs the migrations, then exits with status 1 within 60 seconds because LND is unreachable, and
  never listens. garimpo's Nix daemon has no sandbox and no user namespaces, so this starts no
  container, and because builds there share one network it takes no fixed port: Postgres is on a
  Unix socket and the kernel picks the listeners' ports.
- `adminImage` (Linux): `.#adminWeb`, the admin page's types, lint, tests and build, then the
  image around it with a made-up commit, its user and revision label, and its nginx config on Unix
  sockets: every page, the cache and security headers, and the gRPC-web proxy.
- `fuzzImage` (Linux): standalone `fuzz/` targets compiled with libFuzzer sanitizer-coverage flags
  and replayed with `-runs=0` against `fuzz/corpus/<target>`, packaged with `garimpo-job-run`, and
  checked against `garimpo.toml`.
- `mutantsImage` (Linux): offline `/workspace` with vendored crates, `.cargo/mutants.toml`,
  `.config/nextest.toml`, and `garimpo-job-run`, verified with offline `cargo mutants --list` and
  `cargo nextest run --offline --locked` for the target packages.
- `package` and `adminWeb` (macOS, which builds no image): `.#default` and `.#adminWeb`.

A flake check sees one commit and no base, and no network. The steps in `ci.toml` cover what that
leaves out, on every garimpo run:

- `deny-live`: `dev deny`, with the live advisories and the crates.io index.
- `lint-against-base` (`nix/against-base.sh`): `dev lint --compare-only` and `dev migrations-grow`
  against the run's base: the merge base with the pull request's target or with the commit the
  branch was at before the push. The first push of a branch has no base, so it compares with
  `HEAD^1`. It also runs `bash nix/check-package-revision.sh`, which compares the package's
  derivation across two commits in a temporary clone that differ only in `README.md`. All three
  run even if one fails, and the log ends with the names of those that failed.

One more step, `filters`, runs on pull requests that change how the checks are built (its
`when.paths`) and in manual runs. It never runs on a push, so no deploy waits for it. GitHub runs
the same two builds every night on `main` (`.github/workflows/filters.yml`). Root `garimpo.toml`
declares the `[[fuzz_targets]]` and `[[mutation_targets]]` for Garimpo, and
`.github/workflows/garimpo-images.yml` publishes `ghcr.io/lorenzolfm/serialmint-fuzz:main` and
`ghcr.io/lorenzolfm/serialmint-mutants:main` (plus `sha-<commit>` tags) on pushes to `main`.
See [What each check reads](#what-each-check-reads).

These stay on GitHub only: `dev mutants --in-diff` (`mutants`), the `main`-only Docker
`--read-only` non-root image startup check (`image-smoke`), the `main`-only cache warmers
(`dev-cache`, `deps-cache`, `mutants-cache`, `prune-nix-caches`), the fork-PR fallback
(`fork-check`), the site's container build and deploy (`site.yml`), and the scheduled
`security.yml` and `filters.yml` workflows.

### Garimpo mutation target

For [`serialmint-mutants`](garimpo.toml), use seven round-robin shards on the desktop batch
lane, one per idle night. Set the count on the Garimpo schedule when enabling it. Garimpo
supplies `--shard 0/7` through `--shard 6/7` in turn. A fixed `--shard` in `scope` would
repeat the same shard. The image check uses `--shard 0/1` to list the whole target.

On 2026-12-30 the expanded target on `d5772204` had 1,475 mutants across ten packages
(210 or 211 per shard). With Garimpo's rootless Podman settings on the desktop, shard
`0/7` took 5 min 55 s and peaked at 2,448 MiB with an 8 GiB ceiling. Shard `1/7` took
6 min 23 s and peaked at 2,289 MiB with the proposed 4 GiB ceiling. Both produced
211 outcomes with diffs and no survivors or timeouts.

Two mutation jobs can each run four nextest threads on the eight CPUs. The 4 GiB limit
includes the build directories on tmpfs. The 15-minute slot leaves room for slower tests
and a cold build.

Keep extra packages in `scope` as `--package=NAME` so the offline nextest check picks them
up too. The `serialmint`, `database`, `database_runtime`, `features` and `handlers` test
suites need Postgres. The separate `fuzz/` workspace runs in the fuzz image.

### The `lint` check

Every job waits for a build slot of its own, so the checks that only read the source are one job.
They run side by side (`nix/side-by-side.nix`). The report has one line for each, then the logs of
the ones that failed, and ends with their names. `dev lint` reports its rules the same way. Run one
check alone with `nix build -L --no-update-lock-file .#checks.<system>.lint.<name>`:

| `<name>` | Checks | Also run by |
| --- | --- | --- |
| `deny` | advisories, bans and sources, offline | `dev deny`, live |
| `deployScript` (Linux) | `nix/deploy.sh` under `shellcheck`, without the images it pushes | |
| `devLint` | each rule of `dev lint` that needs no base commit | `dev lint --without-base` |
| `fmtNix`, `fmtProto`, `fmtRust` | formatting | `dev fmt --check` |
| `formatter` | `.#dev` and `.#formatter.<system>` build, and `dev` starts | `nix fmt` |
| `lineWidth` | no line over 100 characters | `dev fmt --check` |
| `selectExpressionsAreOneValue` | no `select_expression` of several values | |
| `vulnixWhitelist` | the entries of `vulnix.toml` | |

- Nix builds the scripts of these checks and of `dev` before `lint` starts, with `shellcheck`. If
  one of them fails, there is no report: Nix names the script and shows its log.
- `deny` reads the RustSec database pinned as the `advisory-db` flake input. Yanked crates need the
  live crates.io index, so only `dev deny` checks them. Offline, cargo-deny never calls the pinned
  database stale: the weekly `security` workflow opens a pull request that moves only
  `advisory-db`, apart from the one for `nixpkgs`, and you can refresh it locally with
  `nix flake update advisory-db`.
- Add a check to `lint` in `flake.nix` if it only reads the source and takes a few seconds. Keep one
  that compiles, starts Postgres, sends signals or has deadlines as a job of its own, as
  `migrations` and `testPostgres` are.
- garimpo refuses a step with the name of a flake check, and `nix/deploy-gates.nix` stops the
  evaluation on one.

### What each check reads

A job is built again only when its derivation changes, so each one gets only the files it reads.

- `nix/files.nix` lists the files of each check, in named parts, also of each one in `lint`. Only
  `devLint` and `lineWidth` read the whole tree, so `lint` runs again on every change. A file that
  no check lists stops the evaluation, which names it: add it to the checks that read it, or to
  `unread` when only those two do. A file on both a check's list and `unread` stops it too. A file
  that Nix itself reads goes in `readByNix`.
- Take a check's `src` from `sources.<check>`, never `./.` or `self`.
- Keep `self.rev` out of the checks: it changes with every commit. The checks build the images with
  the made-up `checkedCommit`. Only `packages.<system>`, which the deploy step builds, carries the
  real commit.
- Two jobs can run on two workers, which don't share what a pull request builds. So let one job
  build the server and one build the admin page, and check more about them in that job.

Two guards in `lib.<system>` check this. The `filters` step builds both:

```sh
nix build --no-update-lock-file --max-jobs 2 .#lib.<system>.filters .#lib.<system>.oneJobPerBuild
```

- `filters`: every check fails without any one of its parts, so no list holds a part its check
  passes without. For `clippy`, `tests` and the server's build it leaves out the parts that
  `testOnlyQueries` has too, as each of them compiles at least what that check does. It stops if a
  check's `src` isn't `sources.<check>`. It also evaluates the flake as another commit without the
  `unread` files, where every check but `devLint` and `lineWidth` has to be the same derivation.
  Both take each check in `lint` on its own.
- `oneJobPerBuild`: no two jobs need the same build of the repository's files.

## Deploying from garimpo (`ci.toml`, `nix/deploy.sh`)

On a push to `main`, after every gate passes, the `deploy` step pushes `.#image` to
`ghcr.io/lorenzolfm/serialmint` and `.#adminImage` to `ghcr.io/lorenzolfm/serialmint-admin`, and
pins them in homelab with homelab's `image_deploy.py`. It pins the admin image only once homelab's
manifest names it, so the first pin there is made by hand. Until then it only publishes it. What
follows about tags and signing holds for both images.

- The deploy step's `needs` must list every check and every other step but `filters`.
  `nix/deploy-gates.nix` stops the evaluation of the checks and of `.#deploy` on a missing gate, on
  `allow_failure`, on a `when` on a step that the deploy needs, on duplicate derivations, and on a
  package that no job builds. A job names the packages it builds in its `builds`.
- On `main`, garimpo uploads what the outputs of the jobs link to. So `tests`, `clippy` and `image`
  link their dependency builds (`depsTest`, `depsCheck` and `deps`), and pull requests download
  them. `lint` links `dev`, and with it the Rust toolchain, which cache.nixos.org doesn't have.
- No check builds the images with the real commit. The deploy step does, from the same server and
  admin page, and `nix/deploy.sh` checks the revision label before it pushes.
- garimpo can run two deploys at once. The script deploys only when the commit homelab pins is in
  this commit's history, and reads homelab again after the merge. When anything about homelab or
  the commit is unclear, it stops before it pushes.
- The script also runs the `migrations-grow` check against the commit homelab pins. The
  `lint-against-base` step compares with the push before, so it passes on the push after one that
  failed it.
- The step has 90 minutes (`timeout_secs`), not garimpo's default 30: the worker that deploys has
  its own Nix store and may have to build the image and its dependencies from nothing.
- `image_deploy.py` pushes the pins to homelab's `main` with `HOMELAB_DEPLOY_KEY`, homelab's write
  deploy key. If `main` refuses the push, it merges a pull request instead.
- That worker cleans its store. Once homelab pins the commit, the script links the image under
  `/nix/var/nix/gcroots/deploy`, so the next deploy doesn't start from nothing.
- A push that changes only `site/` or `.github/workflows/site.yml` deploys nothing.
- Signing is optional, and off until the step gets `COSIGN_PRIVATE_KEY` and `COSIGN_PASSWORD`.
  Without them the script deploys the image unsigned and logs one line that says so. With only one
  of the two, it stops and names the missing one. garimpo has no optional secrets: it fails a step
  before it starts if the project lacks any secret that the step lists. So `ci.toml` must not list
  these two until both exist. To turn signing on:
  1. In a private directory outside the checkout, run `cosign generate-key-pair` with a non-empty
     password.
  2. In garimpo, add the contents of `cosign.key` as the secret `COSIGN_PRIVATE_KEY` and the
     password as `COSIGN_PASSWORD`, both for `refs/heads/main`.
  3. Then, in one pull request, commit the matching `cosign.pub` and add both names to the deploy
     step's `secrets` in `ci.toml`. From then on, garimpo refuses to deploy if either is missing.
- With a key, `nix/deploy.sh` stops before it pushes unless the key's public half is the committed
  `cosign.pub`.
- With a key, after `skopeo` pushes `.#image` under its commit tag and captures its immutable
  `sha256` digest, `nix/deploy.sh` generates a SLSA v1 provenance predicate
  (`https://slsa.dev/provenance/v1`) recording the verified commit SHA, repository URI, garimpo's
  repository URI as the builder identity, and the `org.opencontainers.image.revision` check.
  `cosign attest` signs it with the `COSIGN_PRIVATE_KEY` and `COSIGN_PASSWORD` secrets, records
  the signature in the public Rekor log, and uploads the attestation to GHCR. Only then does the
  script move the `sha-<commit>` and `main` tags and let `image_deploy.py` pin the digest in
  homelab. If signing or upload fails, the deploy stops before both. Older GitHub-published images
  keep the attestations GitHub issued for them. Images garimpo published without a key have none.
- Verify a digest garimpo deployed with a key against the committed `cosign.pub` public key:
  ```sh
  cosign verify-attestation --key cosign.pub --type slsaprovenance1 \
    ghcr.io/lorenzolfm/serialmint@sha256:<digest>
  ```
  To inspect the verified SLSA v1 predicate (including the commit SHA and builder identity), pipe
  the output to `jq -r '.payload | @base64d | fromjson'`.
- Key rotation: generate a new key pair with `cosign generate-key-pair`, update the
  `COSIGN_PRIVATE_KEY` and `COSIGN_PASSWORD` secrets in `garimpo`, and commit the matching
  `cosign.pub` to `main`. Deploys stop until the secrets and `cosign.pub` match, and so does a
  rerun of a commit from before the rotation. Never commit private key material. Digests signed
  with a prior key remain verifiable against the `cosign.pub` from their release commit in Git
  history.

To restore app deployment from GitHub Actions, revert the change that removed the `publish` and
`deploy` jobs (#208) and the change that added deployment from garimpo (#207) in one pull request.

## Site Checks (`.github/workflows/site.yml`)

Pull requests run a `changes` job that inspects `site/` and `.github/workflows/site.yml` to
decide whether to run `check`. The `site-gate` job verifies on every non-draft pull request that
`check` succeeded when any of those files changed and was skipped otherwise (`garimpo / all` is
the sole required status check on `main`). Pushes to `main` run the workflow, and deploy the site,
only when `site/` or `.github/workflows/site.yml` changed.

### `check` job

- **Verify site container image builds**:
  ```sh
  docker buildx build --platform linux/arm64 -f site/Dockerfile site
  ```
- **Smoke test site container image** (build native `linux/amd64` image with `--load`, start
  nginx on an ephemeral host port mapped to container port 8080, verify HTTP 200, byte-for-byte
  bodies matching `site/`, and content types for `/`, the SVGs, the WebPs, `/share.jpg` and every
  font, and check nginx logs for errors or warnings). `site/inline.awk` puts `styles.css`,
  `app.js` and `coin.js` into `index.html` when the image is built, so that no cache can pair a
  page with the scripts or styles of another version:
  ```sh
  docker buildx build --platform linux/amd64 --load -t serialmint-site:smoke \
    -f site/Dockerfile site
  ```
- **Line width check**:
  ```sh
  nix build --no-update-lock-file .#checks.<system>.lint.lineWidth
  ```
- **Repository lint** (CI passes `--against HEAD^1` on the merge commit; locally the default
  base matches it):
  ```sh
  dev lint
  ```

### `deploy` job

The job has 30 minutes (`timeout-minutes`) because homelab's `image_deploy.py` can take over 15.
When it can't land the pin on homelab's `main` itself, it opens a pull request and waits up to 15
minutes for it to merge (the default of `--wait`, which homelab sets), then fails with the pull
request's number and state. The timeout has to cover that wait, the script's tries before it and
the steps before the script. Otherwise GitHub cancels the job before the script can say what is
wrong. If homelab raises the default, raise the timeout too.

## Security Checks (`.github/workflows/security.yml`)

Runs weekly (and on `workflow_dispatch`). Its `scan` job checks dependencies and closures. Its
other jobs open or update one pull request for each of two `flake.lock` inputs, when that input
advances:

| Input | Jobs | Branch |
| --- | --- | --- |
| `nixpkgs` | `update-nixpkgs`, then `open-nixpkgs-pr` | `nixpkgs-update` |
| `advisory-db` | `update-advisory-db`, then `open-advisory-db-pr` | `advisory-db-update` |

Each pull request starts from the default branch and moves only its own input. Neither pair of
jobs needs the other, so a failure with `nixpkgs` doesn't hold back the advisories. Both pairs run
the same steps through YAML anchors. The `update-*` jobs install Nix and can only read the
repository. The `open-*-pr` jobs can write to it and run no Nix.

- **Cargo Deny**:
  ```sh
  dev deny
  ```
- **Build default package**:
  ```sh
  nix build --no-update-lock-file .#default
  ```
- **Audit of the admin page's packages** (npm's advisories, over the network):
  ```sh
  dev admin audit
  ```
- **Vulnix closure scan**:
  ```sh
  dev vulnix
  ```
- **Local advisory database refresh**:
  ```sh
  nix flake update advisory-db
  ```

## Repository Guardrails

- **Zero comments in scanned files**: `dev lint` runs `ast-grep` rules from
  `.config/ast-grep/comments/rules/` and rejects comments (and Rust `#[doc = ...]`) in all
  scanned extensions (`awk`, `css`, `html`, `js`, `nix`, `proto`, `rs`, `sh`, `sql`, `svelte`,
  `toml`, `ts`, `yaml`, `yml`, plus `.env`, `.envrc`, `.gitignore`, `pre-commit`,
  `Dockerfile`). Only files in `unscanned` (`*.json`, `*.lock`, `*.md`, `*.pub`, `*.svg`,
  `.gitkeep`, `LICENSE`) are skipped; any other unrecognized file fails `dev lint`.
- **100-character maximum line width**: Every non-binary file in the repository is checked by
  `nix/line-width.nix` (and `rustfmt.toml` sets `max_width = 100` with
  `error_on_line_overflow = true`). Break long lines and commands with `\` or place long
  tokens on their own lines. Only `KEY=...` lines in `.env`, pinned `FROM ...@sha256:...` lines
  in `Dockerfile` and `package-lock.json` are exempt.
- **Append-only migrations**: Never edit or delete existing files under `migrations/`. Any new
  migration directory must sort lexicographically after the newest migration on `main`, and a
  change may add at most one new migration (`dev lint` `one-migration` rule). After adding a
  migration, run `dev schema` to keep `database/src/schema.rs` in sync.
- **Lock-file stability**: Always pass `--no-update-lock-file` to Nix commands and `--locked`
  to Cargo commands unless intentionally updating dependencies.
