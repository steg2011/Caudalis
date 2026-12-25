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

## What was changed

- Cut to road 04500 up to 73.74 km of running distance. Signs: those on roads 4500 and 4524. Static signs: those within
  20 m of a carriageway, and of the road signs only those with a code that begins with R4-1. Bluetooth sites: those
  whose name begins with SE FREEWAY.
- `shape_Length` and empty columns are left out. Nothing else in `sources/` differs from what is published, mistakes
  and remarks included.
- `road.conf`, `places.csv` and `static-signs.csv` are made from it by `build.py`. `specs/030-sef-corridor.md` lists every
  assumption. **Whatever is called `SYNTH-` is made up, and so are the lanes of most lane-use signs and all cabinets.**
  Changes by the Caudalis project.
