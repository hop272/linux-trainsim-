#!/usr/bin/env python3
"""Small Open World proof harness.

Builds a route from OpenStreetMap railway geometry only. For proof it makes a
small made-up OS GeoPackage and a small made-up Network Rail Track Model zip
from the same OSM rail geometry, in a private temporary folder. It never
downloads OS Zoomstack or the Network Rail zip and never unpacks a real one.
The temporary folder is always removed.
"""
import argparse
import json
import math
import os
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
import zipfile
from contextlib import contextmanager
from pathlib import Path

ROUTES = {
    "stirling": (56.1180, -3.9350, 56.1874, -3.9654),
    "bristol": (51.4491, -2.5813, 51.3771, -2.3570),
    "rannoch": (56.7226, -4.6288, 56.7588, -4.6885),
}

OS_TABLES = [
    ("rail", "LineString", ", type TEXT"),
    ("railway_stations", "Point", ", type TEXT, name TEXT"),
    ("roads_local", "LineString", ", type TEXT, name TEXT, number TEXT, level INTEGER"),
    ("roads_regional", "LineString", ", type TEXT, name TEXT, number TEXT, level INTEGER"),
    ("roads_national", "LineString", ", type TEXT, name TEXT, number TEXT, level INTEGER"),
    ("contours", "LineString", ", type TEXT, height REAL"),
    ("local_buildings", "Polygon", ", type TEXT"),
    ("district_buildings", "Polygon", ", type TEXT"),
    ("woodland", "Polygon", ", type TEXT"),
    ("surfacewater", "Polygon", ", type TEXT"),
]


def bbox_for(from_lat, from_lon, to_lat, to_lon, margin_m=900.0):
    dlat = margin_m / 111320.0
    dlon = margin_m / max(111320.0 * math.cos(math.radians((from_lat + to_lat) * 0.5)), 1.0)
    return (
        min(from_lat, to_lat) - dlat,
        min(from_lon, to_lon) - dlon,
        max(from_lat, to_lat) + dlat,
        max(from_lon, to_lon) + dlon,
    )


def fetch_osm_rail(bbox, timeout=60):
    """Return OSM railway way geometries (lists of lat/lon) in the box."""
    s, w, n, e = bbox
    query = (
        "[out:json][timeout:40];"
        f'way["railway"~"rail|light_rail|narrow_gauge"]({s},{w},{n},{e});'
        "out geom;"
    )
    urls = [
        "https://overpass.openstreetmap.fr/api/interpreter",
        "https://overpass-api.de/api/interpreter",
        "https://overpass.kumi.systems/api/interpreter",
        "https://overpass.private.coffee/api/interpreter",
        "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
    ]
    data = None
    last_err = None
    for url in urls:
        for _attempt in range(2):
            try:
                req = urllib.request.Request(
                    url,
                    data=urllib.parse.urlencode({"data": query}).encode(),
                    headers={"User-Agent": "linux-trainsim-openworld-proof/1.0"},
                )
                with urllib.request.urlopen(req, timeout=timeout) as resp:
                    data = json.load(resp)
                break
            except Exception as exc:  # try the next mirror
                last_err = exc
        if data is not None:
            break
    if data is None:
        raise RuntimeError(f"OSM Overpass fetch failed: {last_err}")
    lines = []
    for el in data.get("elements", []):
        if el.get("type") != "way":
            continue
        pts = [(g["lat"], g["lon"]) for g in el.get("geometry", []) if "lat" in g]
        if len(pts) >= 2:
            lines.append(pts)
    return lines


def _push_u32(wkb, v):
    wkb.extend(struct.pack("<I", v))


def _push_f64(wkb, v):
    wkb.extend(struct.pack("<d", v))


def _gpkg_blob(wkb_type, rings, srs):
    allpts = [p for ring in rings for p in ring]
    xs = [p[0] for p in allpts]
    ys = [p[1] for p in allpts]
    out = bytearray(b"GP")
    out.extend(bytes([0, 0x03]))
    out.extend(struct.pack("<i", srs))
    for v in (min(xs), max(xs), min(ys), max(ys)):
        out.extend(struct.pack("<d", v))
    out.append(1)
    _push_u32(out, wkb_type)
    if wkb_type == 1:
        _push_f64(out, rings[0][0][0]); _push_f64(out, rings[0][0][1])
    elif wkb_type == 2:
        pts = rings[0]
        _push_u32(out, len(pts))
        for x, y in pts:
            _push_f64(out, x); _push_f64(out, y)
    else:
        _push_u32(out, len(rings))
        for ring in rings:
            _push_u32(out, len(ring))
            for x, y in ring:
                _push_f64(out, x); _push_f64(out, y)
    return bytes(out)


def make_os_gpkg(path, rail_lines):
    """Write a tiny GeoPackage with the OS layer names and OSM rail lines."""
    path = Path(path)
    if path.exists():
        path.unlink()
    conn = sqlite3.connect(path)
    conn.execute(
        "CREATE TABLE gpkg_geometry_columns (table_name TEXT, column_name TEXT, "
        "geometry_type_name TEXT, srs_id INTEGER, z INTEGER, m INTEGER)"
    )
    for table, geom_type, extra in OS_TABLES:
        conn.execute(f'CREATE TABLE "{table}" (fid INTEGER PRIMARY KEY, geom BLOB{extra})')
        conn.execute(
            "INSERT INTO gpkg_geometry_columns VALUES (?, 'geom', ?, 4326, 0, 0)",
            (table, geom_type),
        )
    for i, line in enumerate(rail_lines, 1):
        lonlat = [(lon, lat) for lat, lon in line]
        conn.execute(
            "INSERT INTO rail (fid, geom, type) VALUES (?, ?, 'Multi Track')",
            (i, _gpkg_blob(2, [lonlat], 4326)),
        )
    conn.commit()
    conn.close()
    return path


def _bbox(points):
    xs = [p[0] for p in points]; ys = [p[1] for p in points]
    return (min(xs), min(ys), max(xs), max(ys))


def _fill_header(buf, shape_type, env):
    words = len(buf) // 2
    buf[0:4] = struct.pack(">i", 9994)
    buf[24:28] = struct.pack(">i", words)
    buf[28:32] = struct.pack("<i", 1000)
    buf[32:36] = struct.pack("<i", shape_type)
    for k, v in enumerate(env):
        buf[36 + k * 8:44 + k * 8] = struct.pack("<d", v)


def polyline_shp(lines):
    shp = bytearray(100); shx = bytearray(100)
    allpts = [p for line in lines for p in line] or [(0.0, 0.0)]
    offset = 50
    for ri, line in enumerate(lines):
        content = bytearray()
        content.extend(struct.pack("<i", 3))
        content.extend(struct.pack("<4d", *_bbox(line)))
        content.extend(struct.pack("<ii", 1, len(line)))
        for x, y in line:
            content.extend(struct.pack("<2d", x, y))
        shp.extend(struct.pack(">2i", ri + 1, len(content) // 2))
        shp.extend(content)
        shx.extend(struct.pack(">2i", offset, len(content) // 2))
        offset += 4 + len(content) // 2
    _fill_header(shp, 3, _bbox(allpts)); _fill_header(shx, 3, _bbox(allpts))
    return bytes(shp), bytes(shx)


def point_shp(points):
    shp = bytearray(100); shx = bytearray(100)
    allpts = points or [(0.0, 0.0)]
    offset = 50
    for ri, (x, y) in enumerate(points):
        content = struct.pack("<i4d2d", 1, x, y, x, y, x, y)
        shp.extend(struct.pack(">2i", ri + 1, len(content) // 2))
        shp.extend(content)
        shx.extend(struct.pack(">2i", offset, len(content) // 2))
        offset += 4 + len(content) // 2
    _fill_header(shp, 1, _bbox(allpts)); _fill_header(shx, 1, _bbox(allpts))
    return bytes(shp), bytes(shx)


def dbf(fields, rows):
    header_len = 32 + len(fields) * 32 + 1
    record_len = 1 + sum(n for _, n in fields)
    out = bytearray([0x03, 126, 12, 21])
    out.extend(struct.pack("<IHH", len(rows), header_len, record_len))
    out.extend(bytes(20))
    for name, size in fields:
        desc = bytearray(32)
        nb = name.encode()[:11]
        desc[:len(nb)] = nb
        desc[11] = ord("C")
        desc[16] = size
        out.extend(desc)
    out.append(0x0D)
    for row in rows:
        out.append(0x20)
        for i, (_, size) in enumerate(fields):
            text = (row[i] if i < len(row) else "").encode()[:size]
            out.extend(text); out.extend(b" " * (size - len(text)))
    out.append(0x1A)
    return bytes(out)


def make_nwr_zip(path, rail_lines):
    """Write a tiny made-up NWR Track Model zip from OSM rail geometry."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    # One link per OSM way; nodes are the way ends. .prj says WGS84 lon/lat.
    links = [[(lon, lat) for lat, lon in line] for line in rail_lines]
    nodes = []
    for line in rail_lines:
        for lat, lon in (line[0], line[-1]):
            if (lon, lat) not in nodes:
                nodes.append((lon, lat))
    (lshp, lshx) = polyline_shp(links)
    (nshp, nshx) = point_shp(nodes)
    lrows = [[str(i + 1), f"Link {i + 1}"] for i in range(len(links))]
    nrows = [[str(i + 1)] for i in range(len(nodes))]
    prj = 'GEOGCS["WGS 84",DATUM["WGS_1984"],AUTHORITY["EPSG","4326"]]'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("TrackModel/Railway_Links.shp", lshp)
        z.writestr("TrackModel/Railway_Links.shx", lshx)
        z.writestr("TrackModel/Railway_Links.dbf", dbf([("LINK_ID", 10), ("NAME", 24)], lrows))
        z.writestr("TrackModel/Railway_Links.prj", prj)
        z.writestr("TrackModel/Railway_Nodes.shp", nshp)
        z.writestr("TrackModel/Railway_Nodes.shx", nshx)
        z.writestr("TrackModel/Railway_Nodes.dbf", dbf([("NODE_ID", 10)], nrows))
        z.writestr("TrackModel/Railway_Nodes.prj", prj)
    return path


@contextmanager
def proof_workspace():
    """Private temp workspace for fake data and cache. Always removed."""
    d = Path(tempfile.mkdtemp(prefix="linux-trainsim-proof-"))
    try:
        yield d
    finally:
        shutil.rmtree(d, ignore_errors=True)


def prepare(work, rail_lines):
    """Write made-up OS and NWR files for the proof into the workspace."""
    cache = Path(work) / "cache"
    os_dir = cache / "localdata" / "os"
    nwr_dir = cache / "localdata" / "nwr"
    os_dir.mkdir(parents=True, exist_ok=True)
    nwr_dir.mkdir(parents=True, exist_ok=True)
    gpkg = make_os_gpkg(os_dir / "proof_os.gpkg", rail_lines)
    zpath = make_nwr_zip(nwr_dir / "proof_trackmodel.zip", rail_lines)
    return cache, gpkg, zpath



def load_report(path):
    return json.loads(Path(path).read_text())


def pick_site(report, selector):
    sites = report.get("sites", [])
    sel = selector.strip().lower()
    for st in sites:
        if str(st.get("id", "")).lower() == sel:
            return st
    for st in sites:
        hay = f"{st.get('id','')} {st.get('kind','')} {st.get('name','')}".lower()
        if sel in hay:
            return st
    return None


def make_site_views(site, mode="auto"):
    """Three candidate cameras for one reported site, from its own data."""
    x, y, z = site["x"], site["y"], site["z"]
    rx, rz = site.get("rx", 1.0), site.get("rz", 0.0)
    fx, fz = site.get("fx", 0.0), site.get("fz", 1.0)
    ext = max(float(site.get("extent", [20.0])[0]), 4.0)
    g = min(float(site.get("ground", y)), y)
    kind = site.get("kind", "")
    def pt(a, b, dy):
        return [x + rx * a + fx * b, y + dy, z + rz * a + fz * b]
    def look_at(a, b, dy_abs):
        return [x + rx * a + fx * b, dy_abs, z + rz * a + fz * b]
    if kind == "bridge" and mode == "bridge_end":
        # Views of the bridge end from the side, from the track, and low.
        end = -ext * 0.5
        views = [
            ("end_side", pt(12.0, end, max(3.0, g + 2.4 - y)), look_at(0.0, end, y - 0.2)),
            ("end_track", pt(0.0, end - 18.0, max(2.8, g + 3.0 - y)), look_at(0.0, end + 10.0, y - 0.4)),
            ("end_low", pt(-10.0, end, max(1.0, g + 1.0 - y)), look_at(0.0, end, y - 0.6)),
        ]
    elif kind == "bridge":
        views = [
            ("side_deck", pt(30.0, 0.0, max(4.0, g - y + 6.0)), look_at(0.0, 0.0, y + 0.5)),
            ("pier_low", pt(-22.0, 0.0, max(1.0, g + 1.0 - y)), look_at(0.0, 0.0, y - 0.8)),
            ("under_bridge", pt(4.0, -min(ext * 0.25, 40.0), max(1.0, g + 1.0 - y)),
             look_at(0.0, min(ext * 0.25, 40.0), y - 0.8)),
        ]
    elif kind == "tunnel" and mode == "tunnel":
        # Portal face from outside, hill side above the tunnel, track into
        # the opening, and a view from inside the bore looking out.
        end = -ext * 0.5
        opening_y = y - 0.2
        views = [
            ("portal_outside", pt(8.0, end - 18.0, max(3.0, g + 2.6 - y)), look_at(0.0, end, opening_y)),
            ("hill_above", pt(32.0, 0.0, max(10.0, g + 13.0 - y)), look_at(0.0, 8.0, y + 0.5)),
            ("track_in", pt(0.0, end - 22.0, 3.4), look_at(0.0, end + 8.0, opening_y)),
            ("inside_out", pt(0.0, ext * 0.15, 2.6), look_at(0.0, ext * 0.5 + 18.0, opening_y)),
        ]
    elif kind == "switch":
        views = [
            ("side_2m", pt(2.0, 0.0, 2.0), look_at(0.0, 0.0, y + 0.25)),
            ("side_8m", pt(8.0, 0.0, 2.0), look_at(0.0, 0.0, y + 0.25)),
            ("side_2m_other", pt(-2.0, 0.0, 2.0), look_at(0.0, 0.0, y + 0.25)),
            ("side_8m_other", pt(-8.0, 0.0, 2.0), look_at(0.0, 0.0, y + 0.25)),
        ]
    else:
        # Outside the cutting wall and above it, looking down the cutting;
        # then inside the cutting looking along the track.
        views = [
            ("outside_above", pt(34.0, -10.0, 15.0), look_at(0.0, 26.0, y + 0.4)),
            ("along_bed", pt(0.0, -20.0, 3.0), look_at(0.0, 26.0, y + 0.6)),
            ("outside_other", pt(-34.0, -10.0, 15.0), look_at(0.0, 22.0, y + 0.4)),
        ]
    out = []
    base_s = float(site.get("s", 0.0))
    for name, eye, look in views:
        e = list(eye); e[1] = max(e[1], g + 0.8)
        # Keep the streamed world centred where the camera stands, so a view
        # at a far bridge end does not look at unloaded ground.
        along = (e[0] - x) * fx + (e[2] - z) * fz
        out.append({"name": name, "s": base_s + along, "eye": e, "look": look})
    return out



def match_site(full_site, report, tol_m=1.0):
    """Find the same site in a cropped run's report.

    It must have the same kind, the same id or a non-empty matching name, and
    a world position within tol_m metres of the full-route site.
    """
    problems = []
    for st in report.get("sites", []):
        if st.get("kind") != full_site.get("kind"):
            continue
        same_id = st.get("id") == full_site.get("id")
        same_name = bool(full_site.get("name")) and st.get("name") == full_site.get("name")
        if not (same_id or same_name):
            continue
        dx = float(st["x"]) - float(full_site["x"])
        dy = float(st["y"]) - float(full_site["y"])
        dz = float(st["z"]) - float(full_site["z"])
        d = (dx * dx + dy * dy + dz * dz) ** 0.5
        if d <= tol_m:
            return st
        problems.append(f"{st.get('id')} moved {d:.2f} m")
    detail = "; ".join(problems) if problems else "no site of the same kind, id or name"
    raise ValueError(
        f"cropped site does not match the full report site {full_site.get('id')} "
        f"({full_site.get('kind')} {full_site.get('name')!r}): {detail}"
    )


def write_valley_grid(path, site, base_elev, depth_m=14.0, half_deg=0.008, n=41):
    """Write a proof-only height grid with a valley under one site.

    The ground is just below the rail at the edges of the box and drops by
    depth_m in a smooth dip centred on the site. It is used only by the test
    path through OW_PROOF_GROUND_GRID.
    """
    lat, lon = float(site["lat"]), float(site["lon"])
    fx, fz = float(site.get("fx", 0.0)), float(site.get("fz", 1.0))
    south, north = lat - half_deg, lat + half_deg
    west, east = lon - half_deg / max(math.cos(math.radians(lat)), 0.2), lon + half_deg / max(math.cos(math.radians(lat)), 0.2)
    # Keep the rail profile close to the full-route height at the bridge:
    # the valley smoothing lowers the midpoint a little, so the high ground
    # here sits slightly above the old rail level.
    ground_y = float(site["y"]) + 0.5
    heights = []
    for r in range(n):
        la = south + (north - south) * r / (n - 1)
        for c in range(n):
            lo = west + (east - west) * c / (n - 1)
            dz = (la - lat) * 111320.0
            dx = (lo - lon) * 111320.0 * math.cos(math.radians(lat))
            along = dx * fx + dz * fz
            dip = depth_m * math.exp(-((along / 45.0) ** 2))
            heights.append(float(base_elev) + ground_y - dip)
    grid = {"south": south, "north": north, "west": west, "east": east,
            "rows": n, "cols": n, "heights": heights}
    Path(path).write_text(json.dumps(grid))
    return grid

def fetch_osm_cached(cache_dir, bbox, timeout=60):
    cache_dir = Path(cache_dir); cache_dir.mkdir(parents=True, exist_ok=True)
    key = "_".join(f"{v:.4f}" for v in bbox)
    path = cache_dir / f"osm_{key}.json"
    if path.exists():
        return json.loads(path.read_text())
    lines = fetch_osm_rail(bbox, timeout=timeout)
    path.write_text(json.dumps(lines))
    return lines

def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--route", choices=sorted(ROUTES), default="stirling")
    ap.add_argument("--from-lat", type=float); ap.add_argument("--from-lon", type=float)
    ap.add_argument("--to-lat", type=float); ap.add_argument("--to-lon", type=float)
    ap.add_argument("--shots", required=True, help="folder for screenshots (not deleted)")
    ap.add_argument("--binary", default="target/release/linux-trainsim")
    ap.add_argument("--lineside-s", default="")
    ap.add_argument("--lineside-side", default="-1")
    ap.add_argument("--lineside-dist", default="7")
    ap.add_argument("--lineside-height", default="2.8")
    ap.add_argument("--lineside-ahead", default="7")
    ap.add_argument("--auto-only", default="")
    ap.add_argument("--auto-ahead", default="")
    ap.add_argument("--timeout", type=int, default=280)
    ap.add_argument("--site", default="", help="site id, kind or name from the report")
    ap.add_argument("--sites-from-report", nargs="?", const="__auto__", default=None)
    ap.add_argument("--report-only", action="store_true")
    ap.add_argument("--cache-dir", default="/tmp/linux-trainsim-proof-cache")
    ap.add_argument("--view-mode", default="auto")
    ap.add_argument("--made-up-rail", default=None,
                    help="made-up straight rail corridor through LAT,LON, no live fetch")
    ap.add_argument("--made-up-valley", action="store_true",
                    help="write a proof-only ground dip under the chosen bridge site")
    args = ap.parse_args(argv)
    # On a bare machine there is no DISPLAY. Re-run inside proof_display.sh,
    # which starts Xvfb and software Vulkan and removes its temp root.
    if os.environ.get("DISPLAY") is None and os.environ.get("OW_PROOF_DISPLAY") != "1":
        script = Path(__file__).with_name("proof_display.sh")
        env = dict(os.environ)
        env["OW_PROOF_DISPLAY"] = "1"
        return subprocess.call(
            ["bash", str(script), sys.executable, str(Path(__file__).resolve()), *(argv or sys.argv[1:])],
            env=env,
        )
    f_lat, f_lon, t_lat, t_lon = ROUTES[args.route]
    f_lat = args.from_lat if args.from_lat is not None else f_lat
    f_lon = args.from_lon if args.from_lon is not None else f_lon
    t_lat = args.to_lat if args.to_lat is not None else t_lat
    t_lon = args.to_lon if args.to_lon is not None else t_lon
    made_up_corridor = None
    made_up_hill = None
    made_up_lines = None
    if args.made_up_rail:
        mlat, mlon = [float(v) for v in args.made_up_rail.split(",")]
        # Straight east-west rail line: 1.5 km each side, 100 m tunnel.
        def ll(east_m):
            return (mlat, mlon + east_m / (111320.0 * math.cos(math.radians(mlat))))
        made_up_lines = [[ll(y) for y in range(-1500, -49, 25)],
                         [ll(y) for y in range(-50, 51, 25)],
                         [ll(y) for y in range(50, 1501, 25)]]
        f_lat, f_lon = made_up_lines[0][0]
        t_lat, t_lon = made_up_lines[-1][-1]
    cache_dir = Path(args.cache_dir).expanduser(); cache_dir.mkdir(parents=True, exist_ok=True)
    shots = Path(args.shots).resolve(); shots.mkdir(parents=True, exist_ok=True)
    binary = Path(args.binary).resolve()
    if not binary.exists():
        print(f"game binary not found: {binary}", file=sys.stderr)
        return 2
    full_report = cache_dir / f"sites_{args.route}.json"
    cropped = False
    want_full_report = args.report_only and not args.site
    if args.site and not full_report.exists():
        want_full_report = True
    # A small route box around one site is used when the full route report is
    # already cached: the game then only builds around that site.
    map_box = None
    valley_grid = None
    if args.site and full_report.exists() and not args.report_only:
        orig = pick_site(load_report(full_report), args.site)
        if orig is None:
            print(f"site not in report: {args.site}", file=sys.stderr)
            return 2
        lat, lon = float(orig["lat"]), float(orig["lon"])
        dlat = 0.014
        dlon = 0.014 / max(math.cos(math.radians(lat)), 0.2)
        # Keep the full route endpoints and full rail data. Only the map
        # features (roads, buildings, land use) are fetched in a small box.
        map_box = (lat - dlat, lon - dlon, lat + dlat, lon + dlon)
        if args.made_up_valley:
            report_full = load_report(full_report)
            vpath = cache_dir / f"valley_{orig['id']}.json"
            write_valley_grid(vpath, orig, float(report_full.get("base_elev_m", 0.0)))
            valley_grid = vpath
        cropped = True
    bbox = bbox_for(f_lat, f_lon, t_lat, t_lon, 900.0)
    if made_up_lines is not None:
        lines = made_up_lines
        made_up_corridor = cache_dir / "made_up_corridor.json"
        elements = []
        for i, line in enumerate(made_up_lines, 1):
            tags = {"railway": "rail", "gauge": "1435", "usage": "main"}
            if i == 2:
                tags["tunnel"] = "yes"
                tags["layer"] = "-1"
                tags["tunnel:name"] = "Proof Tunnel"
            elements.append({"type": "way", "id": i, "tags": tags,
                             "geometry": [{"lat": la, "lon": lo} for la, lo in line]})
        made_up_corridor.write_text(json.dumps({"elements": elements}))
        # Proof-only smooth hill over the tunnel way, falling to flat ground a
        # short way either side of each portal.
        mdeg_lat = 111320.0
        mdeg_lon = 111320.0 * math.cos(math.radians(mlat))
        half_lat, half_lon = 0.010, 0.032
        rows, cols = 61, 161
        heights = []
        for r in range(rows):
            la = mlat - half_lat + 2.0 * half_lat * r / (rows - 1)
            for c in range(cols):
                lo = mlon - half_lon + 2.0 * half_lon * c / (cols - 1)
                along = (lo - mlon) * mdeg_lon
                heights.append(35.0 * math.exp(-((along / 45.0) ** 2)))
        mhill = cache_dir / "made_up_hill.json"
        made_up_hill = mhill
        mhill.write_text(json.dumps({
            "south": mlat - half_lat, "north": mlat + half_lat,
            "west": mlon - half_lon, "east": mlon + half_lon,
            "rows": rows, "cols": cols, "heights": heights,
        }))
        print(f"proof: made-up hill over tunnel way at {mlat:.5f},{mlon:.5f} (no live fetch)")
        key = "_".join(f"{v:.4f}" for v in bbox)
        (cache_dir / f"osm_{key}.json").write_text(json.dumps(made_up_lines))
        adlat = abs(t_lat - f_lat); adlon = abs(t_lon - f_lon)
        apad_lat = max(adlat * 0.25, 0.015); apad_lon = max(adlon * 0.25, 0.020)
        abox = (min(f_lat, t_lat) - apad_lat, min(f_lon, t_lon) - apad_lon,
                max(f_lat, t_lat) + apad_lat, max(f_lon, t_lon) + apad_lon)
        akey = "_".join(f"{v:.4f}" for v in abox)
        (cache_dir / f"osm_{akey}.json").write_text(json.dumps(made_up_lines))
        print(f"proof: made-up rail corridor through {mlat:.5f},{mlon:.5f} "
              f"start {f_lat:.6f},{f_lon:.6f} end {t_lat:.6f},{t_lon:.6f} (no live fetch)")
    else:
        lines = fetch_osm_cached(cache_dir, bbox)
    if not lines:
        print("no OSM rail ways in the route box", file=sys.stderr)
        return 2
    with proof_workspace() as work:
        cache, gpkg, zpath = prepare(work, lines)
        print(f"proof data: {len(lines)} OSM ways -> {gpkg.name}, {zpath.name} (temp, removed after run)")
        env = dict(os.environ)
        env.update({
            "LINUX_TRAINSIM_OPENWORLD_DIR": str(cache),
            "OW_AUTO_DIR": str(shots),
            "OW_AUTO_FROM_LAT": str(f_lat), "OW_AUTO_FROM_LON": str(f_lon),
            "OW_AUTO_TO_LAT": str(t_lat), "OW_AUTO_TO_LON": str(t_lon),
            "OW_AUTO_LINESIDE_S": args.lineside_s,
            "OW_AUTO_LINESIDE_SIDE": args.lineside_side,
            "OW_AUTO_LINESIDE_DIST": args.lineside_dist,
            "OW_AUTO_LINESIDE_HEIGHT": args.lineside_height,
            "OW_AUTO_LINESIDE_AHEAD": args.lineside_ahead,
            "OW_AUTO_SETTLE": "5",
            "OW_TIME": "2026-06-21T13:00",
            "OW_WEATHER": "clear",
            "OW_WEATHER_OFFLINE": "1",
            "OW_NO_MIPS": "1",
            "OW_ANISO": "1",
        })
        if made_up_corridor is not None:
            env["OW_PROOF_CORRIDOR_FILE"] = str(made_up_corridor)
        if made_up_hill is not None:
            env["OW_PROOF_GROUND_GRID"] = str(made_up_hill)
        if map_box is not None:
            env["OW_PROOF_MAP_BOX"] = ",".join(f"{v:.6f}" for v in map_box)
        if valley_grid is not None:
            env["OW_PROOF_GROUND_GRID"] = str(valley_grid)
        if args.auto_only:
            env["OW_AUTO_ONLY"] = args.auto_only
        if args.auto_ahead:
            env["OW_AUTO_AHEAD"] = args.auto_ahead
        def run_game(extra_env, logname="game.log"):
            e = dict(env); e.update(extra_env)
            proc = subprocess.Popen(
                [str(binary)], cwd=str(work), env=e,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            )
            try:
                out, _ = proc.communicate(timeout=args.timeout)
            except subprocess.TimeoutExpired:
                proc.kill()
                out, _ = proc.communicate()
                (shots / logname).write_text(out)
                print(out[-1500:])
                raise
            (shots / logname).write_text(out)
            print(out[-1500:])
            return proc.returncode
        # Report pass: the world writes every site, then exits at once.
        need_report = want_full_report or args.report_only or (args.site and not args.report_only)
        report_path = full_report if want_full_report and not args.site else (shots / "sites.json")
        if need_report:
            rc = run_game({
                "OW_AUTO_SITE_REPORT": str(report_path),
                "OW_AUTO_REPORT_ONLY": "1",
            }, "report.log")
            if rc != 0:
                print("site report pass failed", file=sys.stderr)
                return rc
            if want_full_report and not args.site:
                print(f"site report: {report_path}")
                return 0
        report = None
        if args.site:
            rp = shots / "sites.json"
            if args.sites_from_report and args.sites_from_report != "__auto__":
                rp = Path(args.sites_from_report)
            if rp.exists():
                report = load_report(rp)
                site = pick_site(report, args.site)
                if cropped:
                    orig = pick_site(load_report(full_report), args.site)
                    try:
                        site = match_site(orig, report)
                    except ValueError as exc:
                        print(str(exc), file=sys.stderr)
                        return 2
                if site is None:
                    print(f"site not found in report: {args.site}", file=sys.stderr)
                    return 2
                views = make_site_views(site, args.view_mode)
                vpath = shots / "site_views.json"
                vpath.write_text(json.dumps(views))
                env["OW_AUTO_SITE_VIEWS"] = str(vpath)
                if not args.auto_only:
                    env["OW_AUTO_ONLY"] = ",".join(f"{5 + i:02d}" for i in range(len(views)))
                print(f"site {site.get('id')} {site.get('kind')} s={site.get('s'):.0f} -> {[v['name'] for v in views]}")
        # Run from the temp folder so nothing is written into the repository.
        return run_game({})


if __name__ == "__main__":
    raise SystemExit(main())
