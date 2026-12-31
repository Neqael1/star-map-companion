#!/usr/bin/env python3
"""Build hologram GLBs from an installed copy of Star Citizen.

  scripts/import-ship-model.py <StarBreaker checkout> <Data.p4k> [ship id ...] [--faces N] [--detail N] [--out DIR] [--work DIR]
  scripts/import-ship-model.py ~/StarBreaker .../LIVE/Data.p4k hull-a hull-b
  scripts/import-ship-model.py ~/StarBreaker .../LIVE/Data.p4k --facts

Writes web/models/<ship id>.glb for each ship (every one when none are named). Needs a release build of
https://github.com/diogotr7/StarBreaker including dump-ship-clips.rs, and numpy, scipy, scikit-image and
fast-simplification. The game files are only read. --work keeps the large raw exports for the next run.
The hulls are simplified from the game's models, which belong to Cloud Imperium Games.

Ships that carry cargo are in SHIPS. Every other vehicle is only in data/hulls.json: its first class is the game
entity, and "model" names another hull's file when the two look the same. To add one, write its id, name,
manufacturer, classes and model there, build the model, and let --facts fill in the kind, shield sides and size.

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
from xml.etree import ElementTree

import fast_simplification
import numpy as np
from scipy import ndimage
from skimage.measure import marching_cubes

ROOT = Path(__file__).resolve().parent.parent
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
    "idris-p": ("AEGS_Idris_P", {}),
    "idris-m": ("AEGS_Idris_M", {}),
    "moth": ("ARGO_MOTH", {}),
    "starlancer-max": ("MISC_Starlancer_Max", {}),
    "a2-herc": ("CRUS_Starlifter_A2", {}),
    "raft": ("ARGO_RAFT", {}),
    "asgard": ("ANVL_Asgard", {}),
    "taurus": ("RSI_Constellation_Taurus_GS", {}),
    "zeus-cl": ("RSI_Zeus_CL", {}),
    "freelancer-max": ("MISC_Freelancer_MAX", {}),
    "msr": ("CRUS_Star_Runner", {}),
    "tyilui": ("GAMA_Tyilui", {}),
    "starlancer-tac": ("MISC_Starlancer_TAC", {}),
    "andromeda": ("RSI_Constellation_Andromeda_GS", {}),
    "aquila": ("RSI_Constellation_Aquila_GS", {}),
    "perseus": ("RSI_Perseus", {}),
    "valkyrie": ("ANVL_Valkyrie", {}),
    "phoenix": ("RSI_Constellation_Phoenix_GS", {}),
    "retaliator": ("AEGS_Retaliator", {}),
    "corsair": ("DRAK_Corsair", {}),
    "freelancer": ("MISC_Freelancer", {}),
    "hammerhead": ("AEGS_Hammerhead_GS", {}),
    "tiburon": ("AEGS_Tiburon", {}),
    "c1-spirit": ("CRUS_Spirit_C1", {}),
    "golem-ox": ("DRAK_Golem_OX", {}),
    "galaxy-base": ("RSI_Galaxy", {}),
    "galaxy-cargo": ("RSI_Galaxy_TEMP_Cargo", {}),
    "cutlass-black": ("DRAK_Cutlass_Black", {}),
    "600i": ("ORIG_600i", {}),
    "400i": ("ORIG_400i", {}),
    "freelancer-dur": ("MISC_Freelancer_DUR", {}),
    "freelancer-mis": ("MISC_Freelancer_MIS", {}),
    "mole": ("ARGO_MOLE", {}),
    "prowler-utility": ("ESPR_Prowler_Utility", {}),
    "hyun": ("GAMA_Hyun", {}),
    "shiv": ("GLSN_Shiv", {}),
    "apollo-medivac": ("RSI_Apollo_Medivac", {}),
    "apollo-triage": ("RSI_Apollo_Triage", {}),
    "zeus-es": ("RSI_Zeus_ES", {}),
    "nomad": ("CNOU_Nomad", {}),
    "600i-touring": ("ORIG_600i_Touring", {}),
    "mpuv-t": ("ARGO_MPUV_1T", {}),
    "fortune": ("MISC_Fortune", {}),
    "srv": ("ARGO_SRV", {}),
    "clipper": ("DRAK_Clipper", {}),
    "cutlass-blue": ("DRAK_Cutlass_Blue", {}),
    "cutlass-red": ("DRAK_Cutlass_Red", {}),
    "vulture": ("DRAK_Vulture", {}),
    "315p": ("ORIG_315p", {}),
    "avenger-titan": ("AEGS_Avenger_Titan", {}),
    "intrepid": ("CRUS_Intrepid", {}),
    "300i": ("ORIG_300i", {}),
    "aurora-2-cargo": ("RSI_Aurora_Mk2", {}),
    "syulen": ("GAMA_Syulen", {}),
    "reliant-kore": ("MISC_Reliant", {}),
    "135c": ("ORIG_135c", {}),
    "aurora-cl": ("RSI_Aurora_GS_CL", {}),
    "aurora-se": ("RSI_Aurora_GS_SE", {}),
    "salvation": ("RSI_Salvation", {}),
    "c8-pisces": ("ANVL_C8_Pisces", {}),
    "c8x-pisces": ("ANVL_C8X_Pisces_Expedition", {}),
    "paladin": ("ANVL_Paladin", {}),
    "csv-sm": ("ARGO_CSV_Cargo", {}),
    "mustang-alpha": ("CNOU_Mustang_Alpha", {}),
    "cutter": ("DRAK_Cutter", {}),
    "325a": ("ORIG_325a", {}),
    "350r": ("ORIG_350r", {}),
    "aurora-es": ("RSI_Aurora_GS_ES", {}),
    "aurora-ln": ("RSI_Aurora_GS_LN", {}),
    "aurora-lx": ("RSI_Aurora_GS_LX", {}),
    "aurora-mr": ("RSI_Aurora_GS_MR", {}),
    "redeemer": ("AEGS_Redeemer", {}),
    "f7c-hornet-2": ("ANVL_Hornet_F7C_Mk2", {}),
    "mpuv-c": ("ARGO_MPUV", {}),
    "cutter-rambler": ("DRAK_Cutter_Rambler", {}),
    "cutter-scout": ("DRAK_Cutter_Scout", {}),
    "greycat-mfc": ("GRIN_MFC", {}),
    "100i": ("ORIG_100i", {}),
    "125a": ("ORIG_125a", {}),
    "m80": ("ORIG_m80", {}),
    "aurora-2": ("RSI_Aurora_Mk2", {}),
    "mule": ("DRAK_Mule", {}),
    "utv": ("GRIN_UTV", {}),
    "reliant-tana": ("MISC_Reliant_Tana", {}),
    "cyclone": ("TMBL_Cyclone", {}),
}
# Cargo modules to fit in place of the default ones, by port. A module without a model of its own needs the port of
# the part that has one.
FITTED = {
    "retaliator": {"hardpoint_front_module": ("AEGS_Retaliator_Module_Front_Cargo", "hardpoint_front_cargo_lift"),
                   "hardpoint_rear_module": ("AEGS_Retaliator_Module_Rear_Cargo", "hardpoint_lift")},
    "aurora-2-cargo": {"hardpoint_module": ("RSI_Aurora_Mk2_Module_Cargo", None)},
    "mpuv-t": {"hardpoint_module": ("ARGO_MPUV_Module_1T_CargoGrid", None)},
}
MAY_CARRY = re.compile(r"^(?!controlpanel|.*cargogrid).*(cargo|_lift|elevator|filler|_module|_rack)")
CELL = 1.25
GAP = 1.6
# Vehicles shorter than this many metres get finer samples and fewer faces.
SMALL = 9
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

    def place_nodes(self, base=None):
        """Work out every node's place in the ship. A separate module starts from the mount point it is fitted to."""
        turn = np.eye(4) if base is None else base @ np.linalg.inv(self.local[self.roots[0]])
        self.world, stack = {}, [(root, turn) for root in self.roots]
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


class GameData:
    """Item records: what is fitted where, how each port attaches to its item, and which items hold cargo."""

    def __init__(self, tool, archive, work):
        self.tool, self.archive, self.work = tool, archive, work
        self.loadouts = self.table("SEntityComponentDefaultLoadoutParams", "loadout")
        self.ports = self.table("SItemPortContainerComponentParams", "Ports")
        self.containers = self.table("SCItemInventoryContainerComponentParams", "containerParams")
        # Loadouts refer to records in any letter case, but looking one up needs the exact name.
        self.names, self.full = self.table(None, "Category", names=True), {}
        if not (work / "Data").exists():
            run(tool, "p4k", "extract", "-o", work, "--filter", "**/Scripts/Loadouts/**/*.xml", "--convert", "cryxml", "--p4k", archive)
        self.files = {str(path.relative_to(work / "Data")).lower(): path for path in (work / "Data").rglob("*.xml")}

    def table(self, component, field, names=False):
        path = self.work / f"{field}.tsv"
        if not path.exists():
            within = f"Components[{component}]." if component else ""
            path.write_text(run(self.tool, "dcb", "query", f"EntityClassDefinition.{within}{field}", "--p4k", self.archive))
        found = {}
        for line in path.read_text().splitlines():
            record, tab, value = line.partition("\t")
            name = record.split(".")[-1]
            if names and tab:
                found[name.lower()] = name
            elif tab:
                found.setdefault(name.lower(), []).append(value)
        return found

    def record(self, name):
        """A whole record. The tables leave some out, ships among them."""
        if name not in self.full:
            text = run(self.tool, "dcb", "query", "EntityClassDefinition", "--filter", f"*.{self.names[name]}", "--p4k", self.archive)
            self.full[name] = json.JSONDecoder().raw_decode(text, text.index("{"))[0]["_RecordValue_"]
        return self.full[name]

    def component(self, name, kind):
        return next((part for part in self.record(name).get("Components", []) if part and part["_Type_"] == kind), {})

    def loadout(self, name, whole):
        # The tables write some references out in full, without the name of what they refer to.
        if name in self.loadouts and '"entityClassReference":{' not in self.loadouts[name][0]:
            return json.loads(self.loadouts[name][0])
        return self.component(name, "SEntityComponentDefaultLoadoutParams").get("loadout") if whole else None

    def port(self, name, port, whole):
        """The node a port hangs from and its offset there, when the item's record gives them."""
        rows = [json.loads(value) for value in self.ports.get(name, [])]
        if not rows and whole:
            rows = self.component(name, "SItemPortContainerComponentParams").get("Ports") or []
        rows = [row for entry in rows for row in (entry if isinstance(entry, list) else [entry])]
        found = next((row for row in rows if row["Name"].lower() == port), None)
        helper = ((found or {}).get("AttachmentImplementation") or {}).get("Helper")
        if not helper:
            return port, np.eye(4)
        offset, matrix = helper["Helper"]["Offset"], np.eye(4)
        turn = np.radians([offset["Rotation"][axis] for axis in "xyz"])
        matrix[:3, :3] = np.linalg.multi_dot([
            rotation(*np.sin(turn[axis] / 2) * np.eye(3)[axis], np.cos(turn[axis] / 2)) for axis in (2, 1, 0)])
        matrix[:3, 3] = [offset["Position"][axis] for axis in "xyz"]
        return helper["Helper"]["Name"].lower(), matrix

    def entries(self, loadout):
        """(port, item, its own loadout) for each fitted item in a record's or a file's loadout."""
        if not loadout:
            return
        if path := loadout.get("loadoutPath"):
            file = self.files.get(path.lower())
            items = ElementTree.parse(file).getroot().find("Items") if file else None
            yield from self.file_entries(items)
        for entry in loadout.get("entries") or []:
            item = entry["entityClassName"] or Path(str(entry["entityClassReference"] or "").split("/")[-1]).stem
            yield entry["itemPortName"].lower(), item.lower(), list(self.entries(entry["loadout"]))

    def file_entries(self, items):
        for item in items if items is not None else []:
            name = (item.get("itemName") or "").lower()
            yield (item.get("portName") or "").lower(), name, list(self.file_entries(item.find("Items")))

    def fitted(self, name, fitted=(), swaps={}, path=(), whole=True):
        """Every item on a ship with the steps leading to it: (port, node, offset)."""
        entries = {port: (item, own) for port, item, own in self.entries(self.loadout(name, whole))}
        entries.update({port: (item, own) for port, item, own in fitted})
        if not path:
            entries.update({port: (item.lower(), []) for port, item in swaps.items()})
        for port, (item, own) in entries.items():
            if not item or len(path) > 5:
                continue
            steps = (*path, (port, *self.port(name, port, whole)))
            yield item, steps
            # Reading a whole record is slow, so only do it for items that may carry a grid.
            yield from self.fitted(item, own, path=steps, whole=port in swaps or bool(MAY_CARRY.search(item)))

    def grid(self, item):
        """The size of a cargo grid item. Lockers and crafting benches take items under 1 SCU; cargo grids do not."""
        for value in self.containers.get(item, []):
            box = json.loads(value) if value.startswith("{") else {}
            kind = box.get("inventoryType") or {}
            least, most = (min((kind.get(limit) or {}).get(axis) or 0 for axis in "xyz") for limit in ("minPermittedItemSize", "maxPermittedItemSize"))
            # Some leave the smallest item at zero.
            if min(least or (most if kind.get("isExternalContainer") else 0), most) >= CELL - 0.05:
                return box["interiorDimensions"], kind["maxPermittedItemSize"]
        return None


def find_mount(model, steps, taken):
    """Follow the ports down the ship's nodes. An item with no model of its own has no nodes either."""
    level, world = model.roots, np.eye(4)
    for port, node, offset in steps:
        options = [index for index in model.below(level) if (index, port) not in taken]
        found = next((index for name in (node, port) if name for index in options if model.names[index] == name), None)
        if found is None and node:
            # A module without a model of its own leaves what it holds, such as a lift, elsewhere in the ship.
            found = next((index for index in model.below(model.roots)
                          if (index, port) not in taken and model.names[index] == node), None)
        if found is None and node:
            raise SystemExit(f"No node for mount point {'/'.join(step[0] for step in steps)}")
        if found is not None:
            level, world = [found], model.world[found]
        world = world @ offset
    if found is not None:
        taken.add((found, port))
    return world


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
    # A few records leave loose parts a kilometre away.
    low, high = np.percentile(corners, (1, 99), axis=(0, 1))
    spread = (high - low).max()
    corners = corners[((corners > low - spread) & (corners < high + spread)).all((1, 2))]
    size = np.ptp(corners, (0, 1)).max()
    small = size < SMALL
    voxel = max(size / detail, 0.015 if small else 0.03)
    faces = faces * 4 // 5 if small else faces
    # Block openings narrower than GAP to find the space around the ship. Small vehicles need a smaller one.
    reach = max(2, round(min(GAP, size * 0.08) / 2 / voxel))
    margin = reach + 4
    low = corners.min((0, 1)) - margin * voxel
    shape = np.ceil((corners.max((0, 1)) - low) / voxel).astype(int) + margin + 1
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
    # Let the outside back in just far enough to touch the hull. Rooms behind a gap or an open door stay filled.
    near = ndimage.distance_transform_edt(~filled).astype(np.float32) <= reach
    around, _ = ndimage.label(~near)
    outside = ndimage.binary_dilation(around == around[0, 0, 0], iterations=round(reach * 1.5) + 1, mask=~filled)
    field = ndimage.gaussian_filter((~outside).astype(np.float32), 1)
    # Leave out loose scraps, such as the tip of an aerial too thin to be kept whole.
    pieces, _ = ndimage.label(field > 0.4)
    sizes = np.bincount(pieces.ravel())
    sizes[0] = 0
    field[(pieces > 0) & (sizes < sizes.sum() * 0.002)[pieces]] = 0
    vertices, triangles, _, _ = marching_cubes(field, 0.4)
    vertices, triangles = (low + (vertices + 0.5) * voxel).astype(np.float32), triangles.astype(np.int32)
    # Going straight to the usual effort of 7 leaves some hulls a crude lump. Busy ones need more than that.
    for effort in range(1, 11):
        if len(triangles) > faces:
            vertices, triangles = fast_simplification.simplify(vertices, triangles, target_count=faces, agg=effort)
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


def read_hulls():
    return json.loads((ROOT / "data/hulls.json").read_text())["hulls"]


def own_models():
    """The game entity of each hull without a cargo grid that has a model of its own."""
    return {hull["id"]: hull["classes"][0] for hull in read_hulls()
            if hull["id"] not in SHIPS and hull["model"] == f'/models/{hull["id"]}.glb'}


def write_facts(game):
    """Fill in what the game's files and the finished models say about every hull."""
    hulls = read_hulls()
    names = {"Bubble": "bubble", "FrontBack": "front-back", "Quadrant": "quadrant"}
    faces = game.table("SCItemShieldEmitterParams", "FaceType")
    movement = game.table("VehicleComponentParams", "movementClass")
    hovering = game.table("VehicleComponentParams", "isGravlevVehicle")
    for hull in hulls:
        entity = (SHIPS[hull["id"]][0] if hull["id"] in SHIPS else hull["classes"][0]).lower()
        # Suits have no movement class. They walk.
        flies = movement.get(entity) == ["Spaceship"]
        hull["kind"] = "hover" if flies and hovering[entity] == ["true"] else "ship" if flies else "ground"
        shields = [faces[item][0] for _, item, _ in game.entries(game.loadout(entity, True)) if item in faces]
        hull["shield"] = names[shields[0]] if shields else None
        # The game's own dimensions are room to spawn in: often far off, and in no fixed order.
        box = Model(ROOT / f'web{hull["model"]}').gltf["accessors"][0]
        width, height, length = (round(high - low, 1) for low, high in zip(box["min"], box["max"]))
        hull["size"] = {"length": length, "width": width, "height": height}
    order = lambda hull: (hull["manufacturer"].lower(), hull["name"].lower())
    lines = [json.dumps(hull, ensure_ascii=False, separators=(",", ":")) for hull in sorted(hulls, key=order)]
    (ROOT / "data/hulls.json").write_text('{"hulls":[\n' + ",\n".join(lines) + "\n]}\n")


def build(ship, options, work, game):
    entity, rigs = SHIPS.get(ship) or (own_models()[ship], {})
    build_folder = options.starbreaker / "target/release"
    tool = build_folder / "starbreaker"

    def export(name):
        raw = work / f"{name}.glb"
        if not raw.exists():
            run(tool, "entity", "export", f"EntityClassDefinition.{name}", raw, "--p4k", options.archive,
                "--materials", "none", "--lod", "1", "--no-interior", "--no-lights")
        return Model(raw)

    model = export(entity)
    if rigs:
        paths = {SHIP_FILES + rig: clip for rig, clip in rigs.items()}
        clips = json.loads(run(build_folder / "examples/dump_clips", options.archive, *paths))
        for path, name in paths.items():
            model.pose(next(clip for clip in clips[path] if clip["name"] == name))
    model.place_nodes()
    # The export has the default modules, so the cargo ones are exported on their own and put in the same place.
    modules, swaps = {}, FITTED.get(ship, {})
    for port, (item, inner) in swaps.items():
        steps = [(port, *game.port(entity.lower(), port, True))]
        if inner:
            steps.append((inner, *game.port(item.lower(), inner, False)))
            item = next(game.names[part] for way, part, _ in game.entries(game.loadout(item.lower(), False)) if way == inner)
        modules[port] = export(item), len(steps)
        modules[port][0].place_nodes(find_mount(model, steps, set()))

    parts = [model, *(module for module, _ in modules.values())]
    grids, taken = [], {part: set() for part in parts}
    carried = game.fitted(entity.lower(), swaps={port: item for port, (item, _) in swaps.items()}) if ship in SHIPS else ()
    for item, steps in carried:
        if not (size := game.grid(item)):
            continue
        ports = [port for port, _, _ in steps]
        part, inside = modules.get(ports[0], (model, 0))
        port = ports[-1] if ports[-1].startswith(("hardpoint_cargogrid_", "hardpoint_cargo_", "cargogrid_")) or len(ports) == 1 else ports[-2]
        name = re.sub(r"^(hardpoint_)?(cargogrid|cargoplate|cargo)_", "", port)
        # Lifts and arms on both sides of a ship each call their own port the same.
        name = next(way for way in (name, f"{ports[0].removeprefix('hardpoint_')}_{name}", *(f"{name}_{n}" for n in range(2, 99)))
                    if way not in {grid["name"] for grid in grids})
        grids.append({"name": name, **place(find_mount(part, steps[inside:], taken[part]), *size)})
    if ship in SHIPS and not grids:
        raise SystemExit(f"No cargo grids found in {entity}'s loadout")

    corners = (corners for part in parts for corners in part.triangles())
    vertices, triangles = outer_shell(corners, options.detail, options.faces)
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
    parser.add_argument("--out", type=Path, default=ROOT / "web/models")
    parser.add_argument("--work", type=Path)
    parser.add_argument("--facts", action="store_true", help="only update the kind, shield sides and size in data/hulls.json")
    options = parser.parse_args()
    ships = options.ships or [*SHIPS, *own_models()]
    if unknown := set(ships) - {*SHIPS, *own_models()}:
        parser.error(f"unknown ship: {', '.join(sorted(unknown))}")
    with tempfile.TemporaryDirectory() as folder:
        work = options.work or Path(folder)
        work.mkdir(parents=True, exist_ok=True)
        game = GameData(options.starbreaker / "target/release/starbreaker", options.archive, work)
        if options.facts:
            return write_facts(game)
        for ship in ships:
            build(ship, options, work, game)


main()
