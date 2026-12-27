import assert from "node:assert/strict";
import test from "node:test";
import { buildShipFrame, plottedBox } from "../web/cargo-scene-panel.js";
import { cellPoint, corners, toCamera } from "../web/cargo-scene-view.js";
import { parseShipModel } from "../web/ship-model.js";

function glb(gltf, binary) {
  const json = new TextEncoder().encode(JSON.stringify(gltf).padEnd(Math.ceil(JSON.stringify(gltf).length / 4) * 4));
  const bytes = new Uint8Array(28 + json.length + binary.byteLength);
  const view = new DataView(bytes.buffer);
  [0x46546c67, 2, bytes.length, json.length, 0x4e4f534a].forEach((value, i) => view.setUint32(i * 4, value, true));
  bytes.set(json, 20);
  view.setUint32(20 + json.length, binary.byteLength, true);
  view.setUint32(24 + json.length, 0x004e4942, true);
  bytes.set(new Uint8Array(binary), 28 + json.length);
  return bytes.buffer;
}

test("reads the hull and cargo grid nodes of a ship model in grid cells", () => {
  // A flat 2.5 m square made of two triangles, lifted 1.25 m by its node.
  const square = new Float32Array([0, 0, 0, 2.5, 0, 0, 2.5, 0, 2.5, 0, 0, 0, 2.5, 0, 2.5, 0, 0, 2.5]);
  const { hull, grids } = parseShipModel(glb({
    scenes: [{ nodes: [0, 1] }],
    nodes: [
      { name: "hull", mesh: 0, translation: [0, 1.25, 0] },
      { name: "bay", translation: [5, 0, 0], children: [2] },
      { name: "cargogrid_main", translation: [0, 0, 2.5], rotation: [0, Math.SQRT1_2, 0, Math.SQRT1_2],
        extras: { width: 2, height: 1, length: 3, max_container_scu: 4 } },
    ],
    meshes: [{ primitives: [{ attributes: { POSITION: 0 } }] }],
    accessors: [{ bufferView: 0, componentType: 5126, count: 6, type: "VEC3" }],
    bufferViews: [{ buffer: 0, byteLength: square.byteLength }],
  }, square.buffer));

  assert.deepEqual(hull.vertices, [{ x: 0, y: 1, z: 0 }, { x: 2, y: 1, z: 0 }, { x: 2, y: 1, z: 2 }, { x: 0, y: 1, z: 2 }]);
  assert.equal(hull.faces.length, 2);
  assert.equal(hull.edges.length, 4, "the flat diagonal is not an edge");

  const [{ axes, ...grid }] = grids;
  assert.deepEqual(grid, { name: "cargogrid_main", position: { x: 4, y: 0, z: 2 },
    dimensions: { width: 2, height: 1, length: 3 }, max_container_scu: 4 });
  assert.deepEqual(axes.x.map((value) => Math.round(value) + 0), [0, 0, -1], "the grid is turned a quarter");
});

// A side rack tipped a quarter turn about the ship's length: width runs up, stacking runs to port.
const tipped = { x: [0, 1, 0], y: [-1, 0, 0], z: [0, 0, 1] };
const rackShip = {
  id: "rack-hauler", name: "Rack hauler", scene: { model: "/models/rack.glb" },
  bays: [{ id: "rack", name: "Rack", grids: [{ node: "cargogrid_rack", width: 4, height: 2, length: 3 }] }],
};
const rackModel = {
  hull: { vertices: [], faces: [], edges: [] },
  grids: [{ name: "cargogrid_rack", position: { x: 10, y: 5, z: 1 }, axes: tipped }],
};

test("finds grid corners along the grid's own axes", () => {
  assert.deepEqual(cellPoint({ x: 10, y: 5, z: 1 }, tipped, 4, 2, 3), { x: 8, y: 9, z: 4 });
  const box = corners({ x: 1, y: 2, z: 3 }, { width: 1, height: 2, length: 3 });
  assert.deepEqual([box[0], box[6]], [{ x: 1, y: 2, z: 3 }, { x: 2, y: 4, z: 6 }]);
});

test("places a ship's grids, boxes and bay labels from its model nodes", () => {
  const frame = buildShipFrame(rackShip, rackModel);
  const record = { bay: "rack", lot: { commodity: "Gold", mission: 0 }, placement: {
    crateId: "a", gridIndex: 0, position: { x: 1, y: 1, z: 2 }, dimensions: { width: 1, height: 1, length: 1 },
  } };
  const box = plottedBox(record, "aboard", "#fff", frame, String, String);
  assert.deepEqual(box.position, { x: 9, y: 6, z: 3 });
  assert.deepEqual(box.axes, tipped);
  assert.match(box.detail, /Columns 2, rows 3, levels 2/);
  assert.deepEqual(frame.bayLabels.get("rack").position, { x: 9, y: 9.8, z: 2.5 });
  assert.throws(() => buildShipFrame(rackShip, { ...rackModel, grids: [] }), /cargogrid_rack/);
});

test("waits for a model rather than guessing where its grids are", () => {
  assert.deepEqual(buildShipFrame(rackShip).grids, []);
  const fallback = buildShipFrame({ ...rackShip, bays: [{ ...rackShip.bays[0],
    grids: [{ ...rackShip.bays[0].grids[0], scene_origin: { x: 1, y: 0, z: 2 } }] }] });
  assert.deepEqual(fallback.grids[0].position, { x: 1, y: 0, z: 2 });
});

test("counts depth towards the viewer, so higher cells are nearer when seen from above", () => {
  assert.ok(toCamera({ x: 0, y: 1, z: 0 }, -0.66, 0.58).depth > toCamera({ x: 0, y: 0, z: 0 }, -0.66, 0.58).depth);
});
