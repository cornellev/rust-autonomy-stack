"""Show the global occupancy grid, the planned path, and publish a clicked goal.

Click the map to arm a goal. Publish goal sends it on cev/planning/goal and
repeats at 1 Hz, because Zenoh does not keep the last sample for a late planner.
position.x is east, position.y is north. The grid is the raw lidar map; the
planner inflates obstacles on its own.

    python scripts/goal_view.py
    python scripts/goal_view.py --connect tcp/192.168.1.20:7447
    python scripts/goal_view.py --check

Needs eclipse-zenoh==1.10.2, protobuf, matplotlib, and numpy, plus the generated
cev-interfaces Python from `uvx gitman install`. On a private Wi-Fi network,
multicast scouting is enough. If the car does not appear, run
`zenohd -l tcp/0.0.0.0:7447` on it and pass --connect with the car's Wi-Fi address.
macOS also needs Local Network permission for the terminal that runs this.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
import threading
import time
from pathlib import Path

import numpy as np


GRID_KEY = "cev/sensors/lidar/occupancy_grid/global"
PATH_KEY = "cev/planning/local_path"
STATE_KEY = "cev/vehicle/state"
GOAL_KEY = "cev/planning/goal"
HEAD_M = 2.0


class State:
    def __init__(self, tolerance):
        self.lock = threading.Lock()
        self.tolerance = tolerance
        self.grid = None
        self.extent = None
        self.grid_gen = 0
        self.grid_at = None
        self.path = ([], [])
        self.reaches = True
        self.path_gen = 0
        self.path_at = None
        self.pose = None
        self.pose_gen = 0
        self.pose_at = None
        self.pending = None
        self.pending_gen = 0
        self.outside = False
        self.published = None
        self.published_gen = 0


def grid_extent(origin_x, origin_y, size_x, size_y, resolution):
    return (
        origin_x,
        origin_x + size_x * resolution,
        origin_y,
        origin_y + size_y * resolution,
    )


def in_grid(x, y, extent):
    left, right, bottom, top = extent
    return left <= x < right and bottom <= y < top


def parse_grid(data, size_x, size_y, resolution, origin_x, origin_y):
    sx = int(size_x)
    sy = int(size_y)
    res = float(resolution)
    ox = float(origin_x)
    oy = float(origin_y)
    if (
        sx <= 0
        or sy <= 0
        or not math.isfinite(res)
        or res <= 0
        or not math.isfinite(ox)
        or not math.isfinite(oy)
    ):
        raise ValueError("invalid grid meta")
    raw = data if isinstance(data, (bytes, bytearray)) else bytes(data)
    if sx * sy != len(raw):
        raise ValueError("invalid grid length")
    # Row y, column x. Matches OccupancyGrid: index = y * size_x + x.
    grid = np.frombuffer(raw, dtype=np.uint8).reshape((sy, sx)).copy()
    return grid, grid_extent(ox, oy, sx, sy, res)


def parse_path(msg):
    xs = []
    ys = []
    for point in msg.points:
        if not point.HasField("pose") or not point.pose.HasField("position"):
            raise ValueError("path point missing pose")
        x = float(point.pose.position.x)
        y = float(point.pose.position.y)
        if not (math.isfinite(x) and math.isfinite(y)):
            raise ValueError("non-finite path point")
        xs.append(x)
        ys.append(y)
    return xs, ys, bool(msg.reaches_goal)


def parse_state(msg):
    if not msg.HasField("pose") or not msg.pose.HasField("position"):
        raise ValueError("vehicle state missing pose")
    x = float(msg.pose.position.x)
    y = float(msg.pose.position.y)
    heading = float(msg.pose.heading)
    if not (math.isfinite(x) and math.isfinite(y) and math.isfinite(heading)):
        raise ValueError("non-finite vehicle state")
    return x, y, heading


def click_action(on_map, button, toolbar_mode, x, y, extent):
    if not on_map or button != 1 or toolbar_mode:
        return None
    if x is None or y is None or extent is None:
        return None
    if not (math.isfinite(x) and math.isfinite(y)):
        return None
    return float(x), float(y), not in_grid(x, y, extent)


def cost_colors():
    colors = np.ones((256, 4))
    colors[0] = (0.93, 0.93, 0.93, 1)
    ramp = np.linspace(0, 1, 252)
    colors[1:253, 0] = 1
    colors[1:253, 1] = 0.95 - 0.55 * ramp
    colors[1:253, 2] = 0.25 * (1 - ramp)
    colors[253] = (1, 0.45, 0, 1)
    colors[254] = (0, 0, 0, 1)
    colors[255] = (0.55, 0.55, 0.55, 1)
    return colors


def encode_goal(planning_pb2, x, y, tolerance):
    msg = planning_pb2.Goal()
    msg.header.stamp_ns = time.time_ns()
    msg.header.frame_id = "world"
    msg.pose.position.x = x
    msg.pose.position.y = y
    msg.pose.heading = 0.0
    msg.use_heading = False
    msg.tolerance_m = tolerance
    return msg.SerializeToString()


def _age(stamp, now):
    if stamp is None:
        return "none"
    return f"{now - stamp:.1f}s"


def _xy(point):
    if point is None:
        return "none"
    return f"{point[0]:.2f},{point[1]:.2f}"


def _check():
    grid, extent = parse_grid(bytes([0, 1, 2, 3, 4, 5]), 3, 2, 0.5, -1.0, 4.0)
    if grid.shape != (2, 3) or grid[1, 1] != 4:
        raise SystemExit(f"row-major index failed: {grid}")
    if extent != (-1.0, 0.5, 4.0, 5.0):
        raise SystemExit(f"extent failed: {extent}")
    full = grid_extent(-50.0, -50.0, 2000, 2000, 0.05)
    if full != (-50.0, 50.0, -50.0, 50.0):
        raise SystemExit(f"merceves extent failed: {full}")
    if not in_grid(-50.0, -50.0, full) or in_grid(50.0, 0.0, full):
        raise SystemExit("grid edges failed")
    if not in_grid(49.999, 49.999, full) or in_grid(-50.1, 0.0, full):
        raise SystemExit("grid edges failed")
    invalid = (
        (b"", 2, 2, 0.05, 0.0, 0.0),
        (b"\x00\x00", 2, 2, 0.05, 0.0, 0.0),
        (b"\x00", 1, 1, 0.0, 0.0, 0.0),
        (b"\x00", 1, 1, -0.1, 0.0, 0.0),
        (b"", 0, 1, 0.05, 0.0, 0.0),
        (b"\x00", 1, 1, float("nan"), 0.0, 0.0),
        (b"\x00", 1, 1, 0.05, float("nan"), 0.0),
    )
    for case in invalid:
        try:
            parse_grid(*case)
        except ValueError:
            continue
        raise SystemExit(f"accepted invalid grid: {case[1:]}")
    colors = cost_colors()
    if colors.shape != (256, 4) or not np.array_equal(colors[254], (0, 0, 0, 1)):
        raise SystemExit("lethal color failed")
    if np.allclose(colors[254], colors[255]) or np.allclose(colors[0], colors[255]):
        raise SystemExit("unknown color collides with free or lethal")
    if click_action(False, 1, "", 1.0, 1.0, full) is not None:
        raise SystemExit("off-map click was accepted")
    if click_action(True, 3, "", 1.0, 1.0, full) is not None:
        raise SystemExit("right click was accepted")
    if click_action(True, 1, "zoom rect", 1.0, 1.0, full) is not None:
        raise SystemExit("toolbar click was accepted")
    if click_action(True, 1, "", 1.0, 1.0, None) is not None:
        raise SystemExit("click before a grid was accepted")
    if click_action(True, 1, "", float("nan"), 1.0, full) is not None:
        raise SystemExit("non-finite click was accepted")
    inside = click_action(True, 1, "", 1.0, 2.0, full)
    if inside != (1.0, 2.0, False):
        raise SystemExit(f"inside click failed: {inside}")
    outside = click_action(True, 1, "", 60.0, 0.0, full)
    if outside != (60.0, 0.0, True):
        raise SystemExit(f"outside click failed: {outside}")


def _protos():
    root = Path(__file__).resolve().parents[1]
    sys.path.insert(0, str(root / "repos" / "cev-interfaces" / "gen" / "python"))
    from cev.interfaces.v1 import lidar_pb2, planning_pb2

    return lidar_pb2, planning_pb2


def _payload(sample):
    return bytes(sample.payload.to_bytes())


def mount(state, wake):
    import matplotlib.pyplot as plt
    from matplotlib.colors import ListedColormap, NoNorm
    from matplotlib.widgets import Button

    # NoNorm keeps the uint8 cell value as a colormap index, so 254 and 255 stay distinct.
    cmap = ListedColormap(cost_colors())
    fig, ax = plt.subplots(figsize=(8, 8))
    fig.subplots_adjust(bottom=0.16, top=0.90)
    fig.canvas.manager.set_window_title("cev goal")
    ax.set_autoscale_on(False)
    ax.set_aspect("equal", adjustable="box")
    ax.set_xlabel("east (m)")
    ax.set_ylabel("north (m)")
    path_line, = ax.plot([], [], color="#1f4e9b", lw=1.5, zorder=2)
    pending_mark, = ax.plot([], [], "o", ms=9, mfc="none", mec="#2e9e2e", mew=1.5, zorder=3)
    published_mark, = ax.plot([], [], "*", ms=14, color="#c01c1c", zorder=4)
    car_mark, = ax.plot([], [], "o", ms=7, color="#111111", zorder=5)
    car_head, = ax.plot([], [], color="#111111", lw=1.5, zorder=5)
    status = ax.text(
        0.01,
        0.99,
        "waiting for occupancy grid",
        transform=ax.transAxes,
        va="top",
        ha="left",
        fontsize=8,
        zorder=6,
        bbox={"boxstyle": "round,pad=0.25", "fc": "white", "ec": "none", "alpha": 0.9},
    )
    button_ax = fig.add_axes([0.35, 0.03, 0.30, 0.06])
    button = Button(button_ax, "Publish goal")
    # A full redraw of a 2000x2000 grid is about 100 ms. These stay out of that
    # draw and are blitted on top, so pose updates do not redraw the map.
    dynamic = [path_line, pending_mark, published_mark, car_mark, car_head, status]
    for artist in dynamic:
        artist.set_animated(True)
    image = {"artist": None, "extent": None}
    drawn = {"grid": -1, "path": -1, "pose": -1, "pending": -1, "published": -1}
    background = {"region": None, "view": None}
    busy = {"on": False}

    def on_click(event):
        toolbar = getattr(fig.canvas, "toolbar", None)
        mode = getattr(toolbar, "mode", "") if toolbar is not None else ""
        with state.lock:
            action = click_action(event.inaxes is ax, event.button, mode, event.xdata, event.ydata, state.extent)
            if action is None:
                return
            x, y, outside = action
            state.pending = (x, y)
            state.pending_gen += 1
            state.outside = outside
        note = " outside grid" if outside else ""
        print(f"pending {x:.3f}, {y:.3f}{note}", flush=True)

    def on_publish(_event):
        with state.lock:
            if state.pending is None:
                goal = None
            else:
                state.published = state.pending
                state.published_gen += 1
                goal = state.published
        if goal is None:
            print("click the map before publishing", flush=True)
            return
        wake.set()
        print(f"publishing {goal[0]:.3f}, {goal[1]:.3f}", flush=True)

    def _point(artist, point):
        if point is None:
            artist.set_data([], [])
        else:
            artist.set_data([point[0]], [point[1]])

    def paint():
        fig.canvas.restore_region(background["region"])
        for artist in dynamic:
            ax.draw_artist(artist)
        fig.canvas.blit(ax.bbox)

    def capture():
        fig.canvas.draw()
        background["region"] = fig.canvas.copy_from_bbox(ax.bbox)
        background["view"] = ax._get_view()

    def tick():
        # canvas.draw() can pump events, which would otherwise re-enter this timer.
        if busy["on"]:
            return
        busy["on"] = True
        try:
            _tick()
        finally:
            busy["on"] = False

    def _tick():
        with state.lock:
            grid = state.grid
            extent = state.extent
            grid_gen = state.grid_gen
            grid_at = state.grid_at
            path = state.path
            reaches = state.reaches
            path_gen = state.path_gen
            path_at = state.path_at
            pose = state.pose
            pose_gen = state.pose_gen
            pose_at = state.pose_at
            pending = state.pending
            pending_gen = state.pending_gen
            outside = state.outside
            published = state.published
            published_gen = state.published_gen
        grid_changed = False
        overlay_changed = False
        if grid is not None and grid_gen != drawn["grid"]:
            if image["artist"] is None:
                image["artist"] = ax.imshow(
                    grid,
                    origin="lower",
                    extent=extent,
                    cmap=cmap,
                    norm=NoNorm(),
                    interpolation="nearest",
                    zorder=0,
                )
                ax.set_xlim(extent[0], extent[1])
                ax.set_ylim(extent[2], extent[3])
            else:
                image["artist"].set_data(grid)
                if extent != image["extent"]:
                    image["artist"].set_extent(extent)
            image["extent"] = extent
            drawn["grid"] = grid_gen
            grid_changed = True
        if path_gen != drawn["path"]:
            path_line.set_data(path[0], path[1])
            path_line.set_linestyle("-" if reaches else "--")
            drawn["path"] = path_gen
            overlay_changed = True
        if pose_gen != drawn["pose"]:
            if pose is None:
                car_mark.set_data([], [])
                car_head.set_data([], [])
            else:
                x, y, heading = pose
                car_mark.set_data([x], [y])
                car_head.set_data(
                    [x, x + HEAD_M * math.cos(heading)],
                    [y, y + HEAD_M * math.sin(heading)],
                )
            drawn["pose"] = pose_gen
            overlay_changed = True
        if pending_gen != drawn["pending"]:
            _point(pending_mark, pending)
            drawn["pending"] = pending_gen
            overlay_changed = True
        if published_gen != drawn["published"]:
            _point(published_mark, published)
            drawn["published"] = published_gen
            overlay_changed = True
        now = time.monotonic()
        text = (
            f"grid {_age(grid_at, now)}  path {_age(path_at, now)}  pose {_age(pose_at, now)}"
            f"\npending {_xy(pending)}"
        )
        if outside:
            text += " (outside grid)"
        text += f"  published {_xy(published)}"
        status_changed = text != status.get_text()
        if status_changed:
            status.set_text(text)
        view = ax._get_view()
        if grid_changed or background["region"] is None or view != background["view"]:
            capture()
            paint()
        elif overlay_changed or status_changed:
            paint()

    fig.canvas.mpl_connect("button_press_event", on_click)
    button.on_clicked(on_publish)
    # The timer and button vanish if nothing keeps them alive.
    timer = fig.canvas.new_timer(interval=100)
    timer.add_callback(tick)
    timer.start()
    fig._cev_timer = timer
    fig._cev_tick = tick
    fig._cev_button = button
    return fig


def run(args):
    try:
        import zenoh
    except ImportError as error:
        raise SystemExit("Install eclipse-zenoh==1.10.2") from error
    try:
        from google.protobuf.message import DecodeError

        lidar_pb2, planning_pb2 = _protos()
    except ImportError as error:
        raise SystemExit("Generate cev-interfaces Python, and install protobuf") from error

    state = State(args.tolerance)
    wake = threading.Event()
    stop = threading.Event()

    def reject(kind, error):
        print(f"ignored {kind}: {error}", file=sys.stderr)

    def on_grid(sample):
        try:
            msg = lidar_pb2.OccupancyGrid()
            msg.ParseFromString(_payload(sample))
            grid, extent = parse_grid(
                msg.data, msg.size_x, msg.size_y, msg.resolution_m, msg.origin_x, msg.origin_y
            )
        except (DecodeError, ValueError, TypeError) as error:
            reject("grid", error)
            return
        with state.lock:
            state.grid = grid
            state.extent = extent
            state.grid_gen += 1
            state.grid_at = time.monotonic()

    def on_path(sample):
        try:
            msg = planning_pb2.Path()
            msg.ParseFromString(_payload(sample))
            xs, ys, reaches = parse_path(msg)
        except (DecodeError, ValueError, TypeError) as error:
            reject("path", error)
            return
        with state.lock:
            state.path = (xs, ys)
            state.reaches = reaches
            state.path_gen += 1
            state.path_at = time.monotonic()

    def on_state(sample):
        try:
            msg = planning_pb2.VehicleState()
            msg.ParseFromString(_payload(sample))
            pose = parse_state(msg)
        except (DecodeError, ValueError, TypeError) as error:
            reject("vehicle state", error)
            return
        with state.lock:
            state.pose = pose
            state.pose_gen += 1
            state.pose_at = time.monotonic()

    def publish_loop(pub):
        # A single put is missed if the planner starts late. Repeat the last goal.
        while not stop.is_set():
            wake.wait(1.0)
            wake.clear()
            if stop.is_set():
                return
            with state.lock:
                goal = state.published
                tolerance = state.tolerance
            if goal is None:
                continue
            try:
                pub.put(encode_goal(planning_pb2, goal[0], goal[1], tolerance))
            except Exception as error:
                print(f"goal publish failed: {error}", file=sys.stderr)

    cfg = zenoh.Config()
    if args.connect:
        cfg.insert_json5("connect/endpoints", json.dumps([args.connect]))
        print(f"connecting to {args.connect}", flush=True)
    with zenoh.open(cfg) as session:
        # This list is what keeps the subscribers alive for the session.
        subs = [
            session.declare_subscriber(GRID_KEY, on_grid),
            session.declare_subscriber(PATH_KEY, on_path),
            session.declare_subscriber(STATE_KEY, on_state),
        ]
        pub = session.declare_publisher(GOAL_KEY)
        thread = threading.Thread(target=publish_loop, args=(pub,), daemon=True)
        thread.start()
        print(f"waiting for {GRID_KEY}", flush=True)
        try:
            import matplotlib.pyplot as plt

            fig = mount(state, wake)

            def on_close(_event):
                stop.set()
                wake.set()
                fig._cev_timer.stop()

            fig.canvas.mpl_connect("close_event", on_close)
            plt.show()
        except ImportError as error:
            raise SystemExit("Install matplotlib") from error
        finally:
            stop.set()
            wake.set()
            thread.join(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tolerance", type=float, default=1.0, help="goal arrival radius in meters")
    parser.add_argument("--connect", default="", help="Zenoh endpoint, e.g. tcp/192.168.1.20:7447")
    parser.add_argument("--check", action="store_true", help="run the offline checks and exit")
    args = parser.parse_args()
    if args.check:
        _check()
        return 0
    if args.tolerance <= 0 or not math.isfinite(args.tolerance):
        raise SystemExit("tolerance must be positive")
    run(args)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except KeyboardInterrupt:
        raise SystemExit(0)
