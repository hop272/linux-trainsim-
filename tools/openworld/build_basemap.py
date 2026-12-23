#!/usr/bin/env python3
"""Build assets/openworld/basemap.bin from Natural Earth 1:50m shapefiles.

Natural Earth is public domain (naturalearthdata.com).  The output is a
small, flat binary file used as the map background in Open World Mode:

  magic  b"LTBM1"
  u32    land polygon count      polygons: u32 ring count, rings: u32 point count, points: i32 lon_e5, i32 lat_e5
  u32    lake polygon count      same shape
  u32    border line count       lines: u32 point count, points: i32 lon_e5, i32 lat_e5

Usage: build_basemap.py <folder with the unzipped Natural Earth folders> <out.bin>
"""
import struct
import sys
from pathlib import Path

SCALE = 100_000


def read_shp(path):
    """Yield (shape_type, parts) where parts is a list of rings/lines of (lon, lat)."""
    data = Path(path).read_bytes()
    pos = 100
    while pos + 8 <= len(data):
        _rec_no, rec_len = struct.unpack(">ii", data[pos : pos + 8])
        pos += 8
        body = data[pos : pos + rec_len * 2]
        pos += rec_len * 2
        if len(body) < 4:
            continue
        shape_type = struct.unpack("<i", body[:4])[0]
        if shape_type == 0:
            continue
        if shape_type in (5, 15, 25):  # Polygon / PolygonZ / PolygonM
            num_parts, num_points = struct.unpack("<ii", body[36:44])
            parts = struct.unpack(f"<{num_parts}i", body[44 : 44 + 4 * num_parts])
            off = 44 + 4 * num_parts
            pts = struct.unpack(f"<{num_points * 2}d", body[off : off + 16 * num_points])
            rings = []
            for i in range(num_parts):
                start = parts[i]
                end = parts[i + 1] if i + 1 < num_parts else num_points
                rings.append([(pts[2 * j], pts[2 * j + 1]) for j in range(start, end)])
            yield shape_type, rings
        elif shape_type in (3, 13, 23):  # PolyLine / PolyLineZ / PolyLineM
            num_parts, num_points = struct.unpack("<ii", body[36:44])
            parts = struct.unpack(f"<{num_parts}i", body[44 : 44 + 4 * num_parts])
            off = 44 + 4 * num_parts
            pts = struct.unpack(f"<{num_points * 2}d", body[off : off + 16 * num_points])
            lines = []
            for i in range(num_parts):
                start = parts[i]
                end = parts[i + 1] if i + 1 < num_parts else num_points
                lines.append([(pts[2 * j], pts[2 * j + 1]) for j in range(start, end)])
            yield shape_type, lines


def simplify(ring, tol):
    """Douglas-Peucker on lon/lat, keeping closed rings closed."""
    closed = ring[0] == ring[-1] and len(ring) > 2
    pts = ring[:-1] if closed else ring
    if len(pts) < 4:
        return ring
    keep = [False] * len(pts)
    keep[0] = keep[-1] = True
    stack = [(0, len(pts) - 1)]
    t2 = tol * tol
    while stack:
        a, b = stack.pop()
        ax, ay = pts[a]
        bx, by = pts[b]
        dx, dy = bx - ax, by - ay
        den = dx * dx + dy * dy
        best, best_i = -1.0, -1
        for i in range(a + 1, b):
            px, py = pts[i]
            if den == 0:
                d = (px - ax) ** 2 + (py - ay) ** 2
            else:
                t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / den))
                d = (px - (ax + t * dx)) ** 2 + (py - (ay + t * dy)) ** 2
            if d > best:
                best, best_i = d, i
        if best > t2 and best_i > 0:
            keep[best_i] = True
            stack.append((a, best_i))
            stack.append((best_i, b))
    out = [p for p, k in zip(pts, keep) if k]
    if closed:
        out.append(out[0])
    return out


def encode_ring(ring, tol):
    # Drop duplicate neighbours and simplify.
    pts = []
    for lon, lat in ring:
        p = (int(round(lon * SCALE)), int(round(lat * SCALE)))
        if not pts or pts[-1] != p:
            pts.append(p)
    rr = [(x / SCALE, y / SCALE) for x, y in pts]
    rr = simplify(rr, tol)
    return [(int(round(x * SCALE)), int(round(y * SCALE))) for x, y in rr]


def main():
    src = Path(sys.argv[1])
    out = Path(sys.argv[2])
    tol = 0.006

    def find(name, ext):
        hits = list(src.rglob(f"{name}.{ext}"))
        if not hits:
            raise SystemExit(f"missing {name}.{ext} under {src}")
        return hits[0]

    land = []
    for _t, rings in read_shp(find("ne_50m_land", "shp")):
        enc = [encode_ring(r, tol) for r in rings]
        enc = [r for r in enc if len(r) >= 4]
        if enc:
            land.append(enc)

    lakes = []
    for _t, rings in read_shp(find("ne_50m_lakes", "shp")):
        enc = [encode_ring(r, tol) for r in rings]
        enc = [r for r in enc if len(r) >= 4]
        if enc:
            lakes.append(enc)

    borders = []
    for _t, lines in read_shp(find("ne_50m_admin_0_boundary_lines_land", "shp")):
        for line in lines:
            enc = encode_ring(line, 0.02)
            if len(enc) >= 2:
                borders.append(enc)

    def write_pts(buf, ring):
        buf.write(struct.pack(f"<{len(ring) * 2}i", *[v for p in ring for v in p]))

    buf = bytearray()
    buf += b"LTBM1"
    buf += struct.pack("<I", len(land))
    for poly in land:
        buf += struct.pack("<I", len(poly))
        for ring in poly:
            buf += struct.pack("<I", len(ring))
            write_pts(_Buf(buf), ring)
    buf += struct.pack("<I", len(lakes))
    for poly in lakes:
        buf += struct.pack("<I", len(poly))
        for ring in poly:
            buf += struct.pack("<I", len(ring))
            write_pts(_Buf(buf), ring)
    buf += struct.pack("<I", len(borders))
    for line in borders:
        buf += struct.pack("<I", len(line))
        write_pts(_Buf(buf), line)

    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(bytes(buf))
    npts = sum(len(r) for p in land for r in p) + sum(len(r) for p in lakes for r in p) + sum(len(l) for l in borders)
    print(f"wrote {out}: {len(buf)} bytes, {len(land)} land, {len(lakes)} lake, {len(borders)} border, {npts} points")


class _Buf:
    """Minimal writer adapter so struct.pack bytes land in the bytearray."""

    def __init__(self, target):
        self.target = target

    def write(self, data):
        self.target += data


if __name__ == "__main__":
    main()
