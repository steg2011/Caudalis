# The data of Adelaide's motorways

`sources/` holds the part of three published datasets that covers the motorways of Adelaide, South Australia, except the South
Eastern Freeway, whose part is in `data/sef/`. All are by the **Department for Infrastructure and Transport, Government of South
Australia**, and are used under a Creative Commons Attribution licence. This project is not connected with the department, which has
not checked or endorsed anything here. Do not use it to operate, or to find your way on, a real road.

Retrieved on 2026-12-26. `sources/retrieved.csv` has the address, the date of the publisher's file and its SHA-256, which are those of
the files that `data/sef/` was made from.

| File | Dataset | Metadata page | Licence |
| --- | --- | --- | --- |
| `signs.geojson` | Variable Speed Limit Signs (VSLS) & Lane Use Management Signs (LUMS), Location SA 2594 | [2594](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=2594) | Page: CC BY. In the download: CC BY 3.0 AU |
| `roads.geojson` | State Maintained Roads | [1639](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=1639), [Data SA](https://data.sa.gov.au/data/dataset/state-maintained-roads) | Data SA: CC BY 4.0. In the download: CC BY 3.0 AU |
| `speed-signs.geojson` | Regulatory Signs on State Maintained Roads (Road Signs) | [2675](https://location.sa.gov.au/LMS/Reports/ReportMetadata.aspx?p_no=2675), [Data SA](https://data.sa.gov.au/data/dataset/regulatory-signs-on-state-maintained-roads) | Data SA: CC BY 4.0. In the download: CC BY 3.0 AU |

Licences: [CC BY 3.0 AU](https://creativecommons.org/licenses/by/3.0/au/), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Both
allow redistribution and changes with attribution. `data/sef/NOTICE.md` says how dataset 2594 was found.

## What was changed

- Cut to the roads and ramps that `fetch.py` lists, to the signs that `data/sef/` does not have, and to the plates with a code that
  begins with R4-1 for which one of those roads is the nearest State road, up to 20 m away. `shape_Length` is left out. Nothing else in `sources/`
  differs from what is published.
- `road.conf`, `map.geojson`, `places.csv` and `static-signs.csv` are made by `build.py` from it and from `data/sef/`. `cameras.csv` is from `build.py` alone. **Whatever is called `SYNTH-` is
  made up, and so are all cabinets.** The numbers of lanes are in none of these datasets, and most are provisional.
  `specs/038-adelaide-motorways.md` lists every assumption. No data of OpenStreetMap is in here.
  Changes by the Caudalis project.
