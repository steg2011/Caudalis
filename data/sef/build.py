#!/usr/bin/env python3
"""Makes the road version of the South Eastern Freeway from `sources/` (spec 030).

    build.py          writes road.conf, places.csv, static-signs.csv, and what the lab needs in deploy/lab
    build.py --check  says whether they are up to date, and changes nothing
"""

import csv
import io
import json
import math
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
LAB = HERE.parent.parent / "deploy" / "lab"
END_M = 73_740  # Where the freeway ends (A2).
LANES, STEP = 3, 20  # A7
OUT, IN, APPROACH = "sef-outbound", "sef-inbound", "sef-outbound-approach"
NORMAL = {OUT: 100, IN: 90, APPROACH: 60}  # A6

# Variable speed signs that stand side by side, the left one first (A4).
PAIRS = [
    ("053", "054"), ("055", "056"), ("059", "060"), ("067", "068"), ("069", "070"), ("073", "074"),
    ("075", "076"), ("195", "196"), ("193", "194"), ("177", "178"), ("175", "176"), ("173", "174"),
    ("159", "160"), ("157", "158"), ("155", "156"), ("153", "154"), ("151", "152"),
]
RAMPS = {("VSS", "170"), ("LUMS", "070"), ("LUMS", "177")}  # A11
MESSAGE_SIGNS_KM = range(1, 14, 2)  # A8
CRAFERS_M = 8_000  # Inbound signs further out are on fp3 (A10).

EAST, NORTH = 111_320 * math.cos(math.radians(35)), 110_950


def features(name):
    return json.loads((HERE / "sources" / name).read_text(encoding="utf-8"))["features"]


def rows(name):
    with open(HERE / "sources" / name, encoding="utf-8", newline="") as file:
        return list(csv.DictReader(file))


def carriageways():
    """The sections of each carriageway: start and end in km, limit, points in metres."""
    sides = {"L": [], "R": []}
    for feature in features("centreline.geojson"):
        p = feature["properties"]
        points = [(x * EAST, y * NORTH) for line in feature["geometry"]["coordinates"] for x, y in line]
        section = (p["start_rrd"], p["end_rrd"], p["speed_limit"], points)
        for side in sides:
            # U is a stretch without a median, which belongs to both.
            if p["side"] in (side, "U"):
                sides[side].append(section)
    return {side: sorted(sections) for side, sections in sides.items()}


ROAD = carriageways()


def place(longitude, latitude, side):
    """How far a point is from a carriageway, its running distance there and the published limit."""
    x, y = longitude * EAST, latitude * NORTH
    best = (math.inf, 0, 0)
    for start, end, limit, points in ROAD[side]:
        pieces = [(a, b, math.dist(a, b)) for a, b in zip(points, points[1:]) if a != b]
        total, run = sum(length for _, _, length in pieces), 0.0
        for a, b, length in pieces:
            t = ((x - a[0]) * (b[0] - a[0]) + (y - a[1]) * (b[1] - a[1])) / length**2
            t = max(0.0, min(1.0, t))
            off = math.dist((x, y), (a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])))
            if off < best[0]:
                running = start + (end - start) * (run + t * length) / total
                best = (off, round(running * 1_000), limit)
            run += length
    return best


def nearest(point):
    """The side it stands at, its running distance and the published limit."""
    found = {side: place(*point, side) for side in ROAD}
    side = min(found, key=lambda s: found[s][0])
    return side, found[side][1], found[side][2]


def position(corridor, running_m):
    return END_M - running_m if corridor == IN else running_m


class Road:
    def __init__(self):
        self.gantries = {OUT: [], IN: [], APPROACH: []}
        self.stations = {OUT: [], IN: []}
        self.wired = {"fp1": [], "fp2": [], "fp3": []}
        self.shows = {}  # What each sign shows when nothing is wrong, as fp-agent.conf says it.
        self.places = []

    def wire(self, corridor, running_m, devices):
        field = "fp1" if corridor != IN else "fp2" if running_m < CRAFERS_M else "fp3"
        self.wired[field] += devices

    def gantry(self, corridor, running_m, signs, limit=0):
        self.gantries[corridor].append((position(corridor, running_m), signs))
        self.wire(corridor, running_m, [device for _, device in signs])
        for kind, device in signs:
            kmh = min(limit, NORMAL[corridor])
            idle = {"speed": f"speed {kmh} {kmh - STEP}", "message": 'message ""'}
            self.shows[device] = idle.get(kind, "lane open")

    def note(self, site, corridor="", at="", limit="", aadt="", devices=(), left_out=""):
        self.places.append([site, corridor, at, limit, aadt, " ".join(devices), left_out])


def signs(road):
    sites = {}
    for feature in features("signs.geojson"):
        p = feature["properties"]
        key = (p["ins_type"], p["installation_no"])
        if key in sites:
            sys.exit(f"{key} is there twice")
        sites[key] = (feature["geometry"]["coordinates"], p["location_comments"] or "")
    second = {right: left for left, right in PAIRS}
    pairs = dict(PAIRS)
    for (kind, number), (point, comment) in sorted(sites.items()):
        site = f"{kind} {number}"
        if (kind, number) in RAMPS:
            road.note(site, left_out="on a ramp")
            continue
        left = second.get(number, number) if kind == "VSS" else number
        side, running_m, limit = nearest(sites[kind, left][0])
        corridor = IN if side == "R" else OUT if running_m >= 770 else APPROACH
        if kind == "VSS":
            both = [left, pairs[left]] if left in pairs else [left]
            devices = ["-".join(["VSS", *both])]
            if number == left:
                road.gantry(corridor, running_m, [("speed", devices[0])], limit)
        elif kind == "LUMS":
            count = re.search(r"(\d) Signs?\b", comment)
            count = int(count[1]) if count else LANES
            lanes = range(LANES - count + 1, LANES + 1)
            devices = [f"LUMS-{number}-{lane}" for lane in lanes]
            road.gantry(corridor, running_m, [(f"lane {n}", d) for n, d in zip(lanes, devices)])
        else:
            sys.exit(f"{site}: no such kind of sign is known")
        road.note(site, corridor, position(corridor, running_m), limit, devices=devices)


def detectors(road):
    volumes = [f["properties"] for f in features("traffic.geojson")]
    for row in rows("bluetooth.csv"):
        point = float(row["Longitude"]), float(row["Latitude"])
        devices = []
        for side, corridor, suffix in (("L", OUT, "OUT"), ("R", IN, "IN")):
            _, running_m, limit = place(*point, side)
            device = f"BT-{row['Id']}-{suffix}"
            road.stations[corridor].append((position(corridor, running_m), device))
            road.wire(corridor, running_m, [device])
            devices.append(device)
        # Of both directions together, which is how it is published.
        (aadt,) = [
            v["tesecn_volume"]
            for v in volumes
            if v["tesecn_start_rrd"] * 1_000 <= running_m < v["tesecn_end_rrd"] * 1_000
        ]
        road.note(f"BT {row['Id']}", "both", aadt=aadt, devices=devices)


def static_signs():
    found = []
    for row in rows("steep-descent.csv"):
        point = float(row["LONG"]), float(row["LAT"])
        found.append((*nearest(point), "steep descent", " ".join(row["SignName"].split())))
    for feature in features("speed-signs.geojson"):
        p = feature["properties"]
        text = " ".join((p["message"] or "not given").split())
        found.append((*nearest(feature["geometry"]["coordinates"]), p["signcode"], text))
    lines = []
    for side, running_m, _, kind, text in found:
        corridor = IN if side == "R" else OUT
        lines.append([corridor, position(corridor, running_m), running_m, kind, text])
    return sorted(lines)


def road_conf(road, fields, version, title):
    known = {device for field in fields for device in road.wired[field]} | {"SYNTH-CANARY"}
    lines = [
        f"# {title}",
        "# Made by data/sef/build.py: do not edit. Contains data of the Department for Infrastructure and",
        "# Transport, South Australia, under CC BY. See data/sef/NOTICE.md. For simulation only.",
        "# Whatever is called SYNTH- is made up, and so are the lanes and the cabinets (spec 030).",
        f"version {version}",
    ]
    for corridor, gantries in road.gantries.items():
        lines += ["", f"corridor {corridor} {NORMAL[corridor]} {STEP} {LANES}"]
        for at, signs in sorted(gantries):
            signs = [f"{kind} {device}" for kind, device in signs if device in known]
            if signs:
                lines.append(f"gantry {corridor} {at} {' '.join(signs)}")
        for at, device in sorted(road.stations.get(corridor, [])):
            if device in known:
                lines.append(f"station {corridor} {at} {device}")
    lines += ["", "canary SYNTH-CANARY", ""]
    for field in fields:
        devices = [*road.wired[field], *(["SYNTH-CANARY"] if field == "fp1" else [])]
        lines.append(f"field-processor {field} {' '.join(devices)}")
    return "\n".join(lines) + "\n"


def cabinet_conf(road, field):
    signs = [device for device in road.wired[field] if device in road.shows]
    shows = dict(road.shows)
    if field == "fp1":
        signs.append("SYNTH-CANARY")
        shows["SYNTH-CANARY"] = 'message ""'
    lines = [
        f"# {field} of the lab. See deploy/config/fp-agent.conf for an explanation.",
        "# Made by data/sef/build.py: do not edit.",
        f"field-processor {field}",
        "state /var/lib/caudalis-fp-agent/state",
        "site a a1:4222 a2:4222",
        "site b b1:4222 b2:4222",
        "cabinet-bus 127.0.0.1:4222",
        f"driver sample {' '.join(signs)}",
        *(f"device {sign} {shows[sign]}" for sign in signs),
        "tls /tls/field/ca.pem /tls/field/certificate.pem /tls/field/key.pem",
        "cabinet-tls /tls/agent/ca.pem /tls/agent/certificate.pem /tls/agent/key.pem",
    ]
    driver = f"# Made by data/sef/build.py: do not edit.\nCAUDALIS_DEVICES={','.join(signs)}\n"
    return {LAB / f"{field}.conf": "\n".join(lines) + "\n", LAB / f"{field}.env": driver}


def table(header, lines):
    text = io.StringIO()
    writer = csv.writer(text, lineterminator="\n")
    writer.writerow(header)
    writer.writerows(lines)
    return text.getvalue()


def build():
    road = Road()
    signs(road)
    detectors(road)
    for corridor, name in ((OUT, "OUT"), (IN, "IN")):
        for number, km in enumerate(MESSAGE_SIGNS_KM, 1):
            road.gantry(corridor, km * 1_000, [("message", f"SYNTH-VMS-{name}-{number:02}")])
    header = ["site", "corridor", "position_m", "limit_kmh", "aadt", "devices", "left_out"]
    static_header = ["corridor", "position_m", "running_m", "kind", "text"]
    everything = ["fp1", "fp2", "fp3"]
    without = "The road of the lab: the South Eastern Freeway without the inbound signs east of Crafers."
    grown = "The road of the lab with the signs that fp3 drives. deploy/README.md says how to add them."
    files = {
        HERE / "road.conf": road_conf(road, everything, 1, "The South Eastern Freeway."),
        HERE / "places.csv": table(header, road.places),
        HERE / "static-signs.csv": table(static_header, static_signs()),
        LAB / "road.conf": road_conf(road, everything[:2], 1, without),
        LAB / "road-2.conf": road_conf(road, everything, 2, grown),
    }
    for field in everything:
        files |= cabinet_conf(road, field)
    return files


def main():
    stale = []
    for path, text in build().items():
        if sys.argv[1:] == ["--check"]:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(path.name)
        else:
            path.write_text(text, encoding="utf-8")
    if stale:
        sys.exit(f"out of date, run data/sef/build.py: {', '.join(stale)}")


if __name__ == "__main__":
    main()
