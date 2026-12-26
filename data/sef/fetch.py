#!/usr/bin/env python3
"""Downloads the published datasets and keeps the part that covers the South Eastern Freeway.

Needs a network in Australia for some of them. Writes `sources/`, whose use NOTICE.md explains. Nothing is
changed in what is kept, except that columns about the shape of a line are left out. Run `build.py` afterwards.
"""

import csv
import datetime
import hashlib
import io
import json
import math
import pathlib
import sys
import urllib.request
import zipfile

SOURCES = pathlib.Path(__file__).resolve().parent / "sources"
PORTAL = "https://www.dptiapps.com.au/dataportal/"
DATA_SA = "https://data.sa.gov.au/data/dataset/"
DOWNLOADS = {
    # No page links to this one. NOTICE.md says how it was found.
    "signs": PORTAL + "IntelligentTransportDevices_geojson.zip",
    "roads": PORTAL + "StateMaintainedRoads_geojson.zip",
    "road-signs": PORTAL + "RoadSigns_geojson.zip",
    "traffic": PORTAL + "TrafficVolumeEstimates_geojson.zip",
    "bluetooth": DATA_SA + "54b072b7-ce24-48f5-9b57-e5e9bf380c00/resource/"
    "428f2fed-f206-4ade-8043-9597643ea2c8/download/bluetoothsites.zip",
    "steep": DATA_SA + "a4c79f32-fcc4-4104-8c7b-fedab8a0fe01/resource/"
    "fc0214c9-1399-4b2f-991f-8c6b5364af88/download/steep-descent-warning-signs-may-2018.csv",
}
ROAD = "04500"
# The ramps onto the freeway as far out as Bridgewater, by the names in the dataset: outbound those "to Swanport" of
# Mount Osmond, Measdays, Crafers, Stirling and Bridgewater, and inbound those "to Adelaide" of all but Measdays.
RAMPS = ("04586", "04591", "04522", "04532", "04542", "04588", "04524", "04534", "04544")
# The ramps off the freeway, by the names in the dataset: outbound those "from Adelaide" and the Adelaide Road at Murray
# Bridge, and inbound those "from Swanport" and at Swanport the one "from Tailem Bend".
EXITS = (
    "04585", "04521", "04531", "04541", "04505", "04551", "04555", "04561", "04565", "04571", "04581",
    "04583", "04567", "04563", "04557", "04553", "04543", "04533", "04523", "04592", "04587",
)
END_KM = 73.74


def download(name, log):
    url = DOWNLOADS[name]
    request = urllib.request.Request(url, headers={"User-Agent": "sef-fetch"})
    with urllib.request.urlopen(request, timeout=300) as answer:
        body = answer.read()
        changed = answer.headers.get("Last-Modified", "unknown")
    log.append((name, url, changed, hashlib.sha256(body).hexdigest()))
    return body


def member(body, ending):
    with zipfile.ZipFile(io.BytesIO(body)) as archive:
        (name,) = [n for n in archive.namelist() if n.endswith(ending)]
        return archive.read(name)


def features(body):
    return json.loads(member(body, "_GDA2020.geojson"))["features"]


def save(name, kept):
    for feature in kept:
        feature["properties"].pop("shape_Length", None)
    lines = sorted(json.dumps(f, sort_keys=True, ensure_ascii=False) for f in kept)
    if not lines:
        sys.exit(f"{name}: nothing left of it")
    text = '{"type": "FeatureCollection", "features": [\n' + ",\n".join(lines) + "\n]}\n"
    (SOURCES / name).write_text(text, encoding="utf-8")
    print(f"{name}: {len(lines)}")


def save_rows(name, header, rows):
    if not rows:
        sys.exit(f"{name}: nothing left of it")
    with open(SOURCES / name, "w", encoding="utf-8", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(header)
        writer.writerows(rows)
    print(f"{name}: {len(rows)}")


def near(point, lines, metres):
    """Whether a point is so near to one of the lines."""
    east = 111_320 * math.cos(math.radians(35))
    x, y = point[0] * east, point[1] * 110_950
    for line in lines:
        for (ax, ay), (bx, by) in zip(line, line[1:]):
            ax, ay, bx, by = ax * east - x, ay * 110_950 - y, bx * east - x, by * 110_950 - y
            dx, dy = bx - ax, by - ay
            length = dx * dx + dy * dy
            t = 0 if length == 0 else max(0, min(1, -(ax * dx + ay * dy) / length))
            if math.hypot(ax + t * dx, ay + t * dy) <= metres:
                return True
    return False


def main():
    SOURCES.mkdir(exist_ok=True)
    log = []
    signs = features(download("signs", log))
    numbers = [int(road) for road in (ROAD, *RAMPS)]
    save("signs.geojson", [f for f in signs if f["properties"]["ssn_road_no"] in numbers])

    everywhere = features(download("roads", log))
    save("ramps.geojson", [f for f in everywhere if f["properties"]["crrs_road_no"] in RAMPS])
    save("exits.geojson", [f for f in everywhere if f["properties"]["crrs_road_no"] in EXITS])
    roads = [f for f in everywhere if f["properties"]["crrs_road_no"] == ROAD]
    roads = [f for f in roads if f["properties"]["end_rrd"] <= END_KM]
    save("centreline.geojson", roads)
    lines = [line for f in roads for line in f["geometry"]["coordinates"]]

    # Static speed signs only. Those with other codes say nothing about the limit.
    plates = features(download("road-signs", log))
    plates = [f for f in plates if (f["properties"]["signcode"] or "").startswith("R4-1")]
    save("speed-signs.geojson", [f for f in plates if near(f["geometry"]["coordinates"], lines, 20)])

    traffic = features(download("traffic", log))
    traffic = [f for f in traffic if f["properties"]["road_no"] == ROAD]
    traffic = [f for f in traffic if f["properties"]["tesecn_end_rrd"] <= END_KM]
    save("traffic.geojson", traffic)

    text = member(download("bluetooth", log), ".csv").decode("utf-8-sig")
    header, *rows = csv.reader(io.StringIO(text))
    save_rows("bluetooth.csv", header, [r for r in rows if r[1].startswith("SE FREEWAY")])

    text = download("steep", log).decode("cp1252")
    header, *rows = csv.reader(io.StringIO(text))
    kept = [r[:3] for r in rows if r[1] and near((float(r[2]), float(r[1])), lines, 20)]
    save_rows("steep-descent.csv", header[:3], kept)

    today = datetime.date.today().isoformat()
    header = ["dataset", "url", "last_modified", "sha256", "retrieved"]
    save_rows("retrieved.csv", header, [[*entry, today] for entry in log])


if __name__ == "__main__":
    main()
