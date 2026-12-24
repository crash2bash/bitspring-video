// Shared by the scroll controller and the lazy Three.js module.
export type FieldState = { progress: number; x: number; y: number };
export const clamp = (x: number) => Math.max(0, Math.min(1, x));
export function smooth(x: number) {
  const t = clamp(x);
  return t * t * (3 - 2 * t);
}
