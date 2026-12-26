#!/usr/bin/env python3
"""Makes the road version of the South Eastern Freeway from `sources/` (spec 030).

    build.py          writes road.conf, places.csv, static-signs.csv, map.geojson, and what the lab needs in
                      deploy/lab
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
STEP = 20  # A7
OUT, IN = "sef-outbound", "sef-inbound"
MAX_DISTANCE_M = 5_000  # Provisional (spec 031, A5).
GROUP_WITHIN_M = 100  # Speed signs this near to each other act together (spec 036, A5).

# How many lanes there are from each running distance on, in the direction of travel, and the side on which they begin
# or end. Spec 036 (A3) says where each comes from. The one at 7,945 is provisional.
LANES = {
    OUT: [(0, 3, ""), (7_945, 2, "left"), (8_599, 3, "left"), (8_979, 2, "left"), (70_830, 1, "left"), (72_800, 2, "left")],
    IN: [(73_740, 2, ""), (72_800, 1, "left"), (70_830, 2, "left"), (9_049, 3, "left")],
}

# Where the segments of the freeway end: the middle of the ramps of each interchange in the State Maintained Roads, as
# running distance (spec 036, A10).
ROAD_NAME = ("M1", "South Eastern Freeway")
INTERCHANGES = [
    (0, "Glen Osmond"), (2_201, "Mount Osmond"), (6_774, "Measdays"), (8_016, "Crafers"), (9_336, "Stirling"),
    (13_813, "Bridgewater"), (16_756, "Verdun"), (25_420, "Mount Barker"), (29_227, "Bald Hills Road"),
    (46_260, "Callington"), (54_935, "Monarto South"), (63_760, "Murray Bridge"), (69_986, "Swanport"),
    (END_M, "Princes Highway"),
]

# Variable speed signs that stand side by side, the left one first. The other may be nearer to the wrong carriageway.
PAIRS = [
    ("053", "054"), ("055", "056"), ("059", "060"), ("067", "068"), ("069", "070"), ("073", "074"),
    ("075", "076"), ("195", "196"), ("193", "194"), ("177", "178"), ("175", "176"), ("173", "174"),
    ("159", "160"), ("157", "158"), ("155", "156"), ("153", "154"), ("151", "152"),
]
LEFT_OF = {f"VSS-{right}": f"VSS-{left}" for left, right in PAIRS}
# The ramps onto the freeway: name, road number and the corridor they join. Three have signs (specs 031 and 032).
RAMPS = {
    "sef-mount-osmond-ramp-outbound": ("04586", OUT),
    "sef-measdays-ramp-outbound": ("04591", OUT),
    "sef-crafers-ramp-outbound": ("04522", OUT),
    "sef-stirling-ramp-outbound": ("04532", OUT),
    "sef-bridgewater-ramp-outbound": ("04542", OUT),
    "sef-bridgewater-ramp-inbound": ("04544", IN),
    "sef-stirling-ramp-inbound": ("04534", IN),
    "sef-crafers-ramp-inbound": ("04524", IN),
    "sef-mount-osmond-ramp-inbound": ("04588", IN),
}
# The ramps off the freeway: road number, name, and the corridor they leave (spec 037, A2).
EXITS = [
    ("04585", "Mount Osmond", OUT), ("04521", "Crafers", OUT), ("04531", "Stirling", OUT), ("04541", "Bridgewater", OUT),
    ("04505", "Verdun", OUT), ("04551", "Mount Barker", OUT), ("04555", "Bald Hills Road", OUT),
    ("04561", "Callington", OUT), ("04565", "Monarto South", OUT), ("04571", "Murray Bridge", OUT),
    ("04581", "Swanport", OUT), ("04583", "Swanport", IN), ("04567", "Monarto South", IN), ("04563", "Callington", IN),
    ("04557", "Bald Hills Road", IN), ("04553", "Mount Barker", IN), ("04543", "Bridgewater", IN),
    ("04533", "Stirling", IN), ("04523", "Crafers", IN), ("04592", "Measdays", IN), ("04587", "Mount Osmond", IN),
]
ON_RAMPS = {
    ("LUMS", "070"): "sef-crafers-ramp-outbound",
    ("VSS", "170"): "sef-crafers-ramp-inbound",
    ("LUMS", "177"): "sef-stirling-ramp-inbound",
}
TRUCKS = "60 All Trucks and Buses"
MESSAGE_SIGNS_KM = range(1, 14, 2)  # A8
CRAFERS_M = 8_000  # Inbound signs further out are on fp3 (A10).

EAST, NORTH = 111_320 * math.cos(math.radians(35)), 110_950


def features(name):
    return json.loads((HERE / "sources" / name).read_text(encoding="utf-8"))["features"]


def rows(name):
    with open(HERE / "sources" / name, encoding="utf-8", newline="") as file:
        return list(csv.DictReader(file))


def carriageways():
    """The sections of each carriageway and ramp: start and end in km, limit, points in metres."""
    sides = {"L": [], "R": [], **{ramp: [] for ramp in RAMPS}}
    ramps = {number: ramp for ramp, (number, _) in RAMPS.items()}
    for feature in features("centreline.geojson") + features("ramps.geojson"):
        p = feature["properties"]
        ramp = ramps.get(p["crrs_road_no"])
        points = [(x * EAST, y * NORTH) for line in feature["geometry"]["coordinates"] for x, y in line]
        section = (p["start_rrd"], p["end_rrd"], p["speed_limit"], points)
        # U is a stretch without a median, which belongs to both sides. The distance along a ramp
        # begins at the cross road, so L is the side towards the freeway.
        for side in [ramp] if ramp else ["L", "R"]:
            if p["side"] in ("L" if ramp else side, "U"):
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
    found = {side: place(*point, side) for side in "LR"}
    side = min(found, key=lambda s: found[s][0])
    return side, found[side][1], found[side][2]


def position(corridor, running_m):
    return END_M - running_m if corridor == IN else running_m


def limits(corridor):
    """The published limits in the direction of travel, each with the position from which it holds."""
    sections = ROAD[{OUT: "L", IN: "R"}.get(corridor, corridor)]
    ends = sorted({round(km * 1_000) for start, end, *_ in sections for km in (start, end)})
    found = []
    for start, end in zip(ends, ends[1:]):
        middle = (start + end) / 2_000
        # Where two sections overlap, the lower one.
        kmh = min(limit for a, b, limit, _ in sections if a <= middle <= b)
        found.append((position(corridor, end if corridor == IN else start), kmh))
    found.sort()
    return [one for before, one in zip([(0, 0), *found], found) if before[1] != one[1]]


def limit_at(corridor, at):
    return [kmh for start, kmh in limits(corridor) if start <= at][-1]


def lanes_at(corridor, at):
    found = [count for running_m, count, _ in LANES.get(corridor, [(0, 1, "")]) if position(corridor, running_m) <= at]
    return found[-1]


def joins(ramp):
    """How long a ramp is, and where on the freeway its traffic is once it has joined."""
    onto = RAMPS[ramp][1]
    _, end, _, points = ROAD[ramp][-1]
    x, y = points[-1]
    off, running_m, _ = place(x / EAST, y / NORTH, "R" if onto == IN else "L")
    if off > 1:
        sys.exit(f"{ramp} ends {off:.0f} m from the freeway")
    return round(end * 1_000), onto, position(onto, running_m)


def exits(corridor):
    """Where each ramp off a carriageway begins, in the direction of travel, with its name."""
    found = {}
    sections = [(f["properties"], f["geometry"]["coordinates"]) for f in features("exits.geojson")]
    for number, name, leaves in EXITS:
        if leaves != corridor:
            continue
        # The distance along a ramp begins at the freeway, in the direction of travel.
        first = min((s for s in sections if s[0]["crrs_road_no"] == number), key=lambda s: s[0]["start_rrd"])
        off, running_m, _ = place(*first[1][0][0], "R" if corridor == IN else "L")
        if off > 1:
            sys.exit(f"the exit {name} of {corridor} begins {off:.0f} m from it")
        found[position(corridor, running_m)] = name
    return dict(sorted(found.items()))


class Road:
    def __init__(self):
        self.gantries = {OUT: [], IN: [], **{ramp: [] for ramp in RAMPS}}
        self.stations = {OUT: [], IN: []}
        self.wired = {"fp1": [], "fp2": [], "fp3": []}
        self.shows = {}  # What each sign shows when nothing is wrong, as fp-agent.conf says it.
        self.usual = {}  # The limit of each when nothing is wrong.
        self.places = []

    def wire(self, corridor, running_m, devices):
        if corridor in RAMPS:
            _, corridor, at = joins(corridor)
            running_m = END_M - at
        field = "fp1" if corridor == OUT else "fp2" if running_m < CRAFERS_M else "fp3"
        self.wired[field] += devices

    def gantry(self, corridor, running_m, signs):
        at = position(corridor, running_m)
        self.gantries[corridor].append((at, signs))
        self.wire(corridor, running_m, [device for _, device in signs])
        for kind, device in signs:
            kmh = limit_at(corridor, at)
            # Two signs of a pair show the same: the lower one (spec 036, A7).
            if device in LEFT_OF:
                left = self.usual[LEFT_OF[device]]
                kmh = min(kmh, left)
                self.show(LEFT_OF[device], "speed", kmh)
            self.show(device, kind, kmh)

    def show(self, device, kind, kmh):
        self.usual[device] = kmh
        idle = {"speed": f"speed {kmh} {kmh - STEP}", "message": 'message ""', "lane": f"lane {kmh}"}
        self.shows[device] = idle[kind.split()[0]]

    def note(self, site, corridor, at="", limit="", aadt="", devices=()):
        self.places.append([site, corridor, at, limit, aadt, " ".join(devices)])


def signs(road):
    sites = {}
    for feature in features("signs.geojson"):
        p = feature["properties"]
        key = (p["ins_type"], p["installation_no"])
        if key in sites:
            sys.exit(f"{key} is there twice")
        sites[key] = (feature["geometry"]["coordinates"], p["location_comments"] or "")
    second = {right: left for left, right in PAIRS}
    # The right one of a pair after the left one.
    for (kind, number), (point, comment) in sorted(sites.items(), key=lambda s: (f"{s[0][0]}-{s[0][1]}" in LEFT_OF, s[0])):
        site = f"{kind} {number}"
        left = second.get(number, number) if kind == "VSS" else number
        corridor = ON_RAMPS.get((kind, number))
        if corridor:
            _, running_m, limit = place(*point, corridor)
        else:
            side, running_m, limit = nearest(sites[kind, left][0])
            corridor = IN if side == "R" else OUT
        lanes_here = lanes_at(corridor, position(corridor, running_m))
        if kind == "VSS":
            devices = [f"VSS-{number}"]
            if number != left:
                # Where it stands itself, along the carriageway of the one on the left.
                _, running_m, limit = place(*point, "R" if corridor == IN else "L")
            road.gantry(corridor, running_m, [("speed", devices[0])])
        elif kind == "LUMS":
            count = re.search(r"(\d) Signs?\b", comment)
            if count and int(count[1]) != lanes_here:
                sys.exit(f"{site}: {count[1]} signs over {lanes_here} lanes")
            lanes = range(1, lanes_here + 1)
            devices = [f"LUMS-{number}-{lane}" for lane in lanes]
            road.gantry(corridor, running_m, [(f"lane {n}", d) for n, d in zip(lanes, devices)])
        else:
            sys.exit(f"{site}: no such kind of sign is known")
        road.note(site, corridor, position(corridor, running_m), limit, devices=devices)
    for listed in (road.places, *road.wired.values()):
        listed.sort()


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
    trucks = [(side, at) for side, at, _, _, text in found if text.startswith(TRUCKS)]
    lines = []
    for side, running_m, _, kind, text in found:
        corridor = IN if side == "R" else OUT
        shows = ["text", text]
        if kind != "steep descent":
            # The plate with the number and the one with "All Trucks and Buses" are one sign.
            of_trucks = any(side == s and abs(running_m - at) <= 5 for s, at in trucks)
            known = text.isdigit() and not of_trucks
            shows = ["limit", text] if known else ["", ""]
        lines.append([corridor, position(corridor, running_m), running_m, kind, text, *shows])
    return sorted(lines)


def in_file_order(gantries):
    """By position, but a sign in the median right after the one on the left: the file has them from left to right."""
    where = {signs[0][1]: at for at, signs in gantries}
    return sorted(gantries, key=lambda g: (where[LEFT_OF.get(g[1][0][1], g[1][0][1])], g[1][0][1] in LEFT_OF))


def road_conf(road, fields, version, title):
    known = {device for field in fields for device in road.wired[field]} | {"SYNTH-CANARY"}
    lines = [
        f"# {title}",
        "# Made by data/sef/build.py: do not edit. Contains data of the Department for Infrastructure and",
        "# Transport, South Australia, under CC BY. See data/sef/NOTICE.md. For simulation only.",
        "# Whatever is called SYNTH- is made up, and so are the cabinets (spec 030).",
        "# Spec 036 says where the numbers of lanes come from.",
        f"version {version}",
        f"group-within {GROUP_WITHIN_M}",
    ]
    for corridor, gantries in road.gantries.items():
        (_, first), *others = limits(corridor)
        (_, lanes, _), *changes = LANES.get(corridor, [(0, 1, "")])
        lines += ["", f"corridor {corridor} {first} {STEP} {lanes}"]
        lines += [f"lanes {corridor} {position(corridor, running_m)} {count} {side}" for running_m, count, side in changes]
        lines += [f'exit {corridor} {at} "{name}"' for at, name in exits(corridor).items()]
        lines += [f"limit {corridor} {at} {kmh}" for at, kmh in others]
        lines.append(f"max-distance {corridor} {MAX_DISTANCE_M}")
        if corridor in RAMPS:
            length, onto, at = joins(corridor)
            lines.append(f"joins {corridor} {length} {onto} {at}")
        for at, signs in in_file_order(gantries):
            signs = [f"{kind} {device}" for kind, device in signs if device in known]
            if signs:
                lines.append(f"gantry {corridor} {at} {' '.join(signs)}")
        for at, device in sorted(road.stations.get(corridor, [])):
            if device in known:
                lines.append(f"station {corridor} {at} {device}")
        for where, at, _, _, _, kind, shows in static_signs():
            if where == corridor and kind:
                shows = f'"{shows}"' if kind == "text" else shows
                lines.append(f"static {corridor} {at} {kind} {shows}")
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


def segments(corridor):
    """Where each begins, in the direction of travel, and between which interchanges it is."""
    ends = INTERCHANGES if corridor == OUT else INTERCHANGES[::-1]
    return [
        {"from_m": position(corridor, start), "name": f"{one} to {other}"}
        for (start, one), (_, other) in zip(ends, ends[1:])
    ]


def map_lines():
    """The line of each corridor in the direction of travel, with the position of each point, for a map."""
    found = []
    for corridor in (OUT, IN, *RAMPS):
        points = {}
        for start, end, _, line in ROAD[{OUT: "L", IN: "R"}.get(corridor, corridor)]:
            total, run = sum(math.dist(a, b) for a, b in zip(line, line[1:])), 0.0
            for before, point in zip([line[0], *line], line):
                run += math.dist(before, point)
                at = position(corridor, round((start + (end - start) * run / total) * 1_000))
                points.setdefault(at, [round(point[0] / EAST, 6), round(point[1] / NORTH, 6)])
        way = {OUT: "Outbound, to Murray Bridge", IN: "Inbound, to Adelaide"}
        name = way.get(corridor)
        if not name:
            place = corridor.removeprefix("sef-").rsplit("-ramp-", 1)[0].replace("-", " ").title()
            name = f"{place} on-ramp, {'to Murray Bridge' if RAMPS[corridor][1] == OUT else 'to Adelaide'}"
        at, line = zip(*sorted(points.items()))
        properties = {"corridor": corridor, "name": name, "road": " ".join(ROAD_NAME), "position_m": at}
        if corridor in (OUT, IN):
            properties["segments"] = segments(corridor)
            properties["exits"] = [{"at_m": at, "name": name} for at, name in exits(corridor).items()]
        found.append({
            "type": "Feature",
            "properties": properties,
            "geometry": {"type": "LineString", "coordinates": line},
        })
    lines = ",\n".join(json.dumps(line) for line in found)
    return '{"type": "FeatureCollection", "features": [\n' + lines + "\n]}\n"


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
    header = ["site", "corridor", "position_m", "limit_kmh", "aadt", "devices"]
    static_header = ["corridor", "position_m", "running_m", "kind", "published_text", "on_road", "shows"]
    everything = ["fp1", "fp2", "fp3"]
    without = "The road of the lab: the South Eastern Freeway without the inbound signs east of Crafers."
    grown = "The road of the lab with the signs that fp3 drives. deploy/README.md says how to add them."
    files = {
        HERE / "road.conf": road_conf(road, everything, 1, "The South Eastern Freeway."),
        HERE / "map.geojson": map_lines(),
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
