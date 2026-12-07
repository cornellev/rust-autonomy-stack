//! Per-car deployment manifests.
//!
//! One `cars/<name>/car.toml` describes a single vehicle: which nodes it runs,
//! how they are launched, and where the binaries go when deployed. The manifest
//! is *deployment* truth only. Vehicle geometry lives in `hardware.toml`
//! beside it and is read by the nodes that need it.
//!
//! A node package may also ship `profiles.toml` beside its `Cargo.toml`. A car
//! names one of those profiles; the file holds the argv.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("no car named `{name}` (looked in {dir})")]
    NoSuchCar { name: String, dir: PathBuf },
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("{path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

/// A single vehicle's deployment manifest.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Car {
    /// Must match the directory name under `cars/`.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Environment applied to every node, before per-node `env`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Where `cev deploy` puts things. Absent means this car is launch-only.
    pub deploy: Option<Deploy>,
    /// Listen endpoint for `zenohd`, started by the on-car launch script.
    /// `cev launch` on a laptop does not start it.
    #[serde(default)]
    pub zenohd: Option<String>,
    #[serde(default, rename = "nodes")]
    pub nodes: Vec<Node>,
    /// Filled in by [`Car::load`]; not read from the file.
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deploy {
    /// Hostname or IP of the vehicle computer.
    pub host: String,
    #[serde(default = "default_user")]
    pub user: String,
    /// Rust target triple to build for, e.g. `aarch64-unknown-linux-gnu`.
    pub target: String,
    /// How to cross-compile. `cross` shells out to the `cross` tool; `cargo`
    /// uses the host toolchain with `--target` (needs a working linker).
    #[serde(default)]
    pub builder: Builder,
    /// Root of the install on the car. Binaries land in `<install_dir>/bin`,
    /// the car directory in `<install_dir>/config`.
    #[serde(default = "default_install_dir")]
    pub install_dir: String,
    /// Run over ssh after a successful sync, e.g. a systemctl restart.
    pub restart_cmd: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Builder {
    #[default]
    Cross,
    Cargo,
}

/// One process in the stack.
///
/// A node is either built from this workspace (`package`) or run as an external
/// command (`command`) -- exactly one, never both. `command` exists for nodes
/// that are not plain Cargo packages, such as the ROS 2 / colcon planner.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Role name: estimation, control, planning, perception, logging.
    pub name: String,
    /// Cargo package to build and run.
    pub package: Option<String>,
    /// Binary within `package`; defaults to the package name.
    pub bin: Option<String>,
    /// External command, argv style. Mutually exclusive with `package`.
    #[serde(default)]
    pub command: Vec<String>,
    /// Named arg list in the package's `profiles.toml`. Applied before `args`.
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Skip check, launch, and deploy when `package` is not on disk.
    #[serde(default)]
    pub optional: bool,
}

fn default_true() -> bool {
    true
}
fn default_user() -> String {
    "cev".to_string()
}
fn default_install_dir() -> String {
    "/opt/cev".to_string()
}

const PROFILES_FILE: &str = "profiles.toml";
const HARDWARE_FILE: &str = "hardware.toml";

/// Vehicle geometry shared by estimation, planning, and control.
///
/// One file beside `car.toml`. Nodes fall back to their own constants when it
/// is absent, which is how a node crate still builds on its own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hardware {
    pub wheelbase_m: f64,
    pub wheel_radius_m: f64,
    pub max_steering_deg: f64,
    pub footprint_radius_m: f64,
    #[serde(default)]
    pub lidar: LidarMount,
    /// Vision-RTK 2 reference mark in the vehicle frame. Absent until measured.
    #[serde(default)]
    pub fixposition: Option<FixpositionMount>,
}

/// Sensor origin relative to the rear axle. `yaw_deg` is sensor +X from vehicle +X.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixpositionMount {
    pub x_m: f64,
    pub y_m: f64,
    pub z_m: f64,
    pub yaw_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LidarMount {
    pub x_m: f64,
    pub y_m: f64,
    pub z_m: f64,
    pub roll_deg: f64,
    pub pitch_deg: f64,
    pub yaw_deg: f64,
}

impl Default for LidarMount {
    fn default() -> Self {
        Self {
            x_m: 0.0,
            y_m: 0.0,
            z_m: 0.0,
            roll_deg: 0.0,
            pitch_deg: 0.0,
            yaw_deg: 0.0,
        }
    }
}

impl Hardware {
    pub fn max_steering_rad(&self) -> f64 {
        self.max_steering_deg.to_radians()
    }

    /// `Some` when `<dir>/hardware.toml` exists. Missing file is not an error.
    pub fn load(dir: &Path) -> Result<Option<Self>, ConfigError> {
        let path = dir.join(HARDWARE_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let hardware: Self = toml::from_str(&text).map_err(|source| ConfigError::Parse {
            path: path.clone(),
            source,
        })?;
        let mut values = vec![
            hardware.wheelbase_m,
            hardware.wheel_radius_m,
            hardware.max_steering_deg,
            hardware.footprint_radius_m,
            hardware.lidar.x_m,
            hardware.lidar.y_m,
            hardware.lidar.z_m,
            hardware.lidar.roll_deg,
            hardware.lidar.pitch_deg,
            hardware.lidar.yaw_deg,
        ];
        if let Some(mount) = &hardware.fixposition {
            values.extend([mount.x_m, mount.y_m, mount.z_m, mount.yaw_deg]);
        }
        if !values.iter().all(|value| value.is_finite()) {
            return Err(ConfigError::Invalid {
                path,
                message: "hardware.toml has a non-finite length or angle".to_string(),
            });
        }
        Ok(Some(hardware))
    }

    /// The car directory `cev launch` put in `CEV_CAR_DIR`, when the file is there.
    pub fn from_env() -> Option<Self> {
        let dir = std::env::var_os("CEV_CAR_DIR")?;
        Self::load(Path::new(&dir)).ok().flatten()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchProfile {
    #[serde(default)]
    args: Vec<String>,
}

/// Args for `name` in `<package_dir>/profiles.toml`.
///
/// Cargo does not read this file. Each top-level table is one profile.
pub fn profile_args(package_dir: &Path, name: &str) -> Result<Vec<String>, ConfigError> {
    let path = package_dir.join(PROFILES_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Err(ConfigError::Invalid {
                path: package_dir.to_path_buf(),
                message: format!("profile `{name}` is not defined (no {})", path.display()),
            });
        }
        Err(source) => {
            return Err(ConfigError::Io {
                path: path.clone(),
                source,
            });
        }
    };
    args_in(&text, name, &path)
}

fn args_in(text: &str, name: &str, path: &Path) -> Result<Vec<String>, ConfigError> {
    let profiles: BTreeMap<String, LaunchProfile> =
        toml::from_str(text).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    match profiles.get(name) {
        Some(profile) => Ok(profile.args.clone()),
        None => {
            let defined = if profiles.is_empty() {
                "none".to_string()
            } else {
                profiles.keys().cloned().collect::<Vec<_>>().join(", ")
            };
            Err(ConfigError::Invalid {
                path: path.to_path_buf(),
                message: format!("no profile `{name}` (defined: {defined})"),
            })
        }
    }
}

impl Node {
    /// Binary name for a workspace node.
    pub fn bin_name(&self) -> Option<&str> {
        let package = self.package.as_deref()?;
        Some(self.bin.as_deref().unwrap_or(package))
    }

    /// Full argv for an external node.
    pub fn external_argv(&self) -> Option<Vec<String>> {
        if self.command.is_empty() {
            return None;
        }
        let mut argv = self.command.clone();
        argv.extend(self.args.iter().cloned());
        Some(argv)
    }
}

impl Car {
    /// Load `<cars_dir>/<name>/car.toml`.
    pub fn load(cars_dir: &Path, name: &str) -> Result<Self, ConfigError> {
        let dir = cars_dir.join(name);
        let path = dir.join("car.toml");
        if !path.exists() {
            return Err(ConfigError::NoSuchCar {
                name: name.to_string(),
                dir: cars_dir.to_path_buf(),
            });
        }
        let text = std::fs::read_to_string(&path).map_err(|source| ConfigError::Io {
            path: path.clone(),
            source,
        })?;
        let mut car: Car = toml::from_str(&text).map_err(|source| ConfigError::Parse {
            path: path.clone(),
            source,
        })?;
        car.dir = dir;
        car.validate(&path)?;
        Ok(car)
    }

    /// Every car directory under `cars_dir`, sorted.
    pub fn list(cars_dir: &Path) -> Result<Vec<String>, ConfigError> {
        let mut names = Vec::new();
        let entries = std::fs::read_dir(cars_dir).map_err(|source| ConfigError::Io {
            path: cars_dir.to_path_buf(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| ConfigError::Io {
                path: cars_dir.to_path_buf(),
                source,
            })?;
            if entry.path().join("car.toml").is_file() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    /// Nodes that are enabled, in manifest order.
    pub fn enabled_nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(|node| node.enabled)
    }

    /// Enabled nodes, omitting optional packages that are not in `present`.
    pub fn runnable<'a>(&'a self, present: &[&str]) -> Vec<&'a Node> {
        self.enabled_nodes()
            .filter(|node| match node.package.as_deref() {
                Some(package) if node.optional && !present.contains(&package) => false,
                _ => true,
            })
            .collect()
    }

    fn validate(&self, path: &Path) -> Result<(), ConfigError> {
        let invalid = |message: String| ConfigError::Invalid {
            path: path.to_path_buf(),
            message,
        };

        let dir_name = self
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.name != dir_name {
            return Err(invalid(format!(
                "name = \"{}\" does not match directory `{dir_name}`",
                self.name
            )));
        }
        if self
            .zenohd
            .as_ref()
            .is_some_and(|listen| listen.trim().is_empty())
        {
            return Err(invalid("zenohd listen endpoint is empty".to_string()));
        }

        let mut seen = BTreeMap::new();
        for node in &self.nodes {
            if seen.insert(node.name.clone(), ()).is_some() {
                return Err(invalid(format!("duplicate node `{}`", node.name)));
            }
            match (node.package.is_some(), !node.command.is_empty()) {
                (true, true) => {
                    return Err(invalid(format!(
                        "node `{}` sets both `package` and `command`; pick one",
                        node.name
                    )));
                }
                (false, false) => {
                    return Err(invalid(format!(
                        "node `{}` sets neither `package` nor `command`",
                        node.name
                    )));
                }
                _ => {}
            }
            if node.package.is_none() && node.bin.is_some() {
                return Err(invalid(format!(
                    "node `{}` sets `bin` without `package`",
                    node.name
                )));
            }
            if let Some(profile) = &node.profile {
                if node.package.is_none() {
                    return Err(invalid(format!(
                        "node `{}` sets `profile` without `package`",
                        node.name
                    )));
                }
                if profile.is_empty() {
                    return Err(invalid(format!(
                        "node `{}` sets an empty `profile`",
                        node.name
                    )));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_file_is_optional_and_parsed() {
        let dir = std::env::temp_dir().join(format!("cev-hw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Hardware::load(&dir).unwrap().is_none());
        std::fs::write(
            dir.join("hardware.toml"),
            "wheelbase_m = 0.66\nwheel_radius_m = 0.13\nmax_steering_deg = 11.0\nfootprint_radius_m = 0.45\n\n[lidar]\nx_m = 0.5\nz_m = 0.9\n",
        )
        .unwrap();
        let hw = Hardware::load(&dir).unwrap().unwrap();
        assert_eq!(hw.wheelbase_m, 0.66);
        assert_eq!(hw.lidar.x_m, 0.5);
        assert_eq!(hw.lidar.y_m, 0.0);
        assert!(hw.fixposition.is_none());
        assert!((hw.max_steering_rad() - 11.0_f64.to_radians()).abs() < 1e-12);
        std::fs::write(
            dir.join("hardware.toml"),
            "wheelbase_m = 0.66\nwheel_radius_m = 0.13\nmax_steering_deg = 11.0\nfootprint_radius_m = 0.45\n\n[fixposition]\nx_m = 0.4\ny_m = -0.1\nz_m = 0.2\nyaw_deg = 2.0\n",
        )
        .unwrap();
        let hw = Hardware::load(&dir).unwrap().unwrap();
        let mount = hw.fixposition.unwrap();
        assert_eq!(mount.x_m, 0.4);
        assert_eq!(mount.y_m, -0.1);
        std::fs::write(
            dir.join("hardware.toml"),
            "wheelbase_m = 0.66\nwheel_radius_m = 0.13\nmax_steering_deg = 11.0\nfootprint_radius_m = 0.45\n\n[fixposition]\nx_m = nan\ny_m = 0\nz_m = 0\nyaw_deg = 0\n",
        )
        .unwrap();
        assert!(Hardware::load(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dry_run_profile_args() {
        let dir = std::env::temp_dir().join(format!("cev-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("profiles.toml"),
            "[dry-run]\nargs = [\"--dry-run\"]\n",
        )
        .unwrap();

        assert_eq!(
            profile_args(&dir, "dry-run").unwrap(),
            vec!["--dry-run".to_string()]
        );
        let missing = profile_args(&dir, "live").unwrap_err().to_string();
        assert!(missing.contains("live"), "{missing}");
        assert!(missing.contains("dry-run"), "{missing}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_requires_package() {
        let root = std::env::temp_dir().join(format!("cev-car-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("sim");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("car.toml"),
            r#"
name = "sim"

[[nodes]]
name = "planner"
command = ["ros2", "run", "pkg", "node"]
profile = "dry-run"
"#,
        )
        .unwrap();

        let err = Car::load(&root, "sim").unwrap_err().to_string();
        assert!(err.contains("profile"), "{err}");
        assert!(err.contains("package"), "{err}");

        let _ = std::fs::remove_dir_all(&root);
    }

    fn node(name: &str, package: &str, optional: bool) -> Node {
        Node {
            name: name.to_string(),
            package: Some(package.to_string()),
            bin: None,
            command: Vec::new(),
            profile: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            enabled: true,
            optional,
        }
    }

    #[test]
    fn optional_package_runs_only_when_present() {
        let car = Car {
            name: "sim".to_string(),
            description: String::new(),
            env: BTreeMap::new(),
            deploy: None,
            zenohd: None,
            nodes: vec![
                node("control", "pure_pursuit", false),
                node("deadreckoning", "cev_odometry", true),
            ],
            dir: PathBuf::new(),
        };

        let absent: Vec<_> = car
            .runnable(&["pure_pursuit"])
            .iter()
            .map(|node| node.name.as_str())
            .collect();
        assert_eq!(absent, ["control"]);

        let present: Vec<_> = car
            .runnable(&["pure_pursuit", "cev_odometry"])
            .iter()
            .map(|node| node.name.as_str())
            .collect();
        assert_eq!(present, ["control", "deadreckoning"]);
    }
}
