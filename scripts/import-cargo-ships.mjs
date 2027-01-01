// Rebuilds data/cargo-ships.json from a checkout of github.com/sccargospace/sc-cargo.space (MIT).
//   git clone https://github.com/sccargospace/sc-cargo.space /tmp/sc-cargo
//   git -C /tmp/sc-cargo checkout <COMMIT below>
//   node scripts/import-cargo-ships.mjs /tmp/sc-cargo
// Ships that have a hull model take their layout from the game's own files and are kept as they are.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { CRATE_SIZES } from "../web/crate-fit.js";

const COMMIT = "1a09a8e32a105fe0ea65c24b8319a006b3b74ffe";
const DATA = new URL("../data/cargo-ships.json", import.meta.url);

const SKIPPED = {
  arrastra: "concept", auxilia: "concept", hull_d: "concept", hull_e: "concept",
  merchantman: "concept", pioneer: "concept", zues_mr: "concept",
  galaxy_medical: "4 SCU more than the base ship, all in the medical module",
  f7c_hornet: "no cargo grid in the live game data",
};

const NAMES = {
  aurora_2: "Aurora Mk II", aurora_2_cargo: "Aurora Mk II (cargo module)", galaxy_cargo: "Galaxy (cargo module)",
  greycat_mfc: "MFC", mule: "Mule", raft: "RAFT", retaliator: "Retaliator (cargo modules)",
};

// The same ship as another one, with a module in it. The game may report the ship without saying so.
const MODULE_OF = { aurora_2_cargo: "aurora-2", galaxy_cargo: "galaxy-base" };

// Corrections where the live game data and UEX both disagree with the source.
const smallCube = ({ width, height, length, maxSize }) => width * height * length === 8 && !maxSize;
const CORRECTIONS = {
  hyun: (grids) => grids.map((grid) => ({ ...grid, maxSize: 8 })),
  ironclad: (grids) => grids.filter((grid) => !smallCube(grid)),
  vulture: (grids) => grids.filter(({ length }) => length > 1).map(({ maxSize, ...grid }) => grid),
};

// Grids at most this many cells apart share a bay. Two cells joins the paired side strips of small ships.
const BAY_GAP = 1;
const WIDE_BAY_GAP = new Set(["600i_touring", "aurora_2", "aurora_2_cargo", "c8_pisces", "c8x_pisces",
  "cutlass_blue", "cutlass_red", "intrepid", "reclaimer", "reliant_kore"]);

const EXTRA_SHIPS = [{
  file: "utv", manufacturer: "Greycat", name: "UTV", source: "https://api.star-citizen.wiki/vehicles/grin-utv",
  grids: [{ x: 0, y: 0, z: 0, width: 1, height: 1, length: 1 }],
}];

const volume = ({ width, height, length }) => width * height * length;
const sum = (values) => values.reduce((total, value) => total + value, 0);

function largestBox({ width, height, length, maxSize = Infinity }) {
  return Math.max(...CRATE_SIZES.filter((box) => box.scu <= maxSize && box.height <= height &&
    ((box.width <= width && box.length <= length) || (box.length <= width && box.width <= length)))
    .map(({ scu }) => scu));
}

function splitBays(grids, gap) {
  const apart = (a, b, axis, size) => Math.max(a[axis] - b[axis] - b[size], b[axis] - a[axis] - a[size]);
  const bays = [];
  for (const grid of grids) {
    const near = bays.filter((bay) => bay.some((other) =>
      apart(grid, other, "x", "width") <= gap && apart(grid, other, "z", "length") <= gap));
    for (const bay of near) bays.splice(bays.indexOf(bay), 1);
    bays.push([...near.flat(), grid]);
  }
  const start = (bay, axis) => Math.min(...bay.map((grid) => grid[axis]));
  return bays.map((bay) => ({ grids: bay.sort((a, b) => a.z - b.z || a.y - b.y || a.x - b.x),
    x: start(bay, "x"), z: start(bay, "z") })).sort((a, b) => a.z - b.z || a.x - b.x);
}

function shipName(file, name) {
  return NAMES[file] ?? name.replace(/^(Aurora) (\w+) \((Mk I)\)$/, "$1 $3 $2")
    .replace(/\((Mk I+)\)/, "$1").replace(/^Hull-/, "Hull ");
}

function bayName({ grids: [grid, ...others] }, index, count) {
  if (grid.group) return grid.group.replace(" Cargo Bay", " bay") + (others.length ? "" : ", " + grid.name.toLowerCase());
  return count > 1 ? "Bay " + (index + 1) : "Cargo bay";
}

function buildShip({ file, manufacturer, name, source, grids }) {
  const bays = splitBays(grids, WIDE_BAY_GAP.has(file) ? 2 : BAY_GAP);
  const rows = [...new Set(bays.map(({ z }) => z))];
  return {
    id: file.replace("zues", "zeus").replaceAll("_", "-"),
    name: manufacturer + " " + shipName(file, name),
    manufacturer,
    ...(MODULE_OF[file] && { module_of: MODULE_OF[file] }),
    source,
    capacity: sum(grids.map(volume)),
    orientation: grids.some(({ group }) => group) ? "Bays run from the nose to the aft, port side on the left." :
      bays.length > 1 ? "Bays are numbered in data order; nose direction isn’t confirmed." :
      "Nose direction isn’t confirmed.",
    scene: {
      accuracy: "Cargo grids only; sizes and spacing come from the linked cargo-grid data.",
      axes: "x and z are the horizontal grid axes, y is lower to upper. Coordinates use cargo-grid units.",
      labels: [],
    },
    bays: bays.map((bay, index) => ({
      id: "bay-" + (index + 1),
      name: bayName(bay, index, bays.length),
      overview: { column: bays.filter(({ z }) => z === bay.z).indexOf(bay) + 1, row: rows.indexOf(bay.z) + 1 },
      capacity: sum(bay.grids.map(volume)),
      max_container_scu: Math.max(...bay.grids.map(largestBox)),
      grids: bay.grids.map((grid, part) => ({
        name: grid.name ?? (bay.grids.length > 1 ? "Grid " + (part + 1) : "Main grid"),
        // The diagram needs whole cells; the 3D view keeps the true position.
        offset: { x: Math.round(grid.x), y: grid.y, z: Math.round(grid.z) },
        scene_origin: { x: grid.x, y: grid.y, z: grid.z },
        width: grid.width, height: grid.height, length: grid.length,
        ...(grid.maxSize && { max_container_scu: grid.maxSize }),
        ...(grid.minSize && { min_container_scu: grid.minSize }),
      })),
    })),
  };
}

function readShips(checkout) {
  const folder = join(checkout, "src/grids");
  return readdirSync(folder).filter((file) => file.endsWith(".json")).map((file) => {
    const id = file.slice(0, -5);
    const { manufacturer, name, official } = JSON.parse(readFileSync(join(folder, file), "utf8"));
    const grids = official.groups.flatMap((group) => group.grids.map((grid) => ({
      ...grid, group: group.name, x: group.x + grid.x, z: group.z + grid.z, minSize: grid.minSize ?? group.minSize,
    })));
    return { file: id, manufacturer, name, grids: CORRECTIONS[id]?.(grids) ?? grids,
      source: `https://github.com/sccargospace/sc-cargo.space/blob/${COMMIT}/src/grids/${file}` };
  }).filter(({ file }) => !SKIPPED[file]);
}

const [checkout] = process.argv.slice(2);
if (!checkout) throw new Error("Usage: node scripts/import-cargo-ships.mjs <sc-cargo.space checkout>");
const kept = JSON.parse(readFileSync(DATA, "utf8")).ships.filter(({ scene }) => scene.model);
const imported = [...readShips(checkout), ...EXTRA_SHIPS].map(buildShip);
const ships = [
  ...kept,
  ...imported.filter((ship) => !kept.some(({ id }) => id === ship.id)),
].sort((a, b) => a.name.localeCompare(b.name, "en"));
writeFileSync(DATA, '{"ships":[\n' + ships.map((ship) => JSON.stringify(ship)).join(",\n") + "\n]}\n");
console.log(ships.length + " ships");
