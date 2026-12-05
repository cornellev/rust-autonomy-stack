//! Process state and a `ps` sample for each running node.

use std::process::{Command, ExitStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeState {
    Running,
    Exited(i32),
    Signaled(i32),
}

impl NodeState {
    pub(crate) fn is_running(self) -> bool {
        matches!(self, NodeState::Running)
    }

    pub(crate) fn is_failed(self) -> bool {
        match self {
            NodeState::Running | NodeState::Exited(0) => false,
            NodeState::Exited(_) | NodeState::Signaled(_) => true,
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            NodeState::Running => "running".to_string(),
            NodeState::Exited(code) => format!("exit {code}"),
            NodeState::Signaled(signal) => format!("signal {signal}"),
        }
    }
}

pub(crate) fn state_of(status: ExitStatus) -> NodeState {
    use std::os::unix::process::ExitStatusExt;
    if let Some(code) = status.code() {
        NodeState::Exited(code)
    } else if let Some(signal) = status.signal() {
        NodeState::Signaled(signal)
    } else {
        NodeState::Exited(-1)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NodeStatus {
    pub name: String,
    pub state: NodeState,
    pub pid: u32,
    pub cpu_percent: Option<f64>,
    pub rss_kb: Option<u64>,
    pub last_line: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PsSample {
    pub cpu: f64,
    pub rss_kb: u64,
}

pub(crate) fn parse_ps(text: &str) -> Option<PsSample> {
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    let mut parts = line.split_whitespace();
    let _pid = parts.next()?;
    let cpu = parts.next()?.parse().ok()?;
    let rss_kb = parts.next()?.parse().ok()?;
    Some(PsSample { cpu, rss_kb })
}

/// Resident set of this pid only.
/// shortcut: pid-only RSS, upgrade when a node forks workers.
pub(crate) fn sample_pid(pid: u32) -> Option<PsSample> {
    let output = Command::new("ps")
        .args(["-o", "pid=,pcpu=,rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_ps(&String::from_utf8_lossy(&output.stdout))
}

pub(crate) fn render_table(rows: &[NodeStatus]) -> String {
    let mut out = String::from("NODE             STATE      PID      CPU      RSS  LAST LINE\n");
    for row in rows {
        let cpu = match row.cpu_percent {
            Some(value) => format!("{value:.0}%"),
            None => "-".to_string(),
        };
        let rss = match row.rss_kb {
            Some(kb) if kb >= 1024 => format!("{} MB", kb / 1024),
            Some(kb) => format!("{kb} KB"),
            None => "-".to_string(),
        };
        out.push_str(&format!(
            "{:<16} {:<10} {:<8} {:>6} {:>8}  {}\n",
            row.name,
            row.state.label(),
            row.pid,
            cpu,
            rss,
            row.last_line,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_and_blanks_an_exited_row() {
        let sample = parse_ps("  4120  12.0  184320\n").unwrap();
        assert_eq!(sample.cpu, 12.0);
        assert_eq!(sample.rss_kb, 184320);
        assert!(parse_ps("").is_none());
        assert!(parse_ps("\n").is_none());

        let rows = vec![
            NodeStatus {
                name: "perception".into(),
                state: NodeState::Running,
                pid: 4120,
                cpu_percent: Some(12.0),
                rss_kb: Some(184320),
                last_line: "frame 142".into(),
            },
            NodeStatus {
                name: "teleop".into(),
                state: NodeState::Exited(101),
                pid: 4123,
                cpu_percent: None,
                rss_kb: None,
                last_line: "panic at pico.rs:88".into(),
            },
        ];
        let table = render_table(&rows);
        assert!(table.contains("running"));
        assert!(table.contains("exit 101"));
        assert!(table.contains("180 MB"));
        assert!(table.contains('-'));
        assert!(table.contains("panic at pico.rs:88"));

        let live = sample_pid(std::process::id()).expect("ps");
        assert!(live.rss_kb > 0);
    }
}
