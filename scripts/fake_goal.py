"""Publish a goal straight ahead of the first pose.

The goal is a protobuf Goal on cev/planning/goal. position.x is east, position.y
is north. It is re-sent at 1 Hz because Zenoh does not keep the last sample
for a late planner. Speed lives on the planner's path, not on this script.

    python scripts/fake_goal.py
    python scripts/fake_goal.py --distance 10 --arrive-radius 1
"""

from __future__ import annotations

import argparse
import math
import sys
import threading
import time
from pathlib import Path


POSE_KEY = "cev/localization/pose"
GOAL_KEY = "cev/planning/goal"


def goal_ahead(x, y, heading, distance):
    return x + distance * math.cos(heading), y + distance * math.sin(heading)


def _check():
    gx, gy = goal_ahead(0.0, 0.0, 0.0, 10.0)
    if abs(gx - 10.0) > 1e-9 or abs(gy) > 1e-9:
        raise SystemExit(f"goal ahead of +x failed: {gx}, {gy}")
    gx, gy = goal_ahead(1.0, 2.0, math.pi / 2, 4.0)
    if abs(gx - 1.0) > 1e-9 or abs(gy - 6.0) > 1e-9:
        raise SystemExit(f"goal ahead of +y failed: {gx}, {gy}")


def _protos():
    root = Path(__file__).resolve().parents[1]
    sys.path.insert(0, str(root / "repos" / "cev-interfaces" / "gen" / "python"))
    from cev.interfaces.v1 import localization_pb2, planning_pb2

    return localization_pb2, planning_pb2


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--distance", type=float, default=10.0)
    parser.add_argument("--speed", type=float, default=0.8, help="unused; the path carries speed")
    parser.add_argument("--arrive-radius", type=float, default=1.0)
    parser.add_argument("--check", action="store_true", help="run the goal math check and exit")
    args = parser.parse_args()
    if args.distance <= 0 or args.arrive_radius <= 0 or not math.isfinite(args.speed):
        raise SystemExit("distance and arrive-radius must be positive, and speed must be finite")
    if args.check:
        _check()
        return 0

    try:
        import zenoh
    except ImportError as error:
        raise SystemExit("Install eclipse-zenoh==1.10.1") from error
    try:
        localization_pb2, planning_pb2 = _protos()
    except ImportError as error:
        raise SystemExit("Generate cev-interfaces Python, and install protobuf") from error

    pose = {"value": None}
    lock = threading.Lock()

    def on_pose(sample):
        try:
            msg = localization_pb2.Pose2Stamped()
            msg.ParseFromString(bytes(sample.payload.to_bytes()))
            x = float(msg.pose.position.x)
            y = float(msg.pose.position.y)
            heading = float(msg.pose.heading)
            if not (math.isfinite(x) and math.isfinite(y) and math.isfinite(heading)):
                raise ValueError("non-finite pose")
        except (ValueError, TypeError) as error:
            print(f"ignored pose: {error}", file=sys.stderr)
            return
        with lock:
            pose["value"] = (x, y, heading)

    with zenoh.open(zenoh.Config()) as session:
        session.declare_subscriber(POSE_KEY, on_pose)
        goal_pub = session.declare_publisher(GOAL_KEY)
        goal = None
        arrived = False
        print(f"waiting for {POSE_KEY}", flush=True)
        while True:
            with lock:
                current = pose["value"]
            if goal is None:
                if current is None:
                    time.sleep(0.05)
                    continue
                goal = goal_ahead(*current[:2], current[2], args.distance)
                print(f"goal {goal[0]:.3f}, {goal[1]:.3f}", flush=True)
            x, y, heading = current
            if not arrived and math.hypot(goal[0] - x, goal[1] - y) <= args.arrive_radius:
                arrived = True
                print("arrived", flush=True)
            msg = planning_pb2.Goal()
            msg.pose.position.x = goal[0]
            msg.pose.position.y = goal[1]
            msg.pose.heading = heading
            msg.tolerance_m = args.arrive_radius
            goal_pub.put(msg.SerializeToString())
            time.sleep(1.0)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except KeyboardInterrupt:
        raise SystemExit(0)
