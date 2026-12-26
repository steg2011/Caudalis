# The data of the South Eastern Freeway

`sources/` holds the part of six published datasets that covers the South Eastern Freeway, South Australia. All are by
the **Department for Infrastructure and Transport, Government of South Australia**, and are used under a Creative
Commons Attribution licence. This project is not connected with the department, which has not checked or endorsed
anything here. Do not use it to operate, or to find your way on, a real road.

Retrieved on 2026-12-25. `sources/retrieved.csv` has the address, the date of the publisher's file and its SHA-256.

| File | Dataset | Metadata page | Licence |
| --- | --- | --- | --- |
| `signs.geojson` | Variable Speed Limit Signs (VSLS) & Lane Use Management Signs (LUMS), Location SA 2594 | [2594](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=2594) | Page: CC BY. In the download: CC BY 3.0 AU |
| `centreline.geojson` | State Maintained Roads | [1639](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=1639), [Data SA](https://data.sa.gov.au/data/dataset/state-maintained-roads) | Data SA: CC BY 4.0. In the download: CC BY 3.0 AU |
| `ramps.geojson` | State Maintained Roads, as above | as above | as above |
| `exits.geojson` | State Maintained Roads, as above | as above | as above |
| `speed-signs.geojson` | Regulatory Signs on State Maintained Roads (Road Signs) | [2675](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=2675), [Data SA](https://data.sa.gov.au/data/dataset/regulatory-signs-on-state-maintained-roads) | Data SA: CC BY 4.0. In the download: CC BY 3.0 AU |
| `traffic.geojson` | Traffic Volumes | [822](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=822), [Data SA](https://data.sa.gov.au/data/dataset/traffic-volumes) | Data SA: CC BY 4.0. In the download: CC BY 3.0 AU |
| `bluetooth.csv` | Bluetooth Detection Sites (2017) | [Data SA](https://data.sa.gov.au/data/dataset/bluetooth-detection-sites) | CC BY 4.0 |
| `steep-descent.csv` | Steep Descent Warning Signs (May 2018) | [Data SA](https://data.sa.gov.au/data/dataset/steep-descent-warning-signs) | CC BY 4.0 |

Licences: [CC BY 3.0 AU](https://creativecommons.org/licenses/by/3.0/au/),
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Both allow redistribution and changes with attribution.

## How dataset 2594 was found

Its metadata page says that it is published under CC BY, and names no download. It is not on Data SA. The public map
viewer of Location SA shows it, but the service behind the viewer refuses requests from elsewhere, and was left
alone. The file comes from the department's data portal, `www.dptiapps.com.au/dataportal/`, where Data SA has its
downloads of the other datasets. Its name there was guessed from the name of the feature class on the metadata page. It
is served to everybody, holds the licence, and points to the metadata page of 2594. **To confirm by the owner:** that
this is the download they meant.

## Where the sources disagree

The limits of `road.conf` are the `speed_limit` of State Maintained Roads, which is given for each carriageway. Some plates
of the Road Signs dataset say something else, and are on the road as published:

- Outbound, two plates of 100 stand at 466 m, where the published limit is 60 until 740 m. At 762 m stands a 60.
- Outbound, single plates of 60 at 2,966 m and of 80 at 16,775 m stand where 100 and 110 are published.
- Outbound, plates of 80 stand from 70,973 m, and the published limit falls to 80 at 71,200 m.
- Inbound, a 60 stands at a running distance of 745 m, and the published limit falls to 60 at 690 m.
- Inbound on the descent, eleven plates of 60 stand where 90 or 80 is published. Each is within 2 m of a warning sign
  "60 All Trucks and Buses", and is left off the road as part of that sign.
- 57 plates have no number, and two say only "VMS". They are in `static-signs.csv` and not on the road.

## What was changed

- Cut to road 04500 up to 73.74 km of running distance. Signs: those on road 4500 and on the three ramps that
  have some. Ramps: those onto the freeway as far out as Bridgewater, and all that lead off it, which `fetch.py`
  lists. Static signs: those within 20 m of a carriageway, and of the road signs only those with a code that begins with
  R4-1. Bluetooth sites: those
  whose name begins with SE FREEWAY.
- `shape_Length` and empty columns are left out. Nothing else in `sources/` differs from what is published, mistakes
  and remarks included.
- `road.conf`, `map.geojson`, `places.csv` and `static-signs.csv` are made from it by `build.py`. `specs/030-sef-corridor.md` and
  `specs/031-road-model.md` list every assumption. **Whatever is called `SYNTH-` is made up, and so are all cabinets.** Which lanes there are at a place is worked out in
  `specs/036-lanes-groups-and-segments.md` (A3), and one place of it is an assumption.
  Changes by the Caudalis project.
