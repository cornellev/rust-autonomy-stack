# rust-autonomy-stack

Master repository for the full autonomous stack for our cars.

Nothing that runs on a car lives here. This repository is *glue*: it names the
node repositories, pins the exact commit of each one, ties them into a single
Cargo workspace, and holds one manifest per car describing what that car runs and
where it runs. Modelled on
[ihmcrobotics/repository-group](https://github.com/ihmcrobotics/repository-group),
with `gitman` in place of manual clones and a Cargo workspace in place of the
composite Gradle build.

```
rust-autonomy-stack/
├── gitman.yml         which node repos, at which commits   (sources + sources_locked)
├── Cargo.toml         the workspace that builds all of them
├── cars/              one directory per vehicle -- the deployment manifests
│   ├── merceves/car.toml
│   └── sim/car.toml
├── crates/            first-party code that belongs to the group itself
│   ├── cev-cli/       the `cev` binary: cars, check, launch, deploy, remote launch, pull
│   └── cev-config/    the car.toml schema
├── .tools/            recursive git helpers across every cloned repo
├── repos/             gitman clones land here          (untracked)
└── nodes/             symlinks to the Cargo packages   (contents untracked, workspace members)
```

## The two views of a node

`gitman` clones into `repos/<repo-name>` -- ordinary git repositories with
branches and remotes, which is where you actually work. It then symlinks the
Cargo package inside each one to `nodes/<role>`, and the workspace globs over
`nodes/*`. So `repos/` is organised by repository and `nodes/` by role, and both
point at the same files.

Two things fall out of this that are worth knowing:

- `exclude = ["repos"]` in the root `Cargo.toml` means `cd repos/rust-inekf &&
  cargo test` still works standalone, while `nodes/estimation` is a member of the
  group workspace. One checkout, two valid build contexts.
- Only link a directory that *is* a Cargo package. A `nodes/` entry without a
  `Cargo.toml` breaks the workspace glob for everyone. `costmap-planner-rust`
  is linked at `costmap_planner_rs/` because the repo root is not a package.
  Its `a_star` binary name differs from the package name, so the car manifest
  sets `bin`.

## Cars live here, not in a per-car repository

The alternative was a separate deployment repository per car, selected when you
clone. We keep cars **in-tree** instead, and selection moves from clone time to
run time:

```
cargo launch sim                   # run the stack on this machine
cargo deploy merceves              # cross-compile, rsync binaries and bin/launch
cargo cev remote launch merceves   # run that script on the car
cargo cev remote kill merceves     # stop it if it is still running
```

A node package may ship a `profiles.toml` beside its `Cargo.toml`. Each table is a named arg list (`[dry-run]` with `args = ["--dry-run"]`). A car selects one with `profile = "dry-run"` instead of copying those flags into `car.toml`. Any `args` on the node are appended after the profile. `cev launch` reads the file from the workspace package. `cev deploy` does not copy it. It writes `<install_dir>/bin/launch` with those args baked in, and does not start the stack. `cargo cev remote launch <car>` runs that script on the car. Ctrl-C stops the nodes. `cargo cev remote kill <car>` stops them if the ssh session is already gone. The same path is what you run when you are logged in there.

The reasoning: a car manifest is small declarative data whose schema lives in
`crates/cev-config` here, so a schema change and the config change it forces are
one commit rather than a two-repo dance; `sources_locked` in `gitman.yml` and the
car manifest together *are* the release, and splitting them across repositories
gives you two things to keep in sync and no single place that says what a car is
running. One clone gets a new team member a full workspace.

This is cheap to reverse. If a car's config outgrows the group -- a subteam owns
it, or it carries secrets -- add a gitman source with
`links: - target: cars/<name>` and nothing else changes; there is a commented
stanza in `gitman.yml` showing exactly that.

Vehicle geometry lives in `cars/<car>/hardware.toml` (wheelbase, wheel radius,
steering limit, footprint, lidar mount). `cev-config` loads it. Nodes fall back
to their own constants when the file is absent, which is how a crate still
builds on its own. `cev launch` sets `CEV_CAR_DIR` to the car directory.

## What gitman pulls

| source | role | linked into `nodes/`? |
| --- | --- | --- |
| `cev-interfaces` | protobuf messages | yes, `nodes/cev-interfaces` (`gen/rust`) |
| `rust-inekf` | state estimation | yes, `nodes/estimation` |
| `holdover-ekf` | temporary EKF | yes, `nodes/holdover-ekf`; `enabled = false` while dead reckoning owns the pose |
| `virtual-rgbd-sensor` | perception | yes, `nodes/perception`; cars run `zenoh_protobuf` |
| `rust-autonomy-sensors` | ZED reader | yes, `nodes/zed-reader` (`crates/zed-reader`); `enabled = false` until the SDK is installed |
| `rust-laneseg` | lane detection (CLRNet on the ZED image) | yes, `nodes/lane-seg` (package `clrnet-lane`); `enabled = false` on every car until the car has its GPU runtime and model, see that repo's README |
| `costmap-planner-rust` | planning | yes, `nodes/planning` (`costmap_planner_rs` on `zenoh-impl`) |
| `SSTPlannerRust` | SST planner | yes, `nodes/sst-planner`; `enabled = false` so it does not publish the same path as `a_star` |
| `pure_pursuit` | control | yes, `nodes/control` |
| `car` (gitman name `urban-concept`) | teleop, teleop board, imu-gps, gamepad, dead reckoning, Fixposition Vision-RTK 2 | yes, `nodes/teleop`, `nodes/teleop_board` (`auto/teleop_board`), `nodes/imu-gps`, `nodes/gamepad`, `nodes/deadreckoning` (`auto/dead-reckoning`), and `nodes/fixposition` (`auto/fixposition`) on `jaiden/uc26` (from `erica/merceves`). `uc26` launches the teleop board; its deploy host is blank, and FixPosition stays off until `fixposition.toml` has the sensor IP and `hardware.toml` has a measured `[fixposition]` mount. Enabling it requires `deadreckoning` `args = ["--compare"]`. The GitHub repo moved to `cornellev/car`; the clone directory stays `repos/urban-concept` |

Steering is limited to 11 degrees. Teleop closes the loop on the Pico's encoder angle, and pure pursuit and gamepad publish that angle in radians.

Logging has no repository yet. When it lands, add it to `gitman.yml` following
the pattern below.

Note that `gitman lock` and `gitman update` rewrite `gitman.yml` and delete every
comment except the header, so per-source commentary belongs in this table, not in
that file.

## Adding a node

1. Add a source to `gitman.yml`. If it is a plain Cargo package, give it
   `links: - target: nodes/<role>` and it joins the workspace build for free.
2. `uvx gitman install` then `uvx gitman lock`, and commit `gitman.yml`.
3. Add a `[[nodes]]` entry to the cars that should run it.
4. `cargo cev check`.

See [RUNNING.md](RUNNING.md) for setup and day-to-day commands.
