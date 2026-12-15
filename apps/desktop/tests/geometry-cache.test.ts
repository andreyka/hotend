import { afterEach, describe, expect, it, vi } from "vitest";
import { GeometryCache } from "@/hotend/viewport/geometryCache";
import { checkScene, parseMesh } from "@/hotend/viewport/mesh";
import { coloured, designScene } from "@/hotend/viewport/scene";

function encode(values: number[], dtype = "int32") {
  const array = dtype === "float32" ? new Float32Array(values) : new Int32Array(values);
  return { dtype, shape: [array.length], codec: "b64", buffer: btoa(String.fromCharCode(...new Uint8Array(array.buffer))) };
}
function triangle(width = 1) {
  return {
    vertices: encode([0, 0, 0, width, 0, 0, 0, 1, 0], "float32"),
    triangles: encode([0, 1, 2]),
    normals: encode([0, 0, 1, 0, 0, 1, 0, 0, 1], "float32"),
    edges: encode([0, 0, 0, width, 0, 0], "float32"),
    obj_vertices: encode([0, 0, 0], "float32"),
    face_types: encode([0]),
    edge_types: encode([0]),
    triangles_per_face: encode([1]),
    segments_per_edge: encode([1]),
  };
}

function draw(instances: object[], tint = "#112233", names = ["box", "lid"]) {
  const parts = instances.map((_, ref) => ({
    id: "/model/" + names[ref], name: names[ref], shape: { ref }, loc: [[ref, 0, 0], [0, 0, 0, 1]],
  }));
  const mesh = parseMesh(JSON.stringify({
    instances, shapes: { version: 3, name: "model", id: "/model", parts },
    hotend: { protocol: 0, parts: Object.fromEntries(parts.map((part) => [part.name, part.id])) },
  }));
  const scene = coloured(designScene(mesh), [tint], () => "");
  checkScene(scene);
  return scene;
}

afterEach(() => { vi.restoreAllMocks(); });

describe("viewport geometry", () => {
  it("decodes only the changed part and preserves fresh identities, locations and tints", () => {
    const cache = new GeometryCache();
    const decode = vi.spyOn(globalThis, "atob");
    const old = cache.resolve(draw([triangle(), triangle(2)]));
    expect(decode).toHaveBeenCalledTimes(18);
    const original = old.parts?.[0]?.shape as { vertices: Float32Array };
    original.vertices[0] = 999; // a viewer-owned buffer can be changed
    const next = cache.resolve(draw([triangle(3), triangle()], "#445566", ["cap", "wall"]));
    expect(decode).toHaveBeenCalledTimes(27);
    const wall = next.parts?.[1];
    expect(wall).toMatchObject({ name: "wall", id: "/model/wall", color: "#445566", loc: [[1, 0, 0], [0, 0, 0, 1]] });
    expect((wall?.shape as { vertices: Float32Array }).vertices[0]).toBe(0);
    expect((next.parts?.[0]?.shape as { vertices: Float32Array }).vertices[3]).toBe(3);
  });

  it.each(Object.keys(triangle()) as (keyof ReturnType<typeof triangle>)[])("includes %s in the exact comparison", (field) => {
    const cache = new GeometryCache();
    const original = triangle();
    const changed = triangle();
    changed[field] = encode([7], original[field].dtype);
    cache.resolve(draw([original]));
    const result = cache.resolve(draw([changed]));
    const shape = result.parts?.[0]?.shape as unknown as Record<string, ArrayLike<number>>;
    expect(shape[field]?.[0]).toBe(7);
  });

  it("checks dtype, shape and UVs in addition to buffer contents", () => {
    const cache = new GeometryCache();
    const decode = vi.spyOn(globalThis, "atob");
    const data = triangle();
    cache.resolve(draw([data]));
    data.triangles.dtype = "uint32";
    cache.resolve(draw([data]));
    data.triangles.shape = [1];
    cache.resolve(draw([data]));
    cache.resolve(draw([{ ...data, uvs: encode([0, 1], "float32") }]));
    expect(decode).toHaveBeenCalledTimes(9 * 3 + 10);
  });

  it("does not reuse previous picking paths or skip bounds checks", () => {
    const cache = new GeometryCache();
    cache.resolve(draw([triangle()]));
    const broken = draw([triangle()]);
    const first = broken.shapes.parts[0];
    if (first) first.shape = { ref: 3 };
    expect(() => cache.resolve(broken)).toThrow(/out of bounds/);
  });

  it.each([[3000, 10], [64_000, 1]])("evicts by bytes and count (%i bytes, %i entries)", (bytes, entries) => {
    const cache = new GeometryCache(bytes, entries);
    const decode = vi.spyOn(globalThis, "atob");
    for (const width of [1, 2, 2, 1]) cache.resolve(draw([triangle(width)]));
    expect(decode).toHaveBeenCalledTimes(27);
  });

  it("renders oversized parts uncached", () => {
    const cache = new GeometryCache(1);
    const decode = vi.spyOn(globalThis, "atob");
    cache.resolve(draw([triangle()]));
    cache.resolve(draw([triangle()]));
    expect(decode).toHaveBeenCalledTimes(18);
  });
});
