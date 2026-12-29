import type { MonitorTarget } from "./types.js";

// Mirrors `walltone-protocol/src/lib.rs`.

export type RuntimeSource =
  | { kind: "auto" | "image" | "video" | "shader"; path: string }
  | { kind: "color"; color: string };

export type RuntimeTarget = {
  id: string;
  scaling?: string;
};

export type RuntimeScene = {
  source: RuntimeSource;
  outputs: RuntimeTarget[];
  mute?: boolean;
};

export type RuntimeOutput = {
  id: string;
  description: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
  pixel_width: number;
  pixel_height: number;
};

const toRuntimeTargets = (monitors: MonitorTarget[]): RuntimeTarget[] => {
  return monitors.map((monitor) => ({
    id: monitor.id,
    ...(monitor.scalingMethod ? { scaling: monitor.scalingMethod } : {}),
  }));
};

export { toRuntimeTargets };
