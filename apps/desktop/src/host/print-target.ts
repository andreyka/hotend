import { H } from "./strings";

// Printer ids, names and the main nozzle's reach are checked against the slicer table
// in print-target.test.tsx. Once laid out, a plate carries its own measured dimensions.
export const printTargets = [
  { id: "bambu-x2d", name: H.printer.card, short: "X2D", size: [256, 256], sliceOnly: false },
  { id: "prusa-mk4s", name: "Original Prusa MK4S", short: "MK4S", size: [250, 210], sliceOnly: true },
] as const;

export function printTarget(id?: string) {
  return printTargets.find((target) => target.id === id) ?? printTargets[0];
}
