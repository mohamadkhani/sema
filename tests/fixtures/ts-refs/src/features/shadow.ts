import { add } from "../lib/math";

export const importedTotal = add(1, 2);

export function shadowed(add: number): number {
  return add + 1;
}
