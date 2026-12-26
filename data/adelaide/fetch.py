#!/usr/bin/env python3
"""Downloads the published datasets and keeps the part that covers the motorways of Adelaide (spec 038).

Works as `data/sef/fetch.py` does, and shares its functions. Writes `sources/`. Run `build.py` afterwards.
"""

import datetime
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "sef"))
import fetch as sef  # noqa: E402

# The part of each road that is used, in km of running distance.
ROADS = {
    "05300": [(0, 36)], "06203": [(0, 9.7), (19.5, 22.9)], "06780": [(0, 21)], "05424": [(0, 6)], "05406": [(7, 13)],
    "03500": [(290, 297)], "05648": [(9, 10.5)], "05857": [(0, 2)], "09001": [(0, 1)],
}
# The ramps between them and to other roads.
RAMPS = """
    05315 05320 05407 05408 05410 05411 05422 05423 05425 05426 05440 05441 05446 05447 05448 05449 05672 05673 05674
    05675 06202 06204 06205 06460 06771 06772 06773 06774 06781 06782 06783 06784 06786 06787 06791 06792 06793 06794
    06796 06797 53201 53202 53211 53212 53213 53214 53221 53222 53223 53224 53231 53232 53233 53234 53241 53242 53301
    53302 53303 53304 53305 53307 53308 53309 53310 53312 62033 62034 62037 62038 62039 62040 62041 62042 64611 67801
    67802 67803 67804 67806
""".split()


def used(feature):
    p = feature["properties"]
    parts = ROADS.get(p["crrs_road_no"], [])
    return p["crrs_road_no"] in RAMPS or any(a < p["end_rrd"] and p["start_rrd"] < b for a, b in parts)


def lines(roads):
    """The lines of each road, each with the box around it, in degrees."""
    for feature in roads:
        for line in feature["geometry"]["coordinates"]:
            xs, ys = zip(*(point[:2] for point in line))
            yield feature, line, (min(xs), min(ys), max(xs), max(ys))


def of_ours(point, everywhere):
    """Whether the State road that a point is nearest to is a part that is used, and not 20 m away."""
    x, y = point[:2]
    beside = [
        (feature, line)
        for feature, line, (west, south, east, north) in everywhere
        if west - 3e-4 <= x <= east + 3e-4 and south - 3e-4 <= y <= north + 3e-4
    ]
    for metres in range(1, 21):
        found = [used(feature) for feature, line in beside if sef.near(point, [line], metres)]
        if found:
            return all(found)
    return False


def main():
    sef.SOURCES = HERE / "sources"
    sef.SOURCES.mkdir(exist_ok=True)
    log = []
    # All that data/sef does not have, those left out of the road as well.
    freeway = json.loads((HERE.parent / "sef/sources/signs.geojson").read_text(encoding="utf-8"))["features"]
    there = {(f["properties"]["ins_type"], f["properties"]["installation_no"]) for f in freeway}
    signs = sef.features(sef.download("signs", log))
    signs = [f for f in signs if (f["properties"]["ins_type"], f["properties"]["installation_no"]) not in there]
    sef.save("signs.geojson", signs)

    everywhere = sef.features(sef.download("roads", log))
    ours = [f for f in everywhere if used(f)]
    missing = {*ROADS, *RAMPS} - {f["properties"]["crrs_road_no"] for f in ours}
    if missing:
        sys.exit(f"no such road: {missing}")

    xs, ys = zip(*(point[:2] for _, line, _ in lines(ours) for point in line))
    box = min(xs), min(ys), max(xs), max(ys)
    plates = [
        f
        for f in sef.features(sef.download("road-signs", log))
        if (f["properties"]["signcode"] or "").startswith("R4-1")
        and box[0] <= f["geometry"]["coordinates"][0] <= box[2]
        and box[1] <= f["geometry"]["coordinates"][1] <= box[3]
    ]
    around = list(lines(everywhere))
    sef.save("speed-signs.geojson", [f for f in plates if of_ours(f["geometry"]["coordinates"], around)])
    sef.save("roads.geojson", ours)

    today = datetime.date.today().isoformat()
    header = ["dataset", "url", "last_modified", "sha256", "retrieved"]
    sef.save_rows("retrieved.csv", header, [[*entry, today] for entry in log])


if __name__ == "__main__":
    main()
