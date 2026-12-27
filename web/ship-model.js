/** One SCU cell is a 1.25 m cube; glTF models are in metres. */
const CELL = 1.25;
const FEATURE_ANGLE = Math.cos(25 * Math.PI / 180);
const COMPONENTS = { 5121: Uint8Array, 5123: Uint16Array, 5125: Uint32Array, 5126: Float32Array };
const WIDTHS = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 };
const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];

function readChunks(buffer) {
  const view = new DataView(buffer);
  if (view.getUint32(0, true) !== 0x46546c67) throw new Error("Not a GLB file");
  let gltf, binary;
  for (let at = 12; at < view.getUint32(8, true);) {
    const length = view.getUint32(at, true), type = view.getUint32(at + 4, true);
    const bytes = buffer.slice(at + 8, at + 8 + length);
    if (type === 0x4e4f534a) gltf = JSON.parse(new TextDecoder().decode(bytes));
    else if (type === 0x004e4942) binary = bytes;
    at += 8 + length;
  }
  return { gltf, binary };
}

function readAccessor({ gltf, binary }, index) {
  const { bufferView, byteOffset = 0, componentType, count, type } = gltf.accessors[index];
  const { byteOffset: start = 0, byteStride } = gltf.bufferViews[bufferView];
  const Component = COMPONENTS[componentType], width = WIDTHS[type];
  const stride = byteStride ?? width * Component.BYTES_PER_ELEMENT;
  return Array.from({ length: count }, (_, item) => {
    const at = start + byteOffset + item * stride;
    return [...new Component(binary.slice(at, at + width * Component.BYTES_PER_ELEMENT))];
  });
}

function nodeMatrix({ matrix, translation: t = [0, 0, 0], rotation: [x, y, z, w] = [0, 0, 0, 1], scale: s = [1, 1, 1] }) {
  return matrix ?? [
    (1 - 2 * (y * y + z * z)) * s[0], 2 * (x * y + z * w) * s[0], 2 * (x * z - y * w) * s[0], 0,
    2 * (x * y - z * w) * s[1], (1 - 2 * (x * x + z * z)) * s[1], 2 * (y * z + x * w) * s[1], 0,
    2 * (x * z + y * w) * s[2], 2 * (y * z - x * w) * s[2], (1 - 2 * (x * x + y * y)) * s[2], 0,
    ...t, 1,
  ];
}

function multiply(a, b) {
  return IDENTITY.map((_, i) => [0, 1, 2, 3].reduce((sum, k) => sum + a[k * 4 + i % 4] * b[(i >> 2) * 4 + k], 0));
}

const transform = (m, [x, y, z]) => [0, 1, 2].map((i) => m[i] * x + m[4 + i] * y + m[8 + i] * z + m[12 + i]);
const toCells = ([x, y, z]) => ({ x: x / CELL, y: y / CELL, z: z / CELL });

function normal(a, b, c) {
  const u = [b.x - a.x, b.y - a.y, b.z - a.z], v = [c.x - a.x, c.y - a.y, c.z - a.z];
  const n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
  const size = Math.hypot(...n) || 1;
  return n.map((value) => value / size);
}

/** Outer borders and creases, so a hull can be drawn without every triangle's outline. */
function featureEdges(vertices, faces) {
  const edges = new Map();
  for (const [a, b, c] of faces) {
    const facing = normal(vertices[a], vertices[b], vertices[c]);
    for (const [from, to] of [[a, b], [b, c], [c, a]]) {
      const key = Math.min(from, to) + "/" + Math.max(from, to);
      if (!edges.has(key)) edges.set(key, { ends: [from, to], normals: [] });
      edges.get(key).normals.push(facing);
    }
  }
  return [...edges.values()].filter(({ normals: [first, second, ...more] }) => !second || more.length ||
    first.reduce((sum, value, i) => sum + value * second[i], 0) < FEATURE_ANGLE).map(({ ends }) => ends);
}

/**
 * Read a ship GLB into cargo-grid units. Meshes form the hull. Each empty `cargogrid_*` node sits at
 * its grid's lowest corner, with x across the width, y up and z along the length, and has `extras` of
 * `{ width, height, length, max_container_scu? }` in cells. `axes` are the grid's own cell directions.
 */
export function parseShipModel(buffer) {
  const file = readChunks(buffer);
  const { gltf } = file;
  const vertices = [], faces = [], grids = [], welded = new Map();

  function addVertex(position) {
    const key = position.map((value) => value.toFixed(3)).join();
    if (!welded.has(key)) welded.set(key, vertices.push(toCells(position)) - 1);
    return welded.get(key);
  }

  function visit(index, parent) {
    const node = gltf.nodes[index];
    const matrix = multiply(parent, nodeMatrix(node));
    for (const { attributes, indices, mode = 4 } of gltf.meshes?.[node.mesh]?.primitives ?? []) {
      if (mode !== 4) continue;
      const points = readAccessor(file, attributes.POSITION).map((point) => addVertex(transform(matrix, point)));
      const order = indices === undefined ? points.map((_, i) => i) : readAccessor(file, indices).flat();
      for (let i = 0; i + 2 < order.length; i += 3) {
        const face = [points[order[i]], points[order[i + 1]], points[order[i + 2]]];
        if (new Set(face).size === 3) faces.push(face);
      }
    }
    if (node.name?.startsWith("cargogrid_")) {
      const { width, height, length, max_container_scu } = node.extras;
      const [x, y, z] = [0, 4, 8].map((at) => matrix.slice(at, at + 3));
      grids.push({ name: node.name, position: toCells(matrix.slice(12, 15)), axes: { x, y, z },
        dimensions: { width, height, length }, ...(max_container_scu && { max_container_scu }) });
    }
    for (const child of node.children ?? []) visit(child, matrix);
  }

  for (const root of gltf.scenes[gltf.scene ?? 0].nodes) visit(root, IDENTITY);
  return { hull: { vertices, faces, edges: featureEdges(vertices, faces) }, grids };
}
