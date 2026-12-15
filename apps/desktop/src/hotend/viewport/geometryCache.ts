// Decoded CPU buffers for this viewport only. A new scene always gets fresh
// paths, placements, materials, selection maps and renderer-owned resources.
import { decodeBuffers, isInstancedFormat, resolveInstances, type Shape, type Shapes } from "three-cad-viewer";

import type { SceneDocument } from "./scene";

type Encoded = Parameters<typeof decodeBuffers>[0][number];
const fields: (keyof Encoded)[] = [
  "vertices", "triangles", "normals", "edges", "obj_vertices", "face_types",
  "edge_types", "triangles_per_face", "segments_per_edge", "uvs",
];

type Entry = { key: string[]; decoded: Shape; bytes: number };

// Retain only the actual buffer strings and short descriptors. No digest, part
// name, bounding box or instance index can establish that two solids match.
function identity(instance: Encoded) {
  if (Object.keys(instance).length !== fields.length - (instance.uvs ? 0 : 1)) return null;
  const key: string[] = [];
  let bytes = 2048; // per-entry allowance for descriptors and typed array headers
  for (const field of fields) {
    const data = instance[field];
    if (!data && field === "uvs") continue;
    if (!data || data.codec !== "b64" || typeof data.buffer !== "string" ||
        !Array.isArray(data.shape) || data.shape.length !== 1 || !Number.isSafeInteger(data.shape[0])) return null;
    key.push(data.buffer, data.dtype, String(data.shape[0]));
    // Up to two bytes per encoded character, plus less than one decoded byte.
    bytes += 3 * data.buffer.length;
  }
  return { key, bytes };
}

function decode(instance: Encoded): Shape {
  const [shape] = decodeBuffers([instance]);
  if (!shape) throw new Error("The viewer could not decode this part.");
  return shape;
}

export class GeometryCache {
  private readonly entries = new Map<string, Entry>();
  private bytes = 0;

  constructor(private readonly maxBytes = 32 * 1024 * 1024, private readonly maxEntries = 128) {}

  // Use vertices only to find a candidate. Check *all* bytes, dtypes and counts,
  // including the face/edge partitions the picker uses, before accepting it.
  private part(instance: Encoded): Shape {
    const id = identity(instance);
    if (!id || id.bytes > this.maxBytes || this.maxEntries < 1 || typeof structuredClone !== "function") {
      return decode(instance);
    }
    const vertices = instance.vertices.buffer;
    const prior = this.entries.get(vertices);
    if (prior) {
      this.entries.delete(vertices);
      this.bytes -= prior.bytes;
    }
    const entry = prior && prior.key.length === id.key.length && prior.key.every((value, i) => value === id.key[i])
      ? prior
      : { ...id, decoded: decode(instance) };
    while (this.bytes + entry.bytes > this.maxBytes || this.entries.size >= this.maxEntries) {
      const oldest = this.entries.keys().next();
      if (oldest.done) break;
      this.bytes -= this.entries.get(oldest.value)?.bytes ?? 0;
      this.entries.delete(oldest.value);
    }
    this.entries.set(vertices, entry);
    this.bytes += entry.bytes;
    // Viewer code is free to mutate or dispose its copy. Sharing refs between
    // repeated placements inside this scene is still handled by resolveInstances.
    return structuredClone(entry.decoded);
  }

  /** Called only on the new, recoloured and checked drawing. Resolving its refs mutates it. */
  resolve(drawing: SceneDocument): Shapes {
    if (!isInstancedFormat(drawing) || isInstancedFormat(drawing.shapes)) return drawing as unknown as Shapes;
    return resolveInstances(drawing.shapes, drawing.instances.map((instance) => this.part(instance)));
  }
}
