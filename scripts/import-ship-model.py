#!/usr/bin/env python3
"""Build hologram GLBs from an installed copy of Star Citizen.

  scripts/import-ship-model.py <StarBreaker checkout> <Data.p4k> [ship id ...] [--faces N] [--detail N] [--out DIR] [--work DIR]
  scripts/import-ship-model.py ~/StarBreaker .../LIVE/Data.p4k hull-a hull-b

Writes web/models/<ship id>.glb for each ship (every ship in SHIPS when none are named). Needs a release build of
https://github.com/diogotr7/StarBreaker including dump-ship-clips.rs, and numpy, scipy, scikit-image and
fast-simplification. The game files are only read. --work keeps the large raw exports for the next run.

The exported ship has a node for every mount point, its loadout says which cargo grid each one holds, and the grid's
inventory record gives its size. A mount point is the bottom centre of its grid. Ships that carry cargo unfolded are
first moved to the last frame of the game's own deploy animation.
"""
import argparse
import json
import re
import struct
import subprocess
import tempfile
from pathlib import Path

import fast_simplification
import numpy as np
from scipy import ndimage
from skimage.measure import marching_cubes

SHIP_FILES = "Objects/Spaceships/Ships/"
# Ship id: game entity, then the rigs to pose and the animation that unfolds each.
SHIPS = {
    "caterpillar": ("DRAK_Caterpillar", {}),
    "railen": ("GAMA_Railen", {}),
    "ironclad": ("DRAK_Ironclad", {}),
    "ironclad-assault": ("DRAK_Ironclad_Assault", {}),
    "hull-a": ("MISC_Hull_A", {
        "MISC/Hull_A/exterior/MISC_Hull_A.cga": "misc_hull_a_cargo_deploy",
        "MISC/Hull_A/exterior/Cargo_Plate_Arms/MISC_Hull_A_Cargo_Plates_CHR.chr": "misc_hull_a_cargo_deployed"}),
    "hull-b": ("MISC_Hull_B", {"MISC/hull_b/exterior/misc_hull_b.cga": "misc_hull_b_cargo_deploy"}),
    "hull-c": ("MISC_Hull_C", {
        "MISC/Hull_C/misc_hull_c.cga": "cargo_deploy",
        "MISC/Hull_C/folding_strut_rigging/MISC_Hull_C_FoldingStrut_Inner_CHR.chr": "misc_hull_c_cargo_deploy",
        "MISC/Hull_C/folding_strut_rigging/MISC_Hull_C_FoldingStrut_Outer_CHR.chr": "misc_hull_c_cargo_deploy"}),
    "centaurus": ("RSI_Constellation_Mk5_Centaurus", {
        "RSI/constellation_mk5/exterior/rsi_constellation_mk5_cargo_lift.cga": "door_open"}),
    "c2-herc": ("CRUS_Starlifter_C2", {}),
    "polaris": ("RSI_Polaris", {}),
    "m2-herc": ("CRUS_Starlifter_M2", {}),
    "carrack": ("ANVL_Carrack", {}),
    "reclaimer": ("AEGS_Reclaimer", {}),
    "liberator": ("ANVL_Liberator", {}),
    "890": ("ORIG_890Jump", {}),
    "starfarer": ("MISC_Starfarer", {}),
    "starfarer-gemini": ("MISC_Starfarer_Gemini", {}),
    "hermes": ("RSI_Hermes", {}),
}
# Grids that have a mount point and a size but are missing from the ship's loadout: mount point, then grid record.
UNLISTED = {"890": [("hardpoint_cargogrid_rear", "ORIG_890Jump_CargoGrid_Rear")]}
# The Idris is left out: its loadout names cargo ports, but nothing in the export says where they are.
CELL = 1.25
GAP = 1.6
BOXES = {1: (1, 1, 1), 2: (1, 2, 1), 4: (2, 2, 1), 8: (2, 2, 2), 16: (2, 4, 2), 24: (2, 6, 2), 32: (2, 8, 2)}
STARBOARD, UP, AFT = np.eye(3)
FLOATS = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
WIDTHS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


def rotation(x, y, z, w):
    return np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                     [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                     [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]])


class Model:
    """The parts of a GLB needed here: named nodes, their positions, and triangles."""

    def __init__(self, path):
        data = path.read_bytes()
        size = struct.unpack_from("<I", data, 12)[0]
        self.gltf, self.binary = json.loads(data[20:20 + size]), memoryview(data)[28 + size:]
        self.nodes = self.gltf["nodes"]
        self.names = [node.get("name", "").lower() for node in self.nodes]
        self.children = [node.get("children", []) for node in self.nodes]
        self.roots = self.gltf["scenes"][self.gltf.get("scene", 0)]["nodes"]
        self.local = [self.matrix(node) for node in self.nodes]

    @staticmethod
    def matrix(node):
        if "matrix" in node:
            return np.array(node["matrix"], float).reshape(4, 4).T
        result = np.eye(4)
        result[:3, :3] = rotation(*node.get("rotation", (0, 0, 0, 1))) * node.get("scale", (1, 1, 1))
        result[:3, 3] = node.get("translation", (0, 0, 0))
        return result

    def pose(self, clip):
        """Move every node the clip animates to its last frame. Clip axes are x, -z, y of the model's."""
        found = 0
        for bone in clip["bones"].values():
            for track in bone if isinstance(bone, list) else [bone]:
                for index in [i for i, name in enumerate(self.names) if name == track["source_node_name"].lower()]:
                    found += 1
                    if track["rotation"]:
                        w, x, y, z = track["rotation"][-1]
                        self.local[index][:3, :3] = rotation(x, z, -y, w)
                    if track["position"]:
                        x, y, z = track["position"][-1]
                        self.local[index][:3, 3] = (x, z, -y)
        if not found:
            raise SystemExit(f'No nodes match the animation {clip["name"]}')

    def place_nodes(self):
        self.world, stack = {}, [(root, np.eye(4)) for root in self.roots]
        while stack:
            index, parent = stack.pop()
            self.world[index] = parent @ self.local[index]
            stack += [(child, self.world[index]) for child in self.children[index]]

    def below(self, roots):
        """Every node under the given ones, nearest first."""
        level = list(roots)
        while level:
            yield from level
            level = [child for index in level for child in self.children[index]]

    def accessor(self, index):
        item = self.gltf["accessors"][index]
        view, kind, width = self.gltf["bufferViews"][item["bufferView"]], FLOATS[item["componentType"]], WIDTHS[item["type"]]
        start, row = view.get("byteOffset", 0) + item.get("byteOffset", 0), np.dtype(kind).itemsize * width
        return np.ndarray((item["count"], width), kind, self.binary, start, (view.get("byteStride", row), np.dtype(kind).itemsize))

    def triangles(self):
        """Corners of every triangle in the ship's space, as an array of (triangle, corner, axis)."""
        for index, world in self.world.items():
            node = self.nodes[index]
            if "mesh" not in node or "damagemesh" in self.names[index]:
                continue
            for part in self.gltf["meshes"][node["mesh"]]["primitives"]:
                used, corners = np.unique(self.accessor(part["indices"]), return_inverse=True)
                points = self.accessor(part["attributes"]["POSITION"])[used].astype(float)
                points = np.c_[points, np.ones(len(points))]
                if "skin" in node:
                    skin = self.gltf["skins"][node["skin"]]
                    bind = self.accessor(skin["inverseBindMatrices"]).reshape(-1, 4, 4).transpose(0, 2, 1)
                    joints = np.array([self.world[joint] for joint in skin["joints"]]) @ bind
                    weights = self.accessor(part["attributes"]["WEIGHTS_0"])[used].astype(float)
                    weights /= np.maximum(weights.sum(1, keepdims=True), 1e-9)
                    chosen = joints[self.accessor(part["attributes"]["JOINTS_0"])[used]]
                    points = np.einsum("vj,vjab,vb->va", weights, chosen, points)
                else:
                    points = points @ world.T
                yield points[:, :3][corners.reshape(-1, 3)]


def run(*command):
    return subprocess.run([str(part) for part in command], check=True, capture_output=True, text=True).stdout


def records(tool, archive, kind, pattern):
    text = run(tool, "dcb", "query", kind, "--filter", pattern, "--p4k", archive)
    decoder, found, at = json.JSONDecoder(), {}, 0
    while (at := text.find("{", at)) >= 0:
        record, at = decoder.raw_decode(text, at)
        found[record["_RecordName_"].split(".")[-1].lower()] = record["_RecordValue_"]
    return found


def mounted_items(loadout, entity):
    """Each fitted item with the ports leading to it. Ports of the same name repeat under different parents."""
    listing = loadout[loadout.index(f"EntityClassDefinition.{entity} "):].split("\nEntityClassDefinition.")[0]
    ports = []
    for indent, item, port in re.findall(r"^( +)(\S+) \[([^\]]*)\]", listing, re.M):
        ports[len(indent) // 2 - 1:] = [port.lower()]
        yield item.lower(), list(ports)


def find_mount(model, ports, taken):
    level = model.roots
    for port in ports:
        options = [index for index in model.below(level) if index not in taken]
        level = [index for index in options if model.names[index] == port][:1]
        if not level and port == ports[-1]:
            # The loadout's "Hardpoint_Cargo" and "Hardpoint_Cargo2" are nodes called "hardpoint_cargo_grid" and "..._grid2".
            level = [index for index in options if model.names[index] == port.replace("_cargo", "_cargo_grid")][:1]
        if not level:
            raise SystemExit(f"No node for mount point {'/'.join(ports)}")
    taken.add(level[0])
    return model.world[level[0]]


def largest_box(size):
    """The biggest box a size limit allows. Records list the limit's sides in no fixed order."""
    return max(scu for scu, box in BOXES.items() if all(np.array(sorted(box)) <= sorted(size)))


def place(mount, size, largest):
    """Express a mounted grid as a corner matrix whose x runs to starboard and z to the aft."""
    across, along, up = mount[:3, :3].T
    if abs(along @ AFT) >= abs(across @ AFT) - 0.01:
        length, width, cells = along, across, (size["x"], size["y"])
    else:
        length, width, cells = across, along, (size["y"], size["x"])
    # Boxes that stack along the ship, as on the Hull C, have neither side pointing aft.
    toward = lambda side, *ways: side * np.sign(next(side @ way for way in ways if abs(side @ way) > 0.3))
    width, length = toward(width, STARBOARD, UP, AFT), toward(length, AFT, STARBOARD, UP)
    corner = np.eye(4)
    corner[:3] = np.c_[width, up, length, mount[:3, 3] - width * cells[0] / 2 - length * cells[1] / 2]
    count = lambda metres: round(metres / CELL)
    return {"matrix": corner, "width": count(cells[0]), "height": count(size["z"]), "length": count(cells[1]),
            "max_container_scu": largest_box([count(largest[axis]) for axis in "xyz"])}


def outer_shell(triangles, detail, faces):
    """Fill everything the outside cannot reach, then wrap what is left in a smooth, light mesh."""
    corners = np.concatenate(list(triangles))
    voxel = np.ptp(corners, (0, 1)).max() / detail
    low = corners.min((0, 1)) - 4 * voxel
    shape = np.ceil((corners.max((0, 1)) - low) / voxel).astype(int) + 5
    filled = np.zeros(shape, bool)
    edges = np.linalg.norm(corners - np.roll(corners, 1, 1), axis=2).max(1)
    steps = 2 ** np.ceil(np.log2(np.maximum(edges / (voxel * 0.6), 1))).astype(int)
    for step in np.unique(steps):
        a, b = np.mgrid[0:step + 1, 0:step + 1].reshape(2, -1) / step
        a, b = a[a + b <= 1], b[a + b <= 1]
        weights, chosen = np.c_[1 - a - b, a, b], corners[steps == step]
        batch = max(1, 4_000_000 // len(weights))
        for start in range(0, len(chosen), batch):
            points = np.einsum("wc,tca->twa", weights, chosen[start:start + batch]).reshape(-1, 3)
            filled[tuple(((points - low) / voxel).astype(int).T)] = True
    # Block openings narrower than GAP to find the space around the ship, then let it back in just far
    # enough to touch the hull. Rooms behind a gap or an open door stay filled.
    reach = max(2, round(GAP / 2 / voxel))
    near = ndimage.distance_transform_edt(~filled).astype(np.float32) <= reach
    around, _ = ndimage.label(~near)
    outside = ndimage.binary_dilation(around == around[0, 0, 0], iterations=round(reach * 1.5) + 1, mask=~filled)
    solid = ~outside
    pieces, _ = ndimage.label(solid)
    sizes = np.bincount(pieces.ravel())
    sizes[0] = 0
    solid = (sizes >= sizes.sum() * 0.002)[pieces]
    field = ndimage.gaussian_filter(solid.astype(np.float32), 1)
    vertices, triangles, _, _ = marching_cubes(field, 0.4)
    vertices, triangles = fast_simplification.simplify(
        (low + (vertices + 0.5) * voxel).astype(np.float32), triangles.astype(np.int32), target_count=faces)
    return vertices, triangles


def write(path, vertices, triangles, grids):
    points, corners = vertices.astype("<f4").tobytes(), triangles.astype("<u2").tobytes()
    if len(vertices) > 65535:
        raise SystemExit("Too many vertices; lower --faces")
    data = points + corners + b"\0" * (-len(corners) % 4)
    nodes = [{"name": "hull", "mesh": 0}]
    for grid in grids:
        size = {key: grid[key] for key in ("width", "height", "length", "max_container_scu")}
        nodes.append({"name": "cargogrid_" + grid["name"], "matrix": grid["matrix"].T.round(5).ravel().tolist(),
                      "extras": {**size, "scu": grid["width"] * grid["height"] * grid["length"]}})
    text = json.dumps({
        "asset": {"version": "2.0", "generator": "star-map-companion import-ship-model.py"},
        "scene": 0, "scenes": [{"nodes": list(range(len(nodes)))}], "nodes": nodes,
        "meshes": [{"name": "hull", "primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": len(vertices), "type": "VEC3",
             "min": vertices.min(0).tolist(), "max": vertices.max(0).tolist()},
            {"bufferView": 1, "componentType": 5123, "count": triangles.size, "type": "SCALAR"}],
        "bufferViews": [{"buffer": 0, "byteLength": len(points), "target": 34962},
                        {"buffer": 0, "byteOffset": len(points), "byteLength": len(corners), "target": 34963}],
        "buffers": [{"byteLength": len(data)}]}, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"glTF" + struct.pack("<II", 2, 28 + len(text) + len(data)) + struct.pack("<I", len(text)) + b"JSON"
                     + text + struct.pack("<I", len(data)) + b"BIN\0" + data)


def build(ship, options, work):
    entity, rigs = SHIPS[ship]
    build_folder = options.starbreaker / "target/release"
    tool, raw = build_folder / "starbreaker", work / f"{entity}.glb"
    if not raw.exists():
        run(tool, "entity", "export", f"EntityClassDefinition.{entity}", raw, "--p4k", options.archive,
            "--materials", "none", "--lod", "1", "--no-interior", "--no-lights")
    model = Model(raw)
    if rigs:
        paths = {SHIP_FILES + rig: clip for rig, clip in rigs.items()}
        clips = json.loads(run(build_folder / "examples/dump_clips", options.archive, *paths))
        for path, name in paths.items():
            model.pose(next(clip for clip in clips[path] if clip["name"] == name))
    model.place_nodes()

    items = records(tool, options.archive, "EntityClassDefinition", "*argo*rid*")
    containers = records(tool, options.archive, "InventoryContainer", "*argo*")
    loadout = run(tool, "entity", "loadout", entity, "--p4k", options.archive)
    found = [(ports, containers.get(Path(component["containerParams"]).stem.lower()))
             for item, ports in mounted_items(loadout, entity)
             for component in items.get(item, {}).get("Components", [])
             if component["_Type_"] == "SCItemInventoryContainerComponentParams"]
    found += [([port], containers[record.lower()]) for port, record in UNLISTED.get(ship, [])]
    grids, taken = [], set()
    for ports, record in found:
        # Storage lockers and crafting benches take items smaller than 1 SCU; cargo grids do not.
        kind = record["inventoryType"] if record else {}
        if min(kind.get("minPermittedItemSize", {}).get(axis, 0) for axis in "xyz") < CELL - 0.05:
            continue
        port = ports[-1] if ports[-1].startswith(("hardpoint_cargogrid_", "hardpoint_cargo_")) or len(ports) == 1 else ports[-2]
        name = re.sub(r"^hardpoint_(cargogrid|cargoplate|cargo)_", "", port)
        grids.append({"name": name, **place(find_mount(model, ports, taken), record["interiorDimensions"],
                                            kind["maxPermittedItemSize"])})
    if not grids:
        raise SystemExit(f"No cargo grids found in {entity}'s loadout")
    if len({grid["name"] for grid in grids}) != len(grids):
        raise SystemExit(f"{entity} has cargo grids with the same name")

    vertices, triangles = outer_shell(model.triangles(), options.detail, options.faces)
    target = options.out / f"{ship}.glb"
    write(target, vertices, triangles, grids)
    total = sum(grid["width"] * grid["height"] * grid["length"] for grid in grids)
    print(f"{ship}: {len(triangles)} faces, {target.stat().st_size // 1024} KB, {len(grids)} grids, {total} SCU")
    for grid in grids:
        middle = (grid["matrix"] @ [grid["width"] * CELL / 2, grid["height"] * CELL / 2, grid["length"] * CELL / 2, 1])[:3]
        print(f'  {grid["name"]} {grid["width"]}x{grid["height"]}x{grid["length"]} max {grid["max_container_scu"]}'
              f' centre {middle.round(2).tolist()} up {grid["matrix"][:3, 1].round(2).tolist()}')


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("starbreaker", type=Path)
    parser.add_argument("archive", type=Path)
    parser.add_argument("ships", nargs="*", metavar="ship id")
    parser.add_argument("--faces", type=int, default=5000)
    parser.add_argument("--detail", type=int, default=400, help="samples along the ship's longest side")
    parser.add_argument("--out", type=Path, default=Path(__file__).resolve().parent.parent / "web/models")
    parser.add_argument("--work", type=Path)
    options = parser.parse_args()
    if unknown := set(options.ships) - set(SHIPS):
        parser.error(f"unknown ship: {', '.join(sorted(unknown))}")
    with tempfile.TemporaryDirectory() as folder:
        work = options.work or Path(folder)
        work.mkdir(parents=True, exist_ok=True)
        for ship in options.ships or SHIPS:
            build(ship, options, work)


main()
