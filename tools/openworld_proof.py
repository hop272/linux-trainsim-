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
    "rannoch": (56.7306, -4.4482, 56.7610, -4.6890),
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
        "https://overpass-api.de/api/interpreter",
        "https://overpass.kumi.systems/api/interpreter",
        "https://overpass.private.coffee/api/interpreter",
        "https://overpass.openstreetmap.fr/api/interpreter",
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
    bbox = bbox_for(f_lat, f_lon, t_lat, t_lon)
    lines = fetch_osm_rail(bbox)
    if not lines:
        print("no OSM rail ways in the route box", file=sys.stderr)
        return 2
    shots = Path(args.shots).resolve(); shots.mkdir(parents=True, exist_ok=True)
    binary = Path(args.binary).resolve()
    if not binary.exists():
        print(f"game binary not found: {binary}", file=sys.stderr)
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
        if args.auto_only:
            env["OW_AUTO_ONLY"] = args.auto_only
        if args.auto_ahead:
            env["OW_AUTO_AHEAD"] = args.auto_ahead
        # Run from the temp folder so nothing is written into the repository.
        proc = subprocess.run(
            [str(binary)], cwd=str(work), env=env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            timeout=args.timeout,
        )
        (shots / "game.log").write_text(proc.stdout)
        print(proc.stdout[-2000:])
        return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
