#!/usr/bin/env python3
"""Makes the road version of Adelaide's motorways from `sources/` and from the freeway in `data/sef` (spec 038).

    build.py          writes road.conf, places.csv, static-signs.csv and map.geojson
    build.py --check  says whether they are up to date, and changes nothing
"""

import json
import math
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
SEF = HERE.parent / "sef"
sys.path.insert(0, str(SEF))
import build as sef  # noqa: E402

VERSION = 1
FIRST_CABINET = 4  # Those before are the freeway's.
# Made-up detectors (spec 045, A11): so far apart, alternating, near enough to a sign, and never at the end of the road.
DETECTORS_EVERY_M, FIRST_LOOP_M, FIRST_CAMERA_M, NEAR_A_SIGN_M, BEFORE_END_M, APART_M = 2_000, 1_000, 2_000, 2_000, 200, 500
FEW = 4  # Signs that are too few for a cabinet of their own.
NSM, SX, PRE = "M2 North-South Motorway", "M2 Southern Expressway", "Port River Expressway and Salisbury Highway"

# Each carriageway in the direction of travel (A1, A2): its road, its name, and the State roads that it is made of, with
# the running distances in km. L is the side on which traffic goes with the running distance, and R the other one.
WAYS = {
    "nsm-southbound": (NSM, "Southbound", [("05300", "L", 0, 35.87), ("06203", "L", 0, 9.5)]),
    "nsm-northbound": (NSM, "Northbound", [("06203", "R", 9.5, 0), ("05300", "R", 35.87, 0)]),
    "sx-southbound": (SX, "Southbound, to Old Noarlunga", [("06780", "L", 0, 20.58)]),
    "sx-northbound": (SX, "Northbound, to Adelaide", [("06780", "R", 20.58, 0)]),
    "pre-eastbound": (PRE, "Eastbound, to Salisbury", [("05424", "L", 0, 5.71), ("05406", "R", 12.58, 7.4)]),
    "pre-westbound": (PRE, "Westbound, to Port Adelaide", [("05406", "L", 7.4, 12.58), ("05424", "R", 5.71, 0)]),
    "pwr-inbound": ("Port Wakefield Road", "Inbound, to Adelaide", [("03500", "L", 290.5, 296.7)]),
    "pwr-outbound": ("Port Wakefield Road", "Outbound", [("03500", "R", 296.69, 290.5)]),
    "port-road-inbound": ("Port Road", "Inbound, to Adelaide", [("05648", "L", 9.2, 10.3)]),
    "port-road-outbound": ("Port Road", "Outbound, to Port Adelaide", [("05648", "R", 10.3, 9.2)]),
    "adam-street-inbound": ("Adam Street", "Inbound, to Adelaide", [("05857", "L", 0, 1.15)]),
    "adam-street-outbound": ("Adam Street", "Outbound", [("05857", "R", 1.15, 0)]),
    "main-south-road-southbound": ("Main South Road", "Southbound", [("06203", "L", 19.57, 19.97)]),
    "main-south-road-northbound": ("Main South Road", "Northbound", [("06203", "R", 22.8, 22)]),
    "obahn-outbound": ("O-Bahn Tunnel", "Outbound", [("09001", "L", 0, 1)]),
    "obahn-inbound": ("O-Bahn Tunnel", "Inbound, to Adelaide", [("09001", "R", 1, 0)]),
}

# The lanes from each place on, as State road, km and number. A6 of the spec says where each comes from: all are
# provisional but those with a "department", "owner" or "signs" beside them.
LANES = {
    "nsm-southbound": [
        ("05300", 0, 2),
        ("05300", 21.987, 3),  # Department: the Northern Connector.
        ("06203", 0.4, 4),
        ("06203", 1.389, 3),  # Department: the Superway. Then signs and department: to the River Torrens.
        ("06203", 8.49, 2),
        ("06203", 8.76, 3),
    ],
    "nsm-northbound": [
        ("06203", 9.5, 3),
        ("06203", 9.04, 2),
        ("06203", 8.455, 3),  # Department and signs.
        ("06203", 1.106, 4),
        ("06203", 0.246, 3),  # Department: the Northern Connector.
        ("05300", 21.269, 2),
    ],
    "sx-southbound": [
        ("06780", 0, 3),  # Department: to Reynella.
        ("06780", 0.816, 4),
        ("06780", 1.537, 3),
        ("06780", 2.4, 2),
        ("06780", 2.963, 3),
        ("06780", 8.971, 2),  # Department.
    ],
    "sx-northbound": [
        ("06780", 20.58, 2),  # Department.
        ("06780", 8.778, 3),  # Owner: from Reynella to Majors Road.
        ("06780", 6.061, 4),  # Owner: after Majors Road.
        ("06780", 2.26, 2),
        ("06780", 1.724, 5),
        ("06780", 1.074, 4),
        ("06780", 0.595, 3),
    ],
    "pre-eastbound": [("05424", 0, 2)],
    "pre-westbound": [("05406", 7.4, 2), ("05424", 5.71, 4), ("05424", 4.617, 2)],
    "pwr-inbound": [("03500", 290.5, 2), ("03500", 292.8, 3)],
    "pwr-outbound": [("03500", 296.69, 3), ("03500", 293, 2)],
    "port-road-inbound": [("05648", 9.2, 3)],
    "port-road-outbound": [("05648", 10.3, 3)],
    "adam-street-inbound": [("05857", 0, 1), ("05857", 0.81, 2)],
    "adam-street-outbound": [("05857", 1.15, 2), ("05857", 0.81, 1)],
    "main-south-road-northbound": [("06203", 22.8, 3)],
}

# The ramps with two lanes. All others have one.
WIDE_RAMPS = ("05408", "05446", "05447", "06204", "06205", "06460", "06781", "06792", "53301", "62037", "64611", "67804")

# Where the segments of a carriageway meet, by running distance: the interchanges, and where the motorway has another name.
NEX, NC, SRS = "Northern Expressway", "Northern Connector", "South Road Superway"
INTERCHANGES = {
    "nsm": [
        (("05300", 0), "Gawler", NEX), (("05300", 4.25), "Two Wells Road", NEX), (("05300", 7.2), "Angle Vale Road", NEX),
        (("05300", 10.55), "Curtis Road", NEX), (("05300", 14.8), "Heaslip Road", NEX), (("05300", 17.5), "Penfield Road", NEX),
        (("05300", 20.56), "Port Wakefield Road", NC), (("05300", 23.8), "Waterloo Corner", NC), (("05300", 27.6), "Bolivar", NC),
        (("06203", 0), "Port River Expressway", SRS), (("06203", 4.8), "Regency Road", ""),
        (("06203", 6.33), "Torrens Road", ""), (("06203", 8.71), "River Torrens", "South Road"),
        (("06203", 9.5), "Torrensville", ""),
    ],
    "sx": [
        (("06780", 0), "Darlington", ""), (("06780", 3.0), "Marion Road", ""), (("06780", 6.4), "Majors Road", ""),
        (("06780", 8.87), "Panalatinga Road", ""), (("06780", 13.8), "Sherriffs Road", ""), (("06780", 17.4), "Beach Road", ""),
        (("06780", 20.58), "Old Noarlunga", ""),
    ],
    "pre": [
        (("05424", 0), "Port Adelaide", ""), (("05424", 1.9), "Francis Street", ""), (("05424", 4.25), "Hanson Road", ""),
        (("05424", 5.71), "North-South Motorway", ""), (("05406", 8.39), "Port Wakefield Road", ""),
        (("05406", 7.4), "Mawson Lakes", ""),
    ],
}

# The ramps, by the number of the State road: what they lead to and what they come from. Which carriageway they touch,
# and whether traffic joins or leaves it there, follows from where they are (A4).
RAMPS = {
    "05315": "Port Wakefield Road", "05320": "Port Wakefield Road",
    "05407": ("Port Wakefield Road", "Port River Expressway"), "05408": ("Salisbury Highway", "Port Wakefield Road"),
    "05410": ("Port Wakefield Road", "Salisbury Highway"), "05411": ("Port River Expressway", "Port Wakefield Road"),
    "05422": "Francis Street", "05423": "Gillman", "05425": "Gillman", "05426": "Francis Street",
    "05440": ("South Road Superway", "Salisbury Highway"), "05441": ("Port River Expressway", "South Road Superway"),
    "05446": ("Northern Connector", "Port River Expressway"), "05447": ("Salisbury Highway", "South Road Superway"),
    "05448": ("South Road Superway", "Port River Expressway"), "05449": ("Port River Expressway", "Northern Connector"),
    "05672": "Hanson Road", "05673": "Hanson Road", "05674": "Hanson Road", "05675": "Hanson Road",
    "06202": "South Road", "06204": "South Road at Wingfield", "06205": "South Road at Wingfield",
    "06460": "Ayliffes Road", "06771": "Majors Road", "06772": "Majors Road", "06773": "Majors Road", "06774": "Majors Road",
    "06781": "Marion Road", "06782": "Panalatinga Road", "06783": "Sherriffs Road", "06784": "Sherriffs Road",
    "06786": "Beach Road", "06787": "Beach Road", "06791": "Marion Road", "06792": "Panalatinga Road",
    "06793": "Sherriffs Road", "06794": "Sherriffs Road", "06796": "Beach Road", "06797": "Beach Road",
    "53201": "Two Wells Road", "53202": "Two Wells Road",
    "53211": "Angle Vale Road", "53212": "Angle Vale Road", "53213": "Angle Vale Road", "53214": "Angle Vale Road",
    "53221": "Curtis Road", "53222": "Curtis Road", "53223": "Curtis Road", "53224": "Curtis Road",
    "53231": "Heaslip Road", "53232": "Heaslip Road", "53233": "Heaslip Road", "53234": "Heaslip Road",
    "53241": "Penfield Road", "53242": "Penfield Road", "53301": "Port Wakefield Road", "53302": "Port Wakefield Road",
    "53303": "Waterloo Corner", "53304": "Waterloo Corner", "53305": "Waterloo Corner",
    "53307": "Bolivar", "53308": "Bolivar", "53309": "Bolivar", "53310": "Bolivar", "53312": "Bolivar connector",
    "62033": "South Road at Croydon", "62034": "South Road at Croydon", "62037": "South Road at Hindmarsh",
    "62038": "South Road at Hindmarsh", "62039": "Regency Road", "62040": "Regency Road", "62041": "Regency Road",
    "62042": "Regency Road", "64611": "Ayliffes Road", "67801": "Tonsley Boulevard", "67802": "Flinders Drive",
    "67803": "Main South Road", "67804": "Main South Road", "67806": "Bedford Park",
}

# Signs that are not at the nearest line of the road whose number they have, and why (A5).
FORCED = {
    # The remark says on which carriageway of the motorway, which runs above or beside its ramps and South Road.
    **{("LUMS", n): "nsm-northbound" for n in ("253", "254", "255", "256", "257")},
    **{("LUMS", n): "nsm-southbound" for n in ("282", "284", "285", "286", "287", "288", "289")},
    # "3 signs", with the number of a ramp that has one lane.
    ("LUMS", "562"): "nsm-northbound",
    # "1 sign", beside a carriageway with three lanes.
    ("LUMS", "565"): "62040", ("LUMS", "578"): "62042", ("LUMS", "579"): "62042", ("LUMS", "580"): "62042",
    # Over a ramp and not over the carriageway beside it, by their distance to each.
    ("LUMS", "264"): "05446", ("LUMS", "556"): "62034", ("LUMS", "557"): "62034", ("LUMS", "558"): "62034", ("LUMS", "589"): "62037",
    ("LUMS", "654"): "64611", ("LUMS", "658"): "67802", ("LUMS", "661"): "06781", ("LUMS", "670"): "67806",
    ("LUMS", "671"): "67804", ("LUMS", "675"): "06460", ("VSS", "985"): "53305",
    # Over Main South Road.
    ("LUMS", "651"): "main-south-road-southbound", ("LUMS", "669"): "main-south-road-northbound",
    # On the left of the motorway, 16 m from the ramp whose number it has.
    ("VSS", "915"): "nsm-northbound",
    # The remark says in which direction, or, for 298, that of its neighbours 294 and 296.
    **{("VSS", n): "pre-eastbound" for n in ("294", "296", "298")},
    ("VSS", "289"): "06202", ("VSS", "290"): "06202", ("VSS", "311"): "pwr-inbound", ("VSS", "501"): "adam-street-outbound",
    ("VSS", "531"): "adam-street-inbound",
}
# How many speed signs a site has, if not one (A7).
SPEED_SIGNS = {**{str(n): 3 for n in range(477, 482)}, "221": 2, "222": 2}
# They react to vehicles by themselves, at junctions outside Adelaide (A3).
LEFT_OUT = {"571", "572", "573", "574", *map(str, range(577, 587))}

MESSAGE_SIGN_M = 1_000  # How far before an exit (A8).
AFTER_EXIT_M = 200


def features(name):
    return json.loads((HERE / "sources" / name).read_text(encoding="utf-8"))["features"]


def flat(point):
    return point[0] * sef.EAST, point[1] * sef.NORTH


def degrees(x, y):
    return [round(x / sef.EAST, 6), round(y / sef.NORTH, 6)]


def cut(sections, start, end):
    """The parts of the sections between two running distances, in that direction: limit, and km and place of each point."""
    low, high = min(start, end), max(start, end)
    parts = []
    for first, last, limit, points in sections:
        total, run = sum(math.dist(a, b) for a, b in zip(points, points[1:])), 0.0
        measured = []
        for before, point in zip([points[0], *points], points):
            run += math.dist(before, point)
            measured.append((first + (last - first) * run / total, point))
        kept = []
        for (a, p), (b, q) in zip(measured, measured[1:]):
            if b <= a or b <= low or a >= high:
                continue
            for km in (max(a, low), min(b, high)):
                t = (km - a) / (b - a)
                kept.append((km, (p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]))))
        if kept:
            parts.append((limit, kept))
    parts.sort(key=lambda part: part[1][0][0])
    return parts if start < end else [(limit, kept[::-1]) for limit, kept in parts[::-1]]


class Line:
    """A corridor: where it runs, and what stands at it, by the distance in the direction of travel."""

    def __init__(self, road, name, pieces):
        self.road, self.name = road, name
        self.pieces, self.parts, self.starts = pieces, [], {}
        self.joins = self.leaves = None
        self.gantries = []
        at = 0
        for number, side, start, end in pieces:
            self.starts[number] = (at, start, 1 if start < end else -1)
            for limit, points in cut([s[1:] for s in SECTIONS[number] if s[0] in (side, "U")], start, end):
                self.parts.append((limit, [(self.at(number, km), point) for km, point in points]))
            at += abs(end - start) * 1_000
        self.length = round(at)
        self.exits = {}

    def at(self, number, km):
        """The distance along the corridor of a running distance of a State road."""
        begins, start, sign = self.starts[number]
        return begins + (km - start) * sign * 1_000

    def place(self, x, y):
        """How far a point is from it, where along it, how far to the right, and the published limit there."""
        best = (math.inf, 0, 0, 0)
        for limit, points in self.parts:
            for (a, p), (b, q) in zip(points, points[1:]):
                length = math.dist(p, q)
                if length == 0:
                    continue
                t = ((x - p[0]) * (q[0] - p[0]) + (y - p[1]) * (q[1] - p[1])) / length**2
                t = max(0.0, min(1.0, t))
                off = math.dist((x, y), (p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])))
                if off < best[0]:
                    right = ((x - p[0]) * (q[1] - p[1]) - (y - p[1]) * (q[0] - p[0])) / length
                    best = (off, a + t * (b - a), right, limit)
        return best

    def limits(self):
        """The published limits, each with the place from which it holds. Where two sections overlap, the lower one."""
        ends = sorted({round(points[i][0]) for _, points in self.parts for i in (0, -1)})
        found = []
        for start, end in zip(ends, ends[1:]):
            middle = (start + end) / 2
            here = [limit for limit, points in self.parts if points[0][0] <= middle <= points[-1][0]]
            if here and (not found or found[-1][1] != min(here)):
                found.append((start if found else 0, min(here)))
        return found

    def limit_at(self, at):
        return [kmh for start, kmh in self.limits() if start <= at][-1]


def read_sections():
    sections = {}
    for feature in features("roads.geojson"):
        p = feature["properties"]
        points = [flat(point) for line in feature["geometry"]["coordinates"] for point in line]
        section = (p["side"], p["start_rrd"], p["end_rrd"], p["speed_limit"], points)
        sections.setdefault(p["crrs_road_no"], []).append(section)
    return sections


SECTIONS = read_sections()


def slug(name):
    return name.lower().replace(" ", "-")


class Road:
    def __init__(self):
        self.ways = {corridor: Line(*way) for corridor, way in WAYS.items()}
        self.ramps = {}  # Corridors of their own: those that join, and those off a carriageway that have signs.
        self.lanes = {
            corridor: [(round(self.ways[corridor].at(number, km)), count) for number, km, count in changes]
            for corridor, changes in LANES.items()
        }
        self.places, self.left_out, self.plates = [], [], []
        self.find_ramps()
        self.place_signs()
        self.message_signs()
        self.static_signs()
        self.wire()

    @property
    def corridors(self):
        return {**self.ways, **self.ramps}

    def lanes_at(self, corridor, at):
        changes = self.lanes.get(corridor, [(0, 1)])
        return [count for start, count in changes if start <= at][-1]

    def touches(self, points, lines):
        """Where the first of these points lies on a line, and whether the others are further on along it."""
        found = None
        for corridor, line in lines.items():
            off, at, _, _ = line.place(*points[0])
            if off > 1 or not 10 < at < line.length - 10:
                continue
            run, inner = 0.0, points[-1]
            for a, b in zip(points, points[1:]):
                run += math.dist(a, b)
                if run > 60:
                    inner = b
                    break
            further = line.place(*inner)[1] > at
            found = (corridor, round(at), further)
        return found

    def find_ramps(self):
        self.of_ramp = {}
        signed = set()
        for p in (feature["properties"] for feature in features("signs.geojson")):
            signed.add(FORCED.get((p["ins_type"], p["installation_no"]), str(p["ssn_road_no"]).zfill(5)))
        for nested in (False, True):
            for number, names in RAMPS.items():
                if number in self.of_ramp or nested != (number == "53312"):
                    continue
                to, of = names if isinstance(names, tuple) else (names, names)
                # Those with sides are the road that it leads to.
                sections = [s[1:] for s in SECTIONS[number] if s[0] == "U"]
                low, high = min(s[0] for s in sections), max(s[1] for s in sections)
                points = [point for _, part in cut(sections, low, high) for _, point in part]
                points = [p for i, p in enumerate(points) if i == 0 or p != points[i - 1]]
                lines = self.ramps if nested else self.ways
                ends = [self.touches(points, lines), self.touches(points[::-1], lines)]
                leaves = [(end[0], end[1], i) for i, end in enumerate(ends) if end and end[2]]
                joins = [(end[0], end[1], i) for i, end in enumerate(ends) if end and not end[2]]
                if len(leaves) > 1 or len(joins) > 1 or not leaves + joins:
                    sys.exit(f"ramp {number}: leaves {leaves} and joins {joins}")
                for corridor, at, _ in leaves:
                    self.ways[corridor].exits[at] = to
                if not joins and number not in signed:
                    continue
                # Traffic goes from the end where it leaves, or to the one where it joins.
                backwards = leaves[0][2] == 1 if leaves else joins[0][2] == 0
                touched, _, _ = (joins or leaves)[0]
                line = {**self.ways, **self.ramps}[touched]
                direction = touched.rsplit("-", 1)[1]
                prefix = "nsm" if nested else touched.rsplit("-", 1)[0]
                kind = "ramp" if joins else "off-ramp"
                corridor = f"{prefix}-{slug(of if joins else to)}-{kind}-{direction}"
                title = f"{of} on-ramp" if joins else f"{to} off-ramp"
                road_name = line.road.removeprefix("M2 ")
                name = f"{title}, {road_name} {direction}"
                ramp = Line(line.road, name, [(number, "U", *((high, low) if backwards else (low, high)))])
                if joins:
                    ramp.joins = joins[0][:2]
                if leaves:
                    ramp.leaves = leaves[0][:2]
                if corridor in self.ramps:
                    sys.exit(f"ramp {number}: {corridor} is there already")
                self.ramps[corridor] = ramp
                self.of_ramp[number] = corridor
                if number in WIDE_RAMPS:
                    self.lanes[corridor] = [(0, 2)]
        for line in self.ways.values():
            line.exits = dict(sorted(line.exits.items()))

    def candidates(self, key, number):
        forced = FORCED.get(key)
        if forced:
            return [self.of_ramp.get(forced, forced)]
        if number in self.of_ramp:
            return [self.of_ramp[number]]
        return [c for c, line in self.ways.items() if any(piece[0] == number for piece in line.pieces)]

    def place_signs(self):
        for feature in sorted(features("signs.geojson"), key=lambda f: f["properties"]["installation_no"]):
            p = feature["properties"]
            kind, number = p["ins_type"], p["installation_no"]
            remark = " ".join((p["location_comments"] or "").split())
            if kind == "VSS" and number in LEFT_OUT:
                self.left_out.append(f"{kind}-{number}")
                continue
            road_number = str(p["ssn_road_no"]).zfill(5)
            if road_number == "06143":  # Hackney Road, above the tunnel.
                road_number = "09001"
            lines = self.corridors
            found = [(lines[c].place(*flat(feature["geometry"]["coordinates"])), c) for c in self.candidates((kind, number), road_number)]
            if not found:
                sys.exit(f"{kind} {number}: road {road_number} is not here")
            (off, at, right, _), corridor = min(found)
            if off > 26:
                sys.exit(f"{kind} {number}: {off:.0f} m from {corridor}")
            at = round(at)
            limit = lines[corridor].limit_at(at)
            if kind == "LUMS":
                lanes = self.lanes_at(corridor, at)
                count = re.search(r"(\d) [Ss]igns?\b", remark)
                if count and int(count[1]) != lanes:
                    sys.exit(f"LUMS {number}: {count[1]} signs over {lanes} lanes of {corridor}")
                devices = [f"LUMS-{number}-{lane}" for lane in range(1, lanes + 1)]
                signs = [f"lane {lane} {device}" for lane, device in enumerate(devices, 1)]
            else:
                count = SPEED_SIGNS.get(number, 1)
                devices = [f"VSS-{number}"] if count == 1 else [f"VSS-{number}-{n}" for n in range(1, count + 1)]
                signs = [f"speed {device}" for device in devices]
            lines[corridor].gantries.append((at, right, signs, devices))
            self.places.append([f"{kind} {number}", corridor, at, limit, "", " ".join(devices)])

    def message_signs(self):
        for prefix in INTERCHANGES:
            for corridor, line in self.ways.items():
                if not corridor.startswith(f"{prefix}-"):
                    continue
                before, count = 0, 0
                for exit_at in line.exits:
                    at = max(exit_at - MESSAGE_SIGN_M, before + AFTER_EXIT_M)
                    before = exit_at
                    if at > exit_at - AFTER_EXIT_M:
                        continue
                    count += 1
                    device = f"SYNTH-VMS-{prefix.upper()}-{corridor.rsplit('-', 1)[1][0].upper()}-{count:02}"
                    line.gantries.append((at, 0, [f"message {device}"], [device]))

    def static_signs(self):
        """The plates with a number, each at the nearest corridor. One that is not the published limit is listed only."""
        for feature in features("speed-signs.geojson"):
            text = " ".join((feature["properties"]["message"] or "not given").split())
            point = flat(feature["geometry"]["coordinates"])
            (off, at, _, _), corridor = min((line.place(*point), corridor) for corridor, line in self.corridors.items())
            if off > 20:
                continue
            line, at = self.corridors[corridor], round(at)
            near = {line.limit_at(max(0, min(line.length, at + d))) for d in (-250, 0, 250)}
            shows = text if text.isdigit() and int(text) in near else ""
            self.plates.append([corridor, at, feature["properties"]["signcode"], text, shows])
        self.plates.sort()

    def segments(self, corridor):
        """Where each begins in the direction of travel, and its name."""
        line = self.ways[corridor]
        ends = [(round(line.at(*where)), name, part) for where, name, part in INTERCHANGES.get(corridor.split("-")[0], [])]
        if not ends:
            return [{"from_m": 0, "name": f"{line.road}, where it has signs"}]
        found = []
        for (one_at, one, part), (other_at, other, _) in zip(ends, ends[1:]):
            start, names = (one_at, (one, other)) if one_at < other_at else (other_at, (other, one))
            found.append({"from_m": start, "name": f"{part + ': ' if part else ''}{names[0]} to {names[1]}"})
        return sorted(found, key=lambda s: s["from_m"])

    def wire(self):
        """Made-up cabinets, each for a segment and its ramps. One with few signs shares that of the next one (A9)."""
        self.cabinets, number = {}, FIRST_CABINET
        for corridor in self.ways:
            starts = [segment["from_m"] for segment in self.segments(corridor)]
            groups = [[] for _ in starts]
            for on, line in self.corridors.items():
                for at, _, _, devices in line.gantries:
                    where, place = on, at
                    while where in self.ramps:
                        where, place = self.ramps[where].joins or self.ramps[where].leaves
                    if where == corridor:
                        groups[max(i for i, start in enumerate(starts) if start <= place)] += devices
            shared = [[]]
            for devices in groups:
                if len(shared[-1]) >= FEW:
                    shared.append([])
                shared[-1] += devices
            if len(shared) > 1 and len(shared[-1]) < FEW:
                few = shared.pop()
                shared[-1] += few
            for devices in filter(None, shared):
                self.cabinets[f"fp{number}"] = sorted(devices)
                number += 1


def in_order(gantries):
    """By position. Speed signs beside each other stand in the file from left to right."""
    groups = []
    for gantry in sorted(gantries, key=lambda g: (g[0], g[3])):
        if groups and gantry[0] - groups[-1][0][0] <= 30 and all("speed" in g[2][0] for g in (gantry, groups[-1][0])):
            groups[-1].append(gantry)
        else:
            groups.append([gantry])
    return [gantry for group in groups for gantry in sorted(group, key=lambda g: g[1])]


def detectors(lines, ways):
    """Where loops and cameras are, from the lines of the road file: (corridor, position, name, cabinet)."""
    cabinet = {}
    for line in lines:
        if line.startswith("field-processor "):
            field, *devices = line.split()[1:]
            cabinet |= dict.fromkeys(devices, field)
    signs, stations = {}, {}
    for line in lines:
        words = line.split()
        if words[:1] == ["gantry"]:
            device = next(word for word in words[3:] if word in cabinet)
            signs.setdefault(words[1], []).append((int(words[2]), cabinet[device]))
        elif words[:1] == ["station"]:
            stations.setdefault(words[1], []).append(int(words[2]))
    loops, cameras = [], []
    for corridor, length in ways.items():
        for first, kind, found in ((FIRST_LOOP_M, "LOOP", loops), (FIRST_CAMERA_M, "CAM", cameras)):
            for at in range(first, length - BEFORE_END_M, DETECTORS_EVERY_M):
                near, field = min(((abs(sign - at), field) for sign, field in signs.get(corridor, [])), default=(at, ""))
                taken = kind == "LOOP" and any(abs(other - at) < APART_M for other in stations.get(corridor, []))
                if field and near <= NEAR_A_SIGN_M and not taken:
                    way, side = corridor.rsplit("-", 1)
                    name = f"SYNTH-{kind}-{way.upper()}-{side[0].upper()}-{at // 1_000:02}"
                    found.append((corridor, at, name, field))
    return loops, cameras


def ways_and_lengths(road):
    """Every carriageway, with its length."""
    freeway = json.loads((SEF / "map.geojson").read_text(encoding="utf-8"))["features"]
    ways = {f["properties"]["corridor"]: max(f["properties"]["position_m"]) for f in freeway if "segments" in f["properties"]}
    return ways | {corridor: line.length for corridor, line in road.ways.items()}


def with_loops(lines, loops):
    """The road file with the loops, each wired to the cabinet of the nearest sign."""
    canary = lines.index("canary SYNTH-CANARY")
    placed = [f"station {corridor} {at} {name}" for corridor, at, name, _ in loops]
    wired = []
    for line in lines[canary:]:
        words = line.split()
        if words[:1] == ["field-processor"]:
            line = " ".join([line, *(name for *_, name, field in loops if field == words[1])])
        wired.append(line)
    return [*lines[:canary], *placed, "", *wired]


def road_conf(road):
    freeway = (SEF / "road.conf").read_text(encoding="utf-8").splitlines()
    first = next(i for i, line in enumerate(freeway) if line.startswith("corridor "))
    wired = [line for line in freeway if line.startswith("field-processor ")]
    last = freeway.index("canary SYNTH-CANARY")
    lines = [
        "# The motorways of Adelaide, and the South Eastern Freeway as it is in data/sef/road.conf.",
        "# Made by data/adelaide/build.py: do not edit. Contains data of the Department for Infrastructure and",
        "# Transport, South Australia, under CC BY. See data/adelaide/NOTICE.md. For simulation only.",
        "# Whatever is called SYNTH- is made up, and so are the cabinets. Most numbers of lanes are provisional (spec 038).",
        f"version {VERSION}",
        f"group-within {sef.GROUP_WITHIN_M}",
        "",
        *freeway[first:last],
    ]
    for corridor, line in road.corridors.items():
        (_, limit), *others = line.limits()
        (_, lanes), *changes = road.lanes.get(corridor, [(0, 1)])
        lines += [f"corridor {corridor} {limit} {sef.STEP} {lanes}"]
        lines += [f"lanes {corridor} {at} {count} left" for at, count in changes]
        lines += [f'exit {corridor} {at} "{name}"' for at, name in line.exits.items()]
        lines += [f"limit {corridor} {at} {kmh}" for at, kmh in others]
        lines.append(f"max-distance {corridor} {sef.MAX_DISTANCE_M}")
        if line.joins:
            onto, at = line.joins
            lines.append(f"joins {corridor} {line.length} {onto} {at}")
        lines += [f"gantry {corridor} {at} {' '.join(signs)}" for at, _, signs, _ in in_order(line.gantries)]
        lines += [f"static {corridor} {at} limit {shows}" for on, at, _, _, shows in road.plates if on == corridor and shows]
        lines.append("")
    lines += ["canary SYNTH-CANARY", "", *wired]
    lines += [f"field-processor {field} {' '.join(devices)}" for field, devices in road.cabinets.items()]
    loops, cameras = detectors(lines, ways_and_lengths(road))
    road.cameras = [[name, corridor, at] for corridor, at, name, _ in cameras]
    return "\n".join(with_loops(lines, loops)) + "\n"


def map_lines(road):
    found = json.loads((SEF / "map.geojson").read_text(encoding="utf-8"))["features"]
    for feature in found:
        p = feature["properties"]
        if "segments" in p:
            p["way"], p["name"] = p["name"], f"South Eastern Freeway {p['name'][0].lower()}{p['name'][1:]}"
    for corridor, line in road.corridors.items():
        points = {}
        for _, part in line.parts:
            for at, point in part:
                points.setdefault(round(at), degrees(*point))
        at, coordinates = zip(*sorted(points.items()))
        name = line.name
        properties = {"corridor": corridor, "road": line.road, "position_m": at}
        if corridor in road.ways:
            name = f"{line.road.removeprefix('M2 ')} {name[0].lower()}{name[1:]}"
            properties["way"] = line.name
            properties["segments"] = road.segments(corridor)
            properties["exits"] = [{"at_m": at, "name": name} for at, name in line.exits.items()]
        elif line.leaves:
            properties["leaves"] = {"corridor": line.leaves[0], "at_m": line.leaves[1]}
        properties["name"] = name
        found.append({
            "type": "Feature",
            "properties": properties,
            "geometry": {"type": "LineString", "coordinates": coordinates},
        })
    lines = ",\n".join(json.dumps(line) for line in found)
    return '{"type": "FeatureCollection", "features": [\n' + lines + "\n]}\n"


def build():
    road = Road()
    header, *freeway = (SEF / "places.csv").read_text(encoding="utf-8").splitlines()
    plates = ["corridor", "position_m", "kind", "published_text", "shows"]
    left_out = [[site.replace("-", " "), "", "", "", "", ""] for site in road.left_out]
    ours = sef.table(header.split(","), sorted(road.places + left_out)).splitlines()[1:]
    return {
        HERE / "road.conf": road_conf(road),
        HERE / "map.geojson": map_lines(road),
        HERE / "places.csv": "\n".join([header, *freeway, *ours]) + "\n",
        HERE / "static-signs.csv": sef.table(plates, road.plates),
        HERE / "cameras.csv": sef.table(["camera", "corridor", "position_m"], road.cameras),
    }


def main():
    stale = []
    for path, text in build().items():
        if sys.argv[1:] == ["--check"]:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(path.name)
        else:
            path.write_text(text, encoding="utf-8")
    if stale:
        sys.exit(f"out of date, run data/adelaide/build.py: {', '.join(stale)}")


if __name__ == "__main__":
    main()
